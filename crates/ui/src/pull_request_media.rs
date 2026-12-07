//! GitHub description media is opt-in; transcript Markdown keeps its existing policy.
use std::{cell::RefCell, rc::Rc};

use crate::tooltip::TooltipExt as _;

use gpui::{AnyElement, IntoElement, SharedString, div, prelude::*, px};
use html5ever::tokenizer::{BufferQueue, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer};
use pulldown_cmark::{Event, Options, Parser};

use crate::{
    markdown::{self, BlockTree, parser::InlineImage, render::MediaUi},
    theme::Theme,
};

#[derive(Default)]
struct DescriptionHtml {
    text: RefCell<String>,
    hidden: RefCell<Option<String>>,
    /// A `<details>` opened and its `<summary>` hasn't come yet.
    awaiting_summary: std::cell::Cell<bool>,
    /// Inside `<picture>`: the source its dark appearance uses.
    dark_source: RefCell<Option<String>>,
    /// Where the last image's Markdown ended, to tell whether the output
    /// ends with one (with or without hints).
    image_end: std::cell::Cell<Option<usize>>,
}

/// Starts an image title carrying HTML hints: `width;height;dark source`.
/// [`apply_image_hints`] moves them onto the image after parsing.
const IMAGE_HINT: char = '\u{F8F2}';

impl DescriptionHtml {
    /// A `<details>` without a `<summary>` reads "Details", as on GitHub.
    fn settle_summary(&self, out: &mut String) {
        if self.awaiting_summary.replace(false) {
            out.push_str("Details\n\n");
        }
    }
}

impl TokenSink for DescriptionHtml {
    type Handle = ();

    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
        let mut out = self.text.borrow_mut();
        match token {
            Token::TagToken(tag) => {
                let name = tag.name.as_ref();
                if let Some(hidden) = self.hidden.borrow().as_ref() {
                    if tag.kind != TagKind::EndTag || name != hidden {
                        return TokenSinkResult::Continue;
                    }
                }
                if matches!(name, "script" | "style" | "iframe") {
                    *self.hidden.borrow_mut() =
                        (tag.kind == TagKind::StartTag).then(|| name.to_owned());
                    return TokenSinkResult::Continue;
                }
                if name == "details" {
                    // Markers the Markdown parse folds into a collapsible
                    // section (`fold_details`).
                    self.settle_summary(&mut out);
                    if tag.kind == TagKind::StartTag {
                        out.push_str(&format!("\n\n{} ", markdown::parser::DETAILS_OPEN));
                        self.awaiting_summary.set(true);
                    } else {
                        out.push_str(&format!("\n\n{}\n\n", markdown::parser::DETAILS_CLOSE));
                    }
                    return TokenSinkResult::Continue;
                }
                if name == "summary" {
                    // Marked, so the summary stays with its section even
                    // when blank lines split it off.
                    if tag.kind == TagKind::StartTag {
                        self.awaiting_summary.set(false);
                        out.push(markdown::parser::DETAILS_SUMMARY_START);
                    } else {
                        out.push(markdown::parser::DETAILS_SUMMARY_END);
                        out.push_str("\n\n");
                    }
                    return TokenSinkResult::Continue;
                }
                self.settle_summary(&mut out);
                let attr = |key: &str| {
                    tag.attrs
                        .iter()
                        .find(|a| a.name.local.as_ref() == key)
                        .map(|a| a.value.as_ref())
                        .unwrap_or("")
                };
                if name == "picture" && tag.kind == TagKind::EndTag {
                    *self.dark_source.borrow_mut() = None;
                } else if name == "source" && tag.kind == TagKind::StartTag {
                    // `<source media="(prefers-color-scheme: dark)" srcset="…">`
                    if attr("media").contains("dark") {
                        let first = attr("srcset").split([' ', ',']).next().unwrap_or("");
                        if !first.is_empty() {
                            *self.dark_source.borrow_mut() = Some(first.to_owned());
                        }
                    }
                } else if name == "img" && tag.kind == TagKind::StartTag {
                    let src = attr("src").replace('<', "%3C").replace('>', "%3E");
                    let alt = attr("alt")
                        .replace('\\', "\\\\")
                        .replace('[', "\\[")
                        .replace(']', "\\]")
                        .replace(['\r', '\n'], " ");
                    let size = |key: &str| {
                        attr(key)
                            .trim_end_matches("px")
                            .parse::<u32>()
                            .ok()
                            .filter(|n| (1..=4096).contains(n))
                    };
                    let (width, height) = (size("width"), size("height"));
                    let dark = self.dark_source.borrow().clone().unwrap_or_default();
                    let hint = if width.is_some() || height.is_some() || !dark.is_empty() {
                        format!(
                            " \"{IMAGE_HINT}{};{};{}\"",
                            width.map(|n| n.to_string()).unwrap_or_default(),
                            height.map(|n| n.to_string()).unwrap_or_default(),
                            dark.replace(['"', '\\'], "")
                        )
                    } else {
                        String::new()
                    };
                    if !src.is_empty() {
                        out.push_str(&format!("![{alt}](<{src}>{hint})"));
                        self.image_end.set(Some(out.len()));
                    }
                } else if matches!(name, "p" | "div" | "br") {
                    out.push_str("\n\n");
                }
            }
            Token::CharacterTokens(text) if self.hidden.borrow().is_none() => {
                if !text.trim().is_empty() {
                    self.settle_summary(&mut out);
                }
                out.push_str(&text)
            }
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

/// Convert HTML tokens only: tags in inline code and fenced examples remain literal.
/// No DOM, scripts, styles, or event-handler attributes are executed.
fn description_markdown(source: &str) -> String {
    let mut ranges: Vec<std::ops::Range<usize>> = Vec::new();
    for (event, range) in Parser::new_ext(source, Options::all()).into_offset_iter() {
        if matches!(event, Event::Html(_) | Event::InlineHtml(_)) {
            if let Some(last) = ranges.last_mut().filter(|last| last.end == range.start) {
                last.end = range.end;
            } else {
                ranges.push(range);
            }
        }
    }
    let mut result = String::with_capacity(source.len());
    let mut end = 0;
    for range in ranges {
        result.push_str(&source[end..range.start]);
        let input = BufferQueue::default();
        input.push_back(source[range.clone()].into());
        let tokenizer = Tokenizer::new(DescriptionHtml::default(), Default::default());
        let _ = tokenizer.feed(&input);
        tokenizer.end();
        let converted = tokenizer.sink.text.borrow();
        result.push_str(&converted);
        // An image renders as its own block, so the line break after it
        // would otherwise open the next line with a space.
        let ends_with_image = tokenizer.sink.image_end.get() == Some(converted.len());
        if ends_with_image && source[range.end..].starts_with(['\r', '\n']) {
            result.push_str("\n\n");
        }
        end = range.end;
    }
    result.push_str(&source[end..]);
    result
}

pub(super) fn parse_description(source: &str) -> BlockTree {
    let mut tree =
        markdown::parser::fold_details(markdown::parse_full(&description_markdown(source)));
    apply_image_hints(&mut tree);
    tree
}

/// Move the HTML hints [`DescriptionHtml`] wrote into image titles onto the
/// images: display size and the dark appearance's source.
fn apply_image_hints(tree: &mut BlockTree) {
    use markdown::parser::{Block, InlineRun};
    fn runs(runs: &mut [InlineRun]) {
        for run in runs {
            let Some(image) = run.style.image.as_mut() else {
                continue;
            };
            let Some(hint) = image.title.strip_prefix(IMAGE_HINT) else {
                continue;
            };
            let mut parts = hint.splitn(3, ';');
            image.width = parts.next().and_then(|n| n.parse().ok());
            image.height = parts.next().and_then(|n| n.parse().ok());
            image.dark_source = parts.next().filter(|s| !s.is_empty()).map(str::to_owned);
            image.title.clear();
        }
    }
    fn visit(block: &mut Block) {
        match block {
            Block::Paragraph { runs: r } | Block::Heading { runs: r, .. } => runs(r),
            Block::Table { header, rows, .. } => {
                header.iter_mut().for_each(|cell| runs(cell));
                rows.iter_mut().flatten().for_each(|cell| runs(cell));
            }
            Block::BlockQuote { children } | Block::Callout { children, .. } => {
                children.iter_mut().for_each(visit)
            }
            Block::Details {
                summary, children, ..
            } => {
                runs(summary);
                children.iter_mut().for_each(visit)
            }
            Block::List { items, .. } => items.iter_mut().flatten().for_each(visit),
            Block::CodeBlock { .. } | Block::Rule => {}
        }
    }
    // A fresh parse owns its blocks, so this never copies.
    for top in &mut tree.blocks {
        visit(&mut std::sync::Arc::make_mut(top).block);
    }
}

/// The URL an image draws from: a `<picture>`'s dark variant in dark
/// appearances, falling back to the default image when that can't load.
fn shown_image_url(image: &InlineImage, dark: bool, pr_url: &str) -> Option<url::Url> {
    image
        .dark_source
        .as_deref()
        .filter(|_| dark)
        .and_then(|source| image_url(source, pr_url))
        .or_else(|| image_url(&image.source, pr_url))
}

fn image_url(source: &str, pr_url: &str) -> Option<url::Url> {
    let mut url = if source.starts_with('/') {
        url::Url::parse(pr_url).ok()?.join(source).ok()?
    } else {
        url::Url::parse(source).ok()?
    };
    if !crate::asset_http::public_https(&url) {
        return None;
    }
    // GitHub's file viewer serves HTML; load its raw image instead.
    if url.host_str() == Some("github.com") {
        let path = url.path().to_owned();
        let parts: Vec<_> = path.split('/').collect();
        if parts.len() > 5 && parts[3] == "blob" {
            url.set_path(&format!(
                "/{}/{}/{}",
                parts[1],
                parts[2],
                parts[4..].join("/")
            ));
            url.set_host(Some("raw.githubusercontent.com")).ok()?;
        }
    }
    Some(url)
}

/// GitHub serves the image itself. Anything else is another party's server,
/// which would learn who opened the pull request and when.
fn github_hosted(url: &url::Url) -> bool {
    url.host_str().is_some_and(|host| {
        host == "github.com"
            || host.ends_with(".githubusercontent.com")
            || host.ends_with(".githubassets.com")
    })
}

fn placeholder(label: String, theme: &Theme) -> AnyElement {
    div()
        .w_full()
        .min_h(px(80.0))
        .p(px(16.0))
        .rounded(px(8.0))
        .bg(theme.glass_hover())
        .text_size(px(12.0))
        .text_color(theme.text_muted)
        .child(label)
        .into_any_element()
}

/// Images in pull request text, which anyone can write: fetched through the
/// app's guarded HTTP client (HTTPS to public addresses, 16 MiB) and decoded
/// with the app's bounded decoder — 4096 px per side, 64 MiB of decoder
/// memory, one frame of an animation, SVG with external references removed.
/// GPUI's own image loader decodes without limits, so a few-KB image could
/// otherwise exhaust memory. At most four load at once.
struct PrImageLoader;

/// Largest image body read; the transport enforces the same cap.
const PR_IMAGE_MAX_BYTES: u64 = 16 * 1024 * 1024;

fn pr_image_slots() -> &'static tokio::sync::Semaphore {
    static SLOTS: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    SLOTS.get_or_init(|| tokio::sync::Semaphore::new(4))
}

/// SVG by declared type or by content; everything else decodes as raster.
fn pr_image_mime(content_type: Option<&str>, bytes: &[u8]) -> &'static str {
    let declared_svg = content_type.is_some_and(|value| value.starts_with("image/svg+xml"));
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]).to_ascii_lowercase();
    if declared_svg || (image::guess_format(bytes).is_err() && head.contains("<svg")) {
        "image/svg+xml"
    } else {
        "image/png"
    }
}

/// A loaded PR image: the bounded still, and its frames when it's an
/// animation that fits the budget.
#[derive(Clone)]
struct PrImage {
    media: crate::image_media::MediaImage,
    animation: Option<std::sync::Arc<gpui::RenderImage>>,
}

/// Most frames and pixels (all frames together) an animation may decode to:
/// about 48 MiB as BGRA. Anything larger shows its first frame.
const ANIMATION_MAX_FRAMES: usize = 240;
const ANIMATION_MAX_PIXELS: u64 = 12 * 1024 * 1024;

/// A GIF's frames for GPUI, within the budget above; `None` for a still,
/// or one too large to animate.
fn gif_animation(bytes: &[u8]) -> Option<std::sync::Arc<gpui::RenderImage>> {
    use image::AnimationDecoder as _;
    if image::guess_format(bytes).ok()? != image::ImageFormat::Gif {
        return None;
    }
    let mut decoder = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(bytes)).ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(64 * 1024 * 1024);
    image::ImageDecoder::set_limits(&mut decoder, limits).ok()?;
    let mut frames = Vec::new();
    let mut pixels = 0u64;
    for frame in decoder.into_frames().take(ANIMATION_MAX_FRAMES + 1) {
        let mut frame = frame.ok()?;
        let buffer = frame.buffer();
        pixels += u64::from(buffer.width()) * u64::from(buffer.height());
        if frames.len() == ANIMATION_MAX_FRAMES || pixels > ANIMATION_MAX_PIXELS {
            return None;
        }
        // GPUI paints BGRA.
        for pixel in frame.buffer_mut().chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        frames.push(frame);
    }
    (frames.len() > 1).then(|| std::sync::Arc::new(gpui::RenderImage::new(frames)))
}

impl gpui::Asset for PrImageLoader {
    type Source = SharedString;
    type Output = Result<PrImage, SharedString>;

    fn load(
        source: Self::Source,
        cx: &mut gpui::App,
    ) -> impl std::future::Future<Output = Self::Output> + Send + 'static {
        let client = cx.http_client();
        async move {
            use futures::AsyncReadExt as _;
            let _slot = pr_image_slots()
                .acquire()
                .await
                .map_err(|_| SharedString::from("image loading stopped"))?;
            let mut response = fetch_pr_image(client, source.as_ref())
                .await
                .map_err(SharedString::from)?;
            if !response.status().is_success() {
                return Err(format!("image request failed: {}", response.status()).into());
            }
            let content_type = response
                .headers()
                .get("content-type")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            let mut bytes = Vec::new();
            response
                .body_mut()
                .take(PR_IMAGE_MAX_BYTES + 1)
                .read_to_end(&mut bytes)
                .await
                .map_err(|error| SharedString::from(error.to_string()))?;
            if bytes.len() as u64 > PR_IMAGE_MAX_BYTES {
                return Err("image is too large to preview".into());
            }
            let mime = pr_image_mime(content_type.as_deref(), &bytes);
            let animation = gif_animation(&bytes);
            let media =
                crate::image_media::decode_image(mime, bytes).map_err(SharedString::from)?;
            Ok(PrImage { media, animation })
        }
    }
}

/// GPUI's Img resolves percentage width + auto height to the source pixel height.
/// Measure both dimensions together, then give Img explicit pixel dimensions.
struct PreviewImage {
    source: SharedString,
    id: SharedString,
    alt: String,
    theme: Theme,
    /// The size the HTML asked for, kept within the column.
    declared: Option<gpui::Size<gpui::Pixels>>,
}

impl IntoElement for PreviewImage {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl gpui::Element for PreviewImage {
    type RequestLayoutState = Option<Result<PrImage, SharedString>>;
    type PrepaintState = AnyElement;

    fn id(&self) -> Option<gpui::ElementId> {
        Some(self.id.clone().into())
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut gpui::Window,
        cx: &mut gpui::App,
    ) -> (gpui::LayoutId, Self::RequestLayoutState) {
        let data = window.use_asset::<PrImageLoader>(&self.source, cx);
        let loaded = data
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .map(|image| gpui::size(px(image.media.width), px(image.media.height)));
        // A declared size wins; one side declared keeps the image's shape.
        let natural = match (self.declared, loaded) {
            (Some(declared), Some(loaded)) if declared.width == px(0.0) => Some(gpui::size(
                loaded.width * (declared.height / loaded.height.max(px(1.0))),
                declared.height,
            )),
            (Some(declared), Some(loaded)) if declared.height == px(0.0) => Some(gpui::size(
                declared.width,
                loaded.height * (declared.width / loaded.width.max(px(1.0))),
            )),
            (Some(declared), _) if declared.width > px(0.0) && declared.height > px(0.0) => {
                Some(declared)
            }
            // Until it loads, a one-sided size holds a square.
            (Some(declared), None) => {
                let side = declared.width.max(declared.height);
                Some(gpui::size(side, side))
            }
            (_, loaded) => loaded,
        };
        let mut style = gpui::Style::default();
        style.size.width = gpui::relative(1.0).into();
        style.min_size.width = px(0.0).into();
        if let Some(natural) = natural {
            style.max_size.width = natural.width.into();
        }
        let layout = window.request_measured_layout(style, move |known, available, _, _| {
            let width = known
                .width
                .or(match available.width {
                    gpui::AvailableSpace::Definite(width) => Some(width),
                    _ => None,
                })
                .unwrap_or(px(320.0));
            if let Some(natural) = natural {
                let scale = (f32::from(width) / f32::from(natural.width).max(1.0)).min(1.0);
                gpui::size(natural.width * scale, natural.height * scale)
            } else {
                gpui::size(width, px(80.0))
            }
        });
        (layout, data)
    }

    fn prepaint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: gpui::Bounds<gpui::Pixels>,
        data: &mut Self::RequestLayoutState,
        window: &mut gpui::Window,
        cx: &mut gpui::App,
    ) -> AnyElement {
        // Icons and badges sit bare; pictures get a frame.
        let framed = self.declared.is_none_or(|size| size.height > px(48.0));
        let mut child = match data {
            Some(Ok(image)) => match &image.animation {
                Some(frames) => gpui::img(frames.clone()),
                None => gpui::img(image.media.image.clone()),
            }
            .id(self.id.clone())
            .debug_selector(|| "pr-description-image".into())
            .w(bounds.size.width)
            .h(bounds.size.height)
            .when(framed, |el| {
                el.rounded(px(8.0))
                    .border_1()
                    .border_color(crate::theme::hairline(0.1))
            })
            .object_fit(gpui::ObjectFit::Contain)
            .into_any_element(),
            Some(Err(_)) => div()
                .debug_selector(|| "pr-description-image-error".into())
                .w(bounds.size.width)
                .child(placeholder(
                    format!("{} · Couldn’t load image. Open in browser ↗", self.alt),
                    &self.theme,
                ))
                .into_any_element(),
            None if !framed => div().into_any_element(),
            None => placeholder("Loading image…".into(), &self.theme),
        };
        child.prepaint_as_root(
            bounds.origin,
            bounds.size.map(gpui::AvailableSpace::Definite),
            window,
            cx,
        );
        child
    }

    fn paint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: gpui::Bounds<gpui::Pixels>,
        _: &mut Self::RequestLayoutState,
        child: &mut AnyElement,
        window: &mut gpui::Window,
        cx: &mut gpui::App,
    ) {
        child.paint(window, cx);
    }
}

/// Hosts the reader chose to load images from, for this run of the app.
/// Image requests run off the main thread and check their redirects here.
static ALLOWED_IMAGE_HOSTS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashSet<String>>,
> = std::sync::LazyLock::new(Default::default);

fn image_host_allowed(host: &str) -> bool {
    ALLOWED_IMAGE_HOSTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains(host)
}

fn allow_image_host(host: &str) {
    ALLOWED_IMAGE_HOSTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(host.to_owned());
}

/// Most redirects an image request follows.
const PR_IMAGE_MAX_REDIRECTS: usize = 5;

/// GET an image shown inline in pull request text. Redirects are followed
/// here rather than by the transport, so every hop goes only to a host that
/// would load inline anyway: GitHub's, or one the reader approved.
pub(super) async fn fetch_pr_image(
    client: std::sync::Arc<dyn gpui::http_client::HttpClient>,
    source: &str,
) -> Result<gpui::http_client::Response<gpui::http_client::AsyncBody>, String> {
    let mut url = url::Url::parse(source).map_err(|error| error.to_string())?;
    for _ in 0..=PR_IMAGE_MAX_REDIRECTS {
        let response = client
            .get(url.as_str(), ().into(), false)
            .await
            .map_err(|error| error.to_string())?;
        if !response.status().is_redirection() {
            return Ok(response);
        }
        let next = response
            .headers()
            .get("location")
            .and_then(|location| location.to_str().ok())
            .and_then(|location| url.join(location).ok())
            .ok_or("image redirect without a destination")?;
        let host = next.host_str().unwrap_or_default();
        if !(github_hosted(&next) || image_host_allowed(host)) {
            return Err(format!(
                "image redirects to {host}, which isn't approved for images"
            ));
        }
        url = next;
    }
    Err("too many image redirects".into())
}

pub(super) fn media(
    pr_url: &str,
    open: Rc<dyn Fn(&str, &mut gpui::Window, &mut gpui::App)>,
) -> MediaUi {
    let pr_url = pr_url.to_owned();
    MediaUi {
        diagram: None,
        image: image_renderer(move |image, id, theme| {
            let Some(source) = shown_image_url(image, theme.appearance.is_dark(), &pr_url) else {
                return placeholder(
                    "Image unavailable here. Open the pull request in your browser to see it."
                        .into(),
                    theme,
                );
            };
            let alt = if image.alt.is_empty() {
                "Image".to_owned()
            } else {
                image.alt.clone()
            };
            let declared = (image.width.is_some() || image.height.is_some()).then(|| {
                gpui::size(
                    px(image.width.unwrap_or(0) as f32),
                    px(image.height.unwrap_or(0) as f32),
                )
            });
            // Icons and badges: drawn at their size, inline with text.
            let small = declared.is_some_and(|size| {
                size.height.max(size.width) <= px(48.0) && size.height <= px(48.0)
            });
            let host = source.host_str().unwrap_or_default().to_owned();
            let inline = github_hosted(&source) || image_host_allowed(&host);
            let source = String::from(source);
            let tile_selector = format!("pr-image-tile-{id}");
            if !inline {
                // Another party's server learns who looked: load only when
                // asked, then every image from it for the rest of the run.
                let load_host = host.clone();
                let tile = div()
                    .id(id.clone())
                    .debug_selector(move || tile_selector.clone())
                    .role(gpui::Role::Button)
                    .tab_index(0)
                    .cursor_pointer()
                    .aria_label(format!("Load images from {host}: {alt}"))
                    .tip(format!("Load images from {host}"))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        allow_image_host(&load_host);
                        window.refresh();
                    });
                return if small {
                    // The alt text stands in; a bare icon gets a small
                    // image glyph, so there's always something to click.
                    tile.flex_none()
                        .rounded(px(4.0))
                        .bg(theme.glass_hover())
                        .when(!image.alt.is_empty(), |el| {
                            el.px(px(6.0))
                                .text_size(crate::typography::text_xs())
                                .text_color(theme.text_muted)
                                .child(image.alt.clone())
                        })
                        .when(image.alt.is_empty(), |el| {
                            el.size(px(18.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    crate::icons::icon(crate::icons::GALLERY)
                                        .size(px(12.0))
                                        .text_color(theme.text_muted),
                                )
                        })
                        .into_any_element()
                } else {
                    tile.w_full()
                        .min_w_0()
                        .my(px(4.0))
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded(px(6.0))
                        .bg(theme.glass_hover())
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .text_size(crate::typography::text_xs())
                        .text_color(theme.text_muted)
                        .child(
                            crate::icons::icon(crate::icons::GALLERY)
                                .size(px(13.0))
                                .flex_none()
                                .text_color(theme.text_muted),
                        )
                        .child(div().min_w_0().flex_1().truncate().child(alt))
                        .child(
                            div()
                                .flex_none()
                                .text_color(theme.text)
                                .child(format!("Load from {host}")),
                        )
                        .into_any_element()
                };
            }
            div()
                .id(id.clone())
                .debug_selector(move || tile_selector.clone())
                .when(small, |el| el.flex_none())
                .when(!small, |el| {
                    el.w_full().min_w_0().my(px(8.0)).rounded(px(8.0))
                })
                .flex()
                .justify_start()
                .overflow_hidden()
                .role(gpui::Role::Button)
                .tab_index(0)
                .focus_visible(|style| style.border_2().border_color(theme.accent))
                .cursor_pointer()
                .aria_label(format!("Open image: {alt}"))
                .on_click({
                    let source = source.clone();
                    let open = open.clone();
                    move |_, window, cx| {
                        cx.stop_propagation();
                        // A failed inline image offers the browser instead.
                        if matches!(
                            window.get_asset::<PrImageLoader>(
                                &SharedString::from(source.clone()),
                                cx
                            ),
                            Some(Err(_))
                        ) {
                            cx.open_url(&source);
                        } else {
                            open(&source, window, cx);
                        }
                    }
                })
                .child(PreviewImage {
                    source: source.into(),
                    id: format!("{id}-image").into(),
                    alt,
                    theme: theme.clone(),
                    declared,
                })
                .into_any_element()
        }),
    }
}

/// Types the image closure for [`MediaUi::image`].
fn image_renderer(
    render: impl Fn(&InlineImage, SharedString, &Theme) -> AnyElement + 'static,
) -> Option<Rc<dyn Fn(&InlineImage, SharedString, &Theme) -> AnyElement>> {
    Some(Rc::new(render))
}

fn image_only_table(rows: &[Vec<Vec<markdown::parser::InlineRun>>]) -> bool {
    let mut has_image = false;
    for run in rows.iter().flatten().flatten() {
        if let Some(image) = &run.style.image {
            if image.link.is_some() {
                return false;
            }
            has_image = true;
        } else if !run.text.trim().is_empty() {
            return false;
        }
    }
    has_image
}

fn compact_images(runs: &mut Vec<markdown::parser::InlineRun>) {
    let has_text = runs
        .iter()
        .any(|run| run.style.image.is_none() && !run.text.trim().is_empty());
    runs.retain_mut(|run| {
        let Some(image) = run.style.image.take() else {
            return true;
        };
        run.style.link = image.link;
        if run.text.trim().is_empty() || (has_text && run.style.link.is_none()) {
            if run.style.link.is_none() {
                return false;
            }
            if run.text.trim().is_empty() {
                run.text = "Image".into();
            }
        }
        true
    });
}

pub(super) fn feedback_preview(body: &BlockTree) -> BlockTree {
    use markdown::parser::Block;
    let mut preview = BlockTree {
        blocks: body.blocks.iter().take(2).cloned().collect(),
    };
    for block in &mut preview.blocks {
        match &mut std::sync::Arc::make_mut(block).block {
            Block::Paragraph { runs } | Block::Heading { runs, .. } => compact_images(runs),
            Block::Table { header, rows, .. } => {
                rows.truncate(2);
                for cell in header.iter_mut().chain(rows.iter_mut().flatten()) {
                    compact_images(cell);
                }
            }
            _ => {}
        }
    }
    preview
}

/// Screenshot tables become wrapping media cards instead of tall table cells.
/// Ordinary data tables retain their Markdown layout and reading order.
pub(super) fn render_description(
    body: &BlockTree,
    options: &markdown::render::RenderOptions,
    theme: &Theme,
    window: &mut gpui::Window,
    prominent_headings: bool,
) -> AnyElement {
    use markdown::parser::{Block, InlineRun};
    let image_ui = options.media.as_ref().and_then(|media| media.image.clone());
    let mut output = div().w_full().min_w_0().flex().flex_col().gap(px(8.0));
    for (block_index, block) in body.blocks.iter().enumerate() {
        if let Block::Paragraph { runs } = &block.block
            && runs.iter().any(|run| run.style.image.is_some())
            && runs
                .iter()
                .all(|run| run.style.image.is_some() || run.text.trim().is_empty())
            && let Some(image_ui) = &image_ui
        {
            let images = div().w_full().min_w_0().flex().flex_col().children(
                runs.iter().enumerate().filter_map(|(index, run)| {
                    let image = run.style.image.as_ref()?;
                    let id = format!("{}-image-{block_index}-{index}", options.row_key);
                    Some(image_ui(image, id.into(), theme))
                }),
            );
            output = output.child(images);
            continue;
        }
        let cells: Option<Vec<Vec<InlineRun>>> = match &block.block {
            Block::Table { header, rows, .. } if image_only_table(rows) => Some(
                rows.iter()
                    .flat_map(|row| {
                        row.iter().enumerate().map(|(column, cell)| {
                            let mut runs = header.get(column).cloned().unwrap_or_default();
                            runs.extend(cell.clone());
                            runs
                        })
                    })
                    .collect(),
            ),
            _ => None,
        };
        if let (Some(cells), Some(image_ui)) = (cells, &image_ui) {
            let mut grid = div().w_full().min_w_0().flex().flex_wrap().gap(px(12.0));
            for (cell_index, runs) in cells.into_iter().enumerate() {
                let mut card = div()
                    .flex_basis(px(240.0))
                    .flex_grow(1.0)
                    .min_w_0()
                    .max_w_full();
                let label = runs
                    .iter()
                    .filter(|run| run.style.image.is_none())
                    .map(|run| run.text.as_str())
                    .collect::<String>();
                if !label.trim().is_empty() {
                    card = card.child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .child(label),
                    );
                }
                for (index, run) in runs.iter().enumerate() {
                    if let Some(image) = &run.style.image {
                        let id = format!(
                            "{}-gallery-{block_index}-{cell_index}-{index}",
                            options.row_key
                        );
                        card = card.child(image_ui(image, id.into(), theme));
                    }
                }
                grid = grid.child(card);
            }
            output = output.child(grid);
        } else {
            let mut scoped = options.clone();
            scoped.row_key = format!("{}-block-{block_index}", options.row_key).into();
            if let Block::Heading { level, runs } = &block.block {
                let metrics = match (prominent_headings, level) {
                    (true, 1) => (20.0, 28.0),
                    (true, 2) => (18.0, 26.0),
                    (true, _) => (16.0, 24.0),
                    (false, 1) => (16.0, 23.0),
                    (false, 2) => (15.0, 22.0),
                    (false, _) => (14.0, 21.0),
                };
                output = output.child(markdown::render::render_heading_with_metrics(
                    runs, metrics, &scoped, theme,
                ));
                continue;
            }
            let mut rendered_block = block.clone();
            if let Block::Table { header, rows, .. } =
                &mut std::sync::Arc::make_mut(&mut rendered_block).block
            {
                for cell in header.iter_mut().chain(rows.iter_mut().flatten()) {
                    compact_images(cell);
                }
            }
            let is_table = matches!(&rendered_block.block, Block::Table { .. });
            let rendered = markdown::render::render_tree(
                &BlockTree {
                    blocks: vec![rendered_block],
                },
                &scoped,
                theme,
                window,
                &|_| None,
            );
            output = if is_table {
                output.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(theme.border)
                        .overflow_hidden()
                        .child(rendered),
                )
            } else {
                output.child(rendered)
            };
        }
    }
    output.into_any_element()
}

pub(super) fn avatar(login: &str, id: SharedString, size: f32, theme: &Theme) -> AnyElement {
    avatar_with_url(login, None, id, size, theme)
}

pub(super) fn avatar_with_url(
    login: &str,
    avatar_url: Option<&str>,
    id: SharedString,
    size: f32,
    theme: &Theme,
) -> AnyElement {
    let initial = login
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".into());
    let fallback_theme = theme.clone();
    let fallback = move || {
        div()
            .size(px(size))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(fallback_theme.glass_hover())
            .text_color(fallback_theme.text_muted)
            .text_size(px(size * 0.5))
            .child(initial.clone())
            .into_any_element()
    };
    let Some(url) = avatar_url.and_then(trusted_avatar_url) else {
        return fallback();
    };
    div()
        .id(id.clone())
        .size(px(size))
        .flex_none()
        .rounded_full()
        .overflow_hidden()
        .child(
            gpui::img(SharedString::from(url.to_string()))
                .id(id)
                .size(px(size))
                .rounded_full()
                .object_fit(gpui::ObjectFit::Cover)
                .with_loading(fallback.clone())
                .with_fallback(fallback),
        )
        .into_any_element()
}

fn trusted_avatar_url(value: &str) -> Option<String> {
    let url = url::Url::parse(value).ok()?;
    let host = url.host_str()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || !(host == "avatars.githubusercontent.com"
            || matches!(
                host,
                "avatars0.githubusercontent.com"
                    | "avatars1.githubusercontent.com"
                    | "avatars2.githubusercontent.com"
                    | "avatars3.githubusercontent.com"
            ))
    {
        return None;
    }
    Some(url.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avatar_urls_only_allow_github_avatar_hosts() {
        assert!(trusted_avatar_url("https://avatars.githubusercontent.com/u/123?v=4").is_some());
        assert!(trusted_avatar_url("https://avatars1.githubusercontent.com/in/123").is_some());
        for url in [
            "https://github.com/app%2Fvorflux.png",
            "https://avatars.githubusercontent.com.evil.test/u/1",
            "http://avatars.githubusercontent.com/u/1",
            "https://user@avatars.githubusercontent.com/u/1",
            "https://avatars.githubusercontent.com:444/u/1",
            "not a url",
        ] {
            assert!(trusted_avatar_url(url).is_none(), "{url}");
        }
    }

    #[test]
    fn pull_request_image_urls_only_load_web_media_and_normalize_github_blobs() {
        let pr = "https://github.com/owner/repo/pull/1";
        assert_eq!(
            image_url("/user-attachments/assets/abc", pr)
                .unwrap()
                .as_str(),
            "https://github.com/user-attachments/assets/abc"
        );
        assert_eq!(
            image_url("https://github.com/o/r/blob/main/image.png", pr)
                .unwrap()
                .as_str(),
            "https://raw.githubusercontent.com/o/r/main/image.png"
        );
        for source in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:image/svg+xml,test",
            "https://name:pass@example.com/a",
            "http://example.com/a.png",
            "https://192.168.1.10/a.png",
            "relative.png",
        ] {
            assert!(image_url(source, pr).is_none(), "{source}");
        }
    }

    /// An image host the reader approved can't hand the request on to one
    /// they didn't: the redirect stops before its destination is asked.
    #[test]
    fn image_redirects_stop_at_hosts_the_reader_has_not_approved() {
        use gpui::http_client::{FakeHttpClient, Response};
        use std::sync::{Arc, Mutex};
        let requested = Arc::new(Mutex::new(Vec::<String>::new()));
        let log = requested.clone();
        let client = FakeHttpClient::create(move |request| {
            log.lock().unwrap().push(request.uri().to_string());
            let location = match request.uri().path() {
                "/tracker" => Some("https://tracker.example/pixel.png"),
                "/mirror" => Some("https://redirect-approved.example/a.png"),
                "/attachment" => Some("https://private-user-images.githubusercontent.com/a.png"),
                _ => None,
            };
            async move {
                Ok(match location {
                    Some(location) => Response::builder()
                        .status(302)
                        .header("location", location)
                        .body(Default::default())?,
                    None => Response::builder().status(200).body(Default::default())?,
                })
            }
        });
        let fetch = |source: &str| {
            futures::executor::block_on(fetch_pr_image(client.clone(), source)).map(|r| r.status())
        };
        let refused = fetch("https://images.example/tracker").unwrap_err();
        assert!(refused.contains("tracker.example"), "{refused}");
        assert!(
            !requested
                .lock()
                .unwrap()
                .iter()
                .any(|uri| uri.contains("tracker.example")),
            "the unapproved host is never asked"
        );
        allow_image_host("redirect-approved.example");
        assert_eq!(fetch("https://images.example/mirror").unwrap(), 200);
        // GitHub's attachments redirect within GitHub, which loads inline.
        assert_eq!(fetch("https://github.com/attachment").unwrap(), 200);
    }
}
