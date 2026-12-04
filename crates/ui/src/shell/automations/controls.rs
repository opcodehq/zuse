//! Native equivalents of the automations PR's shared controls: the right
//! side Sheet, `AutomationSection`/`Row`/`Field`/`Notice`, `TriggerIcon` and
//! the 28px buttons. Sizes follow the PR's Tailwind classes (`text-xs` = 12px,
//! `text-[11px]`, `h-7` = 28px, `size-8` glyph tiles).
use super::*;

/// `w-[min(560px,100vw)]`; history uses 480.
pub(super) const SHEET_WIDTH: f32 = 560.0;
pub(super) const HISTORY_WIDTH: f32 = 480.0;

pub(super) fn xs() -> Pixels {
    px(12.0)
}
pub(super) fn xxs() -> Pixels {
    px(11.0)
}

/// The fixed right-edge Sheet: scrim (`bg-black/24`), panel with a left
/// hairline, header/body/footer supplied by the caller. Clicking the scrim
/// calls `on_dismiss`.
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
    let width = px(width.min(f32::from(viewport.width)));
    div()
        .id(id)
        .absolute()
        .inset_0()
        .size_full()
        .occlude()
        .child(
            div()
                .absolute()
                .inset_0()
                .bg(gpui::black().opacity(0.24))
                .on_mouse_down(gpui::MouseButton::Left, on_dismiss),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .right_0()
                .w(width)
                .flex()
                .flex_col()
                .bg(popover::surface_bg(theme))
                .border_l_1()
                .border_color(theme.border)
                .shadow_lg()
                .text_color(theme.text)
                .text_size(xs())
                .occlude()
                .child(header)
                .child(body)
                .children(footer),
        )
        .into_any_element()
}

/// `SheetHeader`: `flex items-center gap-3 px-5 pt-4 pb-3`.
pub(super) fn sheet_header() -> gpui::Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(12.0))
        .px(px(20.0))
        .pt(px(16.0))
        .pb(px(12.0))
}

/// `SheetTitle`: `font-semibold text-sm`.
pub(super) fn sheet_title(theme: &Theme, title: impl Into<SharedString>) -> gpui::Div {
    div()
        .min_w_0()
        .truncate()
        .text_size(px(14.0))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.text_strong)
        .child(title.into())
}

/// `SheetBody`: scrolling `px-5 pb-6`.
pub(super) fn sheet_body(
    id: &'static str,
    scroll: &gpui::ScrollHandle,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .px(px(20.0))
        .pb(px(24.0))
}

/// `SheetFooter`: `flex items-center gap-2 border-t px-5 py-3`.
pub(super) fn sheet_footer(theme: &Theme) -> gpui::Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.0))
        .border_t_1()
        .border_color(theme.border.opacity(0.6))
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
    /// Solid foreground fill (the PR's default `Button`).
    Primary,
    Outline,
    Ghost,
    Destructive,
}

/// The PR's `Button className="h-7"` in each variant: 28px, 12px medium
/// text, optional leading icon.
pub(super) fn btn(
    theme: &Theme,
    id: impl Into<gpui::ElementId>,
    variant: Variant,
    leading: Option<&'static str>,
    label: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    let hover = theme.ink(0.07);
    let (bg, fg, border) = match variant {
        Variant::Primary => (theme.text, theme.on_solid, None),
        Variant::Outline => (theme.ink(0.0), theme.text, Some(theme.border)),
        Variant::Ghost => (theme.ink(0.0), theme.text, None),
        Variant::Destructive => (theme.danger_strong, gpui::white(), None),
    };
    div()
        .id(id)
        .flex_none()
        .h(px(28.0))
        .px(px(10.0))
        .rounded(px(7.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(xs())
        .font_weight(gpui::FontWeight::MEDIUM)
        .bg(bg)
        .text_color(fg)
        .cursor_pointer()
        .role(gpui::Role::Button)
        .tab_index(0)
        .when_some(border, |el, border| el.border_1().border_color(border))
        .map(|el| match variant {
            Variant::Primary | Variant::Destructive => el.hover(|s| s.opacity(0.9)),
            _ => el.hover(move |s| s.bg(hover)),
        })
        .when_some(leading, |el, path| {
            el.child(icon(path).size(px(14.0)).text_color(fg))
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

/// The send key's dither ink (`rgb(151 183 76)`), shared by the switch.
const DITHER_RGB: [u8; 3] = [151, 183, 76];

/// The dither switch: a 32×20 pill whose "on" track is the send key's olive
/// ordered-dither texture; off it rests on the muted fill. The 14px thumb
/// sits left when off and right when on.
pub(super) fn switch(
    theme: &Theme,
    id: impl Into<SharedString>,
    on: bool,
    label: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    let id: SharedString = id.into();
    let light = theme.appearance == crate::theme::Appearance::Light;
    let track = div()
        .relative()
        .w(px(32.0))
        .h(px(20.0))
        .rounded_full()
        .overflow_hidden()
        .border_1()
        .when(on, |el| {
            el.border_color(theme.accent.opacity(0.45))
                // A light card gets the send key's deep olive base so the
                // texture and thumb keep their contrast.
                .when(light, |el| el.bg(gpui::hsla(80.0 / 360.0, 0.28, 0.2, 1.0)))
                .child(zuse_viewport::dither::fill(DITHER_RGB, 10.0))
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
                .bg(if on {
                    gpui::white()
                } else if light {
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
