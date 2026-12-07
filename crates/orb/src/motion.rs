//! Continuous animation time and bounded, independent audio envelopes.
use web_time::Instant;

#[derive(Default)]
pub struct AnimationClock {
    pub seconds: f64,
    pub active_seconds: f64,
    last: Option<Instant>,
    rate: f64,
    running: bool,
}

impl AnimationClock {
    pub fn advance(&mut self, now: Instant, rate: f64, running: bool) {
        if let Some(last) = self.last {
            if self.running {
                let dt = now.saturating_duration_since(last).as_secs_f64();
                self.seconds += dt * self.rate;
                self.active_seconds += dt;
            }
        }
        self.last = Some(now);
        self.rate = rate;
        self.running = running;
    }

    pub fn stop(&mut self, now: Instant) {
        self.advance(now, self.rate, false);
    }

    pub fn is_running(&self) -> bool {
        self.running
    }
}

struct Envelope {
    origin: f32,
    target: f32,
    changed: Instant,
}

impl Envelope {
    fn new(now: Instant) -> Self {
        Self {
            origin: 0.0,
            target: 0.0,
            changed: now,
        }
    }

    fn value(&self, now: Instant) -> f32 {
        let tau = if self.target > self.origin {
            0.080
        } else {
            0.300
        };
        let dt = now.saturating_duration_since(self.changed).as_secs_f32();
        self.target + (self.origin - self.target) * (-dt / tau).exp()
    }

    fn set(&mut self, peak: f32, now: Instant) -> bool {
        // Ignore quiet background noise; compress peaks without exceeding 1.
        let peak = if peak.is_finite() {
            peak.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let x = ((peak - 0.015) / 0.985).max(0.0);
        let target = 1.2 * x / (x + 0.2);
        if self.target == target {
            return false;
        }
        self.origin = self.value(now);
        self.target = target;
        self.changed = now;
        true
    }
}

pub struct AudioResponse {
    microphone: Envelope,
    speaker: Envelope,
}

impl AudioResponse {
    pub fn new(now: Instant) -> Self {
        Self {
            microphone: Envelope::new(now),
            speaker: Envelope::new(now),
        }
    }

    pub fn set(&mut self, microphone: f32, speaker: f32, now: Instant) -> bool {
        let mic_changed = self.microphone.set(microphone, now);
        let speaker_changed = self.speaker.set(speaker, now);
        mic_changed || speaker_changed
    }

    pub fn speed(&self, now: Instant) -> f64 {
        let mic = self.microphone.value(now);
        let speaker = self.speaker.value(now);
        // A bounded, continuous combination, even when both sides overlap.
        1.0 + f64::from((1.0 - (1.0 - mic) * (1.0 - speaker)).clamp(0.0, 1.0)) * 0.3
    }
}
