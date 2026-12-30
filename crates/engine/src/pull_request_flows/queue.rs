//! The merge queue: one pull request at a time per repository, each merged once
//! it is green and has no conflicts. A branch is only brought up to date with
//! the base where the repository insists on it.
use super::{
    PullRequestWork, other, parts,
    stack::{Below, Placed, RESTACKING, Stopped},
    store::{Queued, Restacking},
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
        PullRequestStackEntry, Restack, RestackItem, RestackState, RestackStep,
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
/// A request to GitHub's queue has arrived by then, or never will.
const LEAVING_MS: i64 = 2 * 60_000;
/// Merge requests sent for one entry before giving up on it.
const MERGE_TRIES: u32 = 5;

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
        let delay = POLL.saturating_mul(1 << failures.min(5)).min(MAX_BACKOFF);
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
        [] => "Checks failed".into(),
        [one] => format!("Check {one} failed"),
        [one, two] => format!("Checks {one} and {two} failed"),
        [one, rest @ ..] => format!("Check {one} and {} others failed", rest.len()),
    }
}

/// GitHub refused because something moved, not because it can't merge.
fn moved(reason: &str) -> bool {
    let reason = reason.to_ascii_lowercase();
    [
        "base branch was modified",
        "head branch was modified",
        "head sha",
        "still merging",
    ]
    .iter()
    .any(|part| reason.contains(part))
}

/// GitHub or the network failed, so this says nothing about the pull request.
fn unanswered(reason: &str) -> bool {
    let reason = reason.to_ascii_lowercase();
    [
        "http 500",
        "http 502",
        "http 503",
        "http 504",
        "something went wrong",
        "error connecting",
        "connection re",
        "timed out",
        "timeout",
        "no such host",
        "network is unreachable",
        "unexpected eof",
    ]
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
                head_ref_name: detail.head_ref_name.clone(),
                head_ref_oid: String::new(),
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
            placed: false,
            service_known: false,
            head: detail.head_ref_oid.clone(),
            head_since: now,
            had_checks: has_checks(detail),
            updating: None,
            merging: None,
            unconfirmed: 0,
            unknown_since: None,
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
        let own = stack_entry(&detail);
        let below = self.below(&repository, &own, &[]).await?;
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
            // It merges where that one does, not into its branch.
            entry.view.service = queued.view.service;
        } else {
            let parent = self.left_behind(&repository, &own, &below).await?;
            entry.landed = parent.map(|parent| (parent, entry.view.added_at));
            entry.trunk = below.base;
        }
        self.change(|state| {
            if state.active(&repository).any(|q| q.view.number == number) {
                return Ok(());
            }
            if state.restacking(&repository) {
                return Err(other(RESTACKING));
            }
            state.enter(entry);
            Ok(())
        })??;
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
        if let Some(draft) = stack.entries.iter().rev().find(|pr| pr.is_draft) {
            return Err(other(format!(
                "#{} is a draft. Mark it ready for review first.",
                draft.number
            )));
        }
        let (bottom, above) = stack.entries.split_last().expect("checked above");
        // Each of these is rebased once the one below it merged. Refuse before
        // anything merges, not halfway up.
        for pr in above.iter().rev() {
            if let Some(reason) = self.not_ours(&stack.repository, pr).await? {
                return Err(other(reason));
            }
        }
        let below = self
            .below(&stack.repository, bottom, &stack.entries)
            .await?;
        if let Some(closed) = below.closed {
            return Err(other(format!(
                "The base branch of #{} belongs to #{closed}, which was closed.",
                bottom.number
            )));
        }
        let parent = self.left_behind(&stack.repository, bottom, &below).await?;
        // The others' bases are each other's branches, not where they merge.
        let service = self.service(&bottom.url).await?;
        let group = crate::new_id();
        let mut entries: Vec<Queued> = Vec::new();
        for pr in stack.entries.iter().rev() {
            let detail = github.flow_detail(&pr.url).await.map_err(other)?;
            let mut entry = self.entry(&detail, &request, service)?;
            entry.view.stack = Some(group.clone());
            entry.trunk = stack.base.clone();
            match entries.last() {
                Some(below) => entry.parent = Some(below.view.number),
                None => entry.landed = parent.map(|parent| (parent, entry.view.added_at)),
            }
            entries.push(entry);
        }
        self.change(|state| {
            if state.restacking(&stack.repository) {
                return Err(other(RESTACKING));
            }
            for entry in entries {
                if let Some(queued) = state
                    .queue
                    .iter_mut()
                    .find(|q| q.active() && q.view.url == entry.view.url)
                {
                    queued.view.stack = entry.view.stack;
                    continue;
                }
                state.enter(entry);
            }
            Ok(())
        })??;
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

    /// Take a pull request out with those stacked on it, or clear why its
    /// last merge or restack stopped.
    pub(super) async fn dequeue(&self, url: &str) -> Result<(), EngineError> {
        let (url, _, _) = parts(url).map_err(other)?;
        let entry = self
            .store()
            .state
            .queue
            .iter()
            .find(|q| q.active() && q.view.url == url)
            .cloned();
        let Some(entry) = entry else {
            return self.change(|state| state.clear(&url));
        };
        let mut sent = false;
        match entry.view.service {
            MergeService::Zuse if entry.view.state == State::Merging => {
                return Err(other("It is already merging."));
            }
            MergeService::Github if entry.merging.is_some() => {
                sent = !entry.entered;
                if let Some(reason) = self.inner.github.flow_dequeue(&url).await.map_err(other)? {
                    return Err(other(reason));
                }
            }
            _ => {}
        }
        self.change(|state| {
            state.take_out(&entry.id);
            if sent {
                state.leaving.push((url, crate::now_ms()));
            }
        })?;
        self.inner.wake.notify_one();
        Ok(())
    }

    /// GitHub can still get a request after its pull request was taken out
    /// here: take it out there too once it shows up, or until it no longer can.
    pub(super) async fn withdraw(&self, schedule: &mut Schedule) {
        let leaving = self.store().state.leaving.clone();
        for (url, since) in leaving {
            if !schedule.due(&url) {
                continue;
            }
            schedule.after(&url, POLL);
            let github = &self.inner.github;
            let out = match github.flow_queue(&url).await {
                Ok(queue) if queue.entry.is_some() || queue.auto_merge => {
                    matches!(github.flow_dequeue(&url).await, Ok(None))
                }
                Ok(_) => crate::now_ms() - since > LEAVING_MS,
                Err(_) => false,
            };
            if out {
                let gone = self.change(|state| state.leaving.retain(|(left, _)| *left != url));
                if let Err(error) = gone {
                    tracing::warn!(%error, "withdrawn pull request not cleared");
                }
            }
        }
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
        self.show(
            entry,
            State::Removed,
            Some(&own_reason(entry, &reason.into())),
        );
        Next::Finished
    }

    /// A stack's merge stops at a conflict like its restack does, and says
    /// who has it the same way.
    fn stop_at_conflict(&self, entry: &Queued, stopped: Stopped, onto: String) -> Next {
        let saved = self.change(|state| {
            if let Some(saved) = state.queue.iter_mut().find(|q| q.id == entry.id) {
                let reason = format!("Conflicts with {}", entry.trunk);
                saved.finish(State::Removed, Some(reason));
            }
            state.forget_restacks(&entry.view.url);
            state.restacks.push(Restacking {
                view: Restack {
                    id: crate::new_id(),
                    repository: entry.view.repository.clone(),
                    state: RestackState::Conflict,
                    items: vec![RestackItem {
                        number: entry.view.number,
                        url: entry.view.url.clone(),
                        step: RestackStep::Conflict,
                    }],
                    message: Some(format!("{} {}", stopped.conflict, stopped.outcome)),
                    chat_id: stopped.chat,
                    updated_at: crate::now_ms(),
                },
                url: entry.view.url.clone(),
                chat_id: entry.chat_id.clone(),
                onto: Some(onto),
            });
        });
        if let Err(error) = saved {
            tracing::warn!(%error, "conflict not recorded");
        }
        Next::Finished
    }

    fn merged(&self, entry: &Queued, detail: &ChangeRequestDetail) -> Next {
        if detail.base_ref_name != entry.trunk {
            // Those above were to go where it was expected to.
            self.update(entry, |saved| saved.finish(State::Merged, None));
            return Next::Finished;
        }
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
            return Ok(self.merged(entry, &detail));
        }
        if state == "CLOSED" {
            return Ok(self.drop_out(entry, "Closed without merging"));
        }
        if detail.is_draft {
            return Ok(self.drop_out(entry, "Changed to a draft"));
        }
        let now = crate::now_ms();
        let mut entry = entry.clone();
        if entry.head != detail.head_ref_oid {
            entry.head = detail.head_ref_oid.clone();
            entry.head_since = now;
            entry.updating = None;
            entry.unconfirmed = 0;
            entry.unknown_since = None;
            entry.merging = entry
                .merging
                .filter(|_| entry.view.service == MergeService::Github);
        }
        entry.had_checks |= has_checks(&detail);
        entry.view.title = detail.title.clone();
        let asked = matches!(&entry.merging, Some((sent, _)) if *sent == detail.head_ref_oid);
        if entry.view.reason.is_some() && entry.view.state != State::Updating && !asked {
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
            // The request may still land; ask again only once it clearly
            // didn't. Asking twice is safe: it is pinned to this commit.
            if now - at < CONFIRM_MS {
                return Ok(Next::Hold(SOON));
            }
            if entry.unconfirmed + 1 >= MERGE_TRIES {
                return Ok(self.drop_out(
                    &entry,
                    format!("GitHub didn't confirm the merge after {MERGE_TRIES} tries"),
                ));
            }
            self.update(&entry, |saved| {
                saved.merging = None;
                saved.unconfirmed += 1;
                saved.view.state = State::Queued;
                saved.view.reason = None;
            });
            return Ok(Next::Hold(SOON));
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
            // Once it was put on the trunk, another base is someone's choice.
            && !(entry.placed && displaced)
        {
            if displaced
                && github
                    .flow_pull(&repository, parent)
                    .await
                    .map_err(other)?
                    .head
                    != detail.base_ref_name
            {
                return Ok(self.base_changed(&entry, &detail));
            }
            if displaced || behind {
                return self.move_onto_trunk(&entry, &own, parent, at).await;
            }
            if !entry.service_known {
                entry.view.service = self.placed(&entry).await?;
            }
        }
        if displaced {
            return Ok(self.base_changed(&entry, &detail));
        }
        match detail.review_decision.to_ascii_uppercase().as_str() {
            "CHANGES_REQUESTED" => {
                return Ok(self.drop_out(&entry, "Changes requested"));
            }
            "REVIEW_REQUIRED" => {
                self.show(&entry, State::WaitingForReview, None);
                return Ok(Next::Pass(POLL * 2));
            }
            _ => {}
        }
        if detail.mergeable.eq_ignore_ascii_case("CONFLICTING") {
            return Ok(self.drop_out(&entry, format!("Conflicts with {trunk}")));
        }
        if detail.ci.state == CiState::Failed {
            return Ok(self.drop_out(&entry, failed_checks(&detail)));
        }
        // GitHub's queue tests each one on the latest base by itself.
        if entry.view.service == MergeService::Github {
            return self.join_github(&entry).await;
        }
        // A stack has to stay linear for GitHub to merge it.
        if behind && entry.view.stack.is_some() {
            return self.move_to(&entry, &own, None).await;
        }
        let mergeable = detail.mergeable.eq_ignore_ascii_case("MERGEABLE");
        if detail.ci.state != CiState::Unknown && mergeable && entry.unknown_since.is_some() {
            self.update(&entry, |saved| saved.unknown_since = None);
        }
        match detail.ci.state {
            // Not the same as having none: wait until GitHub says.
            CiState::Unknown => {
                let since = entry.unknown_since.unwrap_or(now);
                if now - since >= NO_CHECKS_MS {
                    return Ok(self.drop_out(&entry, "GitHub didn't report its checks"));
                }
                self.update(&entry, |saved| {
                    saved.unknown_since = Some(since);
                    saved.view.state = State::WaitingForChecks;
                });
                return Ok(Next::Hold(SOON));
            }
            CiState::Pending => {
                self.show(&entry, State::WaitingForChecks, None);
                return Ok(Next::Hold(POLL));
            }
            CiState::NoChecks => {
                let age = now - entry.head_since;
                if entry.had_checks && age >= NO_CHECKS_MS {
                    return Ok(self.drop_out(&entry, "No checks started for its latest commit."));
                }
                if entry.had_checks || age < SETTLE_MS {
                    self.show(&entry, State::WaitingForChecks, None);
                    return Ok(Next::Hold(SOON));
                }
            }
            // The first check of a new commit can pass before GitHub has
            // even listed the others, and it may be as new as this entry.
            _ if now - entry.head_since < SETTLE_MS => {
                self.show(&entry, State::WaitingForChecks, None);
                return Ok(Next::Hold(SOON));
            }
            _ => {}
        }
        if !mergeable {
            // GitHub looks for conflicts again after every merge into the base.
            let since = entry.unknown_since.unwrap_or(now);
            if now - since < SETTLE_MS {
                self.update(&entry, |saved| saved.unknown_since = Some(since));
                return Ok(Next::Hold(SOON));
            }
        }
        if behind
            && github
                .flow_pull(&repository, entry.view.number)
                .await
                .map_err(other)?
                .outdated
        {
            return self.bring_up_to_date(&entry, &trunk).await;
        }
        self.merge(&entry).await
    }

    fn base_changed(&self, entry: &Queued, detail: &ChangeRequestDetail) -> Next {
        self.drop_out(entry, format!("Base changed to {}", detail.base_ref_name))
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
            .await
            .map_err(|error| error.to_string());
        let result = match result {
            Ok(Some(reason)) if unanswered(&reason) => Err(reason),
            result => result,
        };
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
            result => {
                if let Ok(detail) = github.flow_detail(&entry.view.url).await
                    && detail.state.eq_ignore_ascii_case("merged")
                {
                    return Ok(self.merged(entry, &detail));
                }
                if let Err(error) = result {
                    // It probably never arrived, so don't wait as long.
                    let reason = format!("{}. Trying again.", error.trim_end_matches('.'));
                    self.update(entry, |saved| {
                        saved.view.reason = Some(reason);
                        saved.merging =
                            Some((entry.head.clone(), crate::now_ms() - CONFIRM_MS + SETTLE_MS));
                    });
                }
                Ok(Next::Hold(SOON))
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
        let refused = self
            .inner
            .github
            .flow_update_branch(&entry.view.repository, entry.view.number, &entry.head)
            .await;
        match refused {
            Ok(None) => Ok(Next::Hold(SOON)),
            Ok(Some(reason)) if moved(&reason) => {
                self.update(entry, |saved| saved.updating = None);
                Ok(Next::Hold(SOON))
            }
            Ok(Some(reason)) if unanswered(&reason) => {
                self.update(entry, |saved| saved.updating = None);
                Err(other(reason))
            }
            Ok(Some(reason)) if reason.to_ascii_lowercase().contains("conflict") => {
                Ok(self.drop_out(entry, format!("Conflicts with {trunk}")))
            }
            Ok(Some(reason)) => Ok(self.drop_out(entry, reason)),
            Err(error) => {
                self.update(entry, |saved| saved.updating = None);
                Err(other(error))
            }
        }
    }

    /// It is on the trunk now, whose merge queue only shows from there.
    async fn placed(&self, entry: &Queued) -> Result<MergeService, EngineError> {
        // Saved before GitHub is asked, which can fail: its own commits must
        // not be measured from the merged one again.
        self.update(entry, |saved| saved.placed = true);
        let service = self.service(&entry.view.url).await?;
        self.update(entry, |saved| {
            saved.service_known = true;
            saved.view.service = service;
        });
        Ok(service)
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
        if !self.show(entry, State::Updating, None) {
            return Ok(Next::Finished);
        }
        let linked = self
            .inner
            .github
            .flow_pull(&entry.view.repository, entry.view.number)
            .await
            .map_err(other)?
            .stack
            .is_some();
        if linked && !entry.placed && crate::now_ms() - landed_at < GITHUB_REBASE_MS {
            return Ok(Next::Hold(SOON));
        }
        // Once it left the merged one's commits behind, its own start at the
        // trunk; measured from the merged one again, they would include trunk's.
        self.move_to(entry, own, (!entry.placed).then_some(parent))
            .await
    }

    /// Rebase one of a stack onto the trunk, from `parent` when that one's
    /// commits are still under it.
    async fn move_to(
        &self,
        entry: &Queued,
        own: &PullRequestStackEntry,
        parent: Option<u64>,
    ) -> Result<Next, EngineError> {
        let github = &self.inner.github;
        let repository = &entry.view.repository;
        let below = Below {
            parent,
            base: entry.trunk.clone(),
            trunk: true,
            closed: None,
        };
        let checkout = match self.checkout(repository, entry.chat_id.as_deref()).await {
            Ok(checkout) => checkout,
            Err(error) => return Ok(self.drop_out(entry, error.to_string())),
        };
        // Taken out meanwhile, its branch stays as it is.
        if !self.show(entry, State::Updating, None) {
            return Ok(Next::Finished);
        }
        match self.place(&checkout, repository, own, &below, true).await? {
            Placed::Unchanged | Placed::Moved => {
                self.placed(entry).await?;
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
                let stopped = self
                    .hand_over(&checkout, own, &below, &files, &onto, &old_base)
                    .await;
                Ok(self.stop_at_conflict(entry, stopped, onto))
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
            Ok(Some(reason)) if !moved(&reason) && !unanswered(&reason) => {
                Ok(self.drop_out(entry, reason))
            }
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
                if misses >= 3 && entry.entered {
                    return Ok(self.drop_out(entry, "GitHub took it out of its merge queue."));
                }
                if misses >= 3 && crate::now_ms() - sent > SETTLE_MS {
                    // The request never got there.
                    if entry.unconfirmed + 1 >= MERGE_TRIES {
                        return Ok(self.drop_out(
                            entry,
                            format!(
                                "GitHub didn't add it to its merge queue after {MERGE_TRIES} tries"
                            ),
                        ));
                    }
                    self.update(entry, |saved| {
                        saved.merging = None;
                        saved.missing = 0;
                        saved.unconfirmed += 1;
                    });
                    return Ok(Next::Pass(SOON));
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

/// `reason` as it reads after a label or the number of `entry`.
fn own_reason(entry: &Queued, reason: &str) -> String {
    let reason = reason.trim_end_matches('.');
    match reason.strip_prefix(&format!("#{} ", entry.view.number)) {
        Some(rest) => {
            let (first, rest) = rest.split_at(rest.chars().next().map_or(0, char::len_utf8));
            format!("{}{rest}", first.to_uppercase())
        }
        None => reason.to_owned(),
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
