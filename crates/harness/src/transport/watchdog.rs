//! Every wait on the model path is bounded, and a stream stays alive only
//! while the model makes progress (SILENT-5).
use super::failed;
use crate::Error;
use std::time::Duration;
use tokio::time::Instant;

/// How long each wait of one model request may take.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Admission into the transport and the turn's request budget.
    pub reservation: Duration,
    /// From dispatch to response headers.
    pub headers: Duration,
    /// From headers to the model's first event (text, reasoning, a tool
    /// call, an output item).
    pub first_progress: Duration,
    /// Between model events once the model has started.
    pub progress_idle: Duration,
    /// Both progress bounds when reasoning was asked for: a reasoning model
    /// that hides its reasoning may think a while before its first event.
    pub reasoning: Duration,
    /// Between any bytes at all, keepalives included.
    pub silence: Duration,
}
impl Default for Limits {
    fn default() -> Self {
        let limits = Self {
            reservation: Duration::from_secs(30),
            headers: Duration::from_secs(90),
            first_progress: Duration::from_secs(90),
            progress_idle: Duration::from_secs(120),
            reasoning: Duration::from_secs(150),
            silence: Duration::from_secs(120),
        };
        #[cfg(feature = "local-acceptance")]
        let limits = limits.for_local_acceptance();
        limits
    }
}
impl Limits {
    /// The local acceptance stack's scripted model answers at once or never:
    /// `ZUSE_LOCAL_MODEL_WAIT_DIVISOR` shortens every wait on it, so a stall
    /// is seen in seconds. The reservation is not a wait on the model.
    #[cfg(feature = "local-acceptance")]
    fn for_local_acceptance(self) -> Self {
        let divisor = std::env::var("ZUSE_LOCAL_MODEL_WAIT_DIVISOR")
            .ok()
            .and_then(|divisor| divisor.parse::<u32>().ok())
            .map_or(1, |divisor| divisor.max(1));
        Self {
            reservation: self.reservation,
            headers: self.headers / divisor,
            first_progress: self.first_progress / divisor,
            progress_idle: self.progress_idle / divisor,
            reasoning: self.reasoning / divisor,
            silence: self.silence / divisor,
        }
    }
    /// Bounds a reservation (admission, the request budget). Past the bound
    /// the request fails with `code`, which reads as a timeout.
    pub async fn reserve<T>(
        &self,
        code: &str,
        wait: impl std::future::Future<Output = Result<T, Error>>,
    ) -> Result<T, Error> {
        tokio::time::timeout(self.reservation, wait)
            .await
            .map_err(|_| failed(code))?
    }
}

/// The stream's progress clock. Only model events move it; keepalive bytes
/// only keep the silence bound from firing.
pub(super) struct Watchdog {
    limits: Limits,
    idle: Duration,
    seen: u64,
    progress_deadline: Instant,
}
impl Watchdog {
    pub fn start(limits: Limits, reasoning: bool) -> Self {
        let (first, idle) = if reasoning {
            (
                limits.first_progress.max(limits.reasoning),
                limits.progress_idle.max(limits.reasoning),
            )
        } else {
            (limits.first_progress, limits.progress_idle)
        };
        Self {
            limits,
            idle,
            seen: 0,
            progress_deadline: Instant::now() + first,
        }
    }
    /// The next read must finish by this instant.
    pub fn deadline(&self) -> Instant {
        self.progress_deadline
            .min(Instant::now() + self.limits.silence)
    }
    /// `progress` is the assembly's model event count.
    pub fn observe(&mut self, progress: u64) {
        if progress != self.seen {
            self.seen = progress;
            self.progress_deadline = Instant::now() + self.idle;
        }
    }
    /// The read past [`Self::deadline`] failed: no model progress
    /// (`model_stalled`), or no bytes at all (`model_stream_timeout`).
    pub fn expired(&self) -> Error {
        if Instant::now() >= self.progress_deadline {
            failed("model_stalled")
        } else {
            failed("model_stream_timeout")
        }
    }
}
