//! Geometry for the mascots. Every body is a radius at the same angles, so
//! any outline can become any other; that idea follows
//! github.com/jeremy-prt/bloub (MIT).
use std::f64::consts::{FRAC_PI_2, FRAC_PI_6, PI, TAU};
use std::sync::OnceLock;

pub type Point = (f64, f64);
pub const SAMPLES: usize = 72;
pub type Radii = [f64; SAMPLES];

pub fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}
pub fn unit(v: f64) -> f64 {
    v.clamp(0., 1.)
}
pub fn angle(i: usize) -> f64 {
    i as f64 / SAMPLES as f64 * TAU
}
fn radii(at: impl Fn(f64) -> f64) -> Radii {
    std::array::from_fn(|i| at(angle(i)))
}
pub fn ball(radius: f64) -> Radii {
    [radius; SAMPLES]
}
/// `points` with each one's neighbour, closing the loop.
fn sides(points: &[Point]) -> impl Iterator<Item = (Point, Point)> + '_ {
    (0..points.len()).map(|i| (points[i], points[(i + 1) % points.len()]))
}

/// The radii of a polygon seen from the origin.
fn cast(points: &[Point]) -> Radii {
    radii(|angle| reach(points, (0., 0.), angle))
}
/// How far a polygon's edge is from `from`, a point inside it, at `angle`.
pub fn reach(points: &[Point], from: Point, angle: f64) -> f64 {
    let (dy, dx) = angle.sin_cos();
    let mut best = 0.;
    for (p, q) in sides(points) {
        let p = (p.0 - from.0, p.1 - from.1);
        let q = (q.0 - from.0, q.1 - from.1);
        let (ex, ey) = (q.0 - p.0, q.1 - p.1);
        let den = dx * ey - dy * ex;
        if den.abs() < 1e-9 {
            continue;
        }
        let along = (p.0 * ey - p.1 * ex) / den;
        let across = (p.0 * dy - p.1 * dx) / den;
        if along > best && (-1e-6..=1. + 1e-6).contains(&across) {
            best = along;
        }
    }
    best
}
fn polygon(count: usize, radius: f64, corner: f64, turn: f64) -> Radii {
    let mut points = Vec::new();
    for i in 0..count {
        let at = turn + i as f64 / count as f64 * TAU;
        for k in 0..=12 {
            let a = at + (k as f64 / 12. - 0.5) * TAU / count as f64;
            points.push((
                at.cos() * (radius - corner) + a.cos() * corner,
                at.sin() * (radius - corner) + a.sin() * corner,
            ));
        }
    }
    cast(&points)
}
/// The shape a band takes around two discs.
fn hull((x1, y1, a): (f64, f64, f64), (x2, y2, b): (f64, f64, f64)) -> Radii {
    let base = (y2 - y1).atan2(x2 - x1);
    let spread = ((a - b) / (x2 - x1).hypot(y2 - y1)).clamp(-1., 1.).acos();
    let mut points = Vec::new();
    for i in 0..=40 {
        let t = base + spread + (TAU - 2. * spread) * i as f64 / 40.;
        points.push((x1 + t.cos() * a, y1 + t.sin() * a));
    }
    for i in 0..=40 {
        let t = base - spread + 2. * spread * i as f64 / 40.;
        points.push((x2 + t.cos() * b, y2 + t.sin() * b));
    }
    cast(&points)
}
fn squircle(power: f64, w: f64, h: f64) -> Radii {
    radii(|a| ((a.cos() / w).abs().powf(power) + (a.sin() / h).abs().powf(power)).powf(-1. / power))
}
fn union(discs: &[(f64, f64, f64)]) -> Radii {
    radii(|a| {
        discs
            .iter()
            .map(|(x, y, r)| {
                let along = a.cos() * x + a.sin() * y;
                let inside = along * along - (x * x + y * y - r * r);
                if inside < 0. {
                    0.
                } else {
                    along + inside.sqrt()
                }
            })
            .fold(0., f64::max)
    })
}
/// The bar of an exclamation mark.
pub fn bar() -> &'static Radii {
    static BAR: OnceLock<Radii> = OnceLock::new();
    BAR.get_or_init(|| hull((0., -0.34, 0.21), (0., 0.3, 0.13)).map(|r| r * 1.3))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyId {
    Squircle,
    Ball,
    Pebble,
    Pill,
    Tall,
    Egg,
    Hexagon,
    Cloud,
    Drop,
    Triangle,
    Play,
    Gem,
}

/// A body: its outline, and how large and how low a face sits on it.
#[derive(Debug, Clone, Copy)]
pub struct Body {
    pub radii: Radii,
    pub face: f64,
    pub drop: f64,
}

impl BodyId {
    pub fn body(self) -> &'static Body {
        static BODIES: OnceLock<[Body; 12]> = OnceLock::new();
        let bodies = BODIES.get_or_init(|| {
            let body = |radii, face, drop| Body { radii, face, drop };
            [
                body(squircle(3.7, 0.95, 0.95), 1., 0.),
                body(ball(1.), 0.95, 0.),
                body(
                    radii(|a| {
                        0.97 * (1. + 0.07 * (2. * a + 0.5).cos() + 0.035 * (3. * a + 2.1).cos())
                    }),
                    0.93,
                    0.,
                ),
                body(squircle(3., 1.1, 0.8), 0.88, 0.),
                body(squircle(3., 0.8, 1.04), 0.84, -0.1),
                body(
                    radii(|a| 0.97 * (1. + 0.09 * a.sin()) * (1. - 0.12 * a.cos().powi(2))),
                    0.88,
                    0.04,
                ),
                body(polygon(6, 1.05, 0.3, FRAC_PI_6), 0.9, 0.),
                body(
                    union(&[
                        (-0.46, 0.22, 0.55),
                        (0.48, 0.22, 0.52),
                        (0., 0.32, 0.6),
                        (-0.26, -0.28, 0.52),
                        (0.3, -0.24, 0.47),
                    ]),
                    0.84,
                    0.05,
                ),
                body(hull((0., 0.24, 0.74), (0.06, -0.96, 0.08)), 0.74, 0.25),
                body(polygon(3, 1.13, 0.42, -FRAC_PI_2), 0.68, 0.16),
                body(polygon(3, 1.13, 0.42, 0.), 0.7, 0.),
                body(polygon(4, 1.1, 0.42, 0.), 0.76, 0.),
            ]
        });
        &bodies[self as usize]
    }
}

/// A rounded rectangle.
pub fn block(x: f64, y: f64, w: f64, h: f64, radius: f64) -> Vec<Point> {
    let r = radius.min(w / 2.).min(h / 2.);
    [
        (x + w - r, y + r, -0.25),
        (x + w - r, y + h - r, 0.),
        (x + r, y + h - r, 0.25),
        (x + r, y + r, 0.5),
    ]
    .iter()
    .flat_map(|&(cx, cy, turn)| {
        (0..7).map(move |i| {
            let a = (turn + i as f64 / 24.) * TAU;
            (cx + a.cos() * r, cy + a.sin() * r)
        })
    })
    .collect()
}
pub fn disc(x: f64, y: f64, rx: f64, ry: f64) -> Vec<Point> {
    (0..24)
        .map(|i| i as f64 / 24. * TAU)
        .map(|a| (x + a.cos() * rx, y + a.sin() * ry))
        .collect()
}
/// A four-pointed sparkle.
pub fn star(x: f64, y: f64, size: f64) -> Vec<Point> {
    const TIPS: [Point; 4] = [(0., -1.), (1., 0.), (0., 1.), (-1., 0.)];
    sides(&TIPS)
        .flat_map(|(a, b)| {
            [0., 0.25, 0.5, 0.75].map(|t: f64| {
                let (from, to) = ((1. - t).powi(2), t * t);
                (
                    x + size * (a.0 * from + b.0 * to),
                    y + size * (a.1 * from + b.1 * to),
                )
            })
        })
        .collect()
}
/// A cubic curve as points.
pub fn cubic(a: Point, b: Point, c: Point, d: Point) -> Vec<Point> {
    (0..13)
        .map(|i| {
            let t = i as f64 / 12.;
            let u = 1. - t;
            let at = |a: f64, b: f64, c: f64, d: f64| {
                u.powi(3) * a + 3. * u * u * t * b + 3. * u * t * t * c + t.powi(3) * d
            };
            (at(a.0, b.0, c.0, d.0), at(a.1, b.1, c.1, d.1))
        })
        .collect()
}
/// The outline of a stroke whose half width runs from `from` to `to`, with
/// round or square ends.
pub fn ribbon(points: &[Point], from: f64, to: f64, round: bool) -> Vec<Point> {
    let last = points.len() - 1;
    let heading = |i: usize| {
        let (a, b) = (points[i.saturating_sub(1)], points[(i + 1).min(last)]);
        (b.1 - a.1).atan2(b.0 - a.0)
    };
    let cap = |i: usize, start: f64, half: f64| {
        (1..if round { 6 } else { 1 }).map(move |k| {
            let a = start + k as f64 / 6. * PI;
            (points[i].0 + a.cos() * half, points[i].1 + a.sin() * half)
        })
    };
    let (mut left, mut right) = (Vec::new(), Vec::new());
    for (i, (x, y)) in points.iter().enumerate() {
        let (sin, cos) = heading(i).sin_cos();
        let half = lerp(from, to, i as f64 / last as f64);
        left.push((x + sin * half, y - cos * half));
        right.push((x - sin * half, y + cos * half));
    }
    left.extend(cap(last, heading(last) - FRAC_PI_2, to));
    left.extend(right.into_iter().rev());
    left.extend(cap(0, heading(0) + FRAC_PI_2, from));
    left
}
/// A closed outline grown by `by`.
pub fn grow(points: &[Point], by: f64) -> Vec<Point> {
    let n = points.len();
    (0..n)
        .map(|i| {
            let (a, b) = (points[(i + n - 1) % n], points[(i + 1) % n]);
            let (sin, cos) = (b.1 - a.1).atan2(b.0 - a.0).sin_cos();
            (points[i].0 + sin * by, points[i].1 - cos * by)
        })
        .collect()
}
/// The part of an outline where `side` is not negative; `side` must be linear.
pub fn cut(points: &[Point], side: impl Fn(Point) -> f64) -> Vec<Point> {
    let mut out = Vec::with_capacity(points.len() + 2);
    for (p, q) in sides(points) {
        let (a, b) = (side(p), side(q));
        if a >= 0. {
            out.push(p);
        }
        if a * b < 0. {
            let t = a / (a - b);
            out.push((lerp(p.0, q.0, t), lerp(p.1, q.1, t)));
        }
    }
    out
}
/// Which side of the line from `a` to `b` a point is on.
fn side(a: Point, b: Point, p: Point) -> f64 {
    (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0)
}
/// The convex outline around `points`, clockwise on screen.
pub fn wrap(points: &[Point]) -> Vec<Point> {
    let mut sorted = points.to_vec();
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let half = |list: &mut dyn Iterator<Item = &Point>| {
        let mut out: Vec<Point> = Vec::new();
        for &p in list {
            while out.len() > 1 && side(out[out.len() - 2], out[out.len() - 1], p) <= 0. {
                out.pop();
            }
            out.push(p);
        }
        out.pop();
        out
    };
    let mut out = half(&mut sorted.iter());
    out.extend(half(&mut sorted.iter().rev()));
    out
}
/// `points` trimmed to a convex outline, so a wide eye never leaves the body.
pub fn trim(mut points: Vec<Point>, edge: &[Point]) -> Vec<Point> {
    for (a, b) in sides(edge) {
        if points.iter().any(|&p| side(a, b, p) < 0.) {
            points = cut(&points, |p| side(a, b, p));
        }
    }
    points
}
