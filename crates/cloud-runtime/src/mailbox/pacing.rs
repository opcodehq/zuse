//! When the mailbox asks the server for commands.
//!
//! The lease is the source of truth and a gateway hint is only a reason to ask
//! now. With a gateway that pushes hints, an idle runtime sleeps until a hint
//! or a long safety timer. Without one (older servers, a dropped socket, an
//! organization computer), it long-polls exactly as before, only longer.
use std::{sync::Arc, time::Duration};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use zuse_rpc::cloud::CommandPush;

/// The server's longest lease wait. Every server accepts it, and it answers
/// at once when a command lands, so a longer wait costs no latency.
pub(super) const LONG_POLL_MS: u32 = zuse_protocol::cloud_commands::WATCH_MAX_WAIT_MS;
/// With push, an idle runtime still asks this often in case a hint was lost.
pub(super) const SAFETY_TIMER: Duration = Duration::from_secs(60);
const BACKOFF_START: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(10);

/// What to do before the next lease request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Plan {
    /// Wait this long first; a hint (or losing push) ends the wait early.
    pub sleep: Option<Duration>,
    /// The `waitMs` sent with the lease.
    pub wait_ms: u32,
}

pub(super) fn plan(push: bool, drain: bool, failures: u32) -> Plan {
    let wait_ms = if push { 0 } else { LONG_POLL_MS };
    let sleep = if failures > 0 {
        Some(
            BACKOFF_START
                .saturating_mul(1 << (failures - 1).min(8))
                .min(BACKOFF_MAX),
        )
    } else if push && !drain {
        Some(SAFETY_TIMER)
    } else {
        None
    };
    Plan { sleep, wait_ms }
}

pub(super) struct Pacer {
    push: Arc<CommandPush>,
    active: watch::Receiver<bool>,
    /// Lease again at once: startup, a hint, or the last page had commands.
    drain: bool,
    failures: u32,
}
impl Pacer {
    pub fn new(push: Arc<CommandPush>) -> Self {
        let active = push.active();
        Self {
            push,
            active,
            drain: true,
            failures: 0,
        }
    }
    pub fn plan(&self) -> Plan {
        plan(*self.active.borrow(), self.drain, self.failures)
    }
    /// A lease page arrived. Keep leasing until one comes back empty.
    pub fn leased(&mut self, commands: usize) {
        self.failures = 0;
        self.drain = commands > 0;
    }
    pub fn failed(&mut self) {
        self.failures = self.failures.saturating_add(1);
    }
    /// Something other than a hint means there may be more to lease, such
    /// as a finished command freeing a slot or its session's next command.
    pub fn wake(&mut self) {
        self.drain = true;
    }
    /// Sleeps as planned. Returns the `waitMs` for the lease that follows,
    /// recomputed because push may have changed while sleeping.
    pub async fn sleep(&mut self, cancel: &CancellationToken, duration: Duration) -> u32 {
        let was_push = *self.active.borrow_and_update();
        let active = &mut self.active;
        let hinted = tokio::select! {
            _ = cancel.cancelled() => false,
            _ = self.push.hinted() => true,
            // Losing the socket ends a push-mode sleep: long-poll instead.
            _ = async {
                while active.changed().await.is_ok() {
                    if *active.borrow_and_update() != was_push {
                        return;
                    }
                }
                std::future::pending::<()>().await
            } => false,
            _ = tokio::time::sleep(duration) => false,
        };
        if hinted {
            self.drain = true;
        }
        self.plan().wait_ms
    }
}
