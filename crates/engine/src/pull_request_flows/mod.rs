//! Stacks and the merge queue: engine-owned work across several pull requests.
//!
//! Everything under way is saved before it is acted on. A step only looks at
//! what GitHub and Git say now, so running it again after a restart, or after
//! somebody else changed a pull request, continues from where things stand.
mod git;
mod github;
mod host;
mod queue;
mod stack;
mod store;
#[cfg(test)]
mod tests;

use super::{ChangeRequestError, GitHubCli, parse_pr_url_parts, validated_pull_request_url};
use crate::{DocHost, EngineError, Repos, WorkspaceHost};
use host::{EngineHost, Host};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use store::{State, Store};
use tokio::sync::{Notify, watch};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use zuse_protocol::{
    methods,
    pull_request_flows::{
        MergeQueueEntry, MergeQueueRequest, PullRequestFlows, PullRequestRequest,
        StartStackedPullRequest,
    },
};

const STARTING_GRACE: Duration = Duration::from_secs(5);

fn other(error: impl std::fmt::Display) -> EngineError {
    EngineError::Other(error.to_string())
}

struct Inner {
    store: Mutex<Store>,
    updates: watch::Sender<PullRequestFlows>,
    github: GitHubCli,
    host: Box<dyn Host>,
    data_dir: PathBuf,
    /// One rebase at a time: they share the scratch worktree and refs.
    rebasing: tokio::sync::Mutex<()>,
    wake: Notify,
    shutdown: CancellationToken,
    /// Pull requests being started, which end by creating a chat.
    starting: TaskTracker,
}

#[derive(Clone)]
pub struct PullRequestWork {
    inner: Arc<Inner>,
}

pub fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::GET_PULL_REQUEST_STACK
            | methods::START_STACKED_PULL_REQUEST
            | methods::RESTACK_PULL_REQUESTS
            | methods::MERGE_PULL_REQUEST_STACK
            | methods::ADD_TO_MERGE_QUEUE
            | methods::REMOVE_FROM_MERGE_QUEUE
    )
}

impl PullRequestWork {
    pub(crate) fn open(
        root: &Path,
        workspace: WorkspaceHost,
        docs: DocHost,
        repos: Repos,
        watches: crate::pr_watch::PrWatches,
        github: GitHubCli,
    ) -> Result<Self, EngineError> {
        Self::with_host(
            root,
            github,
            Box::new(EngineHost {
                workspace,
                docs,
                repos,
                watches,
            }),
        )
    }

    fn with_host(root: &Path, github: GitHubCli, host: Box<dyn Host>) -> Result<Self, EngineError> {
        let store = Store::open(&root.join("pull-request-flows.sqlite"))?;
        let updates = watch::channel(published(&store.state)).0;
        Ok(Self {
            inner: Arc::new(Inner {
                store: Mutex::new(store),
                updates,
                github,
                host,
                data_dir: root.to_owned(),
                rebasing: Default::default(),
                wake: Notify::new(),
                shutdown: CancellationToken::new(),
                starting: TaskTracker::new(),
            }),
        })
    }

    /// Continue what a previous run left unfinished, then keep the queue going.
    pub fn start(&self) {
        let weak = Arc::downgrade(&self.inner);
        let cancel = self.inner.shutdown.clone();
        let (work, stop) = (self.clone(), cancel.clone());
        // Offline, this waits; other repositories' queues don't.
        tokio::spawn(async move {
            tokio::select! {
                _ = stop.cancelled() => {}
                _ = work.resume_restacks() => {}
            }
        });
        tokio::spawn(async move {
            let mut schedule = queue::Schedule::default();
            loop {
                let Some(inner) = weak.upgrade() else { return };
                let work = Self { inner };
                tokio::select! {
                    // Dropping a step midway is what a restart looks like.
                    _ = cancel.cancelled() => return,
                    _ = work.advance_queues(&mut schedule) => {}
                }
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    _ = async {
                        work.follow_chats().await;
                        work.withdraw(&mut schedule).await;
                    } => {}
                }
                if let Err(error) = work.change(|state| state.expire(crate::now_ms())) {
                    tracing::warn!(%error, "finished queue entries not cleared");
                }
                let idle = {
                    let state = &work.store().state;
                    !state.queue.iter().any(store::Queued::active)
                        && !state.restacks.iter().any(store::Restacking::handed_over)
                        && state.leaving.is_empty()
                };
                let nap = Duration::from_secs(if idle { 60 } else { 2 });
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    _ = work.inner.wake.notified() => schedule.clear(),
                    _ = tokio::time::sleep(nap) => {}
                }
            }
        });
    }

    pub fn shutdown(&self) {
        self.inner.shutdown.cancel();
    }

    /// After [`Self::shutdown`]: let a pull request being started get its chat,
    /// for as long as closing can wait.
    pub async fn finish_starting(&self) {
        self.inner.starting.close();
        let started = self.inner.starting.wait();
        if tokio::time::timeout(STARTING_GRACE, started).await.is_err() {
            tracing::warn!("closing while a stacked pull request is still being started");
        }
    }

    pub fn subscribe(&self) -> watch::Receiver<PullRequestFlows> {
        self.inner.updates.subscribe()
    }

    pub async fn handle(&self, method: &str, params: Value) -> Result<Value, EngineError> {
        fn parse<T: serde::de::DeserializeOwned>(params: Value) -> Result<T, EngineError> {
            serde_json::from_value(params).map_err(other)
        }
        fn reply(value: impl serde::Serialize) -> Result<Value, EngineError> {
            serde_json::to_value(value).map_err(other)
        }
        match method {
            methods::GET_PULL_REQUEST_STACK => reply(
                self.stack(&parse::<PullRequestRequest>(params)?.url)
                    .await?,
            ),
            methods::START_STACKED_PULL_REQUEST => {
                let request: StartStackedPullRequest = parse(params)?;
                // A lost caller must not leave a branch without its chat.
                let work = self.clone();
                reply(
                    self.inner
                        .starting
                        .spawn(async move { work.start_on_top(request).await })
                        .await
                        .map_err(other)??,
                )
            }
            methods::RESTACK_PULL_REQUESTS => reply(self.restack(parse(params)?).await?),
            methods::MERGE_PULL_REQUEST_STACK => reply(
                self.merge_stack(parse::<MergeQueueRequest>(params)?)
                    .await?,
            ),
            methods::ADD_TO_MERGE_QUEUE => {
                reply(self.enqueue(parse::<MergeQueueRequest>(params)?).await?)
            }
            methods::REMOVE_FROM_MERGE_QUEUE => {
                self.dequeue(&parse::<PullRequestRequest>(params)?.url)
                    .await?;
                reply(serde_json::json!({ "ok": true }))
            }
            _ => Err(other("Unknown pull request operation.")),
        }
    }

    fn store(&self) -> MutexGuard<'_, Store> {
        self.inner.store.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Change the saved state, then tell every client.
    fn change<T>(&self, update: impl FnOnce(&mut State) -> T) -> Result<T, EngineError> {
        let mut store = self.store();
        let mut next = store.state.clone();
        let result = update(&mut next);
        if store.commit(next)? {
            let next = published(&store.state);
            self.inner.updates.send_if_modified(|current| {
                let changed = *current != next;
                *current = next;
                changed
            });
        }
        Ok(result)
    }

    /// A checkout of `repository` on this computer to run Git in.
    async fn checkout(
        &self,
        repository: &str,
        chat: Option<&str>,
    ) -> Result<git::Repository, EngineError> {
        for root in self.inner.host.roots(chat) {
            if let Some(remote) = self.inner.github.flow_remote(&root, repository).await {
                let common = crate::git_workspace::text(
                    &root,
                    &["rev-parse", "--path-format=absolute", "--git-common-dir"],
                )
                .await?;
                // The main checkout, whichever worktree the chat is in.
                let common = PathBuf::from(common);
                let root = match common.parent() {
                    Some(parent) if common.ends_with(".git") => parent.to_owned(),
                    _ => root,
                };
                return Ok(git::Repository::new(
                    root,
                    remote,
                    self.inner.data_dir.join("restack-worktree"),
                ));
            }
        }
        Err(other(format!(
            "{repository} isn't on this computer. Add it as a project first."
        )))
    }
}

/// `owner/name` and number of a pull request link, with its canonical form.
fn parts(url: &str) -> Result<(String, String, u64), ChangeRequestError> {
    let url = validated_pull_request_url(url)?;
    let (owner, name, number) =
        parse_pr_url_parts(&url).ok_or(ChangeRequestError::UnsupportedRepository)?;
    Ok((url, format!("{owner}/{name}"), number))
}

fn published(state: &State) -> PullRequestFlows {
    let shown = |entry: &store::Queued| MergeQueueEntry {
        head_ref_oid: entry.head.clone(),
        ..entry.view.clone()
    };
    let mut queue = Vec::new();
    let mut places: std::collections::HashMap<String, usize> = Default::default();
    for entry in state.queue.iter().filter(|e| e.active()) {
        let place = places
            .entry(entry.view.repository.to_ascii_lowercase())
            .or_default();
        *place += 1;
        let mut view = shown(entry);
        // GitHub's own queue also holds pull requests this engine didn't add.
        view.position = view.position.or(Some(*place));
        queue.push(view);
    }
    let mut finished: Vec<_> = state.queue.iter().filter(|e| !e.active()).collect();
    finished.sort_by_key(|e| std::cmp::Reverse(e.view.updated_at));
    queue.extend(finished.into_iter().map(|e| {
        let mut view = shown(e);
        view.position = None;
        view
    }));
    PullRequestFlows {
        restacks: state.restacks.iter().map(|r| r.view.clone()).collect(),
        queue,
    }
}
