//! Read-only images and paginated PDFs, loaded from the owning device.
use super::client::{FilesRequestContext, WorkspaceFilesClient};
use crate::{
    icons,
    image_media::{MediaImage, decode_file_preview_image as decode_image, release_media},
    theme::Theme,
};
use gpui::{
    Bounds, Context, FocusHandle, MouseButton, Pixels, Point, Render, SharedString, Task, Window,
    div, prelude::*, px,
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
    scale: Option<f32>,
    pan: Point<Pixels>,
    drag: Option<Point<Pixels>>,
    pinch: Option<f32>,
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
            scale: None,
            pan: Default::default(),
            drag: None,
            pinch: None,
            pdf: None,
            page: 0,
            pages: 0,
        };
        view.reload(cx);
        view
    }

    fn release(&mut self, cx: &mut gpui::App) {
        self.fit();
        release_media(
            self.source.take().into_iter().chain(self.display.take()),
            cx,
        );
    }

    fn fit(&mut self) {
        self.scale = None;
        self.pan = Default::default();
        self.drag = None;
        self.pinch = None;
    }

    fn scale_limits(&self, source: &MediaImage) -> (f32, f32, f32) {
        let room = |length: Pixels| (f32::from(length) - 2. * FIT_MARGIN).max(1.);
        let fit = (room(self.bounds.size.width) / source.width)
            .min(room(self.bounds.size.height) / source.height)
            .min(1.);
        let max = (131072. / source.width.max(source.height)).clamp(fit, 32.);
        (fit.min(0.01), fit, max)
    }

    // Buttons, pinch and Ctrl+scroll use the same scale and anchor math.
    fn zoom(&mut self, factor: f32, anchor: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(source) = &self.source else { return };
        if !factor.is_finite() {
            return;
        }
        let (min, fit, max) = self.scale_limits(source);
        let old = self.scale.unwrap_or(fit);
        let new = (old * factor).clamp(min, max);
        let offset = anchor - self.bounds.center();
        self.pan = offset - (offset - self.pan) * (new / old);
        self.scale = Some(new);
        cx.notify();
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
        let (min, fit, max) = self
            .source
            .as_ref()
            .map(|source| self.scale_limits(source))
            .unwrap_or((1., 1., 1.));
        let scale = self.scale.unwrap_or(fit);
        let page_button = |id, label, glyph, delta: isize| {
            let enabled = ready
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
        let zoom_button = |id, label, factor, enabled| {
            button(id, label, enabled).when(enabled, |el| {
                el.on_click(cx.listener(move |view, _, window, cx| {
                    view.focus.focus(window, cx);
                    view.zoom(factor, view.bounds.center(), cx);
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
                    zoom_button("image-zoom-out", "Zoom out", 0.8, scale > min)
                        .child(div().w(px(10.)).h(px(1.5)).rounded_full().bg(theme.text)),
                )
                .when(
                    self.bounds.size.width > px(275.) || self.pages <= 1,
                    |bar| {
                        bar.child(div().w(px(46.)).flex().justify_center().child(if ready {
                            format!("{:.0}%", scale * 100.)
                        } else {
                            "–".to_owned()
                        }))
                    },
                )
                .child(
                    zoom_button("image-zoom-in", "Zoom in", 1.25, scale < max)
                        .child(icon(icons::PLUS)),
                )
                .child(divider())
                .child(
                    button("image-fit", "Fit to window", ready)
                        .child(icon(icons::EXPAND_ARROWS))
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.focus.focus(window, cx);
                            view.fit();
                            cx.notify();
                        })),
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
            let scale = self.scale.unwrap_or_else(|| self.scale_limits(&source).1);
            let width = px(source.width * scale);
            let height = px(source.height * scale);
            let x = (self.bounds.size.width - width) / 2.;
            let y = (self.bounds.size.height - height) / 2.;
            let dx = (-x).max(px(0.));
            let dy = (-y).max(px(0.));
            self.pan.x = self.pan.x.clamp(-dx, dx);
            self.pan.y = self.pan.y.clamp(-dy, dy);
            root = root
                .when(dx > px(0.) || dy > px(0.), |el| el.cursor_grab())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|view, event: &gpui::MouseDownEvent, window, cx| {
                        view.focus.focus(window, cx);
                        view.drag = Some(event.position - view.pan);
                        window.prevent_default();
                    }),
                )
                .on_mouse_move(cx.listener(|view, event: &gpui::MouseMoveEvent, _, cx| {
                    if event.dragging()
                        && let Some(start) = view.drag
                    {
                        view.pan = event.position - start;
                        cx.notify();
                    }
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|view, _, _, _| view.drag = None),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|view, _, _, _| view.drag = None),
                )
                .on_scroll_wheel(cx.listener(
                    move |view, event: &gpui::ScrollWheelEvent, window, cx| {
                        let delta = event.delta.pixel_delta(px(40.));
                        if event.modifiers.control {
                            view.zoom(
                                (f32::from(delta.y) * 0.0025).clamp(-2., 2.).exp(),
                                event.position,
                                cx,
                            );
                        } else if dx > px(0.) || dy > px(0.) {
                            view.pan = view.pan + delta;
                            cx.notify();
                        } else {
                            return;
                        }
                        window.prevent_default();
                        cx.stop_propagation();
                    },
                ))
                .on_pinch(cx.listener(|view, event: &gpui::PinchEvent, window, cx| {
                    if event.phase == gpui::TouchPhase::Ended {
                        view.pinch = None;
                    } else {
                        let old = if event.phase == gpui::TouchPhase::Started {
                            1.
                        } else {
                            view.pinch.unwrap_or(1.)
                        };
                        let new = (old + event.delta).max(0.001);
                        view.pinch = Some(new);
                        view.zoom(new / old, event.position, cx);
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                }))
                .on_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, window, cx| {
                    if event.keystroke.modifiers != gpui::Modifiers::default() {
                        return;
                    }
                    match event.keystroke.key.as_str() {
                        "left" | "pageup" if view.pages > 1 => view.turn_page(-1, cx),
                        "right" | "pagedown" if view.pages > 1 => view.turn_page(1, cx),
                        "-" => view.zoom(0.8, view.bounds.center(), cx),
                        "=" | "+" => view.zoom(1.25, view.bounds.center(), cx),
                        "0" => {
                            view.fit();
                            cx.notify();
                        }
                        _ => return,
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                }))
                .child(
                    gpui::img(display.image)
                        .absolute()
                        .left(x + self.pan.x)
                        .top(y + self.pan.y)
                        .w(width)
                        .h(height)
                        // Pages keep a crisper corner than photos, and an icon
                        // a smaller one than either.
                        .rounded(
                            px(if self.pages > 0 { 4. } else { 12. }).min(width.min(height) * 0.08),
                        )
                        .object_fit(gpui::ObjectFit::Contain),
                );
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
            .when(
                self.source.is_some() || (self.pages > 1 && self.task.is_some()),
                |el| {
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
                },
            )
    }
}
