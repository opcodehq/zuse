//! The merge queue: one pull request at a time per repository, each brought up
//! to date with the base and green there before it merges.
use super::{
    PullRequestWork, other, parts,
    stack::{Below, Placed},
    store::Queued,
};
use crate::EngineError;
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};
use tokio::time::Instant;
use zuse_protocol::{
    ChangeRequestDetail,
    change_request_assessment::{CiState, check_failed, check_status},
    pull_request_flows::{
        MergeQueueEntry, MergeQueueRequest, MergeQueueState as State, MergeService,
        PullRequestStackEntry,
    },
};

const POLL: Duration = Duration::from_secs(15);
const SOON: Duration = Duration::from_secs(4);
const MAX_BACKOFF: Duration = Duration::from_secs(5 * 60);
/// GitHub takes a moment to register a new commit's checks and mergeability.
const SETTLE_MS: i64 = 30_000;
/// Checks ran before, but nothing started for the updated commit.
const NO_CHECKS_MS: i64 = 15 * 60_000;
/// GitHub rebases the rest of its own stacks after a merge.
const GITHUB_REBASE_MS: i64 = 90_000;
/// How long a merge or update may stay unconfirmed.
const CONFIRM_MS: i64 = 5 * 60_000;

/// When each entry is next worth looking at. Not saved: a restart looks now.
#[derive(Default)]
pub(super) struct Schedule(HashMap<String, (Instant, u32)>);

impl Schedule {
    pub fn clear(&mut self) {
        self.0.clear();
    }

    fn due(&self, id: &str) -> bool {
        self.0.get(id).is_none_or(|(at, _)| Instant::now() >= *at)
    }

    fn after(&mut self, id: &str, delay: Duration) {
        self.0.insert(id.to_owned(), (Instant::now() + delay, 0));
    }

    fn failed(&mut self, id: &str) {
        let failures = self.0.get(id).map_or(0, |(_, n)| *n).saturating_add(1);
        let delay = POLL
            .saturating_mul(1 << failures.min(5))
            .min(MAX_BACKOFF);
        self.0
            .insert(id.to_owned(), (Instant::now() + delay, failures));
    }
}

/// What the queue does after looking at an entry.
pub(super) enum Next {
    /// It holds its place; look again later.
    Hold(Duration),
    /// It can't merge without a person, so the next one may go first.
    Pass(Duration),
    Finished,
}

fn failed_checks(detail: &ChangeRequestDetail) -> String {
    let names: Vec<&str> = detail
        .status_check_rollup
        .iter()
        .filter(|check| check_failed(&check_status(check)))
        .map(|check| {
            if check.name.is_empty() {
                check.context.as_str()
            } else {
                check.name.as_str()
            }
        })
        .collect();
    match names.as_slice() {
        [] => "Checks failed.".into(),
        [one] => format!("{one} failed."),
        [one, two] => format!("{one} and {two} failed."),
        [one, rest @ ..] => format!("{one} and {} other checks failed.", rest.len()),
    }
}

/// GitHub refused because something moved, not because it can't merge.
fn moved(reason: &str) -> bool {
    let reason = reason.to_ascii_lowercase();
    ["base branch was modified", "head branch was modified", "head sha", "still merging"]
        .iter()
        .any(|part| reason.contains(part))
}

impl PullRequestWork {
    fn entry(
        &self,
        detail: &ChangeRequestDetail,
        request: &MergeQueueRequest,
        service: MergeService,
    ) -> Result<Queued, EngineError> {
        let (url, repository, number) = parts(&detail.url).map_err(other)?;
        let now = crate::now_ms();
        Ok(Queued {
            view: MergeQueueEntry {
                url,
                repository,
                number,
                title: detail.title.clone(),
                state: State::Queued,
                position: None,
                reason: None,
                method: request.method,
                service,
                stack: None,
                added_at: now,
                updated_at: now,
            },
            id: crate::new_id(),
            chat_id: request.chat_id.clone(),
            parent: None,
            trunk: detail.base_ref_name.clone(),
            landed: None,
            head: detail.head_ref_oid.clone(),
            head_since: now,
            had_checks: has_checks(detail),
            updating: None,
            merging: None,
            entered: false,
            missing: 0,
        })
    }

    async fn service(&self, url: &str) -> Result<MergeService, EngineError> {
        let queue = self.inner.github.flow_queue(url).await.map_err(other)?;
        Ok(if queue.enabled {
            MergeService::Github
        } else {
            MergeService::Zuse
        })
    }

    /// Merge one pull request when its turn comes and it is ready.
    pub(super) async fn enqueue(
        &self,
        request: MergeQueueRequest,
    ) -> Result<MergeQueueEntry, EngineError> {
        let (url, repository, number) = parts(&request.url).map_err(other)?;
        let detail = self.inner.github.flow_detail(&url).await.map_err(other)?;
        if !detail.state.eq_ignore_ascii_case("open") {
            return Err(other("Only an open pull request can be queued."));
        }
        if detail.is_draft {
            return Err(other("Mark it ready for review first."));
        }
        let mut entry = self.entry(&detail, &request, self.service(&url).await?)?;
        let below = self
            .below(&repository, &stack_entry(&detail), &[])
            .await?;
        if let Some(closed) = below.closed {
            return Err(other(format!(
                "Its base branch belongs to #{closed}, which was closed."
            )));
        }
        if !below.trunk {
            let parent = below.parent.unwrap_or_default();
            let store = self.store();
            let Some(queued) = store
                .state
                .active(&repository)
                .find(|q| q.view.number == parent)
            else {
                return Err(other(format!(
                    "It is stacked on #{parent}. Queue #{parent} first, or merge the stack."
                )));
            };
            entry.parent = Some(parent);
            entry.trunk = queued.trunk.clone();
        } else {
            entry.trunk = below.base;
        }
        self.change(|state| {
            if let Some(queued) = state.active(&repository).find(|q| q.view.number == number) {
                return queued.view.clone();
            }
            state.queue.retain(|q| q.view.url != entry.view.url);
            state.queue.push(entry.clone());
            entry.view.clone()
        })?;
        self.inner.wake.notify_one();
        self.queued(&url)
    }

    /// Queue every pull request of a stack, bottom first.
    pub(super) async fn merge_stack(
        &self,
        request: MergeQueueRequest,
    ) -> Result<Vec<MergeQueueEntry>, EngineError> {
        let stack = self.stack(&request.url).await?;
        let github = &self.inner.github;
        if stack.entries.len() < 2 {
            return Err(other("This pull request isn't part of a stack."));
        }
        let bottom = stack.entries.last().expect("checked above");
        if let Some(closed) = self
            .below(&stack.repository, bottom, &stack.entries)
            .await?
            .closed
        {
            return Err(other(format!(
                "The base branch of #{} belongs to #{closed}, which was closed.",
                bottom.number
            )));
        }
        let group = crate::new_id();
        let mut entries = Vec::new();
        for pr in stack.entries.iter().rev() {
            let detail = github.flow_detail(&pr.url).await.map_err(other)?;
            let mut entry = self.entry(&detail, &request, stack.merge_service)?;
            entry.view.stack = Some(group.clone());
            entry.trunk = stack.base.clone();
            entry.parent = entries.last().map(|below: &Queued| below.view.number);
            entries.push(entry);
        }
        self.change(|state| {
            for entry in entries {
                if let Some(queued) = state.queue.iter_mut().find(|q| {
                    q.active() && q.view.url == entry.view.url
                }) {
                    queued.view.stack = entry.view.stack;
                    continue;
                }
                state.queue.retain(|q| q.view.url != entry.view.url);
                state.queue.push(entry);
            }
        })?;
        self.inner.wake.notify_one();
        Ok(self
            .inner
            .updates
            .borrow()
            .queue
            .iter()
            .filter(|entry| entry.stack.as_deref() == Some(group.as_str()))
            .cloned()
            .collect())
    }

    fn queued(&self, url: &str) -> Result<MergeQueueEntry, EngineError> {
        self.inner
            .updates
            .borrow()
            .queued(url)
            .cloned()
            .ok_or_else(|| other("It left the queue."))
    }

    /// Take a pull request out, or clear its finished entry.
    pub(super) async fn dequeue(&self, url: &str) -> Result<(), EngineError> {
        let (url, _, _) = parts(url).map_err(other)?;
        let entry = self
            .store()
            .state
            .queue
            .iter()
            .find(|q| q.view.url == url)
            .cloned();
        let Some(entry) = entry else { return Ok(()) };
        if entry.active() {
            match entry.view.service {
                MergeService::Zuse if entry.view.state == State::Merging => {
                    return Err(other("It is already merging."));
                }
                MergeService::Github if entry.merging.is_some() => {
                    if let Some(reason) =
                        self.inner.github.flow_dequeue(&url).await.map_err(other)?
                    {
                        return Err(other(reason));
                    }
                }
                _ => {}
            }
        }
        self.change(|state| state.queue.retain(|q| q.id != entry.id))?;
        self.inner.wake.notify_one();
        Ok(())
    }

    /// Change one entry unless it left the queue meanwhile.
    fn update(&self, entry: &Queued, update: impl FnOnce(&mut Queued)) -> bool {
        self.change(|state| {
            let Some(saved) = state
                .queue
                .iter_mut()
                .find(|q| q.id == entry.id && q.active())
            else {
                return false;
            };
            let before = saved.view.clone();
            update(saved);
            if saved.view != before {
                saved.view.updated_at = crate::now_ms();
            }
            true
        })
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "merge queue not saved");
            false
        })
    }

    fn show(&self, entry: &Queued, state: State, reason: Option<&str>) -> bool {
        self.update(entry, |saved| {
            saved.view.state = state;
            saved.view.reason = reason.map(str::to_owned);
        })
    }

    fn drop_out(&self, entry: &Queued, reason: impl Into<String>) -> Next {
        let reason = reason.into();
        self.show(entry, State::Removed, Some(&reason));
        Next::Finished
    }

    fn landed(&self, entry: &Queued) -> Next {
        if let Err(error) = self.change(|state| state.landed(&entry.id)) {
            tracing::warn!(%error, "merged pull request not recorded");
        }
        Next::Finished
    }

    /// Move every repository's queue on by at most one step per entry.
    pub(super) async fn advance_queues(&self, schedule: &mut Schedule) {
        let entries: Vec<Queued> = self
            .store()
            .state
            .queue
            .iter()
            .filter(|q| q.active())
            .cloned()
            .collect();
        let mut held: HashSet<String> = HashSet::new();
        for entry in entries {
            let repository = entry.view.repository.to_ascii_lowercase();
            let own = entry.view.service == MergeService::Zuse;
            // Wait for the one below; it moves this one on when it merges.
            if entry.parent.is_some() || (own && held.contains(&repository)) {
                continue;
            }
            if !schedule.due(&entry.id) {
                if own && entry.view.state != State::WaitingForReview {
                    held.insert(repository);
                }
                continue;
            }
            match self.advance(&entry).await {
                Ok(Next::Hold(delay)) => {
                    schedule.after(&entry.id, delay);
                    if own {
                        held.insert(repository);
                    }
                }
                Ok(Next::Pass(delay)) => schedule.after(&entry.id, delay),
                Ok(Next::Finished) => {
                    // The next one starts on the coming pass, from saved state.
                    self.inner.github.flow_forget(&repository).await;
                    held.insert(repository);
                }
                Err(error) => {
                    // GitHub or the network, not the pull request: keep its
                    // place, say so, and try again.
                    let reason = error.to_string();
                    self.update(&entry, |saved| saved.view.reason = Some(reason));
                    schedule.failed(&entry.id);
                    if own {
                        held.insert(repository);
                    }
                }
            }
        }
    }

    /// Look at one entry as GitHub has it now, and take its next step.
    pub(super) async fn advance(&self, entry: &Queued) -> Result<Next, EngineError> {
        let github = &self.inner.github;
        let detail = github.flow_detail(&entry.view.url).await.map_err(other)?;
        let state = detail.state.to_ascii_uppercase();
        if state == "MERGED" {
            return Ok(self.landed(entry));
        }
        if state == "CLOSED" {
            return Ok(self.drop_out(entry, "It was closed without merging."));
        }
        if detail.is_draft {
            return Ok(self.drop_out(entry, "It is a draft."));
        }
        let now = crate::now_ms();
        let mut entry = entry.clone();
        if entry.head != detail.head_ref_oid {
            entry.head = detail.head_ref_oid.clone();
            entry.head_since = now;
            entry.updating = None;
            entry.merging = entry.merging.filter(|_| entry.view.service == MergeService::Github);
        }
        entry.had_checks |= has_checks(&detail);
        entry.view.title = detail.title.clone();
        if entry.view.reason.is_some() && entry.view.state != State::Updating {
            // Whatever it was waiting on is looked at again below.
            entry.view.reason = None;
        }
        let looked = entry.clone();
        if !self.update(&entry, |saved| *saved = looked) {
            return Ok(Next::Finished);
        }

        if entry.view.service == MergeService::Github && entry.merging.is_some() {
            return self.follow_github(&entry).await;
        }
        if let Some((sent, at)) = &entry.merging
            && *sent == detail.head_ref_oid
        {
            // The request may still land; ask again only once it clearly didn't.
            if now - at < CONFIRM_MS {
                return Ok(Next::Hold(SOON));
            }
            return Ok(self.drop_out(&entry, "GitHub didn't confirm the merge."));
        }

        let trunk = entry.trunk.clone();
        let own = stack_entry(&detail);
        let repository = entry.view.repository.clone();
        let behind = github
            .flow_compare(&repository, &trunk, &detail.head_ref_oid)
            .await
            .map_err(other)?
            .behind
            > 0;
        let displaced = detail.base_ref_name != trunk;
        if let Some((parent, at)) = entry.landed
            && (displaced || behind)
        {
            return self.move_onto_trunk(&entry, &own, parent, at).await;
        }
        if displaced {
            return Ok(self.drop_out(
                &entry,
                format!("Its base changed to {}.", detail.base_ref_name),
            ));
        }
        match detail.review_decision.to_ascii_uppercase().as_str() {
            "CHANGES_REQUESTED" => {
                return Ok(self.drop_out(&entry, "A reviewer requested changes."));
            }
            "REVIEW_REQUIRED" => {
                self.show(&entry, State::WaitingForReview, None);
                return Ok(Next::Pass(POLL * 2));
            }
            _ => {}
        }
        if detail.mergeable.eq_ignore_ascii_case("CONFLICTING") {
            return Ok(self.drop_out(&entry, format!("It conflicts with {trunk}.")));
        }
        if detail.ci.state == CiState::Failed {
            return Ok(self.drop_out(&entry, failed_checks(&detail)));
        }
        // GitHub's queue tests each one on the latest base by itself.
        if entry.view.service == MergeService::Github {
            return self.join_github(&entry).await;
        }
        if behind {
            return self.bring_up_to_date(&entry, &trunk).await;
        }
        match detail.ci.state {
            CiState::Pending => {
                self.show(&entry, State::WaitingForChecks, None);
                return Ok(Next::Hold(POLL));
            }
            CiState::NoChecks | CiState::Unknown => {
                let age = now - entry.head_since;
                if entry.had_checks && age >= NO_CHECKS_MS {
                    return Ok(
                        self.drop_out(&entry, "No checks started for its latest commit.")
                    );
                }
                if entry.had_checks || age < SETTLE_MS {
                    self.show(&entry, State::WaitingForChecks, None);
                    return Ok(Next::Hold(SOON));
                }
            }
            _ => {}
        }
        if !detail.mergeable.eq_ignore_ascii_case("MERGEABLE") && now - entry.head_since < SETTLE_MS
        {
            return Ok(Next::Hold(SOON));
        }
        self.merge(&entry).await
    }

    async fn merge(&self, entry: &Queued) -> Result<Next, EngineError> {
        // Saved first: after a restart the pull request itself says whether
        // this request landed.
        if !self.update(entry, |saved| {
            saved.view.state = State::Merging;
            saved.merging = Some((entry.head.clone(), crate::now_ms()));
        }) {
            return Ok(Next::Finished);
        }
        let github = &self.inner.github;
        let result = github
            .flow_merge(&entry.view.url, entry.view.method, &entry.head)
            .await;
        match result {
            Ok(Some(reason)) if moved(&reason) => {
                self.update(entry, |saved| {
                    if !reason.to_ascii_lowercase().contains("still merging") {
                        saved.merging = None;
                        saved.view.state = State::Queued;
                    }
                });
                Ok(Next::Hold(SOON))
            }
            Ok(Some(reason)) => Ok(self.drop_out(entry, reason)),
            // Accepted, or no receipt: what GitHub shows next decides.
            Ok(None) | Err(_) => {
                match github.flow_detail(&entry.view.url).await {
                    Ok(detail) if detail.state.eq_ignore_ascii_case("merged") => {
                        Ok(self.landed(entry))
                    }
                    _ => Ok(Next::Hold(SOON)),
                }
            }
        }
    }

    async fn bring_up_to_date(&self, entry: &Queued, trunk: &str) -> Result<Next, EngineError> {
        if entry.updating.as_deref() == Some(entry.head.as_str()) {
            // Requested; GitHub hasn't shown the new commit yet.
            if crate::now_ms() - entry.view.updated_at < CONFIRM_MS {
                return Ok(Next::Hold(SOON));
            }
            return Ok(self.drop_out(entry, format!("GitHub couldn't update it with {trunk}.")));
        }
        if !self.update(entry, |saved| {
            saved.view.state = State::Updating;
            saved.view.reason = None;
            saved.updating = Some(entry.head.clone());
        }) {
            return Ok(Next::Finished);
        }
        // A stack has to stay linear for GitHub to merge it.
        let rebase = entry.view.stack.is_some() || entry.landed.is_some();
        let refused = self
            .inner
            .github
            .flow_update_branch(&entry.view.url, rebase)
            .await;
        match refused {
            Ok(None) => Ok(Next::Hold(SOON)),
            Ok(Some(reason)) if reason.to_ascii_lowercase().contains("conflict") => {
                Ok(self.drop_out(entry, format!("It conflicts with {trunk}.")))
            }
            Ok(Some(reason)) => Ok(self.drop_out(entry, reason)),
            Err(error) => {
                self.update(entry, |saved| saved.updating = None);
                Err(other(error))
            }
        }
    }

    /// The one below merged: drop its commits from this one and put it on the
    /// trunk, the way a restack does.
    async fn move_onto_trunk(
        &self,
        entry: &Queued,
        own: &PullRequestStackEntry,
        parent: u64,
        landed_at: i64,
    ) -> Result<Next, EngineError> {
        let github = &self.inner.github;
        let repository = &entry.view.repository;
        self.show(entry, State::Updating, None);
        let linked = github
            .flow_pull(repository, entry.view.number)
            .await
            .map_err(other)?
            .stack
            .is_some();
        if linked && crate::now_ms() - landed_at < GITHUB_REBASE_MS {
            return Ok(Next::Hold(SOON));
        }
        let below = Below {
            parent: Some(parent),
            base: entry.trunk.clone(),
            trunk: true,
            closed: None,
        };
        let checkout = match self.checkout(repository, entry.chat_id.as_deref()).await {
            Ok(checkout) => checkout,
            Err(error) => return Ok(self.drop_out(entry, error.to_string())),
        };
        match self
            .place(&checkout, repository, own, &below, true)
            .await?
        {
            Placed::Unchanged | Placed::Moved => {
                github.flow_forget(repository).await;
                Ok(Next::Hold(SOON))
            }
            Placed::Busy(reason) => {
                self.show(entry, State::Updating, Some(&reason));
                Ok(Next::Hold(POLL))
            }
            Placed::Stopped(reason) => Ok(self.drop_out(entry, reason)),
            Placed::Conflict {
                files,
                onto,
                old_base,
            } => {
                let (message, _) = self
                    .hand_over(&checkout, own, &below, &files, &onto, &old_base)
                    .await;
                Ok(self.drop_out(entry, message))
            }
        }
    }

    async fn join_github(&self, entry: &Queued) -> Result<Next, EngineError> {
        if !self.update(entry, |saved| {
            saved.merging = Some((entry.head.clone(), crate::now_ms()));
        }) {
            return Ok(Next::Finished);
        }
        match self
            .inner
            .github
            .flow_enqueue(&entry.view.url, entry.view.method, &entry.head)
            .await
        {
            Ok(Some(reason)) if !moved(&reason) => Ok(self.drop_out(entry, reason)),
            _ => Ok(Next::Pass(SOON)),
        }
    }

    /// GitHub merges it; mirror where it is.
    async fn follow_github(&self, entry: &Queued) -> Result<Next, EngineError> {
        let queue = self
            .inner
            .github
            .flow_queue(&entry.view.url)
            .await
            .map_err(other)?;
        let state = match &queue.entry {
            Some((state, _)) => match state.as_str() {
                "AWAITING_CHECKS" => State::WaitingForChecks,
                "MERGEABLE" | "LOCKED" => State::Merging,
                _ => State::Queued,
            },
            // GitHub adds it by itself once its own checks pass.
            None if queue.auto_merge => State::WaitingForChecks,
            None => {
                let sent = entry.merging.as_ref().map_or(0, |(_, at)| *at);
                let misses = entry.missing + 1;
                // It leaves the queue a moment before it shows as merged.
                if misses >= 3 && (entry.entered || crate::now_ms() - sent > SETTLE_MS) {
                    return Ok(
                        self.drop_out(entry, "GitHub took it out of its merge queue.")
                    );
                }
                self.update(entry, |saved| saved.missing = misses);
                return Ok(Next::Pass(SOON));
            }
        };
        self.update(entry, |saved| {
            saved.entered = true;
            saved.missing = 0;
            saved.view.state = state;
            saved.view.position = queue.entry.and_then(|(_, position)| position);
        });
        Ok(Next::Pass(POLL))
    }
}

fn has_checks(detail: &ChangeRequestDetail) -> bool {
    !matches!(detail.ci.state, CiState::NoChecks | CiState::Unknown)
}

fn stack_entry(detail: &ChangeRequestDetail) -> PullRequestStackEntry {
    PullRequestStackEntry {
        number: detail.number,
        title: detail.title.clone(),
        url: detail.url.clone(),
        head_ref_name: detail.head_ref_name.clone(),
        base_ref_name: detail.base_ref_name.clone(),
        is_draft: detail.is_draft,
        needs_restack: None,
    }
}
