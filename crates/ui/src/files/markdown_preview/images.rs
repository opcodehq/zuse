//! The images in a preview: where they are read from, which of them stay in
//! memory and how they are drawn.
//!
//! An image loads when its row is drawn. The first ones of a Markdown file
//! load ahead of that, since they come over the network. Once the preview
//! holds all it may, images in view replace those out of view.
use super::{MarkdownPreview, relative_target};
use crate::{
    files::{
        binary_preview::{mime_of, within},
        client::WorkspaceFilesClient,
        markdown_media::image_sources,
    },
    image_media::{MediaImage, decode_file_preview_image, decode_image, release_media},
    markdown::{
        parser::InlineImage,
        render::{self, LinkUi},
    },
    theme::Theme,
};
use gpui::{
    AnyElement, App, BackgroundExecutor, Context, ObjectFit, SharedString, StyledImage as _,
    WeakEntity, div, http_client::HttpClient, prelude::*, px,
};
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::Arc,
    time::Duration,
};
use zuse_document_reader::TextDocument;
use zuse_viewport::privacy::SensitiveText;

/// How many images of a Markdown file load before they are in view.
const MAX_AHEAD: usize = 32;
/// How many load at the same time.
pub(super) const MAX_LOADING: usize = 3;
/// The longest side kept of an image in a document. Clear at twice the size
/// a page shows it, so a handful fit in memory.
const MAX_DOCUMENT_IMAGE_SIDE: u32 = 1600;
/// Tallest image drawn inline at its natural size, like a badge or icon.
const BADGE_MAX_HEIGHT: f32 = 48.0;

/// Where the images of a preview are read from.
#[derive(Clone)]
pub(in crate::files) enum ImageOrigin {
    /// The workspace, by path from the Markdown file's folder, and the web.
    /// `None` while the computer the workspace is on can't be asked.
    Workspace(Option<(WorkspaceFilesClient, String)>),
    /// The document's own file. What it names on the web is never loaded.
    Document(Arc<TextDocument>),
}

impl ImageOrigin {
    /// Reads and decodes the image that `document` names `source`.
    async fn load(
        self,
        document: String,
        source: String,
        http: Arc<dyn HttpClient>,
        executor: BackgroundExecutor,
    ) -> Result<MediaImage, String> {
        let (mime, bytes) = match self {
            Self::Document(document) => {
                return executor
                    .spawn(async move {
                        let bytes = document.image(&source).map_err(|e| e.to_string())?;
                        let mime = mime_of(&source);
                        let mut image =
                            decode_file_preview_image(mime, bytes, MAX_DOCUMENT_IMAGE_SIDE)
                                // Often a drawing in a format only Office can show.
                                .map_err(|_| "This picture can't be shown here.")?;
                        image.on_paper = true;
                        Ok(image)
                    })
                    .await;
            }
            Self::Workspace(_) if is_web(&source) => {
                // Fetched the way pull request images are: public HTTPS only.
                let url = crate::pull_request_media::web_image_url(&source)
                    .ok_or("Only public HTTPS images load here")?;
                let (mime, bytes) =
                    crate::pull_request_media::fetch_web_image(http, url.as_str()).await?;
                (mime.to_owned(), bytes)
            }
            Self::Workspace(files) => {
                let (client, checkout) = files.ok_or("Workspace image connection unavailable")?;
                let (path, _) = relative_target(&document, &source)
                    .ok_or("Image path is outside the workspace")?;
                client
                    .read_image(path, checkout)
                    .await
                    .map_err(|error| error.to_string())?
            }
        };
        executor
            .spawn(async move { decode_image(&mime, bytes) })
            .await
    }
}

fn is_web(source: &str) -> bool {
    source.starts_with("https://") || source.starts_with("http://")
}

impl MarkdownPreview {
    /// Matches the images to the tree, which has changed.
    pub(super) fn refresh_images(&mut self, cx: &mut Context<Self>) {
        let sources = image_sources(&self.tree);
        let current: HashSet<&str> = sources.iter().map(String::as_str).collect();
        self.image_loads
            .retain(|source, _| current.contains(source.as_str()));
        self.release_images(|source| !current.contains(source), cx);
        if matches!(self.images_from, ImageOrigin::Workspace(_)) {
            self.load_images(sources.into_iter().take(MAX_AHEAD), cx);
        }
    }

    /// Loads the images that are neither here nor on their way.
    pub(super) fn load_images(
        &mut self,
        sources: impl IntoIterator<Item = String>,
        cx: &mut Context<Self>,
    ) {
        for source in sources {
            if self.images.contains_key(&source)
                || self.image_loads.contains_key(&source)
                || matches!(self.images_from, ImageOrigin::Document(_)) && is_web(&source)
            {
                continue;
            }
            let executor = cx.background_executor().clone();
            let load = self.images_from.clone().load(
                self.path.clone(),
                source.clone(),
                cx.http_client(),
                executor.clone(),
            );
            let slots = self.image_slots.clone();
            let name = source.clone();
            let task = cx.spawn(async move |view, cx| {
                let _slot = slots.acquire_owned().await;
                let limit = Duration::from_secs(30);
                let result = within(limit, "Image preview timed out", &executor, load).await;
                let _ = view.update(cx, |view, cx| view.keep_image(name, result, cx));
            });
            self.image_loads.insert(source, task);
        }
    }

    fn keep_image(
        &mut self,
        source: String,
        result: Result<MediaImage, String>,
        cx: &mut Context<Self>,
    ) {
        self.image_loads.remove(&source);
        if result.as_ref().is_ok_and(|image| !self.has_room_for(image)) {
            if !self.drawn_images.contains(&source) {
                // It loads again once it is in view.
                return;
            }
            let drawn = std::mem::take(&mut self.drawn_images);
            self.release_images(|source| !drawn.contains(source), cx);
            self.drawn_images = drawn;
        }
        let result = self.admit_media(result);
        self.images.insert(source, result);
        self.media_dirty = true;
        self.list.remeasure_items(0..self.tree.len());
        cx.notify();
    }

    pub(super) fn release_images(&mut self, stale: impl Fn(&str) -> bool, cx: &mut App) {
        let released: Vec<_> = self
            .images
            .extract_if(|source, _| stale(source))
            .filter_map(|(_, result)| result.ok())
            .collect();
        release_media(released, cx);
        self.media_dirty = true;
    }

    /// Loads images again whose file changed: the one at `changed` or those
    /// in that folder, or all of them.
    pub(in crate::files) fn invalidate_images(
        &mut self,
        changed: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let is_stale = |source: &str| {
            changed.is_none_or(|changed| {
                relative_target(&self.path, source).is_some_and(|(path, _)| {
                    path == changed || path.starts_with(&format!("{changed}/"))
                })
            })
        };
        // A change can arrive before the first load has ended.
        let known = self.images.keys().chain(self.image_loads.keys());
        let stale: HashSet<String> = known.filter(|source| is_stale(source)).cloned().collect();
        if stale.is_empty() {
            return;
        }
        self.close_media_preview(cx);
        self.image_loads.retain(|source, _| !stale.contains(source));
        self.release_images(|source| stale.contains(source), cx);
        if !self.suspended {
            self.load_images(stale, cx);
        }
        self.list.remeasure_items(0..self.tree.len());
        cx.notify();
    }

    /// How loading an image went, and the memory all of them take.
    #[cfg(test)]
    pub(in crate::files) fn image_memory(
        &self,
        source: &str,
    ) -> (Option<Result<(), String>>, usize) {
        let state = self.images.get(source).cloned();
        let kept = self.images.values().flatten().map(|image| image.bytes);
        (state.map(|state| state.map(|_| ())), kept.sum())
    }

    /// Draws the images of the rows in this frame.
    pub(super) fn image_ui(&self, link: &LinkUi, dark: bool, cx: &Context<Self>) -> ImageUi {
        ImageUi {
            images: self.image_snapshot.clone(),
            link: link.clone(),
            owner: cx.weak_entity(),
            column: self.column_width,
            dark,
        }
    }
}

#[derive(Clone)]
pub(super) struct ImageUi {
    images: Rc<HashMap<String, Result<MediaImage, String>>>,
    link: LinkUi,
    owner: WeakEntity<MarkdownPreview>,
    /// The width there is to read in.
    column: f32,
    dark: bool,
}

impl ImageUi {
    /// The variant of `image` to draw: a `<picture>`'s dark source in dark
    /// appearances once it has loaded, the default image otherwise.
    fn state(&self, image: &InlineImage) -> Option<&Result<MediaImage, String>> {
        image
            .dark_source
            .as_ref()
            .filter(|_| self.dark)
            .and_then(|source| self.images.get(source))
            .filter(|state| state.is_ok())
            .or_else(|| self.images.get(&image.source))
    }

    /// Badges flow like text: loaded ones at their natural size, web ones
    /// still loading (or failed) as labels.
    pub fn flows_with_text(&self, image: &InlineImage) -> bool {
        match self.state(image) {
            Some(Ok(loaded)) => image.width.is_none() && image.height.is_none() && is_badge(loaded),
            _ => is_web(&image.source),
        }
    }

    pub fn element(&self, image: &InlineImage, id: SharedString, theme: &Theme) -> AnyElement {
        let loaded = match self.state(image) {
            Some(Ok(loaded)) => loaded,
            state => {
                let error = state.and_then(|state| state.as_ref().err());
                return self.unloaded(image, error, id, theme);
            }
        };
        let size = drawn_size(image, Some(loaded), self.column);
        let alt = if image.alt.is_empty() {
            image.source.clone()
        } else {
            image.alt.clone()
        };
        // A linked badge or icon is the link itself: too small for a corner
        // button or zooming.
        if let (Some((width, height)), Some(target)) = (size, &image.link)
            && height <= BADGE_MAX_HEIGHT
        {
            return div()
                .id(id)
                .flex_none()
                .w(px(width))
                .h(px(height))
                .max_w_full()
                .cursor_pointer()
                .role(gpui::Role::Link)
                .aria_label(alt)
                .when(loaded.on_paper, |el| el.bg(gpui::white()))
                .child(
                    gpui::img(loaded.image.clone())
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                )
                .on_click(self.follow(target))
                .into_any_element();
        }
        let group: SharedString = format!("{id}-group").into();
        div()
            .relative()
            .group(group.clone())
            .when_some(size, |el, (width, height)| {
                el.flex_none().w(px(width)).h(px(height)).max_w_full()
            })
            .when(size.is_none(), |el| el.w_full())
            .child(MarkdownPreview::media_element(
                loaded,
                id,
                alt,
                None,
                size.is_some(),
                self.owner.clone(),
            ))
            // A linked image keeps its click for the enlarged view; the link
            // sits in its corner on hover instead of a row of its own.
            .when_some(image.link.as_ref(), |el, target| {
                el.child(
                    crate::files::toolbar_button("markdown-image-link", "Open image link")
                        .absolute()
                        .top(px(4.0))
                        .right(px(4.0))
                        .bg(theme.surface_card)
                        .opacity(0.0)
                        .group_hover(group, |style| style.opacity(1.0))
                        .on_click(self.follow(target))
                        .child(
                            crate::icons::icon(crate::icons::ARROW_UP_RIGHT)
                                .size(px(crate::surface_chrome::ICON_SIZE))
                                .text_color(theme.text_muted),
                        ),
                )
            })
            .into_any_element()
    }

    /// What stands in for an image that is loading or can't be shown.
    fn unloaded(
        &self,
        image: &InlineImage,
        error: Option<&String>,
        id: SharedString,
        theme: &Theme,
    ) -> AnyElement {
        let alt = image.alt.trim();
        if is_web(&image.source) {
            // A compact label that opens the image's link, or the image.
            let label = if alt.is_empty() { &image.source } else { alt }.to_owned();
            return div()
                .id(id)
                .flex_none()
                .max_w_full()
                .px(px(8.0))
                .py(px(2.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(theme.border)
                .bg(theme.glass_hover())
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .truncate()
                .cursor_pointer()
                .hover(|style| style.text_color(theme.text))
                .role(gpui::Role::Link)
                .aria_label(label.clone())
                .child(SensitiveText::new(label))
                .on_click(self.follow(image.link.as_ref().unwrap_or(&image.source)))
                .into_any_element();
        }
        if error.is_none()
            && let Some((width, height)) = drawn_size(image, None, self.column)
        {
            // Holds the place, so what follows doesn't move.
            return div()
                .id(id)
                .flex_none()
                .w(px(width))
                .h(px(height))
                .max_w_full()
                .rounded(px(6.0))
                .bg(theme.glass_hover())
                .into_any_element();
        }
        let state = error.map_or("Loading image…", String::as_str);
        div()
            .id(id)
            .text_color(theme.text_muted)
            .child(SensitiveText::new(if alt.is_empty() {
                state.to_owned()
            } else {
                format!("{alt}: {state}")
            }))
            .into_any_element()
    }

    fn follow(
        &self,
        target: &str,
    ) -> impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut App) + use<> {
        let link = self.link.clone();
        let target = target.to_owned();
        move |_, window, cx| {
            render::activate_link(
                render::LinkTarget::new(&target, &target),
                render::LinkAction::Primary,
                Some(&link),
                window,
                cx,
            );
        }
    }
}

/// A loaded image small enough to flow with text when it declares no size.
fn is_badge(image: &MediaImage) -> bool {
    image.height <= BADGE_MAX_HEIGHT && image.width <= 8.0 * BADGE_MAX_HEIGHT
}

/// The size to draw an image at when that is known: the largest in its own
/// shape within the one the document gives it, or its own for a badge, shrunk
/// to fit the column.
///
/// The box gets both sides explicitly: a percentage width with an aspect
/// ratio measured the row at the picture's natural height, leaving a gap.
fn drawn_size(image: &InlineImage, loaded: Option<&MediaImage>, column: f32) -> Option<(f32, f32)> {
    let ratio = loaded.map(MediaImage::ratio);
    let side = |side: u32| side as f32;
    let (width, height) = match (image.width.map(side), image.height.map(side)) {
        (Some(width), Some(height)) => ratio.map_or((width, height), |ratio| {
            (width.min(height * ratio), height.min(width / ratio))
        }),
        (Some(width), None) => (width, width / ratio?),
        (None, Some(height)) => (height * ratio?, height),
        (None, None) => loaded
            .filter(|loaded| is_badge(loaded))
            .map(|loaded| (loaded.width, loaded.height))?,
    };
    let fit = (column / width).min(1.0);
    Some((width * fit, height * fit))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// The size of a picture in a column of 300 pixels.
    fn drawn(loaded: &MediaImage, width: Option<u32>, height: Option<u32>) -> Option<(f32, f32)> {
        let image = InlineImage {
            source: "chart".into(),
            alt: String::new(),
            title: String::new(),
            link: None,
            width,
            height,
            dark_source: None,
        };
        drawn_size(&image, Some(loaded), 300.0)
    }

    #[test]
    fn a_picture_keeps_its_shape_in_the_size_it_is_given() {
        let mut png = Cursor::new(Vec::new());
        image::RgbImage::new(300, 100)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let chart = decode_image("image/png", png.into_inner()).unwrap();
        // Word rounds sizes, and gives the size of the part it shows.
        assert_eq!(drawn(&chart, Some(192), Some(60)), Some((180.0, 60.0)));
        assert_eq!(drawn(&chart, Some(60), Some(192)), Some((60.0, 20.0)));
        assert_eq!(drawn(&chart, Some(600), Some(200)), Some((300.0, 100.0)));
        assert_eq!(drawn(&chart, None, Some(50)), Some((150.0, 50.0)));
        assert_eq!(drawn(&chart, None, None), None);
    }

    #[test]
    fn an_svg_keeps_its_shape_whatever_size_it_gives_itself() {
        let svg = |width, height| {
            let source = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}"/>"#
            );
            decode_image("image/svg+xml", source.into_bytes()).unwrap()
        };
        let dot = svg("0.5", "0.5");
        assert_eq!(drawn(&dot, Some(100), Some(100)), Some((100.0, 100.0)));
        let dash = svg("0.5", "0.25");
        assert_eq!(drawn(&dash, Some(100), None), Some((100.0, 50.0)));
        // The shapes of these can't be written as a number.
        let thread = svg("1e-30", "1e30");
        assert_eq!(drawn(&thread, Some(1), None), Some((1.0, 4096.0)));
        let horizon = svg("3e38", "1e-30");
        let height = 300.0 / 4096.0;
        assert_eq!(drawn(&horizon, None, Some(1)), Some((300.0, height)));
    }
}
