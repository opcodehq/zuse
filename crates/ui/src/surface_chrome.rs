//! Shared metrics for sidebar surface toolbars and their controls.

use crate::localization::message as tr;
use crate::tooltip::TooltipExt as _;
use gpui::{Div, div, prelude::*, px};
use zuse_i18n::messages as msg;

use crate::theme::Theme;

pub(crate) const HEADER_HEIGHT: f32 = Theme::TITLEBAR_HEIGHT;
pub(crate) const CONTROL_SIZE: f32 = 24.0;
pub(crate) const CONTROL_RADIUS: f32 = 6.0;
pub(crate) const ICON_SIZE: f32 = 14.0;
pub(crate) const CONTROL_GAP: f32 = 4.0;
pub(crate) const EDGE_INSET: f32 = 8.0;

/// Shared field treatment for the file search and browser address controls.
pub(crate) fn input() -> Div {
    div()
        .h(px(CONTROL_SIZE))
        .min_w_0()
        .flex_1()
        .px(px(8.0))
        .rounded(px(CONTROL_RADIUS))
        .bg(crate::theme::ink(0.035))
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(px(11.5))
}

pub(crate) fn toolbar(theme: &Theme) -> Div {
    div()
        .h(px(HEADER_HEIGHT))
        .w_full()
        .flex_none()
        .px(px(EDGE_INSET))
        .flex()
        .items_center()
        .gap(px(CONTROL_GAP))
        .border_t_1()
        .border_b_1()
        .border_color(theme.border)
        .bg(if theme.is_glass() {
            theme.surface.opacity(0.26)
        } else {
            theme.surface
        })
}

/// A toolbar's height without its rules, for content that flows from the tabs.
pub(crate) fn flowing_header() -> Div {
    div()
        .h(px(HEADER_HEIGHT))
        .w_full()
        .flex_none()
        .flex()
        .items_center()
}

/// Neutral navigation chip shared by the right-panel strip and PR navigation.
pub(crate) fn tab_frame(
    id: impl Into<gpui::ElementId>,
    selected: bool,
    theme: &Theme,
) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .h(px(CONTROL_SIZE))
        .flex_none()
        .rounded(px(8.0))
        .flex()
        .items_center()
        .gap(px(CONTROL_GAP))
        .cursor_pointer()
        .role(gpui::Role::Button)
        .aria_selected(selected)
        .tab_index(0)
        .text_size(px(11.0))
        .text_color(if selected {
            theme.text_strong
        } else {
            theme.text_muted
        })
        .focus_visible(|style| style.border_2().border_color(theme.accent))
        // The active tab is a pill on the shared fill; no rim or shadow.
        .when(selected, |el| el.relative().bg(theme.pill_bg()))
}

/// A lit top edge over a raised control, matching its corner radius.
pub(crate) fn emboss_rim(radius: f32, theme: &Theme) -> Div {
    div()
        .absolute()
        .inset_0()
        .rounded(px(radius))
        .border_t_1()
        .border_color(theme.emboss_rim())
}

pub(crate) fn tab(
    id: impl Into<gpui::ElementId>,
    selected: bool,
    theme: &Theme,
) -> gpui::Stateful<Div> {
    let hover = theme.muted_fill().opacity(0.6);
    let hover_text = theme.text;
    tab_frame(id, selected, theme).when(!selected, |el| {
        el.hover(move |style| style.bg(hover).text_color(hover_text))
    })
}

pub(crate) fn workspace_tab(
    id: impl Into<gpui::ElementId>,
    selected: bool,
    theme: &Theme,
) -> gpui::Stateful<Div> {
    // The shared pill fill when selected; no ring or shadow. Over an opaque
    // card the selected tab's corners are carved to a squircle; otherwise
    // (and on hover) a soft radius stands in.
    let fill = theme.pill_bg();
    let hover = fill.opacity(0.6);
    let hover_text = theme.text;
    div()
        .id(id)
        .relative()
        .rounded(px(TAB_RADIUS))
        .bg(if selected { fill } else { fill.opacity(0.0) })
        .when(!selected, |tab| {
            tab.hover(move |style| style.bg(hover).text_color(hover_text))
        })
        .when(selected && !theme.is_glass(), |tab| {
            tab.child(crate::squircle::corners(
                TAB_SQUIRCLE,
                theme.panel_bg(),
                None,
            ))
        })
}

/// The selected workspace tab's plate: a crisp raised card in light mode
/// (opaque surface, hairline ring, soft drop), a quiet wash with a faint ring
/// in dark mode. One flat plate either way, so the strip reads as calm text
/// with a single lifted tab rather than a row of grey pills.
pub(crate) fn workspace_tab_selected_paint(theme: &Theme) -> (gpui::Hsla, Vec<gpui::BoxShadow>) {
    let ring = |color: gpui::Hsla| gpui::BoxShadow {
        color,
        offset: gpui::point(px(0.0), px(0.0)),
        blur_radius: px(0.0),
        spread_radius: px(1.0),
        inset: true,
    };
    if theme.appearance.is_dark() {
        (
            crate::theme::wash(0.09),
            vec![ring(crate::theme::hairline(0.07))],
        )
    } else {
        (
            theme.surface_raised,
            vec![
                ring(gpui::hsla(0.0, 0.0, 0.0, 0.08)),
                gpui::BoxShadow::new(px(0.0), px(1.0), gpui::hsla(0.0, 0.0, 0.0, 0.06))
                    .blur_radius(px(2.0)),
            ],
        )
    }
}

/// Height of a [`control_group`] capsule; its buttons are two pixels shorter
/// on each side.
pub(crate) const GROUP_HEIGHT: f32 = 28.0;
pub(crate) const GROUP_BUTTON: f32 = 24.0;

/// A grouped-control capsule: one quiet pill on the shared fill holding
/// related toolbar buttons, so a toolbar reads as a few calm
/// clusters instead of a row of loose glyphs.
pub(crate) fn control_group(theme: &Theme) -> Div {
    // The shared pill fill; no ring.
    div()
        .flex_none()
        .h(px(GROUP_HEIGHT))
        .p(px(2.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(1.0))
        .rounded_full()
        .bg(theme.pill_bg())
}

/// One icon button inside a [`control_group`]. `active` latches it on the
/// group's raised plate (a segment or toggle that is on); otherwise it is
/// bare until hovered.
pub(crate) fn group_button(
    id: impl Into<gpui::ElementId>,
    icon: &'static str,
    active: bool,
    theme: &Theme,
) -> gpui::Stateful<Div> {
    let (fill, ring) = workspace_tab_selected_paint(theme);
    let hover = theme.glass_hover();
    div()
        .id(id)
        .size(px(GROUP_BUTTON))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .cursor_pointer()
        .role(gpui::Role::Button)
        .when(active, |el| el.bg(fill).shadow(ring))
        .when(!active, |el| el.hover(move |s| s.bg(hover)))
        .child(
            crate::icons::icon(icon)
                .size(px(14.0))
                .text_color(if active {
                    theme.text
                } else {
                    theme.text_muted.opacity(0.85)
                }),
        )
}

/// A tab's corner: a soft radius, and the squircle the selected tab's corners
/// are carved to on an opaque card (equivalent depth; see `crate::squircle`).
const TAB_RADIUS: f32 = 9.0;
const TAB_SQUIRCLE: f32 = 7.0;

/// Default pane tab width, also the cap for tabs sized to their label.
pub(crate) const TAB_CHIP_WIDTH: f32 = 132.0;
pub(crate) const TAB_CHIP_HEIGHT: f32 = 30.0;
const TAB_CHIP_PADDING: f32 = 10.0;
const TAB_CHIP_ICON_SIZE: f32 = 14.0;
const TAB_CHIP_GAP: f32 = 6.0;
const TAB_CHIP_LABEL_INSET: f32 = 2.0;
const TAB_CHIP_CLOSE_SIZE: f32 = 16.0;
/// Width of the fade over tabs scrolled out of a strip.
pub(crate) const TAB_STRIP_FADE: f32 = 36.0;

/// Fit a tab to its icon and a single line of text. `with_close` adds the
/// close button's slot: a hovered (or unsaved) tab grows to show it, a
/// resting tab ends where its title does.
pub(crate) fn fitted_tab_chip_width(
    title: &str,
    font: gpui::Font,
    with_close: bool,
    window: &gpui::Window,
) -> f32 {
    let title = title.lines().next().unwrap_or_default();
    let run = gpui::TextRun {
        len: title.len(),
        font,
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let size = crate::typography::text_xs().to_pixels(window.rem_size());
    let label_width = f32::from(
        window
            .text_system()
            .layout_line(title, size, &[run], None)
            .width,
    );
    // The collapsed close slot still takes its flex gap, so both widths
    // count two gaps; only the slot itself comes and goes.
    let close = if with_close { TAB_CHIP_CLOSE_SIZE } else { 0.0 };
    let chrome_width = 2.0 * TAB_CHIP_PADDING
        + TAB_CHIP_ICON_SIZE
        + 2.0 * TAB_CHIP_GAP
        + TAB_CHIP_LABEL_INSET
        + close;
    (label_width.ceil() + chrome_width).min(TAB_CHIP_WIDTH)
}

/// One pane tab chip, as drawn in the titlebar band above a side pane.
pub(crate) struct TabChip {
    /// Element id prefix; `{id}-{ix}` is also the chip's debug selector.
    pub id: &'static str,
    /// Element id prefix of the close slot, debug selector `{close_id}-{ix}`.
    pub close_id: &'static str,
    pub ix: usize,
    pub active: bool,
    pub workspace_style: bool,
    pub title: gpui::SharedString,
    /// Shows the unsaved dot in the close slot while the tab is not hovered.
    pub dirty: bool,
    /// The leading 18px slot's content, usually [`tab_chip_icon`].
    pub leading: gpui::AnyElement,
    /// On hover the leading glyph steps aside, giving a short title (a pull
    /// request's number) its room beside the close button.
    pub leading_yields_on_hover: bool,
    /// The pointer is over this chip (tracked by the caller, since a hover
    /// style cannot change layout): with `leading_yields_on_hover` the
    /// leading slot is dropped and the close button shown.
    pub hovered: bool,
}

/// A pane tab (reference workspace-panel-tab: 24px tall, `px-1.5`, 11px
/// label): the leading icon, truncated title, and a close slot revealed on
/// hover. Dirty tabs retain the slot for their unsaved dot.
/// Callers add activation, menus, tooltips and drag behaviour.
pub(crate) fn tab_chip(
    chip: TabChip,
    theme: &Theme,
    on_close: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    cx: &gpui::App,
) -> gpui::Stateful<Div> {
    let TabChip {
        id,
        close_id,
        ix,
        active,
        workspace_style,
        title,
        dirty,
        leading,
        leading_yields_on_hover,
        hovered,
    } = chip;
    let yielded = leading_yields_on_hover && hovered;
    let group: gpui::SharedString = format!("{id}-{ix}").into();
    let selector = group.clone();
    let frame = if workspace_style {
        workspace_tab((id, ix), active, theme)
            .aria_selected(active)
            .tab_index(0)
            .text_color(if active {
                theme.text_strong
            } else {
                theme.text_muted
            })
            .focus_visible(|style| style.border_2().border_color(theme.accent))
    } else {
        tab((id, ix), active, theme)
    };
    frame
        .debug_selector(move || selector.to_string())
        .group(group.clone())
        .h(px(TAB_CHIP_HEIGHT))
        .w(px(TAB_CHIP_WIDTH))
        .flex_none()
        .px(px(TAB_CHIP_PADDING))
        .rounded(px(TAB_RADIUS))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(TAB_CHIP_GAP))
        .cursor_pointer()
        .role(gpui::Role::Button)
        // The old session-tab strip's solved carve-out: NOT `.occlude()` — a
        // BlockMouse hitbox ends the hit test, so the scroll container behind
        // the tabs never saw wheel events and an overflowing strip could not
        // be scrolled (tabs tile the whole region). ExceptScroll keeps the
        // titlebar drag-region carve-out and lets the strip scroll.
        .block_mouse_except_scroll()
        .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
            window.prevent_default()
        })
        .when(!yielded, |chip| {
            chip.child(
                div()
                    .flex_none()
                    .size(px(TAB_CHIP_ICON_SIZE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(leading),
            )
        })
        .child(
            div()
                .ml(px(TAB_CHIP_LABEL_INSET))
                // Bounded either way: a number fits the chip (its caller
                // sizes chips to the longest), while a long title elides
                // rather than pushing the close button out of the chip.
                .flex_1()
                .min_w_0()
                .truncate()
                // Hovered, a number centres in the room left of the close
                // button rather than hugging the edge.
                .when(yielded, |label| label.text_center())
                .text_size(crate::typography::text_xs())
                .when(active && workspace_style, |label| {
                    label.font_weight(gpui::FontWeight::MEDIUM)
                })
                // A number label: one size and weight whether or not the
                // chip is hovered or selected.
                .when(leading_yields_on_hover, |label| {
                    label
                        .text_size(crate::typography::text_sm())
                        .line_height(px(16.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                })
                .child(title),
        )
        .child(
            // Trailing slot: the unsaved dot normally, ✕ on tab hover — two
            // stacked layers opacity-swapped by the group hover.
            div()
                .id((close_id, ix))
                .debug_selector(move || format!("{close_id}-{ix}"))
                .flex_none()
                .when(leading_yields_on_hover, |slot| slot.ml_auto())
                .h(px(TAB_CHIP_CLOSE_SIZE))
                .w(px(if dirty || yielded {
                    TAB_CHIP_CLOSE_SIZE
                } else {
                    0.0
                }))
                .overflow_hidden()
                .group_hover(group.clone(), |s| s.w(px(TAB_CHIP_CLOSE_SIZE)))
                .rounded(px(4.0))
                .relative()
                .role(gpui::Role::Button)
                .aria_label(tr(cx, msg::commands::default_keybindings_close_tab))
                .tip("Close tab")
                .hover(|s| s.bg(theme.surface))
                // The tab owns a drag payload. Claim the close press before
                // it reaches that parent or GPUI starts a tab drag instead of
                // delivering the close click.
                .on_mouse_down(gpui::MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .on_click(move |event, window, cx| {
                    cx.stop_propagation();
                    on_close(event, window, cx);
                })
                .when(dirty, |slot| {
                    slot.child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .group_hover(group.clone(), |s| s.opacity(0.0))
                            .child(div().size(px(6.0)).rounded_full().bg(theme.text_muted)),
                    )
                })
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .opacity(if yielded { 1.0 } else { 0.0 })
                        .group_hover(group, |s| s.opacity(1.0))
                        .child(
                            crate::icons::icon(crate::icons::CLOSE)
                                .size(px(12.0))
                                .text_color(theme.text_muted),
                        ),
                ),
        )
}

/// A chip's leading glyph: 13px, the label's tone when active and a quieter
/// step below it otherwise, so inactive tabs recede to their titles.
pub(crate) fn tab_chip_icon(path: &'static str, active: bool, theme: &Theme) -> gpui::AnyElement {
    crate::icons::icon(path)
        .size(px(13.0))
        .text_color(if active {
            theme.text.opacity(0.85)
        } else {
            theme.text_muted.opacity(0.7)
        })
        .into_any_element()
}

/// Wrap a horizontally scrolling tab strip in its region, fading whichever
/// side hides tabs. Glass: a per-glyph EdgeFade scope over the chips' own
/// opacity ramps; opaque: painted gradients in the shell surface tone.
pub(crate) fn tab_strip_region(
    strip: impl IntoElement,
    scroll: &gpui::ScrollHandle,
    theme: &Theme,
) -> gpui::AnyElement {
    // Fade flags from the LAST frame's scroll state (invisible lag).
    let scrolled = -f32::from(scroll.offset().x);
    let max_scroll = f32::from(scroll.max_offset().x);
    let fade_left = scrolled > 1.0;
    let fade_right = scrolled < max_scroll - 1.0;
    let glass = theme.is_glass();
    let bar_bg = theme.surface;
    let edge = |angle: f32| {
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .w(px(TAB_STRIP_FADE))
            .bg(gpui::linear_gradient(
                angle,
                gpui::linear_color_stop(bar_bg, 0.0),
                gpui::linear_color_stop(bar_bg.opacity(0.0), 1.0),
            ))
    };
    let region = div()
        .relative()
        .min_w_0()
        .size_full()
        .flex()
        .items_center()
        .child(strip)
        .when(fade_left && !glass, |el| el.child(edge(90.0).left_0()))
        .when(fade_right && !glass, |el| el.child(edge(270.0).right_0()));
    if glass {
        crate::edge_fade::edge_faded(TAB_STRIP_FADE, false, false, region)
            .fade_left(fade_left)
            .fade_right(fade_right)
            .into_any_element()
    } else {
        region.into_any_element()
    }
}
