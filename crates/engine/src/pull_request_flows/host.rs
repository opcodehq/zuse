//! The chats and checkouts on this computer that pull requests live in.
use super::{EngineError, other};
use crate::{DocHost, Repos, WorkspaceHost};
use std::path::{Path, PathBuf};
use zuse_protocol::Worktree;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct ChatCheckout {
    pub id: String,
    pub title: String,
    pub cwd: PathBuf,
    pub branch: String,
}

#[async_trait::async_trait]
pub(super) trait Host: Send + Sync {
    /// Checkouts to look for a repository in, `chat`'s own first.
    fn roots(&self, chat: Option<&str>) -> Vec<PathBuf>;
    /// Chats hosted here that work on a branch.
    fn chats(&self) -> Vec<ChatCheckout>;
    /// An agent is working in the chat, or has messages waiting.
    fn busy(&self, chat: &str) -> bool;
    /// An agent is working in the chat, whatever waits after it.
    fn working(&self, chat: &str) -> bool;
    /// Start a turn in an idle chat; `false` when it was busy after all.
    async fn send(&self, chat: &ChatCheckout, prompt: &str) -> Result<bool, EngineError>;
    /// The project a chat for the checkout at `root` belongs to.
    fn project(&self, source: Option<&str>, root: &Path) -> Result<String, EngineError>;
    async fn create_worktree(&self, root: &Path, base: &str) -> Result<Worktree, EngineError>;
    async fn name_branch(&self, worktree: &Worktree, title: &str) -> Result<String, EngineError>;
    async fn delete_worktree(&self, root: &Path, worktree: &Worktree);
    /// A chat in `worktree`, set up like `source`.
    fn start_chat(
        &self,
        source: Option<&str>,
        project: &str,
        worktree: &Worktree,
        branch: &str,
        title: &str,
    ) -> Result<String, EngineError>;
    /// Have a chat show a pull request as its own and follow it through.
    async fn follow(&self, chat: &str, worktree: &Worktree, url: &str);
}

pub(super) struct EngineHost {
    pub workspace: WorkspaceHost,
    pub docs: DocHost,
    pub repos: Repos,
    pub watches: crate::pr_watch::PrWatches,
}

#[async_trait::async_trait]
impl Host for EngineHost {
    fn roots(&self, chat: Option<&str>) -> Vec<PathBuf> {
        let own = chat
            .and_then(|id| self.workspace.chat(id).ok().flatten())
            .filter(|chat| chat.device_id == self.workspace.device_id())
            .and_then(|chat| chat.cwd);
        let spaces = self.workspace.read_spaces().unwrap_or_default();
        own.into_iter()
            .chain(
                spaces
                    .into_iter()
                    .filter(|space| {
                        space.git_detected && space.device_id == self.workspace.device_id()
                    })
                    .map(|space| space.path),
            )
            .map(PathBuf::from)
            .filter(|path| path.is_dir())
            .collect()
    }

    fn chats(&self) -> Vec<ChatCheckout> {
        self.workspace
            .read_chats()
            .unwrap_or_default()
            .into_iter()
            .filter(|chat| !chat.archived && self.workspace.is_host(&chat.id))
            .filter_map(|chat| {
                let branch = chat
                    .source_context
                    .as_ref()
                    .map(|source| source.branch.clone())
                    .or(chat.branch)?;
                Some(ChatCheckout {
                    cwd: std::fs::canonicalize(chat.cwd?).ok()?,
                    title: chat.title.unwrap_or_else(|| "New chat".into()),
                    id: chat.id,
                    branch,
                })
            })
            .collect()
    }

    fn busy(&self, chat: &str) -> bool {
        !self.docs.ci_repair_idle(chat).unwrap_or(false)
    }

    fn working(&self, chat: &str) -> bool {
        self.docs.turn_running(chat)
    }

    async fn send(&self, chat: &ChatCheckout, prompt: &str) -> Result<bool, EngineError> {
        self.docs
            .dispatch_ci_repair(
                &chat.id,
                &chat.cwd,
                &chat.branch,
                prompt,
                &crate::new_id(),
                || Ok(()),
            )
            .await
    }

    fn project(&self, source: Option<&str>, root: &Path) -> Result<String, EngineError> {
        if let Some(id) = source
            && let Some(space) = self.workspace.chat(id)?.and_then(|chat| chat.space_id)
        {
            return Ok(space);
        }
        let root = std::fs::canonicalize(root)?;
        self.workspace
            .read_spaces()?
            .into_iter()
            .find(|space| {
                space.device_id == self.workspace.device_id()
                    && std::fs::canonicalize(&space.path).is_ok_and(|path| path == root)
            })
            .map(|space| space.id)
            .ok_or_else(|| other("Add this repository as a project first."))
    }

    async fn create_worktree(&self, root: &Path, base: &str) -> Result<Worktree, EngineError> {
        self.repos.create_worktree(root, base).await
    }

    async fn name_branch(&self, worktree: &Worktree, title: &str) -> Result<String, EngineError> {
        self.repos
            .rename_worktree_branch(Path::new(&worktree.path), &worktree.branch, title)
            .await
    }

    async fn delete_worktree(&self, root: &Path, worktree: &Worktree) {
        let _ = self
            .repos
            .delete_worktree(root, Path::new(&worktree.path))
            .await;
    }

    fn start_chat(
        &self,
        source: Option<&str>,
        project: &str,
        worktree: &Worktree,
        branch: &str,
        title: &str,
    ) -> Result<String, EngineError> {
        let source = source.and_then(|id| self.workspace.chat(id).ok().flatten());
        // The new chat starts like the one it was opened from, ready to edit.
        let config = source
            .and_then(|chat| chat.config)
            .or_else(|| {
                let mut chats = self.workspace.read_chats().ok()?;
                chats.retain(|c| c.space_id.as_deref() == Some(project) && c.config.is_some());
                chats.into_iter().max_by_key(|c| c.created_at)?.config
            })
            .map(|mut config| {
                config.plan = false;
                config
            });
        let id = crate::new_id();
        self.workspace.create_chat(
            &id,
            Some(project),
            None,
            config,
            Some(worktree.path.clone()),
        )?;
        self.workspace.rename_chat(&id, title)?;
        self.workspace.set_chat_branch(&id, branch)?;
        Ok(id)
    }

    async fn follow(&self, chat: &str, worktree: &Worktree, url: &str) {
        self.docs.stamp_source_context(chat, &worktree.path).await;
        if let Err(error) = self.watches.adopt(chat, url, true) {
            tracing::debug!(%error, "stacked pull request not watched");
        }
    }
}
