//! Startup phase timing. Opening the app waits on engine assembly, so every
//! synchronous step on that path is timed and reported in one line:
//! `engine boot phases total_ms=… phases="docs_store=12 workspace=40 …"`.
//! A phase over [`SLOW_PHASE`] is logged at warn level, so a regression shows
//! up in a user's log without anyone turning on debug output.
use std::time::{Duration, Instant};

/// A single startup step taking longer than this delays the first window.
pub const SLOW_PHASE: Duration = Duration::from_millis(250);

/// Measures consecutive phases of one startup path.
pub struct BootPhases {
    what: &'static str,
    started: Instant,
    last: Instant,
    phases: Vec<(&'static str, Duration)>,
}

impl BootPhases {
    pub fn start(what: &'static str) -> Self {
        let now = Instant::now();
        Self {
            what,
            started: now,
            last: now,
            phases: Vec::new(),
        }
    }

    /// Close the phase that ran since the previous mark.
    pub fn mark(&mut self, phase: &'static str) {
        let now = Instant::now();
        let took = now - self.last;
        self.last = now;
        if took >= SLOW_PHASE {
            tracing::warn!(
                path = self.what,
                phase,
                ms = took.as_millis() as u64,
                "slow startup phase"
            );
        }
        self.phases.push((phase, took));
    }

    pub fn total(&self) -> Duration {
        self.last - self.started
    }

    pub fn phases(&self) -> &[(&'static str, Duration)] {
        &self.phases
    }

    /// `name=ms` pairs in order, for the log line.
    pub fn summary(&self) -> String {
        self.phases
            .iter()
            .map(|(phase, took)| format!("{phase}={}", took.as_millis()))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Log the whole path once.
    pub fn finish(self) -> Duration {
        let total = self.total();
        tracing::info!(
            path = self.what,
            total_ms = total.as_millis() as u64,
            phases = %self.summary(),
            "engine boot phases"
        );
        total
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phases_are_consecutive_and_sum_to_the_total() {
        let mut phases = BootPhases::start("test");
        std::thread::sleep(Duration::from_millis(5));
        phases.mark("first");
        phases.mark("second");
        let sum: Duration = phases.phases().iter().map(|(_, took)| *took).sum();
        assert_eq!(sum, phases.total());
        assert!(phases.phases()[0].1 >= Duration::from_millis(5));
        assert!(phases.summary().starts_with("first="));
        assert!(phases.summary().contains(" second="));
    }
}
