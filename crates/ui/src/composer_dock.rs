//! One retargetable clock for the main composer's route choreography. Geometry
//! is measured in prepaint, so a resize never substitutes a guessed endpoint.

use std::{cell::RefCell, rc::Rc, time::Instant};

mod panel_handoff;

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Element, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, Window, point, px, size,
};

/// Critically damped motion: no oscillation, and both position and velocity
/// survive a new target. Twelve time constants settle within a fraction of a
/// pixel over the intended 420/470ms handoff, even across a large window.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Glide {
    pub value: f32,
    pub velocity: f32,
    target: f32,
}

impl Glide {
    pub fn new(value: f32) -> Self {
        Self {
            value,
            velocity: 0.0,
            target: value,
        }
    }

    pub fn advance(&mut self, target: f32, seconds: f32, duration: f32) {
        self.target = target;
        let omega = 12.0 / duration;
        let displacement = self.value - target;
        let c = self.velocity + omega * displacement;
        let decay = (-omega * seconds).exp();
        self.value = target + (displacement + c * seconds) * decay;
        self.velocity = (self.velocity - omega * c * seconds) * decay;
        if !self.active() {
            *self = Self::new(target);
        }
    }

    fn active(&self) -> bool {
        (self.value - self.target).abs() > 0.0005 || self.velocity.abs() > 0.005
    }
}

pub(crate) fn stage(value: f32, start: f32, end: f32) -> f32 {
    let t = ((value - start) / (end - start)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DockFrame {
    /// Canonical position: zero is the hero, one is the established thread.
    pub amount: f32,
    pub docked: bool,
    pub active: bool,
    /// Panel handoffs replace geometry while hidden; reduced motion also snaps.
    snap_reflow: bool,
    visuals: Visuals,
}

impl DockFrame {
    pub fn settled(docked: bool) -> Self {
        Self {
            amount: if docked { 1.0 } else { 0.0 },
            docked,
            active: false,
            snap_reflow: false,
            visuals: Visuals::settled(docked),
        }
    }

    pub fn transcript(self) -> f32 {
        self.visuals.transcript
    }
    pub fn selectors(self) -> f32 {
        self.visuals.selectors
    }
    pub fn dissolve(self) -> f32 {
        self.visuals.dissolve
    }
}

/// Layout endpoints can change while the route clock is moving: text wraps,
/// the input changes mode, or attachments gain a row. Keep that discrete change
/// out of the painted geometry without filtering the route animation itself.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DockLayout {
    pub hero_height: f32,
    pub thread_height: f32,
    pub extra_height: f32,
    pub compact: bool,
}

impl DockLayout {
    pub fn height(self, amount: f32) -> f32 {
        crate::motion::lerp(self.hero_height, self.thread_height, amount) + self.extra_height
    }

    fn compact_amount(self, amount: f32) -> f32 {
        if self.compact { amount } else { 0.0 }
    }
}

pub(crate) struct DockReflow {
    previous: Option<(DockLayout, DockFrame)>,
    height_offset: Glide,
    compact_offset: Glide,
    last_sample: Option<Instant>,
}

impl Default for DockReflow {
    fn default() -> Self {
        Self {
            previous: None,
            height_offset: Glide::new(0.0),
            compact_offset: Glide::new(0.0),
            last_sample: None,
        }
    }
}

impl DockReflow {
    pub fn active(&self) -> bool {
        self.height_offset.active() || self.compact_offset.active()
    }

    /// Return a height correction and compact-control position on the dock's
    /// timeline. Outside a route/reflow, local typing morphs retain ownership.
    pub fn sample(
        &mut self,
        layout: DockLayout,
        frame: DockFrame,
        reduced: bool,
        now: Instant,
    ) -> (f32, f32) {
        let previous = self.previous.replace((layout, frame));
        let last_sample = self.last_sample.replace(now);
        let owns_layout = frame.active
            || self.active()
            || previous.is_some_and(|(_, previous)| previous.amount != frame.amount);
        if reduced || frame.snap_reflow || !owns_layout || previous.is_none() {
            self.height_offset = Glide::new(0.0);
            self.compact_offset = Glide::new(0.0);
        } else if let Some((previous_layout, previous_frame)) = previous {
            // Do not consume idle time or lose velocity on route reversal.
            let dt = if frame.docked != previous_frame.docked {
                0.0
            } else {
                last_sample.map_or(0.0, |last| {
                    now.saturating_duration_since(last).as_secs_f32()
                })
            };
            self.height_offset.advance(0.0, dt, duration(frame.docked));
            self.compact_offset.advance(0.0, dt, duration(frame.docked));
            // Evaluate both layouts at THIS route phase. Only the reflow is
            // compensated; normal hero/thread travel keeps its original curve.
            self.height_offset.value +=
                previous_layout.height(frame.amount) - layout.height(frame.amount);
            self.compact_offset.value +=
                previous_layout.compact_amount(frame.amount) - layout.compact_amount(frame.amount);
        }
        (
            self.height_offset.value,
            (layout.compact_amount(frame.amount) + self.compact_offset.value).clamp(0.0, 1.0),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Visuals {
    transcript: f32,
    selectors: f32,
    footer: f32,
    dissolve: f32,
}

impl Visuals {
    fn settled(docked: bool) -> Self {
        let value = if docked { 1.0 } else { 0.0 };
        Self {
            transcript: value,
            selectors: 1.0 - value,
            footer: value,
            dissolve: value,
        }
    }

    fn advance(self, docked: bool, time: f32) -> Self {
        let target = Self::settled(docked);
        let blend = |from, to, start, end| crate::motion::lerp(from, to, stage(time, start, end));
        if docked {
            Self {
                transcript: blend(self.transcript, target.transcript, 0.20, 0.65),
                // The spring has covered 80% of its travel at a quarter of
                // the clock, and 99% by 0.55. Release the departing chips
                // during travel and finish the footer with that arrival.
                selectors: blend(self.selectors, target.selectors, 0.0, 0.25),
                footer: blend(self.footer, target.footer, 0.25, 0.55),
                dissolve: blend(self.dissolve, target.dissolve, 0.06, 0.88),
            }
        } else {
            // On return, release thread chrome first; unfold the hero behind
            // the rising input and restore destination selectors near arrival.
            Self {
                transcript: blend(self.transcript, target.transcript, 0.0, 0.25),
                selectors: blend(self.selectors, target.selectors, 0.50, 0.95),
                footer: blend(self.footer, target.footer, 0.0, 0.18),
                dissolve: blend(self.dissolve, target.dissolve, 0.08, 0.85),
            }
        }
    }

    fn enter_with_panel(self, time: f32) -> Self {
        // The whole composer fades through zero. Keep its source controls
        // until the hidden geometry switch, then reveal only the destination
        // controls with the surface; a second fade would revive old chips.
        let controls = if time < panel_handoff::GEOMETRY_SWITCH {
            self
        } else {
            Self::settled(true)
        };
        Self {
            transcript: crate::motion::lerp(self.transcript, 1.0, stage(time, 0.26, 1.0)),
            selectors: controls.selectors,
            footer: controls.footer,
            dissolve: crate::motion::lerp(self.dissolve, 1.0, stage(time, 0.0, 0.18)),
        }
    }

    fn return_from_panel(self, time: f32) -> Self {
        // The short fade-through has its own clock: destination controls must
        // arrive with the input, not trail the longer vertical-glide schedule.
        Self {
            transcript: self.transcript * (1.0 - stage(time, 0.0, 0.18)),
            footer: self.footer * (1.0 - stage(time, 0.0, 0.18)),
            selectors: crate::motion::lerp(self.selectors, 1.0, stage(time, 0.26, 0.85)),
            // The mask follows the actual surface. Keep it hidden through
            // the 0.22 horizontal geometry switch, then reveal both together.
            dissolve: self.dissolve * (1.0 - stage(time, 0.26, 0.80)),
        }
    }
}

pub(crate) struct DockState {
    pane: panel_handoff::PanelHandoff,
    conversation: Option<String>,
    phase: Glide,
    last_frame: Option<Instant>,
    pub frame: DockFrame,
    position: Option<(Glide, Glide)>,
    last_geometry: Option<Instant>,
    last_docked: bool,
    moving: bool,
    width: Option<Glide>,
    last_width_frame: Option<Instant>,
    route_changed: bool,
    choreography: Option<(Instant, Visuals)>,
    panel_return: bool,
    panel_departure: bool,
    column_width: Option<f32>,
    departing_column_width: Option<f32>,
}

impl Default for DockState {
    fn default() -> Self {
        Self {
            pane: Default::default(),
            conversation: None,
            phase: Glide::new(0.0),
            last_frame: None,
            frame: DockFrame::settled(false),
            position: None,
            last_geometry: None,
            last_docked: false,
            moving: false,
            width: None,
            last_width_frame: None,
            route_changed: false,
            choreography: None,
            panel_return: false,
            panel_departure: false,
            column_width: None,
            departing_column_width: None,
        }
    }
}

impl DockState {
    // Sampling copies leaves the route's position, velocity and clock untouched.
    // Both terminal budgeting and prepaint use this exact step: a second spring
    // or last-frame surface bounds would either lag or fight the route motion.
    fn position_at(&self, x: f32, y: f32, reduced: bool, now: Instant) -> (Glide, Glide) {
        let docked = self.frame.docked;
        let dt = if self.last_docked != docked {
            0.0
        } else {
            self.last_geometry.map_or(0.0, |last| {
                now.saturating_duration_since(last).as_secs_f32()
            })
        };
        let moving = self.moving || self.last_docked != docked || self.frame.active;
        let mut position = self.position.unwrap_or((Glide::new(x), Glide::new(y)));
        if let Some(progress) = self.pane.progress {
            if progress >= panel_handoff::GEOMETRY_SWITCH {
                let travel = if !self.pane.route_change {
                    0.0
                } else if docked {
                    12.0
                } else {
                    8.0
                };
                position = (
                    Glide::new(x),
                    Glide::new(
                        y + travel * (1.0 - stage(progress, panel_handoff::GEOMETRY_SWITCH, 1.0)),
                    ),
                );
            }
        } else if reduced || !moving {
            position = (Glide::new(x), Glide::new(y));
        } else {
            position.0.advance(x, dt, duration(docked));
            position.1.advance(y, dt, duration(docked));
        }
        position
    }

    fn terminal_limit(
        &self,
        viewport: f32,
        height: f32,
        reserved: f32,
        reduced: bool,
        now: Instant,
    ) -> f32 {
        let y = if self.frame.docked {
            viewport - height - reserved
        } else {
            (viewport - height - reserved - 24.0).max(0.0)
        };
        let bottom = self.position_at(0.0, y, reduced, now).1.value + height;
        (viewport - bottom).max(0.0)
    }

    /// A different conversation can have a different panel allocation even
    /// though both composers are docked. Treat that as navigation, not resize.
    pub fn observe_conversation(&mut self, key: &str) {
        if self
            .conversation
            .as_deref()
            .is_some_and(|previous| previous != key)
        {
            self.pane.navigate();
        }
        if self.conversation.as_deref() != Some(key) {
            self.conversation = Some(key.to_owned());
        }
    }

    /// Retained transcript pixels belong to the source column. Letting them
    /// reflow into the hero's wider layout before fading creates an exit flash.
    pub fn transcript_width(&mut self, target: f32, docked: bool, panel_handoff: bool) -> f32 {
        if !docked && self.frame.docked && panel_handoff {
            self.departing_column_width = self.column_width;
        }
        if docked || !panel_handoff {
            self.departing_column_width = None;
        }
        self.column_width = Some(target);
        self.departing_column_width.unwrap_or(target)
    }

    pub fn observe_column(
        &mut self,
        docked: bool,
        column: (f32, f32),
        enabled: bool,
        now: Instant,
    ) -> bool {
        self.pane.sample(
            docked,
            column,
            enabled,
            now,
            panel_handoff::DURATION * crate::motion::speed_scale(),
        )
    }

    pub fn opacity(&self) -> f32 {
        self.pane.opacity()
    }

    /// The composer follows its column, which panel tweens already animate: a
    /// second spring here lags the column and drags the composer's position
    /// with it. Only the dock route's own motion glides the width. `direct`
    /// snaps even then: reduced motion and direct manipulation (window resize,
    /// seam drag).
    pub fn layout_width(&mut self, target: f32, direct: bool, now: Instant) -> f32 {
        let dt = if self.route_changed {
            0.0
        } else {
            self.last_width_frame.map_or(0.0, |last| {
                now.saturating_duration_since(last).as_secs_f32()
            })
        };
        self.last_width_frame = Some(now);
        let width = self.width.get_or_insert(Glide::new(target));
        if let Some(progress) = self.pane.progress {
            // Change horizontal geometry only inside the invisible interval.
            if progress >= panel_handoff::GEOMETRY_SWITCH {
                *width = Glide::new(target);
            }
        } else if direct || (!self.frame.active && !self.moving) {
            *width = Glide::new(target);
        } else {
            width.advance(target, dt, duration(self.frame.docked));
        }
        width.value.max(0.0)
    }

    pub fn tick(&mut self, docked: bool, reduced: bool, now: Instant) -> DockFrame {
        self.route_changed = docked != self.frame.docked;
        if self.route_changed || reduced {
            self.panel_return = !reduced && !docked && self.pane.progress.is_some();
            self.panel_departure = !reduced && docked && self.pane.progress.is_some();
        }
        let target = if docked { 1.0 } else { 0.0 };
        if reduced || self.last_frame.is_none() || self.position.is_none() {
            self.phase = Glide::new(target);
            self.choreography = None;
        } else {
            // A click after an idle window is the START of the new motion,
            // not elapsed animation time. Keep the last painted velocity.
            let dt = if docked != self.frame.docked {
                0.0
            } else {
                now.saturating_duration_since(self.last_frame.unwrap())
                    .as_secs_f32()
            };
            self.phase.advance(target, dt, duration(docked));
            if self.route_changed {
                // Capture the exact previous visual state on interruption.
                self.choreography = Some((now, self.frame.visuals));
            }
        }
        self.last_frame = Some(now);
        let visuals = if let Some((started, from)) = self.choreography {
            let total = if self.panel_return || self.panel_departure {
                panel_handoff::DURATION * crate::motion::speed_scale()
            } else {
                duration(docked)
            };
            let time = now.saturating_duration_since(started).as_secs_f32() / total;
            if time >= 1.0 {
                self.choreography = None;
            }
            if self.panel_return {
                from.return_from_panel(time)
            } else if self.panel_departure {
                from.enter_with_panel(time)
            } else {
                from.advance(docked, time)
            }
        } else {
            Visuals::settled(docked)
        };
        if self.panel_return || self.panel_departure {
            let amount = if self
                .pane
                .progress
                .is_some_and(|p| p < panel_handoff::GEOMETRY_SWITCH)
            {
                self.frame.amount
            } else {
                target
            };
            // Keep the retargetable state aligned with what was painted so a
            // reversal cannot revive the old, longer height animation.
            self.phase = Glide::new(amount);
        }
        self.frame = DockFrame {
            amount: self.phase.value.clamp(0.0, 1.0),
            docked,
            active: self.phase.active() || self.choreography.is_some(),
            snap_reflow: reduced || self.pane.progress.is_some(),
            visuals,
        };
        self.frame
    }
}

fn duration(docked: bool) -> f32 {
    (if docked { 0.240 } else { 0.260 }) * crate::motion::speed_scale()
}

pub(crate) type SharedDock = Rc<RefCell<DockState>>;

/// The child stays in this same layout slot on both routes. Only its prepaint
/// origin changes; input hitboxes, selection and caret travel with its pixels.
pub(crate) struct DockedComposer {
    child: AnyElement,
    state: SharedDock,
    viewport_height: f32,
    floating_clearance: f32,
    reduced: bool,
    now: Instant,
    terminal: Option<crate::terminal::dock::SharedGeometry>,
}

pub(crate) fn docked_composer(
    child: impl IntoElement,
    state: SharedDock,
    viewport_height: f32,
    reduced: bool,
    now: Instant,
) -> DockedComposer {
    DockedComposer {
        child: child.into_any_element(),
        state,
        viewport_height,
        floating_clearance: 24.,
        reduced,
        now,
        terminal: None,
    }
}

impl DockedComposer {
    pub fn floating_clearance(mut self, clearance: f32) -> Self {
        self.floating_clearance = clearance;
        self
    }
    pub fn reserve_terminal(mut self, geometry: crate::terminal::dock::SharedGeometry) -> Self {
        self.terminal = Some(geometry);
        self
    }
}

impl Element for DockedComposer {
    type RequestLayoutState = bool;
    type PrepaintState = ();
    fn id(&self) -> Option<gpui::ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, bool) {
        let layout = self.child.request_layout(window, cx);
        if let Some(terminal) = self
            .terminal
            .as_ref()
            .filter(|g| g.get().reserved_height > 0.0)
        {
            // Keep the measured child as a layout root. Reattaching a measured
            // node would reuse GPUI's cached absolute bounds from the origin.
            // An identical centered slot locates it in the parent; prepaint_at
            // then carries the same persistent child and hitboxes to that slot.
            let measured = self.child.layout_as_root(
                size(AvailableSpace::MaxContent, AvailableSpace::MaxContent),
                window,
                cx,
            );
            let height = f32::from(measured.height);
            let mut geometry = terminal.get();
            // The reservation may shrink for the window, but never follows
            // the animated collision limit: that would retarget the composer
            // towards its own previous position and stall its spring.
            let available = (self.viewport_height
                - height
                - crate::theme::Theme::TITLEBAR_HEIGHT
                - crate::theme::Theme::STATUS_STRIP_HEIGHT)
                .max(0.0);
            geometry = crate::terminal::dock::Geometry::new(
                geometry.reserved_height,
                geometry.content_height,
                geometry.limit.min(available),
            );
            geometry.reserved_height = f32::from(window.pixel_snap(px(geometry.reserved_height)));
            let state = self.state.borrow();
            let clearance = state.terminal_limit(
                self.viewport_height,
                height,
                geometry.reserved_height,
                self.reduced,
                self.now,
            );
            // Round towards free space. Ordinary layout rounds to the nearest
            // device pixel, which could put the terminal over the composer by
            // a fraction of a pixel and disagree with the underlay's bottom.
            let scale = window.scale_factor();
            geometry.height = geometry
                .reserved_height
                .min((clearance * scale).floor() / scale);
            if !state.frame.docked {
                let hero_limit = ((self.viewport_height - height) * 0.5 - 8.0).max(0.0);
                geometry.limit = geometry.limit.min(hero_limit);
                geometry.height = geometry.height.min(hero_limit);
                geometry.content_height =
                    geometry.content_height.min(hero_limit).max(geometry.height);
            }
            terminal.set(geometry);
            use gpui::prelude::*;
            let slot = gpui::div()
                .w(measured.width)
                .h(measured.height)
                .flex_none()
                .mx_auto()
                .into_any_element()
                .request_layout(window, cx);
            return (slot, true);
        }
        (layout, false)
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        measured: &mut bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        let mut state = self.state.borrow_mut();
        let docked = state.frame.docked;
        let x = f32::from(bounds.left());
        // Anchor by the top of the input surface, not its shrinking bottom.
        let y = if docked {
            f32::from(bounds.top())
        } else {
            (self.viewport_height - f32::from(bounds.size.height) - self.floating_clearance)
                .max(0.0)
        };
        let position = state.position_at(x, y, self.reduced, self.now);
        state.last_geometry = Some(self.now);
        state.last_docked = docked;
        state.position = Some(position);
        let offset = point(
            px(position.0.value - f32::from(bounds.left())),
            px(position.1.value - f32::from(bounds.top())),
        );
        let unsettled = (position.0.value - x).abs() > 0.1
            || (position.1.value - y).abs() > 0.1
            || position.0.velocity.abs() > 1.0
            || position.1.velocity.abs() > 1.0;
        state.moving = !self.reduced
            && (unsettled || state.frame.active || state.width.is_some_and(|width| width.active()));
        if state.moving {
            window.request_animation_frame();
        }
        drop(state);
        if *measured {
            self.child.prepaint_at(
                point(px(position.0.value), px(position.1.value)),
                window,
                cx,
            );
        } else {
            window.with_element_offset(offset, |window| self.child.prepaint(window, cx));
        }
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut bool,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

#[cfg(not(feature = "gpui-fast"))]
impl IntoElement for DockedComposer {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
