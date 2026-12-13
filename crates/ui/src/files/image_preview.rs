//! Read-only images and paginated PDFs, loaded from the owning device.
use super::client::{FilesRequestContext, WorkspaceFilesClient};
use crate::{
    image_media::{MediaImage, decode_file_preview_image as decode_image, release_media},
    theme::Theme,
};
use gpui::{Bounds, Context, FocusHandle, Pixels, Render, Task, Window, div, prelude::*, px};
use std::{sync::Arc, time::Duration};

const MAX_MEDIA_BYTES: usize = 64 * 1024 * 1024;

fn preview_read_error(error: super::client::FilesClientError) -> String {
    use super::client::FilesClientError;
    tracing::debug!(%error, "media preview read failed");
    match error {
        FilesClientError::Transport(_) => "Lost contact with the computer. Reconnect and retry.",
        FilesClientError::Unsupported(_) => {
            "Update Zuse on the computer that owns this file to preview it."
        }
        FilesClientError::Decode(message) | FilesClientError::Request(message)
            if message.contains("MiB preview limit") =>
        {
            return message;
        }
        _ => "Could not load the preview. Check that the file is still available and retry.",
    }
    .into()
}

pub(super) fn is_image(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, extension)| {
        matches!(
            extension.to_ascii_lowercase().as_str(),
            "ico"
                | "pnm"
                | "pbm"
                | "pgm"
                | "ppm"
                | "qoi"
                | "tga"
                | "hdr"
                | "exr"
                | "png"
                | "jpg"
                | "jpeg"
                | "gif"
                | "webp"
                | "svg"
                | "bmp"
                | "tif"
                | "tiff"
        )
    })
}

pub(super) fn is_pdf(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, extension)| extension.eq_ignore_ascii_case("pdf"))
}

pub(super) fn supported(path: &str) -> bool {
    is_image(path) || is_pdf(path)
}

pub(super) struct ImagePreview {
    pub focus: FocusHandle,
    path: String,
    context: FilesRequestContext,
    client: WorkspaceFilesClient,
    generation: u64,
    task: Option<Task<()>>,
    source: Option<MediaImage>,
    display: Option<MediaImage>,
    error: Option<String>,
    suspended: bool,
    bounds: Bounds<Pixels>,
    viewer: crate::image_viewer::ImageView,
    pdf: Option<Arc<Vec<u8>>>,
    page: usize,
    pages: usize,
}

impl ImagePreview {
    pub fn new(
        path: String,
        context: FilesRequestContext,
        client: WorkspaceFilesClient,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.on_release(|view, cx| view.release(cx)).detach();
        let mut view = Self {
            focus: cx.focus_handle(),
            path,
            context,
            client,
            generation: 0,
            task: None,
            source: None,
            display: None,
            error: None,
            suspended: false,
            bounds: Bounds::default(),
            viewer: Default::default(),
            pdf: None,
            page: 0,
            pages: 0,
        };
        view.reload(cx);
        view
    }

    fn release(&mut self, cx: &mut gpui::App) {
        self.viewer.reset();
        release_media(
            self.source.take().into_iter().chain(self.display.take()),
            cx,
        );
    }

    pub fn suspend(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.task = None;
        self.suspended = true;
        self.release(cx);
        self.pdf = None;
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

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.pdf = None;
        self.page = 0;
        self.pages = 0;
        self.load_page(cx);
    }

    fn load_page(&mut self, cx: &mut Context<Self>) {
        let pdf = self.pdf.clone();
        self.suspend(cx);
        self.pdf = pdf;
        self.suspended = false;
        self.error = None;
        let generation = self.generation;
        let path = self.path.clone();
        let context = self.context.clone();
        let client = self.client.clone();
        let pdf = self.pdf.clone();
        let page = self.page;
        self.task = Some(cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            let load = async {
                if is_pdf(&path) {
                    let checkout = context
                        .checkout_id
                        .filter(|id| !id.is_empty() && !super::path_is_outside(&path));
                    let bytes = match pdf {
                        Some(bytes) => bytes,
                        None => Arc::new(
                            client
                                .read_preview_file(path, checkout)
                                .await
                                .map_err(preview_read_error)?
                                .1,
                        ),
                    };
                    executor
                        .spawn(async move {
                            let (png, pages) =
                                crate::attachments::render_pdf_page(bytes.clone(), page, 1600.0)
                                    .ok_or_else(|| {
                                        "This PDF could not be previewed.".to_string()
                                    })?;
                            Ok((decode_image("image/png", png)?, Some(bytes), pages))
                        })
                        .await
                } else {
                    let (mime, bytes) = client
                        .read_preview_image(path)
                        .await
                        .map_err(preview_read_error)?;
                    executor
                        .spawn(
                            async move { decode_image(&mime, bytes).map(|media| (media, None, 0)) },
                        )
                        .await
                }
            };
            let result = match futures::future::select(
                Box::pin(load),
                // A relay-safe transfer can require hundreds of round trips.
                Box::pin(executor.timer(Duration::from_secs(120))),
            )
            .await
            {
                futures::future::Either::Left((result, _)) => result,
                futures::future::Either::Right(_) => Err(
                    "The preview timed out. Check the connection to the computer and retry.".into(),
                ),
            };
            let _ = this.update(cx, |view, cx| view.complete(generation, result, cx));
        }));
    }

    fn complete(
        &mut self,
        generation: u64,
        result: Result<(MediaImage, Option<Arc<Vec<u8>>>, usize), String>,
        cx: &mut Context<Self>,
    ) {
        if self.suspended || generation != self.generation {
            return;
        }
        self.task = None;
        match result.and_then(|(media, pdf, pages)| {
            if media.bytes > MAX_MEDIA_BYTES {
                Err("Image exceeds preview memory limit".into())
            } else {
                Ok((media, pdf, pages))
            }
        }) {
            Ok((media, pdf, pages)) => {
                self.source = Some(media);
                self.pdf = pdf;
                self.pages = pages;
            }
            Err(error) => self.error = Some(error),
        }
        cx.notify();
    }
}

impl Render for ImagePreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        let theme = &theme;
        let mut root = div()
            .id("file-image-preview")
            .track_focus(&self.focus)
            .size_full()
            .min_w_0()
            .min_h_0()
            .relative()
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center();
        if let Some(source) = self.source.clone() {
            let viewport = (
                f32::from(self.bounds.size.width).max(1.0),
                f32::from(self.bounds.size.height).max(1.0),
            );
            let display = source.enlarged(
                viewport,
                window.scale_factor(),
                MAX_MEDIA_BYTES.saturating_sub(source.bytes),
                self.display.as_ref(),
            );
            if let Some(old) = self.display.replace(display.clone()) {
                if !Arc::ptr_eq(&old.image, &display.image)
                    && !Arc::ptr_eq(&old.image, &source.image)
                {
                    release_media([old], cx);
                }
            }
            root = root.child(self.viewer.render(
                display.image,
                gpui::size(px(source.width), px(source.height)),
                None,
                None,
                window,
                cx,
            ));
        } else if let Some(error) = self.error.clone() {
            // A missing image (or one whose computer went away) offers a
            // retry instead of a dead end.
            root = root.child(super::computer_wake::retry_state(
                "files-image-retry",
                error,
                crate::localization::message(cx, zuse_i18n::messages::chat::attempts_retry),
                theme,
                cx.listener(|this, _, _, cx| this.reload(cx)),
            ));
        } else {
            root = root.child(super::computer_wake::loading_state(
                "files-image-loading",
                if is_pdf(&self.path) {
                    "Loading PDF…"
                } else {
                    "Loading image…"
                },
                theme,
            ));
        }
        let entity = cx.weak_entity();
        root = root.child(
            gpui::canvas(
                move |bounds, _, cx| {
                    let _ = entity.update(cx, |view, cx| {
                        if view.bounds != bounds {
                            view.bounds = bounds;
                            cx.notify();
                        }
                    });
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        );
        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .when(is_pdf(&self.path), |el| {
                el.child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .p(px(8.0))
                        .child(
                            super::toolbar_button("pdf-previous", "Previous")
                                .w(px(76.0))
                                .child("Previous")
                                .when(self.page > 0 && self.task.is_none(), |el| {
                                    el.on_click(cx.listener(|view, _, _, cx| {
                                        if view.page > 0 && view.task.is_none() {
                                            view.page -= 1;
                                            view.load_page(cx);
                                        }
                                    }))
                                }),
                        )
                        .child(if self.pages == 0 {
                            "PDF".to_string()
                        } else {
                            format!("Page {} of {}", self.page + 1, self.pages)
                        })
                        .child(
                            super::toolbar_button("pdf-next", "Next")
                                .w(px(60.0))
                                .child("Next")
                                .when(self.page + 1 < self.pages && self.task.is_none(), |el| {
                                    el.on_click(cx.listener(|view, _, _, cx| {
                                        if view.page + 1 < view.pages && view.task.is_none() {
                                            view.page += 1;
                                            view.load_page(cx);
                                        }
                                    }))
                                }),
                        ),
                )
            })
            .child(root.flex_1())
            .when(self.source.is_some() && !is_pdf(&self.path), |el| {
                el.child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(12.0))
                        .py(px(4.0))
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .when(self.bounds.size.width > px(300.0), |bar| {
                            bar.child("Pinch or Ctrl + scroll to zoom · Drag to pan")
                        })
                        .child(
                            super::toolbar_button("image-fit", "Reset zoom and center image")
                                .w(px(40.0))
                                .child("Fit")
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.viewer.reset();
                                    cx.notify();
                                })),
                        ),
                )
            })
    }
}
