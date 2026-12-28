//! Settings → Storage.
use super::*;
use zuse_protocol::storage::{ClearArchiveFilesRequest, StorageSettings, StorageUsage};

impl EngineRpc {
    pub(super) async fn storage_usage(&self) -> Result<StorageUsage, RpcError> {
        let failed = |error: crate::EngineError| RpcError::Failed(error.to_string());
        let chats = self.workspace.read_chats().map_err(failed)?;
        let archives = self.archives.clone();
        let data = self.repos.data_dir().to_path_buf();
        tokio::task::spawn_blocking(move || {
            use crate::archives::folder_size;
            // Separate folders, so walking them side by side does not compete
            // for the same files.
            let (worktrees, kept, turns, workspaces, stored) = std::thread::scope(|scope| {
                let worktrees = scope.spawn(|| archives.worktrees_size());
                let kept = scope.spawn(|| folder_size(archives.root()));
                let turns = scope.spawn(|| {
                    folder_size(&data.join("turn-snapshots"))
                        + folder_size(&data.join(crate::diff_sync::MESSAGE_FILES_DIR))
                });
                let workspaces = scope.spawn(|| folder_size(&data.join("workspaces")));
                let stored = archives.stored(&chats);
                (
                    worktrees.join().unwrap_or_default(),
                    kept.join().unwrap_or_default(),
                    turns.join().unwrap_or_default(),
                    workspaces.join().unwrap_or_default(),
                    stored,
                )
            });
            Ok(StorageUsage {
                settings: archives.storage_settings(),
                disk_free_bytes: crate::machine_resources::disk(&data)
                    .map(|(used, total)| total.saturating_sub(used)),
                worktrees_bytes: worktrees,
                archives_bytes: kept,
                turns_bytes: turns,
                chats_bytes: workspaces,
                archives: stored?,
            })
        })
        .await
        .map_err(|error| RpcError::Failed(error.to_string()))?
        .map_err(failed)
    }

    pub(super) async fn set_storage_settings(
        &self,
        settings: StorageSettings,
    ) -> Result<StorageUsage, RpcError> {
        let failed = |error: crate::EngineError| RpcError::Failed(error.to_string());
        {
            // A cleanup under way finishes its archive by the old limit first.
            let _exclusive = self.sessions.archive_exclusive().await;
            self.archives
                .set_storage_settings(&settings)
                .map_err(failed)?;
        }
        let sessions = self.sessions.clone();
        self.archives
            .clear_expired(chrono::Utc::now(), || sessions.archive_exclusive())
            .await
            .map_err(failed)?;
        self.storage_usage().await
    }

    pub(super) async fn clear_archive_files(
        &self,
        request: ClearArchiveFilesRequest,
    ) -> Result<StorageUsage, RpcError> {
        let failed = |error: crate::EngineError| RpcError::Failed(error.to_string());
        let guard = self.sessions.archive_exclusive().await;
        let archives = self.archives.clone();
        // Moving is quick; nothing waits while the files are deleted.
        tokio::task::spawn_blocking(move || {
            // One archive that changed must not keep the others.
            let mut outcome = Ok(());
            for archive in &request.archives {
                let moved = archives.set_aside(&archive.id, &archive.paths);
                outcome = outcome.and(moved);
            }
            drop(guard);
            archives.empty_trash();
            outcome
        })
        .await
        .map_err(|error| RpcError::Failed(error.to_string()))?
        .map_err(failed)?;
        self.storage_usage().await
    }
}
