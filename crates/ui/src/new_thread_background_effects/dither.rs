//! Tonal ordered dither for the new-thread wallpaper.
//!
//! The image is split into square cells. Each cell keeps its own average
//! color and only its brightness is snapped to one of a few tone steps,
//! choosing the step just below or above by a 4×4 Bayer threshold.
//! Neighbouring cells therefore differ by at most one step, so the picture
//! stays readable and the dither reads as a soft checker texture rather than
//! lit dots on black.

use std::ops::Range;

const BAYER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];

/// Brightness steps a cell snaps between. Few enough that the checker shows,
/// many enough that adjacent steps stay close in tone.
const LEVELS: f32 = 5.0;

/// Dither row-major RGBA `colors` in `cell`-pixel squares. Returns BGRA, the
/// byte order `RenderImage` consumes, keeping each pixel's own alpha.
pub(super) fn dither(width: u32, height: u32, colors: &[[u8; 4]], cell: u32) -> image::RgbaImage {
    let (stride, rows, cell) = (width as usize, height as usize, cell.max(1) as usize);
    debug_assert_eq!(colors.len(), stride * rows);
    let mut bgra = vec![0u8; stride * rows * 4];
    for (band, top) in (0..rows).step_by(cell).enumerate() {
        let ys = top..(top + cell).min(rows);
        for (column, left) in (0..stride).step_by(cell).enumerate() {
            let xs = left..(left + cell).min(stride);
            let average = cell_average(colors, stride, xs.clone(), ys.clone());
            let [r, g, b] = quantize(average, BAYER[band % 4][column % 4]);
            for y in ys.clone() {
                let row = y * stride;
                for x in xs.clone() {
                    let index = row + x;
                    bgra[index * 4..index * 4 + 4].copy_from_slice(&[b, g, r, colors[index][3]]);
                }
            }
        }
    }
    image::RgbaImage::from_raw(width, height, bgra).expect("buffer is sized to the image")
}

/// Mean RGB of one cell, so its tone comes from the whole area instead of
/// a single aliased sample.
fn cell_average(colors: &[[u8; 4]], stride: usize, xs: Range<usize>, ys: Range<usize>) -> [f32; 3] {
    let count = (xs.len() * ys.len()).max(1) as f32;
    let mut sum = [0u32; 3];
    for y in ys {
        let row = y * stride;
        for [r, g, b, _] in &colors[row + xs.start..row + xs.end] {
            sum[0] += u32::from(*r);
            sum[1] += u32::from(*g);
            sum[2] += u32::from(*b);
        }
    }
    sum.map(|channel| channel as f32 / count)
}

/// Snap a color's brightness to the tone step below or above it, picked by
/// `threshold` (0–15), and scale the channels to match so the hue is kept.
fn quantize(color: [f32; 3], threshold: u8) -> [u8; 3] {
    let [r, g, b] = color;
    let luma = (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255.0;
    if luma <= f32::EPSILON {
        return [0; 3];
    }
    let steps = luma * (LEVELS - 1.0);
    let lower = steps.floor();
    let bias = (f32::from(threshold) + 0.5) / 16.0;
    let level = if steps - lower > bias {
        lower + 1.0
    } else {
        lower
    };
    let gain = level / (LEVELS - 1.0) / luma;
    color.map(|channel| (channel * gain).round().clamp(0.0, 255.0) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_tone_lands_on_its_two_neighbouring_steps() {
        // 60% gray sits between the 50% and 75% steps: never black or white.
        let mut seen: Vec<u8> = (0..16)
            .map(|threshold| {
                let [r, g, b] = quantize([0.6 * 255.0; 3], threshold);
                assert!(r == g && g == b);
                r
            })
            .collect();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), 2, "{seen:?}");
        assert!(
            seen[0].abs_diff(128) <= 1 && seen[1].abs_diff(191) <= 1,
            "{seen:?}"
        );
    }

    #[test]
    fn keeps_the_hue() {
        for threshold in 0..16 {
            let [r, g, b] = quantize([40.0, 80.0, 160.0], threshold);
            assert!(b > g && g > r, "{r} {g} {b}");
        }
    }

    #[test]
    fn black_stays_black() {
        assert_eq!(quantize([0.0; 3], 0), [0; 3]);
    }

    #[test]
    fn fills_whole_cells_in_bgra_with_source_alpha() {
        // 3×3 image, 2px cells: the right column and bottom row are partial cells.
        let colors = vec![[200, 100, 50, 77]; 9];
        let out = dither(3, 3, &colors, 2);
        assert_eq!(out.dimensions(), (3, 3));
        let [b, g, r, a] = out.get_pixel(0, 0).0;
        assert_eq!(out.get_pixel(1, 1).0, [b, g, r, a]);
        assert!(r > g && g > b, "BGRA order: {r} {g} {b}");
        assert!(out.pixels().all(|pixel| pixel.0[3] == 77));
    }
}
