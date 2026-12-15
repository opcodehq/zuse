//! Effects remain cached source-space images; a separate alpha mask follows layout.
use crate::new_thread_background_mask::{AnimationFrame, crop_for_adjustment};
use crate::settings::{NewThreadBackgroundAdjustment, NewThreadBackgroundEffect};
use crate::theme::Theme;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

/// Hold the displayed artwork during loading, then crossfade to the ready image.
/// Finish each blend before adopting another image to keep rapid changes smooth.
#[derive(Default)]
pub(crate) struct Readiness {
    current: Option<Arc<WallpaperRaster>>,
    previous: Option<Arc<WallpaperRaster>>,
    current_adjustment: NewThreadBackgroundAdjustment,
    previous_adjustment: NewThreadBackgroundAdjustment,
    current_path: Option<PathBuf>,
    previous_path: Option<PathBuf>,
    started: Option<Instant>,
}

pub(crate) struct ArtworkFrame {
    pub current: Option<Arc<WallpaperRaster>>,
    pub previous: Option<Arc<WallpaperRaster>>,
    pub current_adjustment: NewThreadBackgroundAdjustment,
    pub previous_adjustment: NewThreadBackgroundAdjustment,
    pub mix: f32,
    pub active: bool,
}

fn crossfade_mix(start: Instant, now: Instant) -> f32 {
    let spec = crate::motion::WALLPAPER_CROSSFADE;
    let duration = spec.total().mul_f32(crate::motion::speed_scale());
    spec.progress(now.saturating_duration_since(start).as_secs_f32() / duration.as_secs_f32())
}

impl Readiness {
    pub fn frame(
        &mut self,
        image: Option<Arc<WallpaperRaster>>,
        path: Option<&Path>,
        adjustment: NewThreadBackgroundAdjustment,
        enabled: bool,
        reduced: bool,
        now: Instant,
    ) -> ArtworkFrame {
        let progress = self.started.map_or(1.0, |start| crossfade_mix(start, now));
        if reduced || progress >= 1.0 {
            self.previous = None;
            self.previous_path = None;
            self.started = None;
        }
        // Effects may still be loading, but a crop belongs to the source path,
        // not its effect raster. Replacement images keep their own framing.
        if path.is_some()
            && path == self.current_path.as_deref()
            && adjustment.quarter_turns == self.current_adjustment.quarter_turns
        {
            self.current_adjustment = adjustment.normalized();
        }
        if path.is_some()
            && path == self.previous_path.as_deref()
            && adjustment.quarter_turns == self.previous_adjustment.quarter_turns
        {
            self.previous_adjustment = adjustment.normalized();
        }
        // None while enabled means "still loading", not "remove artwork".
        if self.started.is_none() && (!enabled || image.is_some()) {
            let target = if enabled { image } else { None };
            if self.current.as_ref().map(|image| image.id) != target.as_ref().map(|image| image.id)
            {
                self.previous = self.current.take();
                self.previous_adjustment = self.current_adjustment;
                self.previous_path = self.current_path.take();
                self.current = target;
                self.current_adjustment = adjustment.normalized();
                self.current_path = path.map(Path::to_path_buf);
                if reduced {
                    self.previous = None;
                    self.previous_path = None;
                } else {
                    self.started = Some(now);
                }
            }
        }
        ArtworkFrame {
            current: self.current.clone(),
            previous: self.previous.clone(),
            current_adjustment: self.current_adjustment,
            previous_adjustment: self.previous_adjustment,
            mix: self.started.map_or(1.0, |start| crossfade_mix(start, now)),
            active: self.started.is_some(),
        }
    }
}
type EffectEntry = (
    (NewThreadBackgroundEffect, bool, u8),
    Option<Arc<WallpaperRaster>>,
);
type PhotoKey = (gpui::ImageId, u8, u8);

#[derive(Debug, Default)]
struct PhotoRaster {
    pending: bool,
    ready: Option<(PhotoKey, Arc<WallpaperRaster>)>,
}

/// The finished pixels and their contrast data travel together through the
/// raster cache and crossfade, including while a replacement is loading.
#[derive(Debug)]
pub(crate) struct WallpaperRaster {
    pub image: Arc<gpui::RenderImage>,
    contrast: Vec<LumaGrid>,
}

impl WallpaperRaster {
    fn new(frames: Vec<image::Frame>) -> Arc<Self> {
        let contrast = frames
            .iter()
            .map(|frame| LumaGrid::new(frame.buffer()))
            .collect();
        Arc::new(Self {
            image: Arc::new(gpui::RenderImage::new(frames)),
            contrast,
        })
    }
}

impl std::ops::Deref for WallpaperRaster {
    type Target = gpui::RenderImage;

    fn deref(&self) -> &Self::Target {
        &self.image
    }
}

impl ArtworkFrame {
    pub(crate) fn backdrop_is_dark(
        &self,
        hero: gpui::Bounds<gpui::Pixels>,
        composer: Option<gpui::Bounds<gpui::Pixels>>,
        look: crate::settings::WallpaperLook,
        canvas: gpui::Hsla,
        opacity: f32,
        previous: AnimationFrame,
        current: AnimationFrame,
    ) -> Option<bool> {
        use crate::new_thread_background_mask::{
            CUTOUT_REVEAL_OPACITY, artwork_masks, sample_mask,
        };
        let composer = composer.unwrap_or_else(|| {
            gpui::Bounds::new(
                gpui::point(hero.left(), hero.bottom() + gpui::px(200.0)),
                hero.size,
            )
        });
        let masks = artwork_masks(hero, composer, look);
        let size = (f32::from(hero.size.width), f32::from(hero.size.height));
        let layers = [
            (
                &self.previous,
                self.previous_adjustment,
                previous,
                1.0 - self.mix,
            ),
            (&self.current, self.current_adjustment, current, self.mix),
        ];
        let gpui::Rgba { r, g, b, .. } = canvas.into();
        let canvas_luma = (r * 0.2126 + g * 0.7152 + b * 0.0722) * 255.0;
        let mut total = 0.0;
        let mut has_artwork = false;
        // Sample the same upper-middle band as before, applying each paint pass
        // at its own alpha before compositing the next transition layer.
        for row in 0..12 {
            let y = 0.2 + (row as f32 + 0.5) / 12.0 * 0.4;
            for col in 0..24 {
                let x = (col as f32 + 0.5) / 24.0;
                let point = gpui::point(
                    hero.left() + gpui::px(x * size.0),
                    hero.top() + gpui::px(y * size.1),
                );
                let pass = [
                    sample_mask(masks[0], point) * CUTOUT_REVEAL_OPACITY,
                    sample_mask(masks[1], point),
                ];
                let mut backdrop = canvas_luma;
                for (raster, adjustment, frame, weight) in layers {
                    let Some(raster) = raster else { continue };
                    let image_size = raster.image.size(frame.index);
                    let crop = crop_for_adjustment(
                        (image_size.width.0 as f32, image_size.height.0 as f32),
                        size,
                        adjustment,
                    );
                    let [luma, alpha] = raster.contrast[frame.index]
                        .sample(crop[0] + x * crop[2], crop[1] + y * crop[3]);
                    for mask in pass {
                        let coverage = (opacity * weight * mask).clamp(0.0, 1.0);
                        if coverage * alpha > 0.0 {
                            has_artwork = true;
                        }
                        backdrop = luma * coverage + backdrop * (1.0 - alpha * coverage);
                    }
                }
                total += backdrop;
            }
        }
        has_artwork.then_some(total / (12.0 * 24.0) < 140.0)
    }
}

/// Coarse grid of premultiplied luma and alpha from the finished BGRA pixels.
#[derive(Debug)]
struct LumaGrid {
    columns: u32,
    rows: u32,
    cells: Box<[[f32; 2]]>,
}

impl LumaGrid {
    fn new(pixels: &image::RgbaImage) -> Self {
        let (width, height) = pixels.dimensions();
        let columns = width.clamp(1, 32);
        let rows = height.clamp(1, 32);
        let mut sums = vec![[0u64; 3]; (columns * rows) as usize];
        for (x, y, pixel) in pixels.enumerate_pixels() {
            let [b, g, r, a] = pixel.0.map(u64::from);
            let cell = &mut sums[((y * rows / height) * columns + (x * columns / width)) as usize];
            cell[0] += (2126 * r + 7152 * g + 722 * b) * a;
            cell[1] += a;
            cell[2] += 1;
        }
        let cells = sums
            .into_iter()
            .map(|[luma, alpha, count]| {
                let alpha_scale = 255.0 * count.max(1) as f32;
                [
                    luma as f32 / (10_000.0 * alpha_scale),
                    alpha as f32 / alpha_scale,
                ]
            })
            .collect();
        Self {
            columns,
            rows,
            cells,
        }
    }

    fn sample(&self, x: f32, y: f32) -> [f32; 2] {
        let column = ((x * self.columns as f32) as u32).min(self.columns - 1);
        let row = ((y * self.rows as f32) as u32).min(self.rows - 1);
        self.cells[(row * self.columns + column) as usize]
    }
}

/// One decoded source frame at raster resolution.
#[derive(Debug)]
struct FrameData {
    width: u32,
    height: u32,
    pixels: Box<[u8]>,
    colors: Box<[[u8; 4]]>,
}

#[derive(Debug)]
struct BackgroundLuminance {
    /// Every frame with its display time; a still image has exactly one.
    frames: Vec<(FrameData, image::Delay)>,
    effects: Mutex<Vec<EffectEntry>>,
    photo: Mutex<PhotoRaster>,
}

/// Effects and color sampling read the first frame unless they iterate.
impl std::ops::Deref for BackgroundLuminance {
    type Target = FrameData;

    fn deref(&self) -> &FrameData {
        &self.frames[0].0
    }
}
impl BackgroundLuminance {
    fn rotated_raster(
        self: &Arc<Self>,
        effect: NewThreadBackgroundEffect,
        light: bool,
        turns: u8,
        cx: &mut gpui::App,
    ) -> Option<Arc<WallpaperRaster>> {
        let mut effects = self.effects.lock().unwrap();
        let key = (
            effect,
            light
                && !matches!(
                    effect,
                    NewThreadBackgroundEffect::Dither
                        | NewThreadBackgroundEffect::None
                        | NewThreadBackgroundEffect::Grain
                ),
            turns,
        );
        if let Some((_, image)) = effects.iter().find(|(cached, _)| *cached == key) {
            return image.clone();
        }
        // None marks the single pending job for this source/effect, not a viewport.
        effects.push((key, None));
        drop(effects);
        let source = self.clone();
        cx.spawn(async move |cx| {
            let worker = source.clone();
            let image = cx
                .background_executor()
                .spawn(async move { worker.render_image(effect, light, turns) })
                .await;
            cx.update(|cx| {
                let evicted = {
                    let mut effects = source.effects.lock().unwrap();
                    if let Some((_, ready)) = effects.iter_mut().find(|(cached, _)| *cached == key)
                    {
                        *ready = Some(image);
                    }
                    // An animation's raster holds every frame, so keep only
                    // a few. Evict the oldest finished ones beyond that cap,
                    // never the one just made: views showing different
                    // effects at once (hero and Compare original) both keep
                    // theirs instead of evicting each other in a loop.
                    let mut evicted = Vec::new();
                    if source.frames.len() > 1 {
                        let ready = effects.iter().filter(|(_, image)| image.is_some()).count();
                        let mut excess = ready.saturating_sub(MAX_ANIMATED_RASTERS);
                        effects.retain_mut(|(cached, image)| {
                            if excess > 0 && *cached != key && image.is_some() {
                                excess -= 1;
                                evicted.extend(image.take());
                                false
                            } else {
                                true
                            }
                        });
                    }
                    evicted
                };
                for image in evicted {
                    cx.drop_image(image.image.clone(), None);
                }
                cx.refresh_windows();
            });
        })
        .detach();
        None
    }
    /// The effect raster, or the plain image while the effect is still being
    /// computed, so switching effects never blanks the backdrop.
    fn effect_or_plain(
        self: &Arc<Self>,
        effect: NewThreadBackgroundEffect,
        light: bool,
        turns: u8,
        cx: &mut gpui::App,
    ) -> Option<Arc<WallpaperRaster>> {
        self.rotated_raster(effect, light, turns, cx)
            .or_else(|| self.rotated_raster(NewThreadBackgroundEffect::None, light, turns, cx))
    }

    fn render_image(
        &self,
        effect: NewThreadBackgroundEffect,
        light: bool,
        turns: u8,
    ) -> Arc<WallpaperRaster> {
        let frames = self
            .frames
            .iter()
            .map(|(frame, delay)| {
                let pixels = frame.effect_pixels(effect, light);
                let pixels = match turns % 4 {
                    1 => image::imageops::rotate90(&pixels),
                    2 => image::imageops::rotate180(&pixels),
                    3 => image::imageops::rotate270(&pixels),
                    _ => pixels,
                };
                image::Frame::from_parts(pixels, 0, 0, *delay)
            })
            .collect::<Vec<_>>();
        WallpaperRaster::new(frames)
    }
}

impl FrameData {
    /// This frame through `effect`, as the BGRA bytes `RenderImage` consumes.
    fn effect_pixels(&self, effect: NewThreadBackgroundEffect, light: bool) -> image::RgbaImage {
        match effect {
            NewThreadBackgroundEffect::None => {
                image::RgbaImage::from_fn(self.width, self.height, |x, y| {
                    let [r, g, b, a] = self.rgba(x, y);
                    image::Rgba([b, g, r, a])
                })
            }
            NewThreadBackgroundEffect::Dither => self.dither_pixels(),
            NewThreadBackgroundEffect::Grain => self.grain_pixels(),
            NewThreadBackgroundEffect::Vignette => self.vignette_pixels(light),
            NewThreadBackgroundEffect::Scanlines => self.scanline_pixels(light),
        }
    }

    /// Source pixels per effect "dot". Rasters are drawn at source resolution
    /// (up to 2048px) and scaled to the window, so a fixed 1–2px pattern
    /// vanishes or turns to moiré on screen; scale it with the image instead.
    fn unit(&self) -> u32 {
        (self.width.max(self.height) / 680).max(1)
    }

    fn rgba(&self, x: u32, y: u32) -> [u8; 4] {
        self.colors[(y.min(self.height - 1) * self.width + x.min(self.width - 1)) as usize]
    }

    fn luma(&self, x: u32, y: u32) -> u8 {
        self.pixels[(y.min(self.height - 1) * self.width + x.min(self.width - 1)) as usize]
    }

    /// Film grain: clustered monochrome noise, strongest in the midtones
    /// where real grain reads, gentle in deep shadows and highlights.
    fn grain_pixels(&self) -> image::RgbaImage {
        let size = (self.unit() / 2).max(1);
        image::RgbaImage::from_fn(self.width, self.height, |x, y| {
            let [red, green, blue, alpha] = self.rgba(x, y);
            let noise = hash_unit(x / size, y / size) * 2.0 - 1.0;
            let tone = f32::from(self.luma(x, y)) / 255.0;
            let amount = 34.0 * (0.35 + 0.65 * (1.0 - (2.0 * tone - 1.0).abs()));
            let grain = |channel: u8| (f32::from(channel) + noise * amount).clamp(0.0, 255.0) as u8;
            image::Rgba([grain(blue), grain(green), grain(red), alpha])
        })
    }

    fn vignette_pixels(&self, light: bool) -> image::RgbaImage {
        let width = self.width.saturating_sub(1).max(1) as f32;
        let height = self.height.saturating_sub(1).max(1) as f32;
        image::RgbaImage::from_fn(self.width, self.height, |x, y| {
            let [red, green, blue, alpha] = self.colors[(y * self.width + x) as usize];
            let horizontal = 2.0 * x as f32 / width - 1.0;
            let vertical = 2.0 * y as f32 / height - 1.0;
            let distance = (horizontal * horizontal + vertical * vertical) * 0.5;
            let edge = ((distance - 0.15) / 0.85).clamp(0.0, 1.0);
            let strength = edge * edge * (3.0 - 2.0 * edge) * if light { 0.30 } else { 0.55 };
            let paper = if light { 255.0 } else { 0.0 };
            let fade =
                |channel: u8| (f32::from(channel) * (1.0 - strength) + paper * strength) as u8;
            image::Rgba([fade(blue), fade(green), fade(red), alpha])
        })
    }

    /// CRT scanlines: a dark line every few screen pixels, with a slight
    /// bloom on the lit rows so the image keeps its brightness.
    fn scanline_pixels(&self, light: bool) -> image::RgbaImage {
        let line = self.unit().max(2);
        let period = line * 3;
        image::RgbaImage::from_fn(self.width, self.height, |x, y| {
            let [r, g, b, a] = self.rgba(x, y);
            let dark = y % period < line;
            let channel = |value: u8| {
                let value = f32::from(value);
                (if light {
                    if dark {
                        value + (255.0 - value) * 0.42
                    } else {
                        value
                    }
                } else if dark {
                    value * 0.38
                } else {
                    value * 1.08
                })
                .clamp(0.0, 255.0) as u8
            };
            image::Rgba([channel(b), channel(g), channel(r), a])
        })
    }

    /// Ordered (Bayer) dither: each chunky dot is either its color at full
    /// strength or near-black, so gradients turn into a dot pattern.
    fn dither_pixels(&self) -> image::RgbaImage {
        const BAYER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
        let dot = self.unit().max(2);
        image::RgbaImage::from_fn(self.width, self.height, |x, y| {
            let (dx, dy) = (x / dot, y / dot);
            let [r, g, b, _] = dither_color(
                self.rgba(dx * dot + dot / 2, dy * dot + dot / 2),
                BAYER[dy as usize % 4][dx as usize % 4],
            );
            // RenderImage consumes BGRA.
            image::Rgba([b, g, r, self.rgba(x, y)[3]])
        })
    }
}

type Source = Arc<Mutex<Option<Arc<BackgroundLuminance>>>>;
type Cache = Vec<(PathBuf, Source)>;
static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();

fn decode_source(bytes: &[u8]) -> Option<Arc<BackgroundLuminance>> {
    let image = crate::new_thread_background_image::decode(bytes).ok()?;
    Some(source_from_bytes(bytes, &image))
}

/// Animated GIF/WebP sources keep their frames; anything else is a still.
fn source_from_bytes(bytes: &[u8], first: &image::DynamicImage) -> Arc<BackgroundLuminance> {
    match animation_frames(bytes) {
        Some(frames) => source_from_frames(frames),
        None => source_from_image(first),
    }
}

fn source_from_image(image: &image::DynamicImage) -> Arc<BackgroundLuminance> {
    source_from_frames(vec![(
        frame_data(image, STILL_MAX_SIDE),
        image::Delay::from_numer_denom_ms(0, 1),
    )])
}

fn source_from_frames(frames: Vec<(FrameData, image::Delay)>) -> Arc<BackgroundLuminance> {
    Arc::new(BackgroundLuminance {
        frames,
        effects: Mutex::new(Vec::new()),
        photo: Mutex::default(),
    })
}

fn frame_data(image: &image::DynamicImage, max_side: u32) -> FrameData {
    let resized;
    let proxy = if image.width() > max_side || image.height() > max_side {
        resized = image.thumbnail(max_side, max_side);
        &resized
    } else {
        image
    };
    let gray = proxy.to_luma8();
    let (width, height) = gray.dimensions();
    FrameData {
        width,
        height,
        pixels: gray.into_raw().into_boxed_slice(),
        colors: proxy.to_rgba8().pixels().map(|pixel| pixel.0).collect(),
    }
}

const STILL_MAX_SIDE: u32 = 2048;
/// Finished effect rasters kept per animated source.
const MAX_ANIMATED_RASTERS: usize = 3;
/// Animated frames are smaller: every frame is held decoded, and again per
/// effect raster, so the whole animation shares a pixel budget.
const ANIMATION_MAX_SIDE: u32 = 960;
const ANIMATION_PIXEL_BUDGET: u64 = 24_000_000;
const ANIMATION_MAX_FRAMES: usize = 240;

/// Decode an animated GIF or WebP frame by frame, shrinking each as it
/// arrives so a long, large animation never sits in memory at full size.
/// Stops at the frame or pixel budget; returns `None` for stills.
fn animation_frames(bytes: &[u8]) -> Option<Vec<(FrameData, image::Delay)>> {
    use image::AnimationDecoder as _;
    let cursor = std::io::Cursor::new(bytes);
    let frames = match image::guess_format(bytes).ok()? {
        image::ImageFormat::Gif => image::codecs::gif::GifDecoder::new(cursor)
            .ok()?
            .into_frames(),
        image::ImageFormat::WebP => {
            let decoder = image::codecs::webp::WebPDecoder::new(cursor).ok()?;
            if !decoder.has_animation() {
                return None;
            }
            decoder.into_frames()
        }
        _ => return None,
    };
    let mut decoded = Vec::new();
    let mut budget = ANIMATION_PIXEL_BUDGET;
    for frame in frames.take(ANIMATION_MAX_FRAMES) {
        let frame = frame.ok()?;
        let delay = playable_delay(frame.delay());
        let data = frame_data(
            &image::DynamicImage::ImageRgba8(frame.into_buffer()),
            ANIMATION_MAX_SIDE,
        );
        let pixels = u64::from(data.width) * u64::from(data.height);
        if pixels > budget {
            break;
        }
        budget -= pixels;
        decoded.push((data, delay));
    }
    (decoded.len() > 1).then_some(decoded)
}

/// Browsers treat GIF delays under 20ms as 100ms; so do we, so "as fast as
/// possible" animations don't spin the renderer.
fn playable_delay(delay: image::Delay) -> image::Delay {
    let (numer, denom) = delay.numer_denom_ms();
    if numer < denom.saturating_mul(20) {
        image::Delay::from_numer_denom_ms(100, 1)
    } else {
        delay
    }
}

/// Fully decoded source and selected effect, built on the background executor.
pub(crate) struct PreloadedArtwork(Arc<BackgroundLuminance>);

impl PreloadedArtwork {
    /// Takes the image the caller already decoded to validate the candidate,
    /// so a full-resolution wallpaper is decoded once per preload.
    pub fn load(
        bytes: &[u8],
        image: &image::DynamicImage,
        effect: NewThreadBackgroundEffect,
        light: bool,
    ) -> Self {
        let source = source_from_bytes(bytes, image);
        let light = light
            && !matches!(
                effect,
                NewThreadBackgroundEffect::None
                    | NewThreadBackgroundEffect::Dither
                    | NewThreadBackgroundEffect::Grain
            );
        let image = source.render_image(effect, light, 0);
        source
            .effects
            .lock()
            .unwrap()
            .push(((effect, light, 0), Some(image)));
        Self(source)
    }

    pub fn color(&self) -> Option<zuse_theme::Color> {
        let stride = (self.0.colors.len() / 4096).max(1);
        crate::settings::wallpaper_colors::extract(self.0.colors.iter().step_by(stride).copied())
    }

    pub fn install(self, path: &Path) {
        let mut cache = CACHE.get_or_init(|| Mutex::new(Vec::new())).lock().unwrap();
        cache.retain(|(key, _)| key != path);
        cache.push((path.to_path_buf(), Arc::new(Mutex::new(Some(self.0)))));
        if cache.len() > 4 {
            cache.remove(0);
        }
    }
}

/// Whether the wallpaper at `path` has decoded into drawable artwork. A file
/// that exists but cannot be read never becomes ready.
pub(crate) fn artwork_ready(path: &Path) -> bool {
    CACHE.get().is_some_and(|cache| {
        cache.lock().is_ok_and(|cache| {
            cache.iter().any(|(key, source)| {
                key == path && source.lock().is_ok_and(|source| source.is_some())
            })
        })
    })
}

fn background_luminance(path: &Path, cx: &mut gpui::App) -> Option<Arc<BackgroundLuminance>> {
    let cache = CACHE.get_or_init(|| Mutex::new(Vec::new()));
    if let Some(source) = cache
        .lock()
        .ok()?
        .iter()
        .find_map(|(key, source)| (key == path).then(|| source.clone()))
    {
        return source.lock().ok()?.clone();
    }
    let pending = Arc::new(Mutex::new(None));
    {
        let mut cache = cache.lock().ok()?;
        cache.push((path.to_path_buf(), pending.clone()));
        if cache.len() > 4 {
            cache.remove(0);
        }
    }
    let path = path.to_path_buf();
    cx.spawn(async move |cx| {
        let source = cx
            .background_executor()
            .spawn(async move {
                let bytes = std::fs::read(path).ok()?;
                decode_source(&bytes)
            })
            .await;
        cx.update(|cx| {
            *pending.lock().unwrap_or_else(|e| e.into_inner()) = source;
            cx.refresh_windows();
        });
    })
    .detach();
    None
}

/// Safe to call on both routes: loading/decoding/effects happen once off-thread,
/// before the hero is requested, and never depend on composer/sidebar geometry.
pub(super) fn prepare(
    effect: NewThreadBackgroundEffect,
    theme: &Theme,
    path: &Path,
    turns: u8,
    cx: &mut gpui::App,
) -> Option<Arc<gpui::RenderImage>> {
    let light = matches!(theme.appearance, crate::theme::Appearance::Light);
    let source = background_luminance(path, cx)?;
    source
        .effect_or_plain(effect, light, turns, cx)
        .map(|raster| raster.image.clone())
}

pub(crate) fn prepare_look(
    effect: NewThreadBackgroundEffect,
    theme: &Theme,
    path: &Path,
    look: crate::settings::WallpaperLook,
    turns: u8,
    cx: &mut gpui::App,
) -> Option<Arc<gpui::RenderImage>> {
    prepare_look_with_contrast(effect, theme, path, look, turns, cx)
        .map(|raster| raster.image.clone())
}

pub(crate) fn prepare_look_with_contrast(
    effect: NewThreadBackgroundEffect,
    theme: &Theme,
    path: &Path,
    look: crate::settings::WallpaperLook,
    turns: u8,
    cx: &mut gpui::App,
) -> Option<Arc<WallpaperRaster>> {
    let source = background_luminance(path, cx)?;
    let base = source.effect_or_plain(effect, theme.appearance.is_light(), turns, cx)?;
    if look.brightness == 100 && look.blur == 0 {
        return Some(base);
    }
    let key = (base.id, look.brightness, look.blur);
    let mut cache = source.photo.lock().unwrap();
    let ready = cache.ready.as_ref().filter(|(cached, _)| cached.0 == key.0);
    if let Some((_, image)) = ready.filter(|(cached, _)| *cached == key) {
        return Some(image.clone());
    }
    let fallback = ready.map_or_else(|| base.clone(), |(_, image)| image.clone());
    if !cache.pending {
        cache.pending = true;
        drop(cache);
        cx.spawn(async move |cx| {
            let image = cx
                .background_executor()
                .spawn(async move { photo_raster(base, look.brightness, look.blur) })
                .await;
            cx.update(|cx| {
                let replaced = {
                    let mut cache = source.photo.lock().unwrap();
                    cache.pending = false;
                    cache.ready.replace((key, image))
                };
                // Each slider step makes a full-size raster; release the last
                // one's GPU texture instead of letting the atlas grow.
                if let Some((_, old)) = replaced {
                    cx.drop_image(old.image.clone(), None);
                }
                cx.refresh_windows();
            });
        })
        .detach();
    }
    Some(fallback)
}

fn photo_raster(base: Arc<WallpaperRaster>, brightness: u8, blur: u8) -> Arc<WallpaperRaster> {
    let frames = (0..base.frame_count())
        .map(|index| {
            let size = base.size(index);
            let pixels = base.as_bytes(index).and_then(|bytes| {
                image::RgbaImage::from_raw(
                    size.width.0 as u32,
                    size.height.0 as u32,
                    bytes.to_vec(),
                )
            })?;
            Some(image::Frame::from_parts(
                adjust_photo(pixels, brightness, blur),
                0,
                0,
                base.delay(index),
            ))
        })
        .collect::<Option<Vec<_>>>();
    match frames {
        Some(frames) => WallpaperRaster::new(frames),
        None => base,
    }
}

fn adjust_photo(mut pixels: image::RgbaImage, brightness: u8, blur: u8) -> image::RgbaImage {
    if brightness != 100 {
        let gain = f32::from(brightness) / 100.0;
        for pixel in pixels.pixels_mut() {
            for channel in &mut pixel.0[..3] {
                *channel = (f32::from(*channel) * gain).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    if blur > 0 {
        // A wide Gaussian at full resolution takes seconds and makes the
        // sliders lag. Blur has no fine detail to keep: shrink until the radius
        // is a few pixels, blur there, and let the GPU scale it back up.
        let sigma = f32::from(blur) * pixels.height() as f32 / 650.0;
        let shrink = (sigma / 3.0).max(1.0);
        if shrink > 1.0 {
            pixels = image::imageops::resize(
                &pixels,
                ((pixels.width() as f32 / shrink).round() as u32).max(1),
                ((pixels.height() as f32 / shrink).round() as u32).max(1),
                image::imageops::FilterType::Triangle,
            );
        }
        pixels = image::imageops::fast_blur(&pixels, sigma / shrink);
    }
    pixels
}
/// A stable pseudo-random value in [0, 1) per cell.
fn hash_unit(x: u32, y: u32) -> f32 {
    let mut seed = x.wrapping_mul(0x9e37_79b1) ^ y.wrapping_mul(0x85eb_ca77);
    seed = (seed ^ (seed >> 16)).wrapping_mul(0x7feb_352d);
    seed = (seed ^ (seed >> 15)).wrapping_mul(0x846c_a68b);
    (seed ^ (seed >> 16)) as f32 / u32::MAX as f32
}

fn dither_color([r, g, b, a]: [u8; 4], threshold: u8) -> [u8; 4] {
    let peak = r.max(g).max(b) as f32;
    let bright = peak / 255.0 > (threshold as f32 + 0.5) / 16.0;
    let gain = if bright { 255.0 / peak.max(1.0) } else { 0.08 };
    [
        (r as f32 * gain).round() as u8,
        (g as f32 * gain).round() as u8,
        (b as f32 * gain).round() as u8,
        a,
    ]
}
