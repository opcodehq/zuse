//! Preview the bytes staged in the composer without depending on their original path.
use gpui::{
    AnyElement, Context, Focusable, IntoElement, KeyDownEvent, ParentElement, Styled, Window, div,
    prelude::*, px,
};
use std::sync::Arc;
use zuse_viewport::privacy::SensitiveText;

use super::Composer;
use crate::{attachments, icons, theme::Theme};

#[derive(Clone)]
pub(super) struct FilePreview {
    name: String,
    text: String,
}

pub(super) struct PdfPreview {
    name: String,
    bytes: Arc<Vec<u8>>,
    index: usize,
    pages: usize,
}

enum PreviewResult {
    Pdf { png: Vec<u8>, pages: usize },
    Text(String),
}

fn preview_contents(name: &str, bytes: &Arc<Vec<u8>>, index: usize) -> PreviewResult {
    if name.to_ascii_lowercase().ends_with(".pdf") {
        let result = attachments::render_pdf_page(bytes.clone(), index, 1600.0);
        return match result {
            Some((png, pages)) => PreviewResult::Pdf { png, pages },
            None => PreviewResult::Text("This PDF could not be previewed.".into()),
        };
    }
    const MAX_TEXT: usize = 256 * 1024;
    match std::str::from_utf8(bytes) {
        Ok(text) if !text.contains('\0') => {
            let end = text.floor_char_boundary(text.len().min(MAX_TEXT));
            let mut text = text[..end].to_owned();
            if end < bytes.len() {
                text.push_str("\n\nPreview truncated.");
            }
            PreviewResult::Text(text)
        }
        _ => PreviewResult::Text("A preview is not available for this file type.".into()),
    }
}

impl Composer {
    pub(super) fn open_file_preview(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(att) = self
            .attached(cx)
            .iter()
            .find(|att| att.id == id && att.image().is_none())
        else {
            return;
        };
        if let Some(missing) = att.missing() {
            let preview = FilePreview {
                name: att.name.clone(),
                text: missing.why.sentence(&att.name),
            };
            self.file_preview = Some(preview);
            self.preview = None;
            self.pdf_preview = None;
            self.preview_focus_pending = true;
            cx.notify();
            return;
        }
        let attachments::AttachmentContent::File(bytes) = &att.content else {
            return;
        };
        let (name, bytes, id, key) = (
            att.name.clone(),
            bytes.clone(),
            id.to_owned(),
            self.current_key.clone(),
        );
        self.file_preview_generation = self.file_preview_generation.wrapping_add(1);
        let generation = self.file_preview_generation;
        self.preview = None;
        self.pdf_preview = None;
        self.file_preview = Some(FilePreview {
            name: name.clone(),
            text: "Loading preview…".into(),
        });
        self.preview_focus_pending = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let render_name = name.clone();
            let render_bytes = bytes.clone();
            let result = cx
                .background_executor()
                .spawn(async move { preview_contents(&render_name, &render_bytes, 0) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.file_preview_generation != generation
                    || this.current_key != key
                    || !this.attached(cx).iter().any(|att| att.id == id)
                    || this.file_preview.is_none()
                {
                    return;
                }
                match result {
                    PreviewResult::Text(text) => {
                        if let Some(preview) = this.file_preview.as_mut() {
                            preview.text = text;
                        }
                    }
                    PreviewResult::Pdf { png, pages } => {
                        let name = this.file_preview.take().unwrap().name;
                        this.pdf_preview = Some(PdfPreview {
                            name: name.clone(),
                            bytes,
                            index: 0,
                            pages,
                        });
                        let image = gpui::Image::from_bytes(gpui::ImageFormat::Png, png);
                        this.preview = Some(attachments::PreviewImage::new(name, Arc::new(image)));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn step_pdf_preview(&mut self, step: isize, cx: &mut Context<Self>) {
        let Some(pdf) = self.pdf_preview.as_mut() else {
            return;
        };
        let index = pdf.index as isize + step;
        if index < 0 || index >= pdf.pages as isize {
            return;
        }
        let (name, bytes, index) = (pdf.name.clone(), pdf.bytes.clone(), index as usize);
        self.file_preview_generation = self.file_preview_generation.wrapping_add(1);
        let generation = self.file_preview_generation;
        cx.spawn(async move |this, cx| {
            let render_name = name.clone();
            let result = cx
                .background_executor()
                .spawn(async move { preview_contents(&render_name, &bytes, index) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.file_preview_generation != generation
                    || this.pdf_preview.is_none()
                    || this.preview.is_none()
                {
                    return;
                }
                if let PreviewResult::Pdf { png, .. } = result {
                    this.pdf_preview.as_mut().unwrap().index = index;
                    let image = gpui::Image::from_bytes(gpui::ImageFormat::Png, png);
                    this.preview = Some(attachments::PreviewImage::new(name, Arc::new(image)));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn pdf_gallery(&self, cx: &mut Context<Self>) -> Option<attachments::LightboxNav> {
        let pdf = self.pdf_preview.as_ref()?;
        let weak = cx.weak_entity();
        Some(attachments::LightboxNav {
            index: pdf.index,
            count: pdf.pages,
            thumbs: Vec::new(),
            swipe: std::rc::Rc::new(std::cell::Cell::new(Default::default())),
            on_step: std::rc::Rc::new(move |step, _, cx| {
                let _ = weak.update(cx, |this, cx| this.step_pdf_preview(step, cx));
            }),
        })
    }

    fn close_file_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.file_preview_generation = self.file_preview_generation.wrapping_add(1);
        self.file_preview = None;
        window.focus(&self.input.focus_handle(cx), cx);
        cx.notify();
    }

    /// What is open full size over the window: a file's contents or a
    /// picture.
    pub(super) fn render_open_preview(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if let Some(preview) = self.file_preview.clone() {
            if std::mem::take(&mut self.preview_focus_pending) {
                window.focus(&self.preview_focus, cx);
            }
            return Some(self.render_file_preview(preview, window, cx));
        }

        let preview = self.preview.clone()?;
        if std::mem::take(&mut self.preview_focus_pending) {
            window.focus(&self.preview_focus, cx);
        }
        let weak = cx.weak_entity();
        let nav = self.pdf_gallery(cx);
        Some(attachments::lightbox_gallery(
            window,
            &preview,
            &self.preview_focus,
            None,
            nav,
            self.pdf_preview.is_some(),
            move |window, cx| {
                // Hand focus back to the input so typing (and the next
                // Escape) lands where it did before the lightbox opened.
                if let Ok(input_focus) = weak.update(cx, |this, cx| {
                    this.preview = None;
                    this.pdf_preview = None;
                    this.file_preview_generation = this.file_preview_generation.wrapping_add(1);
                    cx.notify();
                    this.input.read(cx).focus_handle.clone()
                }) {
                    window.focus(&input_focus, cx);
                }
            },
            cx,
        ))
    }

    pub(super) fn render_file_preview(
        &self,
        preview: FilePreview,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let viewport = window.viewport_size();
        let theme = Theme::of(cx);
        gpui::deferred(
            gpui::anchored()
                .position(gpui::point(px(0.0), px(0.0)))
                .child(
                    div()
                        .id("file-preview-overlay")
                        .occlude()
                        .track_focus(&self.preview_focus)
                        .w(viewport.width)
                        .h(viewport.height)
                        .bg(crate::popover::scrim_alpha(0.7))
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                            if event.keystroke.key == "escape" {
                                cx.stop_propagation();
                                this.close_file_preview(window, cx);
                            }
                        }))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.close_file_preview(window, cx)),
                        )
                        .child(
                            div()
                                .id("file-preview-dialog")
                                .w(px((f32::from(viewport.width) * 0.8).min(720.0)))
                                .max_h(px(f32::from(viewport.height) * 0.8))
                                .bg(theme.bg)
                                .border_1()
                                .border_color(theme.border)
                                .rounded(px(12.0))
                                .overflow_hidden()
                                .flex()
                                .flex_col()
                                .on_click(|_, _, cx| cx.stop_propagation())
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(12.0))
                                        .p(px(16.0))
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_color(theme.text)
                                                .child(SensitiveText::new(preview.name)),
                                        )
                                        .child(
                                            div()
                                                .id("file-preview-close")
                                                .cursor_pointer()
                                                .role(gpui::Role::Button)
                                                .aria_label("Close preview")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    cx.stop_propagation();
                                                    this.close_file_preview(window, cx);
                                                }))
                                                .child(
                                                    icons::icon(icons::CLOSE)
                                                        .size(px(18.0))
                                                        .text_color(theme.text_muted),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("file-preview-content")
                                        .overflow_y_scroll()
                                        .p(px(16.0))
                                        .text_color(theme.text)
                                        .text_size(px(13.0))
                                        .child(SensitiveText::new(preview.text)),
                                ),
                        ),
                ),
        )
        .priority(3)
        .into_any_element()
    }
}
