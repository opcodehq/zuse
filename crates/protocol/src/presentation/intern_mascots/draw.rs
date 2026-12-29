//! Turns a pose into flat filled outlines, back to front, so each client only
//! needs to fill paths. Placing the face on a sphere follows
//! github.com/jeremy-prt/bloub (MIT).
use super::pose::{Dot, Eye, MarkKind, Mouth, Pose};
use super::shape::{
    Point, SAMPLES, angle, block, cubic, cut, disc, grow, lerp, reach, ribbon, star, trim, unit,
    wrap,
};
use std::f64::consts::TAU;

/// The side of the square a mascot is drawn in, centred on 0; streaks may
/// leave it.
pub const SIDE: f64 = 210.;

const INK: u32 = 0x1b1b1d;
const WHITE: u32 = 0xfafafa;
const PINK: u32 = 0xff6f86;
const BLUSH: u32 = 0xff5d7d;
const GOLD: u32 = 0xffd84d;
const WATER: u32 = 0x6cc6ff;
const SMOKE: u32 = 0xb4b4bc;

/// A filled outline: straight between points, or curved through them.
#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    /// 0xRRGGBB.
    pub color: u32,
    pub alpha: f64,
    /// The body or a ball, rather than the face: what the 3D style shades.
    pub lit: bool,
    pub(super) smooth: bool,
    pub(super) points: Vec<Point>,
}

/// One step of an outline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Step {
    Move(Point),
    Line(Point),
    Curve(Point, Point, Point),
}

/// How the 3D style colours a lit surface from its brightest point outward:
/// how far out, and how much white (or, below 0, shadow) is mixed in.
const LIGHT: [(f64, f64); 4] = [(0., 0.62), (0.2, 0.28), (0.45, 0.), (1., -0.45)];
const SHADOW: u32 = 0x12061f;

/// `color` as the light falls on it `t` of the way out.
fn lit(color: u32, t: f64) -> u32 {
    let next = LIGHT
        .iter()
        .position(|stop| stop.0 >= t)
        .unwrap_or(3)
        .max(1);
    let (a, b) = (LIGHT[next - 1], LIGHT[next]);
    let level = lerp(a.1, b.1, unit((t - a.0) / (b.0 - a.0)));
    blend(color, if level > 0. { WHITE } else { SHADOW }, level.abs())
}

impl Layer {
    /// Where the light is brightest, and how far its shading runs.
    fn light(&self) -> (Point, f64) {
        let span = |axis: fn(&Point) -> f64| {
            let all = self.points.iter().map(axis);
            (
                all.clone().fold(f64::MAX, f64::min),
                all.fold(f64::MIN, f64::max),
            )
        };
        let ((l, r), (t, b)) = (span(|p| p.0), span(|p| p.1));
        let middle = ((l + r) / 2., (t + b) / 2.);
        let out = reach(&self.points, middle, -2.16) * 0.56;
        let focus = (middle.0 - out * 0.556, middle.1 - out * 0.831);
        (focus, (r - l + b - t) * 0.43)
    }

    /// The 3D style for renderers with round gradients: its middle, its radius
    /// and its colours from there outward. Nothing for a flat layer.
    pub fn gradient(&self) -> Option<(Point, f64, [(f64, u32); 4])> {
        let (focus, reach) = self.lit.then(|| self.light())?;
        Some((focus, reach, LIGHT.map(|(at, _)| (at, lit(self.color, at)))))
    }

    /// The 3D style for renderers without round gradients: this layer as
    /// nested flat ones, each a step closer to the light.
    pub fn shaded(self) -> Vec<Layer> {
        if !self.lit {
            return vec![self];
        }
        let (focus, reach) = self.light();
        let steps = if reach > 40. { 22 } else { 9 };
        let mut out = vec![Layer {
            color: lit(self.color, 1.),
            ..self.clone()
        }];
        for i in (0..steps).rev() {
            let radius = reach * f64::from(i + 1) / f64::from(steps);
            let points = self.points.iter().map(|p| {
                let (x, y) = (p.0 - focus.0, p.1 - focus.1);
                let k = (radius / x.hypot(y).max(1e-6)).min(1.);
                (focus.0 + x * k, focus.1 + y * k)
            });
            out.push(Layer {
                color: lit(self.color, f64::from(i) / f64::from(steps)),
                points: points.collect(),
                ..self
            });
        }
        out
    }

    /// The outline, to be closed after the last step.
    pub fn steps(&self) -> impl Iterator<Item = Step> + '_ {
        let n = self.points.len();
        let at = move |i: usize| self.points[i % n];
        let segments = if self.smooth { n } else { n - 1 };
        std::iter::once(Step::Move(at(0))).chain((0..segments).map(move |i| {
            let (b, c) = (at(i), at(i + 1));
            if !self.smooth {
                return Step::Line(c);
            }
            let (a, e) = (at(i + n - 1), at(i + 2));
            Step::Curve(
                (b.0 + (c.0 - a.0) / 6., b.1 + (c.1 - a.1) / 6.),
                (c.0 - (e.0 - b.0) / 6., c.1 - (e.1 - b.1) / 6.),
                c,
            )
        }))
    }

    /// The outline as SVG path data.
    pub fn svg(&self) -> String {
        use std::fmt::Write;
        let n = |v: f64| (v * 10.).round() / 10. + 0.;
        let mut out = String::new();
        for step in self.steps() {
            let _ = match step {
                Step::Move(p) => write!(out, "M{} {}", n(p.0), n(p.1)),
                Step::Line(p) => write!(out, "L{} {}", n(p.0), n(p.1)),
                Step::Curve(a, b, p) => {
                    let [a, b, c, d, x, y] = [a.0, a.1, b.0, b.1, p.0, p.1].map(n);
                    write!(out, "C{a} {b} {c} {d} {x} {y}")
                }
            };
        }
        out + "Z"
    }
}

fn blend(a: u32, b: u32, t: f64) -> u32 {
    let at = |shift: u32| {
        let channel = |v: u32| f64::from(v >> shift & 255);
        (lerp(channel(a), channel(b), t).round() as u32) << shift
    };
    at(16) | at(8) | at(0)
}
/// A bright colour of this hue, in degrees.
fn bright(hue: f64) -> u32 {
    let at = |n: f64, shift: u32| {
        let k = (n + hue / 30.) % 12.;
        let level = (k - 3.).min(9. - k).clamp(-1., 1.);
        ((255. * (0.64 - 0.32 * level)).round() as u32) << shift
    };
    at(0., 16) | at(8., 8) | at(4., 0)
}

type Shape = (u32, Vec<Point>, f64);

fn eye(e: &Eye) -> Vec<Shape> {
    let open = 1. - unit(e.shut);
    let spread = 1. + 0.1 * unit(e.shut);
    if open < 0.16 {
        let w = e.w * spread;
        return vec![(INK, block(-w * 0.42, -6.5, w * 0.84, 13., 6.5), 1.)];
    }
    let mut out = Vec::new();
    let mut put = |color, points: Vec<Point>| {
        let lidded = points.iter().map(|p| (p.0 * spread, p.1 * open));
        out.push((color, lidded.collect(), 1.));
    };
    let white = block(-e.w / 2., -e.h / 2., e.w, e.h, 15.);
    let (top, low) = (-e.h / 2. + e.h * e.lid, e.h / 2. - e.h * e.low);
    if e.arch > 0. {
        let (a, b) = (e.w * 0.27, e.h * 0.2);
        let arch = cubic((-a, b), (-a, -b * 1.7), (a, -b * 1.7), (a, b));
        put(WHITE, white);
        put(INK, ribbon(&arch, 6., 6., false));
    } else {
        let between = |mut points: Vec<Point>| {
            if e.lid > 0.02 {
                points = cut(&points, |p| p.1 - top - e.slope * p.0);
            }
            if e.low > 0.02 {
                points = cut(&points, |p| low - p.1);
            }
            points
        };
        let (pw, ph) = (e.pw.min(e.w - 6.), e.ph.min(e.h - 6.));
        let mx = ((e.w - pw) / 2. - 3.).max(0.);
        let my = ((e.h - ph) / 2. - 3.).max(0.);
        let x = e.px.clamp(-mx, mx);
        let y = (e.py + e.h * e.lid * 0.4).clamp(-my, my);
        put(WHITE, between(white));
        let pupil = block(x - pw / 2., y - ph / 2., pw, ph, pw.min(ph) * 0.24);
        put(INK, between(pupil));
        if e.star > 0. {
            put(WHITE, star(x - pw * 0.08, y - ph * 0.06, pw * 0.34));
            put(WHITE, star(x + pw * 0.25, y + ph * 0.27, pw * 0.15));
        }
        if e.lid > 0.02 {
            let reach = e.w / 2. + 4.;
            let edge = [
                (-reach, top - e.slope * reach),
                (reach, top + e.slope * reach),
            ];
            let half = (e.lid * 40.).min(5.5);
            put(INK, ribbon(&edge, half, half, true));
        }
    }
    if e.brow > 0.05 {
        let (sin, cos) = (e.brow_tilt / 360. * TAU).sin_cos();
        let (x, y) = (cos * e.w * 0.34, sin * e.w * 0.34);
        let lift = -e.h / 2. - 10. + e.brow_y;
        let brow = ribbon(&[(-x, lift - y), (x, lift + y)], 5., 5., true);
        out.push((INK, brow, e.brow));
    }
    out
}

fn mouth(m: &Mouth) -> Vec<Shape> {
    let mut out = Vec::new();
    let mut put = |color, points| out.push((color, points, 1.));
    let a = m.w / 2.;
    if m.grit > 0. {
        let h = (m.open + 8.).max(16.);
        put(INK, block(-a, -h / 2., m.w, h, 7.));
        put(WHITE, block(-a + 7., -h / 2. + 6., m.w - 14., h - 12., 2.));
        for x in [-a / 3., a / 3.] {
            put(INK, block(x - 1.75, -h / 2. + 2., 3.5, h - 4., 0.));
        }
        return out;
    }
    if m.tongue > 0. {
        let (x, y) = (a * 0.35, m.curve * 0.55 + 3.);
        put(INK, block(x - 12.5, y - 2., 25., 25.5, 12.));
        put(PINK, block(x - 7.5, y, 15., 18.5, 7.5));
    }
    let (left, right) = ((-a, m.skew), (a, -m.skew));
    let mut lip = cubic(
        left,
        (-a / 3., lerp(m.curve * 1.5, m.skew, 1. / 3.)),
        (a / 3., lerp(m.curve * 1.5, -m.skew, 1. / 3.)),
        right,
    );
    put(INK, ribbon(&lip, 5.5, 5.5, true));
    if m.open <= 0.5 {
        return out;
    }
    let deep = m.curve + m.open * 1.2;
    let chin = cubic(right, (a, deep), (-a, deep), left);
    lip.extend(&chin[1..chin.len() - 1]);
    put(INK, grow(&lip, 5.5));
    if m.teeth > 0. && m.open > 12. {
        let h = (m.open * 0.28).min(12.);
        put(
            WHITE,
            block(-a * 0.68, m.curve * 0.5 - 1., a * 1.36, h, 3.5),
        );
    }
    out
}

/// Where the face's point at (`lon`, `lat`) degrees lands, and the way its
/// surface runs across and down there.
fn on_sphere(p: &Pose, lon: f64, lat: f64) -> [(f64, f64, f64); 3] {
    let [(sy, cy), (sx, cx), (sr, cr)] =
        [p.hold.yaw, p.hold.pitch, p.hold.roll].map(|d| (d / 360. * TAU).sin_cos());
    let ((su, cu), (sv, cv)) = ((lon / 360. * TAU).sin_cos(), (lat / 360. * TAU).sin_cos());
    [
        (su * cv, sv, cu * cv),
        (cu, 0., -su),
        (-su * sv, cv, -cu * sv),
    ]
    .map(|(a, b, c)| {
        let (x, y) = (a * cr - b * sr, a * sr + b * cr);
        let (up, deep) = (y * cx - c * sx, y * sx + c * cx);
        (x * cy + deep * sy, up, deep * cy - x * sy)
    })
}

/// `p` in `color`, back to front.
pub fn draw(p: &Pose, color: u32) -> Vec<Layer> {
    let hold = &p.hold;
    let body = if hold.dim > 0. {
        blend(color, 0x77777d, hold.dim * 0.8)
    } else {
        color
    };
    let rim = blend(body, INK, 0.55);
    let mut out = Vec::new();
    let mut put = |color, points: Vec<Point>, alpha: f64, smooth| {
        if points.len() > 2 && alpha > 0.01 {
            out.push(Layer {
                color,
                alpha,
                lit: smooth && color == body,
                smooth,
                points,
            });
        }
    };
    let streaks = |front: bool, put: &mut dyn FnMut(u32, Vec<Point>, f64, bool)| {
        for arc in p.arcs.iter().filter(|arc| arc.width >= 0.2) {
            for i in 0..6 {
                let i = f64::from(i);
                let middle = (arc.from + arc.sweep * (i + 0.5) / 6.).sin();
                if (middle >= 0.) != front {
                    continue;
                }
                let at = |k: f64| {
                    let (sin, cos) = (arc.from + arc.sweep * (i + k * 0.27) / 6.).sin_cos();
                    let (x, y) = (cos * arc.radius * 100., sin * arc.radius * arc.flat * 100.);
                    let (st, ct) = arc.tilt.sin_cos();
                    (x * ct - y * st, x * st + y * ct)
                };
                // Each piece runs a little into the next, so no seam shows.
                let width = |k: f64| arc.width / 2. * (0.15 + 0.85 * k);
                let line = [0., 1., 2., 3., 4.].map(at);
                let points = ribbon(&line, width(i / 6.), width((i + 1.08) / 6.), i == 5.);
                put(bright((arc.hue + i * 12.) % 360.), points, 1., false);
            }
        }
    };
    let balls = |front: bool, put: &mut dyn FnMut(u32, Vec<Point>, f64, bool)| {
        for &Dot { x, y, z, r, eyes } in p.dots.iter().filter(|o| (o.z >= 0.) == front) {
            let (x, y) = (x * 100., y * 100.);
            let r = r * 100. * (1. + 0.12 * if z > -1. { z } else { 0. });
            if r < 0.3 {
                continue;
            }
            // A darker rim keeps a ball readable in front of a body its own
            // colour.
            if z >= 0. {
                put(rim, disc(x, y, r + 3., r + 3.), 1., true);
            }
            put(body, disc(x, y, r, r), 1., true);
            if eyes {
                for side in [-1., 1.] {
                    let x = x + side * r * 0.36;
                    let white = block(x - r * 0.27, y - r * 0.38, r * 0.54, r * 0.6, r * 0.15);
                    let pupil = block(x - r * 0.15, y - r * 0.2, r * 0.3, r * 0.34, r * 0.08);
                    put(WHITE, white, 1., false);
                    put(INK, pupil, 1., false);
                }
            }
        }
    };

    streaks(false, &mut put);
    balls(false, &mut put);
    let (st, ct) = hold.turn.sin_cos();
    let outline: Vec<Point> = (0..SAMPLES)
        .map(|i| {
            let (sin, cos) = angle(i).sin_cos();
            let (x, y) = (p.radii[i] * cos, p.radii[i] * sin);
            (
                ((x * ct - y * st) * hold.sx + hold.cx) * 100.,
                ((x * st + y * ct) * hold.sy + hold.cy) * 100.,
            )
        })
        .collect();
    let edge = wrap(&outline);
    put(body, outline, 1., true);
    if hold.show > 0.02 {
        let mean = p.radii.iter().sum::<f64>() / SAMPLES as f64;
        let size = hold.face * (mean / 0.76).min(1.);
        let mut on = |lon: f64, lat: f64, tilt: f64, shapes: Vec<Shape>| {
            let [at, across, down] = on_sphere(p, lon, lat);
            let shown = unit((at.2 - 0.03) / 0.2) * hold.show;
            if shown <= 0. {
                return;
            }
            let (sin, cos) = (tilt / 360. * TAU).sin_cos();
            for (color, points, alpha) in shapes {
                let placed = points.iter().map(|(px, py)| {
                    let (x, y) = (px * cos - py * sin, px * sin + py * cos);
                    (
                        (at.0 * 100. + across.0 * x + down.0 * y) * size * hold.sx + hold.cx * 100.,
                        (at.1 * 100. + across.1 * x + down.1 * y) * size * hold.sy
                            + (hold.cy + hold.drop * hold.sy) * 100.,
                    )
                });
                put(color, trim(placed.collect(), &edge), alpha * shown, false);
            }
        };
        if hold.blush > 0. {
            for side in [-1., 1.] {
                on(
                    side * 38.,
                    20.,
                    0.,
                    vec![(BLUSH, disc(0., 0., 13., 8.), 0.6 * hold.blush)],
                );
            }
        }
        for (e, side) in p.eyes.iter().zip([-1., 1.]) {
            on(side * hold.split, -11., e.tilt, eye(e));
        }
        let m = &p.mouth;
        on(m.x * 0.6, 33. + m.y * 0.6, 0., mouth(m));
    }
    streaks(true, &mut put);
    balls(true, &mut put);
    for m in &p.marks {
        let (cx, cy, s) = (m.x * 100., m.y * 100., m.size / 10.);
        let to = |points: Vec<Point>| -> Vec<Point> {
            points
                .iter()
                .map(|p| (cx + p.0 * s, cy + p.1 * s))
                .collect()
        };
        match m.kind {
            MarkKind::Spark => put(GOLD, star(cx, cy, m.size), m.alpha, false),
            MarkKind::Puff => put(SMOKE, disc(cx, cy, 8. * s, 8. * s), m.alpha, false),
            MarkKind::Drop => {
                let mut points = vec![(0., -11.)];
                points.extend((0..15).map(|i| {
                    let (sin, cos) = (-0.4 + f64::from(i) * 0.281).sin_cos();
                    (cos * 8., 4. + sin * 8.)
                }));
                put(WATER, to(points), m.alpha, false);
            }
            MarkKind::Z => {
                for line in [
                    [(-6., -7.), (6., -7.)],
                    [(6., -7.), (-6., 7.)],
                    [(-6., 7.), (6., 7.)],
                ] {
                    let points = to(ribbon(&line, 1.9, 1.9, true));
                    put(blend(body, WHITE, 0.3), points, m.alpha, false);
                }
            }
        }
    }
    out
}
