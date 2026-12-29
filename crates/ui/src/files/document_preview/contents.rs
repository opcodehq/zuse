//! The list of a book's chapters, which opens from the name of the one on
//! show.
use super::DocumentPreview;
use crate::{files::chrome, icons, popover, theme::Theme};
use gpui::{
    AnyElement, Context, FocusHandle, KeyDownEvent, MouseButton, ScrollHandle, ScrollStrategy,
    UniformListScrollHandle, Window, div, prelude::*, px,
};
use std::{ops::Range, sync::Arc};
use zuse_document_reader::{ContentsEntry, Document, TextDocument};
use zuse_viewport::privacy::SensitiveText;

const ROW_HEIGHT: f32 = 30.0;
const MAX_HEIGHT: f32 = 360.0;
/// How far each level of the contents is indented, up to a limit.
const INDENT: f32 = 14.0;
const MAX_INDENTS: usize = 5;

pub(super) struct ContentsMenu {
    /// Holds the entry the keyboard is on.
    popup: popover::Popup<usize>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    scrollbar: popover::MenuScrollbarState,
}

impl ContentsMenu {
    pub fn new(cx: &mut Context<DocumentPreview>) -> Self {
        Self {
            popup: popover::Popup::default(),
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            scrollbar: popover::MenuScrollbarState::default(),
        }
    }

    /// Whether it can be seen, also while it closes.
    pub fn is_mounted(&self) -> bool {
        self.popup.get().is_some()
    }
}

impl popover::ScrollRailHost for DocumentPreview {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        &mut self.contents.scrollbar
    }
    fn rail_scroll(&self) -> Option<ScrollHandle> {
        Some(self.contents.scroll.0.borrow().base_handle.clone())
    }
}

/// The entry for a chapter: its own, or the last one before it.
fn entry_of(contents: &[ContentsEntry], page: usize) -> Option<usize> {
    let own = contents.iter().position(|entry| entry.section == page);
    own.or_else(|| contents.iter().rposition(|entry| entry.section < page))
}

impl DocumentPreview {
    fn open_contents(
        &mut self,
        document: &TextDocument,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entry = entry_of(document.contents(), self.page).unwrap_or(0);
        self.contents.popup.open(entry);
        self.contents
            .scroll
            .scroll_to_item(entry, ScrollStrategy::Center);
        self.contents.focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn close_contents(&mut self, cx: &mut Context<Self>) {
        if self.contents.popup.begin_close() {
            popover::reap_popup(cx, |view: &mut Self| &mut view.contents.popup);
            cx.notify();
        }
    }

    fn choose_entry(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.close_contents(cx);
        self.focus.focus(window, cx);
        if let Some(Document::Text(document)) = &self.document
            && let Some(entry) = document.contents().get(index)
        {
            let (section, anchor) = (entry.section, entry.anchor.clone());
            self.turn_to(section, anchor, cx);
        }
    }

    fn contents_key(
        &mut self,
        count: usize,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        let Some(entry) = self.contents.popup.open_mut() else {
            return;
        };
        match event.keystroke.key.as_str() {
            "up" => *entry = entry.saturating_sub(1),
            "down" => *entry = (*entry + 1).min(count.saturating_sub(1)),
            "enter" | "return" => {
                let entry = *entry;
                return self.choose_entry(entry, window, cx);
            }
            "escape" => {
                self.close_contents(cx);
                return self.focus.focus(window, cx);
            }
            _ => return,
        }
        self.contents
            .scroll
            .scroll_to_item(*entry, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// The name of the chapter on show, with the list of all of them.
    pub(super) fn render_contents(
        &mut self,
        document: &Arc<TextDocument>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = entry_of(document.contents(), self.page)
            .map_or("Contents", |entry| &document.contents()[entry].title)
            .to_owned();
        let opened = document.clone();
        div()
            .id("document-contents")
            .debug_selector(|| "document-contents".into())
            .role(gpui::Role::Button)
            .aria_label("Chapters")
            .aria_expanded(self.contents.popup.is_open())
            .relative()
            .h(px(chrome::BUTTON))
            .px(px(8.))
            .rounded_full()
            .flex()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .hover(|style| style.bg(crate::theme::wash(0.08)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, _, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    view.contents.popup.note_trigger_press();
                }),
            )
            .on_click(cx.listener(move |view, _, window, cx| {
                if view.contents.popup.take_press_was_open() {
                    view.close_contents(cx);
                } else {
                    view.open_contents(&opened, window, cx);
                }
            }))
            .child(
                div()
                    .max_w(px(220.))
                    .truncate()
                    .child(SensitiveText::new(title)),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(theme.text_muted)
                    .child(format!("{} / {}", self.page + 1, document.section_count())),
            )
            .child(
                icons::icon(icons::ALT_ARROW_DOWN)
                    .size(px(12.))
                    .flex_none()
                    .text_color(theme.text_muted),
            )
            .children(self.render_menu(document, theme, cx))
            .into_any_element()
    }

    fn render_menu(
        &mut self,
        document: &Arc<TextDocument>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let highlighted = *self.contents.popup.get()?;
        let theme = theme.for_popup();
        let count = document.contents().len();
        let current = entry_of(document.contents(), self.page);
        let shown = document.clone();
        let rows = gpui::uniform_list(
            "document-chapters",
            count,
            cx.processor(move |_, range: Range<usize>, _, cx| {
                let theme = Theme::of(cx).for_popup();
                range
                    .map(|index| {
                        let entry = &shown.contents()[index];
                        let indent = INDENT * entry.depth.min(MAX_INDENTS) as f32;
                        popover::menu_row_nav(
                            &theme,
                            current == Some(index),
                            highlighted == index,
                            format!("document-chapter-{index}"),
                        )
                        .id(("document-chapter", index))
                        .debug_selector(move || format!("document-chapter-{index}"))
                        .role(gpui::Role::MenuItem)
                        .aria_label(entry.title.clone())
                        .w_full()
                        .h(px(ROW_HEIGHT))
                        .pl(px(8. + indent))
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.choose_entry(index, window, cx);
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(SensitiveText::new(entry.title.clone())),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .size_full()
        .px(px(popover::CARD_INSET))
        .track_scroll(&self.contents.scroll);
        let scroll = self.contents.scroll.0.borrow().base_handle.clone();
        let list = popover::menu_scroll_host("document-chapters-host")
            .h(px((count as f32 * ROW_HEIGHT).min(MAX_HEIGHT)))
            .child(popover::faded_menu_list(&scroll, rows))
            .children(popover::rail(
                self,
                "document-chapters-scrollbar",
                &theme,
                cx,
            ));
        let card = popover::popover_card(&theme)
            .id("document-contents-card")
            .debug_selector(|| "document-contents-card".into())
            .w(px(300.))
            .track_focus(&self.contents.focus)
            .role(gpui::Role::Menu)
            .aria_label("Chapters")
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_click(|_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(move |view, event, window, cx| {
                view.contents_key(count, event, window, cx);
            }))
            .on_mouse_down_out(cx.listener(|view, _, _, cx| view.close_contents(cx)))
            .child(list);
        Some(popover::anchored_menu_above(
            "document-contents-menu",
            card.into_any_element(),
            self.contents.popup.closing_since(),
        ))
    }
}
