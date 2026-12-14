//! The one "connect an account" dialog every connection flow draws, so
//! signing in to an agent, adding a server or adding a local login all
//! read the same way: a header with the service's mark, title and one line,
//! a body of numbered steps read top to bottom, one status line, and a
//! footer with the other way to connect on the left and Cancel and the
//! primary action on the right. It uses onboarding's look (`look`), the
//! same tokens the workspace dialogs use.
use crate::{assets::icon, onboarding::look, palette, settings_style as s};
use gpui::{prelude::*, *};

/// The card's width.
pub const WIDTH: f32 = 440.;
/// Below this window width onboarding drops its art panel.
const WIDE: f32 = 960.;
/// Footer and step buttons.
const BUTTON_HEIGHT: f32 = 34.;

/// Where the card is centred.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Over {
    /// The middle of the window.
    Window,
    /// Onboarding's form column, the left half while the art panel shows,
    /// so the card sits over the step it came from.
    FormColumn,
}

/// The card's left edge and width inside the window, for [`Over`].
pub fn column(over: Over, viewport_width: f32) -> (f32, f32) {
    match over {
        Over::FormColumn if viewport_width > WIDE => (0., viewport_width / 2.),
        _ => (0., viewport_width),
    }
}

/// The dialog over a scrim that covers the whole window and takes every
/// click, drawn above everything else.
pub fn modal(
    id: impl Into<ElementId>,
    viewport: Size<Pixels>,
    over: Over,
    card: impl IntoElement,
) -> AnyElement {
    scrim(id, viewport, over, card, |_, _, cx| cx.stop_propagation())
}

/// [`modal`] whose scrim also dismisses the dialog when clicked; the card
/// stops its own clicks from reaching the scrim.
pub fn modal_dismissable(
    id: impl Into<ElementId>,
    viewport: Size<Pixels>,
    over: Over,
    card: impl IntoElement,
    dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    scrim(id, viewport, over, card, dismiss)
}

fn scrim(
    id: impl Into<ElementId>,
    viewport: Size<Pixels>,
    over: Over,
    card: impl IntoElement,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let (left, width) = column(over, f32::from(viewport.width));
    deferred(
        anchored().position(point(px(0.), px(0.))).child(
            div()
                .id(id)
                .occlude()
                .w(viewport.width)
                .h(viewport.height)
                .bg(look::scrim())
                .on_mouse_down(MouseButton::Left, on_click)
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left(px(left))
                        .w(px(width))
                        .h(viewport.height)
                        .flex()
                        .items_center()
                        .justify_center()
                        .p(px(24.))
                        .child(card),
                ),
        ),
    )
    .priority(3)
    .into_any_element()
}

/// The dialog's card. Callers add [`header`], [`body`] and [`footer`].
pub fn card(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    look::dialog_card(WIDTH)
        .id(id)
        .role(Role::Dialog)
        .aria_label(label.into())
        .overflow_hidden()
        .text_color(look::text())
}

/// The service's mark in a rounded tile, as the header shows it.
pub fn mark_tile(mark: impl IntoElement) -> Div {
    div()
        .flex_none()
        .size(px(40.))
        .rounded(px(10.))
        .border_1()
        .border_color(look::hairline())
        .bg(s::frame_bg())
        .flex()
        .items_center()
        .justify_center()
        .child(mark)
}

/// Mark, title and one line under it, with the close button at the end.
pub fn header(
    mark: Option<AnyElement>,
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    close: Option<Stateful<Div>>,
) -> Div {
    let subtitle: SharedString = subtitle.into();
    div()
        .w_full()
        .px(px(24.))
        .pt(px(22.))
        .flex()
        .items_start()
        .gap(px(14.))
        .when_some(mark, |v, mark| v.child(mark))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    div()
                        .text_size(px(17.))
                        .line_height(px(22.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(look::text())
                        .child(title.into()),
                )
                .when(!subtitle.is_empty(), |v| {
                    v.child(
                        div()
                            .text_size(px(13.))
                            .line_height(px(19.))
                            .text_color(look::muted())
                            .child(subtitle),
                    )
                }),
        )
        .when_some(close, |v, close| v.child(close.mt(px(-4.)).mr(px(-6.))))
}

/// The steps and states between header and footer.
pub fn body() -> Div {
    div()
        .w_full()
        .px(px(24.))
        .pt(px(20.))
        .pb(px(24.))
        .flex()
        .flex_col()
        .gap(px(18.))
}

/// The bottom bar: `leading` on the left (the other way to connect), then
/// `actions` on the right (Cancel, then the primary action).
pub fn footer(leading: Option<AnyElement>, actions: Vec<AnyElement>) -> Div {
    div()
        .w_full()
        .px(px(24.))
        .py(px(14.))
        .flex()
        .items_center()
        .gap(px(8.))
        .border_t_1()
        .border_color(look::hairline())
        .bg(s::frame_bg().opacity(0.5))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .children(leading),
        )
        .children(actions)
}

/// A numbered step: the number and what to do, then its control under it.
pub fn step(number: usize, label: impl Into<SharedString>, control: impl IntoElement) -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .flex_none()
                        .size(px(20.))
                        .rounded_full()
                        .border_1()
                        .border_color(look::hairline())
                        .bg(s::frame_bg())
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(look::muted())
                        .child(number.to_string()),
                )
                .child(
                    div()
                        .text_size(px(13.))
                        .line_height(px(18.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(look::text())
                        .child(label.into()),
                ),
        )
        .child(control)
}

/// A large one-time code with its Copy button; clicking anywhere copies.
pub fn code_block(
    id: impl Into<ElementId>,
    code: impl Into<SharedString>,
    copied: bool,
) -> Stateful<Div> {
    let code: SharedString = code.into();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(SharedString::from(format!("Copy code {code}")))
        .tab_index(0)
        .w_full()
        .h(px(64.))
        .pl(px(20.))
        .pr(px(10.))
        .flex()
        .items_center()
        .gap(px(12.))
        .rounded(px(look::RADIUS))
        .border_1()
        .border_color(look::hairline())
        .bg(s::frame_bg())
        .cursor_pointer()
        .hover(|v| v.border_color(look::muted().opacity(0.5)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .font_family("Geist Mono")
                .text_size(px(24.))
                .line_height(px(30.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(look::text())
                .child(code),
        )
        .child(copy_chip(copied))
}

/// A command to run, set in mono, with its Copy button.
pub fn command_block(
    id: impl Into<ElementId>,
    command: impl Into<SharedString>,
    copied: bool,
) -> Stateful<Div> {
    let command: SharedString = command.into();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(SharedString::from(format!("Copy {command}")))
        .tab_index(0)
        .w_full()
        .h(px(look::CONTROL_HEIGHT))
        .pl(px(14.))
        .pr(px(8.))
        .flex()
        .items_center()
        .gap(px(10.))
        .rounded(px(look::RADIUS))
        .border_1()
        .border_color(look::hairline())
        .bg(s::frame_bg())
        .cursor_pointer()
        .hover(|v| v.border_color(look::muted().opacity(0.5)))
        .child(
            div()
                .flex_none()
                .font_family("Geist Mono")
                .text_size(px(13.))
                .text_color(look::muted())
                .child("$"),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family("Geist Mono")
                .text_size(px(13.))
                .text_color(look::text())
                .child(command),
        )
        .child(copy_chip(copied))
}

/// "Copy", or "Copied" with a check for a moment after.
fn copy_chip(copied: bool) -> Div {
    div()
        .flex_none()
        .h(px(28.))
        .px(px(10.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(px(7.))
        .border_1()
        .border_color(look::hairline())
        .bg(look::surface())
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(if copied {
            crate::cloud_settings::kit::accent()
        } else {
            look::text()
        })
        .child(
            icon(if copied { "check" } else { "copy" })
                .size(px(13.))
                .text_color(if copied {
                    crate::cloud_settings::kit::accent()
                } else {
                    look::muted()
                }),
        )
        .child(if copied { "Copied" } else { "Copy" })
}

/// A 44px field around an input, as onboarding draws them.
pub fn field(input: impl IntoElement) -> Div {
    look::field().child(div().flex_1().min_w_0().child(input))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The one filled action.
    Primary,
    /// A raised button for a second action in the body.
    Secondary,
    /// Text only: Cancel, and the other way to connect.
    Quiet,
}

/// Footer and body buttons. A disabled button takes no focus.
pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: Kind,
    enabled: bool,
) -> Stateful<Div> {
    let label = label.into();
    let fill = look::ink();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_index(if enabled { 0 } else { -1 })
        .flex_none()
        .h(px(BUTTON_HEIGHT))
        .px(px(14.))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .rounded(px(8.))
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .map(|v| match kind {
            Kind::Primary if enabled => v
                .bg(fill)
                .text_color(look::on_ink())
                .cursor_pointer()
                .hover(move |v| v.bg(fill.opacity(0.86))),
            Kind::Primary => v
                .border_1()
                .border_color(look::hairline())
                .bg(s::frame_bg())
                .text_color(look::muted()),
            Kind::Secondary => v
                .border_1()
                .border_color(look::hairline())
                .bg(look::surface())
                .text_color(if enabled { look::text() } else { look::muted() })
                .when(enabled, |v| {
                    v.cursor_pointer().hover(|v| v.bg(s::frame_bg()))
                }),
            Kind::Quiet => v.px(px(10.)).text_color(look::muted()).when(enabled, |v| {
                v.cursor_pointer()
                    .hover(|v| v.bg(s::frame_bg()).text_color(look::text()))
            }),
        })
        .child(label)
}

/// A full-width button that opens the service's page, with the
/// leave-the-app arrow.
pub fn open_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    button(id, label, Kind::Primary, true)
        .w_full()
        .h(px(look::CONTROL_HEIGHT))
        .rounded(px(look::RADIUS))
        .child(
            icon("arrow-up-right")
                .size(px(14.))
                .text_color(look::on_ink()),
        )
}

/// The other way to connect, as a quiet link at the footer's left.
pub fn link(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_index(0)
        .min_w_0()
        .truncate()
        .cursor_pointer()
        .text_size(px(13.))
        .text_color(look::muted())
        .hover(|v| v.text_color(look::text()))
        .child(label)
}

/// A calm progress line: a small spinner and what is happening.
pub fn waiting(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Div {
    div()
        .w_full()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(look::spinner(id, 13.))
        .child(
            div()
                .text_size(px(13.))
                .line_height(px(18.))
                .text_color(look::muted())
                .child(label.into()),
        )
}

/// The block a code will fill while it is on its way.
pub fn pending_block(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Div {
    div()
        .w_full()
        .h(px(64.))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .rounded(px(look::RADIUS))
        .border_1()
        .border_color(look::hairline())
        .bg(s::frame_bg().opacity(0.5))
        .child(look::spinner(id, 14.))
        .child(
            div()
                .text_size(px(13.))
                .text_color(look::muted())
                .child(label.into()),
        )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// Something to redo, like an expired code.
    Warning,
    /// The attempt failed.
    Error,
}

fn warning_color() -> Hsla {
    palette::tone(
        hsla(32. / 360., 0.92, 0.6, 1.),
        hsla(26. / 360., 0.9, 0.42, 1.),
    )
}

/// A tinted note for an expired code or a failed attempt: a title and what
/// to do next.
pub fn notice(tone: Tone, title: impl Into<SharedString>, detail: Option<SharedString>) -> Div {
    let color = match tone {
        Tone::Warning => warning_color(),
        Tone::Error => s::destructive_text(),
    };
    let glyph = match tone {
        Tone::Warning => "clock-circle",
        Tone::Error => "danger-triangle",
    };
    div()
        .w_full()
        .px(px(14.))
        .py(px(12.))
        .flex()
        .items_start()
        .gap(px(10.))
        .rounded(px(look::RADIUS))
        .border_1()
        .border_color(color.opacity(0.28))
        .bg(color.opacity(0.08))
        .child(
            icon(glyph)
                .mt(px(1.))
                .size(px(16.))
                .flex_none()
                .text_color(color),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(13.))
                        .line_height(px(18.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(look::text())
                        .child(title.into()),
                )
                .when_some(detail, |v, detail| {
                    v.child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(look::muted())
                            .child(detail),
                    )
                }),
        )
}

/// The finished state: a check, what is connected and what it enables.
pub fn success(title: impl Into<SharedString>, detail: impl Into<SharedString>) -> Div {
    let accent = crate::cloud_settings::kit::accent();
    div()
        .w_full()
        .py(px(8.))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(12.))
        .child(
            div()
                .size(px(48.))
                .rounded_full()
                .bg(accent.opacity(0.14))
                .flex()
                .items_center()
                .justify_center()
                .child(icon("check").size(px(22.)).text_color(accent)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(15.))
                        .line_height(px(20.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(look::text())
                        .child(title.into()),
                )
                .child(
                    div()
                        .text_size(px(13.))
                        .line_height(px(19.))
                        .text_color(look::muted())
                        .text_center()
                        .child(detail.into()),
                ),
        )
}

/// A one-line hint under a field.
pub fn hint(label: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.))
        .line_height(px(17.))
        .text_color(look::muted())
        .child(label.into())
}

/// The dialog's close button.
pub fn close(id: impl Into<ElementId>) -> Stateful<Div> {
    look::close_button(id)
}

#[cfg(test)]
mod tests {
    use super::{Over, column};

    #[test]
    fn onboarding_centres_over_its_form_column_only_while_the_art_shows() {
        assert_eq!(column(Over::FormColumn, 1440.), (0., 720.));
        assert_eq!(column(Over::FormColumn, 900.), (0., 900.));
        assert_eq!(column(Over::Window, 1440.), (0., 1440.));
    }
}
