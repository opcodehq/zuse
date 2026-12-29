//! Word documents, spreadsheets and books.
//!
//! The file is read whole and opened off the UI thread, then shown a chapter
//! or a sheet at a time: text by the Markdown preview, cells by the grid.
mod contents;
#[cfg(test)]
mod tests;

use super::{
    binary_preview::{READ_LIMIT, READ_TIMED_OUT, Source, within},
    chrome,
    markdown_preview::{ImageOrigin, MarkdownPreview, WebLinkHandler},
    sheet_grid::SheetGrid,
};
use crate::{icons, theme::Theme};
use contents::ContentsMenu;
use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, KeyDownEvent, MouseButton, Render, SharedString,
    Task, Window, div, prelude::*, px,
};
use std::{rc::Rc, sync::Arc};
use zuse_document_reader::{Document, Error, Format, Section, Sheet, TextDocument, Workbook};
use zuse_viewport::privacy::SensitiveText;

/// A chapter or sheet, ready to be drawn.
enum Page {
    Text(Section, ImageOrigin),
    Sheet(Sheet),
}

/// Where to show a page from.
enum Place {
    /// Where the last one was scrolled to.
    Same,
    /// The start, or the place in it with this name.
    Start(Option<String>),
}

pub(super) struct DocumentPreview {
    pub focus: FocusHandle,
    path: String,
    format: Format,
    source: Source,
    /// The file on show. `None` before it is read and while out of use.
    document: Option<Document>,
    /// The chapter or sheet on show, or on its way.
    page: usize,
    task: Option<Task<()>>,
    error: Option<String>,
    suspended: bool,
    text: Entity<MarkdownPreview>,
    grid: Entity<SheetGrid>,
    contents: ContentsMenu,
}

impl DocumentPreview {
    pub fn new(
        path: String,
        format: Format,
        source: Source,
        web_links: WebLinkHandler,
        cx: &mut Context<Self>,
    ) -> Self {
        let owner = cx.weak_entity();
        let follow = move |part: String, anchor: Option<String>, cx: &mut App| {
            let owner = owner.clone();
            // The link is in the view that this changes.
            cx.defer(move |cx| {
                let _ = owner.update(cx, |view, cx| view.follow(&part, anchor, cx));
            });
        };
        let text = cx.new(|cx| {
            let mut text = MarkdownPreview::new(String::new(), Rc::new(follow), cx);
            text.set_web_link_handler(web_links);
            text
        });
        let mut view = Self {
            focus: cx.focus_handle(),
            path,
            format,
            source,
            document: None,
            page: 0,
            task: None,
            error: None,
            suspended: false,
            text,
            grid: cx.new(|_| SheetGrid::default()),
            contents: ContentsMenu::new(cx),
        };
        view.reload(cx);
        view
    }

    pub fn reload_from(&mut self, source: Source, cx: &mut Context<Self>) {
        self.source = source;
        self.reload(cx);
    }

    /// Reads the file again. What was on show stays until that is done.
    fn reload(&mut self, cx: &mut Context<Self>) {
        self.load(None, self.page, Place::Same, cx);
    }

    pub fn suspend(&mut self, cx: &mut Context<Self>) {
        self.suspended = true;
        self.close_contents(cx);
        self.task = None;
        self.document = None;
        self.text.update(cx, |text, cx| text.suspend(cx));
        self.grid.update(cx, |grid, _| grid.clear());
        cx.notify();
    }

    pub fn activate(&mut self, cx: &mut Context<Self>) {
        if self.suspended {
            self.reload(cx);
        }
    }

    pub fn deleted(&mut self, cx: &mut Context<Self>) {
        self.suspend(cx);
        self.suspended = false;
        self.error = Some("This file was removed from the workspace.".into());
    }

    fn turn_to(&mut self, page: usize, anchor: Option<String>, cx: &mut Context<Self>) {
        self.load(self.document.clone(), page, Place::Start(anchor), cx);
    }

    /// Follows a link from one chapter to another.
    fn follow(&mut self, part: &str, anchor: Option<String>, cx: &mut Context<Self>) {
        if let Some(Document::Text(document)) = &self.document
            && let Some(page) = document.section_at(part)
        {
            self.turn_to(page, anchor, cx);
        }
    }

    /// Shows `page` of `document`, or of the file as it is now.
    fn load(
        &mut self,
        document: Option<Document>,
        page: usize,
        place: Place,
        cx: &mut Context<Self>,
    ) {
        self.page = page;
        self.error = None;
        self.suspended = false;
        let (path, format, source) = (self.path.clone(), self.format, self.source.clone());
        self.task = Some(cx.spawn(async move |view, cx| {
            let executor = cx.background_executor().clone();
            let read = async {
                let document = match document {
                    Some(document) => document,
                    None => {
                        let bytes = source.read(path).await?;
                        executor
                            .spawn(async move { Document::open(format, bytes).map_err(describe) })
                            .await?
                    }
                };
                executor
                    .spawn(async move { read_page(document, page).map_err(describe) })
                    .await
            };
            let result = within(READ_LIMIT, READ_TIMED_OUT, &executor, read).await;
            let _ = view.update(cx, |view, cx| view.show(result, place, cx));
        }));
        cx.notify();
    }

    fn show(
        &mut self,
        read: Result<(Document, usize, Page), String>,
        place: Place,
        cx: &mut Context<Self>,
    ) {
        self.task = None;
        match read {
            Ok((document, page, content)) => {
                self.document = Some(document);
                self.page = page;
                self.show_page(content, place, cx);
            }
            Err(error) => self.error = Some(error),
        }
        cx.notify();
    }

    fn show_page(&mut self, page: Page, place: Place, cx: &mut Context<Self>) {
        let has_pager = self.page_count() > 1;
        match page {
            Page::Text(section, images) => self.text.update(cx, |text, cx| {
                // The last line can be scrolled out from under the pager.
                text.room_below = if has_pager { chrome::BAND } else { 0.0 };
                text.show_section(section, images, cx);
                if let Place::Start(anchor) = place {
                    text.scroll_to_block(0, cx);
                    if let Some(anchor) = anchor {
                        text.scroll_to_anchor(&anchor, cx);
                    }
                }
            }),
            Page::Sheet(sheet) => self.grid.update(cx, |grid, cx| {
                grid.show(sheet, cx);
                if let Place::Start(_) = place {
                    grid.scroll_to_start();
                }
            }),
        }
    }

    fn page_count(&self) -> usize {
        self.document.as_ref().map_or(0, Document::page_count)
    }

    /// Shows the page before or after this one, if there is one.
    fn turn(&mut self, delta: isize, cx: &mut Context<Self>) -> bool {
        let page = self.page.checked_add_signed(delta);
        let Some(page) = page.filter(|page| *page < self.page_count()) else {
            return false;
        };
        self.turn_to(page, None, cx);
        true
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, modifiers) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        let is_plain = modifiers == gpui::Modifiers::default();
        let is_sheet = matches!(self.document, Some(Document::Workbook(_)));
        let handled = match key {
            // Arrow keys scroll a sheet. These turn to another one, as they
            // do in spreadsheet programs.
            "pageup" if is_sheet && modifiers.control => self.turn(-1, cx),
            "pagedown" if is_sheet && modifiers.control => self.turn(1, cx),
            _ if !is_plain => false,
            _ if is_sheet => self.grid.update(cx, |grid, cx| grid.key(key, cx)),
            "left" => self.turn(-1, cx),
            "right" => self.turn(1, cx),
            _ => false,
        };
        if handled {
            window.prevent_default();
            cx.stop_propagation();
        }
    }

    /// Previous and next, around the name of the chapter.
    fn render_pager(
        &mut self,
        document: &Arc<TextDocument>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover = SharedString::from(format!("document-preview-{}", cx.entity_id()));
        // The list stays while the pointer is on its way into it.
        let shown = if self.contents.is_mounted() {
            1.0
        } else {
            crate::motion::hover_t(&hover)
        };
        let button = |id, label, glyph, delta: isize| {
            let page = self.page.checked_add_signed(delta);
            let enabled = page.is_some_and(|page| page < document.section_count());
            chrome::button(id, label, enabled)
                .child(icons::icon(glyph).size(px(14.)).text_color(theme.text))
                .when(enabled, |el| {
                    el.on_click(cx.listener(move |view, _, window, cx| {
                        view.focus.focus(window, cx);
                        view.turn(delta, cx);
                    }))
                })
        };
        let previous = button(
            "document-previous",
            "Previous chapter",
            icons::ALT_ARROW_LEFT,
            -1,
        );
        let next = button("document-next", "Next chapter", icons::ALT_ARROW_RIGHT, 1);
        let bar = div()
            .flex()
            .items_center()
            .gap(px(1.))
            .child(previous)
            .child(self.render_contents(document, theme, cx))
            .child(next);
        div()
            .absolute()
            .inset_0()
            .child(chrome::hover_area(hover))
            .child(chrome::at_bottom(chrome::capsule(theme, shown, bar)))
            .into_any_element()
    }

    fn render_tabs(
        &self,
        workbook: &Workbook,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tabs = workbook.sheet_names().enumerate().map(|(index, name)| {
            let selected = index == self.page;
            div()
                .id(("document-sheet", index))
                .debug_selector(move || format!("document-sheet-{index}"))
                .role(gpui::Role::Tab)
                .aria_label(name.to_owned())
                .aria_selected(selected)
                .flex_none()
                .max_w(px(220.))
                .h(px(24.))
                .px(px(10.))
                .rounded_full()
                .flex()
                .items_center()
                .cursor_pointer()
                .when(selected, |el| {
                    el.bg(crate::theme::wash(0.1)).text_color(theme.text)
                })
                .when(!selected, |el| {
                    el.text_color(theme.text_muted)
                        .hover(|style| style.text_color(theme.text))
                })
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.focus.focus(window, cx);
                    view.turn_to(index, None, cx);
                }))
                .child(div().truncate().child(SensitiveText::new(name.to_owned())))
        });
        div()
            .id("document-sheets")
            .role(gpui::Role::TabList)
            .flex_none()
            .w_full()
            .px(px(8.))
            .py(px(6.))
            .flex()
            .gap(px(2.))
            .overflow_x_scroll()
            .border_t_1()
            .border_color(theme.border)
            .text_size(crate::typography::text_xs())
            .children(tabs.collect::<Vec<_>>())
            .into_any_element()
    }

    fn render_body(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if let Some(error) = &self.error {
            return super::computer_wake::retry_state(
                "files-document-retry",
                error.clone(),
                crate::localization::message(cx, zuse_i18n::messages::chat::attempts_retry),
                theme,
                cx.listener(|view, _, _, cx| view.reload(cx)),
            );
        }
        match &self.document {
            Some(Document::Text(_)) => self.text.clone().into_any_element(),
            Some(Document::Workbook(_)) => self.grid.clone().into_any_element(),
            None => super::computer_wake::loading_state(
                "files-document-loading",
                match self.format {
                    Format::Word => "Loading document…",
                    Format::Excel => "Loading spreadsheet…",
                    Format::Epub => "Loading book…",
                },
                theme,
            ),
        }
    }
}

impl Render for DocumentPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        let theme = &theme;
        // With one page there is nothing to choose from.
        let several = self.document.clone().filter(|file| file.page_count() > 1);
        let (pager, tabs) = match several {
            Some(Document::Text(text)) => (Some(self.render_pager(&text, theme, cx)), None),
            Some(Document::Workbook(workbook)) => {
                (None, Some(self.render_tabs(&workbook, theme, cx)))
            }
            None => (None, None),
        };
        div()
            .id("document-preview")
            .track_focus(&self.focus)
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .font_family(theme.font_sans.clone())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, _, window, cx| view.focus.focus(window, cx)),
            )
            .on_key_down(cx.listener(Self::on_key_down))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_body(theme, cx))
                    .children(pager),
            )
            .children(tabs)
    }
}

/// Reads the page at `index`, or the last one if there are fewer.
fn read_page(document: Document, index: usize) -> Result<(Document, usize, Page), Error> {
    let index = index.min(document.page_count() - 1);
    let page = match &document {
        Document::Text(text) => {
            Page::Text(text.section(index)?, ImageOrigin::Document(text.clone()))
        }
        Document::Workbook(workbook) => Page::Sheet(workbook.sheet(index)?),
    };
    Ok((document, index, page))
}

/// What to tell the reader about `error`, whose cause goes to the log.
fn describe(error: Error) -> String {
    tracing::warn!(?error, "document preview failed");
    error.to_string()
}
