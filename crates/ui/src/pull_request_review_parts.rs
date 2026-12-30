//! What the cards, the bar and the sheet of a pull request's review are made
//! of. A draft is dashed and amber until it is posted.
use super::*;

pub(super) const AVATAR_SIZE: f32 = 20.0;
pub(super) const RADIUS: f32 = 12.0;

/// Marks what isn't on GitHub yet.
pub(super) fn draft_dot(theme: &Theme) -> gpui::Div {
    div()
        .flex_none()
        .size(px(6.0))
        .rounded_full()
        .bg(theme.warning)
}

pub(super) fn draft_label(label: String, theme: &Theme) -> gpui::Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(5.0))
        .text_size(crate::typography::text_xs())
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(theme.warning)
        .child(draft_dot(theme))
        .child(label)
}

/// The dashed card of something that isn't on GitHub yet.
pub(super) fn not_sent_yet(theme: &Theme) -> gpui::Div {
    div()
        .rounded(px(RADIUS))
        .border_1()
        .border_dashed()
        .border_color(theme.warning.opacity(0.4))
        .bg(theme.warning.opacity(0.05))
}

/// Someone's picture and name, as every comment starts.
pub(super) fn speaker(login: &str, id: String, theme: &Theme) -> [AnyElement; 2] {
    [
        crate::pull_request_media::avatar(login, id.into(), AVATAR_SIZE, theme),
        div()
            .min_w_0()
            .truncate()
            .text_color(theme.text)
            .font_weight(gpui::FontWeight::MEDIUM)
            .child(login.to_owned())
            .into_any_element(),
    ]
}

/// Where text is written. A press anywhere in it starts writing.
pub(super) fn field_box(
    input: &Entity<crate::composer::ComposerInput>,
    min_height: f32,
    cx: &App,
) -> gpui::Div {
    let focus = input.read(cx).focus_handle(cx);
    div()
        .min_h(px(min_height))
        .cursor_text()
        .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
            window.focus(&focus, cx);
            cx.stop_propagation();
        })
        .child(input.clone())
}

fn button(face: gpui::Div, id: String, label: String, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    face.id(SharedString::from(id))
        .role(gpui::Role::Button)
        .aria_label(label)
        .tab_index(0)
        .flex_none()
        .text_size(crate::typography::text_xs())
        .focus_visible(|style| style.border_1().border_color(theme.accent))
}

pub(super) fn small_button(id: String, label: String, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    button(widgets::ghost_action(theme), id, label.clone(), theme)
        .px(px(8.0))
        .child(label)
}

/// A button with a face of its own, for what a thread can be asked to do.
pub(super) fn soft_button(id: String, label: String, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    let face = widgets::action_button(theme, widgets::ActionTone::Filled);
    button(face, id, label.clone(), theme)
        .px(px(12.0))
        .child(label)
}

/// A small button that is only an icon, and says what it does when pointed at.
pub(super) fn glyph_button(
    id: String,
    glyph: &'static str,
    label: String,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    button(widgets::ghost_action(theme), id, label.clone(), theme)
        .size(px(24.0))
        .min_h(px(24.0))
        .p(px(0.0))
        .justify_center()
        .child(
            crate::icons::icon(glyph)
                .size(px(13.0))
                .text_color(theme.text_muted),
        )
        .tip(label)
}

/// The one button in a card or panel that moves things along.
pub(super) fn main_button(
    id: String,
    label: String,
    ready: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let face = widgets::action_button(theme, widgets::ActionTone::Solid);
    button(face, id, label.clone(), theme)
        .px(px(12.0))
        .when(!ready, |el| el.opacity(0.5).cursor_default())
        .child(label)
}
