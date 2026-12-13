//! Read-only images and paginated PDFs, loaded from the owning device.
use super::client::{FilesRequestContext, WorkspaceFilesClient};
use crate::{
    icons,
    image_media::{MediaImage, decode_file_preview_image as decode_image, release_media},
    image_viewer::{ImageView, Zoom},
    theme::Theme,
};
use gpui::{
    Bounds, Context, FocusHandle, MouseButton, Pixels, Render, SharedString, Task, Window, div,
    prelude::*, px,
};
use std::{sync::Arc, time::Duration};

const MAX_MEDIA_BYTES: usize = 64 * 1024 * 1024;
/// Space kept around a fitted image or page, so its corners stay visible.
const FIT_MARGIN: f32 = 16.0;

/// Where the file is read from.
#[derive(Clone)]
enum Source {
    Workspace(FilesRequestContext, WorkspaceFilesClient),
    /// Already in memory, like a file inside an archive.
    Embedded(Arc<Vec<u8>>),
}

/// The formats whose type cannot be recognised from their bytes.
fn embedded_mime(path: &str) -> &'static str {
    match path
        .rsplit('.')
        .next()
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("svg") => "image/svg+xml",
        Some("tga") => "image/x-tga",
        _ => "",
    }
}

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
    origin: Source,
    generation: u64,
    task: Option<Task<()>>,
    source: Option<MediaImage>,
    display: Option<MediaImage>,
    error: Option<String>,
    suspended: bool,
    bounds: Bounds<Pixels>,
    viewer: ImageView,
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
        Self::open(path, Source::Workspace(context, client), cx)
    }

    /// A file whose bytes are already here; `path` only names its format.
    pub fn embedded(path: String, bytes: Arc<Vec<u8>>, cx: &mut Context<Self>) -> Self {
        Self::open(path, Source::Embedded(bytes), cx)
    }

    fn open(path: String, origin: Source, cx: &mut Context<Self>) -> Self {
        cx.on_release(|view, cx| view.release(cx)).detach();
        let mut view = Self {
            focus: cx.focus_handle(),
            path,
            origin,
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

    /// Whether other pages can be opened, even while this one loads or after
    /// it failed.
    fn paged(&self) -> bool {
        self.pages > 1 && self.pdf.is_some()
    }

    fn turn_page(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(page) = self.page.checked_add_signed(delta)
            && page < self.pages
            && self.task.is_none()
        {
            self.page = page;
            self.load_page(cx);
        }
    }

    fn controls(&self, theme: &Theme, shown: f32, cx: &Context<Self>) -> impl IntoElement + use<> {
        let button = |id, label, enabled: bool| {
            super::toolbar_button(id, label)
                .size(px(super::chrome::BUTTON))
                .rounded_full()
                .when(!enabled, |el| el.opacity(0.3).cursor_default())
        };
        let icon = |glyph| icons::icon(glyph).size(px(14.)).text_color(theme.text);
        let divider = || div().mx(px(5.)).w(px(1.)).h(px(14.)).bg(theme.border);
        let ready = self.source.is_some();
        let zoomed = self.viewer.zoomed().filter(|_| ready);
        let page_button = |id, label, glyph, delta: isize| {
            let enabled = self.task.is_none()
                && self
                    .page
                    .checked_add_signed(delta)
                    .is_some_and(|page| page < self.pages);
            button(id, label, enabled)
                .child(icon(glyph))
                .when(enabled, |el| {
                    el.on_click(cx.listener(move |view, _, window, cx| {
                        view.focus.focus(window, cx);
                        view.turn_page(delta, cx);
                    }))
                })
        };
        let zoom_button = |id, label, action, enabled| {
            button(id, label, enabled).when(enabled, |el| {
                el.on_click(cx.listener(move |view, _, window, cx| {
                    view.focus.focus(window, cx);
                    view.viewer.adjust(action, cx);
                }))
            })
        };
        super::chrome::capsule(
            theme,
            shown,
            div()
                .flex()
                .items_center()
                .gap(px(1.))
                .text_size(px(12.))
                .when(self.pages > 1, |bar| {
                    bar.child(page_button(
                        "pdf-previous",
                        "Previous page",
                        icons::ALT_ARROW_LEFT,
                        -1,
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .px(px(4.))
                            .child((self.page + 1).to_string())
                            .child(
                                div()
                                    .text_color(theme.text_muted)
                                    .child(format!("/ {}", self.pages)),
                            ),
                    )
                    .child(page_button(
                        "pdf-next",
                        "Next page",
                        icons::ALT_ARROW_RIGHT,
                        1,
                    ))
                    .child(divider())
                })
                .child(
                    zoom_button(
                        "image-zoom-out",
                        "Zoom out",
                        Zoom::Out,
                        zoomed.is_some_and(|z| z.can_zoom_out),
                    )
                    .child(div().w(px(10.)).h(px(1.5)).rounded_full().bg(theme.text)),
                )
                .when(
                    self.bounds.size.width > px(275.) || self.pages <= 1,
                    |bar| {
                        bar.child(
                            div()
                                .w(px(46.))
                                .flex()
                                .justify_center()
                                .child(match zoomed {
                                    Some(zoomed) => format!("{:.0}%", zoomed.scale * 100.),
                                    None => "–".to_owned(),
                                }),
                        )
                    },
                )
                .child(
                    zoom_button(
                        "image-zoom-in",
                        "Zoom in",
                        Zoom::In,
                        zoomed.is_some_and(|z| z.can_zoom_in),
                    )
                    .child(icon(icons::PLUS)),
                )
                .child(divider())
                .child(
                    zoom_button("image-fit", "Fit to window", Zoom::Fit, ready)
                        .child(icon(icons::EXPAND_ARROWS)),
                ),
        )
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
        let origin = self.origin.clone();
        let pdf = self.pdf.clone();
        let page = self.page;
        self.task = Some(cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            let load = async {
                if is_pdf(&path) {
                    let bytes = match (pdf, origin) {
                        (Some(bytes), _) | (None, Source::Embedded(bytes)) => bytes,
                        (None, Source::Workspace(context, client)) => {
                            let checkout = context
                                .checkout_id
                                .filter(|id| !id.is_empty() && !super::path_is_outside(&path));
                            Arc::new(
                                client
                                    .read_preview_file(path, checkout)
                                    .await
                                    .map_err(preview_read_error)?
                                    .1,
                            )
                        }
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
                    let (mime, bytes) = match origin {
                        Source::Embedded(bytes) => {
                            (embedded_mime(&path).to_owned(), bytes.as_ref().clone())
                        }
                        Source::Workspace(_, client) => client
                            .read_preview_image(path)
                            .await
                            .map_err(preview_read_error)?,
                    };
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
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, _, window, cx| view.focus.focus(window, cx)),
            )
            .on_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, window, cx| {
                let modifiers = event.keystroke.modifiers;
                if modifiers.control || modifiers.alt || modifiers.platform {
                    return;
                }
                match event.keystroke.key.as_str() {
                    "left" | "pageup" if view.paged() => view.turn_page(-1, cx),
                    "right" | "pagedown" if view.paged() => view.turn_page(1, cx),
                    _ if view.source.is_some() && view.viewer.key(event, cx) => {}
                    _ => return,
                }
                window.prevent_default();
                cx.stop_propagation();
            }));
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
            let zoomed = self.viewer.zoomed();
            let scale = zoomed.map_or(1., |zoomed| zoomed.scale);
            // Pages keep a crisper corner than photos, and an icon a smaller
            // one than either.
            let radius = px((source.width.min(source.height) * scale * 0.08)
                .min(if self.pages > 0 { 4. } else { 12. }));
            root = root
                .when(zoomed.is_some_and(|zoomed| zoomed.pannable), |el| {
                    el.cursor_grab()
                })
                .child(self.viewer.viewport(
                    display.image,
                    gpui::size(px(source.width), px(source.height)),
                    None,
                    None,
                    radius,
                    FIT_MARGIN,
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
        let hover = SharedString::from(format!("media-preview-{}", cx.entity_id()));
        let shown = crate::motion::hover_t(&hover);
        div()
            .relative()
            .size_full()
            .min_h_0()
            .child(root)
            .child(super::chrome::hover_area(hover))
            .when(self.source.is_some() || self.paged(), |el| {
                el.child(
                    div()
                        .absolute()
                        .bottom(px(super::chrome::INSET))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(self.controls(theme, shown, cx)),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn a_failed_page_leaves_the_others_within_reach(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::dark()));
        let (view, cx) = cx.add_window_view(|_, cx| {
            ImagePreview::embedded("guide.pdf".into(), Arc::new(b"broken".to_vec()), cx)
        });
        cx.run_until_parked();
        view.update_in(cx, |view, window, cx| {
            assert!(view.error.is_some() && view.source.is_none());
            // As left behind when the second of three pages fails to render.
            view.pdf = Some(Arc::new(b"broken".to_vec()));
            (view.page, view.pages) = (1, 3);
            view.focus.focus(window, cx);
            cx.notify();
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("left");
        cx.run_until_parked();
        assert_eq!(view.read_with(cx, |view, _| view.page), 0);
        for _ in 0..3 {
            cx.simulate_keystrokes("right");
            cx.run_until_parked();
        }
        assert_eq!(view.read_with(cx, |view, _| view.page), 2);
    }
}
