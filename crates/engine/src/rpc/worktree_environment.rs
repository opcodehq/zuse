//! Worktree environments over RPC, and the teardown that runs before a
//! worktree's files are removed.
use super::*;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use zuse_protocol::{Chat, ProjectEnvironment, WorktreeTeardown};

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
        let Some((repo, checkout)) = self.managed_worktree(&chat).await else {
            return;
        };
        if let Err(error) = self.project_actions.ensure_worktree(&repo, &checkout).await {
            tracing::warn!(chat = %chat_id, %error, "worktree environment not restored");
        }
    }

    /// The project and folder of a chat's worktree, when Zuse created it and
    /// its files are present.
    async fn managed_worktree(&self, chat: &Chat) -> Option<(PathBuf, PathBuf)> {
        let cwd = PathBuf::from(chat.cwd.as_deref()?);
        if !cwd.is_absolute() || !cwd.exists() {
            return None;
        }
        let space = self.workspace.space(chat.space_id.as_deref()?).ok()??;
        let repo = PathBuf::from(space.path);
        let root = self.repos.worktree_settings().effective_directory;
        self.archives
            .managed_checkout(&repo, &cwd, Path::new(&root))
            .await
            .ok()
            .filter(|managed| *managed)?;
        Some((repo, cwd))
    }

    /// Run the project's teardown action in a chat's worktree, if removing the
    /// chat is about to remove that worktree. Agents and terminals in it are
    /// stopped first, so nothing starts again what the action stops.
    ///
    /// The action runs without the archive lock: it may take minutes, and that
    /// lock holds back every other chat on the computer. The removal that
    /// follows checks everything again.
    pub(super) async fn teardown_before_removal(
        &self,
        chat_id: &str,
        removal: Removal,
    ) -> Option<WorktreeTeardown> {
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
            .teardown_action(Path::new(&space.path))?;
        let (repo, cwd) = self.managed_worktree(&chat).await?;
        let checkout = std::fs::canonicalize(&cwd).ok()?;
        {
            let _exclusive = self.sessions.archive_exclusive().await;
            let chats = self.workspace.read_chats().ok()?;
            let family = chat_family(&chats, &chat);
            let in_checkout: Vec<&Chat> = chats
                .iter()
                .filter(|row| {
                    row.device_id == chat.device_id
                        && row.cwd.as_deref().is_some_and(|path| {
                            std::fs::canonicalize(path).is_ok_and(|path| path == checkout)
                        })
                })
                .collect();
            // An archived chat can still restore the worktree, so it only
            // allows an archive.
            let kept = in_checkout.iter().any(|row| {
                !family.contains(&row.id) && (removal == Removal::Delete || !row.archived)
            });
            if kept
                || (removal == Removal::Delete && self.terminals.has_live_checkout(&checkout))
            {
                return None;
            }
            let ending = family.iter().chain(in_checkout.iter().map(|row| &row.id));
            for id in ending {
                self.sessions.end_for_archive(id).await.ok()?;
            }
            self.terminals.close_checkout(&checkout).await.ok()?;
        }
        Some(
            crate::project_actions::run_project_teardown(
                &self.terminals,
                &action,
                &repo,
                &checkout,
                chat_id,
            )
            .await,
        )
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
