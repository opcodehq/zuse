//! Continuing a review that was started on GitHub. Its comments become drafts
//! here before they are deleted there, and keep their ids, so being
//! interrupted in between leaves none out and doubles none.
use super::super::review_threads::PENDING;
use super::{
    Open, PullRequestReviews,
    anchor::{Anchor, Patch},
    github::{Pending, problem},
    store::{Place, Saved},
};
use crate::EngineError;
use zuse_protocol::{
    ChangeRequestReviewThread,
    code_review::FindingSide,
    pull_request_review::{ReviewProblem, ReviewProblemKind},
};

impl PullRequestReviews {
    pub(super) async fn import(&self, open: &Open) -> Result<Option<ReviewProblem>, EngineError> {
        let github = &self.inner.github;
        let _gate = open.gate.lock().await;
        let context = match self.read(open).await {
            Ok(context) => context,
            Err(failure) => return Ok(Some(failure.problem())),
        };
        let offline = || Ok(Some(problem(ReviewProblemKind::Offline)));
        let Some(patch) = self.patch(open, &context.head, &context.base).await else {
            return offline();
        };
        // GitHub has no way to take a review only if it is still the same one,
        // so what gets deleted is read last, right before that.
        let (head, base) = (context.head, context.base);
        let context = match github.review_context(&open.url).await {
            Ok(context) => context,
            Err(failure) => return Ok(Some(failure.problem())),
        };
        if (&context.head, &context.base) != (&head, &base) {
            return offline();
        }
        let saved = self.saved(open)?;
        let Some(pending) = context.pending.filter(|pending| saved.is_foreign(pending)) else {
            return Ok(None);
        };
        let Ok(threads) = github.fetch_review_threads(&open.url).await else {
            return offline();
        };
        let found = drafts(&threads, &patch, &head, &base);
        let count: usize = found.iter().map(|found| found.comments).sum();
        if count != pending.comments as usize {
            // GitHub is still catching up with itself; deleting now would lose some.
            return offline();
        }
        self.change(open, |saved| adopt(saved, found, &pending))?;
        if let Err(failure) = github.delete_review(&pending.id).await {
            return Ok(Some(failure.problem()));
        }
        if let Some(context) = &mut self.known(open).context {
            context.pending = None;
        }
        self.change(open, |_| ())?;
        github.retire_pull_request(&open.url).await;
        Ok(None)
    }
}

struct Found {
    id: String,
    body: String,
    place: Place,
    misplaced: bool,
    /// How many comments on GitHub it stands for.
    comments: usize,
}

fn drafts(
    threads: &[ChangeRequestReviewThread],
    patch: &Patch,
    head: &str,
    base: &str,
) -> Vec<Found> {
    let mut found = Vec::new();
    for thread in threads {
        let pending: Vec<_> = thread
            .comments
            .iter()
            .filter(|comment| comment.state == PENDING && comment.viewer_did_author)
            .collect();
        let Some(first) = pending.first() else {
            continue;
        };
        // More than one comment on lines nobody else has seen is one comment.
        let body = pending
            .iter()
            .map(|comment| comment.body.trim())
            .collect::<Vec<_>>()
            .join("\n\n");
        let new_thread = thread.comments.first().is_some_and(|c| c.id == first.id);
        let (place, misplaced) = if new_thread {
            let side = match thread.diff_side.as_str() {
                "LEFT" => FindingSide::Old,
                _ => FindingSide::New,
            };
            let line = |line: Option<u64>| line.and_then(|line| u32::try_from(line).ok());
            let last = line(thread.line);
            let start = line(thread.start_line).or(last);
            let anchor = start
                .zip(last)
                .and_then(|(start, last)| patch.anchor(&thread.path, side, start, last));
            let misplaced = anchor.is_none();
            let anchor = anchor.unwrap_or_else(|| {
                let last = last.or(line(thread.original_line)).unwrap_or(1);
                let start = start.or(line(thread.original_start_line)).unwrap_or(last);
                Anchor::unread(thread.path.clone(), side, start, last)
            });
            let place = Place::Lines {
                anchor,
                head: head.to_owned(),
                base: base.to_owned(),
            };
            (place, misplaced)
        } else {
            let thread = thread.id.clone();
            (Place::Reply { thread }, false)
        };
        found.push(Found {
            id: first.id.clone(),
            body,
            place,
            misplaced,
            comments: pending.len(),
        });
    }
    found
}

fn adopt(saved: &mut Saved, found: Vec<Found>, pending: &Pending) {
    for found in found {
        // An earlier try got this far, and it may have been changed or deleted
        // here since.
        let known = saved.drafts.iter().any(|draft| draft.id == found.id);
        if !known && !saved.gone.contains(&found.id) {
            saved.drafts.push(super::Draft {
                id: found.id,
                body: found.body,
                place: found.place,
                misplaced: found.misplaced,
            });
        }
    }
    let summary = pending.body.trim();
    if !saved.summary.contains(summary) {
        saved.summary = format!("{}\n\n{summary}", saved.summary.trim_end())
            .trim_start()
            .to_owned();
    }
    saved.touch();
}
