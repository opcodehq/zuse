//! A fade-through when navigation changes the conversation's horizontal frame.
use std::time::Instant;

pub(super) const DURATION: f32 = 0.180;
/// Between the fade-out ending at 0.18 and the fade-in starting at 0.26.
pub(super) const GEOMETRY_SWITCH: f32 = 0.22;

fn ease(value: f32, start: f32, end: f32) -> f32 {
    let t = ((value - start) / (end - start)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[derive(Default)]
pub(super) struct PanelHandoff {
    previous: Option<(bool, (f32, f32))>,
    started: Option<Instant>,
    from_opacity: f32,
    navigation_changed: bool,
    pub route_change: bool,
    pub progress: Option<f32>,
}

impl PanelHandoff {
    pub fn navigate(&mut self) {
        self.navigation_changed = true;
    }

    pub fn opacity(&self) -> f32 {
        self.progress.map_or(1.0, |p| {
            self.from_opacity * (1.0 - ease(p, 0.0, 0.18)) + ease(p, 0.26, 1.0)
        })
    }

    pub fn sample(
        &mut self,
        docked: bool,
        column: (f32, f32),
        enabled: bool,
        now: Instant,
        duration: f32,
    ) -> bool {
        if !enabled {
            *self = Self::default();
            return false;
        }
        let navigation_changed = std::mem::take(&mut self.navigation_changed);
        if self.previous.is_some_and(|(old_docked, old_column)| {
            (old_docked != docked || navigation_changed)
                && ((old_column.0 - column.0).abs() > 0.5
                    || (old_column.1 - column.1).abs() > 0.5
                    || self.started.is_some())
        }) {
            self.route_change = self
                .previous
                .is_some_and(|(old_docked, _)| old_docked != docked);
            self.from_opacity = self.opacity();
            self.started = Some(now);
        }
        self.previous = Some((docked, column));
        self.progress = self.started.and_then(|start| {
            let p = now.saturating_duration_since(start).as_secs_f32() / duration;
            (p < 1.0).then_some(p)
        });
        if self.progress.is_none() {
            self.started = None;
        }
        self.progress.is_some()
    }
}
