//! Shared ordered-dither fills: the button texture, the usage meter and charts.
use gpui::{Hsla, IntoElement, Styled, point, px, size};
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;
/// One dither cell, in logical pixels.
const DITHER_CELL: f32 = 2.0;
const MAX_CACHED_TILES: usize = 64;
const MAX_CACHED_TILE_DIM: u32 = 2048;

struct CachedTile {
    image: Arc<gpui::RenderImage>,
    last_used: u64,
}

#[derive(Default)]
struct DitherTileCache {
    entries: HashMap<u64, CachedTile>,
    tick: u64,
}

impl gpui::Global for DitherTileCache {}

impl DitherTileCache {
    fn get_hit(&mut self, key: u64) -> Option<Arc<gpui::RenderImage>> {
        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;
        self.entries.get_mut(&key).map(|entry| {
            entry.last_used = tick;
            entry.image.clone()
        })
    }

    fn insert(&mut self, key: u64, image: Arc<gpui::RenderImage>) -> Vec<Arc<gpui::RenderImage>> {
        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;
        let mut evicted = Vec::new();
        if let Some(prev) = self.entries.insert(
            key,
            CachedTile {
                image,
                last_used: tick,
            },
        ) {
            evicted.push(prev.image);
        }
        while self.entries.len() > MAX_CACHED_TILES {
            let Some(&oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(k, _)| k)
            else {
                break;
            };
            if let Some(removed) = self.entries.remove(&oldest_key) {
                evicted.push(removed.image);
            }
        }
        evicted
    }
}

fn cached_tile(
    key: u64,
    build: impl FnOnce() -> Arc<gpui::RenderImage>,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> Arc<gpui::RenderImage> {
    if let Some(hit) = cx.default_global::<DitherTileCache>().get_hit(key) {
        return hit;
    }
    let image = build();
    let evicted = cx
        .default_global::<DitherTileCache>()
        .insert(key, image.clone());
    for old in evicted {
        cx.drop_image(old, Some(window));
    }
    image
}

#[inline]
fn f32_bits(value: f32) -> u32 {
    if value == 0.0 { 0 } else { value.to_bits() }
}

fn hash_hsla(hasher: &mut impl Hasher, color: Hsla) {
    f32_bits(color.h).hash(hasher);
    f32_bits(color.s).hash(hasher);
    f32_bits(color.l).hash(hasher);
    f32_bits(color.a).hash(hasher);
}

fn hsla_to_bgra(color: Hsla) -> [u8; 4] {
    let rgba = gpui::Rgba::from(color);
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    [byte(rgba.b), byte(rgba.g), byte(rgba.r), byte(rgba.a)]
}

fn fill_rect_bgra(
    buf: &mut [u8],
    stride_w: usize,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
    bgra: [u8; 4],
) {
    let x1 = x1.min(stride_w);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    for y in y0..y1 {
        let row_start = (y * stride_w + x0) * 4;
        for x in 0..(x1 - x0) {
            let i = row_start + x * 4;
            buf[i..i + 4].copy_from_slice(&bgra);
        }
    }
}

fn bgra_to_render_image(width: u32, height: u32, bgra: Vec<u8>) -> Arc<gpui::RenderImage> {
    let buffer = image::RgbaImage::from_raw(width.max(1), height.max(1), bgra)
        .expect("buffer length matches dimensions");
    Arc::new(gpui::RenderImage::new([image::Frame::new(buffer)]))
}

fn device_dims(width: f32, height: f32, scale: f32) -> Option<(u32, u32)> {
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let scale = scale.max(1.0);
    let raw_w = (width * scale).round().max(1.0);
    let raw_h = (height * scale).round().max(1.0);
    let fit = (MAX_CACHED_TILE_DIM as f32 / raw_w.max(raw_h)).min(1.0);
    let dev_w = (raw_w * fit).round().max(1.0) as u32;
    let dev_h = (raw_h * fit).round().max(1.0) as u32;
    Some((dev_w, dev_h))
}

fn rasterize_fill_color(
    width: f32,
    height: f32,
    dev_w: u32,
    dev_h: u32,
    color: Hsla,
    radius: f32,
) -> Vec<u8> {
    let mut buf = vec![0u8; dev_w as usize * dev_h as usize * 4];
    let columns = (width / DITHER_CELL).round().max(4.0) as usize;
    let rows = (height / DITHER_CELL).round().max(4.0) as usize;
    let cell_w = width / columns as f32;
    let cell_h = height / rows as f32;
    let sx = dev_w as f32 / columns as f32;
    let sy = dev_h as f32 / rows as f32;
    for y in 0..rows {
        let py0 = (y as f32 * sy).round().clamp(0.0, dev_h as f32) as usize;
        let py1 = ((y + 1) as f32 * sy).round().clamp(0.0, dev_h as f32) as usize;
        for x in 0..columns {
            // Skip cells whose centre falls outside the rounded rect.
            let cx = (x as f32 + 0.5) * cell_w;
            let cy = (y as f32 + 0.5) * cell_h;
            let dx = (radius - cx).max(cx - (width - radius)).max(0.0);
            let dy = (radius - cy).max(cy - (height - radius)).max(0.0);
            if dx * dx + dy * dy > radius * radius {
                continue;
            }
            // The outer ring of cells draws the key's soft frame.
            let edge = x == 0 || y == 0 || x + 1 == columns || y + 1 == rows;
            let alpha = if edge { 0.5 } else { dither_cell(x, y, rows).1 };
            let px0 = (x as f32 * sx).round().clamp(0.0, dev_w as f32) as usize;
            let px1 = ((x + 1) as f32 * sx).round().clamp(0.0, dev_w as f32) as usize;
            fill_rect_bgra(
                &mut buf,
                dev_w as usize,
                px0,
                py0,
                px1,
                py1,
                hsla_to_bgra(color.opacity(alpha)),
            );
        }
    }
    buf
}

fn rasterize_meter(
    columns: usize,
    rows: usize,
    cell_px: u32,
    fraction: f32,
    on: Hsla,
    off: Hsla,
) -> Vec<u8> {
    let dev_w = columns * cell_px as usize;
    let dev_h = rows * cell_px as usize;
    let mut buf = vec![0u8; dev_w * dev_h * 4];
    let lit = lit_columns(fraction, columns);
    let on_bgra = hsla_to_bgra(on);
    let faint_bgra = hsla_to_bgra(on.opacity(0.25));
    let off_bgra = hsla_to_bgra(off);
    let step = cell_px as usize;
    for y in 0..rows {
        for x in 0..columns {
            let bgra = match meter_cell(x, y, lit) {
                MeterCell::On => on_bgra,
                MeterCell::Faint => faint_bgra,
                MeterCell::Track => off_bgra,
                MeterCell::Empty => continue,
            };
            fill_rect_bgra(
                &mut buf,
                dev_w,
                x * step,
                y * step,
                (x + 1) * step,
                (y + 1) * step,
                bgra,
            );
        }
    }
    buf
}

fn rasterize_stack(
    columns: usize,
    rows: usize,
    cell_px: u32,
    segments: &[(f32, Hsla)],
    off: Hsla,
) -> Vec<u8> {
    let dev_w = columns * cell_px as usize;
    let dev_h = rows * cell_px as usize;
    let mut buf = vec![0u8; dev_w * dev_h * 4];
    let step = cell_px as usize;
    let fractions: Vec<f32> = segments.iter().map(|(fraction, _)| *fraction).collect();
    let mut start = 0;
    for ((at, span), (_, on)) in stack_spans(&fractions, columns).into_iter().zip(segments) {
        start = at + span;
        if span == 0 {
            continue;
        }
        let on_bgra = hsla_to_bgra(*on);
        let faint_bgra = hsla_to_bgra(on.opacity(0.25));
        let run = span.saturating_sub(1).max(1);
        for y in 0..rows {
            for x in 0..run {
                let bgra = match meter_cell(x, y, run) {
                    MeterCell::On => on_bgra,
                    MeterCell::Faint => faint_bgra,
                    _ => continue,
                };
                let gx = at + x;
                fill_rect_bgra(
                    &mut buf,
                    dev_w,
                    gx * step,
                    y * step,
                    (gx + 1) * step,
                    (y + 1) * step,
                    bgra,
                );
            }
        }
    }
    let off_bgra = hsla_to_bgra(off);
    for y in 0..rows {
        for x in start..columns {
            if meter_cell(x, y, 0) == MeterCell::Track {
                fill_rect_bgra(
                    &mut buf,
                    dev_w,
                    x * step,
                    y * step,
                    (x + 1) * step,
                    (y + 1) * step,
                    off_bgra,
                );
            }
        }
    }
    buf
}

fn rasterize_ramp(
    width: f32,
    height: f32,
    dev_w: u32,
    dev_h: u32,
    color: Hsla,
    radius: f32,
) -> Vec<u8> {
    let mut buf = vec![0u8; dev_w as usize * dev_h as usize * 4];
    let columns = (width / DITHER_CELL).round().max(1.0) as usize;
    let rows = (height / DITHER_CELL).round().max(1.0) as usize;
    let cell_w = width / columns as f32;
    let cell_h = height / rows as f32;
    let sx = dev_w as f32 / columns as f32;
    let sy = dev_h as f32 / rows as f32;
    let solid_bgra = hsla_to_bgra(color);
    let dim_bgra = hsla_to_bgra(color.opacity(0.18));
    for y in 0..rows {
        let py0 = (y as f32 * sy).round().clamp(0.0, dev_h as f32) as usize;
        let py1 = ((y + 1) as f32 * sy).round().clamp(0.0, dev_h as f32) as usize;
        for x in 0..columns {
            let cx = (x as f32 + 0.5) * cell_w;
            let cy = (y as f32 + 0.5) * cell_h;
            if !inside_rounded(cx, cy, width, height, radius) {
                continue;
            }
            let t = (x as f32 + 1.0) / columns as f32;
            let density = ramp_density(t);
            let bgra = if density > threshold(x, y) {
                solid_bgra
            } else {
                dim_bgra
            };
            let px0 = (x as f32 * sx).round().clamp(0.0, dev_w as f32) as usize;
            let px1 = ((x + 1) as f32 * sx).round().clamp(0.0, dev_w as f32) as usize;
            fill_rect_bgra(&mut buf, dev_w as usize, px0, py0, px1, py1, bgra);
        }
    }
    buf
}

fn rasterize_corner(
    width: f32,
    height: f32,
    dev_w: u32,
    dev_h: u32,
    color: Hsla,
    radius: f32,
) -> Vec<u8> {
    let mut buf = vec![0u8; dev_w as usize * dev_h as usize * 4];
    let columns = (width / DITHER_CELL).round().max(1.0) as usize;
    let rows = (height / DITHER_CELL).round().max(1.0) as usize;
    let cell_w = width / columns as f32;
    let cell_h = height / rows as f32;
    let sx = dev_w as f32 / columns as f32;
    let sy = dev_h as f32 / rows as f32;
    for y in 0..rows {
        let py0 = (y as f32 * sy).round().clamp(0.0, dev_h as f32) as usize;
        let py1 = ((y + 1) as f32 * sy).round().clamp(0.0, dev_h as f32) as usize;
        for x in 0..columns {
            let cx = (x as f32 + 0.5) * cell_w;
            let cy = (y as f32 + 0.5) * cell_h;
            // Only the top-right corner is rounded inside the card.
            let dx = (cx - (width - radius)).max(0.0);
            let dy = (radius - cy).max(0.0);
            if dx * dx + dy * dy > radius * radius {
                continue;
            }
            let fx = cx / width;
            let fy = 1.0 - cy / height;
            let density = (fx * fx * 0.75 + fy * 0.25) * fx * fy.sqrt() * 0.9;
            if density <= threshold(x, y) {
                continue;
            }
            let px0 = (x as f32 * sx).round().clamp(0.0, dev_w as f32) as usize;
            let px1 = ((x + 1) as f32 * sx).round().clamp(0.0, dev_w as f32) as usize;
            fill_rect_bgra(
                &mut buf,
                dev_w as usize,
                px0,
                py0,
                px1,
                py1,
                hsla_to_bgra(color.opacity(0.25 + 0.5 * density)),
            );
        }
    }
    buf
}
const BAYER_4: [f32; 16] = [
    0.0, 8.0, 2.0, 10.0, 12.0, 4.0, 14.0, 6.0, 3.0, 11.0, 1.0, 9.0, 15.0, 7.0, 13.0, 5.0,
];

/// The ordered-dither threshold of cell `(x, y)`, in `0..1`. A cell lights
/// when its density exceeds this.
pub fn threshold(x: usize, y: usize) -> f32 {
    BAYER_4[(y & 3) * 4 + (x & 3)] / 16.0 + 0.5 / 16.0
}

/// Whether dither cell `(x, y)` of a `rows`-tall grid is lit, and its alpha.
/// The density ramps from a quarter at the top to full at the bottom
/// (the `gradient` variant), thresholded by a 4x4 Bayer matrix; unlit cells
/// keep a faint 40% wash so the key never reads as holes.
fn dither_cell(x: usize, y: usize, rows: usize) -> (bool, f32) {
    let density = 0.25 + 0.75 * ((y as f32 + 0.5) / rows as f32);
    let lit = density > threshold(x, y);
    let alpha = (0.3 + density * 0.7) * if lit { 1.0 } else { 0.4 };
    (lit, alpha.clamp(0.0, 1.0))
}

/// Paint an ordered-dither texture over the parent's box: 2px cells, denser
/// toward the bottom, clipped to the parent's rounded corners.
pub fn fill(rgb: [u8; 3], radius: f32) -> impl IntoElement {
    let color = gpui::Rgba {
        r: rgb[0] as f32 / 255.0,
        g: rgb[1] as f32 / 255.0,
        b: rgb[2] as f32 / 255.0,
        a: 1.0,
    };
    fill_color(color.into(), radius)
}

/// [`fill`] in a theme color.
pub fn fill_color(color: Hsla, radius: f32) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let width = f32::from(bounds.size.width);
            let height = f32::from(bounds.size.height);
            let scale = window.scale_factor();
            let Some((dev_w, dev_h)) = device_dims(width, height, scale) else {
                return;
            };
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            0u8.hash(&mut hasher);
            f32_bits(width).hash(&mut hasher);
            f32_bits(height).hash(&mut hasher);
            dev_w.hash(&mut hasher);
            dev_h.hash(&mut hasher);
            hash_hsla(&mut hasher, color);
            f32_bits(radius).hash(&mut hasher);
            let key = hasher.finish();
            let image = cached_tile(
                key,
                || {
                    bgra_to_render_image(
                        dev_w,
                        dev_h,
                        rasterize_fill_color(width, height, dev_w, dev_h, color, radius),
                    )
                },
                window,
                cx,
            );
            let _ = crate::assets::paint_image(window, bounds, gpui::Corners::default(), image);
        },
    )
    .absolute()
    .inset_0()
}

/// How many of `columns` a usage fraction lights. Any usage at all lights one,
/// so a fresh window never reads as unreported.
pub fn lit_columns(fraction: f32, columns: usize) -> usize {
    (fraction.clamp(0.0, 1.0) * columns as f32).ceil() as usize
}

/// One cell of a [`meter`]: a full `on` cell, a faint `on` cell inside the
/// fill, a sparse track cell past it, or nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeterCell {
    On,
    Faint,
    Track,
    Empty,
}

/// Cell `(x, y)` of a meter whose first `lit` columns are filled. Inside the
/// fill the ordered-dither density ramps from half at the start to solid at
/// the leading edge; past it only the sparsest Bayer cells draw the track.
pub fn meter_cell(x: usize, y: usize, lit: usize) -> MeterCell {
    let cutoff = threshold(x, y);
    if x < lit {
        let density = 0.5 + 0.5 * (x + 1) as f32 / lit as f32;
        if density > cutoff {
            MeterCell::On
        } else {
            MeterCell::Faint
        }
    } else if cutoff < 0.3 {
        MeterCell::Track
    } else {
        MeterCell::Empty
    }
}

/// A horizontal usage meter drawn as density: `on` cells thicken toward the
/// reading's leading edge, the rest of the track is a sparse `off` dust.
/// Fills its positioned parent. The grid snaps to device pixels, so its 2px
/// cells stay crisp at 1x and 2x.
pub fn meter(fraction: f32, on: Hsla, off: Hsla) -> impl IntoElement {
    const CELL: f32 = 2.0;
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let scale = window.scale_factor().max(1.0);
            let snap = |value: gpui::Pixels| px((f32::from(value) * scale).round() / scale);
            let origin = point(snap(bounds.origin.x), snap(bounds.origin.y));
            let columns = (f32::from(bounds.size.width) / CELL) as usize;
            let rows = (f32::from(bounds.size.height) / CELL) as usize;
            if columns == 0 || rows == 0 {
                return;
            }
            let raw_cell_px = (CELL * scale).round().max(1.0);
            let max_cells = columns.max(rows).max(1) as f32;
            let cell_px = raw_cell_px
                .min((MAX_CACHED_TILE_DIM as f32 / max_cells).floor())
                .max(1.0) as u32;
            let dev_w = columns as u32 * cell_px;
            let dev_h = rows as u32 * cell_px;
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            1u8.hash(&mut hasher);
            columns.hash(&mut hasher);
            rows.hash(&mut hasher);
            cell_px.hash(&mut hasher);
            f32_bits(fraction).hash(&mut hasher);
            hash_hsla(&mut hasher, on);
            hash_hsla(&mut hasher, off);
            let key = hasher.finish();
            let image = cached_tile(
                key,
                || {
                    bgra_to_render_image(
                        dev_w,
                        dev_h,
                        rasterize_meter(columns, rows, cell_px, fraction, on, off),
                    )
                },
                window,
                cx,
            );
            let paint_bounds = gpui::Bounds::new(
                origin,
                size(px(columns as f32 * CELL), px(rows as f32 * CELL)),
            );
            let _ =
                crate::assets::paint_image(window, paint_bounds, gpui::Corners::default(), image);
        },
    )
    .absolute()
    .inset_0()
}

/// One colour per ranked share (chat, model, machine), shared by its swatch,
/// its meter and its run in a [`stack`]. Past the end, callers use muted ink.
pub const SHARE_COLORS: [u32; 9] = [
    0x5b9cf6, 0xe3a948, 0xe2789f, 0x5fc488, 0xb38af0, 0x7f86f2, 0xec8462, 0xa9c74f, 0x4fc6d8,
];

/// A stacked share bar: one dithered run per `(fraction, colour)` segment,
/// each densest at its leading edge with a one-cell gap after it, then the
/// sparse `off` track. Fills its positioned parent, like [`meter`].
/// Where each segment of a [`stack`] starts and how many columns it covers.
/// Each segment rounds up so a small share stays visible, but a segment never
/// runs past the bar: the last ones are trimmed to what's left, never dropped.
pub fn stack_spans(fractions: &[f32], columns: usize) -> Vec<(usize, usize)> {
    let mut start = 0;
    fractions
        .iter()
        .map(|fraction| {
            let span = lit_columns(*fraction, columns).min(columns - start);
            let at = start;
            start += span;
            (at, span)
        })
        .collect()
}

pub fn stack(segments: Vec<(f32, Hsla)>, off: Hsla) -> impl IntoElement {
    const CELL: f32 = 2.0;
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let scale = window.scale_factor().max(1.0);
            let snap = |value: gpui::Pixels| px((f32::from(value) * scale).round() / scale);
            let origin = point(snap(bounds.origin.x), snap(bounds.origin.y));
            let columns = (f32::from(bounds.size.width) / CELL) as usize;
            let rows = (f32::from(bounds.size.height) / CELL) as usize;
            if columns == 0 || rows == 0 {
                return;
            }
            let raw_cell_px = (CELL * scale).round().max(1.0);
            let max_cells = columns.max(rows).max(1) as f32;
            let cell_px = raw_cell_px
                .min((MAX_CACHED_TILE_DIM as f32 / max_cells).floor())
                .max(1.0) as u32;
            let dev_w = columns as u32 * cell_px;
            let dev_h = rows as u32 * cell_px;
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            2u8.hash(&mut hasher);
            columns.hash(&mut hasher);
            rows.hash(&mut hasher);
            cell_px.hash(&mut hasher);
            segments.len().hash(&mut hasher);
            for &(fraction, on) in &segments {
                f32_bits(fraction).hash(&mut hasher);
                hash_hsla(&mut hasher, on);
            }
            hash_hsla(&mut hasher, off);
            let key = hasher.finish();
            let image = cached_tile(
                key,
                || {
                    bgra_to_render_image(
                        dev_w,
                        dev_h,
                        rasterize_stack(columns, rows, cell_px, &segments, off),
                    )
                },
                window,
                cx,
            );
            let paint_bounds = gpui::Bounds::new(
                origin,
                size(px(columns as f32 * CELL), px(rows as f32 * CELL)),
            );
            let _ =
                crate::assets::paint_image(window, paint_bounds, gpui::Corners::default(), image);
        },
    )
    .absolute()
    .inset_0()
}

/// Whether the point `(cx, cy)` falls inside a `width` x `height` box with
/// `radius` corners.
fn inside_rounded(cx: f32, cy: f32, width: f32, height: f32, radius: f32) -> bool {
    let dx = (radius - cx).max(cx - (width - radius)).max(0.0);
    let dy = (radius - cy).max(cy - (height - radius)).max(0.0);
    dx * dx + dy * dy <= radius * radius
}

/// Density of a slider fill cell at `t` (0 at the start, 1 at the leading
/// edge): sparse at the start, solid at the leading edge.
pub fn ramp_density(t: f32) -> f32 {
    (0.15 + 0.85 * t.clamp(0.0, 1.0).powf(1.4)).clamp(0.0, 1.0)
}

/// A rounded slider fill: ordered-dither cells whose density ramps from a
/// sparse start to a solid leading edge, clipped to `radius` corners. Paints
/// its positioned parent; size the parent to the filled span.
pub fn ramp(color: Hsla, radius: f32) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let width = f32::from(bounds.size.width);
            let height = f32::from(bounds.size.height);
            if width < 1.0 || height < 1.0 {
                return;
            }
            let scale = window.scale_factor();
            let Some((dev_w, dev_h)) = device_dims(width, height, scale) else {
                return;
            };
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            3u8.hash(&mut hasher);
            f32_bits(width).hash(&mut hasher);
            f32_bits(height).hash(&mut hasher);
            dev_w.hash(&mut hasher);
            dev_h.hash(&mut hasher);
            hash_hsla(&mut hasher, color);
            f32_bits(radius).hash(&mut hasher);
            let key = hasher.finish();
            let image = cached_tile(
                key,
                || {
                    bgra_to_render_image(
                        dev_w,
                        dev_h,
                        rasterize_ramp(width, height, dev_w, dev_h, color, radius),
                    )
                },
                window,
                cx,
            );
            let _ = crate::assets::paint_image(window, bounds, gpui::Corners::default(), image);
        },
    )
    .absolute()
    .inset_0()
}

/// A faint ordered-dither wash fading out of a card's top-right corner:
/// densest at the corner, gone by the far edge. Paints its positioned parent,
/// clipped to the card's `radius` top-right corner.
pub fn corner(color: Hsla, radius: f32) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let width = f32::from(bounds.size.width);
            let height = f32::from(bounds.size.height);
            if width < 1.0 || height < 1.0 {
                return;
            }
            let scale = window.scale_factor();
            let Some((dev_w, dev_h)) = device_dims(width, height, scale) else {
                return;
            };
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            4u8.hash(&mut hasher);
            f32_bits(width).hash(&mut hasher);
            f32_bits(height).hash(&mut hasher);
            dev_w.hash(&mut hasher);
            dev_h.hash(&mut hasher);
            hash_hsla(&mut hasher, color);
            f32_bits(radius).hash(&mut hasher);
            let key = hasher.finish();
            let image = cached_tile(
                key,
                || {
                    bgra_to_render_image(
                        dev_w,
                        dev_h,
                        rasterize_corner(width, height, dev_w, dev_h, color, radius),
                    )
                },
                window,
                cx,
            );
            let _ = crate::assets::paint_image(window, bounds, gpui::Corners::default(), image);
        },
    )
    .absolute()
    .inset_0()
}

// ---------------------------------------------------------------------------
// Chart dither kit.
//
// A CPU raster port of the canvas chart fills: every cell of a low-resolution
// backing grid (`backing_size`) is composited source-over in straight-alpha
// RGBA, exactly like `fillRect` on a 2D canvas, then the whole grid is shown
// as one image stretched over the plot with a nearest-neighbour look.
// ---------------------------------------------------------------------------

/// 4x4 ordered-dither thresholds, `(v + 0.5) / 16`.
pub const BAYER: [[f64; 4]; 4] = {
    const M: [[f64; 4]; 4] = [
        [0.0, 8.0, 2.0, 10.0],
        [12.0, 4.0, 14.0, 6.0],
        [3.0, 11.0, 1.0, 9.0],
        [15.0, 7.0, 13.0, 5.0],
    ];
    let mut out = [[0.0; 4]; 4];
    let mut y = 0;
    while y < 4 {
        let mut x = 0;
        while x < 4 {
            out[y][x] = (M[y][x] + 0.5) / 16.0;
            x += 1;
        }
        y += 1;
    }
    out
};
/// One backing cell, in logical pixels.
pub const CELL: f64 = 2.0;
pub const MAX_COLS: usize = 520;
pub const MAX_ROWS: usize = 200;
/// Alpha of the series-coloured cap drawn on top of each column.
pub const BORDER_ALPHA: f64 = 0.72;
/// Relative alpha of unlit cells, so the fill never reads as holes.
pub const OFF_TIER: f64 = 0.4;

pub type Rgb = [u8; 3];

/// Fill, line and star colours for one series hue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seed {
    pub fill: Rgb,
    pub line: Rgb,
    pub star: Rgb,
}

/// Named series hues.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DitherColor {
    Green,
    Blue,
    Purple,
    Pink,
    Orange,
    Red,
    Grey,
}

impl DitherColor {
    pub const ALL: [DitherColor; 7] = [
        DitherColor::Green,
        DitherColor::Blue,
        DitherColor::Purple,
        DitherColor::Pink,
        DitherColor::Orange,
        DitherColor::Red,
        DitherColor::Grey,
    ];

    pub fn seed(self) -> Seed {
        PALETTE[self as usize].1
    }

    pub fn from_name(name: &str) -> Option<Self> {
        PALETTE
            .iter()
            .find(|(color, _)| color.name() == name)
            .map(|(color, _)| *color)
    }

    pub fn name(self) -> &'static str {
        match self {
            DitherColor::Green => "green",
            DitherColor::Blue => "blue",
            DitherColor::Purple => "purple",
            DitherColor::Pink => "pink",
            DitherColor::Orange => "orange",
            DitherColor::Red => "red",
            DitherColor::Grey => "grey",
        }
    }
}

/// Palette in `DitherColor` declaration order.
pub const PALETTE: [(DitherColor, Seed); 7] = [
    (
        DitherColor::Green,
        Seed {
            fill: [40, 210, 110],
            line: [150, 255, 180],
            star: [200, 255, 220],
        },
    ),
    (
        DitherColor::Blue,
        Seed {
            fill: [53, 143, 243],
            line: [150, 200, 255],
            star: [205, 228, 255],
        },
    ),
    (
        DitherColor::Purple,
        Seed {
            fill: [150, 110, 255],
            line: [200, 175, 255],
            star: [225, 210, 255],
        },
    ),
    (
        DitherColor::Pink,
        Seed {
            fill: [240, 90, 190],
            line: [255, 170, 220],
            star: [255, 205, 235],
        },
    ),
    (
        DitherColor::Orange,
        Seed {
            fill: [255, 150, 50],
            line: [255, 195, 130],
            star: [255, 220, 175],
        },
    ),
    (
        DitherColor::Red,
        Seed {
            fill: [240, 70, 70],
            line: [255, 150, 140],
            star: [255, 195, 185],
        },
    ),
    (
        DitherColor::Grey,
        Seed {
            fill: [92, 92, 100],
            line: [140, 140, 150],
            star: [165, 165, 175],
        },
    ),
];

/// Donut slice colours, in slice order.
pub const DONUT_COLORS: [DitherColor; 6] = [
    DitherColor::Blue,
    DitherColor::Orange,
    DitherColor::Green,
    DitherColor::Purple,
    DitherColor::Pink,
    DitherColor::Red,
];

/// Fill style of a dithered column.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Variant {
    #[default]
    Gradient,
    Solid,
    Dotted,
    Hatched,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaintOpts {
    pub variant: Variant,
    /// Hover intensity, 0..=1.
    pub intensity: f64,
    /// Emphasis multiplier: 1 normally, 0.3 for de-emphasised series.
    pub dim: f64,
    pub stacked: bool,
    /// Thins the scatter of later series so overlaps stay legible.
    pub sparse: f64,
}

impl Default for PaintOpts {
    fn default() -> Self {
        Self {
            variant: Variant::Gradient,
            intensity: 0.0,
            dim: 1.0,
            stacked: false,
            sparse: 0.0,
        }
    }
}

/// `Math.round`: halves round toward positive infinity.
fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}

fn clamp01(value: f64) -> f64 {
    value.clamp(0.0, 1.0)
}

/// Shared density-to-alpha scatter for Cartesian and radial fills. `depth` is
/// 0 at the value edge and 1 at the floor.
pub fn cell_alpha(x: i32, y: i32, depth: f64, opts: &PaintOpts) -> f32 {
    cell_alpha_f64(x, y, depth, opts) as f32
}

fn cell_alpha_f64(x: i32, y: i32, depth: f64, opts: &PaintOpts) -> f64 {
    let PaintOpts {
        variant,
        intensity,
        dim,
        stacked,
        sparse,
    } = *opts;
    let mut density = depth;
    if stacked {
        density = 0.5 + 0.5 * density;
    }
    if variant == Variant::Hatched && ((x + y) & 3) >= 2 {
        return 0.0;
    }
    let bias = if variant == Variant::Dotted {
        0.12
    } else {
        0.0
    } + if stacked { 0.2 } else { 0.0 }
        - sparse;
    let lit = variant == Variant::Solid
        || density > BAYER[(y & 3) as usize][(x & 3) as usize] - 0.1 * intensity - bias;
    if variant == Variant::Dotted && !lit {
        return 0.0;
    }
    let k = (0.3 + density * 0.7) * (1.0 + 0.22 * intensity);
    clamp01(if lit { k } else { k * OFF_TIER } * dim)
}

/// Linear-resample a per-index array to `cols` columns.
pub fn resample(src: &[f64], cols: usize) -> Vec<f64> {
    let last = src.len().saturating_sub(1).max(1) as f64;
    (0..cols)
        .map(|c| {
            let t = (c as f64 / cols.saturating_sub(1).max(1) as f64) * last;
            let i = t.floor() as usize;
            let f = t - i as f64;
            let a = src.get(i).copied().unwrap_or(0.0);
            let b = src
                .get((i + 1).min(src.len().saturating_sub(1)))
                .copied()
                .unwrap_or(a);
            a + (b - a) * f
        })
        .collect()
}

/// Backing-grid resolution for a plot rect in logical pixels.
pub fn backing_size(width: f64, height: f64) -> (usize, usize) {
    (
        js_round(width / CELL).max(8.0).min(MAX_COLS as f64) as usize,
        js_round(height / CELL).max(8.0).min(MAX_ROWS as f64) as usize,
    )
}

/// A low-resolution straight-alpha RGBA grid, one pixel per dither cell.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DitherRaster {
    pub cols: usize,
    pub rows: usize,
    pub pixels: Vec<[u8; 4]>,
}

impl DitherRaster {
    /// A fully transparent grid.
    pub fn new(cols: usize, rows: usize) -> Self {
        Self {
            cols,
            rows,
            pixels: vec![[0; 4]; cols * rows],
        }
    }

    pub fn pixel(&self, x: usize, y: usize) -> [u8; 4] {
        self.pixels[y * self.cols + x]
    }

    pub fn is_empty(&self) -> bool {
        self.pixels.iter().all(|p| p[3] == 0)
    }

    /// `fillRect(x, y, 1, 1)` with `rgba(rgb, alpha)`: source-over in straight
    /// alpha, clipped to the grid like a canvas.
    pub fn blend(&mut self, x: i32, y: i32, rgb: Rgb, alpha: f64) {
        if x < 0 || y < 0 || x as usize >= self.cols || y as usize >= self.rows {
            return;
        }
        // The canvas quantises the fill colour's alpha to a byte.
        let sa = (clamp01(alpha) * 255.0).round() / 255.0;
        if sa <= 0.0 {
            return;
        }
        let dst = &mut self.pixels[y as usize * self.cols + x as usize];
        let da = dst[3] as f64 / 255.0;
        let out_a = sa + da * (1.0 - sa);
        let mut out = [0u8; 4];
        for i in 0..3 {
            let c = (rgb[i] as f64 * sa + dst[i] as f64 * da * (1.0 - sa)) / out_a;
            out[i] = c.round().clamp(0.0, 255.0) as u8;
        }
        out[3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
        *dst = out;
    }

    /// The grid as BGRA bytes, one pixel per cell (what `gpui::RenderImage`
    /// expects; straight alpha).
    pub fn to_bgra(&self) -> Vec<u8> {
        self.pixels
            .iter()
            .flat_map(|[r, g, b, a]| [*b, *g, *r, *a])
            .collect()
    }

    /// The grid nearest-neighbour upscaled to exactly `width x height` device
    /// pixels, as BGRA bytes. GPUI samples images linearly, so painting the
    /// image at its native device size is what keeps cell edges crisp.
    pub fn upscaled_bgra(&self, width: u32, height: u32) -> Vec<u8> {
        let (width, height) = (width.max(1) as usize, height.max(1) as usize);
        let mut out = Vec::with_capacity(width * height * 4);
        if self.cols == 0 || self.rows == 0 {
            out.resize(width * height * 4, 0);
            return out;
        }
        let xs: Vec<usize> = (0..width)
            .map(|px| (px * self.cols / width).min(self.cols - 1))
            .collect();
        for py in 0..height {
            let row = (py * self.rows / height).min(self.rows - 1) * self.cols;
            for &x in &xs {
                let [r, g, b, a] = self.pixels[row + x];
                out.extend_from_slice(&[b, g, r, a]);
            }
        }
        out
    }

    /// A `gpui::RenderImage` of the grid at `width x height` device pixels.
    pub fn render_image(&self, width: u32, height: u32) -> Arc<gpui::RenderImage> {
        let (w, h) = (width.max(1), height.max(1));
        let buffer = image::RgbaImage::from_raw(w, h, self.upscaled_bgra(w, h))
            .expect("buffer length matches dimensions");
        Arc::new(gpui::RenderImage::new([image::Frame::new(buffer)]))
    }

    fn fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.hash(&mut hasher);
        hasher.finish()
    }
}

/// Fill column `x` from row `top` down to `floor` with the ordered-dither
/// scatter (solid at the floor, dissolving toward the value line), then cap it
/// with a soft border in the series colour.
pub fn paint_column(
    raster: &mut DitherRaster,
    x: i32,
    top: f64,
    floor: f64,
    rgb: Rgb,
    opts: &PaintOpts,
) {
    let dim = opts.dim;
    let t = js_round(top) as i32;
    let f = js_round(floor) as i32;
    let depth = f - t;
    if depth <= 0 {
        raster.blend(x, t, rgb, BORDER_ALPHA * dim);
        return;
    }
    for y in t..f {
        let alpha = cell_alpha_f64(x, y, (y - t) as f64 / depth as f64, opts);
        if alpha == 0.0 {
            continue;
        }
        raster.blend(x, y, rgb, alpha);
    }
    raster.blend(x, t, rgb, BORDER_ALPHA * dim);
    if depth > 1 {
        raster.blend(x, t + 1, rgb, BORDER_ALPHA * 0.5 * dim);
    }
}

/// A horizontal bar covering `[start_frac, start_frac + fraction]` of the
/// width, full height, in the gradient scatter.
pub fn bar_fill(
    cols: usize,
    rows: usize,
    start_frac: f64,
    fraction: f64,
    rgb: Rgb,
) -> DitherRaster {
    let mut raster = DitherRaster::new(cols, rows);
    let left = js_round(start_frac * cols as f64) as i32;
    let right = js_round((start_frac + fraction) * cols as f64) as i32;
    for x in left..right {
        paint_column(&mut raster, x, 0.0, rows as f64, rgb, &PaintOpts::default());
    }
    raster
}

/// A donut ring with one slice per value, from 12 o'clock clockwise in
/// `DONUT_COLORS` order. A zero total paints nothing.
pub fn donut_fill(cols: usize, rows: usize, values: &[f64]) -> DitherRaster {
    use std::f64::consts::PI;
    let mut raster = DitherRaster::new(cols, rows);
    let total: f64 = values.iter().sum();
    if total == 0.0 {
        return raster;
    }
    let mut cumulative = 0.0;
    let ends: Vec<f64> = values
        .iter()
        .map(|value| {
            cumulative += value / total;
            cumulative
        })
        .collect();
    let radius = cols.min(rows) as f64;
    let outer = radius * 56.0 / 120.0;
    let inner = radius * 44.0 / 120.0;
    let opts = PaintOpts::default();
    for y in 0..rows {
        for x in 0..cols {
            let dx = x as f64 + 0.5 - cols as f64 / 2.0;
            let dy = y as f64 + 0.5 - rows as f64 / 2.0;
            let distance = dx.hypot(dy);
            if distance < inner || distance > outer {
                continue;
            }
            let angle = ((dy.atan2(dx) + PI / 2.0 + PI * 2.0) % (PI * 2.0)) / (PI * 2.0);
            let index = ends.iter().position(|end| angle < *end).unwrap_or(0);
            let seed = DONUT_COLORS[index % DONUT_COLORS.len()].seed();
            let depth = outer - distance;
            let alpha = if depth < 1.0 {
                BORDER_ALPHA
            } else {
                cell_alpha_f64(x as i32, y as i32, depth / (outer - inner), &opts)
            };
            raster.blend(x as i32, y as i32, seed.fill, alpha);
        }
    }
    raster
}

/// One series' `[top, floor]` band per backing column, in rows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Band {
    pub top: Vec<f64>,
    pub floor: Vec<f64>,
}

/// Glow depth under a line, in rows.
pub fn line_glow(rows: usize) -> f64 {
    js_round(rows as f64 * 0.16).max(6.0)
}

/// The glow band hugging a line whose per-point `tops` are already in rows
/// (0 = top edge, `rows - 1` = bottom), resampled to `cols`.
pub fn line_band(tops: &[f64], cols: usize, rows: usize) -> Band {
    let glow = line_glow(rows);
    let bottom = rows.saturating_sub(1) as f64;
    let floor: Vec<f64> = tops.iter().map(|top| bottom.min(top + glow)).collect();
    Band {
        top: resample(tops, cols),
        floor: resample(&floor, cols),
    }
}

/// Per-frame settings for line fills.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineOpts {
    pub variant: Variant,
    /// Hover intensity, 0..=1.
    pub intensity: f64,
    /// The selected/focused series; every other series is dimmed to 0.3.
    pub emphasis: Option<usize>,
    /// Entrance reveal progress, 0..=1 (already eased).
    pub reveal: f64,
}

impl Default for LineOpts {
    fn default() -> Self {
        Self {
            variant: Variant::Gradient,
            intensity: 0.0,
            emphasis: None,
            reveal: 1.0,
        }
    }
}

/// Paint precomputed bands; later series get a sparser scatter.
pub fn paint_bands(raster: &mut DitherRaster, bands: &[(&Band, Rgb)], opts: &LineOpts) {
    let cols = raster.cols;
    let reveal_cols = (opts.reveal * cols as f64).ceil();
    for (si, (band, rgb)) in bands.iter().enumerate() {
        let dim = match opts.emphasis {
            Some(key) if key != si => 0.3,
            _ => 1.0,
        };
        let paint = PaintOpts {
            variant: opts.variant,
            intensity: opts.intensity,
            dim,
            stacked: false,
            sparse: si as f64 * 0.14,
        };
        for x in 0..cols {
            if x as f64 > reveal_cols {
                break;
            }
            let a = band.top.get(x).copied().unwrap_or(0.0);
            let b = band.floor.get(x).copied().unwrap_or(0.0);
            paint_column(raster, x as i32, a.min(b), a.max(b), *rgb, &paint);
        }
    }
}

/// Line chart glow bands: `series` holds each line's per-point tops (in rows)
/// and its fill colour.
pub fn line_fill(
    cols: usize,
    rows: usize,
    series: &[(Vec<f64>, Rgb)],
    opts: &LineOpts,
) -> DitherRaster {
    let bands: Vec<(Band, Rgb)> = series
        .iter()
        .map(|(tops, rgb)| (line_band(tops, cols, rows), *rgb))
        .collect();
    let refs: Vec<(&Band, Rgb)> = bands.iter().map(|(band, rgb)| (band, *rgb)).collect();
    let mut raster = DitherRaster::new(cols, rows);
    paint_bands(&mut raster, &refs, opts);
    raster
}

/// Backing column of data point `index` out of `data_len`.
pub fn data_column(index: usize, data_len: usize, cols: usize) -> i32 {
    if data_len <= 1 {
        return -1;
    }
    js_round(index as f64 / (data_len - 1) as f64 * cols.saturating_sub(1) as f64) as i32
}

/// Scrub crosshair: a 0.55-alpha column from the line down, plus a solid 3x3
/// dot on the line.
pub fn hover_column(raster: &mut DitherRaster, col: i32, top: f64, rgb: Rgb) {
    let my = js_round(top) as i32;
    for y in my..raster.rows as i32 {
        raster.blend(col, y, rgb, 0.55);
    }
    for dy in -1..=1 {
        for dx in -1..=1 {
            raster.blend(col + dx, my + dy, rgb, 1.0);
        }
    }
}

/// Twinkling stars scattered inside each band. `tick` advances every 100ms;
/// with `reduced_motion` the stars hold steady. Star positions are
/// deterministic per series index.
#[allow(clippy::too_many_arguments)]
pub fn stars(
    raster: &mut DitherRaster,
    bands: &[(&Band, Rgb)],
    data_len: usize,
    tick: u64,
    intensity: f64,
    reduced_motion: bool,
    reveal: f64,
) {
    let cols = raster.cols;
    let rows = raster.rows as i32;
    let reveal_cols = reveal * cols as f64;
    let per = js_round(cols as f64 / 14.0).max(4.0) as usize;
    for (k, (band, rgb)) in bands.iter().enumerate() {
        for i in 0..per {
            let seed = i * 67 + 13 + k * 131;
            let xi = seed % data_len.max(1);
            let depth = ((seed * 53 + 7) % 100) as f64 / 100.0;
            let phase = ((seed * 41) % 360) as f64;
            let sx = js_round(
                xi as f64 / data_len.saturating_sub(1).max(1) as f64
                    * cols.saturating_sub(1) as f64,
            );
            if sx > reveal_cols {
                continue;
            }
            let sx_index = sx as usize;
            let top = band.top.get(sx_index).copied().unwrap_or(0.0);
            let floor = band
                .floor
                .get(sx_index)
                .copied()
                .unwrap_or((rows - 1) as f64);
            let sy = js_round(top + depth * (floor - top)) as i32;
            let tw = if reduced_motion {
                0.85
            } else {
                (((tick as f64 + phase) * 0.35).sin() + 1.0) / 2.0
            };
            let lift = tw * (0.7 + 0.3 * intensity);
            if lift < 0.55 || sy < 0 || sy >= rows {
                continue;
            }
            let sx = sx as i32;
            raster.blend(sx, sy, *rgb, lift);
            if tw > 0.9 {
                let glint = lift * 0.6 * (tw - 0.9) * 10.0;
                raster.blend(sx - 1, sy, *rgb, glint);
                raster.blend(sx + 1, sy, *rgb, glint);
                raster.blend(sx, sy - 1, *rgb, glint);
                raster.blend(sx, sy + 1, *rgb, glint);
            }
        }
    }
}

/// Holds the GPU image for the last painted raster so repeated frames reuse
/// one atlas tile; a changed raster or size evicts the old tile.
#[derive(Default)]
pub struct RasterImageCache {
    cached: Option<(u64, (u32, u32), Arc<gpui::RenderImage>)>,
}

impl RasterImageCache {
    /// The image for `raster` at `size` device pixels, rebuilding it only when
    /// either changed.
    pub fn image(
        &mut self,
        raster: &DitherRaster,
        size: (u32, u32),
        window: &mut gpui::Window,
        cx: &mut gpui::App,
    ) -> Arc<gpui::RenderImage> {
        let fingerprint = raster.fingerprint();
        match &self.cached {
            Some((key, cached_size, image)) if *key == fingerprint && *cached_size == size => {
                image.clone()
            }
            _ => {
                let image = raster.render_image(size.0, size.1);
                if let Some((_, _, old)) = self.cached.replace((fingerprint, size, image.clone())) {
                    cx.drop_image(old, Some(window));
                }
                image
            }
        }
    }

    /// Free the cached atlas tile (call when the owner goes away).
    pub fn release(&mut self, cx: &mut gpui::App) {
        if let Some((_, _, image)) = self.cached.take() {
            cx.drop_image(image, None);
        }
    }
}

/// Paint `raster` as one image stretched over `bounds`, rasterised at the
/// window's device resolution with nearest-neighbour cells.
pub fn paint_raster(
    bounds: gpui::Bounds<gpui::Pixels>,
    raster: &DitherRaster,
    cache: &mut RasterImageCache,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) {
    let scale = window.scale_factor();
    let width = (f32::from(bounds.size.width) * scale)
        .round()
        .clamp(1.0, 8192.0) as u32;
    let height = (f32::from(bounds.size.height) * scale)
        .round()
        .clamp(1.0, 8192.0) as u32;
    let image = cache.image(raster, (width, height), window, cx);
    let _ = crate::assets::paint_image(window, bounds, gpui::Corners::default(), image);
}

/// An absolutely positioned element filling its parent with `raster`.
pub fn raster_canvas(
    raster: Arc<DitherRaster>,
    cache: Rc<RefCell<RasterImageCache>>,
) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            paint_raster(bounds, &raster, &mut cache.borrow_mut(), window, cx);
        },
    )
    .absolute()
    .inset_0()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rasterized_fill_meter_and_ramp_match_cell_predicates() {
        let on = gpui::rgb(0x89ca21).into();
        let off = gpui::rgba(0xffffff1a).into();

        // Fill color: corner outside radius stays transparent; center interior matches dither_cell.
        let fill = rasterize_fill_color(40.0, 20.0, 40, 20, on, 8.0);
        assert_eq!(&fill[0..4], &[0, 0, 0, 0]);
        let rows = (20.0 / DITHER_CELL).round().max(4.0) as usize;
        let expected_alpha = (dither_cell(5, 5, rows).1 * 255.0).round() as u8;
        let center_idx = (11 * 40 + 11) * 4;
        assert_eq!(fill[center_idx + 3], expected_alpha);

        // Meter: cell (0,0) is lit On, past-lit cells match MeterCell::Track/Empty.
        let meter_buf = rasterize_meter(10, 2, 2, 0.5, on, off);
        let on_bgra = hsla_to_bgra(on);
        let off_bgra = hsla_to_bgra(off);
        assert_eq!(&meter_buf[0..4], &on_bgra);
        let lit = lit_columns(0.5, 10);
        assert_eq!(lit, 5);
        for x in lit..10 {
            let idx = x * 2 * 4;
            match meter_cell(x, 0, lit) {
                MeterCell::Track => assert_eq!(&meter_buf[idx..idx + 4], &off_bgra),
                MeterCell::Empty => assert_eq!(&meter_buf[idx..idx + 4], &[0, 0, 0, 0]),
                _ => unreachable!(),
            }
        }

        // Ramp: interior cells match ramp_density > threshold predicate.
        let ramp_buf = rasterize_ramp(40.0, 12.0, 40, 12, on, 0.0);
        let cols = (40.0 / DITHER_CELL).round().max(1.0) as usize;
        let t = 10.0 / cols as f32;
        let expected_a = if ramp_density(t) > threshold(9, 2) {
            255
        } else {
            (0.18 * 255.0_f32).round() as u8
        };
        let px_idx = (4 * 40 + 18) * 4;
        assert_eq!(ramp_buf[px_idx + 3], expected_a);
    }

    #[test]
    fn dither_tile_cache_lru_caps_entries_and_returns_evicted_images() {
        let mut cache = DitherTileCache::default();
        let img = || bgra_to_render_image(2, 2, vec![0; 16]);
        for key in 1..=(MAX_CACHED_TILES as u64 + 10) {
            let evicted = cache.insert(key, img());
            if key <= MAX_CACHED_TILES as u64 {
                assert!(evicted.is_empty());
            } else {
                assert_eq!(evicted.len(), 1);
            }
        }
        assert_eq!(cache.entries.len(), MAX_CACHED_TILES);
        // Oldest keys 1..=10 were evicted; 11..=(MAX+10) remain.
        assert!(cache.get_hit(1).is_none());
        assert!(cache.get_hit(11).is_some());
    }
}
