//! Keeps chats still while their worktree's teardown action runs.
//!
//! The action may take minutes, too long to hold the computer-wide lock. The
//! chats are neither archived nor deleted yet, so without this a queued
//! message would start a new turn in the worktree being taken down, and
//! archiving would then end that turn and lose the message.
use super::*;

/// Held from before the chats' agents stop until they are archived or
/// deleted. Dropping it lets the chats that stayed active run again.
pub(crate) struct RemovalFence {
    inner: Arc<Inner>,
    chats: Vec<String>,
}

impl Drop for RemovalFence {
    fn drop(&mut self) {
        {
            let mut removing = lock(&self.inner.removing);
            for chat in &self.chats {
                if let Some(count) = removing.get_mut(chat) {
                    *count -= 1;
                    if *count == 0 {
                        removing.remove(chat);
                    }
                }
            }
        }
        // Rows that waited meanwhile. An archived chat's queue stays held.
        if tokio::runtime::Handle::try_current().is_ok()
            && let Some(host) = self.inner.doc_host()
        {
            host.kick_drains();
        }
    }
}

impl SessionsEngine {
    /// Refuse new turns in `chats`. Take it while holding
    /// [`Self::archive_exclusive`] or a filesystem admission, before ending
    /// the chats' runs: a run that ends wakes its queue.
    pub(crate) fn fence_for_removal(
        &self,
        chats: impl IntoIterator<Item = String>,
    ) -> RemovalFence {
        let chats: Vec<String> = chats.into_iter().collect();
        let mut removing = lock(&self.inner.removing);
        for chat in &chats {
            *removing.entry(chat.clone()).or_default() += 1;
        }
        RemovalFence {
            inner: self.inner.clone(),
            chats,
        }
    }

    pub(crate) fn require_not_removing(&self, chat_id: &str) -> Result<(), EngineError> {
        if lock(&self.inner.removing).contains_key(chat_id) {
            return Err(EngineError::Other(
                "This thread is being archived or deleted.".into(),
            ));
        }
        Ok(())
    }
}
