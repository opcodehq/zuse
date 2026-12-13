//! Wake generation for background pollers. Message admission never consults it.
use tokio::sync::watch;

#[derive(Clone)]
pub(crate) struct Admission(watch::Sender<u64>);
impl Default for Admission {
    fn default() -> Self {
        Self(watch::channel(0).0)
    }
}
impl Admission {
    pub fn wake(&self) {
        self.0.send_modify(|generation| *generation += 1);
    }
    pub fn generation(&self) -> u64 {
        *self.0.borrow()
    }
    pub async fn changed(&self, generation: u64) {
        let mut rx = self.0.subscribe();
        let _ = rx.wait_for(|current| *current != generation).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn wake_invalidates_only_background_work() {
        let wake = Admission::default();
        let generation = wake.generation();
        assert!(futures::poll!(Box::pin(wake.changed(generation))).is_pending());
        wake.wake();
        wake.changed(generation).await;
    }
}
