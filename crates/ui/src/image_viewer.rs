//! Shared image geometry and native pointer gestures. Scaling reuses the texture.
use crate::tooltip::TooltipExt as _;
use gpui::{
    AnyElement, App, Bounds, Image, MouseButton, Pixels, Point, ScrollDelta, Size, TouchPhase,
    Window, div, point, prelude::*, px, size,
};
use std::{cell::RefCell, rc::Rc, sync::Arc};

#[derive(Clone, Default)]
pub(crate) struct ImageView(Rc<RefCell<ViewState>>);

#[derive(Default)]
struct ViewState {
    owner: Option<gpui::EntityId>,
    geometry: Geometry,
    bounds: Bounds<Pixels>,
    drag: Option<(Point<f32>, Point<f32>)>,
    dragged: bool,
    pinch: Option<(f32, f32)>,
}

#[derive(Clone, Copy, Debug)]
struct Geometry {
    natural: Size<f32>,
    viewport: Size<f32>,
    scale: f32,
    pan: Point<f32>,
    fitted: bool,
    /// Space a fitted image keeps clear on every side.
    margin: f32,
}

impl Default for Geometry {
    fn default() -> Self {
        Self {
            natural: size(1.0, 1.0),
            viewport: size(1.0, 1.0),
            scale: 1.0,
            pan: point(0.0, 0.0),
            fitted: true,
            margin: 0.0,
        }
    }
}

impl Geometry {
    fn fit_scale(&self) -> f32 {
        let room = |length: f32| (length - 2.0 * self.margin).max(1.0);
        (room(self.viewport.width) / self.natural.width)
            .min(room(self.viewport.height) / self.natural.height)
            .min(1.0)
    }
    /// The smallest and largest scale. Bounds layout coordinates even for SVGs
    /// with enormous logical dimensions.
    fn scale_limits(&self) -> (f32, f32) {
        let fit = self.fit_scale();
        let maximum = (131072.0 / self.natural.width.max(self.natural.height))
            .min(32.0)
            .max(fit);
        (fit.min(0.01), maximum)
    }
    fn pannable(&self) -> bool {
        self.natural.width * self.scale > self.viewport.width
            || self.natural.height * self.scale > self.viewport.height
    }
    fn resize(&mut self, natural: Size<f32>, viewport: Size<f32>) {
        if ![
            natural.width,
            natural.height,
            viewport.width,
            viewport.height,
        ]
        .iter()
        .all(|v| v.is_finite() && *v > 0.0)
        {
            return;
        }
        self.natural = natural;
        self.viewport = viewport;
        if self.fitted {
            self.fit();
        } else {
            self.clamp_pan();
        }
    }
    fn fit(&mut self) {
        self.scale = self.fit_scale();
        self.pan = point(0.0, 0.0);
        self.fitted = true;
    }
    fn clamp_pan(&mut self) {
        let limit = point(
            ((self.natural.width * self.scale - self.viewport.width) / 2.0).max(0.0),
            ((self.natural.height * self.scale - self.viewport.height) / 2.0).max(0.0),
        );
        self.pan.x = self.pan.x.clamp(-limit.x, limit.x);
        self.pan.y = self.pan.y.clamp(-limit.y, limit.y);
    }
    fn zoom(&mut self, scale: f32, anchor: Point<f32>) {
        if !scale.is_finite() || scale <= 0.0 || !anchor.x.is_finite() || !anchor.y.is_finite() {
            return;
        }
        let (minimum, maximum) = self.scale_limits();
        let scale = scale.clamp(minimum, maximum);
        let ratio = scale / self.scale;
        let anchor = anchor - point(self.viewport.width / 2.0, self.viewport.height / 2.0);
        self.pan = point(
            anchor.x - (anchor.x - self.pan.x) * ratio,
            anchor.y - (anchor.y - self.pan.y) * ratio,
        );
        self.scale = scale;
        self.fitted = false;
        self.clamp_pan();
    }
    fn pan_by(&mut self, delta: Point<f32>) -> bool {
        if !delta.x.is_finite() || !delta.y.is_finite() {
            return false;
        }
        let before = self.pan;
        self.pan = self.pan + delta;
        self.clamp_pan();
        self.pan != before
    }
    fn image_origin(&self) -> Point<f32> {
        point(
            (self.viewport.width - self.natural.width * self.scale) / 2.0 + self.pan.x,
            (self.viewport.height - self.natural.height * self.scale) / 2.0 + self.pan.y,
        )
    }
}

fn scroll_pixels(delta: ScrollDelta) -> Point<f32> {
    match delta {
        ScrollDelta::Pixels(p) => point(f32::from(p.x), f32::from(p.y)),
        ScrollDelta::Lines(p) => point(p.x * 40.0, p.y * 40.0),
    }
}

impl ViewState {
    fn local(&self, position: Point<Pixels>) -> Point<f32> {
        point(
            f32::from(position.x - self.bounds.origin.x),
            f32::from(position.y - self.bounds.origin.y),
        )
    }
    fn pinch(&mut self, event: &gpui::PinchEvent) {
        if event.phase == TouchPhase::Ended {
            self.pinch = None;
            return;
        }
        if !event.delta.is_finite() {
            return;
        }
        if event.phase == TouchPhase::Started {
            self.pinch = Some((self.geometry.scale, 1.0));
        }
        let (start, factor) = self.pinch.get_or_insert((self.geometry.scale, 1.0));
        *factor = (*factor + event.delta).max(0.001);
        let scale = *start * *factor;
        let local = self.local(event.position);
        self.geometry.zoom(scale, local);
    }
    fn wheel(&mut self, event: &gpui::ScrollWheelEvent) -> bool {
        let delta = scroll_pixels(event.delta);
        if event.modifiers.control
            || (matches!(event.delta, ScrollDelta::Lines(_)) && delta.y.abs() > delta.x.abs())
        {
            let scale = self.geometry.scale * (delta.y * 0.0025).clamp(-2.0, 2.0).exp();
            self.geometry.zoom(scale, self.local(event.position));
            true
        } else {
            self.geometry.pan_by(delta)
        }
    }
    fn pointer_down(&mut self, position: Point<Pixels>) {
        self.dragged = false;
        self.drag = Some((self.local(position), self.geometry.pan));
    }
    fn pointer_move(&mut self, event: &gpui::MouseMoveEvent) -> bool {
        if !event.dragging() {
            self.drag = None;
            return false;
        }
        let Some((start, pan)) = self.drag else {
            return false;
        };
        let delta = self.local(event.position) - start;
        if delta.x.hypot(delta.y) >= 4.0 {
            self.dragged = true;
        }
        if !self.dragged {
            return false;
        }
        self.geometry.pan = pan;
        self.geometry.pan_by(delta);
        true
    }
}

/// Turns horizontal trackpad swipes and wheel tilts into gallery steps. One
/// gesture steps at most once: momentum and the rest of the swipe are ignored
/// until input pauses, so a flick never skips several images.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Swipe {
    travel: Point<f32>,
    fired: bool,
    last: Option<std::time::Instant>,
}

impl Swipe {
    const PAUSE: std::time::Duration = std::time::Duration::from_millis(220);
    const THRESHOLD: f32 = 60.0;

    /// `Some(1)` for the next image, `Some(-1)` for the previous one.
    pub(crate) fn feed(&mut self, delta: ScrollDelta, now: std::time::Instant) -> Option<isize> {
        if self
            .last
            .is_none_or(|last| now.saturating_duration_since(last) > Self::PAUSE)
        {
            *self = Self::default();
        }
        self.last = Some(now);
        if self.fired {
            return None;
        }
        let delta = scroll_pixels(delta);
        if !delta.x.is_finite() || !delta.y.is_finite() {
            return None;
        }
        self.travel = self.travel + delta;
        let (x, y) = (self.travel.x, self.travel.y);
        if x.abs() < Self::THRESHOLD || x.abs() < y.abs() * 1.5 {
            return None;
        }
        self.fired = true;
        // Fingers moving left (negative delta) bring the next image in.
        Some(if x < 0.0 { 1 } else { -1 })
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Zoom {
    In,
    Out,
    Fit,
    Actual,
}

/// What custom zoom controls need to draw themselves.
#[derive(Clone, Copy)]
pub(crate) struct Zoomed {
    pub scale: f32,
    pub can_zoom_in: bool,
    pub can_zoom_out: bool,
    pub pannable: bool,
}

pub(crate) type ImageClick = Rc<dyn Fn(&mut Window, &mut App)>;

impl ImageView {
    pub fn begin_click(&self) {
        let mut state = self.0.borrow_mut();
        state.drag = None;
        state.dragged = false;
    }

    pub fn dragged(&self) -> bool {
        self.0.borrow().dragged
    }

    pub fn reset(&self) {
        *self.0.borrow_mut() = ViewState::default();
    }

    /// `None` until the image has been laid out once.
    pub(crate) fn zoomed(&self) -> Option<Zoomed> {
        let state = self.0.borrow();
        if state.bounds.size.width <= px(0.) || state.bounds.size.height <= px(0.) {
            return None;
        }
        let geometry = &state.geometry;
        let (minimum, maximum) = geometry.scale_limits();
        Some(Zoomed {
            scale: geometry.scale,
            can_zoom_in: geometry.scale < maximum,
            can_zoom_out: geometry.scale > minimum,
            pannable: geometry.pannable(),
        })
    }

    pub(crate) fn adjust(&self, action: Zoom, cx: &mut App) {
        let mut state = self.0.borrow_mut();
        let g = &mut state.geometry;
        let center = point(g.viewport.width / 2., g.viewport.height / 2.);
        match action {
            Zoom::Fit => g.fit(),
            Zoom::Actual => g.zoom(1., center),
            Zoom::In => g.zoom(g.scale * 1.25, center),
            Zoom::Out => g.zoom(g.scale / 1.25, center),
        }
        if let Some(owner) = state.owner {
            cx.notify(owner);
        }
    }

    pub(crate) fn key(&self, event: &gpui::KeyDownEvent, cx: &mut App) -> bool {
        let action = match event.keystroke.key.as_str() {
            "+" | "=" => Zoom::In,
            "-" | "_" => Zoom::Out,
            "0" => Zoom::Fit,
            "1" => Zoom::Actual,
            _ => return false,
        };
        self.adjust(action, cx);
        cx.stop_propagation();
        true
    }

    fn controls(&self, cx: &App) -> AnyElement {
        let theme = crate::theme::Theme::of(cx);
        let percent = format!("{:.0}%", self.0.borrow().geometry.scale * 100.);
        let button = |id: &'static str, label: &'static str, text: String, width, action| {
            let viewer = self.clone();
            div()
                .id(id)
                .role(gpui::Role::Button)
                .aria_label(label)
                .tip(label)
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .w(px(width))
                .h(px(28.))
                .cursor_pointer()
                .hover(|d| d.bg(theme.element_hover))
                .text_size(px(if width < 32. { 18. } else { 12. }))
                .child(text)
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    viewer.adjust(action, cx);
                })
        };
        div()
            .id("image-zoom-controls")
            .flex_none()
            .flex()
            .items_center()
            .gap(px(2.))
            .p(px(3.))
            .rounded_full()
            .border_1()
            .border_color(theme.border)
            .bg(theme.panel_bg())
            .text_color(theme.text)
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(button(
                "zoom-out",
                "Zoom out (−)",
                "−".into(),
                28.,
                Zoom::Out,
            ))
            .child(button(
                "zoom-actual",
                "Actual size (1)",
                percent,
                54.,
                Zoom::Actual,
            ))
            .child(button("zoom-in", "Zoom in (+)", "+".into(), 28., Zoom::In))
            .child(div().w(px(1.)).h(px(14.)).bg(theme.border))
            .child(button(
                "zoom-fit",
                "Fit to window (0)",
                "Fit".into(),
                40.,
                Zoom::Fit,
            ))
            .into_any_element()
    }

    /// The image above its zoom controls.
    pub fn render(
        &self,
        image: Arc<Image>,
        natural: Size<Pixels>,
        on_image_click: Option<ImageClick>,
        plate: Option<gpui::Hsla>,
        fit_radius: Pixels,
        cx: &mut App,
    ) -> AnyElement {
        let radius = if self.0.borrow().geometry.fitted {
            fit_radius
        } else {
            px(0.)
        };
        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.))
            .child(self.viewport(image, natural, on_image_click, plate, radius, 0.))
            .child(self.controls(cx))
            .into_any_element()
    }

    /// Only the image and its gestures, for callers that float their own
    /// controls over it. A fitted image stays `margin` clear of the edges.
    pub(crate) fn viewport(
        &self,
        image: Arc<Image>,
        natural: Size<Pixels>,
        on_image_click: Option<ImageClick>,
        plate: Option<gpui::Hsla>,
        radius: Pixels,
        margin: f32,
    ) -> AnyElement {
        let natural = size(f32::from(natural.width), f32::from(natural.height));
        {
            let mut state = self.0.borrow_mut();
            let bounds = state.bounds;
            state.geometry.margin = margin;
            state.geometry.resize(
                natural,
                size(f32::from(bounds.size.width), f32::from(bounds.size.height)),
            );
        }
        let measured = {
            let bounds = self.0.borrow().bounds;
            bounds.size.width > px(0.0) && bounds.size.height > px(0.0)
        };
        let geometry = self.0.borrow().geometry;
        let origin = geometry.image_origin();
        let measure = self.clone();
        let wheel = self.clone();
        let pinch = self.clone();
        let down = self.clone();
        let movement = self.clone();
        let up = self.clone();
        let up_out = self.clone();
        let click = self.clone();
        div()
            .id("image-viewport")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .size_full()
            .relative()
            .overflow_hidden()
            .on_scroll_wheel(move |event, window, cx| {
                if wheel.0.borrow_mut().wheel(event) {
                    cx.stop_propagation();
                    window.prevent_default();
                    if let Some(owner) = wheel.0.borrow().owner {
                        cx.notify(owner);
                    }
                }
            })
            .on_pinch(move |event, window, cx| {
                pinch.0.borrow_mut().pinch(event);
                cx.stop_propagation();
                window.prevent_default();
                if let Some(owner) = pinch.0.borrow().owner {
                    cx.notify(owner);
                }
            })
            .on_mouse_down(MouseButton::Left, move |event, window, _| {
                down.0.borrow_mut().pointer_down(event.position);
                window.prevent_default();
            })
            .on_mouse_up(MouseButton::Left, move |_, _, _| {
                up.0.borrow_mut().drag = None;
            })
            .on_mouse_up_out(MouseButton::Left, move |_, _, _| {
                up_out.0.borrow_mut().drag = None;
            })
            .on_click(move |event, window, cx| {
                let state = click.0.borrow();
                if state.dragged {
                    cx.stop_propagation();
                    return;
                }
                let local = state.local(event.position());
                let geometry = state.geometry;
                let origin = geometry.image_origin();
                let inside = local.x >= origin.x
                    && local.y >= origin.y
                    && local.x <= origin.x + geometry.natural.width * geometry.scale
                    && local.y <= origin.y + geometry.natural.height * geometry.scale;
                drop(state);
                if inside {
                    cx.stop_propagation();
                    if let Some(on_click) = &on_image_click {
                        on_click(window, cx);
                    } else if event.click_count() == 2 {
                        let mut state = click.0.borrow_mut();
                        if geometry.fitted {
                            state.geometry.zoom((geometry.scale * 2.).max(1.), local);
                        } else {
                            state.geometry.fit();
                        }
                        if let Some(owner) = state.owner {
                            cx.notify(owner);
                        }
                    }
                }
            })
            .when_some(plate, |viewport, plate| {
                viewport.child(
                    div()
                        .absolute()
                        .left(px(origin.x))
                        .top(px(origin.y))
                        .w(px(natural.width * geometry.scale))
                        .h(px(natural.height * geometry.scale))
                        .rounded(radius)
                        .bg(plate),
                )
            })
            .when(measured, |viewport| {
                viewport.child(
                    gpui::img(image)
                        .absolute()
                        .left(px(origin.x))
                        .top(px(origin.y))
                        .w(px(natural.width * geometry.scale))
                        .h(px(natural.height * geometry.scale))
                        .rounded(radius)
                        .object_fit(gpui::ObjectFit::Contain),
                )
            })
            .child(
                gpui::canvas(
                    move |bounds, window, cx| {
                        let mut state = measure.0.borrow_mut();
                        // Capture during prepaint, when GPUI knows the owning view.
                        let owner = window.current_view();
                        state.owner = Some(owner);
                        if state.bounds != bounds {
                            state.bounds = bounds;
                            state.geometry.resize(
                                natural,
                                size(f32::from(bounds.size.width), f32::from(bounds.size.height)),
                            );
                            window.defer(cx, move |_, cx| cx.notify(owner));
                        }
                    },
                    move |_, _, window, _| {
                        // Continue an image drag beyond its viewport without taking over
                        // other pointers. Release is handled inside and outside the hitbox.
                        let movement = movement.clone();
                        window.on_mouse_event(
                            move |event: &gpui::MouseMoveEvent, phase, _window, cx| {
                                if phase == gpui::DispatchPhase::Bubble
                                    && movement.0.borrow_mut().pointer_move(event)
                                {
                                    cx.stop_propagation();
                                    if let Some(owner) = movement.0.borrow().owner {
                                        cx.notify(owner);
                                    }
                                }
                            },
                        );
                    },
                )
                .absolute()
                .inset_0(),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn image_zoom_preserves_pointer_and_fit_clears_pan() {
        let mut g = Geometry::default();
        g.resize(size(1600., 1200.), size(800., 600.));
        assert_eq!(g.scale, 0.5);
        let cursor = point(320., 220.);
        let pixel = (cursor - g.image_origin()) / g.scale;
        g.zoom(1., cursor);
        assert_eq!(cursor - g.image_origin(), pixel);
        g.pan_by(point(9999., 9999.));
        assert_eq!(g.pan, point(400., 300.));
        g.fit();
        assert_eq!(g.scale, 0.5);
        assert_eq!(g.pan, point(0., 0.));
    }

    #[test]
    fn fit_margin_keeps_the_edges_clear() {
        let mut g = Geometry {
            margin: 16.,
            ..Geometry::default()
        };
        g.resize(size(1600., 1200.), size(832., 632.));
        assert_eq!(g.scale, 0.5);
        assert_eq!(g.image_origin(), point(16., 16.));
        assert!(!g.pannable());
        // Small images are never enlarged, and a tiny pane still has a scale.
        g.resize(size(100., 100.), size(832., 632.));
        assert_eq!(g.scale, 1.);
        g.resize(size(100., 100.), size(20., 20.));
        assert!(g.scale > 0.);
    }
}
