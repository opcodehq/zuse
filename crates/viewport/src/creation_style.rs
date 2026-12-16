//! Shared compact controls for selecting where a new chat runs.
use crate::{
    assets::icon,
    palette, settings_style as s,
    shell::{BORDER, MUTED, TEXT},
};
use gpui::{prelude::*, *};
pub fn chip(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    glyph: &str,
) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_index(0)
        .border_1()
        .border_color(transparent_black())
        .h(px(28.))
        .min_w_0()
        .max_w(px(224.))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.))
        .px(px(10.))
        .rounded_full()
        .text_size(px(11.))
        .line_height(px(14.85))
        .font_weight(FontWeight::NORMAL)
        .text_color(palette::rgb(TEXT))
        .cursor_pointer()
        .hover(|v| v.bg(s::frame_bg()))
        .focus_visible(|v| {
            v.bg(s::frame_bg())
                .border_1()
                .border_color(palette::rgb(0x89ca21))
        })
        .on_key_down(|e: &KeyDownEvent, _, cx| {
            if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                cx.stop_propagation()
            }
        })
        .child(icon(glyph).size(px(if glyph == "cloud" { 16. } else { 14. })))
        .child(div().min_w_0().truncate().child(label))
        .child(icon("alt-arrow-down").size(px(12.)).opacity(0.6))
}
pub fn selection(selected: bool) -> Div {
    div()
        .size(px(14.))
        .flex_none()
        .rounded_full()
        .border_1()
        .border_color(if selected {
            palette::rgb(0x89ca21).opacity(0.7)
        } else {
            palette::rgb(TEXT).opacity(0.2)
        })
        .bg(if selected {
            Hsla::from(palette::rgb(0x89ca21)).opacity(0.1)
        } else {
            s::card_bg().opacity(0.6)
        })
        .flex()
        .items_center()
        .justify_center()
        .when(selected, |v| {
            v.child(div().size(px(6.)).rounded_full().bg(palette::rgb(0x89ca21)))
        })
}
pub fn option(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    glyph: &str,
    selected: bool,
) -> Stateful<Div> {
    option_with_colors(
        id,
        label,
        glyph,
        selected,
        palette::rgb(TEXT).into(),
        s::frame_bg().opacity(0.6),
        s::frame_bg(),
    )
}

pub fn option_with_colors(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    glyph: &str,
    selected: bool,
    text: Hsla,
    hover: Hsla,
    focus: Hsla,
) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .role(Role::RadioButton)
        .aria_label(label.clone())
        .aria_selected(selected)
        .tab_index(0)
        .h(px(28.))
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(8.))
        .rounded(px(7.))
        .text_size(px(12.))
        .line_height(px(20.))
        .text_color(text)
        .when(selected, |v| v.bg(s::frame_bg().opacity(0.4)))
        .cursor_pointer()
        .hover(|v| v.bg(hover))
        .focus_visible(|v| v.bg(focus))
        .on_key_down(|e: &KeyDownEvent, _, cx| {
            if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                cx.stop_propagation()
            }
        })
        // An empty glyph keeps the icon slot so labels stay aligned with
        // the iconed rows around it.
        .map(|v| {
            if glyph.is_empty() {
                v.child(div().size(px(14.)).flex_none())
            } else {
                v.child(
                    icon(glyph)
                        .size(px(if glyph == "cloud" { 16. } else { 14. }))
                        .flex_none()
                        .opacity(0.8),
                )
            }
        })
        .child(div().flex_1().min_w_0().truncate().child(label))
}
pub fn menu(width: f32) -> Div {
    div()
        .w(px(width))
        .max_h(px(400.))
        .p(px(7.))
        .rounded(px(10.))
        .border_1()
        .border_color(palette::rgb(BORDER))
        .bg(palette::tone(hsla(132. / 360., 0.05, 0.105, 1.), white()))
        .shadow_lg()
        .flex()
        .flex_col()
        .text_color(palette::rgb(TEXT))
}
pub fn separator() -> Div {
    div().h(px(1.)).my(px(4.)).bg(palette::rgb(BORDER))
}
pub fn meta(label: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .text_size(px(10.))
        .line_height(px(13.5))
        .text_color(palette::rgb(MUTED))
        .child(label.into())
}

pub fn workspace_heading() -> Div {
    meta("WORKSPACE")
        .px(px(8.))
        .pt(px(6.))
        .pb(px(4.))
        .font_weight(FontWeight::MEDIUM)
}

pub fn workspace_option(
    id: impl Into<ElementId>,
    worktree: bool,
    selected: bool,
    active: bool,
) -> Stateful<Div> {
    let (title, description, glyph) = if worktree {
        ("Worktree", "Fresh isolated branch", "git-branch")
    } else {
        ("Local", "Use the main checkout", "folder")
    };
    div()
        .id(id)
        .role(Role::RadioButton)
        .aria_label(title)
        .aria_selected(selected)
        .tab_index(0)
        .min_h(px(28.))
        .px(px(8.))
        .py(px(4.))
        .rounded(px(7.))
        .flex()
        .items_center()
        .gap(px(8.))
        .text_color(palette::rgb(TEXT))
        .when(active, |v| v.bg(s::frame_bg()))
        .hover(|v| v.bg(s::frame_bg()))
        .focus_visible(|v| v.bg(s::frame_bg()))
        .child(icon(glyph).size(px(14.)).flex_none())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(title),
                )
                .child(meta(description).line_height(px(100. / 7.)).truncate()),
        )
        .child(selection(selected))
}

pub fn workspace_popup() -> Div {
    menu(224.).p(px(8.)).border_0().rounded(px(10.))
}

// The card both composer menus (import chat, create-from source picker) use.

/// Every menu row is this tall so keyboard scrolling stays predictable.
pub const MENU_ROW_HEIGHT: f32 = 30.;
/// Six rows show before a menu list scrolls.
pub const MENU_LIST_HEIGHT: f32 = MENU_ROW_HEIGHT * 6.;
const MENU_WIDTH: f32 = 280.;

/// Soft fill for the active row and the selected tab.
pub fn menu_highlight() -> Hsla {
    crate::skeleton::fill()
}

/// The floating card itself.
pub fn menu_card(id: impl Into<ElementId>, window: &Window) -> Stateful<Div> {
    div()
        .id(id)
        .occlude()
        .w(px(MENU_WIDTH).min(window.viewport_size().width - px(16.)))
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

/// Muted title across the top.
pub fn menu_header(title: impl Into<SharedString>) -> Div {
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

/// The outlined search field under the header.
pub fn menu_search(input: impl IntoElement, focused: bool) -> Div {
    div().px(px(8.)).pb(px(6.)).child(
        div()
            .h(px(28.))
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .rounded(px(7.))
            .border_1()
            .border_color(s::card_border())
            .when(focused, |view| view.border_color(palette::rgb(0x89ca21)))
            .bg(palette::tone(
                rgba(0x090b0980).into(),
                rgba(0xffffff80).into(),
            ))
            .child(icon("magnifer").size(px(12.)))
            .child(div().flex_1().min_w_0().child(input)),
    )
}

pub fn menu_divider() -> Div {
    div().h(px(1.)).bg(s::card_border())
}

/// The scrolling list of rows; it grows with its rows up to six.
pub fn menu_list(id: impl Into<ElementId>, scroll: &ScrollHandle) -> Stateful<Div> {
    div()
        .id(id)
        .p(px(4.))
        .max_h(px(MENU_LIST_HEIGHT + 8.))
        .overflow_x_hidden()
        .overflow_y_scroll()
        .track_scroll(scroll)
}

/// One compact line: icon, [`menu_title`], then [`menu_trailing`].
pub fn menu_row(id: impl Into<ElementId>, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .h(px(MENU_ROW_HEIGHT))
        .px(px(8.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .gap(px(8.))
        .cursor_pointer()
        .text_size(px(12.))
        .line_height(px(16.))
        .text_color(palette::rgb(TEXT))
        .when(active, |v| v.bg(menu_highlight()))
}

pub fn menu_title(text: impl Into<SharedString>) -> Div {
    div().flex_1().min_w_0().truncate().child(text.into())
}

/// Small muted text on the right of a row.
pub fn menu_trailing() -> Div {
    div()
        .flex_none()
        .max_w(px(130.))
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(px(11.))
        .text_color(palette::rgb(MUTED))
}

/// A one-line placeholder row that breathes while the list loads.
pub fn menu_skeleton(id: &'static str, index: usize) -> AnyElement {
    use crate::skeleton::{bar, fill, pulse, width};
    pulse(
        div()
            .h(px(MENU_ROW_HEIGHT))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().size(px(14.)).flex_none().rounded_full().bg(fill()))
            .child(
                div()
                    .flex_1()
                    .child(bar(width(index, &[0.78, 0.56, 0.68, 0.5, 0.62]), 8.)),
            )
            .child(bar(px(24.), 6.)),
        id,
        index,
    )
}

/// A small muted icon over one muted line, for an empty or failed list.
pub fn menu_note(glyph: &str, text: impl Into<SharedString>) -> Div {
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
        .child(text.into())
}

/// A small text button to put under a failed [`menu_note`].
pub fn menu_retry(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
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
        .hover(|v| v.bg(menu_highlight()))
        .child(label)
}

/// Red line for an error that happened while rows are still showing.
pub fn menu_error(text: impl Into<SharedString>) -> Div {
    div()
        .px(px(12.))
        .pb(px(8.))
        .text_size(px(11.))
        .line_height(px(14.85))
        .text_color(palette::rgb(0xef7878))
        .child(text.into())
}
