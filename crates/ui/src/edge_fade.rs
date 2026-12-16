//! [`edge_faded`] — wraps a child so its whole subtree paints inside a
//! `gpui::EdgeFade` scope: primitives fade by vertical distance to the
//! wrapper's own top/bottom edges (per-pixel text opacity — a true static
//! gradient, unlike whole-row opacity). Built for the GLASS sidebar's scroll
//! fade: over a see-through blurred backdrop no painted overlay can fade
//! content out, because "what is behind the window" is not a paintable color.

#[cfg(not(feature = "gpui-fast"))]
use gpui::{EdgeFade, Global, WindowId};
#[cfg(not(feature = "gpui-fast"))]
use std::cell::RefCell;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Element, GlobalElementId, InspectorElementId, IntoElement, LayoutId,
    Pixels, ScrollHandle, Window, px,
};

// GPUI replaces rather than composes nested EdgeFade scopes. Keep the active
// wrapper scopes during painting so a label can retain its scroll container's
// vertical fade. Window IDs prevent a nested draw of another window inheriting it.
#[cfg(not(feature = "gpui-fast"))]
#[derive(Default)]
struct PaintFades(RefCell<Vec<(WindowId, EdgeFade)>>);

#[cfg(not(feature = "gpui-fast"))]
impl Global for PaintFades {}

#[cfg(not(feature = "gpui-fast"))]
fn active_fade(window: &Window, cx: &App) -> Option<EdgeFade> {
    cx.try_global::<PaintFades>()?
        .0
        .borrow()
        .iter()
        .rev()
        .find(|(id, _)| *id == window.window_handle().window_id())
        .map(|(_, fade)| *fade)
}

#[cfg(not(feature = "gpui-fast"))]
fn inherit_vertical_fade(mut label: EdgeFade, parent: EdgeFade) -> EdgeFade {
    if !label.top && !label.bottom && (parent.top || parent.bottom) {
        label.bounds.origin.y = parent.bounds.origin.y;
        label.bounds.size.height = parent.bounds.size.height;
        label.top = parent.top;
        label.bottom = parent.bottom;
        // Keep the label's horizontal band independent of the container's
        // vertical band, including asymmetric top/bottom overrides.
        label.band_top = Some(parent.band_top.unwrap_or(parent.band));
        label.band_bottom = Some(parent.band_bottom.unwrap_or(parent.band));
    }
    label
}

/// A label's fade also honours its scroll container's horizontal edges (a
/// tab strip scrolled past its ends): GPUI keeps one fade scope, so the
/// label's bounds stretch to the container edge whose band it overlaps.
#[cfg(not(feature = "gpui-fast"))]
fn inherit_horizontal_fade(mut label: EdgeFade, parent: EdgeFade) -> EdgeFade {
    let mut left = label.bounds.left();
    let mut right = label.bounds.right();
    if parent.left && !label.left {
        let band = parent.band_left.unwrap_or(parent.band);
        if left < parent.bounds.left() + band {
            left = parent.bounds.left();
            label.left = true;
            label.band_left = Some(band);
        }
    }
    if parent.right {
        let band = parent.band_right.unwrap_or(parent.band);
        if right > parent.bounds.right() - band {
            right = right.min(parent.bounds.right());
            label.right = true;
            label.band_right = Some(band);
        }
    }
    if right > left {
        label.bounds.origin.x = left;
        label.bounds.size.width = right - left;
    }
    label
}

/// Fade the child's content at its own edges: `top`/`bottom` select which
/// edges (pass the "is there hidden overflow" flags), `band` is the ramp
/// height in px. Horizontal edges via [`EdgeFaded::fade_left`] /
/// [`EdgeFaded::fade_right`].
pub fn edge_faded(band: f32, top: bool, bottom: bool, child: impl IntoElement) -> EdgeFaded {
    EdgeFaded {
        band,
        band_top: None,
        band_bottom: None,
        inset_top: 0.0,
        outset_bottom: 0.0,
        top,
        bottom,
        left: false,
        right: false,
        scroll_y: None,
        overflow_y: None,
        scroll_x: None,
        smooth_overflow_x: false,
        grow_x: false,
        child: child.into_any_element(),
    }
}

pub struct EdgeFaded {
    band: f32,
    band_top: Option<f32>,
    band_bottom: Option<f32>,
    inset_top: f32,
    outset_bottom: f32,
    top: bool,
    bottom: bool,
    left: bool,
    right: bool,
    scroll_y: Option<ScrollHandle>,
    overflow_y: Option<Box<dyn Fn(&App) -> (bool, bool)>>,
    scroll_x: Option<ScrollHandle>,
    smooth_overflow_x: bool,
    grow_x: bool,
    child: AnyElement,
}

impl EdgeFaded {
    pub fn fade_left(mut self, on: bool) -> Self {
        self.left = on;
        self
    }

    pub fn fade_right(mut self, on: bool) -> Self {
        self.right = on;
        self
    }

    /// Override the ramp height at the TOP edge only. Asymmetric bands let
    /// content fade across chrome of different heights — a short titlebar
    /// above vs a tall composer stack below.
    pub fn band_top(mut self, px: f32) -> Self {
        self.band_top = Some(px);
        self
    }

    /// [`Self::band_top`], for the bottom edge.
    pub fn band_bottom(mut self, px: f32) -> Self {
        self.band_bottom = Some(px);
        self
    }

    /// Gate the vertical fades on the handle's overflow, read at PAINT time —
    /// after the tracked div's prepaint has clamped the offset for this frame.
    /// Render-time gating rides the LAST frame's offset, which goes stale on
    /// the final frame of a content shrink (rows removed while scrolled):
    /// prepaint clamps the offset to fit, nothing re-renders, and a fade with
    /// no overflow sticks on screen (user report). `top`/`bottom` become
    /// enables; the handle decides per frame.
    pub fn fade_overflow_y(mut self, handle: &ScrollHandle) -> Self {
        self.scroll_y = Some(handle.clone());
        self
    }

    /// Paint-time overflow for custom scrollable elements that do not use a
    /// ScrollHandle. Called after the child's prepaint has clamped scrolling.
    pub fn fade_overflow_y_with(
        mut self,
        overflow: impl Fn(&App) -> (bool, bool) + 'static,
    ) -> Self {
        self.overflow_y = Some(Box::new(overflow));
        self
    }

    /// [`Self::fade_overflow_y`] for the HORIZONTAL edges — gates
    /// [`Self::fade_left`]/[`Self::fade_right`] on the handle's x overflow at
    /// paint time (the right-pane surface-tab strip).
    pub fn fade_overflow_x(mut self, handle: &ScrollHandle) -> Self {
        self.scroll_x = Some(handle.clone());
        self
    }

    /// [`Self::fade_overflow_x`] for a scrolling strip: each side's ramp is
    /// as wide as the content hidden past it, up to the band. The ramp still
    /// reaches zero exactly at the clip edge, but a strip scrolled by 2 px
    /// dims 2 px instead of a whole band — no snap as the fade switches on.
    pub fn fade_scroll_x(mut self, handle: &ScrollHandle) -> Self {
        self.scroll_x = Some(handle.clone());
        self.grow_x = true;
        self
    }

    /// Ease a right-edge label fade into view as overflow grows from zero to
    /// one band. Unlike scroll chrome, a label should not suddenly dim its
    /// final characters as soon as it becomes a fraction too wide.
    pub fn fade_label_overflow(mut self, handle: &ScrollHandle) -> Self {
        self.scroll_x = Some(handle.clone());
        self.smooth_overflow_x = true;
        self
    }

    /// Pull the fade's TOP edge `px` inside the wrapper: gpui clamps the ramp
    /// to 0 past an active edge, so content between the wrapper's real top
    /// and the inset edge paints fully transparent — content under opaque-ish
    /// chrome (titlebar TEXT) vanishes before it can overlap.
    pub fn inset_top(mut self, px: f32) -> Self {
        self.inset_top = px;
        self
    }

    pub fn outset_bottom(mut self, px: f32) -> Self {
        self.outset_bottom = px;
        self
    }
}

impl Element for EdgeFaded {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<gpui::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (mut top, mut bottom) = (self.top, self.bottom);
        if let Some(scroll) = &self.scroll_y {
            let scrolled = -f32::from(scroll.offset().y);
            let max_scroll = f32::from(scroll.max_offset().y);
            top &= scrolled > 1.0;
            bottom &= scrolled < max_scroll - 1.0;
        }
        if let Some(overflow) = &self.overflow_y {
            let (overflow_top, overflow_bottom) = overflow(cx);
            top &= overflow_top;
            bottom &= overflow_bottom;
        }
        let (mut left, mut right) = (self.left, self.right);
        let mut outset_right = 0.0;
        #[cfg(not(feature = "gpui-fast"))]
        let (mut band_left, mut band_right) = (None, None);
        if let Some(scroll) = &self.scroll_x
            && self.grow_x
        {
            let hidden_left = (-f32::from(scroll.offset().x)).max(0.0);
            let hidden_right = (f32::from(scroll.max_offset().x) - hidden_left).max(0.0);
            left &= hidden_left > 0.5;
            right &= hidden_right > 0.5;
            #[cfg(not(feature = "gpui-fast"))]
            {
                band_left = Some(px(hidden_left.min(self.band)));
                band_right = Some(px(hidden_right.min(self.band)));
            }
        } else if let Some(scroll) = &self.scroll_x {
            let scrolled = -f32::from(scroll.offset().x);
            let max_scroll = f32::from(scroll.max_offset().x);
            left &= scrolled > 1.0;
            if self.smooth_overflow_x {
                let overflow = (max_scroll - scrolled).max(0.0);
                #[cfg(not(feature = "gpui-fast"))]
                {
                    band_left = Some(px(scrolled.clamp(0.0, self.band)));
                }
                right &= overflow > 0.0;
                outset_right = label_fade_outset(overflow, self.band);
            } else {
                right &= scrolled < max_scroll - 1.0;
            }
        }
        if !(top || bottom || left || right) {
            self.child.paint(window, cx);
            return;
        }
        let mut bounds = bounds;
        bounds.size.width += px(outset_right);
        let inset = px(self.inset_top).min(bounds.size.height);
        bounds.origin.y += inset;
        bounds.size.height -= inset;
        bounds.size.height += px(self.outset_bottom);
        bounds.size.height = bounds.size.height.max(px(0.0));
        // Fast has no subtree opacity ramp. Clip only active edges so content
        // under chrome stays hidden without trimming shadows on other sides.
        #[cfg(feature = "gpui-fast")]
        {
            let outer = window.content_mask().bounds;
            let x = if left { bounds.left() } else { outer.left() };
            let y = if top { bounds.top() } else { outer.top() };
            let end_x = if right { bounds.right() } else { outer.right() };
            let end_y = if bottom {
                bounds.bottom()
            } else {
                outer.bottom()
            };
            let bounds = Bounds::new(
                gpui::point(x, y),
                gpui::size((end_x - x).max(px(0.0)), (end_y - y).max(px(0.0))),
            );
            window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                self.child.paint(window, cx)
            });
        }
        #[cfg(not(feature = "gpui-fast"))]
        {
            let mut fade = EdgeFade {
                bounds,
                band: px(self.band),
                band_top: self.band_top.map(px),
                band_bottom: self.band_bottom.map(px),
                band_left,
                band_right,
                top,
                bottom,
                left,
                right,
            };
            if self.smooth_overflow_x
                && let Some(parent) = active_fade(window, cx)
            {
                fade = inherit_horizontal_fade(inherit_vertical_fade(fade, parent), parent);
            }
            if !cx.has_global::<PaintFades>() {
                cx.set_global(PaintFades::default());
            }
            cx.global::<PaintFades>()
                .0
                .borrow_mut()
                .push((window.window_handle().window_id(), fade));
            window.with_edge_fade(Some(fade), |window| self.child.paint(window, cx));
            cx.global::<PaintFades>().0.borrow_mut().pop();
        }
    }
}

/// A title inside a tracked, clipped div. The parent measures the actual text
/// overflow before this child runs, so fitting titles never animate.
pub(crate) struct SlidingLabel {
    child: AnyElement,
    scroll: ScrollHandle,
    hovered: bool,
}

#[cfg(not(feature = "gpui-fast"))]
impl IntoElement for SlidingLabel {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl SlidingLabel {
    pub(crate) fn new(label: impl IntoElement, scroll: ScrollHandle, hovered: bool) -> Self {
        Self {
            child: label.into_any_element(),
            scroll,
            hovered,
        }
    }
}

struct LabelTravel {
    from: f32,
    to: f32,
    started: Instant,
    duration: Duration,
}

impl LabelTravel {
    fn position(&self, now: Instant) -> f32 {
        let elapsed = now.saturating_duration_since(self.started);
        if elapsed >= self.duration {
            return self.to;
        }
        let progress = elapsed.as_secs_f32() / self.duration.as_secs_f32();
        crate::motion::lerp(
            self.from,
            self.to,
            crate::motion::EASE_IN_OUT.eval(progress),
        )
    }
}

impl Element for SlidingLabel {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<gpui::ElementId> {
        Some("sliding-label".into())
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
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let overflow = f32::from(self.scroll.max_offset().x);
        let offset = if overflow > 0.5 && !crate::motion::reduced_motion(cx) {
            let now = cx.background_executor().now();
            let to = if self.hovered { overflow } else { 0.0 };
            window.with_element_state(
                id.expect("sliding label has an id"),
                |previous: Option<LabelTravel>, window| {
                    let travel = match previous {
                        Some(travel) if travel.to == to => travel,
                        previous => {
                            let from = previous
                                .map_or(0.0, |travel| travel.position(now))
                                .min(overflow);
                            let (started, duration) = if to == from {
                                (now, Duration::ZERO)
                            } else if self.hovered {
                                let delay = if from == 0.0 { 180 } else { 0 };
                                let millis = ((to - from).abs() * 25.0).clamp(420.0, 3200.0);
                                (
                                    now + Duration::from_millis(delay),
                                    Duration::from_millis(millis as u64),
                                )
                            } else {
                                (now, Duration::from_millis(300))
                            };
                            LabelTravel {
                                from,
                                to,
                                started,
                                duration,
                            }
                        }
                    };
                    if now < travel.started + travel.duration {
                        window.request_animation_frame();
                    }
                    (travel.position(now).min(overflow), travel)
                },
            )
        } else {
            0.0
        };
        let previous = self.scroll.offset();
        let next = gpui::point(px(-offset), previous.y);
        // The parent already applied its old offset. Move by the difference
        // and update the handle so the two fade edges use the painted offset.
        window.with_element_offset(next - previous, |window| self.child.prepaint(window, cx));
        self.scroll.set_offset(next);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

fn label_fade_outset(overflow: f32, band: f32) -> f32 {
    let band = band.max(1.0);
    let progress = (overflow / band).clamp(0.0, 1.0);
    let eased = progress * progress * (3.0 - 2.0 * progress);
    band * (1.0 - eased)
}

#[cfg(not(feature = "gpui-fast"))]
impl IntoElement for EdgeFaded {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}
