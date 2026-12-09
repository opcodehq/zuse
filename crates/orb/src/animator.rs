//! Renderer-agnostic orb playback: the continuous clock, audio-driven speed
//! and state crossfades. Hosts decide when to tick and paint the frames.
use std::time::Duration;
use web_time::Instant;

use crate::{
    REDUCED_MOTION_T,
    engine::{Frame, draw_mode_into_resolved},
    motion::{AnimationClock, AudioResponse},
    presets::{Resolved, resolve_preset},
    types::{OrbSize, OrbState},
};

struct StateTransition {
    from: Frame,
    source: Option<Resolved>,
    started: f64,
}

/// Blend two frames by opacity with a smoothstep weight.
pub fn crossfade(from: &Frame, to: &Frame, progress: f32, out: &mut Frame) {
    out.clear();
    let progress = progress.clamp(0.0, 1.0);
    let weight = progress * progress * (3.0 - 2.0 * progress);
    for (frame, opacity) in [(from, 1.0 - weight), (to, weight)] {
        out.dots.extend(frame.dots.iter().filter_map(|dot| {
            let mut dot = *dot;
            dot.a *= opacity;
            (dot.a >= 0.005).then_some(dot)
        }));
        out.lines.extend(frame.lines.iter().filter_map(|line| {
            let mut line = *line;
            line.a *= opacity;
            (line.a >= 0.005).then_some(line)
        }));
    }
}

/// One orb's animation state. The engine takes continuous, unbounded time —
/// its modes mix incommensurate frequencies, so there is no seamless wrap
/// point — and this owns that clock.
pub struct OrbAnimator {
    state: OrbState,
    size: OrbSize,
    /// Multiplier on top of the preset's baked speed.
    speed: f32,
    clock: AnimationClock,
    audio: Option<AudioResponse>,
    transition_duration: Duration,
    transition: Option<StateTransition>,
    resolved: Resolved,
    target_frame: Frame,
    t: f32,
}

impl OrbAnimator {
    pub fn new(state: OrbState, size: OrbSize) -> Self {
        Self {
            state,
            size,
            speed: 1.0,
            clock: AnimationClock::default(),
            audio: None,
            transition_duration: Duration::ZERO,
            transition: None,
            resolved: resolve_preset(state, size),
            target_frame: Frame::new(),
            t: 0.0,
        }
    }

    /// Crossfade state geometry without restarting the clock.
    pub fn with_transition(mut self, duration: Duration) -> Self {
        self.set_transition(duration);
        self
    }

    pub fn set_transition(&mut self, duration: Duration) {
        self.transition_duration = duration;
    }

    pub fn state(&self) -> OrbState {
        self.state
    }

    pub fn size(&self) -> OrbSize {
        self.size
    }

    pub fn speed(&self) -> f32 {
        self.speed
    }

    /// Logical edge length of the preset's artwork.
    pub fn pixels(&self) -> f32 {
        self.size.pixels()
    }

    /// Smallest painted dot radius for the current preset.
    pub fn r_min(&self) -> f32 {
        self.resolved.opts.r_min.unwrap_or(0.3)
    }

    pub fn is_running(&self) -> bool {
        self.clock.is_running()
    }

    pub fn is_transitioning(&self) -> bool {
        self.transition.is_some()
    }

    /// Change state. `visible` is the frame on screen now: an interrupted
    /// fade continues from its visible composite instead of jumping back.
    pub fn set_state(&mut self, state: OrbState, visible: &Frame) -> bool {
        if self.state == state {
            return false;
        }
        self.transition = (!self.transition_duration.is_zero()
            && self.clock.is_running()
            && (!visible.dots.is_empty() || !visible.lines.is_empty()))
        .then(|| StateTransition {
            from: visible.clone(),
            // Animate the outgoing form, unless it is itself mid-fade.
            source: self.transition.is_none().then(|| self.resolved.clone()),
            started: self.clock.active_seconds,
        });
        self.state = state;
        self.resolved = resolve_preset(state, self.size);
        true
    }

    pub fn set_size(&mut self, size: OrbSize) -> bool {
        if self.size == size {
            return false;
        }
        self.size = size;
        self.resolved = resolve_preset(self.state, size);
        true
    }

    pub fn set_speed(&mut self, speed: f32) -> bool {
        let speed = if speed.is_finite() {
            speed.clamp(0.0, 100.0)
        } else {
            1.0
        };
        let changed = self.speed != speed;
        self.speed = speed;
        changed
    }

    /// Audio affects only visual motion, with independent microphone and
    /// speaker envelopes.
    pub fn set_audio_levels(&mut self, microphone: f32, speaker: f32, now: Instant) -> bool {
        self.audio
            .get_or_insert_with(|| AudioResponse::new(now))
            .set(microphone, speaker, now)
    }

    /// Freeze accumulated time (paused, hidden or reduced motion).
    pub fn stop(&mut self, now: Instant) {
        self.clock.stop(now);
    }

    pub fn cancel_transition(&mut self) {
        self.transition = None;
    }

    /// Advance the clock to `now`. Time only accumulates while `animating`.
    pub fn tick(&mut self, now: Instant, animating: bool, reduced: bool) {
        let audio_speed = self.audio.as_ref().map_or(1.0, |audio| audio.speed(now));
        let rate = f64::from(self.resolved.speed) * f64::from(self.speed) * audio_speed;
        self.clock.advance(now, rate, animating);
        self.t = if reduced {
            REDUCED_MOTION_T
        } else {
            self.clock.seconds as f32
        };
        if reduced {
            self.transition = None;
        }
    }

    /// Geometry at the last tick, in the preset's logical pixels.
    pub fn draw(&mut self, out: &mut Frame) {
        let progress = self.transition.as_ref().map_or(1.0, |transition| {
            ((self.clock.active_seconds - transition.started)
                / self.transition_duration.as_secs_f64()) as f32
        });
        if progress >= 1.0 {
            self.transition = None;
        }
        let size = self.size.pixels();
        let Some(transition) = &mut self.transition else {
            // The allocation-free path outside a fade.
            draw_mode_into_resolved(self.resolved.mode, size, self.t, &self.resolved.opts, out);
            return;
        };
        draw_mode_into_resolved(
            self.resolved.mode,
            size,
            self.t,
            &self.resolved.opts,
            &mut self.target_frame,
        );
        if let Some(source) = &transition.source {
            draw_mode_into_resolved(
                source.mode,
                size,
                self.t,
                &source.opts,
                &mut transition.from,
            );
        }
        crossfade(&transition.from, &self.target_frame, progress, out);
    }
}
