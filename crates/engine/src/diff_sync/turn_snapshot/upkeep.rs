//! What saved latest-turn bases cost over time: a deleted chat's base goes, and
//! bases saved as a full copy of their repository are rewritten small.
use super::persistence::{saved_chats, shrink};
use super::*;
use crate::diff_sync::{CheckoutDiffSync, DiffSyncInner, lock};
use std::sync::Weak;

/// Startup comes first; nothing waits for this.
const START_DELAY: Duration = Duration::from_secs(30);
/// Between two rewrites, so a long list never keeps a disk busy.
const PAUSE: Duration = Duration::from_millis(250);
/// Files from before a message go this long after the chat's last message,
/// except those that Undo still needs.
const KEEP_MESSAGE_FILES: Duration = Duration::from_secs(30 * 24 * 60 * 60);

impl CheckoutDiffSync {
    /// The chat was deleted: free its base in the background.
    pub(crate) fn forget_chat(&self, chat_id: &str) {
        let inner = Arc::clone(&self.inner);
        let chat = chat_id.to_owned();
        tokio::spawn(async move { forget(&inner, &chat).await });
    }

    pub(in crate::diff_sync) fn start_upkeep(&self) {
        let inner = Arc::downgrade(&self.inner);
        let cancel = self.inner.cancel.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = cancel.cancelled() => {}
                _ = async {
                    tokio::time::sleep(START_DELAY).await;
                    upkeep(&inner, PAUSE).await;
                } => {}
            }
        });
    }
}

async fn upkeep(inner: &Weak<DiffSyncInner>, pause: Duration) {
    let Some(data) = inner.upgrade().map(|i| i.repos.data_dir().to_path_buf()) else {
        return;
    };
    let (chats, with_message_files) =
        tokio::task::spawn_blocking(move || (saved_chats(&data), message_files::chats(&data)))
            .await
            .unwrap_or_default();
    for chat in with_message_files {
        let Some(inner) = inner.upgrade() else { return };
        if inner.workspace.chat_deleted(&chat) {
            put_back::forget_message_files(&inner, &chat).await;
        } else {
            put_back::expire_message_files(&inner, &chat, KEEP_MESSAGE_FILES).await;
        }
    }
    for chat in chats {
        let Some(inner) = inner.upgrade() else { return };
        // Only a recorded deletion counts. A chat this workspace cannot see may
        // belong to another account, or may not have synced yet.
        if inner.workspace.chat_deleted(&chat) {
            forget(&inner, &chat).await;
            continue;
        }
        match shrink_saved(&inner, &chat).await {
            Ok(false) => continue,
            Ok(true) => {}
            Err(error) => {
                tracing::debug!(%chat, %error, "diff-sync: saved turn kept as it was");
            }
        }
        drop(inner);
        tokio::time::sleep(pause).await;
    }
}

async fn forget(inner: &Arc<DiffSyncInner>, chat: &str) {
    put_back::forget_message_files(inner, chat).await;
    crate::rewind::Removed::forget(inner.repos.data_dir(), chat);
    let turn = lock(&inner.turn_gates)
        .entry(chat.to_owned())
        .or_default()
        .clone();
    let _turn = turn.lock().await;
    // A pack still being written sees the new generation and removes itself.
    *lock(&inner.turn_gens).entry(chat.to_owned()).or_default() += 1;
    let persist = lock(&inner.persist_gates)
        .entry(chat.to_owned())
        .or_default()
        .clone();
    let _persist = persist.lock().await;
    let data = inner.repos.data_dir();
    let mut trees = lock(&inner.turn_trees);
    let held = trees.remove(chat);
    let saved = load_saved(data, chat).ok().flatten();
    if let Err(error) = forget_saved(data, chat) {
        tracing::debug!(%chat, %error, "diff-sync: deleted chat's turn kept");
        return;
    }
    // Each goes with its last reader.
    for snapshot in held.into_iter().chain(saved) {
        snapshot.tree.retire();
    }
}

/// True when the chat's saved base was rewritten.
async fn shrink_saved(inner: &DiffSyncInner, chat: &str) -> Result<bool, EngineError> {
    let data = inner.repos.data_dir();
    let turn = lock(&inner.turn_gens).get(chat).copied();
    let Some(small) = shrink(data, chat).await? else {
        return Ok(false);
    };
    // A turn takes its generation before it looks at the previous base, and
    // both happen under or before this lock: it sees the old base or the new.
    let mut trees = lock(&inner.turn_trees);
    if lock(&inner.turn_gens).get(chat).copied() != turn || !small.replaces_current(data) {
        return Ok(false);
    }
    let old = match trees.get(chat).cloned() {
        Some(held) => Some(held),
        None => load_saved(data, chat)?,
    };
    let tree = small.publish(data)?;
    if let Some(held) = trees.get_mut(chat) {
        held.tree = tree;
    }
    if let Some(old) = old {
        old.tree.retire();
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{fixture, git};
    use super::*;
    use crate::workspace_host::{WorkspaceHost, WorkspaceHostConfig};
    use zuse_sync::DocsStore;

    #[tokio::test]
    async fn upkeep_frees_deleted_chats_and_never_ones_it_cannot_see() {
        let temp = tempfile::tempdir().unwrap();
        let (root, repos, data) = fixture(temp.path()).await;
        std::fs::write(root.join("b.txt"), "second\n").unwrap();
        git(&root, &["add", "."]).await;
        git(&root, &["commit", "-m", "Second"]).await;
        let store = Arc::new(DocsStore::open(temp.path().join("store")).unwrap());
        let workspace = WorkspaceHost::open(
            store,
            WorkspaceHostConfig {
                device_id: "host".into(),
                device_name: "Test host".into(),
                platform: "linux".into(),
                org_id: "test-org".into(),
                user_id: "test-user".into(),
                edge: None,
                local_only: false,
            },
        )
        .unwrap();
        for chat in ["deleted", "kept"] {
            workspace
                .create_chat(chat, None, Some("host"), None, None)
                .unwrap();
        }
        let sync = CheckoutDiffSync::start(repos.clone(), workspace.clone(), "host", None);
        for chat in ["deleted", "kept", "another-account"] {
            snapshot_tree(&repos, &root)
                .await
                .unwrap()
                .persist_full(&data, chat, &root, chrono::Utc::now())
                .await
                .unwrap();
        }
        // Open in the Changes pane while the base underneath is rewritten.
        let open = sync.turn_snapshot("kept").unwrap();
        workspace.delete_chat("deleted").unwrap();
        upkeep(&Arc::downgrade(&sync.inner), Duration::ZERO).await;

        assert!(load_saved(&data, "deleted").unwrap().is_none());
        for chat in ["kept", "another-account"] {
            let saved = load_saved(&data, chat).unwrap().unwrap();
            assert_eq!(saved.tree.tree(), open.tree.tree());
            assert!(saved.tree.store.dir.join("pin.json").exists());
        }
        assert!(open.tree.store.dir.exists(), "a reader keeps its base");

        // Deleting a chat now frees its base without waiting for a restart,
        // but not from under a diff that is still reading it.
        let reader = sync.turn_snapshot("kept").unwrap();
        let dir = reader.tree.store.dir.clone();
        forget(&sync.inner, "kept").await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(dir.exists(), "a reader keeps its base");
        drop(reader);
        for _ in 0..200 {
            if !dir.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(!dir.exists());
        assert!(sync.turn_snapshot("kept").is_none());
        sync.shutdown().await;
    }

    #[tokio::test]
    async fn quiet_chats_keep_only_the_files_that_undo_needs() {
        use message_files::{MessageFiles, Undo};
        let temp = tempfile::tempdir().unwrap();
        let (root, repos, data) = fixture(temp.path()).await;
        let month = Duration::from_secs(30 * 24 * 60 * 60);
        for (chat, undo, old) in [
            ("quiet", false, true),
            ("undo", true, true),
            ("recent", false, false),
        ] {
            let files = MessageFiles::of(&data, chat).unwrap();
            let snapshot = snapshot_tree(&repos, &root).await.unwrap();
            files.keep("m1", &root, &snapshot).await.unwrap();
            if undo {
                let mut index = files.load().unwrap();
                index.undo = Some(Undo {
                    before: files.pack(&root, &snapshot, None).await.unwrap(),
                    put_back: index.before("m1").unwrap().clone(),
                    edited: Default::default(),
                });
                files.save(&index).unwrap();
            }
            if old {
                files.age(month * 2);
            }
            files.expire(month).unwrap();
            let index = files.load().unwrap();
            assert_eq!(index.before("m1").is_some(), !old, "{chat}");
            assert_eq!(index.undo.is_some(), undo, "{chat}");
            if let Some(undo) = index.undo {
                files.open(&undo.before).unwrap();
                files.open(&undo.put_back).unwrap();
            }
        }
    }
}
