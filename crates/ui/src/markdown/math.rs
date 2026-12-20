//! Native GPUI 2D renderer for LaTeX display math blocks (`$$...$$` / `\[...\]`).

use gpui::{AnyElement, FontStyle, FontWeight, SharedString, div, font, prelude::*, px};
use zuse_markdown::math::{AccentKind, MathNode, MathStyle, MatrixAlign, SpaceKind, parse_latex};

use crate::theme::Theme;

/// Base font size for display math blocks (slightly larger than 14px body prose).
pub const MATH_DISPLAY_SIZE: f32 = 16.0;
const MIN_SCRIPT_SIZE: f32 = 10.0;

/// Render a standalone display math block (`$$...$$` or `\[...\]`).
pub fn render_math_block(latex: &str, theme: &Theme) -> AnyElement {
    let ast = parse_latex(latex);
    div()
        .w_full()
        .rounded(px(6.0))
        .bg(theme.text.opacity(0.03))
        .px(px(14.0))
        .py(px(10.0))
        .flex()
        .justify_center()
        .items_center()
        .overflow_hidden()
        .child(render_node(&ast, MATH_DISPLAY_SIZE, theme))
        .into_any_element()
}

fn render_node(node: &MathNode, size: f32, theme: &Theme) -> AnyElement {
    match node {
        MathNode::Text {
            text,
            style,
            is_operator,
        } => {
            if text.is_empty() {
                return div().into_any_element();
            }
            let mut f = if *style == MathStyle::Mono {
                font(theme.font_mono.clone())
            } else {
                font(theme.font_sans.clone())
            };
            f.weight = match style {
                MathStyle::Bold | MathStyle::BoldItalic => FontWeight::SEMIBOLD,
                _ => FontWeight::NORMAL,
            };
            f.style = match style {
                MathStyle::Italic | MathStyle::BoldItalic => FontStyle::Italic,
                _ => FontStyle::Normal,
            };
            let el = div()
                .font(f)
                .text_size(px(size))
                .line_height(px(size * 1.25))
                .text_color(theme.text)
                .whitespace_nowrap()
                .child(SharedString::from(text.clone()));
            if *is_operator {
                el.mx(px((size * 0.22).max(2.0))).into_any_element()
            } else {
                el.into_any_element()
            }
        }
        MathNode::Row(items) => div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .children(items.iter().map(|item| render_node(item, size, theme)))
            .into_any_element(),
        MathNode::Frac { num, den, bar } => {
            let sub_size = (size * 0.84).max(MIN_SCRIPT_SIZE);
            let mut col = div().flex().flex_col().items_center().mx(px(3.0)).child(
                div()
                    .px(px(3.0))
                    .pb(px(1.5))
                    .child(render_node(num, sub_size, theme)),
            );
            if *bar {
                col = col.child(div().w_full().h(px(1.0)).bg(theme.text.opacity(0.8)));
            }
            col.child(
                div()
                    .px(px(3.0))
                    .pt(px(1.5))
                    .child(render_node(den, sub_size, theme)),
            )
            .into_any_element()
        }
        MathNode::Sqrt { index, body } => {
            let mut row = div().flex().flex_row().items_end().mx(px(1.5));
            if let Some(idx) = index {
                let idx_size = (size * 0.62).max(MIN_SCRIPT_SIZE);
                row = row.child(
                    div()
                        .mb(px(size * 0.45))
                        .mr(px(-2.0))
                        .child(render_node(idx, idx_size, theme)),
                );
            }
            row.child(
                div()
                    .font(font(theme.font_sans.clone()))
                    .text_size(px(size * 1.12))
                    .line_height(px(size * 1.15))
                    .text_color(theme.text)
                    .child("√"),
            )
            .child(
                div()
                    .border_t_1()
                    .border_color(theme.text.opacity(0.8))
                    .pt(px(1.0))
                    .px(px(2.5))
                    .child(render_node(body, size, theme)),
            )
            .into_any_element()
        }
        MathNode::Scripts {
            base,
            sub,
            sup,
            limits,
        } => {
            let script_size = (size * 0.68).max(MIN_SCRIPT_SIZE);
            if *limits {
                let is_symbol_op = matches!(
                    base.as_ref(),
                    MathNode::Text { text, .. } if text.chars().count() == 1
                );
                let base_size = if is_symbol_op { size * 1.45 } else { size };
                let mut col = div().flex().flex_col().items_center().mx(px(3.0));
                if let Some(sup) = sup {
                    col = col.child(
                        div()
                            .mb(px(-1.0))
                            .child(render_node(sup, script_size, theme)),
                    );
                }
                col = col.child(render_node(base, base_size, theme));
                if let Some(sub) = sub {
                    col = col.child(
                        div()
                            .mt(px(-1.0))
                            .child(render_node(sub, script_size, theme)),
                    );
                }
                col.into_any_element()
            } else {
                let mut row = div().flex().flex_row().items_center();
                row = row.child(render_node(base, size, theme));
                match (sup, sub) {
                    (Some(sup), Some(sub)) => {
                        row = row.child(
                            div()
                                .flex()
                                .flex_col()
                                .justify_between()
                                .ml(px(1.0))
                                .child(render_node(sup, script_size, theme))
                                .child(render_node(sub, script_size, theme)),
                        );
                    }
                    (Some(sup), None) => {
                        row = row.child(div().ml(px(0.5)).mb(px(size * 0.42)).child(render_node(
                            sup,
                            script_size,
                            theme,
                        )));
                    }
                    (None, Some(sub)) => {
                        row = row.child(div().ml(px(0.5)).mt(px(size * 0.36)).child(render_node(
                            sub,
                            script_size,
                            theme,
                        )));
                    }
                    (None, None) => {}
                }
                row.into_any_element()
            }
        }
        MathNode::Delimited { left, right, body } => {
            let tall = contains_tall_node(body);
            let delim_size = if tall { size * 1.45 } else { size };
            let mut row = div().flex().flex_row().items_center();
            if !left.is_empty() {
                row = row.child(render_delim(left, delim_size, theme));
            }
            row = row.child(render_node(body, size, theme));
            if !right.is_empty() {
                row = row.child(render_delim(right, delim_size, theme));
            }
            row.into_any_element()
        }
        MathNode::Accent { kind, body } => match kind {
            AccentKind::Overline => div()
                .border_t_1()
                .border_color(theme.text.opacity(0.85))
                .pt(px(1.0))
                .child(render_node(body, size, theme))
                .into_any_element(),
            AccentKind::Underline => div()
                .border_b_1()
                .border_color(theme.text.opacity(0.85))
                .pb(px(1.0))
                .child(render_node(body, size, theme))
                .into_any_element(),
            _ => {
                let mark = match kind {
                    AccentKind::Hat => "^",
                    AccentKind::Bar => "¯",
                    AccentKind::Tilde => "~",
                    AccentKind::Vec => "→",
                    AccentKind::Dot => "·",
                    AccentKind::Ddot => "··",
                    AccentKind::Overline | AccentKind::Underline => "",
                };
                let mark_size = (size * 0.65).max(9.0);
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        div()
                            .font(font(theme.font_sans.clone()))
                            .text_size(px(mark_size))
                            .line_height(px(mark_size * 0.85))
                            .mb(px(-2.0))
                            .text_color(theme.text)
                            .child(mark),
                    )
                    .child(render_node(body, size, theme))
                    .into_any_element()
            }
        },
        MathNode::Matrix {
            left,
            right,
            rows,
            align,
        } => {
            let row_count = rows.len().max(1);
            let delim_size = size * (1.0 + 0.55 * (row_count - 1).min(3) as f32);
            let grid = div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .children(rows.iter().map(|row| {
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(if *align == MatrixAlign::Aligned {
                            6.0
                        } else {
                            12.0
                        }))
                        .children(row.iter().enumerate().map(|(col_ix, cell)| {
                            let mut cell_div = div().flex().items_center();
                            cell_div = match align {
                                MatrixAlign::Center => cell_div.justify_center(),
                                MatrixAlign::Left => cell_div.justify_start(),
                                MatrixAlign::Aligned => {
                                    if col_ix % 2 == 0 {
                                        cell_div.justify_end()
                                    } else {
                                        cell_div.justify_start()
                                    }
                                }
                            };
                            cell_div.child(render_node(cell, size, theme))
                        }))
                }));

            let mut outer = div().flex().flex_row().items_center().gap(px(3.0));
            if !left.is_empty() {
                outer = outer.child(render_delim(left, delim_size, theme));
            }
            outer = outer.child(grid);
            if !right.is_empty() {
                outer = outer.child(render_delim(right, delim_size, theme));
            }
            outer.into_any_element()
        }
        MathNode::Space(kind) => {
            let w = match kind {
                SpaceKind::Thin => size * 0.2,
                SpaceKind::Medium => size * 0.35,
                SpaceKind::Quad => size * 0.9,
                SpaceKind::QQuad => size * 1.8,
            };
            div().w(px(w)).into_any_element()
        }
    }
}

fn render_delim(delim: &str, size: f32, theme: &Theme) -> AnyElement {
    div()
        .font(font(theme.font_sans.clone()))
        .text_size(px(size))
        .line_height(px(size * 1.05))
        .text_color(theme.text.opacity(0.85))
        .whitespace_nowrap()
        .child(SharedString::from(delim.to_owned()))
        .into_any_element()
}

fn contains_tall_node(node: &MathNode) -> bool {
    match node {
        MathNode::Frac { .. } | MathNode::Matrix { .. } => true,
        MathNode::Scripts { limits: true, .. } => true,
        MathNode::Row(items) => items.iter().any(contains_tall_node),
        MathNode::Delimited { body, .. } | MathNode::Sqrt { body, .. } => contains_tall_node(body),
        _ => false,
    }
}
