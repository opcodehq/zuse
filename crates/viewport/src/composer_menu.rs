//! The compact card shared by the composer's dropdown menus (Import chat and
//! the GitHub "Create from" picker), so both always look alike.
//!
//! A menu is a [`card`] holding an optional [`header`], a [`search`] field,
//! a [`divider`] and a [`list`] of [`row`]s. While the list loads it shows
//! [`skeleton_rows`]; an empty or failed list shows a [`note`].
use crate::{
    assets::icon,
    input::TextInput,
    palette,
    privacy::SensitiveText,
    settings_style as s,
    shell::{MUTED, TEXT},
};
use gpui::{prelude::*, *};

/// Every row is this tall.
const ROW_HEIGHT: f32 = 30.;
/// Padding around the rows inside the list.
const LIST_PADDING: f32 = 4.;
/// The list shows this many rows before it scrolls.
const VISIBLE_ROWS: f32 = 6.;
/// The tallest a list gets.
pub const LIST_HEIGHT: f32 = ROW_HEIGHT * VISIBLE_ROWS + LIST_PADDING * 2.;
const WIDTH: f32 = 280.;
const SKELETON_ROWS: usize = 4;
const FOCUS_RING: u32 = 0x89ca21;
const ERROR_TEXT: u32 = 0xef7878;

/// Soft fill for the active row, the selected tab and placeholder shapes.
pub fn highlight() -> Hsla {
    palette::tone(hsla(0., 0., 1., 0.06), hsla(0., 0., 0., 0.05))
}

/// The floating card. Callers add the role, key handling and children.
pub fn card(id: impl Into<ElementId>, window: &Window) -> Stateful<Div> {
    div()
        .id(id)
        .occlude()
        .w(px(WIDTH).min(window.viewport_size().width - px(16.)))
        .rounded(px(10.))
        .bg(s::frame_bg())
        .border_1()
        .border_color(s::card_border())
        .shadow_lg()
        .overflow_hidden()
        .flex()
        .flex_col()
        .text_color(palette::rgb(TEXT))
}

/// A muted title across the top of the card.
pub fn header(title: impl Into<SharedString>) -> Div {
    div()
        .px(px(12.))
        .pt(px(8.))
        .pb(px(6.))
        .text_size(px(11.))
        .line_height(px(14.85))
        .font_weight(FontWeight::MEDIUM)
        .text_color(palette::rgb(MUTED))
        .child(title.into())
}

/// A search input sized for [`search`].
pub fn search_input(placeholder: &str, window: &mut Window, cx: &mut App) -> Entity<TextInput> {
    cx.new(|cx| TextInput::new(placeholder, window, cx).with_single_line_metrics(12., 16.2))
}

/// The outlined search field; its border turns green while it has focus.
pub fn search(input: &Entity<TextInput>, window: &Window, cx: &App) -> Div {
    let focused = input.read(cx).focus_handle(cx).is_focused(window);
    div().px(px(8.)).pb(px(6.)).child(
        div()
            .h(px(28.))
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .rounded(px(7.))
            .border_1()
            .border_color(if focused {
                palette::rgb(FOCUS_RING).into()
            } else {
                s::card_border()
            })
            .bg(palette::tone(
                rgba(0x090b0980).into(),
                rgba(0xffffff80).into(),
            ))
            .child(icon("magnifer").size(px(12.)))
            .child(div().flex_1().min_w_0().child(input.clone())),
    )
}

pub fn divider() -> Div {
    div().h(px(1.)).bg(s::card_border())
}

/// The scrolling list. It grows with its rows up to [`LIST_HEIGHT`].
/// Rows must be its direct children so `scroll_to_item` can find them.
pub fn list(id: impl Into<ElementId>, scroll: &ScrollHandle) -> Stateful<Div> {
    div()
        .id(id)
        .p(px(LIST_PADDING))
        .max_h(px(LIST_HEIGHT))
        .overflow_x_hidden()
        .overflow_y_scroll()
        .track_scroll(scroll)
}

/// One compact line: an icon, a [`title`], then [`trailing`] text.
pub fn row(id: impl Into<ElementId>, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .h(px(ROW_HEIGHT))
        .px(px(8.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .gap(px(8.))
        .cursor_pointer()
        .text_size(px(12.))
        .line_height(px(16.))
        .text_color(palette::rgb(TEXT))
        .when(active, |row| row.bg(highlight()))
}

/// A row's title; it takes the free space and truncates.
pub fn title(text: impl Into<SharedString>) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .truncate()
        .child(SensitiveText::new(text))
}

/// Small muted text on the right of a row.
pub fn trailing() -> Div {
    div()
        .flex_none()
        .max_w(px(130.))
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(px(11.))
        .text_color(palette::rgb(MUTED))
}

/// Placeholder rows shaped like real ones. They pulse one after another down
/// the list while it loads.
pub fn skeleton_rows(id: &'static str) -> impl Iterator<Item = AnyElement> {
    const TITLE_WIDTHS: [f32; SKELETON_ROWS] = [0.78, 0.56, 0.68, 0.5];
    TITLE_WIDTHS
        .into_iter()
        .enumerate()
        .map(move |(index, width)| {
            div()
                .h(px(ROW_HEIGHT))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .size(px(14.))
                        .flex_none()
                        .rounded_full()
                        .bg(highlight()),
                )
                .child(div().flex_1().child(bar(relative(width), 8.)))
                .child(bar(px(24.), 6.))
                .with_animation(
                    (id, index),
                    Animation::new(std::time::Duration::from_millis(1400)).repeat(),
                    move |row, progress| {
                        let phase = (progress + index as f32 * 0.12).fract();
                        let wave = 0.5 - 0.5 * (phase * std::f32::consts::TAU).cos();
                        row.opacity(0.45 + 0.55 * wave)
                    },
                )
                .into_any_element()
        })
}

fn bar(width: impl Into<Length>, height: f32) -> Div {
    div()
        .w(width.into())
        .h(px(height))
        .flex_none()
        .rounded_full()
        .bg(highlight())
}

/// A small muted icon over one muted line, for an empty or failed list.
pub fn note(glyph: &str, text: impl Into<SharedString>) -> Div {
    div()
        .px(px(12.))
        .py(px(18.))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(8.))
        .text_size(px(12.))
        .line_height(px(16.))
        .text_color(palette::rgb(MUTED))
        .child(icon(glyph).size(px(18.)).opacity(0.7))
        .child(SensitiveText::new(text))
}

/// A small text button to put under a failed [`note`].
pub fn retry(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_index(0)
        .px(px(8.))
        .py(px(2.))
        .rounded(px(6.))
        .text_color(palette::rgb(TEXT))
        .cursor_pointer()
        .hover(|button| button.bg(highlight()))
        .child(label)
}

/// A red line under the list, for an error while rows are still showing.
pub fn error(text: impl Into<SharedString>) -> Div {
    div()
        .px(px(12.))
        .pb(px(8.))
        .text_size(px(11.))
        .line_height(px(14.85))
        .text_color(palette::rgb(ERROR_TEXT))
        .child(SensitiveText::new(text))
}
