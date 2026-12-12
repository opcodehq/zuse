//! Shared automation controls: the centered editor/history dialog,
//! `AutomationSection`/`Row`/`Field`/`Notice`, `TriggerIcon` and buttons on
//! Zuse's shared action faces. Field sizes follow the automations PR's
//! Tailwind classes (`text-xs` = 12px, `text-[11px]`, `h-7` = 28px).
use super::*;

/// The editor and run-history dialogs' widths; both shrink to the window.
pub(super) const SHEET_WIDTH: f32 = 640.0;
pub(super) const HISTORY_WIDTH: f32 = 560.0;

/// Breathing room kept between a dialog and the window edges.
const DIALOG_GUTTER: f32 = 32.0;
/// Tallest a dialog grows before its body scrolls.
const DIALOG_MAX_HEIGHT: f32 = 760.0;
/// Matches [`popover::dialog_card`]'s rounding.
const DIALOG_RADIUS: f32 = 16.0;

pub(super) fn xs() -> Pixels {
    px(12.0)
}
pub(super) fn xxs() -> Pixels {
    px(11.0)
}

/// A centered dialog on the shared glass surface: scrim, then a card with a
/// fixed header, a scrolling body and an optional footer band. Clicking the
/// scrim calls `on_dismiss`. Its dropdowns paint above it on the menu layer.
pub(super) fn sheet(
    id: &'static str,
    theme: &Theme,
    viewport: gpui::Size<Pixels>,
    width: f32,
    header: impl IntoElement,
    body: impl IntoElement,
    footer: Option<AnyElement>,
    on_dismiss: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let gutter = DIALOG_GUTTER * 2.0;
    let width = px(width.min((f32::from(viewport.width) - gutter).max(320.0)));
    let max_height = px(DIALOG_MAX_HEIGHT.min((f32::from(viewport.height) - gutter).max(240.0)));
    let card = popover::glass_surface(theme, div())
        .w(width)
        .max_h(max_height)
        .rounded(px(DIALOG_RADIUS))
        .overflow_hidden()
        .flex()
        .flex_col()
        .text_color(theme.text)
        .text_size(xs())
        .occlude()
        .child(header)
        .child(body)
        .children(footer);
    let card = crate::frost::floating_glass(DIALOG_RADIUS, crate::frost::MENU_BLUR, card);
    // Mounted in the shell's overlay stack, not a deferred layer: the
    // dropdowns inside open on the menu layer, which must paint above it.
    div()
        .id(id)
        .absolute()
        .inset_0()
        .size_full()
        .occlude()
        .child(
            div()
                .id(SharedString::from(format!("{id}-scrim")))
                .absolute()
                .inset_0()
                .bg(popover::scrim_alpha(0.35))
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .on_mouse_down(gpui::MouseButton::Left, on_dismiss),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(crate::motion::dialog_in(id, div().child(card))),
        )
        .into_any_element()
}

/// The dialog's fixed header row.
pub(super) fn sheet_header() -> gpui::Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(12.0))
        .px(px(20.0))
        .pt(px(18.0))
        .pb(px(14.0))
}

/// `SheetTitle`: `font-semibold text-sm`.
pub(super) fn sheet_title(theme: &Theme, title: impl Into<SharedString>) -> gpui::Div {
    div()
        .min_w_0()
        .truncate()
        .text_size(px(15.0))
        .line_height(px(20.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(theme.text_strong)
        .child(title.into())
}

/// The dialog's scrolling body.
pub(super) fn sheet_body(
    id: &'static str,
    scroll: &gpui::ScrollHandle,
) -> gpui::Stateful<gpui::Div> {
    // Content-sized up to the card's max height, then it scrolls.
    div()
        .id(id)
        .flex_auto()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .px(px(20.0))
        .pb(px(24.0))
}

/// The dialog's action band, tinted like every other Zuse dialog footer.
pub(super) fn sheet_footer(theme: &Theme) -> gpui::Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.0))
        .border_t_1()
        .border_color(theme.hairline(0.08))
        .bg(popover::dialog_footer_fill(theme))
        .px(px(20.0))
        .py(px(12.0))
}

/// `AutomationSection`: muted 12px title, optional trailing action, content.
pub(super) fn section(theme: &Theme, title: &str, action: Option<AnyElement>) -> gpui::Div {
    div().flex().flex_col().gap(px(8.0)).child(
        div()
            .min_h(px(28.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .text_size(xs())
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text_muted)
                    .child(SharedString::from(title.to_owned())),
            )
            .children(action.map(|a| div().flex_none().flex().gap(px(4.0)).child(a))),
    )
}

/// `AutomationRow`: label (+hint) left, a 224px control slot right.
pub(super) fn row(
    theme: &Theme,
    label: &str,
    hint: Option<&str>,
    control: impl IntoElement,
) -> gpui::Div {
    div()
        .min_h(px(28.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(24.0))
        .child(
            div()
                .min_w_0()
                .child(
                    div()
                        .text_size(xs())
                        .child(SharedString::from(label.to_owned())),
                )
                .when_some(hint, |el, hint| {
                    el.child(
                        div()
                            .mt(px(2.0))
                            .text_size(xxs())
                            .line_height(px(16.0))
                            .text_color(theme.text_muted)
                            .child(SharedString::from(hint.to_owned())),
                    )
                }),
        )
        .child(
            div()
                .flex_none()
                .w(px(224.0))
                .flex()
                .items_center()
                .justify_end()
                .gap(px(6.0))
                .child(control),
        )
}

/// `AutomationField`: stacked 11px muted label, control, optional hint.
pub(super) fn field(
    theme: &Theme,
    label: &str,
    control: impl IntoElement,
    hint: Option<&str>,
) -> gpui::Div {
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .text_size(xxs())
                .text_color(theme.text_muted)
                .child(SharedString::from(label.to_owned())),
        )
        .child(control)
        .when_some(hint, |el, hint| {
            el.child(
                div()
                    .text_size(xxs())
                    .line_height(px(16.0))
                    .text_color(theme.text_muted)
                    .child(SharedString::from(hint.to_owned())),
            )
        })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum NoticeTone {
    Error,
}

/// `AutomationNotice`: icon, 11px text, optional trailing action.
pub(super) fn notice(
    theme: &Theme,
    tone: NoticeTone,
    content: impl IntoElement,
    action: Option<AnyElement>,
) -> gpui::Div {
    let (bg, icon_path, icon_color, text) = match tone {
        NoticeTone::Error => (
            theme.danger.opacity(0.10),
            icons::DANGER_TRIANGLE,
            theme.danger,
            theme.text,
        ),
    };
    div()
        .flex()
        .items_start()
        .gap(px(8.0))
        .rounded(px(6.0))
        .px(px(10.0))
        .py(px(8.0))
        .bg(bg)
        .text_size(xxs())
        .line_height(px(16.0))
        .text_color(text)
        .child(
            icon(icon_path)
                .mt(px(1.0))
                .size(px(14.0))
                .text_color(icon_color),
        )
        .child(div().min_w_0().flex_1().child(content))
        .children(action.map(|a| div().flex_none().my(px(-4.0)).child(a)))
}

/// `FieldError`: 11px destructive line.
pub(super) fn field_error(theme: &Theme, message: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(xxs())
        .text_color(theme.danger)
        .child(message.into())
}

/// `TriggerIcon`: Hugeicons glyphs; GitHub and Slack use their brand marks.
pub(super) fn trigger_icon(theme: &Theme, kind: &str, size: f32, color: gpui::Hsla) -> AnyElement {
    match kind {
        "slack" => gpui::img(icons::SLACK_MARK)
            .flex_none()
            .size(px(size))
            .into_any_element(),
        "github" => icon(icons::SITE_GITHUB)
            .size(px(size))
            .text_color(theme.text)
            .into_any_element(),
        other => icon(match other {
            "schedule" => icons::CALENDAR,
            "webhook" => icons::AUTOMATION_WEBHOOK,
            "security_scan" => icons::AUTOMATION_SECURITY,
            "snapshot_build" => icons::ACTION_BUILD,
            _ => icons::AUTOMATION_MANUAL,
        })
        .size(px(size))
        .text_color(color)
        .into_any_element(),
    }
}

/// `TriggerGlyph`: `size-8 rounded-lg bg-muted/55` tile with a 16px icon.
pub(super) fn trigger_glyph(theme: &Theme, kind: &str) -> gpui::Div {
    div()
        .flex_none()
        .size(px(32.0))
        .rounded(px(8.0))
        .bg(theme.ink(0.06))
        .flex()
        .items_center()
        .justify_center()
        .child(trigger_icon(theme, kind, 16.0, theme.text_muted))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Variant {
    /// The commit key: the dither face that follows the user's theme.
    Primary,
    Outline,
    Ghost,
    Destructive,
}

/// Zuse's shared action button (the Pull Requests page's Merge key) in each
/// variant: 26px tall, 13px leading glyph. Faces come from
/// [`crate::settings::widgets::action_button`], so they track the theme.
pub(super) fn btn(
    theme: &Theme,
    id: impl Into<gpui::ElementId>,
    variant: Variant,
    leading: Option<&'static str>,
    label: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    use crate::settings::widgets::{ActionTone, action_button};
    let (tone, glyph) = match variant {
        Variant::Primary => (ActionTone::Solid, gpui::white()),
        Variant::Destructive => (ActionTone::Danger, gpui::white()),
        Variant::Outline => (ActionTone::Outlined, theme.text),
        Variant::Ghost => (ActionTone::Quiet, theme.text_muted),
    };
    action_button(theme, tone)
        .id(id)
        .flex_none()
        .min_h(px(26.0))
        .px(px(10.0))
        .py_0()
        .role(gpui::Role::Button)
        .tab_index(0)
        .when_some(leading, |el, path| {
            el.child(icon(path).size(px(13.0)).flex_none().text_color(glyph))
        })
        .child(label.into())
}

/// `Button size="icon-sm" variant="ghost"`: 28px square, muted glyph.
pub(super) fn icon_btn(
    theme: &Theme,
    id: impl Into<gpui::ElementId>,
    path: &'static str,
    label: &'static str,
) -> gpui::Stateful<gpui::Div> {
    let hover = theme.ink(0.07);
    div()
        .id(id)
        .flex_none()
        .size(px(28.0))
        .rounded(px(7.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .role(gpui::Role::Button)
        .aria_label(label)
        .tab_index(0)
        .hover(move |s| s.bg(hover))
        .child(icon(path).size(px(14.0)).text_color(theme.text_muted))
}

/// The dither switch: a 32×20 pill whose "on" track is the primary key's
/// ordered-dither texture in the user's theme colour (the same ink as the
/// Create button); off it rests on the muted fill. The 14px thumb sits left
/// when off and right when on.
pub(super) fn switch(
    theme: &Theme,
    id: impl Into<SharedString>,
    on: bool,
    label: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    let id: SharedString = id.into();
    let light = theme.appearance == crate::theme::Appearance::Light;
    let ink = popover::dither_ink(theme);
    let track = div()
        .relative()
        .w(px(32.0))
        .h(px(20.0))
        .rounded_full()
        .overflow_hidden()
        .border_1()
        .when(on, |el| {
            el.border_color(ink.opacity(0.5))
                .bg(popover::dither_plate(theme, ink))
                .child(zuse_viewport::dither::fill_color(ink, 10.0))
        })
        .when(!on, |el| {
            el.border_color(theme.border).bg(theme.muted_fill())
        })
        .child(
            div()
                .absolute()
                .top(px(2.0))
                .left(px(if on { 15.0 } else { 2.0 }))
                .size(px(14.0))
                .rounded_full()
                .bg(if on || light {
                    gpui::white()
                } else {
                    theme.text
                })
                .border_1()
                .border_color(gpui::black().opacity(if light { 0.1 } else { 0.3 })),
        );
    div()
        .id(id)
        .flex_none()
        .cursor_pointer()
        .role(gpui::Role::Switch)
        .aria_label(label.into())
        .aria_toggled(if on {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .tab_index(0)
        .hover(|s| s.opacity(0.9))
        .child(track)
}

/// `Input className="h-7"` frame around a single-line `ComposerInput`.
pub(super) fn input_frame(
    theme: &Theme,
    input: &Entity<ComposerInput>,
    invalid: bool,
) -> gpui::Div {
    div()
        .h(px(28.0))
        .w_full()
        .min_w_0()
        .px(px(10.0))
        .rounded(px(7.0))
        .border_1()
        .border_color(if invalid {
            theme.danger.opacity(0.7)
        } else {
            theme.border
        })
        .bg(theme.ink(0.02))
        .flex()
        .items_center()
        .overflow_hidden()
        .text_size(xs())
        .child(
            div()
                .w_full()
                .h(px(18.0))
                .overflow_hidden()
                .child(input.clone()),
        )
}

/// Loading placeholder (`Skeleton`).
pub(super) fn skeleton(theme: &Theme, height: f32) -> gpui::Div {
    div()
        .h(px(height))
        .w_full()
        .rounded(px(8.0))
        .bg(theme.ink(0.05))
}
