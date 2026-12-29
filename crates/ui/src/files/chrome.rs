//! Floating capsules over a file preview: its name and actions at the top,
//! its own controls at the bottom. They fade in while the pointer is over the
//! preview, so the content gets the whole panel.
//!
//! Only for previews GPUI paints itself. On macOS a capsule above a native
//! page needs the overlay plane, which takes every click away from the page.
use crate::{frost, motion, popover, theme::Theme};
use gpui::{
    AnyElement, App, Bounds, Canvas, Context, DispatchPhase, MouseExitEvent, MouseMoveEvent,
    Pixels, SharedString, Window, canvas, div, prelude::*, px,
};

/// Distance between a capsule and the edge of the preview.
pub(super) const INSET: f32 = 12.0;
pub(super) const BUTTON: f32 = 26.0;
const HEIGHT: f32 = BUTTON + 2.0 * PADDING + 2.0;
const PADDING: f32 = 3.0;

/// The strip a capsule row covers, for content that scrolls beneath it.
pub(super) const BAND: f32 = HEIGHT + 2.0 * INSET;

/// A glass capsule at `shown` (0..=1) opacity.
pub(super) fn capsule(theme: &Theme, shown: f32, content: impl IntoElement) -> AnyElement {
    // Transparent elements still take clicks meant for what is beneath them.
    if shown <= 0.0 {
        return gpui::Empty.into_any_element();
    }
    let capsule = popover::glass_surface(theme, div().rounded(px(HEIGHT / 2.0)))
        .h(px(HEIGHT))
        .p(px(PADDING))
        .min_w_0()
        .flex()
        .items_center()
        .font_family(theme.font_sans.clone())
        .text_size(crate::typography::text_sm())
        .text_color(theme.text)
        .occlude()
        .child(content);
    // The blur ignores element opacity, so it has to fade on its own.
    let capsule = frost::floating_glass(HEIGHT / 2.0, frost::MENU_BLUR * shown, capsule);
    div()
        .min_w_0()
        .opacity(shown)
        .child(capsule)
        .into_any_element()
}

/// The middle of the bottom edge, for a preview's own controls.
pub(super) fn at_bottom(capsule: impl IntoElement) -> gpui::Div {
    div()
        .absolute()
        .bottom(px(INSET))
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(capsule)
}

/// A round button in a capsule. One that isn't `enabled` stays in its place.
pub(super) fn button(
    id: &'static str,
    label: &'static str,
    enabled: bool,
) -> gpui::Stateful<gpui::Div> {
    super::toolbar_button(id, label)
        .size(px(BUTTON))
        .rounded_full()
        .when(!enabled, |el| el.opacity(0.3).cursor_default())
}

/// Keeps `bounds` up to date for a preview that chooses what to draw by its
/// size. The size is only known while a frame is drawn. Notifying then doesn't
/// lead to another frame, so that waits until this one is done.
pub(super) fn measure<V: 'static>(
    cx: &Context<V>,
    bounds: fn(&mut V) -> &mut Bounds<Pixels>,
) -> Canvas<()> {
    let view = cx.weak_entity();
    canvas(
        move |drawn, window, cx| {
            let _ = view.update(cx, |view, cx| {
                if std::mem::replace(bounds(view), drawn) != drawn {
                    cx.defer_in(window, |_, _, cx| cx.notify());
                }
            });
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

/// Tracks the pointer over the whole preview for [`motion::hover_t`]. The
/// capsules and their buttons occlude the preview beneath them, so an
/// `on_hover` there would report a leave as soon as one is reached.
pub(super) fn hover_area(key: SharedString) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let moved = key.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    set_hovered(&moved, bounds.contains(&event.position), window, cx);
                }
            });
            window.on_mouse_event(move |_: &MouseExitEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    set_hovered(&key, false, window, cx);
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

fn set_hovered(key: &str, hovered: bool, window: &mut Window, cx: &mut App) {
    if motion::hover_target(key) != hovered {
        motion::set_hover(key, hovered, motion::reduced_motion(cx));
        window.refresh();
    }
}
