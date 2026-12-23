//! Worktree environments over RPC, and the teardown that runs before a
//! worktree's files are removed.
use super::*;
use crate::sessions::RemovalFence;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use zuse_protocol::{Chat, ProjectEnvironment, Space, WorktreeTeardown};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetProjectEnvironmentParams {
    space_id: String,
    /// Absent to follow `zuse.json`.
    #[serde(default)]
    environment: Option<ProjectEnvironment>,
}

/// Why a worktree's files are about to go.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Removal {
    Archive,
    Delete,
}

/// The worktree stays although its services were just taken down.
pub(super) fn note_teardown_ran(error: &mut RpcError) {
    if let RpcError::Failed(message) = error {
        let end = if message.ends_with('.') { "" } else { "." };
        message.push_str(end);
        message.push_str(" The teardown action already ran. Run setup again before you continue.");
    }
}

/// A thread with its side chats and its other conversations.
pub(super) fn chat_family(chats: &[Chat], chat: &Chat) -> HashSet<String> {
    let mut family = HashSet::from([chat.id.clone()]);
    loop {
        let before = family.len();
        for row in chats {
            let related = [&row.parent_chat_id, &row.thread_id]
                .into_iter()
                .flatten()
                .any(|id| family.contains(id));
            if row.device_id == chat.device_id && related {
                family.insert(row.id.clone());
            }
        }
        if family.len() == before {
            return family;
        }
    }
}

impl EngineRpc {
    pub(super) async fn set_project_environment(
        &self,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let p: SetProjectEnvironmentParams = parse_params(params)?;
        let space = self.local_project_action_space(&p.space_id)?;
        let actions = self.project_actions.clone();
        let snapshot = tokio::task::spawn_blocking(move || {
            actions.set_environment(&space.id, Path::new(&space.path), p.environment)
        })
        .await
        .map_err(|error| RpcError::Failed(error.to_string()))?
        .map_err(|error| RpcError::Failed(error.to_string()))?;
        RpcReply::value(&snapshot)
    }

    pub(super) async fn get_worktree_environment(
        &self,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let p: ChatParams = parse_params(params)?;
        let cwd = self
            .workspace
            .chat(&p.chat_id)
            .map_err(|error| RpcError::Failed(error.to_string()))?
            .filter(|chat| chat.device_id == self.doc_host.device_id())
            .and_then(|chat| chat.cwd);
        let Some(cwd) = cwd else {
            return RpcReply::value(&serde_json::Value::Null);
        };
        let environments = self.project_actions.environments().clone();
        let environment = tokio::task::spawn_blocking(move || environments.get(Path::new(&cwd)))
            .await
            .map_err(|error| RpcError::Failed(error.to_string()))?
            .map_err(|error| RpcError::Failed(error.to_string()))?;
        RpcReply::value(&environment)
    }

    /// Give the worktree of a restored chat ports again. Other folders are
    /// left alone.
    pub(super) async fn ensure_chat_environment(&self, chat_id: &str) {
        let Ok(Some(chat)) = self.workspace.chat(chat_id) else {
            return;
        };
        let Some((space, checkout)) = self.managed_worktree(&chat).await else {
            return;
        };
        if let Err(error) = self
            .project_actions
            .ensure_worktree(Some(&space.id), Path::new(&space.path), &checkout)
            .await
        {
            tracing::warn!(chat = %chat_id, %error, "worktree environment not restored");
        }
    }

    /// The project and folder of a chat's worktree, when Zuse created it and
    /// its files are present.
    async fn managed_worktree(&self, chat: &Chat) -> Option<(Space, PathBuf)> {
        let cwd = PathBuf::from(chat.cwd.as_deref()?);
        if !cwd.is_absolute() || !cwd.exists() {
            return None;
        }
        let space = self.workspace.space(chat.space_id.as_deref()?).ok()??;
        self.is_managed(Path::new(&space.path), &cwd)
            .await
            .then_some((space, cwd))
    }

    async fn is_managed(&self, repo: &Path, worktree: &Path) -> bool {
        let root = self.repos.worktree_settings().effective_directory;
        self.archives
            .managed_checkout(repo, worktree, Path::new(&root))
            .await
            .unwrap_or(false)
    }

    /// The current project at a folder, for requests that only name its path.
    pub(super) fn project_at(&self, repo: &Path) -> Option<Space> {
        let mut spaces = self.workspace.read_spaces().ok()?;
        spaces.retain(|space| space.device_id == self.doc_host.device_id());
        crate::project_actions::space_at(&spaces, repo).cloned()
    }

    /// This computer's chats that work in `checkout`, a canonical path.
    fn chats_in<'a>(&self, chats: &'a [Chat], checkout: &Path) -> Vec<&'a Chat> {
        chats
            .iter()
            .filter(|row| {
                row.device_id == self.doc_host.device_id()
                    && row.cwd.as_deref().is_some_and(|path| {
                        std::fs::canonicalize(path).is_ok_and(|path| path == checkout)
                    })
            })
            .collect()
    }

    /// Run the project's teardown action in a chat's worktree, if removing the
    /// chat is about to remove that worktree. Agents and terminals in it are
    /// stopped first, so nothing starts again what the action stops.
    ///
    /// The action runs without the archive lock: it may take minutes, and that
    /// lock holds back every other chat on the computer. The returned fence
    /// keeps queued and new messages from starting a turn instead; hold it
    /// until the removal, which checks everything again, is over.
    pub(super) async fn teardown_before_removal(
        &self,
        chat_id: &str,
        removal: Removal,
    ) -> Option<(WorktreeTeardown, RemovalFence)> {
        let chat = self.workspace.chat(chat_id).ok()??;
        if chat.device_id != self.doc_host.device_id()
            || chat.parent_chat_id.is_some()
            || chat.thread_id.is_some()
        {
            return None;
        }
        let space = self.workspace.space(chat.space_id.as_deref()?).ok()??;
        let action = self
            .project_actions
            .teardown_action(&space.id, Path::new(&space.path))?;
        let (_, cwd) = self.managed_worktree(&chat).await?;
        let checkout = std::fs::canonicalize(&cwd).ok()?;
        let fence = {
            let _exclusive = self.sessions.archive_exclusive().await;
            let chats = self.workspace.read_chats().ok()?;
            let family = chat_family(&chats, &chat);
            let in_checkout = self.chats_in(&chats, &checkout);
            // An archived chat can still restore the worktree, so it only
            // allows an archive.
            let kept = in_checkout.iter().any(|row| {
                !family.contains(&row.id) && (removal == Removal::Delete || !row.archived)
            });
            if kept || (removal == Removal::Delete && self.terminals.has_live_checkout(&checkout)) {
                return None;
            }
            let ending = family
                .into_iter()
                .chain(in_checkout.iter().map(|row| row.id.clone()))
                .collect();
            self.stop_worktree(ending, &checkout).await.ok()?
        };
        let teardown = crate::project_actions::run_project_teardown(
            &self.terminals,
            &action,
            Path::new(&space.path),
            &checkout,
            chat_id,
        )
        .await;
        Some((teardown, fence))
    }

    /// End everything running in a worktree and keep it from starting again
    /// while the fence is held.
    async fn stop_worktree(
        &self,
        chats: HashSet<String>,
        checkout: &Path,
    ) -> Result<RemovalFence, crate::EngineError> {
        let fence = self.sessions.fence_for_removal(chats.iter().cloned());
        for id in &chats {
            self.sessions.end_for_archive(id).await?;
        }
        self.terminals.close_checkout(checkout).await?;
        Ok(fence)
    }

    /// Delete a worktree by path. Its teardown action runs only when the path
    /// is a worktree Zuse created for the project. The caller already holds a
    /// filesystem admission, so this must not wait for the archive lock.
    pub(super) async fn delete_worktree(
        &self,
        repo: &Path,
        worktree: PathBuf,
    ) -> Result<Option<WorktreeTeardown>, RpcError> {
        let failed = |error: crate::EngineError| RpcError::Failed(error.to_string());
        let action = self.project_at(repo).and_then(|space| {
            self.project_actions
                .teardown_action(&space.id, Path::new(&space.path))
        });
        let (mut teardown, mut _fence) = (None, None);
        if let Some(action) = action
            && let Ok(checkout) = std::fs::canonicalize(&worktree)
            && self.is_managed(repo, &checkout).await
        {
            let chats = self.workspace.read_chats().map_err(failed)?;
            let ending: HashSet<String> = self
                .chats_in(&chats, &checkout)
                .iter()
                .map(|row| row.id.clone())
                .collect();
            let owner = ending.iter().min().cloned();
            _fence = Some(
                self.stop_worktree(ending, &checkout)
                    .await
                    .map_err(failed)?,
            );
            let mut ran = crate::project_actions::run_project_teardown(
                &self.terminals,
                &action,
                repo,
                &checkout,
                owner.as_deref().unwrap_or_default(),
            )
            .await;
            // No chat could list its output.
            if owner.is_none()
                && let Some(terminal) = ran.terminal_id.take()
            {
                let _ = self.terminals.close(&terminal);
            }
            teardown = Some(ran);
        }
        self.repos
            .delete_worktree(repo, &worktree)
            .await
            .map_err(failed)?;
        self.release_worktree(worktree, Removal::Delete, None).await;
        Ok(teardown)
    }

    /// Free the ports of a removed worktree. `teardown` is kept with it so an
    /// archived chat can still show how that went.
    pub(super) async fn release_worktree(
        &self,
        worktree: PathBuf,
        removal: Removal,
        teardown: Option<WorktreeTeardown>,
    ) {
        let environments = self.project_actions.environments().clone();
        let released = tokio::task::spawn_blocking(move || match removal {
            Removal::Archive => environments.release(&worktree, teardown),
            Removal::Delete => environments.forget(&worktree),
        })
        .await;
        match released {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::warn!(%error, "worktree ports not released"),
            Err(error) => tracing::warn!(%error, "worktree ports not released"),
        }
    }
}
