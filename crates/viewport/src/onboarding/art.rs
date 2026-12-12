//! The decorative half of onboarding: rings of the Zuse lime rising from
//! the panel's lower right corner, from a pale wash at the edge to a deep
//! green core, each ring traced by a fine light line. Drawn with paths, so
//! it scales to any panel and follows the light and dark themes.
use crate::palette;
use gpui::{prelude::*, *};

const RINGS: usize = 11;
/// Points along each quarter circle.
const SEGMENTS: usize = 64;

fn ring_color(t: f32, light: bool) -> Hsla {
    // t: 0 at the outermost ring, 1 at the core.
    let hue = (70. + 34. * t) / 360.;
    if light {
        hsla(hue, 0.45 + 0.25 * t, 0.955 - 0.36 * t.powf(1.4), 1.)
    } else {
        hsla(hue, 0.25 + 0.4 * t, 0.12 + 0.26 * t.powf(1.1), 1.)
    }
}

fn base(light: bool) -> Hsla {
    if light {
        hsla(90. / 360., 0.12, 0.955, 1.)
    } else {
        hsla(100. / 360., 0.07, 0.095, 1.)
    }
}

fn quarter(center: Point<Pixels>, radius: f32, squash: f32) -> Vec<Point<Pixels>> {
    (0..=SEGMENTS)
        .map(|i| {
            // From pointing left (180°) to pointing up (270°).
            let angle = std::f32::consts::PI * (1. + 0.5 * i as f32 / SEGMENTS as f32);
            point(
                center.x + px(radius * angle.cos()),
                center.y + px(radius * squash * angle.sin()),
            )
        })
        .collect()
}

/// Paints `page` over each corner outside a `radius` rounding, since the
/// content mask only clips to rectangles.
fn round_corners(bounds: Bounds<Pixels>, radius: f32, page: Hsla, window: &mut Window) {
    let r = px(radius);
    let corners = [
        (bounds.origin, point(r, r), std::f32::consts::PI),
        (
            point(bounds.right(), bounds.top()),
            point(-r, r),
            1.5 * std::f32::consts::PI,
        ),
        (point(bounds.right(), bounds.bottom()), point(-r, -r), 0.),
        (
            point(bounds.left(), bounds.bottom()),
            point(r, -r),
            0.5 * std::f32::consts::PI,
        ),
    ];
    for (corner, inward, start) in corners {
        let center = corner + inward;
        let mut path = PathBuilder::fill();
        path.move_to(corner);
        for i in 0..=16 {
            let angle = start + 0.5 * std::f32::consts::PI * i as f32 / 16.;
            path.line_to(point(
                center.x + px(radius * angle.cos()),
                center.y + px(radius * angle.sin()),
            ));
        }
        path.close();
        if let Ok(path) = path.build() {
            window.paint_path(path, page);
        }
    }
}

/// The panel's art, filling its bounds, with corners rounded to `radius`
/// against the `page` colour behind it.
pub fn panel(corner: f32, page: Hsla) -> impl IntoElement {
    let light = palette::is_light();
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                paint(bounds, light, corner, page, window)
            })
        },
    )
    .size_full()
}

fn paint(bounds: Bounds<Pixels>, light: bool, corner: f32, page: Hsla, window: &mut Window) {
    window.paint_quad(fill(bounds, base(light)));
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    let center = point(
        bounds.right() + px(width * 0.08),
        bounds.bottom() + px(height * 0.06),
    );
    let largest = (width * width + height * height).sqrt() * 0.92;
    let smallest = largest * 0.16;
    // Rings shrink a little faster toward the core.
    let radius = |i: usize| {
        let t = i as f32 / (RINGS - 1) as f32;
        smallest + (largest - smallest) * (1. - t).powf(1.35)
    };
    let squash = 0.82;
    for i in 0..RINGS {
        let t = i as f32 / (RINGS - 1) as f32;
        let mut path = PathBuilder::fill();
        path.move_to(center);
        for at in quarter(center, radius(i), squash) {
            path.line_to(at);
        }
        path.close();
        if let Ok(path) = path.build() {
            window.paint_path(path, ring_color(t, light));
        }
    }
    let line = if light {
        hsla(0., 0., 1., 0.75)
    } else {
        hsla(0., 0., 1., 0.07)
    };
    for i in 0..RINGS {
        let mut path = PathBuilder::stroke(px(1.));
        for (n, at) in quarter(center, radius(i), squash).into_iter().enumerate() {
            if n == 0 {
                path.move_to(at);
            } else {
                path.line_to(at);
            }
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, line);
        }
    }
    // A few long, faint diagonals across the wash for texture.
    let streak = if light {
        hsla(0., 0., 1., 0.55)
    } else {
        hsla(0., 0., 1., 0.035)
    };
    let step = (width / 7.).max(48.);
    let mut x = -height * 0.35;
    while x < width {
        let mut path = PathBuilder::stroke(px(1.));
        path.move_to(point(bounds.left() + px(x), bounds.bottom()));
        path.line_to(point(bounds.left() + px(x + height * 0.35), bounds.top()));
        if let Ok(path) = path.build() {
            window.paint_path(path, streak);
        }
        x += step;
    }
    round_corners(bounds, corner, page, window);
}
