//! One admission barrier per serving Authority (including all its clones).
//! Register synchronously, before spawning the pollers: the gateway or mailbox
//! may be polled before either spawned task runs. Disabled pollers never block.
use std::time::Duration;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Disabled,
    Checking,
    Swap,
    Done,
}
#[derive(Clone, Copy, Default)]
struct State {
    generation: u64,
    runtime: Phase,
    harness: Phase,
}

#[derive(Clone)]
pub(crate) struct Admission(watch::Sender<State>);
impl Default for Admission {
    fn default() -> Self {
        Self(watch::channel(State::default()).0)
    }
}
impl Admission {
    pub fn runtime(&self) {
        self.0.send_modify(|s| s.runtime = Phase::Checking);
    }
    pub fn harness(&self) {
        self.0.send_modify(|s| s.harness = Phase::Checking);
    }
    pub fn wake(&self) {
        self.0.send_modify(|s| {
            s.generation += 1;
            for phase in [&mut s.runtime, &mut s.harness] {
                if *phase != Phase::Disabled {
                    *phase = Phase::Checking;
                }
            }
        });
    }
    pub fn generation(&self) -> u64 {
        self.0.borrow().generation
    }
    pub async fn changed(&self, generation: u64) {
        let mut rx = self.0.subscribe();
        let _ = rx.wait_for(|s| s.generation != generation).await;
    }
    pub fn runtime_done(&self, generation: u64, swap: bool) {
        self.0.send_modify(|s| {
            if s.generation == generation {
                s.runtime = if swap { Phase::Swap } else { Phase::Done };
            }
        });
    }
    pub fn harness_done(&self, generation: u64) {
        self.0.send_modify(|s| {
            if s.generation == generation {
                s.harness = Phase::Done;
            }
        });
    }
    pub fn release_swap(&self) {
        self.0.send_if_modified(|s| {
            if s.runtime != Phase::Swap {
                return false;
            }
            s.runtime = Phase::Done;
            true
        });
    }
    pub fn can_swap(&self) -> bool {
        let state = *self.0.borrow();
        state.runtime != Phase::Checking && state.harness != Phase::Checking
    }
    /// During checkout the diagnostic gateway is still attached. A runtime
    /// swap must wait for checkout to drain and the active loop to take over;
    /// skip early dispatch rather than waiting for an impossible swap here.
    async fn early_start(&self, cancel: &CancellationToken) -> bool {
        let mut rx = self.0.subscribe();
        tokio::select! {
            biased;
            _ = cancel.cancelled() => false,
            ready = rx.wait_for(|s| s.runtime == Phase::Swap || (s.runtime != Phase::Checking && s.harness != Phase::Checking)) => {
                ready.is_ok_and(|s| s.runtime != Phase::Swap)
            }
            _ = tokio::time::sleep(Duration::from_secs(10)) => {
                tracing::info!("updates_pending_deferring_fast_start");
                false
            }
        }
    }
    /// A slow object store must not strand work. Leave the pollers running;
    /// after timeout the normal idle checks still apply to any eventual swap.
    pub async fn wait(&self, cancel: &CancellationToken) -> bool {
        let mut rx = self.0.subscribe();
        tokio::select! {
            biased;
            _ = cancel.cancelled() => false,
            _ = rx.wait_for(|s| !matches!(s.runtime, Phase::Checking | Phase::Swap) && s.harness != Phase::Checking) => true,
            _ = tokio::time::sleep(Duration::from_secs(45)) => {
                tracing::warn!("before_work_update_check_timed_out");
                true
            }
        }
    }
}

impl crate::Authority {
    /// Whether preparation may open agent execution before checkout ends.
    pub async fn updates_allow_early_start(&self, cancel: &CancellationToken) -> bool {
        self.admission.early_start(cancel).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn fast_start_preserves_no_update_path_but_defers_a_swap_to_active_serving() {
        let gate = Admission::default();
        let cancel = CancellationToken::new();
        assert!(gate.early_start(&cancel).await);
        gate.harness();
        gate.runtime();
        gate.runtime_done(0, false);
        assert!(futures::poll!(Box::pin(gate.early_start(&cancel))).is_pending());
        gate.harness_done(0);
        assert!(gate.early_start(&cancel).await);
        gate.runtime_done(0, true);
        assert!(!gate.early_start(&cancel).await);
        assert!(futures::poll!(Box::pin(gate.wait(&cancel))).is_pending());
    }
    #[tokio::test]
    async fn admission_waits_for_both_pollers_and_swap_and_fences_old_results() {
        let gate = Admission::default();
        let cancel = CancellationToken::new();
        assert!(gate.wait(&cancel).await);
        gate.runtime();
        gate.harness();
        let old = gate.generation();
        gate.runtime_done(old, true);
        assert!(!gate.can_swap());
        gate.harness_done(old);
        assert!(gate.can_swap());
        assert!(futures::poll!(Box::pin(gate.wait(&cancel))).is_pending());
        gate.runtime_done(old, false);
        assert!(gate.wait(&cancel).await);
        gate.wake();
        gate.changed(old).await;
        gate.runtime_done(old, false);
        gate.harness_done(gate.generation());
        assert!(!gate.can_swap());
        assert!(futures::poll!(Box::pin(gate.wait(&cancel))).is_pending());
        cancel.cancel();
        assert!(!gate.wait(&cancel).await);
    }
}
