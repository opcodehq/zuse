//! Onboarding's own look: a roomy form column with large type, full-width
//! ink buttons, 44px fields and one rounded card per list, beside a
//! decorative panel. The Cloud panels it borrows draw their onboarding
//! sections with these pieces too, so every step reads as one page.
use crate::{
    assets::icon,
    palette, settings_style as s,
    shell::{MUTED, TEXT},
};
use gpui::{prelude::*, *};

/// The form column's width.
pub const FORM_WIDTH: f32 = 420.;
/// Fields and the primary button.
pub const CONTROL_HEIGHT: f32 = 44.;
pub const RADIUS: f32 = 11.;
pub const CARD_RADIUS: f32 = 12.;

pub fn text() -> Hsla {
    palette::rgb(TEXT).into()
}
pub fn muted() -> Hsla {
    palette::rgb(MUTED).into()
}
pub fn ink() -> Hsla {
    palette::action_fill()
}
pub fn on_ink() -> Hsla {
    palette::on_solid(ink())
}
/// Raised surfaces: fields, cards, small buttons.
pub fn surface() -> Hsla {
    s::card_bg()
}
pub fn hairline() -> Hsla {
    s::card_border()
}
pub fn scrim() -> Hsla {
    palette::tone(hsla(0., 0., 0., 0.55), hsla(80. / 360., 0.05, 0.12, 0.28))
}

pub fn title(label: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(28.))
        .line_height(px(34.))
        .font_weight(FontWeight::NORMAL)
        .text_color(text())
        .child(label.into())
}

pub fn subtitle(label: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(15.))
        .line_height(px(22.))
        .text_color(muted())
        .child(label.into())
}

pub fn note(label: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(13.))
        .line_height(px(19.))
        .text_color(muted())
        .child(label.into())
}

pub fn error(label: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(13.))
        .line_height(px(19.))
        .text_color(s::destructive_text())
        .child(label.into())
}

/// The step's one primary, full-width action.
pub fn primary(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
    glyph: Option<&'static str>,
) -> Stateful<Div> {
    let label = label.into();
    let fill = ink();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_index(if enabled { 0 } else { -1 })
        .w_full()
        .h(px(CONTROL_HEIGHT))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .rounded(px(RADIUS))
        .text_size(px(14.))
        .font_weight(FontWeight::MEDIUM)
        .map(|v| {
            if enabled {
                v.bg(fill)
                    .text_color(on_ink())
                    .shadow(vec![BoxShadow {
                        color: hsla(0., 0., 0., 0.18),
                        offset: point(px(0.), px(1.)),
                        blur_radius: px(2.),
                        spread_radius: px(0.),
                        inset: false,
                    }])
                    .cursor_pointer()
                    .hover(move |v| v.bg(fill.opacity(0.86)))
            } else {
                v.bg(surface()).text_color(muted())
            }
        })
        .when_some(glyph, |v, glyph| {
            v.child(
                icon(glyph)
                    .size(px(16.))
                    .text_color(if enabled { on_ink() } else { muted() }),
            )
        })
        .child(label)
}

/// The primary button while it waits on something elsewhere (the browser):
/// its quiet disabled look with a spinner.
pub fn waiting(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_index(-1)
        .w_full()
        .h(px(CONTROL_HEIGHT))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .rounded(px(RADIUS))
        .bg(surface())
        .text_size(px(14.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(muted())
        .child(spinner("primary-waiting-spinner", 14.))
        .child(label)
}

/// A full-width raised button for a second choice.
pub fn secondary(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_index(0)
        .w_full()
        .h(px(CONTROL_HEIGHT))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS))
        .border_1()
        .border_color(hairline())
        .bg(surface())
        .cursor_pointer()
        .hover(|v| v.bg(s::frame_bg()))
        .text_size(px(14.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(text())
        .child(label)
}

/// The small raised button at the end of a list row ("Connect").
pub fn small_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_index(0)
        .flex_none()
        .h(px(30.))
        .px(px(12.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(px(7.))
        .border_1()
        .border_color(hairline())
        .bg(surface())
        .shadow(vec![BoxShadow {
            color: hsla(0., 0., 0., 0.05),
            offset: point(px(0.), px(1.)),
            blur_radius: px(1.),
            spread_radius: px(0.),
            inset: false,
        }])
        .cursor_pointer()
        .hover(|v| v.bg(s::frame_bg()))
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(text())
        .child(label)
}

/// Quiet text: "Back", "Skip", "Sign out", "Manage GitHub access".
pub fn link(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_index(0)
        .flex()
        .items_center()
        .gap(px(6.))
        .cursor_pointer()
        .text_size(px(14.))
        .line_height(px(20.))
        .text_color(muted())
        .hover(|v| v.text_color(text()))
        .child(label)
}

/// A 44px raised field around an input.
pub fn field() -> Div {
    div()
        .w_full()
        .h(px(CONTROL_HEIGHT))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(14.))
        .rounded(px(RADIUS))
        .border_1()
        .border_color(hairline())
        .bg(surface())
}

/// One rounded card holding hairline-separated rows.
pub fn card(rows: Vec<AnyElement>) -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .rounded(px(CARD_RADIUS))
        .border_1()
        .border_color(hairline())
        .bg(surface())
        .overflow_hidden()
        .children(rows)
}

/// A list row: leading tile, title over a one-line description, trailing
/// control. Every row after the first draws the hairline above it.
pub fn list_row(
    first: bool,
    leading: Option<AnyElement>,
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    trailing: Option<AnyElement>,
) -> Div {
    row(first, leading, title, description, trailing, false)
}

/// A [`list_row`] whose description may take more than one line.
pub fn wrapping_row(
    first: bool,
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    trailing: Option<AnyElement>,
) -> Div {
    row(first, None, title, description, trailing, true)
}

fn row(
    first: bool,
    leading: Option<AnyElement>,
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    trailing: Option<AnyElement>,
    wraps: bool,
) -> Div {
    let description: SharedString = description.into();
    div()
        .w_full()
        .min_h(px(60.))
        .px(px(14.))
        .py(px(10.))
        .flex()
        .items_center()
        .gap(px(12.))
        .when(!first, |v| v.border_t_1().border_color(hairline()))
        .when_some(leading, |v, leading| v.child(leading))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(1.))
                .child(
                    div()
                        .truncate()
                        .text_size(px(14.))
                        .line_height(px(20.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(text())
                        .child(title.into()),
                )
                .when(!description.is_empty(), |v| {
                    v.child(
                        div()
                            .when(!wraps, |v| v.truncate())
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(muted())
                            .child(description),
                    )
                }),
        )
        .when_some(trailing, |v, trailing| {
            v.child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(trailing),
            )
        })
}

/// A rounded square holding a row's mark.
pub fn tile(mark: impl IntoElement) -> Div {
    div()
        .flex_none()
        .size(px(32.))
        .rounded(px(8.))
        .border_1()
        .border_color(hairline())
        .bg(s::frame_bg())
        .flex()
        .items_center()
        .justify_center()
        .child(mark)
}

/// A tile with one of the app's glyphs.
pub fn glyph_tile(glyph: &'static str) -> Div {
    tile(icon(glyph).size(px(16.)).text_color(text()))
}

pub fn checkbox(checked: bool, disabled: bool) -> Div {
    div()
        .flex_none()
        .size(px(16.))
        .rounded(px(4.))
        .border_1()
        .flex()
        .items_center()
        .justify_center()
        .map(|v| {
            if checked && disabled {
                v.border_color(hairline())
                    .bg(s::frame_bg())
                    .child(icon("check").size(px(11.)).text_color(muted()))
            } else if checked {
                v.border_color(ink())
                    .bg(ink())
                    .child(icon("check").size(px(11.)).text_color(on_ink()))
            } else {
                v.border_color(hairline()).bg(s::frame_bg())
            }
        })
}

/// "Connected", with a check in the accent.
pub fn connected(label: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(px(13.))
        .text_color(muted())
        .child(
            icon("check-circle")
                .size(px(15.))
                .text_color(crate::cloud_settings::kit::accent()),
        )
        .child(label.into())
}

pub fn spinner(id: impl Into<ElementId>, size: f32) -> AnyElement {
    icon("refresh")
        .size(px(size))
        .text_color(muted())
        .with_animation(
            id,
            Animation::new(std::time::Duration::from_millis(1000)).repeat(),
            |svg, t| svg.with_transformation(Transformation::rotate(percentage(t))),
        )
        .into_any_element()
}

/// A centred dialog over the window: `card` on a quiet scrim, drawn above
/// everything else.
pub fn dialog(
    id: impl Into<ElementId>,
    viewport: Size<Pixels>,
    card: impl IntoElement,
) -> AnyElement {
    deferred(
        anchored().position(point(px(0.), px(0.))).child(
            div()
                .id(id)
                .occlude()
                .w(viewport.width)
                .h(viewport.height)
                .bg(scrim())
                .flex()
                .items_center()
                .justify_center()
                .p(px(24.))
                .child(card),
        ),
    )
    .priority(3)
    .into_any_element()
}

/// The dialog's card.
pub fn dialog_card(width: f32) -> Div {
    div()
        .w(px(width))
        .max_w_full()
        .flex()
        .flex_col()
        .rounded(px(14.))
        .border_1()
        .border_color(hairline())
        .bg(surface())
        .shadow(vec![BoxShadow {
            color: hsla(0., 0., 0., 0.22),
            offset: point(px(0.), px(16.)),
            blur_radius: px(48.),
            spread_radius: px(-8.),
            inset: false,
        }])
}

/// The dialog's close button.
pub fn close_button(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label("Close")
        .tab_index(0)
        .flex_none()
        .size(px(28.))
        .rounded(px(7.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|v| v.bg(s::frame_bg()))
        .child(icon("close").size(px(14.)).text_color(muted()))
}
