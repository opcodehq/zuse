//! The handoff capture fence: per folder, not per computer.
//!
//! A capture reads a chat's checkout (HEAD, index, worktree, untracked
//! files) and must never read files an agent is writing. Only the chats that
//! work in that folder are fenced while it runs: their new turns and steers
//! wait for it. Chats in other folders keep running.
//!
//! ```text
//! archive_exclusive ─▶ check the folder's chats are idle ─▶ fence them
//!   ─▶ release the computer-wide lock ─▶ capture ─▶ drop the fence
//! ```
use super::*;

/// Held for one capture; dropping it lets the fenced chats' turns start.
pub(crate) struct HandoffFence {
    inner: Arc<Inner>,
    chats: Vec<String>,
    folder: Option<std::path::PathBuf>,
}

impl HandoffFence {
    /// Also hold off changes to `folder`, a canonical checkout root, that
    /// name no chat.
    pub(crate) fn with_folder(mut self, folder: std::path::PathBuf) -> Self {
        lock(&self.inner.fenced_folders).push(folder.clone());
        self.folder = Some(folder);
        self
    }
}

impl Drop for HandoffFence {
    fn drop(&mut self) {
        {
            let mut fenced = lock(&self.inner.handoff_fenced);
            for chat in &self.chats {
                if let Some(count) = fenced.get_mut(chat) {
                    *count -= 1;
                    if *count == 0 {
                        fenced.remove(chat);
                    }
                }
            }
        }
        if let Some(folder) = &self.folder {
            let mut fenced = lock(&self.inner.fenced_folders);
            if let Some(at) = fenced.iter().position(|other| other == folder) {
                fenced.swap_remove(at);
            }
        }
        self.inner.handoff_released.notify_waiters();
    }
}

impl SessionsEngine {
    /// Fence `chats` for a capture. Take it while holding
    /// [`Self::archive_exclusive`], after checking that they are idle, so no
    /// admission slips in between the check and the fence.
    pub(crate) fn fence_for_handoff(
        &self,
        chats: impl IntoIterator<Item = String>,
    ) -> HandoffFence {
        let chats: Vec<String> = chats.into_iter().collect();
        let mut fenced = lock(&self.inner.handoff_fenced);
        for chat in &chats {
            *fenced.entry(chat.clone()).or_default() += 1;
        }
        HandoffFence {
            inner: self.inner.clone(),
            chats,
            folder: None,
        }
    }

    pub(crate) fn handoff_fenced(&self, chat_id: &str) -> bool {
        lock(&self.inner.handoff_fenced).contains_key(chat_id)
    }

    /// The filesystem admission for work in `chat_id`, after any handoff
    /// capture of its folder has finished. Captures take seconds; work in
    /// other folders never waits.
    pub(crate) async fn chat_admission(
        &self,
        chat_id: &str,
    ) -> tokio::sync::OwnedRwLockReadGuard<()> {
        self.admission_unless(|| self.handoff_fenced(chat_id)).await
    }

    /// [`Self::chat_admission`] for a request that names folders, not a chat.
    pub(crate) async fn folder_admission(
        &self,
        folders: &[std::path::PathBuf],
    ) -> tokio::sync::OwnedRwLockReadGuard<()> {
        self.admission_unless(|| {
            let fenced = lock(&self.inner.fenced_folders);
            let inside =
                |folder: &std::path::PathBuf| folders.iter().any(|path| path.starts_with(folder));
            fenced.iter().any(inside)
        })
        .await
    }

    async fn admission_unless(
        &self,
        fenced: impl Fn() -> bool,
    ) -> tokio::sync::OwnedRwLockReadGuard<()> {
        loop {
            let released = self.inner.handoff_released.notified();
            tokio::pin!(released);
            released.as_mut().enable();
            let admission = self.filesystem_admission().await;
            if !fenced() {
                return admission;
            }
            drop(admission);
            released.await;
        }
    }

    /// Whether `chat_id` may be writing to its folder: a turn in flight or
    /// waiting on the user, background work, a turn being admitted, or a
    /// live voice call.
    pub(crate) fn works_in_folder(&self, chat_id: &str) -> bool {
        self.turn_in_flight(chat_id)
            || self.holds_background_work(chat_id)
            || lock(&self.inner.filesystem_admissions).contains_key(chat_id)
            || lock(&self.inner.runs)
                .get(chat_id)
                .is_some_and(|run| run.voice_active.live())
    }
}
