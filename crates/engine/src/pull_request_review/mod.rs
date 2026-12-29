//! Reviews being written on this computer: kept until they are sent, held on
//! the right lines while the pull request changes, and never posted twice.
mod anchor;
mod edits;
mod github;
mod import;
mod send;
mod store;
#[cfg(test)]
mod tests;

use super::{GitHubCli, validated_pull_request_url};
use crate::EngineError;
use anchor::{Anchor, Patch};
use github::{Context, Failure};
use serde_json::Value;
use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use store::{Draft, Place, Saved, Store};
use tokio::{sync::watch, time::Instant};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use zuse_protocol::{
    methods,
    pull_request_review::{
        EditPullRequestReview, FileViewed, PullRequestReview, PullRequestReviewRequest,
        ReviewBlock, ReviewEdit, ReviewProblem, ReviewProblemKind, ReviewReply,
        SendPullRequestReview, SetPullRequestFilesViewed, SetReviewThreadResolved,
    },
};

/// How long closing waits for a review that is being sent.
const SENDING_GRACE: Duration = Duration::from_secs(5);
/// A pull request that didn't get new commits is read again at most this often.
const FRESH_FOR: Duration = Duration::from_secs(10);
/// Pull requests kept in memory after everyone stopped looking.
const KEEP_UNWATCHED: usize = 32;

fn other(error: impl std::fmt::Display) -> EngineError {
    EngineError::Other(error.to_string())
}

/// One pull request someone is looking at, or just was.
struct Open {
    url: String,
    updates: watch::Sender<PullRequestReview>,
    /// What GitHub said last.
    known: Mutex<Known>,
    /// Held while GitHub's side of the review is read or changed.
    gate: tokio::sync::Mutex<()>,
    /// Held from pressing Send until it has ended, so a second press is
    /// noticed instead of waiting to send again.
    pressed: tokio::sync::Mutex<()>,
    followed: Mutex<bool>,
}

#[derive(Default)]
struct Known {
    context: Option<Context>,
    read_at: Option<Instant>,
    /// GitHub refused this sign-in when it tried to write.
    read_only: bool,
    /// Counts changes to viewed files, which a read under way may have missed.
    viewed_changes: u64,
}

struct Inner {
    github: GitHubCli,
    store: Mutex<Store>,
    open: Mutex<HashMap<String, Arc<Open>>>,
    /// Changes on GitHub, which end even when whoever asked has gone.
    tasks: TaskTracker,
    shutdown: CancellationToken,
}

#[derive(Clone)]
pub struct PullRequestReviews {
    inner: Arc<Inner>,
}

pub fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::EDIT_PULL_REQUEST_REVIEW
            | methods::SEND_PULL_REQUEST_REVIEW
            | methods::IMPORT_PULL_REQUEST_REVIEW
            | methods::SET_REVIEW_THREAD_RESOLVED
            | methods::SET_PULL_REQUEST_FILES_VIEWED
    )
}

impl PullRequestReviews {
    pub(crate) fn open(root: &Path, github: GitHubCli) -> Result<Self, EngineError> {
        Ok(Self {
            inner: Arc::new(Inner {
                github,
                store: Mutex::new(Store::open(&root.join("pull-request-reviews.sqlite"))?),
                open: Default::default(),
                tasks: TaskTracker::new(),
                shutdown: CancellationToken::new(),
            }),
        })
    }

    pub fn shutdown(&self) {
        self.inner.shutdown.cancel();
    }

    /// After [`Self::shutdown`]: let a review that is being sent arrive, for as
    /// long as closing can wait. One cut short is settled when it is next open.
    pub async fn finish_sending(&self) {
        self.inner.tasks.close();
        let sent = self.inner.tasks.wait();
        if tokio::time::timeout(SENDING_GRACE, sent).await.is_err() {
            tracing::warn!("closing while a pull request review is still being sent");
        }
    }

    /// The review of `url` as it changes. While anyone watches, it follows the
    /// pull request.
    pub fn subscribe(&self, url: &str) -> Result<watch::Receiver<PullRequestReview>, EngineError> {
        let open = self.at(url)?;
        let mut followed = open.followed.lock().unwrap_or_else(|e| e.into_inner());
        let updates = open.updates.subscribe();
        if !std::mem::replace(&mut *followed, true) {
            // A sign-in may have got more rights since it was refused.
            self.known(&open).read_only = false;
            tokio::spawn(self.clone().follow(open.clone()));
        }
        drop(followed);
        Ok(updates)
    }

    pub async fn handle(&self, method: &str, params: Value) -> Result<Value, EngineError> {
        fn parse<T: serde::de::DeserializeOwned>(params: Value) -> Result<T, EngineError> {
            serde_json::from_value(params).map_err(other)
        }
        let reply = match method {
            methods::EDIT_PULL_REQUEST_REVIEW => self.edit(parse(params)?).await?,
            methods::SEND_PULL_REQUEST_REVIEW => {
                let request: SendPullRequestReview = parse(params)?;
                let open = self.at(&request.url)?;
                self.to_the_end(&open, |work, open| async move {
                    work.send(&open, request).await
                })
                .await?
            }
            methods::IMPORT_PULL_REQUEST_REVIEW => {
                let request: PullRequestReviewRequest = parse(params)?;
                let open = self.at(&request.url)?;
                self.to_the_end(&open, |work, open| async move { work.import(&open).await })
                    .await?
            }
            methods::SET_REVIEW_THREAD_RESOLVED => {
                let request: SetReviewThreadResolved = parse(params)?;
                let open = self.at(&request.url)?;
                self.to_the_end(&open, |work, open| async move {
                    let github = &work.inner.github;
                    let done = github
                        .resolve_thread(&request.thread_id, request.resolved)
                        .await;
                    github.retire_pull_request(&open.url).await;
                    Ok(done.err().map(Failure::problem))
                })
                .await?
            }
            methods::SET_PULL_REQUEST_FILES_VIEWED => {
                let request: SetPullRequestFilesViewed = parse(params)?;
                let open = self.at(&request.url)?;
                self.to_the_end(&open, |work, open| async move {
                    work.mark_viewed(&open, &request.paths, request.viewed)
                        .await
                })
                .await?
            }
            _ => return Err(other("Unknown review operation.")),
        };
        serde_json::to_value(reply).map_err(other)
    }

    /// Run a change on GitHub to its end, even when the caller goes away.
    async fn to_the_end<F>(
        &self,
        open: &Arc<Open>,
        change: impl FnOnce(Self, Arc<Open>) -> F,
    ) -> Result<ReviewReply, EngineError>
    where
        F: Future<Output = Result<Option<ReviewProblem>, EngineError>> + Send + 'static,
    {
        let change = change(self.clone(), open.clone());
        let problem = self.inner.tasks.spawn(change).await.map_err(other)??;
        if problem.as_ref().is_some_and(refuses_the_sign_in) {
            self.known(open).read_only = true;
            self.change(open, |_| ())?;
        }
        Ok(ReviewReply {
            revision: self.saved(open)?.revision,
            problem,
        })
    }

    fn at(&self, url: &str) -> Result<Arc<Open>, EngineError> {
        let url = validated_pull_request_url(url).map_err(other)?;
        let key = url.to_ascii_lowercase();
        let mut all = self.inner.open.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(open) = all.get(&key) {
            return Ok(open.clone());
        }
        if all.len() >= KEEP_UNWATCHED {
            all.retain(|_, open| Arc::strong_count(open) > 1);
        }
        let saved = self.store().load(&key)?;
        let known = Known::default();
        let open = Arc::new(Open {
            updates: watch::channel(shown(&url, &saved, &known)).0,
            url,
            known: Mutex::new(known),
            gate: Default::default(),
            pressed: Default::default(),
            followed: Default::default(),
        });
        all.insert(key, open.clone());
        Ok(open)
    }

    fn store(&self) -> MutexGuard<'_, Store> {
        self.inner.store.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn known<'a>(&self, open: &'a Open) -> MutexGuard<'a, Known> {
        open.known.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn saved(&self, open: &Open) -> Result<Saved, EngineError> {
        self.store().load(&open.url.to_ascii_lowercase())
    }

    /// Change what is kept, then tell everyone who is looking.
    fn change<T>(
        &self,
        open: &Open,
        update: impl FnOnce(&mut Saved) -> T,
    ) -> Result<T, EngineError> {
        let store = self.store();
        let key = open.url.to_ascii_lowercase();
        let saved = store.load(&key)?;
        let mut next = saved.clone();
        let result = update(&mut next);
        if next != saved {
            store.save(&key, &next)?;
        }
        let next = shown(&open.url, &next, &self.known(open));
        open.updates.send_if_modified(|current| {
            let changed = *current != next;
            *current = next;
            changed
        });
        Ok(result)
    }

    async fn edit(&self, request: EditPullRequestReview) -> Result<ReviewReply, EngineError> {
        let open = self.at(&request.url)?;
        match request.edit {
            ReviewEdit::Comment {
                id,
                body,
                path,
                side,
                start_line,
                line,
                head_ref_oid: head,
                base_ref_oid: base,
                misplaced,
            } => {
                let patch = match misplaced {
                    false => self.patch(&open, &head, &base).await,
                    true => None,
                };
                let anchor = match patch {
                    Some(patch) => patch
                        .anchor(&path, side, start_line, line)
                        .ok_or_else(|| other("GitHub doesn't take comments on these lines."))?,
                    // Its code is read later; the text is safe now.
                    None => Anchor::unread(path, side, start_line, line),
                };
                let place = Place::Lines { anchor, head, base };
                let draft = Draft {
                    id,
                    body,
                    place,
                    misplaced,
                };
                self.change(&open, |saved| saved.write(draft))??;
            }
            ReviewEdit::Reply {
                id,
                thread_id: thread,
                body,
            } => {
                let draft = Draft {
                    id,
                    body,
                    place: Place::Reply { thread },
                    misplaced: false,
                };
                self.change(&open, |saved| saved.write(draft))??;
            }
            ReviewEdit::Text { id, body } => {
                self.change(&open, |saved| saved.reword(&id, body))??
            }
            ReviewEdit::Remove { id } => self.change(&open, |saved| saved.discard(&id))??,
            ReviewEdit::MoveToSummary { id } => {
                self.change(&open, |saved| saved.move_to_summary(&id))??
            }
            ReviewEdit::Summary { body } => self.change(&open, |saved| saved.summarize(body))??,
        }
        Ok(ReviewReply {
            revision: self.saved(&open)?.revision,
            problem: None,
        })
    }

    async fn mark_viewed(
        &self,
        open: &Open,
        paths: &[String],
        viewed: bool,
    ) -> Result<Option<ReviewProblem>, EngineError> {
        let known = self.known(open).context.as_ref().map(|c| c.id.clone());
        let pull = match known {
            Some(id) => id,
            None => match self.inner.github.review_context(&open.url).await {
                Ok(context) => context.id,
                Err(failure) => return Ok(Some(failure.problem())),
            },
        };
        let done = self.inner.github.mark_files(&pull, paths, viewed).await;
        if let Err(failure) = done {
            return Ok(Some(failure.problem()));
        }
        {
            let mut known = self.known(open);
            known.viewed_changes += 1;
            if let Some(context) = &mut known.context {
                for path in paths {
                    if viewed {
                        context.files.insert(path.clone(), FileViewed::Viewed);
                    } else {
                        context.files.remove(path);
                    }
                }
            }
        }
        self.change(open, |_| ())?;
        Ok(None)
    }

    /// Keep up with the pull request until nobody is looking anymore.
    async fn follow(self, open: Arc<Open>) {
        let stop = self.inner.shutdown.clone();
        tokio::select! {
            _ = stop.cancelled() => return,
            _ = self.refresh(&open) => {}
        }
        let mut frames = self.inner.github.watch_detail(&open.url).await.ok();
        let mut seen = None;
        loop {
            let news = async {
                match &mut frames {
                    Some(frames) => frames.changed().await.is_ok(),
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                _ = stop.cancelled() => return,
                _ = open.updates.closed() => {
                    let mut followed = open.followed.lock().unwrap_or_else(|e| e.into_inner());
                    if open.updates.receiver_count() == 0 {
                        *followed = false;
                        return;
                    }
                    continue;
                }
                more = news => if !more {
                    frames = None;
                    continue;
                },
            }
            let Some(frame) = frames.as_mut().map(|f| f.borrow_and_update().clone()) else {
                continue;
            };
            if frame.refreshing || frame.updated_at == seen {
                continue;
            }
            seen = frame.updated_at;
            let current = {
                let known = self.known(&open);
                known.read_at.is_some_and(|at| at.elapsed() < FRESH_FOR)
                    && known
                        .context
                        .as_ref()
                        .zip(frame.snapshot.as_ref())
                        .is_none_or(|(context, pull)| {
                            pull["headRefOid"] == context.head.as_str()
                                && (pull["baseRefOid"] == context.base.as_str()
                                    || pull["baseRefOid"].is_null())
                        })
            };
            if current {
                continue;
            }
            tokio::select! {
                _ = stop.cancelled() => return,
                _ = self.refresh(&open) => {}
            }
        }
    }

    /// Read what GitHub says now, and finish what an earlier run left open.
    async fn refresh(&self, open: &Open) {
        let _gate = open.gate.lock().await;
        let settled = self.settle(open).await;
        let read = self.read(open).await;
        if let Err(failure) = settled.and(read.map(drop)) {
            tracing::debug!(?failure, "pull request review not refreshed");
        }
    }

    /// Read the pull request, and move the comments to where they belong in it.
    async fn read(&self, open: &Open) -> Result<Context, Failure> {
        let viewed_changes = self.known(open).viewed_changes;
        let read = self.inner.github.review_context(&open.url).await;
        let context = read?;
        self.replace(open, &context).await?;
        {
            let mut known = self.known(open);
            let mut context = context.clone();
            if known.viewed_changes != viewed_changes
                && let Some(before) = known.context.take()
            {
                context.files = before.files;
            }
            known.context = Some(context);
            known.read_at = Some(Instant::now());
        }
        self.change(open, |_| ()).map_err(|_| Failure::Unknown)?;
        Ok(context)
    }

    /// Put comments written on other commits back on their lines.
    async fn replace(&self, open: &Open, context: &Context) -> Result<(), Failure> {
        let (new_head, new_base) = (&context.head, &context.base);
        let elsewhere = |draft: &Draft| match &draft.place {
            Place::Lines { anchor, head, base } => {
                head != new_head || base != new_base || (anchor.is_unread() && !draft.misplaced)
            }
            Place::Reply { .. } => false,
        };
        let saved = self.saved(open).map_err(|_| Failure::Unknown)?;
        if !saved.drafts.iter().any(elsewhere) {
            return Ok(());
        }
        // Without the changes to look at, they wait where they are.
        let Some(patch) = self.patch(open, new_head, new_base).await else {
            return Ok(());
        };
        self.change(open, |saved| {
            for draft in saved.drafts.iter_mut().filter(|draft| elsewhere(draft)) {
                let Place::Lines { anchor, head, base } = &mut draft.place else {
                    continue;
                };
                let found = if !anchor.is_unread() {
                    patch.place(anchor)
                } else if head == new_head && !draft.misplaced {
                    patch.anchor(&anchor.path, anchor.side, anchor.start, anchor.line)
                } else {
                    None
                };
                draft.misplaced = found.is_none();
                if let Some(found) = found {
                    *anchor = found;
                }
                head.clone_from(new_head);
                base.clone_from(new_base);
            }
        })
        .map_err(|_| Failure::Unknown)
    }

    async fn patch(&self, open: &Open, head: &str, base: &str) -> Option<Patch> {
        let base = Some(base).filter(|base| !base.is_empty());
        let diff = self
            .inner
            .github
            .detail_request(&open.url, true, false, Some(head), base)
            .await
            .ok()?;
        diff.as_str().map(Patch::parse)
    }
}

/// GitHub's answer to a token that may read but not write.
fn refuses_the_sign_in(problem: &ReviewProblem) -> bool {
    problem.kind == ReviewProblemKind::NotAllowed
        && problem.detail.as_ref().is_some_and(|detail| {
            let detail = detail.to_ascii_lowercase();
            detail.contains("not accessible") || detail.contains("scopes")
        })
}

fn shown(url: &str, saved: &Saved, known: &Known) -> PullRequestReview {
    let context = known.context.as_ref();
    PullRequestReview {
        url: url.to_owned(),
        revision: saved.revision,
        access: context.map(|context| {
            let mut access = context.access.clone();
            if known.read_only && access.blocked.is_none() {
                access.blocked = Some(ReviewBlock::ReadOnlySignIn);
            }
            access
        }),
        summary: saved.summary.clone(),
        drafts: saved.drafts.iter().map(Draft::view).collect(),
        started_on_github: context
            .and_then(|context| context.pending.as_ref())
            .filter(|pending| saved.is_foreign(pending))
            .map(|pending| pending.comments),
        files: context.map(|context| context.files.clone()),
        sending: saved.sending.as_ref().map(|sending| sending.view.clone()),
        problem: saved.problem.clone(),
        sent: saved.sent.clone(),
    }
}
