//! Squircle corners for an opaque surface. gpui draws circular corners and
//! clips children to rectangles, so a card that wants continuous corners is
//! painted square and this overlay, painted last over it, carves each corner
//! to a superellipse in the color behind the card and strokes its edge along
//! the same curve. Only for surfaces on an opaque backdrop: over glass the
//! carved corners couldn't match what shows through.
use gpui::{Hsla, IntoElement, PathBuilder, Pixels, Point, Styled, point, px};

/// The superellipse exponent: 2 is a circle; 4 keeps the curvature
/// continuous where the corner meets the straight edge.
const EXPONENT: f32 = 4.0;
/// Points sampled along each quarter curve.
const STEPS: usize = 24;

/// How far a squircle corner reaches along each edge to sink as deep into
/// the corner as a circular corner of `radius` does (measured on the
/// diagonal): about 1.84 times the radius.
pub(crate) fn extent(radius: f32) -> f32 {
    let circle_depth = radius * (1.0 - std::f32::consts::FRAC_1_SQRT_2);
    let unit_depth = 1.0 - 0.5f32.powf(1.0 / EXPONENT);
    circle_depth / unit_depth
}

/// The top-left quarter of a squircle of `extent` with its corner at the
/// origin, from the top edge `(extent, 0)` round to the left edge
/// `(0, extent)`.
fn quarter(extent: f32) -> Vec<(f32, f32)> {
    (0..=STEPS)
        .map(|step| {
            let theta = std::f32::consts::FRAC_PI_2 * (1.0 - step as f32 / STEPS as f32);
            // At the ends cos or sin rounds to a hair below zero, which a
            // fractional power turns into NaN.
            let (sin, cos) = theta.sin_cos();
            (
                extent - extent * cos.max(0.0).powf(2.0 / EXPONENT),
                extent - extent * sin.max(0.0).powf(2.0 / EXPONENT),
            )
        })
        .collect()
}

/// The quarter for one corner of `bounds`, mirrored into place, ordered
/// clockwise around the shape.
fn corner(bounds: gpui::Bounds<Pixels>, extent: f32, which: usize) -> Vec<Point<Pixels>> {
    let (left, top) = (bounds.left(), bounds.top());
    let (right, bottom) = (bounds.right(), bounds.bottom());
    let mut points: Vec<Point<Pixels>> = quarter(extent)
        .into_iter()
        .map(|(x, y)| match which {
            // Top-left: from the left edge up to the top edge.
            0 => point(left + px(x), top + px(y)),
            // Top-right.
            1 => point(right - px(x), top + px(y)),
            // Bottom-right.
            2 => point(right - px(x), bottom - px(y)),
            // Bottom-left.
            _ => point(left + px(x), bottom - px(y)),
        })
        .collect();
    // `quarter` runs top edge → left edge; clockwise needs left → top at
    // top-left and bottom-right.
    if which == 0 || which == 2 {
        points.reverse();
    }
    points
}

/// Carve squircle corners of the circular-equivalent `radius` into the
/// surface beneath, painting what lies outside them in `outside`, and stroke
/// the whole outline in `edge` when given. Fills its positioned parent.
pub(crate) fn corners(radius: f32, outside: Hsla, edge: Option<Hsla>) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let extent = extent(radius)
                .min(f32::from(bounds.size.width) / 2.0)
                .min(f32::from(bounds.size.height) / 2.0);
            if extent <= 0.0 {
                return;
            }
            let squares = [
                bounds.origin,
                point(bounds.right(), bounds.top()),
                point(bounds.right(), bounds.bottom()),
                point(bounds.left(), bounds.bottom()),
            ];
            for (which, square) in squares.into_iter().enumerate() {
                let mut path = PathBuilder::fill();
                path.move_to(square);
                for at in corner(bounds, extent, which) {
                    path.line_to(at);
                }
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, outside);
                }
            }
            if let Some(edge) = edge {
                // Half a pixel in, so the hairline sits inside the shape.
                let inset = gpui::Bounds::new(
                    bounds.origin + point(px(0.5), px(0.5)),
                    gpui::size(bounds.size.width - px(1.0), bounds.size.height - px(1.0)),
                );
                let mut path = PathBuilder::stroke(px(1.0));
                let mut first = true;
                for which in [0, 1, 2, 3] {
                    for at in corner(inset, (extent - 0.5).max(0.0), which) {
                        if first {
                            path.move_to(at);
                            first = false;
                        } else {
                            path.line_to(at);
                        }
                    }
                }
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, edge);
                }
            }
        },
    )
    .absolute()
    .inset_0()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_squircle_corner_sinks_as_deep_as_the_circle_it_replaces() {
        let radius = 20.0;
        let extent = extent(radius);
        assert!((extent / radius - 1.84).abs() < 0.02, "{extent}");
        // The curve's point on the diagonal sits where the circle's would.
        let diagonal = quarter(extent)
            .into_iter()
            .map(|(x, y)| (x - y).abs())
            .zip(quarter(extent))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, (x, _))| x)
            .unwrap();
        let circle = radius * (1.0 - std::f32::consts::FRAC_1_SQRT_2);
        assert!((diagonal - circle).abs() < 0.5, "{diagonal} vs {circle}");
    }

    #[test]
    fn a_quarter_runs_from_the_top_edge_to_the_left_edge() {
        let points = quarter(30.0);
        assert!(points.iter().all(|(x, y)| x.is_finite() && y.is_finite()));
        let (first, last) = (points[0], points[points.len() - 1]);
        assert!((first.0 - 30.0).abs() < 1e-3 && first.1.abs() < 1e-3);
        assert!(last.0.abs() < 1e-3 && (last.1 - 30.0).abs() < 1e-3);
    }
}
