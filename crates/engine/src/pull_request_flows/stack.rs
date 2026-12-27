//! Reading a stack, starting a pull request on top, and restacking.
use super::{
    PullRequestWork,
    git::{Blocked, Rebased, Refused, Repository},
    host::ChatCheckout,
    other, parts,
    store::Restacking,
};
use crate::EngineError;
use std::time::Duration;
use zuse_protocol::pull_request_flows::{
    MergeService, PullRequestRequest, PullRequestStack, PullRequestStackEntry, Restack,
    RestackItem, RestackState, RestackStep, StartStackedPullRequest, StartedPullRequest,
};

/// What a pull request should sit on.
pub(super) struct Below {
    /// The pull request below: still open, or the merged one it was built on.
    pub parent: Option<u64>,
    /// The branch it belongs on now.
    pub base: String,
    /// `base` is the trunk rather than an open pull request's branch.
    pub trunk: bool,
    /// `base` is the branch of a pull request closed without merging.
    pub closed: Option<u64>,
}

/// A conflict a rebase stopped at, and what was done about it.
pub(super) struct Stopped {
    /// "#2 conflicts with main in a.txt."
    pub conflict: String,
    /// Who is on it, or why nobody is.
    pub outcome: String,
    /// The chat that took it.
    pub chat: Option<String>,
}

pub(super) enum Placed {
    Unchanged,
    Moved,
    Conflict {
        files: Vec<String>,
        /// The rebase that conflicts, for whoever resolves it.
        onto: String,
        old_base: String,
    },
    /// Wait for its agent, then try again.
    Busy(String),
    Stopped(String),
}

/// A chat that isn't working this long after it got a conflict has stopped.
const HANDED_OVER_MS: i64 = 10_000;
const RESOLVING: &str = " is resolving it.";

/// How often an interrupted restack looks for GitHub again before it says it
/// couldn't get there: about half an hour in all.
const RESUME_TRIES: u32 = 12;
const RESUME_DELAY: Duration = Duration::from_secs(2);
const MAX_RESUME_DELAY: Duration = Duration::from_secs(5 * 60);

/// Two of these at once would move the same branches.
pub(super) const RESTACKING: &str = "This repository is being restacked. Try again in a moment.";

fn below_changed(number: u64) -> String {
    format!("#{number} below it changed")
}

impl PullRequestWork {
    /// The stack `url` is in, bottom to trunk, and which parts need a rebase.
    pub(super) async fn stack(&self, url: &str) -> Result<PullRequestStack, EngineError> {
        let (url, repository, _) = parts(url).map_err(other)?;
        let github = &self.inner.github;
        // Someone may have opened or merged one since the list was read.
        github.flow_reread(&repository).await;
        let detail = github.flow_detail(&url).await.map_err(other)?;
        self.change(|state| state.moved_on(&url, &detail.head_ref_oid))?;
        let mut entries: Vec<PullRequestStackEntry> = detail
            .stack
            .iter()
            .map(|pr| PullRequestStackEntry {
                number: pr.number,
                title: pr.title.clone(),
                url: pr.url.clone(),
                head_ref_name: pr.head_ref_name.clone(),
                base_ref_name: pr.base_ref_name.clone(),
                is_draft: pr.is_draft,
                needs_restack: None,
            })
            .collect();
        if entries.is_empty() {
            entries.push(PullRequestStackEntry {
                number: detail.number,
                title: detail.title.clone(),
                url: url.clone(),
                head_ref_name: detail.head_ref_name.clone(),
                base_ref_name: detail.base_ref_name.clone(),
                is_draft: detail.is_draft,
                needs_restack: None,
            });
        }
        let mut stack = PullRequestStack {
            repository: repository.clone(),
            base: detail.base_ref_name.clone(),
            entries,
            ..Default::default()
        };
        if !detail.state.eq_ignore_ascii_case("open") {
            return Ok(stack);
        }
        let pull = github
            .flow_pull(&repository, detail.number)
            .await
            .map_err(other)?;
        // A stack ends at a branch other work lands on, even when that branch
        // has a pull request of its own, like a release from `develop`.
        let bases = &stack.entries[..stack.entries.len() - 1];
        let ends = futures::future::join_all(bases.iter().map(|pr| async {
            if pr.base_ref_name == pull.default_branch {
                return Ok(true);
            }
            let owner = github.flow_owner(&repository, &pr.base_ref_name).await?;
            match owner {
                Some(owner) => {
                    github
                        .flow_long_lived(&repository, &pr.base_ref_name, &owner)
                        .await
                }
                None => Ok(false),
            }
        }))
        .await
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .map_err(other)?;
        let own = stack
            .entries
            .iter()
            .position(|pr| pr.number == detail.number)
            .unwrap_or_default();
        if let Some(end) = ends.iter().skip(own).position(|end| *end) {
            stack.entries.truncate(own + end + 1);
        }
        if let Some(above) = ends.iter().take(own).rposition(|end| *end) {
            stack.entries.drain(..=above);
        }
        // Each pull request against the one below it, a few reads at a time.
        let pairs: Vec<_> = stack
            .entries
            .windows(2)
            .map(|pair| (pair[0].clone(), pair[1].clone()))
            .collect();
        for (ix, chunk) in pairs.chunks(4).enumerate() {
            let compared = futures::future::join_all(chunk.iter().map(|(above, below)| {
                github.flow_compare(&repository, &below.head_ref_name, &above.head_ref_name)
            }))
            .await;
            for (offset, compared) in compared.into_iter().enumerate() {
                let compared = compared.map_err(other)?;
                let (above, below) = &chunk[offset];
                if compared.behind > 0 {
                    stack.entries[ix * 4 + offset].needs_restack =
                        Some(below_changed(below.number));
                } else if !compared.base_sha.is_empty() {
                    self.change(|state| {
                        state.set_link(
                            &repository,
                            above.number,
                            Some((below.number, &compared.base_sha)),
                        )
                    })?;
                }
            }
        }
        let bottom = stack.entries.last().expect("a stack has an entry").clone();
        let below = self.below(&repository, &bottom, &[]).await?;
        stack.base = below.base.clone();
        if let Some(parent) = self.left_behind(&repository, &bottom, &below).await? {
            let last = stack.entries.last_mut().expect("a stack has an entry");
            last.needs_restack = Some(format!("#{parent} below it merged"));
        }
        // Only the lowest one's base is where they all merge.
        if let Ok(queue) = github.flow_queue(&bottom.url).await {
            stack.merge_method = queue.method;
            if queue.enabled {
                stack.merge_service = MergeService::Github;
            }
        }
        self.follow_conflicts(&stack).await?;
        Ok(stack)
    }

    /// A conflict handed to a chat ends when its branch fits again, or when
    /// the chat stopped without getting there.
    async fn follow_conflicts(&self, stack: &PullRequestStack) -> Result<(), EngineError> {
        let handed: Vec<Restacking> = self
            .store()
            .state
            .restacks
            .iter()
            .filter(|r| r.view.repository.eq_ignore_ascii_case(&stack.repository))
            .cloned()
            .collect();
        for record in handed {
            let restack = &record.view;
            let Some(pr) = restack
                .items
                .iter()
                .find(|item| item.step == RestackStep::Conflict)
                .and_then(|item| stack.entries.iter().find(|pr| pr.number == item.number))
            else {
                continue;
            };
            let fits = pr.needs_restack.is_none()
                && match &record.onto {
                    Some(onto) => {
                        let github = &self.inner.github;
                        let compared = github
                            .flow_compare(&stack.repository, onto, &pr.head_ref_name)
                            .await;
                        compared.map_err(other)?.behind == 0
                    }
                    None => true,
                };
            if fits {
                self.change(|state| state.restacks.retain(|r| r.view.id != restack.id))?;
                // An open page still shows the conflict.
                self.inner.github.flow_forget(&stack.repository).await;
            } else if restack.state == RestackState::Conflict
                && crate::now_ms() - restack.updated_at > HANDED_OVER_MS
                && restack
                    .chat_id
                    .as_ref()
                    .is_some_and(|chat| !self.inner.host.working(chat))
            {
                self.update_restack(&restack.id, |view| {
                    view.state = RestackState::Failed;
                    view.message = view
                        .message
                        .take()
                        .map(|text| text.replace(RESOLVING, " stopped before resolving it."));
                });
            }
        }
        Ok(())
    }

    /// Say what became of a conflict as soon as its chat has finished, whether
    /// or not anybody is looking at the stack.
    pub(super) async fn follow_chats(&self) {
        let handed: Vec<_> = {
            let state = &self.store().state;
            let handed = state.restacks.iter().filter(|r| r.handed_over());
            handed.cloned().collect()
        };
        for restack in handed {
            let chat = restack.view.chat_id.as_deref().unwrap_or_default();
            if crate::now_ms() - restack.view.updated_at <= HANDED_OVER_MS
                || self.inner.host.working(chat)
            {
                continue;
            }
            if self.stack(&restack.url).await.is_err() {
                // GitHub didn't answer; look again a little later.
                self.update_restack(&restack.view.id, |_| {});
                continue;
            }
            // Still there: that pull request is no longer in the stack.
            let id = &restack.view.id;
            let gone = self.change(|state| {
                state
                    .restacks
                    .retain(|r| r.view.id != *id || r.view.state != RestackState::Conflict)
            });
            if let Err(error) = gone {
                tracing::warn!(%error, "finished conflict not cleared");
            }
            self.inner
                .github
                .flow_forget(&restack.view.repository)
                .await;
        }
    }

    /// Where `pr` belongs: on the open pull request below it, or, once that
    /// merged, on the branch it merged into.
    pub(super) async fn below(
        &self,
        repository: &str,
        pr: &PullRequestStackEntry,
        stack: &[PullRequestStackEntry],
    ) -> Result<Below, EngineError> {
        if let Some(parent) = stack.iter().find(|p| p.head_ref_name == pr.base_ref_name) {
            return Ok(Below {
                parent: Some(parent.number),
                base: pr.base_ref_name.clone(),
                trunk: false,
                closed: None,
            });
        }
        let github = &self.inner.github;
        let mut below = Below {
            parent: None,
            base: pr.base_ref_name.clone(),
            trunk: true,
            closed: None,
        };
        // Follow merged pull requests down; the bound only stops a cycle.
        for _ in 0..20 {
            let owner = github
                .flow_owner(repository, &below.base)
                .await
                .map_err(other)?;
            let Some(owner) = owner.filter(|owner| owner.default_branch != below.base) else {
                break;
            };
            if owner.base == below.base
                || github
                    .flow_long_lived(repository, &below.base, &owner)
                    .await
                    .map_err(other)?
            {
                break;
            }
            if owner.open {
                below.parent.get_or_insert(owner.number);
                below.trunk = false;
                break;
            }
            if !owner.merged {
                below.closed = Some(owner.number);
                break;
            }
            below.parent.get_or_insert(owner.number);
            below.base = owner.base;
        }
        if below.parent.is_none() {
            // GitHub already moved the base when the branch below was deleted.
            // Merged somewhere else, its commits still belong to this one.
            let link = self.store().state.link(repository, pr.number).cloned();
            if let Some(link) = link
                && github
                    .flow_pull(repository, link.parent)
                    .await
                    .is_ok_and(|parent| parent.merged && parent.base == below.base)
            {
                below.parent = Some(link.parent);
            }
        }
        Ok(below)
    }

    /// The merged pull request below `pr` that it still sits on.
    pub(super) async fn left_behind(
        &self,
        repository: &str,
        pr: &PullRequestStackEntry,
        below: &Below,
    ) -> Result<Option<u64>, EngineError> {
        let Some(parent) = below.parent.filter(|_| below.trunk) else {
            return Ok(None);
        };
        let left = below.base != pr.base_ref_name
            || self
                .carries_merged(repository, pr, parent, &below.base)
                .await?;
        Ok(left.then_some(parent))
    }

    /// Whether `pr` still has commits of the merged `parent` below it that
    /// `base` got in another form, as a squash merge leaves behind.
    async fn carries_merged(
        &self,
        repository: &str,
        pr: &PullRequestStackEntry,
        parent: u64,
        base: &str,
    ) -> Result<bool, EngineError> {
        let github = &self.inner.github;
        let link = self.store().state.link(repository, pr.number).cloned();
        let Some(link) = link.filter(|link| link.parent == parent) else {
            return Ok(false);
        };
        let landed = github.flow_compare(repository, base, &link.sha).await;
        if landed.map_err(other)?.ahead == 0 {
            return Ok(false);
        }
        // `ahead` counts what the pull request lacks when it is the base.
        let kept = github
            .flow_compare(repository, &pr.head_ref_name, &link.sha)
            .await
            .map_err(other)?;
        Ok(kept.ahead == 0)
    }

    /// A draft pull request on top of `url`, in its own worktree and chat.
    pub(super) async fn start_on_top(
        &self,
        request: StartStackedPullRequest,
    ) -> Result<StartedPullRequest, EngineError> {
        let title = request.title.trim().to_owned();
        if title.is_empty() || title.chars().count() > 256 {
            return Err(other("Enter a title of at most 256 characters."));
        }
        let (url, repository, number) = parts(&request.url).map_err(other)?;
        let github = &self.inner.github;
        let host = &self.inner.host;
        let below = github.flow_detail(&url).await.map_err(other)?;
        if !below.state.eq_ignore_ascii_case("open") {
            return Err(other("Only an open pull request can have one on top."));
        }
        if below
            .head_repository
            .as_ref()
            .is_some_and(|head| !head.name_with_owner.eq_ignore_ascii_case(&repository))
        {
            return Err(other(
                "This pull request comes from a fork, so GitHub can't stack on it.",
            ));
        }
        let chat = request.chat_id.as_deref();
        let checkout = self.checkout(&repository, chat).await?;
        let root = checkout.root.clone();
        let base = format!("{}/{}", checkout.remote, below.head_ref_name);
        let project = host.project(chat, &root)?;
        let worktree = host.create_worktree(&root, &base).await?;
        let cwd = std::path::PathBuf::from(&worktree.path);
        let opened = async {
            let branch = host.name_branch(&worktree, &title).await?;
            let start = crate::git_workspace::text(&cwd, &["rev-parse", "HEAD"]).await?;
            // GitHub only opens a pull request for a branch with a commit.
            crate::git_workspace::git(
                &cwd,
                &[
                    "commit",
                    "--allow-empty",
                    "--no-verify",
                    "--quiet",
                    "--file=-",
                ],
                title.as_bytes(),
            )
            .await?;
            let spec = format!("HEAD:refs/heads/{branch}");
            crate::git_workspace::git(
                &cwd,
                &[
                    "push",
                    "--no-verify",
                    "--set-upstream",
                    &checkout.remote,
                    &spec,
                ],
                &[],
            )
            .await?;
            Ok::<_, EngineError>((branch, start))
        }
        .await;
        let (branch, start) = match opened {
            Ok(opened) => opened,
            Err(error) => {
                host.delete_worktree(&root, &worktree).await;
                return Err(error);
            }
        };
        // Its chat comes first, so if this stops here the branch isn't lost.
        let chat_id = host.start_chat(chat, &project, &worktree, &branch, &title)?;
        let created = github
            .flow_open(&repository, &title, &branch, &below.head_ref_name)
            .await
            .unwrap_or_else(|error| Err(error.to_string()));
        let created_url = match created {
            Ok(url) => url,
            Err(refused) => {
                github.flow_forget(&repository).await;
                return Ok(StartedPullRequest {
                    chat_id,
                    branch,
                    url: None,
                    refused: Some(refused),
                });
            }
        };
        let (_, _, created_number) = parts(&created_url).map_err(other)?;
        self.change(|state| {
            state.set_link(&repository, created_number, Some((number, &start)));
        })?;
        host.follow(&chat_id, &worktree, &created_url).await;
        // The bases alone make the stack; linking it is GitHub's extra.
        let mut chain: Vec<u64> = below.stack.iter().rev().map(|pr| pr.number).collect();
        match chain.iter().position(|n| *n == number) {
            Some(ix) => chain.truncate(ix + 1),
            None => chain = vec![number],
        }
        chain.push(created_number);
        if let Err(error) = github.flow_link(&repository, &chain).await {
            tracing::info!(%error, "stack not linked on GitHub");
        }
        github.flow_forget(&repository).await;
        Ok(StartedPullRequest {
            chat_id,
            branch,
            url: Some(created_url),
            refused: None,
        })
    }

    /// Rebase every pull request from the lowest one that needs it up.
    pub(super) async fn restack(
        &self,
        request: PullRequestRequest,
    ) -> Result<Restack, EngineError> {
        let stack = self.stack(&request.url).await?;
        let (url, repository, _) = parts(&request.url).map_err(other)?;
        let Some(lowest) = stack
            .entries
            .iter()
            .rposition(|p| p.needs_restack.is_some())
        else {
            return Err(other("This stack is up to date."));
        };
        let restack = Restack {
            id: crate::new_id(),
            repository: repository.clone(),
            state: RestackState::Running,
            items: stack.entries[..=lowest]
                .iter()
                .rev()
                .map(|pr| RestackItem {
                    number: pr.number,
                    url: pr.url.clone(),
                    step: RestackStep::Waiting,
                })
                .collect(),
            message: None,
            chat_id: None,
            updated_at: crate::now_ms(),
        };
        let record = Restacking {
            view: restack.clone(),
            url,
            chat_id: request.chat_id,
            onto: None,
        };
        self.change(|state| {
            if state.restacking(&repository) {
                return Err(other(RESTACKING));
            }
            if let Some(queued) = state
                .active(&repository)
                .find(|q| stack.entries.iter().any(|pr| pr.number == q.view.number))
            {
                return Err(other(format!(
                    "#{} is in the merge queue. Take it out before restacking.",
                    queued.view.number
                )));
            }
            state.restacks.retain(|r| {
                !r.view
                    .items
                    .iter()
                    .any(|old| restack.items.iter().any(|new| new.url == old.url))
            });
            state.restacks.push(record.clone());
            Ok(())
        })??;
        let work = self.clone();
        let cancel = self.inner.shutdown.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = cancel.cancelled() => {}
                _ = work.run_restack(record) => {}
            }
        });
        Ok(restack)
    }

    pub(super) async fn resume_restacks(&self) {
        let unfinished: Vec<_> = self
            .store()
            .state
            .restacks
            .iter()
            .filter(|r| r.view.state == RestackState::Running)
            .cloned()
            .collect();
        for record in unfinished {
            let mut delay = RESUME_DELAY;
            for _ in 0..RESUME_TRIES {
                if self.reachable(&record).await {
                    break;
                }
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(MAX_RESUME_DELAY);
            }
            self.run_restack(record).await;
        }
    }

    /// GitHub and the remote both answer; after a restart they may not yet.
    async fn reachable(&self, record: &Restacking) -> bool {
        self.inner.github.flow_detail(&record.url).await.is_ok()
            && match self
                .checkout(&record.view.repository, record.chat_id.as_deref())
                .await
            {
                Ok(checkout) => checkout.reachable().await,
                // Nothing that waiting would change.
                Err(_) => true,
            }
    }

    pub(super) fn update_restack(&self, id: &str, update: impl FnOnce(&mut Restack)) {
        let saved = self.change(|state| {
            if let Some(record) = state.restacks.iter_mut().find(|r| r.view.id == id) {
                update(&mut record.view);
                record.view.updated_at = crate::now_ms();
            }
        });
        if let Err(error) = saved {
            tracing::warn!(%error, "restack progress not saved");
        }
    }

    pub(super) async fn run_restack(&self, record: Restacking) {
        let id = record.view.id.clone();
        let stop = |step: RestackStep, state: RestackState, message: String, chat| {
            self.update_restack(&id, |view| {
                for item in &mut view.items {
                    item.step = match item.step {
                        RestackStep::Rebasing => step,
                        RestackStep::Waiting => RestackStep::Skipped,
                        done => done,
                    };
                }
                view.state = state;
                view.message = Some(message);
                view.chat_id = chat;
            });
        };
        match self.rebase_stack(&record).await {
            Ok(None) => self.update_restack(&id, |view| view.state = RestackState::Done),
            Ok(Some(stopped)) => stop(
                RestackStep::Conflict,
                RestackState::Conflict,
                format!("{} {}", stopped.conflict, stopped.outcome),
                stopped.chat,
            ),
            Err(error) => stop(
                RestackStep::Skipped,
                RestackState::Failed,
                first_line(&error),
                None,
            ),
        }
        self.inner.github.flow_forget(&record.view.repository).await;
        // A conflict's chat is followed from here on.
        self.inner.wake.notify_one();
    }

    async fn rebase_stack(&self, record: &Restacking) -> Result<Option<Stopped>, EngineError> {
        let checkout = self
            .checkout(&record.view.repository, record.chat_id.as_deref())
            .await?;
        let result = self.rebase_steps(record, &checkout).await;
        // The scratch worktree is shared: another rebase may be using it.
        let _one = self.inner.rebasing.lock().await;
        checkout.finish().await;
        result
    }

    async fn rebase_steps(
        &self,
        record: &Restacking,
        checkout: &Repository,
    ) -> Result<Option<Stopped>, EngineError> {
        let repository = &record.view.repository;
        // Read again: after a restart part of it is already done.
        let stack = self.stack(&record.url).await?;
        let mut steps = Vec::new();
        for item in &record.view.items {
            let pr = stack
                .entries
                .iter()
                .find(|pr| pr.number == item.number)
                .ok_or_else(|| {
                    other(format!(
                        "#{} left the stack while it was being restacked.",
                        item.number
                    ))
                })?;
            steps.push(pr.clone());
        }
        // Refuse before moving anything, not halfway up.
        for pr in &steps {
            if let Some(reason) = self.not_ours(repository, pr).await? {
                return Err(other(reason));
            }
            if let Some(reason) = self.occupied(checkout, repository, pr).await? {
                return Err(other(reason));
            }
        }
        self.pin_bases(checkout, repository, &steps).await?;
        for pr in &steps {
            self.update_restack(&record.view.id, |view| {
                for item in &mut view.items {
                    if item.number == pr.number {
                        item.step = RestackStep::Rebasing;
                    }
                }
            });
            let below = self.below(repository, pr, &stack.entries).await?;
            match self.place(checkout, repository, pr, &below, false).await? {
                Placed::Unchanged | Placed::Moved => {
                    self.update_restack(&record.view.id, |view| {
                        for item in &mut view.items {
                            if item.number == pr.number {
                                item.step = RestackStep::Done;
                            }
                        }
                    });
                }
                Placed::Conflict {
                    files,
                    onto,
                    old_base,
                } => {
                    let stopped = self
                        .hand_over(checkout, pr, &below, &files, &onto, &old_base)
                        .await;
                    return Ok(Some(stopped));
                }
                Placed::Busy(reason) | Placed::Stopped(reason) => return Err(other(reason)),
            }
        }
        Ok(None)
    }

    fn chat_on(&self, checkout: &Repository, branch: &str) -> Option<ChatCheckout> {
        // Branch names repeat across repositories; the shared Git folder doesn't.
        let common = |path: &std::path::Path| {
            let git = path.join(".git");
            if git.is_dir() {
                return std::fs::canonicalize(git).ok();
            }
            let link = std::fs::read_to_string(git).ok()?;
            let dir = std::path::PathBuf::from(link.trim().strip_prefix("gitdir: ")?);
            std::fs::canonicalize(dir.parent()?.parent()?).ok()
        };
        let own = common(&checkout.root)?;
        self.inner
            .host
            .chats()
            .into_iter()
            .find(|chat| chat.branch == branch && common(&chat.cwd).as_ref() == Some(&own))
    }

    /// Why the branch of `pr` must never be rewritten from here: only the
    /// branch of an open pull request is, in this repository, that nothing
    /// else lands on. A fork's branch can have the name of one of ours.
    pub(super) async fn not_ours(
        &self,
        repository: &str,
        pr: &PullRequestStackEntry,
    ) -> Result<Option<String>, EngineError> {
        let github = &self.inner.github;
        let now = github
            .flow_pull(repository, pr.number)
            .await
            .map_err(other)?;
        let (number, branch) = (pr.number, &pr.head_ref_name);
        Ok(if !now.open {
            Some(format!("#{number} is no longer open."))
        } else if !now.own_branch || now.head != *branch {
            Some(format!("The branch of #{number} isn't in {repository}."))
        } else if *branch == now.default_branch
            || github
                .flow_long_lived(repository, branch, &now)
                .await
                .map_err(other)?
        {
            Some(format!(
                "Other work lands on {branch}, so #{number} can't be rebased."
            ))
        } else {
            None
        })
    }

    /// Why the branch of `pr` can't be rewritten now: local work or an agent.
    async fn occupied(
        &self,
        checkout: &Repository,
        repository: &str,
        pr: &PullRequestStackEntry,
    ) -> Result<Option<String>, EngineError> {
        if let Some(chat) = self.chat_on(checkout, &pr.head_ref_name)
            && self.inner.host.busy(&chat.id)
        {
            return Ok(Some(format!(
                "The agent in “{}” is working on #{}. Try again when it has finished.",
                chat.title, pr.number
            )));
        }
        let head = checkout
            .fetch(&[format!("refs/heads/{}", pr.head_ref_name)])
            .await?;
        let was = self.store().state.rewritten(repository, &pr.head_ref_name);
        Ok(
            match checkout
                .check_owner(&pr.head_ref_name, &head[0], &was)
                .await
            {
                Ok(_) => None,
                Err(Blocked::Unpushed) => Some(format!(
                    "#{} has changes on this computer that aren't pushed. Push or discard them first.",
                    pr.number
                )),
            },
        )
    }

    /// Put one pull request where it belongs: rebase its own commits, push
    /// them, and fix its base. `current` also brings it up to a newer trunk.
    pub(super) async fn place(
        &self,
        checkout: &Repository,
        repository: &str,
        pr: &PullRequestStackEntry,
        below: &Below,
        current: bool,
    ) -> Result<Placed, EngineError> {
        let _one = self.inner.rebasing.lock().await;
        let placed = self
            .place_now(checkout, repository, pr, below, current)
            .await;
        checkout.finish().await;
        placed
    }

    async fn place_now(
        &self,
        checkout: &Repository,
        repository: &str,
        pr: &PullRequestStackEntry,
        below: &Below,
        current: bool,
    ) -> Result<Placed, EngineError> {
        if let Some(chat) = self.chat_on(checkout, &pr.head_ref_name)
            && self.inner.host.busy(&chat.id)
        {
            return Ok(Placed::Busy(format!(
                "The agent in “{}” is still working on it.",
                chat.title
            )));
        }
        if let Some(reason) = self.not_ours(repository, pr).await? {
            return Ok(Placed::Stopped(reason));
        }
        let mut sources = vec![
            format!("refs/heads/{}", pr.head_ref_name),
            format!("refs/heads/{}", below.base),
        ];
        // GitHub keeps a merged pull request's commits after its branch goes.
        sources.extend(
            below
                .parent
                .map(|parent| format!("refs/pull/{parent}/head")),
        );
        let commits = checkout.fetch(&sources).await?;
        let (head, onto) = (&commits[0], &commits[1]);
        let was = self.store().state.rewritten(repository, &pr.head_ref_name);
        let Ok(local) = checkout.check_owner(&pr.head_ref_name, head, &was).await else {
            return Ok(Placed::Stopped(format!(
                "#{} has changes on this computer that aren't pushed. Push or discard them first.",
                pr.number
            )));
        };
        // Where its own commits start: the last commit of the one below that
        // it was built on, which a force push or a squash merge hides from a
        // plain merge base.
        let link = self.store().state.link(repository, pr.number).cloned();
        let mut old_base = match commits.get(2) {
            Some(parent) => checkout.merge_base(head, parent).await,
            None => checkout.merge_base(head, onto).await,
        }
        .ok_or_else(|| {
            other(format!(
                "#{} shares no history with {}.",
                pr.number, below.base
            ))
        })?;
        if let Some(link) = link
            // Of another one below, those commits are this one's own by now.
            && Some(link.parent) == below.parent
            && checkout.contains(head, &link.sha).await
            // Built on a newer commit of it since then.
            && !checkout.contains(&old_base, &link.sha).await
        {
            old_base = link.sha;
        }
        let settled = checkout.contains(head, onto).await
            || (below.trunk && !current && checkout.contains(onto, &old_base).await);
        let mut new_head = head.clone();
        if !settled {
            match checkout.rebase(onto, &old_base, head).await? {
                Rebased::Head(head) => new_head = head,
                Rebased::Conflict(files) => {
                    // Its new base no longer tells that it still sits on the
                    // merged one, nor where its own commits start.
                    if let Some(parent) = below.parent.filter(|_| below.trunk) {
                        self.change(|state| {
                            state.set_link(repository, pr.number, Some((parent, &old_base)))
                        })?;
                    }
                    // The base is right even though the commits aren't yet.
                    self.retarget(repository, pr, below).await?;
                    return Ok(Placed::Conflict {
                        files,
                        onto: onto.clone(),
                        old_base,
                    });
                }
            }
            // GitHub closes a pull request whose branch adds nothing.
            if checkout.contains(onto, &new_head).await {
                return Ok(Placed::Stopped(format!(
                    "Everything in #{} is already in {}.",
                    pr.number, below.base
                )));
            }
            // Saved first: if this stops after the push, the local branch is
            // known to be behind it rather than to have work of its own.
            self.change(|state| state.rewriting(repository, &pr.head_ref_name, head))?;
            if let Err(refused) = checkout.push(&pr.head_ref_name, head, &new_head).await {
                let rejected = matches!(refused, Refused::Rejected(_));
                let reason = format!(
                    "Couldn't push #{}: {}",
                    pr.number,
                    first_line(&refused.into_error())
                );
                // Anything but a plain no is worth another try.
                return if rejected {
                    Ok(Placed::Stopped(reason))
                } else {
                    Err(other(reason))
                };
            }
        }
        // Whatever fails below, the checkout matches what was pushed.
        let followed = checkout
            .follow(&pr.head_ref_name, local.as_deref(), &new_head)
            .await;
        if followed.is_ok() {
            self.change(|state| state.followed(repository, &pr.head_ref_name))?;
        }
        self.retarget(repository, pr, below).await?;
        self.change(|state| {
            state.set_link(
                repository,
                pr.number,
                below
                    .parent
                    .filter(|_| !below.trunk)
                    .map(|parent| (parent, onto.as_str())),
            )
        })?;
        followed.map_err(|error| {
            other(format!(
                "#{} is rebased and pushed, but its checkout here couldn't follow: {}",
                pr.number,
                first_line(&error)
            ))
        })?;
        Ok(if settled && pr.base_ref_name == below.base {
            Placed::Unchanged
        } else {
            Placed::Moved
        })
    }

    /// Note which commit of the one below each pull request was built on,
    /// before a push replaces it. A note from an interrupted run stays right.
    async fn pin_bases(
        &self,
        checkout: &Repository,
        repository: &str,
        steps: &[PullRequestStackEntry],
    ) -> Result<(), EngineError> {
        let sources: Vec<String> = steps
            .iter()
            .map(|pr| format!("refs/heads/{}", pr.head_ref_name))
            .collect();
        let heads = checkout.fetch(&sources).await?;
        for ix in 1..steps.len() {
            let (below, above) = (&heads[ix - 1], &heads[ix]);
            let link = self
                .store()
                .state
                .link(repository, steps[ix].number)
                .cloned();
            if let Some(link) = link
                && link.parent == steps[ix - 1].number
                && checkout.contains(above, &link.sha).await
            {
                continue;
            }
            if let Some(shared) = checkout.merge_base(above, below).await {
                self.change(|state| {
                    state.set_link(
                        repository,
                        steps[ix].number,
                        Some((steps[ix - 1].number, &shared)),
                    )
                })?;
            }
        }
        Ok(())
    }

    async fn retarget(
        &self,
        repository: &str,
        pr: &PullRequestStackEntry,
        below: &Below,
    ) -> Result<(), EngineError> {
        if pr.base_ref_name == below.base {
            return Ok(());
        }
        let github = &self.inner.github;
        let refused = github
            .flow_set_base(repository, pr.number, &below.base)
            .await
            .map_err(other)?;
        let Some(reason) = refused else { return Ok(()) };
        // GitHub moves the bases of its own stacks by itself.
        if github
            .flow_pull(repository, pr.number)
            .await
            .is_ok_and(|now| now.base == below.base)
        {
            return Ok(());
        }
        Err(other(format!(
            "Couldn't move #{} onto {}: {reason}",
            pr.number, below.base
        )))
    }

    /// Give a conflict to the chat on that branch, as auto-fix does.
    pub(super) async fn hand_over(
        &self,
        checkout: &Repository,
        pr: &PullRequestStackEntry,
        below: &Below,
        files: &[String],
        onto: &str,
        old_base: &str,
    ) -> Stopped {
        let what = match below.parent.filter(|_| !below.trunk) {
            Some(parent) => format!("#{parent}"),
            None => below.base.clone(),
        };
        let mut shown = files.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
        if files.len() > 3 {
            shown.push_str(&format!(" and {} more", files.len() - 3));
        }
        let conflict = format!("#{} conflicts with {what} in {shown}.", pr.number);
        let (outcome, chat) = match self.chat_on(checkout, &pr.head_ref_name) {
            None => ("No chat here is on its branch.".to_owned(), None),
            Some(chat) => {
                let prompt = conflict_prompt(pr, below, files, onto, old_base);
                match self.inner.host.send(&chat, &prompt).await {
                    Ok(true) => (format!("“{}”{RESOLVING}", chat.title), Some(chat.id)),
                    Ok(false) => (
                        format!("“{}” is busy with something else.", chat.title),
                        None,
                    ),
                    Err(error) => {
                        tracing::info!(%error, "conflict not handed over");
                        (format!("“{}” can't take it.", chat.title), None)
                    }
                }
            }
        };
        Stopped {
            conflict,
            outcome,
            chat,
        }
    }
}

fn first_line(error: &EngineError) -> String {
    let text = error.to_string();
    text.lines()
        .find(|line| line.contains("rejected") || line.contains("error:"))
        .or_else(|| text.lines().next())
        .unwrap_or_default()
        .trim()
        .to_owned()
}

fn conflict_prompt(
    pr: &PullRequestStackEntry,
    below: &Below,
    files: &[String],
    onto: &str,
    old_base: &str,
) -> String {
    let json = |value: &str| serde_json::to_string(value).expect("strings serialize");
    format!(
        "Resolve the conflicts restacking {url}.\nIts branch (JSON data: {branch}) must move onto {base} (JSON data), and the rebase stops at conflicts in: {files}.\n- Fetch, and check that this checkout is clean and at the branch's latest commit.\n- Run `git rebase --onto {onto} {old_base}` on this branch. Resolve every conflict keeping both sides' intent, then continue the rebase.\n- A rebase leaves out what was changed in merge commits. Compare the result with the branch as it was, and put back anything of its own that is missing.\n- Run the relevant tests.\n- Push only this branch with `git push --force-with-lease`. The person asked for this restack, so rewriting this branch's own commits is expected.\nDo not touch other branches, merge, or change pull request settings. If the branch moved or something cannot be resolved safely, run `git rebase --abort`, stop and explain in this chat.",
        url = pr.url,
        branch = json(&pr.head_ref_name),
        base = json(&below.base),
        files = files
            .iter()
            .map(|file| json(file))
            .collect::<Vec<_>>()
            .join(", "),
    )
}
