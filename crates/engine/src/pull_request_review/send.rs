//! Posting a review so that it arrives once or not at all. The comments are
//! first put in a review only its author can see; publishing that one is the
//! only step anybody else notices, and GitHub does it at most once. After a
//! lost answer, asking what became of it is enough to go on.
use super::{
    Open, PullRequestReviews,
    github::{Comment, Context, Failure, ReviewState, problem},
    other,
    store::{Draft, Place, Saved},
};
use crate::EngineError;
use std::time::Duration;
use zuse_protocol::pull_request_review::{
    ReviewProblem, ReviewProblemKind as Kind, ReviewSend, ReviewVerdict, SendPullRequestReview,
};

/// Waits before asking again whether a review arrived.
const LOOK_AGAIN: [Duration; 4] = [
    Duration::ZERO,
    Duration::from_secs(1),
    Duration::from_secs(3),
    Duration::from_secs(6),
];

impl PullRequestReviews {
    pub(super) async fn send(
        &self,
        open: &Open,
        request: SendPullRequestReview,
    ) -> Result<Option<ReviewProblem>, EngineError> {
        // Pressed again while the first press is still at work.
        let Ok(_pressed) = open.pressed.try_lock() else {
            return Ok(None);
        };
        let _gate = open.gate.lock().await;
        if self.settle(open).await.is_err() {
            return Ok(self.saved(open)?.problem);
        }
        let (verdict, drafts) = match self.chosen(open, &request.what)? {
            Chosen::Nothing => return Ok(None),
            Chosen::Refused(kind) => {
                return self.change(open, |saved| {
                    saved.problem = Some(problem(kind));
                    saved.problem.clone()
                });
            }
            Chosen::Comments(verdict, drafts) => (verdict, drafts),
        };
        let attempt = self.change(open, |saved| saved.begin(verdict, drafts))?;
        let sent = match self.prepare(open, &attempt, &request.head_ref_oid).await {
            Ok(review) => self.publish(open, &attempt, &review).await,
            Err(failure) => Err(failure),
        };
        match sent {
            Ok(url) => {
                self.change(open, |saved| saved.delivered(&attempt, url))?;
                self.inner.github.retire_pull_request(&open.url).await;
                Ok(None)
            }
            Err(Failure::Not(why)) => {
                self.give_back(open, &attempt, why.clone()).await?;
                Ok(Some(why))
            }
            Err(Failure::Unknown) => {
                let mut saved = self.saved(open)?;
                let submitted = saved.attempt(&attempt).is_some_and(|s| s.submitted);
                let why = if submitted {
                    let why = problem(Kind::Unconfirmed);
                    self.change(open, |saved| saved.unconfirmed(&attempt, why.clone()))?;
                    why
                } else {
                    let why = problem(Kind::Interrupted);
                    self.give_back(open, &attempt, why.clone()).await?;
                    why
                };
                Ok(Some(why))
            }
        }
    }

    /// Finish an attempt that was cut short, without posting anything: find
    /// out whether it arrived, and take back what didn't. Fails when GitHub
    /// can't say yet. Needs the gate.
    pub(super) async fn settle(&self, open: &Open) -> Result<(), Failure> {
        let saved = self.saved(open).map_err(|_| Failure::Unknown)?;
        let kept = |_: EngineError| Failure::Unknown;
        let Some(sending) = saved.sending else {
            if saved.leftover.is_some() {
                self.take_back(open).await;
            }
            return Ok(());
        };
        let why = problem(Kind::Interrupted);
        let attempt = &sending.attempt;
        let Some(review) = sending.review.filter(|_| sending.submitted) else {
            return self.give_back(open, attempt, why).await.map_err(kept);
        };
        for _ in 0..2 {
            let state = self.inner.github.review_state(&review).await;
            match state {
                Ok(ReviewState::Sent { url }) => {
                    self.change(open, |saved| saved.delivered(attempt, url))
                        .map_err(kept)?;
                    self.inner.github.retire_pull_request(&open.url).await;
                    return Ok(());
                }
                Ok(ReviewState::Gone) => {
                    return self.give_back(open, attempt, why).await.map_err(kept);
                }
                Ok(ReviewState::Pending) => {
                    // GitHub doesn't delete one that was published after all,
                    // so deleting it answers the question too.
                    if self.inner.github.delete_review(&review).await.is_ok() {
                        return self
                            .change(open, |saved| {
                                saved.returned(attempt, why);
                                saved.leftover = None;
                            })
                            .map_err(kept);
                    }
                }
                Err(_) => break,
            }
        }
        self.change(open, |saved| {
            saved.unconfirmed(attempt, problem(Kind::Unconfirmed));
        })
        .map_err(kept)?;
        Err(Failure::Unknown)
    }

    fn chosen(&self, open: &Open, what: &ReviewSend) -> Result<Chosen, EngineError> {
        let saved = self.saved(open)?;
        match what {
            ReviewSend::Draft { id } => {
                let Some(draft) = saved.drafts.iter().find(|draft| draft.id == *id) else {
                    // It was sent by an earlier press.
                    return Ok(Chosen::Nothing);
                };
                if draft.body.trim().is_empty() {
                    return Err(other("Write a comment first."));
                }
                if draft.misplaced {
                    return Ok(Chosen::Refused(Kind::Misplaced));
                }
                Ok(Chosen::Comments(None, vec![id.clone()]))
            }
            ReviewSend::Review { verdict, revision } => {
                if saved.sent.is_some() && saved.sent_revision == *revision {
                    return Ok(Chosen::Nothing);
                }
                if saved.revision != *revision {
                    return Ok(Chosen::Refused(Kind::Changed));
                }
                let ready: Vec<_> = saved
                    .drafts
                    .iter()
                    .filter(|draft| !draft.misplaced && !draft.body.trim().is_empty())
                    .map(|draft| draft.id.clone())
                    .collect();
                if ready.is_empty()
                    && saved.summary.trim().is_empty()
                    && *verdict != ReviewVerdict::Approve
                {
                    return Err(other("Write a comment or a summary first."));
                }
                Ok(Chosen::Comments(Some(*verdict), ready))
            }
        }
    }

    /// Put everything in a review nobody else can see, and return its id.
    async fn prepare(&self, open: &Open, attempt: &str, head: &str) -> Result<String, Failure> {
        let github = &self.inner.github;
        let unwritten = |failure: Failure| Failure::Not(failure.problem());
        let context = self.read(open).await.map_err(unwritten)?;
        let saved = self.saved(open).map_err(|_| Failure::Unknown)?;
        let comments = allowed(&saved, &context, head)?;
        if let Some(pending) = &context.pending {
            if saved.is_foreign(pending) {
                return Err(Failure::new(Kind::StartedOnGithub));
            }
            github.delete_review(&pending.id).await.map_err(unwritten)?;
        }
        let review = github.start_review(&context.id, &context.head).await?;
        self.change(open, |saved| {
            let ours = saved.attempt(attempt).map(|sending| {
                sending.review = Some(review.clone());
            });
            // Ended meanwhile by another engine: this one is only in the way.
            saved.leftover = ours.is_none().then(|| review.clone());
            ours
        })
        .ok()
        .flatten()
        .ok_or(Failure::Unknown)?;
        let (ids, comments): (Vec<_>, Vec<_>) = comments.into_iter().unzip();
        let lost = github.fill_review(&review, &comments).await?;
        if lost.is_empty() {
            return Ok(review);
        }
        self.change(open, |saved| {
            for ix in lost {
                if let Some(draft) = saved.drafts.iter_mut().find(|draft| draft.id == ids[ix]) {
                    draft.misplaced = true;
                }
            }
        })
        .map_err(|_| Failure::Unknown)?;
        Err(Failure::new(Kind::Misplaced))
    }

    /// Publish a prepared review. Asking twice publishes it once.
    async fn publish(&self, open: &Open, attempt: &str, review: &str) -> Result<String, Failure> {
        let github = &self.inner.github;
        let sending = self
            .change(open, |saved| {
                let sending = saved.attempt(attempt)?;
                sending.submitted = true;
                Some(sending.clone())
            })
            .ok()
            .flatten()
            .ok_or(Failure::Unknown)?;
        let verdict = sending.view.verdict.unwrap_or(ReviewVerdict::Comment);
        match github
            .submit_review(review, verdict, &sending.summary)
            .await
        {
            Err(Failure::Unknown) => {}
            answer => return answer,
        }
        let mut refused = None;
        for wait in LOOK_AGAIN {
            tokio::time::sleep(wait).await;
            match github.review_state(review).await {
                Ok(ReviewState::Sent { url }) => return Ok(url),
                Ok(ReviewState::Gone) => return Err(Failure::new(Kind::Interrupted)),
                Ok(ReviewState::Pending) => {
                    if let Some(why) = refused {
                        return Err(Failure::Not(why));
                    }
                    match github
                        .submit_review(review, verdict, &sending.summary)
                        .await
                    {
                        Ok(url) => return Ok(url),
                        // Perhaps because the first try did arrive just now.
                        Err(Failure::Not(why)) => refused = Some(why),
                        Err(Failure::Unknown) => {}
                    }
                }
                Err(_) => {}
            }
        }
        Err(Failure::Unknown)
    }

    /// Nothing was published: make everything a draft again.
    async fn give_back(
        &self,
        open: &Open,
        attempt: &str,
        why: ReviewProblem,
    ) -> Result<(), EngineError> {
        self.change(open, |saved| saved.returned(attempt, why))?;
        self.take_back(open).await;
        Ok(())
    }

    /// Delete the unsent review an attempt left on GitHub. When that doesn't
    /// work now, the next look at this pull request tries again.
    async fn take_back(&self, open: &Open) {
        let Some(review) = self.saved(open).ok().and_then(|saved| saved.leftover) else {
            return;
        };
        let gone = match self.inner.github.delete_review(&review).await {
            Ok(()) => true,
            Err(_) => matches!(
                self.inner.github.review_state(&review).await,
                Ok(ReviewState::Gone | ReviewState::Sent { .. })
            ),
        };
        if gone && let Err(error) = self.change(open, |saved| saved.leftover = None) {
            tracing::warn!(%error, "unsent review not forgotten");
        }
    }
}

enum Chosen {
    Nothing,
    Refused(Kind),
    Comments(Option<ReviewVerdict>, Vec<String>),
}

/// The comments being sent, with their ids, when GitHub would take them now.
fn allowed(
    saved: &Saved,
    context: &Context,
    head: &str,
) -> Result<Vec<(String, Comment)>, Failure> {
    let sending = saved.sending.as_ref().ok_or(Failure::Unknown)?;
    let verdict = sending.view.verdict;
    let judges = verdict.is_some_and(|verdict| verdict != ReviewVerdict::Comment);
    if context.access.blocked.is_some() || (judges && context.access.verdict_blocked.is_some()) {
        return Err(Failure::new(Kind::NotAllowed));
    }
    let drafts: Vec<&Draft> = saved
        .drafts
        .iter()
        .filter(|draft| saved.is_sending(&draft.id))
        .collect();
    if context.head != head {
        return Err(Failure::new(Kind::NewCommits));
    }
    if drafts.iter().any(|draft| draft.misplaced) {
        return Err(Failure::new(Kind::Misplaced));
    }
    drafts
        .into_iter()
        .map(|draft| {
            let body = draft.body.clone();
            let comment = match &draft.place {
                // The changes couldn't be read, so where it belongs isn't known.
                Place::Lines { head, base, .. }
                    if *head != context.head || *base != context.base =>
                {
                    return Err(Failure::new(Kind::Offline));
                }
                Place::Lines { anchor, .. } => Comment::Lines {
                    body,
                    path: anchor.path.clone(),
                    side: anchor.side,
                    start: anchor.start,
                    line: anchor.line,
                },
                Place::Reply { thread } => Comment::Reply {
                    body,
                    thread: thread.clone(),
                },
            };
            Ok((draft.id.clone(), comment))
        })
        .collect()
}
