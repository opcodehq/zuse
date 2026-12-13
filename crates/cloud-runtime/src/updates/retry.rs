//! Idle hints retry promptly; an unchanging busy computer never spins on SQL.
use std::time::{Duration, Instant};
#[derive(Default)]
pub struct SwapRetry {
    failures: u32,
    next: Option<Instant>,
}
impl SwapRetry {
    pub fn ready(&self) -> bool {
        self.next.is_none_or(|n| Instant::now() >= n)
    }
    pub fn delay(&self) -> Duration {
        self.next.map_or(Duration::ZERO, |n| {
            n.saturating_duration_since(Instant::now())
        })
    }
    pub fn rejected(&mut self) -> Duration {
        let delay = Duration::from_secs((1u64 << self.failures.min(6)).min(60));
        self.failures = self.failures.saturating_add(1);
        self.next = Some(Instant::now() + delay);
        delay
    }
    pub fn idle_hint(&mut self) {
        self.failures = 0;
        self.next = None;
    }
    pub async fn wait(&mut self, activity: &dyn super::Activity) {
        tokio::select! {_=tokio::time::sleep(self.delay())=>{},_=activity.idle_hint()=>self.idle_hint()}
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn review_swap_backoff_caps_and_idle_hint_retries_promptly() {
        let mut retry = SwapRetry::default();
        for seconds in [1, 2, 4, 8, 16, 32, 60, 60] {
            assert_eq!(retry.rejected(), Duration::from_secs(seconds));
            assert!(!retry.ready());
        }
        retry.idle_hint();
        assert!(retry.ready());
        assert_eq!(retry.rejected(), Duration::from_secs(1));
    }
}
