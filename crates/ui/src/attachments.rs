//! Attachments (feature-inventory §1.7/§1.8): the composer's staged images,
//! the chunked upload to the chat's host device, the plain-text attachment-ref
//! transport that rides the prompt, the transcript read-back cache, and the
//! full-size preview lightbox.
//!
//! Ports of zuse's `composer/use-attachments.ts` (staging/upload),
//! `control/message-attachments.ts` (the `withAttachments` /
//! `parseUserMessageImages` text transport — attachment refs are embedded in
//! the user message's plain text, which is exactly what persists in the doc),
//! and `lib/transcript-attachment-cache.ts` (decoded-image cache keyed by
//! `(deviceId, path)`, seeded locally after a send so own bubbles never
//! round-trip).

use crate::localization::message as tr;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use zuse_i18n::messages as msg;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use futures::{FutureExt as _, TryStreamExt as _};
use gpui::{
    AnyElement, BackgroundExecutor, Image, ImageFormat, SharedString, Size, div, prelude::*, px,
};

use crate::state::EngineHandle;
use crate::theme::ink;
use zuse_rpc::methods;

/// use-attachments.ts `MAX_ATTACHMENT_BYTES`.
pub const MAX_ATTACHMENT_BYTES: u64 = 24 * 1024 * 1024;
/// Base64 chars per `UploadChunk`, sized against the relay's hard ceiling:
/// Cloudflare caps a WebSocket message at 1 MiB, and a chunk rides one relay
/// frame (JSON envelope + uleb header add ~150 bytes) — 680 000 chars ≈
/// 510 KB binary leaves ~35% headroom. Multiple of 4 so a slice of the
/// whole-file base64 stays independently decodable. The old 60 000 (45 KB)
/// made a 3 MB screenshot ~70 sequential round trips — each one a stall
/// opportunity on a flaky link.
pub const UPLOAD_CHUNK_B64_CHARS: usize = 680_000;
/// state.ts `MAX_ATTACHMENT_READ_CHUNKS` — bounds the read-back loop.
const MAX_READ_CHUNKS: usize = 1_000;

// ---------------------------------------------------------------------------
// Text transport (message-attachments.ts)
// ---------------------------------------------------------------------------

/// The body used for image-only sends (`use-attachments.ts`).
pub const ATTACHMENT_ONLY_TEXT: &str = "See the attached image(s).";
/// The body used when any attachment is not an image.
pub const FILE_ATTACHMENT_ONLY_TEXT: &str = "See the attached file(s).";

/// Whether `text` is the placeholder body of an attachments-only send.
pub fn is_attachment_only_text(text: &str) -> bool {
    text == ATTACHMENT_ONLY_TEXT || text == FILE_ATTACHMENT_ONLY_TEXT
}

/// The placeholder body for an attachments-only send of `paths`.
pub fn attachment_only_text(paths: &[String]) -> &'static str {
    if paths.iter().all(|path| is_image_path(path)) {
        ATTACHMENT_ONLY_TEXT
    } else {
        FILE_ATTACHMENT_ONLY_TEXT
    }
}

/// Whether an attachment ref names an image, as opposed to any other file.
pub fn is_image_path(path: &str) -> bool {
    format_by_extension(Path::new(path)).is_some()
}

pub use zuse_protocol::attachment_mentions::attachment_display_name;

/// Whether `mention` is the chip for the attachment at `path`.
pub fn chip_names_attachment(
    mention: &zuse_protocol::attachment_mentions::AttachmentMention,
    path: &str,
) -> bool {
    mention.names_attachment(path)
}

/// Number restored attachments after the chips in `text` that name them, so
/// those chips stay live; an attachment no chip names is left unnumbered.
pub fn pair_with_chips(text: &str, attachments: &mut [StagedAttachment]) {
    let chips = zuse_protocol::attachment_mentions::attachment_mentions(text);
    for att in attachments {
        att.mention = chips
            .iter()
            .find(|chip| chip_names_attachment(chip, &att.name))
            .map(|chip| chip.index);
    }
}

/// The attachments no chip in `text` stands for, in order. A chip is the
/// attachment's handle wherever it shows, so only these still need a tile;
/// anything a chip can't be matched to keeps its tile.
pub fn unchipped_attachments<'a>(text: &str, paths: &'a [String]) -> Vec<&'a String> {
    let mentions = zuse_protocol::attachment_mentions::attachment_mentions(text);
    paths
        .iter()
        .filter(|path| {
            !mentions
                .iter()
                .any(|mention| chip_names_attachment(mention, path))
        })
        .collect()
}

/// A concise file type for attachment tiles. The complete name stays in the tooltip.
pub(crate) fn file_type_label(name: &str) -> String {
    let extension = Path::new(name).extension().and_then(|ext| ext.to_str());
    match extension {
        Some(ext)
            if !ext.is_empty()
                && ext.len() <= 8
                && ext.bytes().all(|b| b.is_ascii_alphanumeric()) =>
        {
            ext.to_ascii_uppercase()
        }
        _ => "FILE".to_owned(),
    }
}

/// High-contrast type label that remains legible over a document page.
pub(crate) fn file_type_badge(name: &str) -> AnyElement {
    div()
        .absolute()
        .left(px(3.0))
        .bottom(px(3.0))
        .rounded_full()
        .px(px(5.0))
        .py(px(1.0))
        .bg(gpui::black().opacity(0.82))
        .text_color(gpui::white())
        .text_size(px(9.0))
        .child(file_type_label(name))
        .into_any_element()
}

/// How attachments ride the prompt (use-attachments.ts `withAttachments`):
/// plain local paths appended to the text — the files are staged on the device
/// that runs the agent, so the agent can open them with its own tools; the
/// same text is what persists as the user doc entry.
pub fn with_attachments(text: &str, paths: &[String]) -> String {
    if paths.is_empty() {
        return text.to_string();
    }
    let refs: Vec<String> = paths.iter().map(|p| format!("- {p}")).collect();
    let body = if text.is_empty() {
        attachment_only_text(paths)
    } else {
        text
    };
    format!(
        "{body}\n\nAttached images (local files — open them to view):\n{}",
        refs.join("\n")
    )
}

/// An attachment ref parsed back out of a user message's text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserImageAttachment {
    pub appshot: Option<crate::appshots::AppshotPresentation>,
    pub id: String,
    pub path: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedUserMessage {
    /// The visible prompt (the refs trailer stripped; empty for image-only sends).
    pub text: String,
    pub attachments: Vec<UserImageAttachment>,
}

fn name_from_path(path: &str) -> String {
    let name = path
        .rsplit(['/', '\\'])
        .next()
        .map(str::trim)
        .unwrap_or_default();
    if name.is_empty() {
        "image".to_string()
    } else {
        name.to_string()
    }
}

/// Find the refs trailer: a blank line, then a line starting (case-insensitive)
/// with `Attached images (local files` and ending `):`. Returns
/// `(body_end, refs_start)` byte offsets — the tolerant equivalent of zuse's
/// `ATTACHED_IMAGES_RE`.
fn find_refs_marker(content: &str) -> Option<(usize, usize)> {
    let lower = content.to_ascii_lowercase();
    let needle = "\n\nattached images (local files";
    let mut from = 0usize;
    while let Some(rel) = lower[from..].find(needle) {
        let gap = from + rel;
        let line_start = gap + 2;
        let line_end = content[line_start..]
            .find('\n')
            .map(|p| line_start + p)
            .unwrap_or(content.len());
        let line = content[line_start..line_end].trim_end_matches('\r');
        if line.ends_with("):") {
            let refs_start = (line_end + 1).min(content.len());
            return Some((gap, refs_start));
        }
        from = line_start;
    }
    None
}

/// message-attachments.ts `parseUserMessageImages`: split the visible prompt
/// from its attachment-ref trailer.
pub fn parse_user_message_images(content: &str) -> ParsedUserMessage {
    let Some((body_end, refs_start)) = find_refs_marker(content) else {
        return ParsedUserMessage {
            text: content.to_string(),
            attachments: Vec::new(),
        };
    };
    let body = crate::appshots::strip_context_for_display(content[..body_end].trim_end());
    let presentations = crate::appshots::presentations(content);
    let attachments: Vec<UserImageAttachment> = content[refs_start..]
        .lines()
        .filter_map(|line| {
            let path = line.trim_start().strip_prefix("- ")?.trim();
            (!path.is_empty()).then(|| path.to_string())
        })
        .enumerate()
        .map(|(index, path)| UserImageAttachment {
            appshot: presentations.get(&path).cloned(),
            id: format!("{index}:{path}"),
            name: name_from_path(&path),
            path,
        })
        .collect();
    if attachments.is_empty() {
        return ParsedUserMessage {
            text: content.to_string(),
            attachments,
        };
    }
    ParsedUserMessage {
        text: if is_attachment_only_text(body.trim()) {
            String::new()
        } else {
            body.to_string()
        },
        attachments,
    }
}

/// message-attachments.ts `userMessageRailText`: what the rail/sidebar shows
/// for a user message ("Attached image" / "N attached images" when image-only).
pub fn user_message_rail_text(content: &str) -> String {
    let parsed = parse_user_message_images(content);
    if !parsed.text.trim().is_empty() {
        return parsed.text;
    }
    let kind = if parsed
        .attachments
        .iter()
        .all(|att| is_image_path(&att.path))
    {
        "image"
    } else {
        "file"
    };
    match parsed.attachments.len() {
        0 => content.to_string(),
        1 => format!("Attached {kind}"),
        n => format!("{n} attached {kind}s"),
    }
}

// ---------------------------------------------------------------------------
// Staging (use-attachments.ts intake)
// ---------------------------------------------------------------------------

/// What a staged attachment holds. Images keep their decoded-at-paint
/// [`Image`], which feeds thumbnails, the lightbox, the upload and the
/// post-send cache seed; any other file stays opaque bytes.
#[derive(Clone)]
pub enum AttachmentContent {
    Image(Arc<Image>),
    File(Arc<Vec<u8>>),
}

/// A file staged in the composer, before upload.
#[derive(Clone)]
pub struct StagedAttachment {
    pub id: String,
    /// File name. Images carry a type-matching extension (use-attachments.ts
    /// `ensureExtension` — agents sniff images by extension).
    pub name: String,
    pub content: AttachmentContent,
    /// The composer's chip number when a chip in the draft mentions this
    /// attachment. `None` for attachments the prompt does not reference
    /// (appshots, drafts restored from before chips).
    pub mention: Option<u32>,
    /// A local checkpoint can only launch a private workspace chat.
    pub(crate) workspace_handoff: bool,
}

impl StagedAttachment {
    pub fn bytes(&self) -> &[u8] {
        match &self.content {
            AttachmentContent::Image(image) => &image.bytes,
            AttachmentContent::File(bytes) => bytes,
        }
    }

    /// The picture, for attachments that are images.
    pub fn image(&self) -> Option<&Arc<Image>> {
        match &self.content {
            AttachmentContent::Image(image) => Some(image),
            AttachmentContent::File(_) => None,
        }
    }

    fn new(name: String, content: AttachmentContent) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            name,
            content,
            mention: None,
            workspace_handoff: false,
        }
    }

    fn from_image(name: String, image: Image) -> Self {
        Self::new(name, AttachmentContent::Image(Arc::new(image)))
    }

    pub(crate) fn from_file(name: &str, bytes: Vec<u8>) -> Self {
        // Attachment refs ride the prompt one per line; a name must not add lines.
        let name = name.replace(['\r', '\n'], "_");
        Self::new(name, AttachmentContent::File(Arc::new(bytes)))
    }
}

/// Image formats the whole pipeline supports: intersection of gpui's decoders
/// and the engine's `mime_by_ext` read-back jail.
pub fn format_by_extension(path: &Path) -> Option<ImageFormat> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some(ImageFormat::Png),
        "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
        "gif" => Some(ImageFormat::Gif),
        "webp" => Some(ImageFormat::Webp),
        "svg" => Some(ImageFormat::Svg),
        "bmp" => Some(ImageFormat::Bmp),
        "tif" | "tiff" => Some(ImageFormat::Tiff),
        _ => None,
    }
}

/// use-attachments.ts `ensureExtension`: pasted screenshots often arrive as a
/// bare "image" — make sure the staged name carries a type-matching extension.
pub fn ensure_extension(name: &str, format: ImageFormat) -> String {
    let has_ext = name
        .rsplit_once('.')
        .map(|(stem, ext)| {
            !stem.is_empty()
                && (2..=5).contains(&ext.len())
                && ext.chars().all(|c| c.is_ascii_alphanumeric())
        })
        .unwrap_or(false);
    if has_ext {
        name.to_string()
    } else {
        format!("{name}.{}", format.extension())
    }
}

/// Stage a file from disk (picker / drop / pasted path). An image keeps its
/// thumbnail (a BMP is converted to PNG, which agents can read); any other
/// regular file is staged as opaque bytes. `Err` carries the user-facing
/// message (mirrors the old `onError` copy).
pub fn stage_file(path: &Path) -> Result<StagedAttachment, String> {
    if format_by_extension(path).is_none() {
        return stage_plain_file(path);
    }
    let mut staged = stage_file_verbatim(path)?;
    if let Some(image) = staged
        .image()
        .filter(|image| image.format == ImageFormat::Bmp)
    {
        let png =
            bmp_to_png(image).map_err(|_| format!("{} is not a valid image.", staged.name))?;
        staged.content = AttachmentContent::Image(Arc::new(png));
        staged.name = Path::new(&staged.name)
            .with_extension("png")
            .to_string_lossy()
            .into_owned();
    }
    Ok(staged)
}

/// Read a regular file within the attachment size limit. `Err` carries the
/// user-facing message.
fn read_regular_file(path: &Path, name: &str) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(path).map_err(|_| format!("{name} could not be read."))?;
    if !meta.is_file() {
        return Err(format!("{name} is not a file."));
    }
    if meta.len() > MAX_ATTACHMENT_BYTES {
        return Err(format!("{name} is too large (24 MB max)."));
    }
    std::fs::read(path).map_err(|_| format!("{name} could not be read."))
}

fn file_name(path: &Path, fallback: &str) -> String {
    path.file_name().map_or_else(
        || fallback.to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// Stage a file's bytes exactly as stored, for callers that decode the image
/// themselves (wallpapers) rather than hand it to an agent.
pub fn stage_file_verbatim(path: &Path) -> Result<StagedAttachment, String> {
    let name = file_name(path, "image");
    let Some(format) = format_by_extension(path) else {
        return Err(format!("{name} is not a supported image."));
    };
    let bytes = read_regular_file(path, &name)?;
    Ok(StagedAttachment::from_image(
        ensure_extension(&name, format),
        Image::from_bytes(format, bytes),
    ))
}

/// Stage any other regular file as opaque bytes.
fn stage_plain_file(path: &Path) -> Result<StagedAttachment, String> {
    let name = file_name(path, "file");
    let bytes = read_regular_file(path, &name)?;
    Ok(StagedAttachment::from_file(&name, bytes))
}

/// Stage an image pasted from the clipboard. A BMP (what Windows puts there for
/// a screenshot) is converted to PNG like [`stage_file`] does; one that won't
/// decode stays as pasted.
pub fn stage_clipboard_image(image: Image) -> StagedAttachment {
    let image = if image.format == ImageFormat::Bmp
        && let Ok(png) = bmp_to_png(&image)
    {
        png
    } else {
        image
    };
    StagedAttachment::from_image(ensure_extension("image", image.format), image)
}

/// Windows screenshots are BMP, but no agent harness inlines BMP and the
/// agent's `Read` tool can't decode one — so they go out as PNG.
fn bmp_to_png(bmp: &Image) -> Result<Image, String> {
    let decoded = image::load_from_memory_with_format(&bmp.bytes, image::ImageFormat::Bmp)
        .map_err(|e| e.to_string())?;
    let mut png = std::io::Cursor::new(Vec::new());
    decoded
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(Image::from_bytes(ImageFormat::Png, png.into_inner()))
}

/// The most image a cloud agent can use: current models look at no more than
/// 2576 px on the long edge and 3.75 megapixels and scale anything larger
/// down themselves, so the extra pixels only cost upload time.
pub(crate) const CLOUD_IMAGE_MAX_EDGE: u32 = 2576;
pub(crate) const CLOUD_IMAGE_MAX_PIXELS: u64 = 3_750_000;
/// Smaller images go as they are.
const CLOUD_IMAGE_SHRINK_ABOVE: usize = 512 * 1024;
/// JPEG quality for an image sent to a cloud computer. At 90, with full
/// resolution color (4:4:4), small UI text stays as sharp as in the PNG; a
/// 2408×1556 Mac screenshot is ~450 KB instead of ~2.3 MB.
const CLOUD_JPEG_QUALITY: u8 = 90;

/// `files` as a cloud computer gets them. A PNG or JPEG over 512 KB is scaled
/// down to what models look at, and a PNG without transparency goes as a
/// JPEG (renamed `.jpg`, same id) when that at least halves it: screenshots
/// and photos shrink about five times, while flat UI that PNG already packs
/// tightly stays lossless. Everything else goes byte for byte. Images shrink
/// side by side, a thread each. Deterministic, so a resend uploads the very
/// same bytes, and shrinking an already shrunk file changes nothing.
pub(crate) fn shrink_for_cloud(files: Vec<StagedAttachment>) -> Vec<StagedAttachment> {
    std::thread::scope(|scope| {
        let shrinking: Vec<_> = files
            .into_iter()
            .map(|file| {
                let smaller = file
                    .image()
                    .filter(|image| image.bytes.len() > CLOUD_IMAGE_SHRINK_ABOVE)
                    .cloned()
                    .map(|image| scope.spawn(move || shrink_image(&image)));
                (file, smaller)
            })
            .collect();
        shrinking
            .into_iter()
            .map(|(mut file, smaller)| {
                // A decoder that panics leaves the original file.
                if let Some(smaller) = smaller.and_then(|thread| thread.join().ok().flatten()) {
                    if file
                        .image()
                        .is_some_and(|image| image.format != smaller.format)
                    {
                        file.name = with_image_extension(&file.name, smaller.format);
                    }
                    file.content = AttachmentContent::Image(Arc::new(smaller));
                }
                file
            })
            .collect()
    })
}

/// `name` with `format`'s extension in place of its image extension.
fn with_image_extension(name: &str, format: ImageFormat) -> String {
    let stem = match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() && format_by_extension(Path::new(name)).is_some() => {
            stem
        }
        _ => name,
    };
    let extension = match format {
        ImageFormat::Jpeg => "jpg",
        _ => "png",
    };
    format!("{stem}.{extension}")
}

fn shrink_image(image: &Image) -> Option<Image> {
    let format = match image.format {
        ImageFormat::Png => image::ImageFormat::Png,
        ImageFormat::Jpeg => image::ImageFormat::Jpeg,
        _ => return None,
    };
    if image.bytes.len() <= CLOUD_IMAGE_SHRINK_ABOVE {
        return None;
    }
    let (width, height) =
        image::ImageReader::with_format(std::io::Cursor::new(&image.bytes), format)
            .into_dimensions()
            .ok()?;
    let target = cloud_image_size(width, height);
    // A JPEG that already fits isn't encoded again: each pass loses detail.
    if target.is_none() && format == image::ImageFormat::Jpeg {
        return None;
    }
    let decoded = image::load_from_memory_with_format(&image.bytes, format).ok()?;
    let opaque =
        !decoded.color().has_alpha() || decoded.to_rgba8().pixels().all(|p| p.0[3] == u8::MAX);
    let scaled = match target {
        Some((w, h)) => scale(&decoded, opaque, w, h)?,
        None => decoded,
    };
    let jpeg = if opaque { encode_jpeg(&scaled) } else { None };
    let smaller = if format == image::ImageFormat::Jpeg {
        Image::from_bytes(ImageFormat::Jpeg, jpeg?)
    } else {
        let png = encode_png(&scaled)?;
        match jpeg {
            Some(jpeg) if jpeg.len() * 2 <= png.len() => Image::from_bytes(ImageFormat::Jpeg, jpeg),
            _ => Image::from_bytes(ImageFormat::Png, png),
        }
    };
    (smaller.bytes.len() < image.bytes.len()).then_some(smaller)
}

/// `image` scaled to `width`×`height` (Catmull-Rom, SIMD where the CPU has
/// it: ~40 ms for a Mac screenshot instead of ~320 ms).
fn scale(
    image: &image::DynamicImage,
    opaque: bool,
    width: u32,
    height: u32,
) -> Option<image::DynamicImage> {
    use fast_image_resize::{FilterType, ResizeAlg, ResizeOptions, Resizer};
    let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::CatmullRom));
    let mut resizer = Resizer::new();
    Some(if opaque {
        let source = image.to_rgb8();
        let mut out = image::RgbImage::new(width, height);
        resizer.resize(&source, &mut out, &options).ok()?;
        image::DynamicImage::ImageRgb8(out)
    } else {
        let source = image.to_rgba8();
        let mut out = image::RgbaImage::new(width, height);
        resizer.resize(&source, &mut out, &options).ok()?;
        image::DynamicImage::ImageRgba8(out)
    })
}

fn encode_jpeg(image: &image::DynamicImage) -> Option<Vec<u8>> {
    let rgb = image.to_rgb8();
    let width = u16::try_from(rgb.width()).ok()?;
    let height = u16::try_from(rgb.height()).ok()?;
    let mut out = Vec::new();
    let mut encoder = jpeg_encoder::Encoder::new(&mut out, CLOUD_JPEG_QUALITY);
    encoder.set_sampling_factor(jpeg_encoder::SamplingFactor::R_4_4_4);
    encoder.set_optimized_huffman_tables(true);
    encoder
        .encode(rgb.as_raw(), width, height, jpeg_encoder::ColorType::Rgb)
        .ok()?;
    Some(out)
}

fn encode_png(image: &image::DynamicImage) -> Option<Vec<u8>> {
    let mut out = std::io::Cursor::new(Vec::new());
    image
        .write_with_encoder(image::codecs::png::PngEncoder::new_with_quality(
            &mut out,
            image::codecs::png::CompressionType::Default,
            image::codecs::png::FilterType::Adaptive,
        ))
        .ok()?;
    Some(out.into_inner())
}

/// The size a `width`×`height` image is scaled to for a cloud agent, keeping
/// its aspect; `None` when it already fits.
pub(crate) fn cloud_image_size(width: u32, height: u32) -> Option<(u32, u32)> {
    let (w, h) = (f64::from(width), f64::from(height));
    let edge = f64::from(CLOUD_IMAGE_MAX_EDGE) / w.max(h);
    let area = (CLOUD_IMAGE_MAX_PIXELS as f64 / (w * h)).sqrt();
    let scale = edge.min(area);
    if scale >= 1.0 {
        return None;
    }
    Some((
        ((w * scale).floor() as u32).max(1),
        ((h * scale).floor() as u32).max(1),
    ))
}

/// Stage native macOS capture bytes without a temporary file. The capture
/// service already encoded PNG and enforces the shared size limit.
pub fn stage_png_bytes(name: String, bytes: Vec<u8>) -> StagedAttachment {
    StagedAttachment::from_image(
        ensure_extension(&name, ImageFormat::Png),
        Image::from_bytes(ImageFormat::Png, bytes),
    )
}

// ---------------------------------------------------------------------------
// Upload (state.ts uploadAttachment) + read-back (state.ts readAttachmentImage)
// ---------------------------------------------------------------------------

/// Target for [`upload_attachment`] that sends a cloud chat's files to its
/// awake computer instead of server storage.
pub const COMPUTER: &str = "cloud-computer";

fn with_target(mut params: serde_json::Value, target_device_id: Option<&str>) -> serde_json::Value {
    if let (Some(target), Some(map)) = (target_device_id, params.as_object_mut()) {
        if target == COMPUTER {
            map.insert("computer".into(), true.into());
        } else {
            map.insert("targetDeviceId".into(), target.into());
        }
    }
    params
}

/// Per-call deadlines (desktop state.ts): a stalled-but-open relay link never
/// fails an RPC on its own, so every attachment call races a timer. The first
/// chunk gets 90s (a cold dial to a remote device), later chunks 30s; commit
/// 150s (it must outlast the engine's cross-device assemble); reads 20s.
const FIRST_CHUNK_TIMEOUT: Duration = Duration::from_secs(90);
const CHUNK_TIMEOUT: Duration = Duration::from_secs(30);
const COMMIT_TIMEOUT: Duration = Duration::from_secs(150);
const READ_CHUNK_TIMEOUT: Duration = Duration::from_secs(20);

/// Race an RPC against `timeout` on the gpui background executor (these
/// futures run under `cx.spawn`, so tokio's timer reactor isn't available).
pub(crate) async fn call_with_timeout(
    engine: &EngineHandle,
    executor: &BackgroundExecutor,
    method: &str,
    params: serde_json::Value,
    timeout: Duration,
) -> Result<serde_json::Value, String> {
    let call = engine.client().call(method, params);
    let timer = executor.timer(timeout);
    futures::pin_mut!(call);
    match futures::future::select(call, timer).await {
        futures::future::Either::Left((result, _)) => result.map_err(|e| e.to_string()),
        futures::future::Either::Right(_) => Err(format!("{method} timed out")),
    }
}

/// Chunks in flight at once. `seq` slots are idempotent engine-side, so
/// completion order doesn't matter; a small window hides per-chunk latency
/// without flooding the relay socket.
const UPLOAD_CONCURRENCY: usize = 3;

/// Whole-attachment deadline. Per-chunk timeouts + retries bound each CALL,
/// but on a flapping link chunks that succeed on attempt 2-of-3 never trip
/// the 3-consecutive-failure abort — an upload could lawfully crawl for hours
/// reading "Sending…" (2026-08-18 user report). Scaled with size, capped:
/// past this, fail the send with the banner instead of spinning.
fn attachment_deadline(n_chunks: usize) -> Duration {
    Duration::from_secs((120 + 15 * n_chunks as u64).min(900))
}

/// The `(seq, b64 byte-range)` plan for a file's chunks. An empty file still
/// sends one empty chunk (the commit needs the uploadId staged).
fn chunk_ranges(b64_len: usize) -> Vec<(u64, std::ops::Range<usize>)> {
    let mut ranges = Vec::new();
    let mut start = 0usize;
    let mut seq = 0u64;
    loop {
        let end = (start + UPLOAD_CHUNK_B64_CHARS).min(b64_len);
        ranges.push((seq, start..end));
        start = end;
        seq += 1;
        if start >= b64_len {
            break;
        }
    }
    ranges
}

/// Chunked upload: base64 the bytes, `UploadChunk{uploadId,seq,data}` per
/// [`UPLOAD_CHUNK_B64_CHARS`] slice (positional `seq` makes the cheap retry
/// idempotent), a few chunks in flight at once, then
/// `UploadCommit{uploadId,fileName}` → the durable absolute path on the target
/// device. The caller mints `upload_id` — the queued-attachment flow derives
/// its `pending://` refs from the same identity before the bytes move.
/// `progress` (when given) accumulates uploaded BINARY bytes — the
/// composer's "Uploading… N%" reads it every paint. Errors return the raw
/// cause (the composer shows friendly copy).
pub async fn upload_attachment(
    engine: &EngineHandle,
    executor: &BackgroundExecutor,
    target_device_id: Option<&str>,
    upload_id: &str,
    attachment: &StagedAttachment,
    progress: Option<Arc<std::sync::atomic::AtomicU64>>,
) -> Result<String, String> {
    let call = |method: &'static str, params: serde_json::Value, timeout: Duration| {
        call_with_timeout(
            engine,
            executor,
            method,
            with_target(params, target_device_id),
            timeout,
        )
        .boxed_local()
    };
    upload_with(&call, executor, upload_id, attachment, progress).await
}

/// One upload call (`UploadChunk` or `UploadCommit`) raced against a timeout.
pub(crate) type UploadCall<'a> = dyn Fn(
        &'static str,
        serde_json::Value,
        Duration,
    ) -> futures::future::LocalBoxFuture<'a, Result<serde_json::Value, String>>
    + 'a;

/// [`upload_attachment`]'s chunk plan, retries and deadline, with each call
/// routed by `call`.
pub(crate) async fn upload_with<'a>(
    call: &UploadCall<'a>,
    executor: &BackgroundExecutor,
    upload_id: &str,
    attachment: &StagedAttachment,
    progress: Option<Arc<std::sync::atomic::AtomicU64>>,
) -> Result<String, String> {
    let b64 = BASE64.encode(attachment.bytes());
    let ranges = chunk_ranges(b64.len());
    let deadline = executor.timer(attachment_deadline(ranges.len()));
    let upload = async {
        futures::stream::iter(ranges.iter().cloned().map(Ok::<_, String>))
            .try_for_each_concurrent(UPLOAD_CONCURRENCY, |(seq, range)| {
                let progress = progress.clone();
                let upload_id = &upload_id;
                let b64 = &b64;
                async move {
                    let params = serde_json::json!({
                        "uploadId": upload_id,
                        "seq": seq,
                        "data": &b64[range.clone()],
                    });
                    // The first WINDOW (not just seq 0) gets the cold-dial
                    // allowance — its chunks all start before the link is warm.
                    let timeout = if seq < UPLOAD_CONCURRENCY as u64 {
                        FIRST_CHUNK_TIMEOUT
                    } else {
                        CHUNK_TIMEOUT
                    };
                    // One transient blip must not abort the upload; `seq`
                    // slots are idempotent engine-side, so a blind re-send is
                    // safe (timeouts retry too).
                    let mut attempt = 0u32;
                    loop {
                        match call(methods::UPLOAD_CHUNK, params.clone(), timeout).await {
                            Ok(_) => break,
                            Err(err) if attempt < 2 => {
                                attempt += 1;
                                // warn, not debug: the 2026-08-19 incident
                                // ground through silent timeout/retry cycles
                                // for minutes with a literally empty log —
                                // degraded uploads must narrate.
                                tracing::warn!(error = %err, seq, attempt, "upload chunk retry");
                                // Stagger by seq so parallel chunks that failed
                                // together don't re-collide in lockstep.
                                executor
                                    .timer(Duration::from_millis(50 * (attempt as u64) * (seq + 1)))
                                    .await;
                            }
                            Err(err) => return Err(err),
                        }
                    }
                    if let Some(progress) = &progress {
                        // b64 → binary bytes (final chunk's padding rounds up
                        // by ≤2 bytes — irrelevant for a percentage).
                        progress.fetch_add(
                            (range.len() * 3 / 4) as u64,
                            std::sync::atomic::Ordering::Relaxed,
                        );
                    }
                    Ok(())
                }
            })
            .await?;
        let params = serde_json::json!({ "uploadId": upload_id, "fileName": attachment.name });
        let reply = call(methods::UPLOAD_COMMIT, params, COMMIT_TIMEOUT).await?;
        reply
            .get("path")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .ok_or_else(|| "upload commit returned no path".to_string())
    };
    futures::pin_mut!(upload);
    match futures::future::select(upload, deadline).await {
        futures::future::Either::Left((result, _)) => result,
        futures::future::Either::Right(_) => Err(format!(
            "attachment upload exceeded {}s",
            attachment_deadline(ranges.len()).as_secs()
        )),
    }
}

/// A transcript image read back from the owning device.
pub struct LoadedAttachmentImage {
    pub name: String,
    pub image: Arc<Image>,
}

/// Why a file could not be read back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReadFailure {
    /// The owning device answered that the file is gone.
    Missing,
    /// A device answered but gave no file (a refusal, an older engine's
    /// error for a missing file, a malformed reply).
    Refused,
    /// No answer: a timeout or a dropped connection.
    Unreachable,
}

/// `ReadAttachmentChunk` loop: 45KB base64 chunks until `done` (bounded, with
/// the same stuck-offset guard as zuse's `readAttachmentImage`). Returns the
/// file's name, MIME type and bytes.
pub(crate) async fn read_attachment_bytes(
    engine: &EngineHandle,
    executor: &BackgroundExecutor,
    target_device_id: Option<&str>,
    path: &str,
    expected_raster_mime: Option<&str>,
) -> Option<(String, String, Vec<u8>)> {
    try_read_attachment_bytes(
        engine,
        executor,
        target_device_id,
        path,
        expected_raster_mime,
    )
    .await
    .ok()
}

/// [`read_attachment_bytes`], saying whether the file is gone.
pub(crate) async fn try_read_attachment_bytes(
    engine: &EngineHandle,
    executor: &BackgroundExecutor,
    target_device_id: Option<&str>,
    path: &str,
    expected_raster_mime: Option<&str>,
) -> Result<(String, String, Vec<u8>), ReadFailure> {
    use ReadFailure::Refused;
    // Not a file anywhere yet: a sent message's file still uploading, shown
    // from this app's own copy.
    if path.starts_with("pending/") {
        return Err(Refused);
    }
    let mut name = String::new();
    let mut mime = String::new();
    let mut b64 = String::new();
    let mut offset = 0u64;
    let mut done = false;
    for _ in 0..MAX_READ_CHUNKS {
        let params = with_target(
            serde_json::json!({ "path": path, "offset": offset }),
            target_device_id,
        );
        let call = engine.client().call(methods::READ_ATTACHMENT_CHUNK, params);
        let timer = executor.timer(READ_CHUNK_TIMEOUT);
        futures::pin_mut!(call);
        let chunk = match futures::future::select(call, timer).await {
            futures::future::Either::Left((Ok(chunk), _)) => chunk,
            futures::future::Either::Left((
                Err(zuse_rpc::RpcError::Transport(_) | zuse_rpc::RpcError::Closed),
                _,
            ))
            | futures::future::Either::Right(_) => return Err(ReadFailure::Unreachable),
            futures::future::Either::Left((Err(error), _)) => {
                return Err(
                    if error
                        .to_string()
                        .contains(zuse_protocol::ATTACHMENT_NOT_FOUND)
                    {
                        ReadFailure::Missing
                    } else {
                        Refused
                    },
                );
            }
        };
        let field = |key: &str| chunk.get(key).ok_or(Refused);
        name = field("name")?.as_str().ok_or(Refused)?.to_string();
        mime = field("mimeType")?.as_str().ok_or(Refused)?.to_string();
        if expected_raster_mime.is_some_and(|expected| expected != mime) {
            return Err(Refused);
        }
        let data = field("data")?.as_str().ok_or(Refused)?;
        if b64.len().saturating_add(data.len()) > (MAX_ATTACHMENT_BYTES as usize).div_ceil(3) * 4 {
            return Err(Refused);
        }
        b64.push_str(data);
        done = field("done")?.as_bool().ok_or(Refused)?;
        if done {
            break;
        }
        let next = field("nextOffset")?.as_u64().ok_or(Refused)?;
        if next <= offset {
            return Err(Refused);
        }
        offset = next;
    }
    if !done {
        return Err(Refused);
    }
    // Callers await this on the UI thread; decode the (up to 24 MiB) payload
    // off it.
    let bytes = executor
        .spawn(async move { BASE64.decode(b64.as_bytes()).ok() })
        .await
        .ok_or(Refused)?;
    Ok((name, mime, bytes))
}

/// Render a PDF page off the UI thread, bounded to the requested size.
pub(crate) fn render_pdf_page(
    bytes: Arc<Vec<u8>>,
    index: usize,
    max_dimension: f32,
) -> Option<(Vec<u8>, usize)> {
    let pdf = hayro::hayro_syntax::Pdf::new(bytes).ok()?;
    let pages = pdf.pages();
    let page = pages.get(index)?;
    let (width, height) = page.render_dimensions();
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return None;
    }
    let scale = (max_dimension / width.max(height)).min(2.0);
    let pixmap = hayro::render(
        page,
        &hayro::RenderCache::new(),
        &Default::default(),
        &Default::default(),
        &hayro::PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: hayro::vello_cpu::color::palette::css::WHITE,
        },
    );
    Some((pixmap.into_png().ok()?, pages.len()))
}

/// Read back a staged file of any type (a queued message restored for editing).
pub async fn read_attachment_file(
    engine: &EngineHandle,
    executor: &BackgroundExecutor,
    target_device_id: Option<&str>,
    path: &str,
) -> Option<StagedAttachment> {
    let (name, _, bytes) =
        read_attachment_bytes(engine, executor, target_device_id, path, None).await?;
    Some(StagedAttachment::from_file(
        attachment_display_name(&name),
        bytes,
    ))
}

pub async fn read_attachment_image(
    engine: &EngineHandle,
    executor: &BackgroundExecutor,
    target_device_id: Option<&str>,
    path: &str,
    expected_raster_mime: Option<&str>,
) -> Option<LoadedAttachmentImage> {
    let (name, mime, bytes) = read_attachment_bytes(
        engine,
        executor,
        target_device_id,
        path,
        expected_raster_mime,
    )
    .await?;
    if bytes.is_empty() {
        return None;
    }
    let image = if let Some(expected) = expected_raster_mime {
        if expected != mime
            || !matches!(
                mime.as_str(),
                "image/png" | "image/jpeg" | "image/webp" | "image/gif"
            )
        {
            return None;
        }
        let expected = expected.to_owned();
        executor
            .spawn(async move {
                crate::image_media::decode_generated_image(
                    bytes,
                    &expected,
                    MAX_ATTACHMENT_BYTES as usize,
                )
                .ok()
                .map(|media| media.image)
            })
            .await?
    } else {
        let format = ImageFormat::from_mime_type(&mime).unwrap_or(ImageFormat::Png);
        Arc::new(Image::from_bytes(format, bytes))
    };
    Some(LoadedAttachmentImage {
        name: if name.is_empty() {
            name_from_path(path)
        } else {
            name
        },
        image,
    })
}

/// Decode with a fixed allocation budget and retain only a small queue image.
/// Full resolution is fetched on explicit preview, never retained by queue rows.
pub(crate) fn queue_thumbnail_image(source: &Image) -> Option<Arc<Image>> {
    let thumb = decode_thumbnail_source(source)?.thumbnail(160, 112);
    let mut bytes = std::io::Cursor::new(Vec::new());
    thumb.write_to(&mut bytes, image::ImageFormat::Png).ok()?;
    Some(Arc::new(Image::from_bytes(
        ImageFormat::Png,
        bytes.into_inner(),
    )))
}

fn decode_thumbnail_source(source: &Image) -> Option<image::DynamicImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(source.bytes.as_slice()))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().ok()
}

/// Match the square Cover crop at 2x. Return paint-ready BGRA so the first
/// frame doesn't start another asynchronous decode in GPUI.
pub(crate) fn transcript_thumbnail(source: &Image) -> Option<Arc<gpui::RenderImage>> {
    let decoded = decode_thumbnail_source(source)?;
    let (w, h) = (decoded.width(), decoded.height());
    let side = w.min(h);
    let edge = side.min(128);
    let mut pixels = decoded
        .crop_imm((w - side) / 2, (h - side) / 2, side, side)
        .thumbnail_exact(edge, edge)
        .into_rgba8();
    for pixel in pixels.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    Some(Arc::new(gpui::RenderImage::new([image::Frame::new(
        pixels,
    )])))
}

#[test]
fn transcript_thumbnail_crops_and_bounds_portrait_png() {
    let pixels = image::RgbaImage::from_fn(256, 768, |_, y| {
        if (256..512).contains(&y) {
            image::Rgba([255, 0, 0, 255])
        } else {
            image::Rgba([0, 0, 0, 255])
        }
    });
    let mut png = std::io::Cursor::new(Vec::new());
    pixels.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let source = Image::from_bytes(ImageFormat::Png, png.into_inner());
    let thumb = transcript_thumbnail(&source).unwrap();
    let bytes = thumb.as_bytes(0).unwrap();
    assert_eq!(bytes.len(), 128 * 128 * 4);
    assert!(bytes.chunks_exact(4).all(|p| p == [0, 0, 255, 255]));
}

// ---------------------------------------------------------------------------
// Transcript image cache (transcript-attachment-cache.ts)
// ---------------------------------------------------------------------------

/// A decoded transcript image, ready for `img(...)`.
#[derive(Clone)]
pub struct CachedAttachmentImage {
    pub name: SharedString,
    pub image: Arc<Image>,
}

/// What a render pass sees for one `(deviceId, path)` source.
#[derive(Clone)]
pub enum AttachmentSnapshot {
    Loading,
    Loaded(CachedAttachmentImage),
    /// Load failed; `retry_in` is how long until [`begin_load`] would hand out
    /// another attempt (the exponential 2s→15s ladder from user-attachments.tsx).
    Error {
        retry_in: Duration,
    },
}

enum CacheEntry {
    Loading {
        attempts: u32,
    },
    Loaded {
        image: CachedAttachmentImage,
        bytes: usize,
        last_used: u64,
    },
    Error {
        attempts: u32,
        at: Instant,
    },
}

fn retry_delay(attempts: u32) -> Duration {
    Duration::from_millis((2_000u64 << attempts.min(3)).min(15_000))
}

/// Retained encoded bytes plus estimated CPU/GPU pixels for normalized PNGs.
/// Generated images are always evictable and individually fit this budget.
/// Legacy user attachments retain their existing protection behavior.
const IMAGE_CACHE_BUDGET_BYTES: usize = 64 * 1024 * 1024;

/// Validation policy is part of identity, including in-flight loads and errors.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct AttachmentKey {
    device: String,
    path: String,
    raster_mime: Option<String>,
}

impl AttachmentKey {
    pub(crate) fn new(device: &str, path: &str, mime: Option<&str>) -> Self {
        Self {
            device: device.into(),
            path: path.into(),
            raster_mime: mime.map(str::to_owned),
        }
    }
}

#[derive(Default)]
struct ImageCache {
    map: HashMap<AttachmentKey, CacheEntry>,
    /// Monotonic access clock for LRU ordering.
    tick: u64,
    loaded_bytes: usize,
    generated_bytes: usize,
    /// Evicted images awaiting `flush_evicted` (freeing needs `&mut App`,
    /// which eviction sites — async load completions — don't always have).
    pending_free: Vec<Arc<Image>>,
}

impl ImageCache {
    fn insert_loaded(&mut self, key: AttachmentKey, image: CachedAttachmentImage) {
        // Generated rasters are normalized to PNG; account for their decoded
        // CPU/GPU copies as well as encoded bytes in the existing cache budget.
        let pixels = crate::appshots::png_dimensions(&image.image.bytes)
            .map_or(0, |(w, h)| (w as usize).saturating_mul(h as usize));
        let bytes = image
            .image
            .bytes
            .len()
            .saturating_add(pixels.saturating_mul(8));
        let generated = key.raster_mime.is_some();
        self.tick += 1;
        if let Some(CacheEntry::Loaded { image, bytes, .. }) = self.map.insert(
            key.clone(),
            CacheEntry::Loaded {
                image,
                bytes,
                last_used: self.tick,
            },
        ) {
            self.loaded_bytes = self.loaded_bytes.saturating_sub(bytes);
            if generated {
                self.generated_bytes = self.generated_bytes.saturating_sub(bytes);
            }
            self.pending_free.push(image.image);
        }
        self.loaded_bytes = self.loaded_bytes.saturating_add(bytes);
        if generated {
            self.generated_bytes = self.generated_bytes.saturating_add(bytes);
        }
        let shielded = protected()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        // Separate budgets prevent protected legacy attachments from repeatedly
        // evicting visible generated previews, or vice versa.
        while (if generated {
            self.generated_bytes
        } else {
            self.loaded_bytes.saturating_sub(self.generated_bytes)
        }) > IMAGE_CACHE_BUDGET_BYTES
        {
            let oldest = self
                .map
                .iter()
                .filter(|(k, _)| {
                    **k != key
                        && k.raster_mime.is_some() == generated
                        && (k.raster_mime.is_some()
                            || !shielded.contains(&(k.device.clone(), k.path.clone())))
                })
                .filter_map(|(k, e)| match e {
                    CacheEntry::Loaded { last_used, .. } => Some((*last_used, k.clone())),
                    _ => None,
                })
                .min_by_key(|(tick, _)| *tick);
            let Some((_, evict_key)) = oldest else { break };
            if let Some(CacheEntry::Loaded { image, bytes, .. }) = self.map.remove(&evict_key) {
                self.loaded_bytes = self.loaded_bytes.saturating_sub(bytes);
                if generated {
                    self.generated_bytes = self.generated_bytes.saturating_sub(bytes);
                }
                self.pending_free.push(image.image);
            }
        }
    }
}

fn cache() -> &'static Mutex<ImageCache> {
    static CACHE: OnceLock<Mutex<ImageCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(ImageCache::default()))
}

/// Keys shielded from LRU eviction — the open transcript's attachments. The
/// gpui list caches rendered rows across frames, so a VISIBLE thumbnail's
/// `last_used` tick can go stale and budget pressure evicted images still on
/// screen (user report: "images unload before they are scrolled out of
/// view"). The transcript replaces this set on every row sync; other chats'
/// images stay evictable, so the budget still bounds the cache overall.
fn protected() -> &'static Mutex<std::collections::HashSet<(String, String)>> {
    static PROTECTED: OnceLock<Mutex<std::collections::HashSet<(String, String)>>> =
        OnceLock::new();
    PROTECTED.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

/// Replace the eviction shield with the given keys (see [`protected`]).
pub fn protect_attachments(keys: std::collections::HashSet<(String, String)>) {
    *protected().lock().unwrap_or_else(|e| e.into_inner()) = keys;
}

fn key(device_id: &str, path: &str) -> AttachmentKey {
    AttachmentKey::new(device_id, path, None)
}

pub fn attachment_snapshot(device_id: &str, path: &str) -> AttachmentSnapshot {
    attachment_snapshot_for(&key(device_id, path))
}

pub(crate) fn attachment_snapshot_for(source: &AttachmentKey) -> AttachmentSnapshot {
    let (device_id, path) = (source.device.as_str(), source.path.as_str());
    let mut cache = cache().lock().unwrap_or_else(|e| e.into_inner());
    let tick = {
        cache.tick += 1;
        cache.tick
    };
    match cache.map.get_mut(source) {
        Some(CacheEntry::Loaded {
            image, last_used, ..
        }) => {
            *last_used = tick;
            AttachmentSnapshot::Loaded(image.clone())
        }
        Some(CacheEntry::Error { attempts, at }) => AttachmentSnapshot::Error {
            retry_in: retry_delay(attempts.saturating_sub(1)).saturating_sub(at.elapsed()),
        },
        Some(CacheEntry::Loading { .. }) => AttachmentSnapshot::Loading,
        None => {
            // Queued-send alias: the host materializes `pending://{id}/{name}`
            // at `{uploads}/{id8}-{name}` and rewrites the persisted ref to
            // that ABSOLUTE path — one the sender can't know up front (it's
            // the host's disk). The id8 basename prefix IS derivable though,
            // so the send seeds the bytes under an alias and this fallback
            // resolves the rewritten ref instantly instead of blanking the
            // thumbnail into a skeleton while the bytes round-trip
            // (2026-08-19 "photo disappears after it finishes sending").
            if let Some(image) = source
                .raster_mime
                .is_none()
                .then(|| upload_alias_id8(path))
                .flatten()
                .and_then(|id8| match cache.map.get(&alias_key(device_id, &id8)) {
                    Some(CacheEntry::Loaded { image, .. }) => Some(image.clone()),
                    _ => None,
                })
            {
                cache.insert_loaded(key(device_id, path), image.clone());
                return AttachmentSnapshot::Loaded(image);
            }
            AttachmentSnapshot::Loading
        }
    }
}

/// The uploadId fragment a committed upload's basename starts with
/// (`{id8}-{name}` per the engine's `Uploads::pending_target`). `None` when
/// the path can't be a committed upload.
fn upload_alias_id8(path: &str) -> Option<String> {
    let base = std::path::Path::new(path).file_name()?.to_str()?;
    let (id8, _) = base.split_at_checked(8)?;
    (base.as_bytes().get(8) == Some(&b'-') && id8.bytes().all(|b| b.is_ascii_alphanumeric()))
        .then(|| id8.to_string())
}

fn alias_key(device_id: &str, id8: &str) -> AttachmentKey {
    key(device_id, &format!("upload-alias://{id8}"))
}

/// Seed the just-sent image under its upload identity so the persisted
/// message's rewritten absolute ref (host-side path) resolves from the same
/// local bytes — see the alias fallback in [`attachment_snapshot`].
pub fn seed_attachment_alias(device_id: &str, upload_id: &str, name: &str, image: Arc<Image>) {
    let id8: String = upload_id.chars().take(8).collect();
    let source = alias_key(device_id, &id8);
    store_loaded_for(&source, name.to_string().into(), image);
}

/// Release gpui's decoded copies of evicted images: the asset-system entry
/// AND the sprite-atlas tiles (`ImageSource::evict` — `remove_asset` alone
/// left the tiles resident forever). Pass the window being updated when
/// calling from a render path, since that window is detached from
/// `App::windows` during its own update. Cheap when nothing was evicted.
pub fn flush_evicted(mut window: Option<&mut gpui::Window>, cx: &mut gpui::App) {
    let evicted = std::mem::take(
        &mut cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending_free,
    );
    for image in evicted {
        gpui::ImageSource::Image(image).evict(window.as_deref_mut(), cx);
    }
}

/// Claim the load for a source: `true` ⇒ the caller should start fetching now
/// (the entry is marked Loading so concurrent renders don't double-fetch).
/// Errored sources hand out a retry only after their backoff has elapsed.
pub fn begin_load(device_id: &str, path: &str) -> bool {
    begin_load_for(&key(device_id, path))
}

pub(crate) fn begin_load_for(source: &AttachmentKey) -> bool {
    let mut cache = cache().lock().unwrap_or_else(|e| e.into_inner());
    let entry = cache.map.entry(source.clone());
    match entry {
        std::collections::hash_map::Entry::Vacant(v) => {
            v.insert(CacheEntry::Loading { attempts: 0 });
            true
        }
        std::collections::hash_map::Entry::Occupied(mut o) => match o.get() {
            CacheEntry::Error { attempts, at }
                if at.elapsed() >= retry_delay(attempts.saturating_sub(1)) =>
            {
                let attempts = *attempts;
                o.insert(CacheEntry::Loading { attempts });
                true
            }
            _ => false,
        },
    }
}

/// A cancelled view/task must release its claim so reopening can retry it.
/// Completed loads are left alone, including completions waiting on a UI notify.
pub(crate) struct AttachmentLoadGuard(pub AttachmentKey);

impl Drop for AttachmentLoadGuard {
    fn drop(&mut self) {
        let mut cache = cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry @ CacheEntry::Loading { .. }) = cache.map.get_mut(&self.0) {
            let CacheEntry::Loading { attempts } = entry else {
                unreachable!()
            };
            *entry = CacheEntry::Error {
                attempts: attempts.saturating_add(1),
                at: Instant::now(),
            };
        }
    }
}

pub fn store_loaded(device_id: &str, path: &str, name: SharedString, image: Arc<Image>) {
    store_loaded_for(&key(device_id, path), name, image);
}

pub(crate) fn store_loaded_for(source: &AttachmentKey, name: SharedString, image: Arc<Image>) {
    cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert_loaded(source.clone(), CachedAttachmentImage { name, image });
}

pub fn store_error(device_id: &str, path: &str) {
    store_error_for(&key(device_id, path));
}

pub(crate) fn store_error_for(source: &AttachmentKey) {
    let mut cache = cache().lock().unwrap_or_else(|e| e.into_inner());
    let attempts = match cache.map.get(source) {
        Some(CacheEntry::Loading { attempts }) => attempts + 1,
        Some(CacheEntry::Error { attempts, .. }) => *attempts,
        _ => 1,
    };
    cache.map.insert(
        source.clone(),
        CacheEntry::Error {
            attempts,
            at: Instant::now(),
        },
    );
}

/// Seed the cache after a successful upload (composer send path) so the just-
/// sent bubble's thumbnails render from local bytes instead of a round-trip.
pub fn seed_attachment(device_id: &str, path: &str, name: &str, image: Arc<Image>) {
    store_loaded(device_id, path, name.to_string().into(), image);
}

/// Seed a staged image or its rendered document thumbnail.
pub fn seed_staged(device_id: &str, path: &str, att: &StagedAttachment) {
    seed_staged_with_thumbnail(device_id, path, att, None);
}

pub(crate) fn seed_staged_with_thumbnail(
    device_id: &str,
    path: &str,
    att: &StagedAttachment,
    thumbnail: Option<&Arc<Image>>,
) {
    if let Some(image) = att.image().or(thumbnail) {
        seed_attachment(device_id, path, &att.name, image.clone());
    }
}

pub(crate) fn seed_staged_alias(
    device_id: &str,
    upload_id: &str,
    att: &StagedAttachment,
    thumbnail: Option<&Arc<Image>>,
) {
    if let Some(image) = att.image().or(thumbnail) {
        seed_attachment_alias(device_id, upload_id, &att.name, image.clone());
    }
}

// ---------------------------------------------------------------------------
// Preview lightbox (attachment-ui.tsx AttachmentPreviewDialog)
// ---------------------------------------------------------------------------

/// A full-size preview target (staged strip or transcript thumbnail).
#[derive(Clone)]
pub struct PreviewImage {
    pub name: SharedString,
    pub image: Arc<Image>,
    pub(crate) viewer: crate::image_viewer::ImageView,
    /// Fill behind an image drawn on a transparent canvas (diagrams).
    pub(crate) plate: Option<gpui::Hsla>,
}

impl PreviewImage {
    pub fn new(name: impl Into<SharedString>, image: Arc<Image>) -> Self {
        Self {
            name: name.into(),
            image,
            viewer: Default::default(),
            plate: None,
        }
    }

    pub(crate) fn with_plate(mut self, plate: gpui::Hsla) -> Self {
        self.plate = Some(plate);
        self
    }
}

/// Shared image viewer over a dim scrim. Escape and a backdrop click close it;
/// dragging and zoom controls are consumed by the viewer.
pub fn lightbox(
    window: &mut gpui::Window,
    preview: &PreviewImage,
    focus: &gpui::FocusHandle,
    on_close: impl Fn(&mut gpui::Window, &mut gpui::App) + 'static,
    cx: &mut gpui::App,
) -> AnyElement {
    lightbox_with_size(window, preview, focus, None, on_close, cx)
}

/// Sanitized SVG variants retain their source's natural logical dimensions.
pub(crate) fn lightbox_with_size(
    window: &mut gpui::Window,
    preview: &PreviewImage,
    focus: &gpui::FocusHandle,
    natural_size: Option<Size<gpui::Pixels>>,
    on_close: impl Fn(&mut gpui::Window, &mut gpui::App) + 'static,
    cx: &mut gpui::App,
) -> AnyElement {
    lightbox_gallery(
        window,
        preview,
        focus,
        natural_size,
        None,
        false,
        on_close,
        cx,
    )
}

/// Where a lightbox sits in a set of images, and how it moves through them.
#[derive(Clone)]
pub(crate) struct LightboxNav {
    pub index: usize,
    pub count: usize,
    /// One preview per image for the strip under the viewer; `None` while
    /// an image is still being read.
    pub thumbs: Vec<Option<gpui::ImageSource>>,
    /// Survives image changes so one swipe moves one image.
    pub swipe: std::rc::Rc<std::cell::Cell<crate::image_viewer::Swipe>>,
    pub on_step: std::rc::Rc<dyn Fn(isize, &mut gpui::Window, &mut gpui::App)>,
}

/// [`lightbox_with_size`] that, given a `nav` over several images, steps
/// through them with the arrow buttons, the Left/Right keys, or a horizontal
/// swipe while the image is not panned.
pub(crate) fn lightbox_gallery(
    window: &mut gpui::Window,
    preview: &PreviewImage,
    focus: &gpui::FocusHandle,
    natural_size: Option<Size<gpui::Pixels>>,
    nav: Option<LightboxNav>,
    document: bool,
    on_close: impl Fn(&mut gpui::Window, &mut gpui::App) + 'static,
    cx: &mut gpui::App,
) -> AnyElement {
    let page_count = nav.as_ref().map(|nav| nav.count);
    let nav = nav.filter(|nav| nav.count > 1);
    let viewport = window.viewport_size();
    let view_width = f32::from(viewport.width);
    let view_height = f32::from(viewport.height);
    let card_width = (view_width * 0.9).min(560.0);
    let card_height = (view_height * 0.82).min(640.0);
    let strip = if nav.as_ref().is_some_and(|nav| !nav.thumbs.is_empty()) {
        GALLERY_STRIP_HEIGHT
    } else {
        0.0
    };
    let (max_w, max_h) = if document {
        (
            px((card_width - 32.0).max(0.0)),
            px((card_height - 120.0).max(0.0)),
        )
    } else {
        (
            px(view_width * 0.84),
            px((view_height * 0.84 - strip).max(0.0)),
        )
    };
    let natural_size = natural_size.or_else(|| {
        preview
            .image
            .clone()
            .use_render_image(window, cx)
            .map(|image| {
                let dimensions = image.size(0);
                gpui::size(
                    px(dimensions.width.0 as f32),
                    px(dimensions.height.0 as f32),
                )
            })
    });
    let content = match natural_size {
        Some(natural) => preview.viewer.render(
            preview.image.clone(),
            natural,
            None,
            preview.plate,
            px(16.),
            cx,
        ),
        None => div()
            .text_color(ink(0.6))
            .child(tr(cx, msg::chat::image_gallery_loading))
            .into_any_element(),
    };
    let on_close: std::rc::Rc<dyn Fn(&mut gpui::Window, &mut gpui::App)> =
        std::rc::Rc::new(on_close);
    let close_on_key = on_close.clone();
    let key_viewer = preview.viewer.clone();
    let press_state = preview.viewer.clone();
    let click_state = preview.viewer.clone();
    let (key_nav, wheel_nav) = (nav.clone(), nav.clone());
    let viewer = div()
        .w(max_w)
        .h(max_h)
        .relative()
        .child(content)
        .children(
            nav.as_ref()
                .map(|nav| gallery_arrow(nav, -1, msg::chat::image_gallery_previous, cx)),
        )
        .children(
            nav.as_ref()
                .map(|nav| gallery_arrow(nav, 1, msg::chat::image_gallery_next, cx)),
        );
    let body = if document {
        let theme = crate::theme::Theme::of(cx);
        div()
            .id("document-preview-card")
            .w(px(card_width))
            .h(px(card_height))
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.bg)
            .flex()
            .flex_col()
            .items_center()
            .overflow_hidden()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .w_full()
                    .h(px(56.0))
                    .px(px(16.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.text)
                            .child(preview.name.clone()),
                    )
                    .child(preview_close_button(on_close.clone())),
            )
            .child(viewer)
            .child(
                div()
                    .h(px(64.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(theme.text_muted)
                    .child(page_count.map_or_else(String::new, |count| {
                        format!("{count} {}", if count == 1 { "page" } else { "pages" })
                    })),
            )
            .into_any_element()
    } else {
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(12.0))
            .child(
                div()
                    .absolute()
                    .top(px(18.0))
                    .right(px(18.0))
                    .child(preview_close_button(on_close.clone())),
            )
            .child(viewer)
            .child(
                div()
                    .max_w(max_w)
                    .overflow_hidden()
                    .flex()
                    .gap(px(8.0))
                    .text_size(crate::typography::text_xs())
                    .text_color(ink(0.45))
                    .children(nav.as_ref().map(|nav| {
                        div().flex_none().text_color(ink(0.7)).child(format!(
                            "{} / {}",
                            nav.index + 1,
                            nav.count
                        ))
                    }))
                    .child(div().min_w_0().truncate().child(preview.name.clone())),
            )
            .children(
                nav.as_ref()
                    .filter(|nav| !nav.thumbs.is_empty())
                    .map(|nav| gallery_strip(nav, max_w, cx)),
            )
            .into_any_element()
    };
    gpui::deferred(
        gpui::anchored()
            .position(gpui::point(px(0.0), px(0.0)))
            .child(
                div()
                    .id("attachment-lightbox")
                    .occlude()
                    .track_focus(focus)
                    .w(viewport.width)
                    .h(viewport.height)
                    .bg(crate::popover::scrim_alpha(0.7))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_key_down(move |event: &gpui::KeyDownEvent, window, cx| {
                        if key_viewer.key(event, cx) {
                            return;
                        }
                        match event.keystroke.key.as_str() {
                            "escape" => {
                                cx.stop_propagation();
                                close_on_key(window, cx);
                            }
                            "left" | "right" if let Some(nav) = &key_nav => {
                                cx.stop_propagation();
                                (nav.on_step)(
                                    if event.keystroke.key == "left" { -1 } else { 1 },
                                    window,
                                    cx,
                                );
                            }
                            _ => {}
                        }
                    })
                    .capture_any_mouse_down(move |event, _, _| {
                        if event.button == gpui::MouseButton::Left {
                            press_state.begin_click();
                        }
                    })
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        if !click_state.dragged() {
                            on_close(window, cx);
                        }
                    })
                    .on_scroll_wheel(move |event, window, cx| {
                        cx.stop_propagation();
                        if let Some(nav) = &wheel_nav {
                            let mut swipe = nav.swipe.get();
                            let step = swipe.feed(event.delta, std::time::Instant::now());
                            nav.swipe.set(swipe);
                            if let Some(step) = step {
                                (nav.on_step)(step, window, cx);
                            }
                        }
                    })
                    .child(body),
            ),
    )
    .priority(3)
    .into_any_element()
}

fn preview_close_button(
    on_close: std::rc::Rc<dyn Fn(&mut gpui::Window, &mut gpui::App)>,
) -> AnyElement {
    div()
        .id("attachment-preview-close")
        .size(px(32.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .role(gpui::Role::Button)
        .aria_label("Close preview")
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_close(window, cx);
        })
        .child(
            crate::icons::icon(crate::icons::CLOSE)
                .size(px(20.0))
                .text_color(ink(0.8)),
        )
        .into_any_element()
}

const GALLERY_THUMB_HEIGHT: f32 = 60.0;
/// The strip and the gap above it.
const GALLERY_STRIP_HEIGHT: f32 = GALLERY_THUMB_HEIGHT + 24.0;

/// The previews under a gallery: the current image is outlined, a click on
/// another jumps to it. Scrolls sideways when the set is wider than the view.
fn gallery_strip(nav: &LightboxNav, max_w: gpui::Pixels, cx: &gpui::App) -> AnyElement {
    let accent = crate::theme::Theme::of(cx).accent;
    let thumbs = nav.thumbs.iter().enumerate().map(|(ix, thumb)| {
        let current = ix == nav.index;
        let on_step = nav.on_step.clone();
        let step = ix as isize - nav.index as isize;
        div()
            .id(("lightbox-thumb", ix))
            .flex_none()
            .w(px(GALLERY_THUMB_HEIGHT * 4.0 / 3.0))
            .h(px(GALLERY_THUMB_HEIGHT))
            .rounded(px(11.0))
            .overflow_hidden()
            .border_2()
            .border_color(if current {
                accent
            } else {
                gpui::transparent_black()
            })
            .bg(ink(0.08))
            .opacity(if current { 1.0 } else { 0.55 })
            .hover(|style| style.opacity(1.0))
            .cursor_pointer()
            .role(gpui::Role::Button)
            .aria_label(tr(cx, |l| {
                msg::chat::image_gallery_thumbnail(l, ix + 1, "")
            }))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                if step != 0 {
                    on_step(step, window, cx);
                }
            })
            .children(thumb.clone().map(|image| {
                gpui::img(image)
                    .size_full()
                    .rounded(px(9.0))
                    .object_fit(gpui::ObjectFit::Cover)
            }))
    });
    div()
        .id("lightbox-strip")
        .occlude()
        .max_w(max_w)
        .h(px(GALLERY_THUMB_HEIGHT + 4.0))
        .flex()
        .flex_row()
        .gap(px(6.0))
        .overflow_x_scroll()
        .on_click(|_, _, cx| cx.stop_propagation())
        .children(thumbs)
        .into_any_element()
}

/// A round previous/next button over the side of the image. It is hidden at
/// the ends of the set rather than wrapping around.
fn gallery_arrow(
    nav: &LightboxNav,
    step: isize,
    label: fn(&zuse_i18n::Localizer) -> String,
    cx: &gpui::App,
) -> AnyElement {
    let target = nav.index as isize + step;
    if target < 0 || target >= nav.count as isize {
        return div().into_any_element();
    }
    let on_step = nav.on_step.clone();
    let glyph = if step < 0 {
        crate::icons::ARROW_LEFT
    } else {
        crate::icons::ARROW_RIGHT
    };
    div()
        .id(if step < 0 {
            "lightbox-previous"
        } else {
            "lightbox-next"
        })
        .absolute()
        .top_0()
        .bottom_0()
        .when(step < 0, |side| side.left(px(8.0)))
        .when(step > 0, |side| side.right(px(8.0)))
        .flex()
        .items_center()
        .child(
            div()
                .id("lightbox-arrow")
                .occlude()
                .size(px(40.0))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(crate::popover::scrim_alpha(0.55))
                .hover(|style| style.bg(crate::popover::scrim_alpha(0.8)))
                .cursor_pointer()
                .role(gpui::Role::Button)
                .aria_label(tr(cx, label))
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    on_step(step, window, cx);
                })
                .child(
                    crate::icons::icon(glyph)
                        .size(px(18.0))
                        .text_color(ink(0.9)),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_regular_file_stages_with_its_exact_bytes() {
        let dir = tempfile::tempdir().unwrap();
        for (name, bytes) in [
            ("notes.md", &b"# notes\n"[..]),
            ("archive.tar.gz", &[0x1f, 0x8b, 0, 0xff][..]),
            ("LICENSE", b"MIT"),
            ("empty.txt", b""),
        ] {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            let staged = stage_file(&path).unwrap();
            assert_eq!(staged.name, name);
            assert_eq!(staged.bytes(), bytes);
            assert!(staged.image().is_none());
        }
        // An image still keeps its thumbnail.
        let png = dir.path().join("a.png");
        std::fs::write(&png, b"not decoded here").unwrap();
        assert!(stage_file(&png).unwrap().image().is_some());
    }

    #[test]
    fn a_staged_name_cannot_add_attachment_lines() {
        let staged = StagedAttachment::from_file("a\n- injected.md", Vec::new());
        assert_eq!(staged.name, "a_- injected.md");
    }

    #[test]
    fn upload_chunk_fits_the_relay_frame_ceiling() {
        // Cloudflare caps a WebSocket message at 1 MiB; the chunk rides one
        // relay frame with a small JSON envelope + uleb header.
        assert!(UPLOAD_CHUNK_B64_CHARS + 1_024 < 1_048_576);
        // A slice of the whole-file base64 must stay independently decodable.
        assert_eq!(UPLOAD_CHUNK_B64_CHARS % 4, 0);
    }

    #[test]
    fn chunk_ranges_cover_the_buffer_exactly() {
        // Empty file: one empty chunk (the commit needs the id staged).
        assert_eq!(chunk_ranges(0), vec![(0, 0..0)]);
        // Exact multiple: no trailing empty chunk.
        let exact = chunk_ranges(UPLOAD_CHUNK_B64_CHARS * 2);
        assert_eq!(exact.len(), 2);
        assert_eq!(
            exact[1],
            (1, UPLOAD_CHUNK_B64_CHARS..UPLOAD_CHUNK_B64_CHARS * 2)
        );
        // Partial tail.
        let partial = chunk_ranges(UPLOAD_CHUNK_B64_CHARS + 7);
        assert_eq!(partial.len(), 2);
        assert_eq!(
            partial[1],
            (1, UPLOAD_CHUNK_B64_CHARS..UPLOAD_CHUNK_B64_CHARS + 7)
        );
        // Ranges tile the buffer: contiguous, in order, fully covering.
        let mut expected_start = 0;
        for (seq, range) in &partial {
            assert_eq!(range.start, expected_start, "seq {seq} contiguous");
            expected_start = range.end;
        }
        assert_eq!(expected_start, UPLOAD_CHUNK_B64_CHARS + 7);
    }
}

#[cfg(test)]
mod generated_image_tests {
    use super::*;

    struct FileRpc(Vec<u8>);

    #[async_trait::async_trait]
    impl zuse_rpc::RpcService for FileRpc {
        async fn handle(
            &self,
            _: &str,
            _: serde_json::Value,
        ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
            zuse_rpc::RpcReply::value(&serde_json::json!({
                "name": "ab12cd34-notes.md",
                "mimeType": "application/octet-stream",
                "data": BASE64.encode(&self.0),
                "nextOffset": self.0.len(),
                "done": true,
            }))
        }
    }

    #[tokio::test]
    async fn a_queued_file_reads_back_with_its_bytes_and_display_name() {
        let executor = gpui_platform::background_executor();
        for bytes in [b"# notes\n".to_vec(), Vec::new()] {
            let engine = EngineHandle::from_test_client(zuse_rpc::memory_client(Arc::new(
                FileRpc(bytes.clone()),
            )));
            let file = read_attachment_file(&engine, &executor, None, "/uploads/ab12cd34-notes.md")
                .await
                .unwrap();
            assert_eq!(file.name, "notes.md");
            assert_eq!(file.bytes(), bytes);
            assert!(file.image().is_none());
            // An image read-back never accepts an empty body.
            if bytes.is_empty() {
                let image = read_attachment_image(
                    &engine,
                    &executor,
                    None,
                    "/uploads/ab12cd34-notes.md",
                    None,
                )
                .await;
                assert!(image.is_none());
            }
        }
    }

    #[test]
    fn default_png_compression_is_lossless_and_smaller_than_fast() {
        let mut rgba = image::RgbaImage::new(640, 360);
        for (x, y, pixel) in rgba.enumerate_pixels_mut() {
            let panel = if x < 160 {
                [24u8, 24, 28, 255]
            } else if ((x / 8) + (y / 14)) % 7 == 0 && (x % 3 == 0 || y % 2 == 0) {
                [210, 220, 235, 255]
            } else {
                [
                    (32 + ((x * 3 + y * 5) % 48)) as u8,
                    (36 + ((x + y * 2) % 40)) as u8,
                    (44 + ((x * 2 + y) % 52)) as u8,
                    255,
                ]
            };
            *pixel = image::Rgba(panel);
        }
        let img = image::DynamicImage::ImageRgba8(rgba.clone());

        let mut fast = std::io::Cursor::new(Vec::new());
        img.write_with_encoder(image::codecs::png::PngEncoder::new_with_quality(
            &mut fast,
            image::codecs::png::CompressionType::Fast,
            image::codecs::png::FilterType::Adaptive,
        ))
        .unwrap();
        let fast_bytes = fast.into_inner();
        let default_bytes = encode_png(&img).expect("png encoding succeeds");

        let decoded = image::load_from_memory(&default_bytes).unwrap().to_rgba8();
        assert_eq!(
            decoded.as_raw(),
            rgba.as_raw(),
            "PNG round-trip must be lossless"
        );
        let saved = 100.0 * (1.0 - default_bytes.len() as f64 / fast_bytes.len() as f64);
        println!(
            "MEASURED_PR8_PNG fast={} default={} saved={:.1}%",
            fast_bytes.len(),
            default_bytes.len(),
            saved
        );
        assert!(default_bytes.len() <= fast_bytes.len());
    }
}
