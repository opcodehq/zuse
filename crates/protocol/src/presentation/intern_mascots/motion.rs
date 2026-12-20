//! How the mascots move: what each act looks like at any moment, and how one
//! becomes the next.
use super::pose::{
    Arc, Dot, LookId, Mark, MarkKind, Pose, beat, ease_out, overshoot, part, smooth,
};
use super::shape::{BodyId, ball, bar, lerp, unit};
use super::{Mascot, Mood, hash};
use std::f64::consts::{PI, TAU};

/// Something a mascot can be seen doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Act {
    Idle,
    Resting,
    Offline,
    Thinking,
    Replying,
    Reading,
    Searching,
    Editing,
    Command,
    Building,
    Delegating,
    Waiting,
    NeedsYou,
    Blocked,
    Done,
}

impl From<Mood> for Act {
    fn from(mood: Mood) -> Self {
        match mood {
            Mood::Awake => Act::Idle,
            Mood::Resting => Act::Resting,
            Mood::Offline => Act::Offline,
            Mood::Working => Act::Editing,
            Mood::Delegating => Act::Delegating,
            Mood::NeedsYou => Act::NeedsYou,
            Mood::Blocked => Act::Blocked,
            Mood::Done => Act::Done,
        }
    }
}

/// How long one act takes to become the next, in seconds.
pub const MORPH: f64 = 0.72;
/// Seconds between an idle mascot's moments; it holds still for most of them,
/// so a quiet list costs nothing to draw.
const IDLE: f64 = 12.;
/// Long enough ago that an act shown for the first time isn't seen starting.
const SETTLED: f64 = 48.;

/// A steady random number in 0..1 for `n`.
fn random(n: u32) -> f64 {
    let h = (n ^ 0x9e37_79b9).wrapping_mul(0x045d_9f3b);
    let h = (h ^ (h >> 16)).wrapping_mul(0x045d_9f3b);
    f64::from(h ^ (h >> 16)) / 4_294_967_296.
}
fn sin(v: f64) -> f64 {
    v.sin()
}
fn wave(t: f64, period: f64) -> f64 {
    (t / period * TAU).sin()
}
fn orbit(a: f64, radius: f64, flat: f64, tilt: f64) -> Dot {
    let (x, y) = (a.cos() * radius, a.sin() * radius * flat);
    Dot {
        x: x * tilt.cos() - y * tilt.sin(),
        y: x * tilt.sin() + y * tilt.cos(),
        z: a.sin(),
        r: 0.,
        eyes: false,
    }
}

impl Pose {
    fn mark(&mut self, kind: MarkKind, x: f64, y: f64, size: f64, alpha: f64) {
        if alpha > 0.01 && size > 0.1 {
            self.marks.push(Mark {
                kind,
                x,
                y,
                size,
                alpha,
            });
        }
    }
    fn tear(&mut self, q: f64) {
        if q < 1. {
            let size = 11. * (q * 5.).min(1.);
            let alpha = 1. - part(q, 0.8, 1.);
            self.mark(MarkKind::Drop, -0.5, -0.02 + q * q * 0.8, size, alpha);
        }
    }

    /// What an expression does with the whole body, `t` seconds in.
    fn perform(&mut self, look: LookId, t: f64) {
        match look {
            LookId::Neutral => {}
            LookId::Wide => {
                let g = beat(t, 0.5, 0.65, 1.2, 1.35) - beat(t, 1.25, 1.4, 2., 2.2);
                self.squash(0.07 * beat(t, 0., 0.18, 0.3, 0.8));
                self.gaze(g * 0.6, 0.);
            }
            LookId::Happy => {
                self.hold.roll += sin(t * 2.6) * 6.;
                self.squash(sin(t * 5.2) * 0.025);
            }
            LookId::Laughing => {
                let on = beat(t % 2.6, 0., 0.15, 1.8, 2.2);
                let shake = sin(t * 13.).abs();
                self.hold.cy -= shake * 0.07 * on;
                self.squash((shake - 0.5) * 0.09 * on);
                self.hold.pitch += on * 7.;
                self.hold.roll += sin(t * 6.5) * 4. * on;
                self.mouth.open *= 1. - 0.28 * on * (1. - shake);
            }
            LookId::Excited => {
                self.hop((t % 0.85) / 0.85, 0.16);
                self.hold.roll += wave(t, 1.7) * 7.;
                for i in 0..4 {
                    let q = (t * 0.9 + f64::from(i) / 4.) % 1.;
                    let a = -2.5 + f64::from(i) * 0.63;
                    let far = 0.98 + q * 0.16;
                    let size = 13. * sin(q * PI);
                    self.mark(MarkKind::Spark, a.cos() * far, sin(a) * far, size, 1.);
                }
            }
            LookId::Surprised => {
                self.hop(t / 0.6, 0.16);
                self.squash(0.05 * beat(t, 0.5, 0.6, 2., 2.4));
            }
            LookId::Angry => {
                let q = t % 2.4;
                let on = beat(q, 0.2, 0.8, 1.7, 2.);
                self.hold.cx += sin(t * 62.) * 0.018 * on;
                self.squash(-0.07 * on);
                for side in [-1., 1.] {
                    for late in [0., 0.25] {
                        let puff = part(q, 0.7 + late, 1.5 + late);
                        if puff > 0. && puff < 1. {
                            let (x, y) = (side * (0.88 + puff * 0.22), -0.75 - puff * 0.2);
                            let alpha = 0.75 * (1. - puff);
                            self.mark(MarkKind::Puff, x, y, 8. + 10. * puff, alpha);
                        }
                    }
                }
            }
            LookId::Sad => {
                self.squash(-0.05 + sin(t * 1.7) * 0.018);
                self.hold.roll += sin(t * 0.9) * 5.;
                self.tear((t % 2.6) / 1.5);
            }
            LookId::Scared => {
                let s = sin(t * 2.2);
                let side = if s == 0. { 0. } else { s.signum() };
                let q = (t % 1.9) / 1.2;
                self.hold.cx += sin(t * 48.) * 0.014;
                self.squash(0.05);
                for e in &mut self.eyes {
                    e.px += side * 10.;
                }
                self.hold.yaw += side * 5.;
                if q < 1. {
                    let size = 12. * (q * 5.).min(1.);
                    let alpha = 1. - part(q, 0.7, 1.);
                    self.mark(MarkKind::Drop, 0.8, -0.72 + q * q * 0.6, size, alpha);
                }
            }
            LookId::Suspicious => {
                let q = (t % 4.) / 4.;
                let g = smooth(part(q, 0.05, 0.14)) - 2. * smooth(part(q, 0.45, 0.6))
                    + smooth(part(q, 0.93, 1.));
                self.hold.yaw += g * 15.;
                for e in &mut self.eyes {
                    e.px += g * 14.;
                }
            }
            LookId::Confused => {
                let g = sin(t * 1.5);
                let side = if g == 0. { 0. } else { g.signum() };
                self.hold.roll += side * 12. * (g.abs() * 3.).min(1.);
            }
            LookId::Curious => {
                self.hold.yaw += sin(t * 1.4) * 13.;
                self.hold.pitch += 5. * sin(t * 2.1);
                self.squash(0.05 * sin(t * 2.8).max(0.));
            }
            LookId::Proud => self.scale(1.02 + 0.02 * sin(t * 2.)),
            LookId::Shy => {
                let peek = beat(t % 3.2, 1., 1.25, 2., 2.3);
                self.hold.yaw += peek * 22.;
                self.hold.pitch += peek * 8.;
                for e in &mut self.eyes {
                    e.px += peek * 14.;
                }
            }
            LookId::Unimpressed => {
                let g = beat(t % 4., 0.4, 0.7, 1.9, 2.2);
                for e in &mut self.eyes {
                    e.px += g * 13.;
                    e.lid += 0.06 * g;
                }
                self.hold.yaw += g * 5.;
            }
            LookId::Sleepy => {
                let q = t % 4.2;
                let nod = smooth(q / 2.) * (1. - ease_out(part(q, 2.1, 2.35)));
                self.hold.pitch -= nod * 15.;
                self.hold.roll += nod * 9.;
                for e in &mut self.eyes {
                    e.lid = lerp(e.lid, 0.95, nod);
                }
                self.squash(-0.05 * nod + 0.06 * beat(q, 2.1, 2.22, 2.3, 2.7));
            }
            LookId::Wink => {
                let q = t % 2.4;
                let on = beat(q, 0.5, 0.6, 1.5, 1.6);
                self.eyes[1].shut = 1. - beat(q, 0.1, 0.2, 0.5, 0.6);
                self.hop(part(q, 0.5, 1.05), 0.09);
                if on > 0.5 {
                    let size = 14. * overshoot(part(q, 0.55, 0.8));
                    let alpha = 1. - part(q, 1.1, 1.5);
                    self.mark(MarkKind::Spark, 0.86, -0.74, size, alpha);
                }
            }
            LookId::Cheeky => {
                self.hold.roll += sin(t * 5.) * 5.;
                self.hold.yaw += sin(t * 2.5) * 7.;
                self.squash(sin(t * 10.) * 0.02);
            }
            LookId::Dizzy => {
                self.hold.roll += sin(t * 2.4) * 14.;
                self.hold.cx += sin(t * 2.4) * 0.05;
                for (e, way) in self.eyes.iter_mut().zip([1., -1.]) {
                    e.px = (t * 7. * way).cos() * 12.;
                    e.py = sin(t * 7. * way) * 12.;
                }
            }
        }
    }

    fn idle(body: BodyId, look: LookId, t: f64) -> Pose {
        let q = t % IDLE;
        let acting = beat(q, 5.5, 5.8, 8.1, 8.6);
        let mut pose = Pose::new(body, look);
        if acting > 0. {
            let mut performed = pose.clone();
            performed.perform(look, q - 5.5);
            pose = pose.mix(&performed, acting, true);
        }
        if look != LookId::Sleepy {
            pose.widen(0.85 * beat(q, 2., 2.14, 3., 3.3));
        }
        pose.hop(part(q, 10., 10.7), 0.08);
        pose.hold.free = 1.;
        pose
    }
}

/// The pose `seconds` into `act`.
pub fn act_pose(mascot: &Mascot, act: Act, seconds: f64) -> Pose {
    let body = mascot.body;
    let t = match act {
        Act::Thinking => seconds % 4.6,
        Act::Reading => seconds % 3.4,
        Act::Command => seconds % 2.6,
        Act::Building => seconds % 4.,
        Act::NeedsYou => seconds % 5.6,
        Act::Blocked => seconds % 4.4,
        _ => seconds,
    };
    match act {
        Act::Idle => Pose::idle(body, mascot.look, t),
        Act::Resting | Act::Offline => {
            let mut p = Pose::new(body, LookId::Sleepy);
            for e in &mut p.eyes {
                (e.shut, e.lid) = (1., 0.);
            }
            let curve = if act == Act::Resting { 10. } else { 0. };
            (p.mouth.w, p.mouth.curve, p.mouth.open, p.mouth.y) = (30., curve, 0., 0.);
            p.hold.pitch = -9.;
            p.squash(-0.05);
            if act == Act::Offline {
                p.hold.dim = 1.;
                return p;
            }
            p.hold.roll = 4.;
            let q = t % IDLE;
            p.squash(0.05 * beat(q, 0., 1.3, 1.3, 2.6));
            for late in [0., 0.8] {
                let z = part(q, late, 2.2 + late);
                let (x, y) = (0.55 + z * 0.4, -0.68 - z * 0.42);
                p.mark(MarkKind::Z, x, y, 9. + z * 9., sin(z * PI));
            }
            p
        }
        Act::Thinking => {
            // A look up, then the body gathers itself into three bouncing
            // dots and back.
            let mut p = Pose::new(body, LookId::Curious);
            let k = beat(t, 1.45, 1.9, 3.9, 4.35);
            let up = beat(t, 0., 0.3, 1.2, 1.45);
            p.gaze(0.6 * up * (t * 1.5).cos(), -0.4 * up);
            p.widen(0.75 * beat(t, 0.05, 0.2, 0.75, 1.05));
            p.squash(-0.16 * beat(t, 1.15, 1.4, 1.45, 1.7) + 0.1 * beat(t, 4.1, 4.25, 4.3, 4.55));
            p.toward(&ball(0.23), k);
            p.hold.show = 1. - part(k, 0., 0.35);
            let bounce = |i: f64| wave(t - 1.85 - i * 0.17, 0.95).max(0.) * k;
            p.hold.cy -= 0.3 * bounce(1.);
            if k > 0.25 {
                for i in [0., 2.] {
                    p.dots.push(Dot {
                        x: (i - 1.) * 0.62 * k,
                        y: -0.3 * bounce(i),
                        z: -1.,
                        r: 0.23 * smooth(part(k, 0.25, 0.9)),
                        eyes: false,
                    });
                }
            }
            p
        }
        Act::Replying => {
            let mut p = Pose::new(body, LookId::Neutral);
            let say = unit((0.5 + 0.5 * sin(t * 15.)) * (0.65 + 0.5 * sin(t * 4.3)))
                * beat(t % 3.4, 0., 0.1, 2.8, 2.95);
            p.mouth.w = 46. - 10. * sin(t * 5.1) * say;
            p.mouth.curve = lerp(15., 3., say);
            p.mouth.open = 34. * say;
            p.mouth.teeth = 1.;
            p.widen(0.7 * beat(t % 4.4, 2.2, 2.35, 2.9, 3.2));
            p.gaze(0.35 * sin(t * 1.9), 0.1 * sin(t * 3.));
            p.hold.roll += 5. * sin(t * 2.3);
            p.squash(0.035 * say);
            p.hold.free = 0.5;
            p
        }
        Act::Reading => {
            // Four stops along each line, then back to the start of the next.
            let mut p = Pose::new(body, LookId::Neutral);
            let q = t % 1.7;
            let step = part(q, 0., 1.35) * 4.;
            let x = if q < 1.35 {
                (step.floor() + smooth(step % 1. * 3.)) / 4.
            } else {
                1. - smooth((q - 1.35) / 0.25)
            };
            p.gaze(x * 1.6 - 0.8, if t > 1.45 { 0.65 } else { 0.15 });
            for e in &mut p.eyes {
                e.lid = 0.22;
                e.pw *= 0.72;
                e.ph *= 0.75;
            }
            (p.mouth.w, p.mouth.curve) = (26., 5.);
            p
        }
        Act::Searching => {
            let mut p = Pose::new(body, LookId::Surprised);
            let a = t * 4.4;
            p.scale(0.7);
            for e in &mut p.eyes {
                (e.pw, e.ph, e.brow) = (32., 32., 0.);
            }
            (p.mouth.w, p.mouth.curve, p.mouth.open, p.mouth.y) = (20., 6., 0., 0.);
            p.gaze(a.cos(), sin(a) * 0.6);
            for i in [0., 1., 2.] {
                p.arcs.push(Arc {
                    radius: 1.06 - i * 0.07,
                    flat: 0.34 - i * 0.03,
                    tilt: -0.42,
                    from: a - 1.9 - i * 0.1,
                    sweep: 1.9,
                    hue: i * 45.,
                    width: 10. - i * 2.,
                });
            }
            p.dots.push(Dot {
                r: 0.11,
                ..orbit(a, 1.06, 0.34, -0.42)
            });
            p
        }
        Act::Editing => {
            let mut p = Pose::new(body, LookId::Cheeky);
            let q = (t % 1.6) / 1.6;
            let s = if q < 0.82 {
                q / 0.82
            } else {
                1. - smooth((q - 0.82) / 0.18)
            };
            p.hold.roll = -5. + s * 10.;
            (p.mouth.w, p.mouth.curve, p.mouth.skew) = (40., 9., 0.);
            p.gaze(s * 1.4 - 0.7, 0.95 + 0.12 * sin(t * 26.));
            for e in &mut p.eyes {
                e.lid = 0.3;
                e.px -= 6.;
            }
            p.hold.cx += (s - 0.5) * 0.07;
            p.squash(0.02 * sin(t * 26.));
            p
        }
        Act::Command => {
            // It becomes a play button and spins.
            let mut p = Pose::new(body, LookId::Proud);
            let k = beat(t, 0., 0.4, 2.1, 2.5);
            let s = smooth(part(t, 0.45, 1.9));
            p.morph(BodyId::Play, k);
            p.hold.turn = TAU * s;
            p.hold.pitch = 0.;
            p.hold.yaw = 60. * sin(s * TAU);
            p.scale(1. - 0.16 * k);
            let on = beat(t, 0.5, 0.8, 1.6, 1.95);
            if on > 0. {
                for i in [0., 1., 2.] {
                    p.arcs.push(Arc {
                        radius: 1.1,
                        flat: 0.97,
                        tilt: 0.,
                        from: TAU * s + i * TAU / 3. - 0.9,
                        sweep: 1.,
                        hue: i * 60.,
                        width: 7. * on,
                    });
                }
            }
            p
        }
        Act::Building => {
            let shapes = [body, BodyId::Hexagon, BodyId::Triangle, BodyId::Gem, body];
            let i = (t.floor() as usize).min(3);
            let q = t - i as f64;
            let way = if i % 2 == 1 { 1. } else { -1. };
            let mut p = Pose::new(shapes[i], LookId::Neutral);
            p.morph(shapes[i + 1], ease_out(part(q, 0.22, 0.6)));
            p.hop(part(q, 0.02, 0.8), 0.13);
            p.hold.roll += 8. * sin(q * TAU) * way;
            for e in &mut p.eyes {
                e.lid = 0.22;
            }
            p.gaze(0.4 * way, 0.2);
            p
        }
        Act::Delegating => {
            let mut p = Pose::new(body, LookId::Neutral);
            let a = t * 1.9;
            p.mouth.curve = 22.;
            p.scale(0.72);
            p.hold.cy -= 0.16;
            p.gaze(a.cos() * 0.9, sin(a) * 0.35);
            for i in [0., 1., 2.] {
                let at = orbit(a + i * TAU / 3., 0.98, 0.3, -0.1);
                p.dots.push(Dot {
                    y: at.y + 0.34,
                    r: 0.23,
                    eyes: true,
                    ..at
                });
            }
            p
        }
        Act::Waiting => {
            let mut p = Pose::new(body, LookId::Neutral);
            let q = (t % 0.72) / 0.72;
            let height = 4. * q * (1. - q);
            p.toward(&ball(0.26), 1.);
            p.hold.show = 0.;
            p.hold.cy += 0.62 - 0.85 * height;
            let flat = if !(0.12..=0.9).contains(&q) {
                -0.3
            } else {
                0.16 * (1. - height)
            };
            p.hold.sy *= 1. + flat;
            p.hold.sx *= 1. - flat * 0.7;
            p
        }
        Act::NeedsYou => {
            // Two beats: a jump with eyes wide, then the body snaps into an
            // exclamation mark.
            let mut p = Pose::new(body, LookId::Surprised);
            let k = beat(t, 1.5, 1.85, 3.7, 4.05);
            let tap = (t - 1.9).clamp(0., 1.8) * PI / 0.45;
            p.hop(part(t, 0.15, 0.85), 0.18);
            for e in &mut p.eyes {
                (e.pw, e.ph) = (34., 34.);
            }
            (p.mouth.w, p.mouth.curve, p.mouth.open, p.mouth.y) = (34., 12., 10., 0.);
            p.widen(beat(t, 0.2, 0.38, 1.1, 1.4));
            p.squash(-0.15 * beat(t, 1.25, 1.45, 1.5, 1.65));
            p.hold.show = 1. - part(k, 0., 0.3);
            p.toward(bar(), k);
            p.hold.cy -= k * (0.18 + 0.1 * sin(tap).abs());
            p.hold.turn = 0.2 * k * sin(tap);
            if k > 0.3 {
                p.dots.push(Dot {
                    x: 0.,
                    y: lerp(0.2, 0.64, k),
                    z: -1.,
                    r: 0.19 * smooth(part(k, 0.3, 1.)),
                    eyes: false,
                });
            }
            p.hold.free = 1. - k;
            p
        }
        Act::Blocked => {
            let mut p = Pose::new(body, LookId::Sad);
            let s = part(t, 0.3, 1.3);
            p.hold.yaw += sin(s * TAU * 2.5) * 26. * (1. - s * 0.5);
            p.squash(-0.07 * beat(t, 1.2, 1.6, 2.7, 3.1));
            if t > 1.5 {
                p.tear(part(t, 1.5, 2.8));
            }
            p.hold.free = 0.4;
            p
        }
        Act::Done => {
            // It bursts, comes back together spinning, laughs, and is simply
            // happy from then on.
            let after = Pose::idle(body, LookId::Happy, t);
            if t >= 4.6 {
                return after;
            }
            let mut p = Pose::new(body, LookId::Laughing);
            let k = ease_out(part(t, 0.12, 0.5)) * (1. - overshoot(part(t, 0.85, 1.4)));
            p.toward(&ball(0.15), k.max(0.));
            if k < 0. {
                p.scale(1. - k * 0.7);
            }
            p.hold.show = if t < 0.12 {
                1.
            } else {
                smooth(part(t, 1., 1.2))
            };
            p.hold.yaw += 360. * (1. - ease_out(part(t, 0.95, 2.1)));
            for i in 0..12 {
                let (third, quarter) = (f64::from(i % 3), f64::from(i % 4));
                let a = f64::from(i) * 2.399;
                let q = part(t, 0.18 + third * 0.04, 1.15 + quarter * 0.07);
                let far = ease_out(q) * (0.95 + third * 0.12);
                let (x, y) = (a.cos() * far, sin(a) * far);
                if q <= 0. || q >= 1. {
                    continue;
                }
                if i % 3 == 0 {
                    p.mark(MarkKind::Spark, x, y, 17. * (1. - q), 1.);
                } else {
                    p.dots.push(Dot {
                        x,
                        y: y + q * q * 0.18,
                        z: -1.,
                        r: (0.1 - third * 0.022) * (1. - q),
                        eyes: false,
                    });
                }
            }
            if t > 1.9 {
                p.perform(LookId::Laughing, t - 1.9);
            }
            if t < 4.2 {
                return p;
            }
            p.mix(&after, smooth(part(t, 4.2, 4.6)), t > 4.4)
        }
    }
}

/// A still pose that still says what the Intern is doing, for reduced motion.
pub fn still_pose(mascot: &Mascot, act: Act) -> Pose {
    let at = match act {
        Act::Replying => 0.35,
        Act::Reading => 0.5,
        Act::Searching => 0.9,
        Act::Editing => 0.4,
        Act::Command => 0.42,
        Act::Building => 0.8,
        Act::Delegating => 1.,
        Act::Waiting => 0.36,
        Act::NeedsYou => 2.8,
        Act::Done => IDLE * 4.,
        Act::Resting => 5.,
        Act::Idle | Act::Offline | Act::Thinking | Act::Blocked => 0.,
    };
    act_pose(mascot, act, at)
}

/// One mascot over time: what it is doing, and how it got there from what it
/// did before. Times are seconds on one clock.
#[derive(Debug, Clone)]
pub struct Animator {
    mascot: &'static Mascot,
    act: Act,
    from: Option<Box<Pose>>,
    since: f64,
}

impl Animator {
    pub fn new(mascot: &'static Mascot, act: Act, now: f64) -> Self {
        // Each mascot is at its own point, so a list doesn't move in step.
        let phase = f64::from(hash(mascot.id) % 1000) / 1000. * IDLE;
        Self {
            mascot,
            act,
            from: None,
            since: now - SETTLED - phase,
        }
    }

    /// Change act from whatever is on screen. The same act again does nothing.
    pub fn set(&mut self, act: Act, now: f64, eyes: (f64, f64), head: (f64, f64)) {
        if act != self.act {
            let mut from = self.pose(now, eyes, head);
            // Else quick changes would pile up every act's balls and marks.
            from.prune();
            self.from = Some(Box::new(from));
            self.act = act;
            self.since = now;
        }
    }

    /// The pose at `now`, looking toward `eyes` and `head`: smoothed pointer
    /// targets in -1..1, positive toward the right and down.
    pub fn pose(&self, now: f64, eyes: (f64, f64), head: (f64, f64)) -> Pose {
        let since = (now - self.since).max(0.);
        let seed = hash(self.mascot.id);
        let mut p = act_pose(self.mascot, self.act, since);
        let free = p.hold.free;
        let t = now + f64::from(seed % 1000) / 50.;
        // Eyes jump and hold, the way eyes do, and the pointer takes over
        // from that.
        let step = (t / 2.1).floor() as u32;
        let jump = ease_out(t % 2.1 / 0.13);
        let spot = |n: u32| {
            if random(n.wrapping_add(seed)) < 0.45 {
                return (0., 0.);
            }
            let at = |k: u32| random(n.wrapping_mul(k).wrapping_add(seed)) - 0.5;
            (at(3) * 15., at(5) * 10.)
        };
        let (last, next) = (spot(step.wrapping_sub(1)), spot(step));
        for e in &mut p.eyes {
            e.px += free * (lerp(last.0, next.0, jump) * (1. - eyes.0.abs()) + eyes.0 * 14.);
            e.py += free * (lerp(last.1, next.1, jump) * (1. - eyes.1.abs()) + eyes.1 * 13.);
        }
        p.hold.yaw += head.0 * 20. * free;
        // Looking down stops short, so the mouth stays on the body.
        p.hold.pitch -= head.1 * if head.1 > 0. { 7. } else { 15. } * free;
        // A blink every few seconds, now and then twice.
        let turn = (t / 3.1).floor();
        let n = turn as u32;
        let q = t - turn * 3.1 - random(n.wrapping_add(seed)) * 1.4 - 0.3;
        let blink = |u: f64| match u {
            u if !(0. ..=0.2).contains(&u) => 0.,
            u if u < 0.07 => u / 0.07,
            u if u < 0.1 => 1.,
            u => 1. - (u - 0.1) / 0.1,
        };
        let mut shut = blink(q);
        if random(n.wrapping_mul(9).wrapping_add(seed)) < 0.25 {
            shut = shut.max(blink(q - 0.26));
        }
        if let Some(from) = &self.from
            && since < 1.3
        {
            // The eyes shut over the old act, fly open huge on the new one,
            // then settle into it. The body wobbles like jelly.
            let k = since / MORPH;
            if k < 1. {
                p = from.mix(&p, 1. - (1. - k).powf(3.4), k > 0.15);
            }
            let pop = match self.act {
                Act::Resting | Act::Offline | Act::Waiting | Act::Done => 0.,
                Act::Blocked => 0.35,
                Act::Command => 0.7,
                _ => 1.,
            };
            p.widen(pop * beat(since, 0.12, 0.27, 0.55, 1.05));
            p.squash(sin(since * 17.) * (-since * 5.5).exp() * -0.16);
            shut = match since {
                s if s > 0.26 => 0.,
                s if s < 0.08 => s / 0.08,
                s if s < 0.11 => 1.,
                s => 1. - (s - 0.11) / 0.15,
            };
        }
        for e in &mut p.eyes {
            e.shut = e.shut.max(shut);
        }
        p
    }
}
