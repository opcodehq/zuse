//! Loading placeholders shaped like the content they stand in for, so the
//! board and detail keep their layout while GitHub answers. Bars pulse on the
//! shared loader clock (static under reduced motion).
use crate::localization::message as tr;
use crate::{settings::widgets, theme::Theme};
use gpui::{AnyElement, App, EntityId, div, prelude::*, px, relative};
use zuse_i18n::messages as msg;
use zuse_viewport::privacy::SensitiveText;

/// One pulsing placeholder bar; `index` staggers its phase down a column.
pub(crate) fn bar(
    width: impl Into<gpui::Length>,
    height: f32,
    index: usize,
    view: EntityId,
    theme: &Theme,
    cx: &mut App,
) -> gpui::Div {
    let delta = crate::motion::pulse_delta_slow(&crate::motion::ZUSE_PULSE, view, cx);
    let phase = crate::motion::staggered_phase(delta, index, 0.08);
    div()
        .w(width.into())
        // A fixed-width bar never overflows a narrow pane.
        .max_w_full()
        .h(px(height))
        .flex_none()
        .rounded(px(height / 2.0))
        .bg(theme.ink(0.07))
        .opacity(0.45 + 0.4 * crate::motion::pulse_wave(phase))
}

/// Deterministic width ladder so rows read as varied text, not slabs.
const WIDTHS: [f32; 6] = [0.62, 0.48, 0.71, 0.55, 0.39, 0.66];

/// The board's grouped list: a group label over a card of PR rows.
pub(crate) fn board(
    layout: crate::pull_requests::PullRequestTableLayout,
    view: EntityId,
    theme: &Theme,
    cx: &mut App,
) -> AnyElement {
    let rows = (0..6)
        .map(|index| {
            // Mirrors the row: title and age, then the meta line and diff,
            // beside the star.
            crate::pull_requests::table_row_shell(layout, index == 0, index == 5, theme)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .h(px(20.0))
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(bar(px(16.0), 16.0, index, view, theme, cx))
                                .child(div().flex_1().min_w_0().child(bar(
                                    relative(WIDTHS[index]),
                                    12.0,
                                    index,
                                    view,
                                    theme,
                                    cx,
                                )))
                                .child(bar(px(20.0), 10.0, index, view, theme, cx)),
                        )
                        .child(
                            div()
                                .h(px(18.0))
                                .pl(px(24.0))
                                .flex()
                                .items_center()
                                .gap(px(Theme::SPACE_SM))
                                .child(bar(px(16.0), 16.0, index, view, theme, cx))
                                .child(div().flex_1().min_w_0().child(bar(
                                    relative(0.65),
                                    10.0,
                                    index,
                                    view,
                                    theme,
                                    cx,
                                )))
                                .child(bar(px(56.0), 10.0, index, view, theme, cx)),
                        ),
                )
                .child(
                    div()
                        .size(px(28.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(bar(px(14.0), 14.0, index, view, theme, cx)),
                )
                .into_any_element()
        })
        .collect::<Vec<_>>();
    div()
        .id("pull-requests-skeleton")
        .debug_selector(|| "pull-requests-skeleton".into())
        .role(gpui::Role::ProgressIndicator)
        .aria_label(tr(cx, msg::native::loading_pull_requests))
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(div().min_h(px(24.0)).flex().items_center().child(bar(
            px(120.0),
            10.0,
            0,
            view,
            theme,
            cx,
        )))
        .child(
            div()
                .w_full()
                .rounded(px(12.0))
                .overflow_hidden()
                .bg(widgets::block_fill(theme))
                .flex()
                .flex_col()
                .children(rows),
        )
        .into_any_element()
}

pub(crate) fn timeline(view: EntityId, theme: &Theme, cx: &mut App) -> AnyElement {
    let mut card = div()
        .rounded(px(12.0))
        .overflow_hidden()
        .bg(widgets::block_fill(theme))
        .flex()
        .flex_col();
    for index in 0..3 {
        card = card.child(
            widgets::card_row(theme, index == 0)
                .px(px(12.0))
                .py(px(10.0))
                .flex_nowrap()
                .items_start()
                .gap(px(8.0))
                .child(bar(px(16.0), 16.0, index, view, theme, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(bar(relative(WIDTHS[index]), 12.0, index, view, theme, cx))
                        .child(bar(relative(0.48), 10.0, index, view, theme, cx)),
                )
                .child(bar(px(52.0), 10.0, index, view, theme, cx)),
        );
    }
    div()
        .id("pr-timeline-skeleton")
        .debug_selector(|| "pr-timeline-skeleton".into())
        .role(gpui::Role::ProgressIndicator)
        .aria_label("Loading commits")
        .mt(px(24.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .px(px(8.0))
                .child(bar(px(90.0), 12.0, 0, view, theme, cx)),
        )
        .child(
            div()
                .px(px(8.0))
                .child(bar(px(80.0), 10.0, 1, view, theme, cx)),
        )
        .child(card)
        .into_any_element()
}

pub(crate) fn activity(view: EntityId, theme: &Theme, cx: &mut App) -> AnyElement {
    let mut content = div()
        .id("pr-activity-skeleton")
        .debug_selector(|| "pr-activity-skeleton".into())
        .role(gpui::Role::ProgressIndicator)
        .aria_label("Loading activity")
        .mt(px(24.0))
        .px(px(8.0))
        .flex()
        .flex_col()
        .gap(px(16.0));
    for index in 0..3 {
        content = content.child(
            div()
                .min_w_0()
                .flex()
                .items_start()
                .gap(px(10.0))
                .child(bar(px(24.0), 24.0, index, view, theme, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(theme.border)
                        .p(px(12.0))
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(bar(relative(0.45), 10.0, index, view, theme, cx))
                        .child(bar(relative(0.85), 10.0, index, view, theme, cx))
                        .child(bar(relative(0.6), 10.0, index, view, theme, cx)),
                ),
        );
    }
    content.into_any_element()
}

/// The Summary's card stack below a real header.
/// The Summary's property rows and description lines.
/// The Summary while it loads, in the loaded page's shape: the state chip and
/// reference, the title (the board's when known), the byline, the status
/// card's four rows, then the description's opening lines.
pub(crate) fn summary(
    title: Option<String>,
    view: EntityId,
    theme: &Theme,
    cx: &mut App,
) -> AnyElement {
    let chip_row = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .w(px(60.0))
                .h(px(22.0))
                .rounded(px(5.0))
                .bg(theme.ink(0.06)),
        )
        .child(bar(px(84.0), 10.0, 0, view, theme, cx));
    let title = match title.filter(|title| !title.is_empty()) {
        Some(title) => div()
            .min_w_0()
            .text_size(crate::typography::ui_rems(20.0))
            .line_height(crate::typography::ui_rems(28.0))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text_strong)
            .child(SensitiveText::new(title))
            .into_any_element(),
        None => div()
            .h(px(28.0))
            .flex()
            .items_center()
            .child(bar(relative(0.6), 18.0, 1, view, theme, cx))
            .into_any_element(),
    };
    let byline = div()
        .h(px(22.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(bar(px(20.0), 20.0, 2, view, theme, cx))
        .child(bar(px(96.0), 10.0, 2, view, theme, cx))
        .child(bar(px(56.0), 10.0, 2, view, theme, cx))
        .child(bar(px(150.0), 10.0, 2, view, theme, cx));
    let widths = [96.0, 112.0, 120.0, 104.0];
    let mut card = crate::card::card_base(theme)
        .bg(crate::pull_request_detail::status_card_fill(theme))
        .mt(px(20.0))
        .mx(px(8.0))
        .py(px(2.0));
    for (index, width) in widths.into_iter().enumerate() {
        if index > 0 {
            card = card.child(crate::card::card_divider(14.0, theme));
        }
        card = card.child(
            div()
                .h(px(38.0))
                .px(px(14.0))
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(bar(px(14.0), 14.0, index + 3, view, theme, cx))
                .child(bar(px(width), 10.0, index + 3, view, theme, cx)),
        );
    }
    let card = card.children(crate::card::card_corners(theme));
    let lines = (0..4)
        .map(|index| {
            bar(
                relative(if index == 3 {
                    0.4
                } else {
                    WIDTHS[index] + 0.25
                }),
                10.0,
                index + 7,
                view,
                theme,
                cx,
            )
            .into_any_element()
        })
        .collect::<Vec<_>>();
    div()
        .id("pr-detail-skeleton")
        .debug_selector(|| "pr-detail-skeleton".into())
        .role(gpui::Role::ProgressIndicator)
        .aria_label(tr(cx, msg::chat::environment_summary_loading_pull_request))
        .flex()
        .flex_col()
        .child(
            div()
                .px(px(8.0))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(chip_row)
                .child(title)
                .child(byline),
        )
        .child(card)
        .child(
            div()
                .mt(px(24.0))
                .px(px(8.0))
                .flex()
                .flex_col()
                .gap(px(12.0))
                .children(lines),
        )
        .into_any_element()
}

/// Diff lines inside the stream card, under a file header.
pub(crate) fn diff(split: bool, view: EntityId, theme: &Theme, cx: &mut App) -> AnyElement {
    let header = div()
        .h(px(crate::changes::FILE_HEADER_HEIGHT))
        .flex_none()
        .px(px(Theme::SPACE_MD))
        .flex()
        .items_center()
        .gap(px(8.0))
        .bg(theme.ink(0.025))
        .child(bar(px(13.0), 13.0, 0, view, theme, cx))
        .child(bar(px(14.0), 14.0, 0, view, theme, cx))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(bar(relative(0.55), 10.0, 0, view, theme, cx)),
        )
        .child(bar(px(64.0), 10.0, 0, view, theme, cx))
        .child(bar(px(24.0), 24.0, 0, view, theme, cx));
    let cell = |index: usize, cx: &mut App| {
        let gutter = |cx: &mut App| {
            div()
                .w(px(crate::changes::GUTTER_WIDTH))
                .flex_none()
                .pr(px(8.0))
                .flex()
                .justify_end()
                .child(bar(px(12.0), 8.0, index, view, theme, cx))
        };
        div()
            .h(px(crate::changes::diff_line_height(theme)))
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .overflow_hidden()
            .child(div().w(px(crate::changes::ACCENT_BAR_WIDTH)).flex_none())
            .child(gutter(cx))
            .when(!split, |el| el.child(gutter(cx)))
            .child(
                div()
                    .w(px(if split {
                        crate::changes::SPLIT_MARKER_WIDTH
                    } else {
                        crate::changes::MARKER_WIDTH
                    }))
                    .flex_none(),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pl(px(if split {
                        crate::changes::SPLIT_CODE_PADDING_LEFT
                    } else {
                        crate::changes::UNIFIED_CODE_PADDING_LEFT
                    }))
                    .child(bar(
                        relative(WIDTHS[index % WIDTHS.len()]),
                        8.0,
                        index,
                        view,
                        theme,
                        cx,
                    )),
            )
    };
    let lines = (0..14)
        .map(|index| {
            div()
                .h(px(crate::changes::diff_line_height(theme)))
                .flex_none()
                .flex()
                .child(cell(index, cx))
                .when(split, |row| {
                    row.child(
                        div()
                            .w(px(crate::changes::SPLIT_DIVIDER_WIDTH))
                            .self_stretch()
                            .flex_none()
                            .bg(theme.border),
                    )
                    .child(cell(index, cx))
                })
                .into_any_element()
        })
        .collect::<Vec<_>>();
    div()
        .id("pr-code-skeleton")
        .debug_selector(|| "pr-code-skeleton".into())
        .role(gpui::Role::ProgressIndicator)
        .aria_label(tr(cx, msg::native::loading_diff))
        .size_full()
        .flex()
        .flex_col()
        .child(header)
        .child(
            div()
                .h(px(crate::changes::HUNK_HEADER_HEIGHT))
                .flex_none()
                .px(px(Theme::SPACE_MD))
                .flex()
                .items_center()
                .child(bar(px(180.0), 10.0, 0, view, theme, cx)),
        )
        .child(div().flex().flex_col().children(lines))
        .into_any_element()
}

/// Rows of the changed-file tree.
pub(crate) fn tree(view: EntityId, theme: &Theme, cx: &mut App) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(1.0))
        .children((0..12).map(|index| {
            let nested = index % 4 != 0;
            div()
                .h(px(28.0))
                .flex_none()
                .pl(px(if nested { 22.0 } else { 8.0 }))
                .pr(px(8.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(bar(px(14.0), 14.0, index, view, theme, cx))
                .child(bar(
                    relative(WIDTHS[index % WIDTHS.len()] * 0.7),
                    10.0,
                    index,
                    view,
                    theme,
                    cx,
                ))
        }))
        .into_any_element()
}
