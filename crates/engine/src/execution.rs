//! A reversible execution barrier. Closing admission never kills retained processes.
use crate::EngineError;
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::sync::Notify;
tokio::task_local! { static SCOPES:Vec<usize>; }

#[derive(Default)]
struct State {
    closed: bool,
    epoch: u64,
    active: usize,
}
#[derive(Default)]
struct Inner {
    state: Mutex<State>,
    changed: Notify,
    idle_generation: std::sync::atomic::AtomicU64,
    idle: Notify,
}
#[derive(Clone, Default)]
pub struct ExecutionAdmission {
    inner: Arc<Inner>,
}
pub struct ExecutionPermit {
    inner: Arc<Inner>,
}
/// Dropping this token leaves execution closed. Reopening is explicit and scoped
/// to the same engine, after the caller has renewed its runtime authority.
pub struct ExecutionDrain {
    inner: Arc<Inner>,
    epoch: u64,
}
fn state(inner: &Inner) -> MutexGuard<'_, State> {
    inner
        .state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
fn parked() -> EngineError {
    EngineError::Other("runtime_execution_parked".into())
}
impl ExecutionAdmission {
    pub fn enter(&self) -> Result<ExecutionPermit, EngineError> {
        let mut s = state(&self.inner);
        // Nested execution is part of the already admitted operation. Tokio
        // task-local scope is not inherited by newly spawned/background tasks.
        let key = Arc::as_ptr(&self.inner) as usize;
        let nested = SCOPES
            .try_with(|scopes| scopes.contains(&key))
            .unwrap_or(false);
        if s.closed && !nested {
            return Err(parked());
        }
        s.active = s.active.checked_add(1).ok_or_else(parked)?;
        Ok(ExecutionPermit {
            inner: self.inner.clone(),
        })
    }
    pub fn hint_idle(&self) {
        self.inner
            .idle_generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.inner.idle.notify_waiters();
    }
    pub fn idle_generation(&self) -> u64 {
        self.inner
            .idle_generation
            .load(std::sync::atomic::Ordering::SeqCst)
    }
    pub async fn idle_changed(&self, generation: u64) {
        let notified = self.inner.idle.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if self.idle_generation() == generation {
            notified.await;
        }
    }
    pub fn is_closed(&self) -> bool {
        state(&self.inner).closed
    }
    /// Close only when there is no admitted operation. A racing send either
    /// owns its permit first or remains outside this bounded swap boundary.
    pub fn try_close_idle(&self) -> Option<ExecutionDrain> {
        let mut s = state(&self.inner);
        if s.closed || s.active != 0 {
            return None;
        }
        s.epoch = s.epoch.checked_add(1)?;
        s.closed = true;
        Some(ExecutionDrain {
            inner: self.inner.clone(),
            epoch: s.epoch,
        })
    }
    pub fn close(&self) -> Result<ExecutionDrain, EngineError> {
        let mut s = state(&self.inner);
        if s.closed {
            return Err(parked());
        }
        s.epoch = s.epoch.checked_add(1).ok_or_else(parked)?;
        s.closed = true;
        Ok(ExecutionDrain {
            inner: self.inner.clone(),
            epoch: s.epoch,
        })
    }
}
impl ExecutionPermit {
    pub(crate) async fn scope<F: std::future::Future>(self, future: F) -> F::Output {
        let mut scopes = SCOPES.try_with(Clone::clone).unwrap_or_default();
        scopes.push(Arc::as_ptr(&self.inner) as usize);
        let result = SCOPES.scope(scopes, future).await;
        drop(self);
        result
    }
}
impl Drop for ExecutionPermit {
    fn drop(&mut self) {
        let mut s = state(&self.inner);
        s.active = s
            .active
            .checked_sub(1)
            .expect("execution permit belongs to one admission");
        if s.active == 0 {
            self.inner.changed.notify_waiters();
            self.inner
                .idle_generation
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.idle.notify_waiters();
        }
    }
}
impl ExecutionDrain {
    pub async fn drained(&self) {
        loop {
            let notification = self.inner.changed.notified();
            tokio::pin!(notification);
            notification.as_mut().enable();
            if state(&self.inner).active == 0 {
                return;
            }
            notification.await;
        }
    }
    pub fn reopen(self, admission: &ExecutionAdmission) -> Result<(), EngineError> {
        if !Arc::ptr_eq(&self.inner, &admission.inner) {
            return Err(parked());
        }
        let mut s = state(&self.inner);
        if !s.closed || s.epoch != self.epoch || s.active != 0 {
            return Err(parked());
        }
        s.closed = false;
        Ok(())
    }
}

#[cfg(test)]
mod swap_tests {
    use super::*;
    #[tokio::test]
    async fn a_pending_send_excludes_swap_and_a_send_during_swap_is_retried_once() {
        let admission = ExecutionAdmission::default();
        let send = admission.enter().unwrap();
        assert!(
            admission.try_close_idle().is_none(),
            "pending send wins the boundary"
        );
        drop(send);
        let swap = admission.try_close_idle().unwrap();
        assert!(admission.enter().is_err(), "a swap never admits execution");
        // The server's durable envelope stays unleased while this fence is
        // closed; its existing command identity is used after reopening.
        swap.reopen(&admission).unwrap();
        let delivered = admission.enter().unwrap();
        assert!(admission.try_close_idle().is_none());
        drop(delivered);
        assert!(admission.try_close_idle().is_some());
    }
    #[tokio::test]
    async fn review_pending_send_completion_pushes_an_idle_hint() {
        let admission = ExecutionAdmission::default();
        let generation = admission.idle_generation();
        let send = admission.enter().unwrap();
        let wait = admission.idle_changed(generation);
        tokio::pin!(wait);
        assert!(futures::poll!(&mut wait).is_pending());
        drop(send);
        tokio::time::timeout(std::time::Duration::from_millis(100), wait)
            .await
            .unwrap();
    }
}
