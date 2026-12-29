//! Bounded media decoding. SVG resources are resolved in memory, never on the UI host.
use crate::localization::message as tr;
use gpui::{Image, ImageFormat};
use std::{
    io::Cursor,
    sync::{Arc, OnceLock},
};
use zuse_i18n::messages as msg;

pub(crate) fn release_media(images: impl IntoIterator<Item = MediaImage>, cx: &mut gpui::App) {
    let images: Vec<_> = images.into_iter().map(|media| media.image).collect();
    // After the active window returns to App, release its atlas tiles as well.
    cx.defer(move |cx| {
        for image in images {
            gpui::ImageSource::Image(image).evict(None, cx);
        }
    });
}

#[derive(Clone)]
pub(crate) struct MediaImage {
    pub image: Arc<Image>,
    pub width: f32,
    pub height: f32,
    pub bytes: usize,
    /// Part of a document made for white paper. It is drawn on white, or
    /// black lines on a transparent ground would vanish in dark appearances.
    pub on_paper: bool,
    svg: Option<Arc<str>>,
    raster_size: Option<(u32, u32)>,
}

const PREVIEW_PIXELS: usize = 1024 * 1024;
const MAX_RASTER_SIDE: f64 = 4096.0;
// GPUI's SvgRenderer rasterizes SVG images at twice their declared dimensions.
const GPUI_SVG_SCALE: f64 = 2.0;

fn raster_size(
    width: f32,
    height: f32,
    viewport: (f32, f32),
    dpi: f32,
    pixels: usize,
) -> (u32, u32) {
    let (w, h) = (width as f64, height as f64);
    let dpi = f64::from(dpi.clamp(1.0, 4.0));
    let fit = (f64::from(viewport.0.max(1.0)) / w)
        .min(f64::from(viewport.1.max(1.0)) / h)
        .min(1.0);
    let scale = (fit * dpi)
        .min(MAX_RASTER_SIDE / w)
        .min(MAX_RASTER_SIDE / h)
        .min((pixels.max(1) as f64 / (w * h)).sqrt());
    let mut size = (
        (w * scale).floor().max(1.0) as u32,
        (h * scale).floor().max(1.0) as u32,
    );
    if size.0 as usize * size.1 as usize > pixels.max(1) {
        if size.0 > size.1 {
            size.0 = (pixels.max(1) / size.1 as usize).max(1) as u32;
        } else {
            size.1 = (pixels.max(1) / size.0 as usize).max(1) as u32;
        }
    }
    size
}

/// Memory a prepared SVG holds: its source and wrapper copies, plus both the
/// CPU pixels and GPU texture of one raster.
fn svg_retained_bytes(svg: &str, raster: (u32, u32)) -> usize {
    svg.len() * 2 + 1024 + raster.0 as usize * raster.1 as usize * 8
}

impl MediaImage {
    /// Its width for each pixel of its height. An SVG can give itself any
    /// size, so this stays within the shapes that a raster of it can have.
    pub(crate) fn ratio(&self) -> f32 {
        let longest = MAX_RASTER_SIDE as f32;
        (self.width / self.height).clamp(1.0 / longest, longest)
    }

    /// Preserve the sanitized vector source; only the outer raster viewport changes.
    pub(crate) fn for_view(&self, viewport: (f32, f32), dpi: f32, pixels: usize) -> Self {
        let Some(svg) = &self.svg else {
            return self.clone();
        };
        let size = raster_size(self.width, self.height, viewport, dpi, pixels);
        if self.raster_size == Some(size) {
            return self.clone();
        }
        let wrapper = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{}" height="{}" viewBox="0 0 {} {}">{}</svg>"#,
            size.0 as f64 / GPUI_SVG_SCALE,
            size.1 as f64 / GPUI_SVG_SCALE,
            self.width,
            self.height,
            svg
        );
        Self {
            image: Arc::new(Image::from_bytes(ImageFormat::Svg, wrapper.into_bytes())),
            width: self.width,
            height: self.height,
            bytes: svg_retained_bytes(svg, size),
            on_paper: self.on_paper,
            svg: self.svg.clone(),
            raster_size: Some(size),
        }
    }

    /// Re-rasterize for a new view only when the variant fits the memory the
    /// owner can still spend (`available`, excluding this media). A larger
    /// raster that does not fit keeps the current one: slightly softer, never
    /// over budget.
    pub(crate) fn preview_within(&self, viewport: (f32, f32), dpi: f32, available: usize) -> Self {
        let next = self.preview_for_view(viewport, dpi);
        if next.bytes > self.bytes && next.bytes > available {
            self.clone()
        } else {
            next
        }
    }

    pub(crate) fn preview_for_view(&self, viewport: (f32, f32), dpi: f32) -> Self {
        self.for_view(viewport, dpi, PREVIEW_PIXELS)
    }

    pub(crate) fn enlarged(
        &self,
        viewport: (f32, f32),
        dpi: f32,
        available: usize,
        cached: Option<&Self>,
    ) -> Self {
        let Some(svg) = &self.svg else {
            return self.clone();
        };
        let pixels = available.saturating_sub(svg.len() * 2 + 1024) / 8;
        if pixels < self.raster_size.map_or(0, |(w, h)| w as usize * h as usize) {
            return self.clone();
        }
        let pixels = pixels.min(2 * PREVIEW_PIXELS);
        let size = raster_size(self.width, self.height, viewport, dpi, pixels);
        if let Some(cached) = cached.filter(|cached| cached.raster_size == Some(size)) {
            return cached.clone();
        }
        self.for_view(viewport, dpi, pixels)
    }
}

/// Prepared media centered at its natural size within the reading column,
/// capped at 480px tall. A click requests the enlarged lightbox.
pub(crate) fn preview_element(
    loaded: &MediaImage,
    id: gpui::SharedString,
    on_click: impl Fn(&mut gpui::Window, &mut gpui::App) + 'static,
) -> gpui::AnyElement {
    use gpui::IntoElement as _;
    MediaPreview {
        loaded: loaded.clone(),
        id,
        on_click: std::rc::Rc::new(on_click),
        fill: false,
    }
    .into_any_element()
}

/// [`preview_element`] filling its parent instead of keeping the image's
/// natural size: for a parent sized by the document (HTML `width` and
/// `height`), which may be larger than the image itself.
pub(crate) fn filling_preview_element(
    loaded: &MediaImage,
    id: gpui::SharedString,
    on_click: impl Fn(&mut gpui::Window, &mut gpui::App) + 'static,
) -> gpui::AnyElement {
    use gpui::IntoElement as _;
    MediaPreview {
        loaded: loaded.clone(),
        id,
        on_click: std::rc::Rc::new(on_click),
        fill: true,
    }
    .into_any_element()
}

#[derive(gpui::IntoElement)]
struct MediaPreview {
    loaded: MediaImage,
    id: gpui::SharedString,
    on_click: std::rc::Rc<dyn Fn(&mut gpui::Window, &mut gpui::App)>,
    fill: bool,
}
impl gpui::RenderOnce for MediaPreview {
    fn render(self, _: &mut gpui::Window, cx: &mut gpui::App) -> impl gpui::IntoElement {
        let Self {
            loaded,
            id,
            on_click,
            fill,
        } = self;
        use gpui::{InteractiveElement as _, IntoElement as _, StyledImage as _, prelude::*};
        gpui::div()
            .id(id)
            .debug_selector(|| "media-preview".into())
            .when(loaded.on_paper, |el| el.bg(gpui::white()))
            .when(fill, |el| el.size_full())
            .when(!fill, |el| {
                let ratio = loaded.ratio();
                el.w_full()
                    // The height follows from the width. With a limit of its
                    // own it would follow from the column's width instead,
                    // and leave a small picture in a large empty space.
                    .max_w(gpui::px(loaded.width.min(480.0 * ratio)))
                    .mx_auto()
                    .aspect_ratio(ratio)
            })
            .cursor_pointer()
            .role(gpui::Role::Button)
            .aria_label(tr(cx, msg::native::enlarge_image))
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                on_click(window, cx);
            })
            .child(
                gpui::img(loaded.image.clone())
                    .size_full()
                    .object_fit(gpui::ObjectFit::Contain),
            )
            .into_any_element()
    }
}

pub(crate) fn svg_options() -> usvg::Options<'static> {
    struct SvgFonts {
        db: Arc<usvg::fontdb::Database>,
        language_faces: usize,
    }
    static FONTS: OnceLock<std::sync::Mutex<SvgFonts>> = OnceLock::new();
    let fonts = FONTS.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();
        db.load_system_fonts();
        for face in crate::typography::bundled_font_faces() {
            db.load_font_data(face.to_vec());
        }
        db.set_sans_serif_family("Geist");
        db.set_monospace_family("Geist Mono");
        // usvg appends generic serif when a requested family is unavailable
        // (including GPUI's virtual .SystemUIFont). Its default may refer to
        // an uninstalled font, silently deleting text during outlining.
        db.set_serif_family("Geist");
        std::sync::Mutex::new(SvgFonts {
            db: Arc::new(db),
            language_faces: 0,
        })
    });
    let fonts = {
        let mut fonts = fonts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // The web build downloads CJK faces after start-up; the list only
        // grows, so load whatever arrived since the last call.
        let language: Vec<_> = zuse_viewport::language_fonts::faces().collect();
        if language.len() > fonts.language_faces {
            let start = fonts.language_faces;
            let db = Arc::make_mut(&mut fonts.db);
            for face in &language[start..] {
                db.load_font_source(usvg::fontdb::Source::Binary(Arc::new(*face)));
            }
            fonts.language_faces = language.len();
        }
        fonts.db.clone()
    };
    usvg::Options {
        fontdb: fonts,
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    }
}

pub(crate) fn decode_image(mime: &str, bytes: Vec<u8>) -> Result<MediaImage, String> {
    if bytes.len() > zuse_protocol::MAX_WORKSPACE_IMAGE_BYTES {
        return Err("Image exceeds preview size limit".into());
    }
    if mime == "image/svg+xml" {
        let tree = usvg::Tree::from_data(&bytes, &svg_options()).map_err(|e| e.to_string())?;
        let (width, height) = (tree.size().width(), tree.size().height());
        // Re-serialize the parsed tree: scripts, HTML and external resources never reach GPUI.
        let svg = tree.to_string(&usvg::WriteOptions::default());
        if svg.len() > zuse_protocol::MAX_WORKSPACE_IMAGE_BYTES {
            return Err("Prepared SVG exceeds preview size limit".into());
        }
        // Account the raster that exists, not the largest one any view could
        // request: owners re-check their budget before a larger re-raster
        // (`MediaImage::preview_within`).
        let media = MediaImage {
            image: Arc::new(Image::from_bytes(ImageFormat::Svg, Vec::new())),
            width,
            height,
            bytes: svg_retained_bytes(&svg, (0, 0)),
            on_paper: false,
            svg: Some(Arc::from(svg)),
            raster_size: None,
        };
        return Ok(media.preview_for_view((900.0, 480.0), 2.0));
    }
    decode_raster_image(bytes, zuse_protocol::MAX_WORKSPACE_IMAGE_BYTES)
}

/// File previews can decode larger sources, retaining a static image of at
/// most `max_side` pixels. Chat thumbnails and Markdown images keep their
/// stricter concurrent budgets.
pub(crate) fn decode_file_preview_image(
    mime: &str,
    bytes: Vec<u8>,
    max_side: u32,
) -> Result<MediaImage, String> {
    if mime == "image/svg+xml" {
        return decode_image(mime, bytes);
    }
    let mut limits = raster_limits();
    limits.max_image_width = Some(32768);
    limits.max_image_height = Some(32768);
    limits.max_alloc = Some(256 * 1024 * 1024);
    decode_raster_image_with_format(
        bytes,
        zuse_protocol::MAX_WORKSPACE_IMAGE_BYTES,
        Some(max_side),
        (mime == "image/x-tga").then_some(image::ImageFormat::Tga),
        limits,
    )
}

/// Repository icons retain only a small static thumbnail, even for large source logos.
pub(crate) fn decode_project_icon(mime: &str, bytes: Vec<u8>) -> Result<MediaImage, String> {
    if mime == "image/svg+xml" {
        decode_image(mime, bytes).map(|media| media.for_view((16.0, 16.0), 2.0, 4096))
    } else {
        decode_raster_image_bounded(bytes, zuse_protocol::MAX_WORKSPACE_IMAGE_BYTES, Some(64))
    }
}

/// Validate generated raster metadata and retain a bounded static preview.
pub(crate) fn decode_generated_image(
    bytes: Vec<u8>,
    mime: &str,
    max_bytes: usize,
) -> Result<MediaImage, String> {
    if bytes.len() > max_bytes
        || !matches!(
            mime,
            "image/png" | "image/jpeg" | "image/webp" | "image/gif"
        )
    {
        return Err("Unsupported generated image".into());
    }
    let actual = image::guess_format(&bytes).map_err(|e| e.to_string())?;
    if Some(actual) != image::ImageFormat::from_mime_type(mime) {
        return Err("Generated image format does not match its metadata".into());
    }
    decode_raster_image_bounded(bytes, max_bytes, Some(2048))
}

pub(crate) fn decode_raster_image(bytes: Vec<u8>, max_bytes: usize) -> Result<MediaImage, String> {
    decode_raster_image_bounded(bytes, max_bytes, None)
}

/// Decoder bounds for shared raster previews: 4096 px per side, 64 MiB of
/// decoder allocation.
pub(crate) fn raster_limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    limits
}

fn decode_raster_image_bounded(
    bytes: Vec<u8>,
    max_bytes: usize,
    max_side: Option<u32>,
) -> Result<MediaImage, String> {
    decode_raster_image_with_format(bytes, max_bytes, max_side, None, raster_limits())
}

fn decode_raster_image_with_format(
    bytes: Vec<u8>,
    max_bytes: usize,
    max_side: Option<u32>,
    format: Option<image::ImageFormat>,
    limits: image::Limits,
) -> Result<MediaImage, String> {
    if bytes.len() > max_bytes {
        return Err("Image exceeds preview size limit".into());
    }
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    if let Some(format) = format {
        reader.set_format(format);
    }
    reader.limits(limits);
    // Decode one frame and encode a static PNG so GPUI cannot expand unbounded animation frames.
    let decoded = reader.decode().map_err(|e| e.to_string())?;
    // Generated previews retain one bounded 8-bit frame. This keeps each
    // cache entry below the cache budget, including CPU and GPU copies.
    let decoded = if let Some(side) = max_side {
        let side = side.min(decoded.width().max(decoded.height()));
        image::DynamicImage::ImageRgba8(decoded.thumbnail(side, side).to_rgba8())
    } else {
        decoded
    };
    let (width, height) = (decoded.width() as f32, decoded.height() as f32);
    let mut png = Cursor::new(Vec::new());
    decoded
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    let bytes = png.into_inner();
    // GPUI retains decoded CPU pixels as well as the uploaded GPU texture.
    let retained = bytes.len() + decoded.width() as usize * decoded.height() as usize * 8;
    Ok(MediaImage {
        image: Arc::new(Image::from_bytes(ImageFormat::Png, bytes)),
        width,
        height,
        bytes: retained,
        on_paper: false,
        svg: None,
        raster_size: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoded_input_and_decode_dimensions_are_bounded() {
        assert!(
            decode_image(
                "image/png",
                vec![0; zuse_protocol::MAX_WORKSPACE_IMAGE_BYTES + 1]
            )
            .is_err()
        );
        for (width, height) in [(4097, 1), (1, 4097)] {
            let mut png = Cursor::new(Vec::new());
            image::RgbaImage::new(width, height)
                .write_to(&mut png, image::ImageFormat::Png)
                .unwrap();
            assert!(decode_image("image/png", png.into_inner()).is_err());
        }
    }

    #[gpui::test]
    fn a_picture_takes_only_the_room_it_is_drawn_in(cx: &mut gpui::TestAppContext) {
        use gpui::{prelude::*, px, size};

        struct Column(MediaImage);
        impl Render for Column {
            fn render(
                &mut self,
                _: &mut gpui::Window,
                _: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                gpui::div().w(px(800.0)).child(preview_element(
                    &self.0,
                    "picture".into(),
                    |_, _| {},
                ))
            }
        }

        for (natural, drawn) in [
            ((200, 100), (200.0, 100.0)),
            ((1600, 400), (800.0, 200.0)),
            ((600, 1200), (240.0, 480.0)),
        ] {
            let mut png = Cursor::new(Vec::new());
            image::RgbaImage::new(natural.0, natural.1)
                .write_to(&mut png, image::ImageFormat::Png)
                .unwrap();
            let media = decode_image("image/png", png.into_inner()).unwrap();
            let (_, cx) = cx.add_window_view(|_, _| Column(media));
            cx.run_until_parked();
            let bounds = cx.debug_bounds("media-preview").expect("it is drawn");
            assert_eq!(bounds.size, size(px(drawn.0), px(drawn.1)), "{natural:?}");
        }
    }

    #[test]
    fn svg_scripts_html_and_embedded_or_external_images_never_reach_gpui() {
        let source = br#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50">
          <script>alert('unsafe-script')</script>
          <foreignObject width="50" height="50"><div xmlns="http://www.w3.org/1999/xhtml">unsafe-html</div></foreignObject>
          <image href="https://example.invalid/unsafe-network.png" width="10" height="10"/>
          <image href="file:///unsafe-local.png" width="10" height="10"/>
          <image href="data:image/svg+xml;base64,PHN2Zy8+" width="10" height="10"/>
          <rect width="100" height="50" fill="red"/>
        </svg>"#;
        let media = decode_image("image/svg+xml", source.to_vec()).unwrap();
        let sanitized = media.svg.unwrap();
        for forbidden in [
            "<script",
            "foreignObject",
            "unsafe-",
            "data:image",
            "<image",
        ] {
            assert!(!sanitized.contains(forbidden), "{forbidden}");
        }
        assert!(sanitized.contains("#ff0000"));
    }

    #[test]
    fn svg_cjk_text_is_outlined_with_the_language_faces() {
        let options = svg_options();
        let cjk_faces = options
            .fontdb
            .faces()
            .filter(|face| {
                face.families.iter().any(|(name, _)| {
                    name.starts_with("Zuse CJK") || name.starts_with("Zuse Korean")
                })
            })
            .count();
        assert_eq!(
            cjk_faces,
            zuse_viewport::language_fonts::faces().count(),
            "each language face is loaded exactly once"
        );
        let source = r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="50">
          <text x="0" y="40" font-family="sans-serif" font-size="32">中文かな한글</text>
        </svg>"#;
        let media = decode_image("image/svg+xml", source.as_bytes().to_vec()).unwrap();
        let sanitized = media.svg.unwrap();
        assert!(sanitized.contains("<path"), "{sanitized}");
    }
}
