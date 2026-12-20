//! What a mascot's face and body can hold, its expressions, and how one pose
//! becomes another.
use super::shape::{BodyId, Radii, lerp, unit};
use std::f64::consts::{PI, TAU};

/// A struct of numbers that blend.
macro_rules! numbers {
    ($(#[$doc:meta])* $name:ident { $($(#[$field_doc:meta])* $field:ident),* $(,)? }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq)]
        pub struct $name { $($(#[$field_doc])* pub $field: f64),* }
        impl $name {
            fn mix(self, to: Self, t: f64) -> Self {
                Self { $($field: lerp(self.$field, to.$field, t)),* }
            }
        }
    };
}
numbers! {
    /// One eye, in units of a body 200 across. Angles are degrees.
    Eye {
        w, h, tilt,
        /// The upper lid's drop and slope, and the lower lid's rise.
        lid, slope, low,
        /// The pupil's size and offset.
        pw, ph, px, py,
        brow, brow_y, brow_tilt,
        /// 0 is open, 1 is shut.
        shut,
        /// Drawn as a happy arch, or with a sparkle: on or off.
        arch, star,
    }
}
numbers! {
    Mouth {
        w, curve, open, skew, x, y,
        /// On or off.
        teeth, grit, tongue,
    }
}
numbers! {
    /// How the whole mascot is held, in body radii and degrees.
    Stance {
        /// The head's turn, nod (positive looks up) and tilt, and half the
        /// angle between the eyes.
        yaw, pitch, roll, split,
        turn, cx, cy, sx, sy,
        /// The face's size and how low it sits.
        face, drop,
        show, blush, dim,
        /// How far the eyes are free to follow the pointer and wander.
        free,
    }
}
/// A ball beside the body; `z` below 0 is behind it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dot {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub r: f64,
    pub eyes: bool,
}
/// A streak on a tilted orbit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Arc {
    pub radius: f64,
    pub flat: f64,
    pub tilt: f64,
    pub from: f64,
    pub sweep: f64,
    pub hue: f64,
    pub width: f64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkKind {
    Spark,
    Drop,
    Z,
    Puff,
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mark {
    pub kind: MarkKind,
    pub x: f64,
    pub y: f64,
    pub size: f64,
    pub alpha: f64,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Pose {
    pub eyes: [Eye; 2],
    pub mouth: Mouth,
    pub hold: Stance,
    pub radii: Radii,
    pub dots: Vec<Dot>,
    pub arcs: Vec<Arc>,
    pub marks: Vec<Mark>,
}

pub fn smooth(t: f64) -> f64 {
    let x = unit(t);
    x * x * (3. - 2. * x)
}
pub fn part(t: f64, from: f64, to: f64) -> f64 {
    unit((t - from) / (to - from))
}
pub fn ease_out(t: f64) -> f64 {
    1. - (1. - unit(t)).powi(5)
}
/// Rises over `a`..`b`, holds, and falls over `c`..`d`.
pub fn beat(t: f64, a: f64, b: f64, c: f64, d: f64) -> f64 {
    smooth(part(t, a, b)) * (1. - smooth(part(t, c, d)))
}
pub fn overshoot(t: f64) -> f64 {
    let u = unit(t) - 1.;
    1. + 2.4 * u.powi(3) + 1.4 * u.powi(2)
}

const EYE: Eye = Eye {
    w: 60.,
    h: 60.,
    tilt: 0.,
    lid: 0.,
    slope: 0.,
    low: 0.,
    pw: 42.,
    ph: 42.,
    px: 0.,
    py: 0.,
    brow: 0.,
    brow_y: 0.,
    brow_tilt: 0.,
    shut: 0.,
    arch: 0.,
    star: 0.,
};
const MOUTH: Mouth = Mouth {
    w: 46.,
    curve: 17.,
    open: 0.,
    skew: 0.,
    x: 0.,
    y: 0.,
    teeth: 0.,
    grit: 0.,
    tongue: 0.,
};
/// The same eye twice, mirrored.
fn pair(eye: Eye) -> [Eye; 2] {
    let other = Eye {
        tilt: -eye.tilt,
        slope: -eye.slope,
        brow_tilt: -eye.brow_tilt,
        ..eye
    };
    [eye, other]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LookId {
    Neutral,
    Wide,
    Happy,
    Laughing,
    Excited,
    Surprised,
    Angry,
    Sad,
    Scared,
    Suspicious,
    Confused,
    Curious,
    Proud,
    Shy,
    Unimpressed,
    Sleepy,
    Wink,
    Cheeky,
    Dizzy,
}

impl Pose {
    pub fn new(body: BodyId, look: LookId) -> Self {
        // Eyes, mouth, and the head's yaw, pitch, roll and split.
        let (eyes, mouth, [yaw, pitch, roll, split]) = match look {
            LookId::Neutral => (
                [
                    Eye {
                        w: 56.,
                        h: 56.,
                        ..EYE
                    },
                    Eye {
                        w: 64.,
                        h: 64.,
                        pw: 48.,
                        ph: 48.,
                        ..EYE
                    },
                ],
                MOUTH,
                [0., 0., -2., 21.],
            ),
            LookId::Wide => (
                pair(Eye {
                    w: 74.,
                    h: 112.,
                    pw: 48.,
                    ph: 72.,
                    ..EYE
                }),
                Mouth {
                    w: 24.,
                    curve: 9.,
                    y: 17.,
                    ..MOUTH
                },
                [0., 0., 0., 22.5],
            ),
            LookId::Happy => (
                pair(Eye {
                    arch: 1.,
                    h: 56.,
                    ..EYE
                }),
                Mouth {
                    w: 54.,
                    curve: 24.,
                    ..MOUTH
                },
                [0., 0., 0., 21.],
            ),
            LookId::Laughing => (
                pair(Eye {
                    arch: 1.,
                    w: 58.,
                    h: 50.,
                    tilt: 5.,
                    ..EYE
                }),
                Mouth {
                    w: 72.,
                    curve: 2.,
                    open: 52.,
                    teeth: 1.,
                    ..MOUTH
                },
                [0., 9., 0., 21.],
            ),
            LookId::Excited => (
                pair(Eye {
                    w: 66.,
                    h: 70.,
                    pw: 50.,
                    ph: 54.,
                    star: 1.,
                    ..EYE
                }),
                Mouth {
                    w: 62.,
                    curve: 4.,
                    open: 42.,
                    teeth: 1.,
                    ..MOUTH
                },
                [0., 0., 0., 22.],
            ),
            LookId::Surprised => (
                pair(Eye {
                    w: 62.,
                    h: 74.,
                    pw: 26.,
                    ph: 26.,
                    brow: 1.,
                    brow_y: -9.,
                    ..EYE
                }),
                Mouth {
                    w: 12.,
                    curve: -15.,
                    open: 30.,
                    y: 5.,
                    ..MOUTH
                },
                [0., 0., 0., 22.],
            ),
            LookId::Angry => (
                pair(Eye {
                    w: 62.,
                    h: 54.,
                    lid: 0.3,
                    slope: 0.5,
                    pw: 26.,
                    ph: 28.,
                    py: 6.,
                    ..EYE
                }),
                Mouth {
                    w: 66.,
                    open: 24.,
                    grit: 1.,
                    ..MOUTH
                },
                [0., -4., 0., 21.],
            ),
            LookId::Sad => (
                pair(Eye {
                    w: 56.,
                    lid: 0.24,
                    slope: -0.42,
                    pw: 38.,
                    ph: 40.,
                    py: 8.,
                    ..EYE
                }),
                Mouth {
                    w: 40.,
                    curve: -17.,
                    y: 5.,
                    ..MOUTH
                },
                [0., -7., 0., 21.],
            ),
            LookId::Scared => (
                pair(Eye {
                    w: 64.,
                    h: 76.,
                    pw: 16.,
                    ph: 16.,
                    brow: 1.,
                    brow_y: -6.,
                    brow_tilt: -14.,
                    ..EYE
                }),
                Mouth {
                    w: 48.,
                    open: 12.,
                    grit: 1.,
                    ..MOUTH
                },
                [0., 0., 0., 22.],
            ),
            LookId::Suspicious => (
                [
                    Eye {
                        w: 64.,
                        h: 54.,
                        lid: 0.44,
                        pw: 26.,
                        ph: 30.,
                        ..EYE
                    },
                    Eye {
                        w: 62.,
                        h: 50.,
                        lid: 0.3,
                        low: 0.2,
                        slope: 0.12,
                        pw: 24.,
                        ph: 28.,
                        ..EYE
                    },
                ],
                Mouth {
                    w: 34.,
                    curve: 0.,
                    skew: 5.,
                    x: 8.,
                    ..MOUTH
                },
                [0., 0., -4., 21.],
            ),
            LookId::Confused => (
                [
                    Eye {
                        w: 66.,
                        h: 70.,
                        pw: 30.,
                        ph: 30.,
                        py: -8.,
                        brow: 1.,
                        brow_y: -7.,
                        brow_tilt: -8.,
                        ..EYE
                    },
                    Eye {
                        w: 50.,
                        h: 40.,
                        lid: 0.25,
                        pw: 22.,
                        ph: 24.,
                        brow: 1.,
                        brow_tilt: 8.,
                        ..EYE
                    },
                ],
                Mouth {
                    w: 38.,
                    curve: -6.,
                    skew: 6.,
                    x: 4.,
                    ..MOUTH
                },
                [0., 0., 0., 21.],
            ),
            LookId::Curious => (
                [
                    Eye {
                        h: 62.,
                        pw: 40.,
                        brow: 1.,
                        brow_y: -3.,
                        ..EYE
                    },
                    Eye {
                        w: 70.,
                        h: 74.,
                        pw: 48.,
                        ph: 50.,
                        brow: 1.,
                        brow_y: -9.,
                        brow_tilt: 8.,
                        ..EYE
                    },
                ],
                Mouth {
                    w: 24.,
                    curve: 9.,
                    x: 5.,
                    ..MOUTH
                },
                [0., 0., 10., 21.],
            ),
            LookId::Proud => (
                pair(Eye {
                    h: 46.,
                    lid: 0.42,
                    pw: 40.,
                    ph: 36.,
                    slope: -0.1,
                    ..EYE
                }),
                Mouth {
                    w: 56.,
                    curve: 18.,
                    skew: 5.,
                    ..MOUTH
                },
                [0., 8., 0., 21.],
            ),
            LookId::Shy => (
                pair(Eye {
                    w: 50.,
                    h: 52.,
                    pw: 34.,
                    ph: 36.,
                    px: -9.,
                    py: 6.,
                    ..EYE
                }),
                Mouth {
                    w: 22.,
                    curve: 9.,
                    ..MOUTH
                },
                [-14., -9., -8., 21.],
            ),
            LookId::Unimpressed => (
                pair(Eye {
                    w: 66.,
                    h: 56.,
                    lid: 0.46,
                    pw: 32.,
                    ph: 36.,
                    ..EYE
                }),
                Mouth {
                    w: 40.,
                    curve: 0.,
                    ..MOUTH
                },
                [0., 0., 0., 21.],
            ),
            LookId::Sleepy => (
                pair(Eye {
                    h: 48.,
                    lid: 0.55,
                    pw: 38.,
                    ph: 38.,
                    py: 5.,
                    ..EYE
                }),
                Mouth {
                    w: 13.,
                    curve: -5.,
                    open: 10.,
                    y: 3.,
                    ..MOUTH
                },
                [0., 0., 0., 21.],
            ),
            LookId::Wink => (
                [
                    Eye {
                        w: 64.,
                        h: 66.,
                        pw: 46.,
                        ph: 48.,
                        ..EYE
                    },
                    Eye {
                        w: 58.,
                        h: 50.,
                        shut: 1.,
                        ..EYE
                    },
                ],
                Mouth {
                    w: 54.,
                    curve: 18.,
                    skew: 8.,
                    x: 5.,
                    ..MOUTH
                },
                [0., 0., 6., 21.],
            ),
            LookId::Cheeky => (
                [
                    Eye {
                        w: 62.,
                        h: 64.,
                        px: 6.,
                        ..EYE
                    },
                    Eye {
                        w: 56.,
                        h: 44.,
                        lid: 0.28,
                        pw: 34.,
                        ph: 34.,
                        px: 6.,
                        ..EYE
                    },
                ],
                Mouth {
                    w: 56.,
                    curve: 15.,
                    skew: 3.,
                    tongue: 1.,
                    ..MOUTH
                },
                [0., 0., -7., 21.],
            ),
            LookId::Dizzy => (
                [
                    Eye {
                        w: 70.,
                        h: 72.,
                        pw: 26.,
                        ph: 26.,
                        px: 12.,
                        ..EYE
                    },
                    Eye {
                        w: 52.,
                        h: 54.,
                        pw: 18.,
                        ph: 18.,
                        px: -10.,
                        py: 8.,
                        ..EYE
                    },
                ],
                Mouth {
                    w: 44.,
                    curve: -8.,
                    skew: 4.,
                    ..MOUTH
                },
                [0., 0., 0., 21.],
            ),
        };
        let body = body.body();
        Self {
            eyes,
            mouth,
            hold: Stance {
                yaw,
                pitch,
                roll,
                split,
                turn: 0.,
                cx: 0.,
                cy: 0.,
                sx: 1.,
                sy: 1.,
                face: body.face,
                drop: body.drop,
                show: 1.,
                blush: if look == LookId::Shy { 1. } else { 0. },
                dim: 0.,
                free: 0.,
            },
            radii: body.radii,
            dots: Vec::new(),
            arcs: Vec::new(),
            marks: Vec::new(),
        }
    }
    pub fn toward(&mut self, radii: &Radii, k: f64) {
        for (r, to) in self.radii.iter_mut().zip(radii) {
            *r = lerp(*r, *to, k);
        }
    }
    pub fn morph(&mut self, id: BodyId, k: f64) {
        let body = id.body();
        self.toward(&body.radii, k);
        self.hold.face = lerp(self.hold.face, body.face, k);
        self.hold.drop = lerp(self.hold.drop, body.drop, k);
    }
    pub fn scale(&mut self, by: f64) {
        self.hold.sx *= by;
        self.hold.sy *= by;
    }
    /// Stretch (positive) or squash about the base, keeping the volume.
    pub fn squash(&mut self, v: f64) {
        self.hold.sy *= 1. + v;
        self.hold.sx *= 1. - v * 0.75;
        self.hold.cy -= v * 0.95;
    }
    /// One jump, `q` of the way through: crouch, leap tall, land flat, settle.
    pub fn hop(&mut self, q: f64, height: f64) {
        if q <= 0. || q >= 1. {
            return;
        }
        let (crouch, air, land) = (part(q, 0., 0.2), part(q, 0.2, 0.68), part(q, 0.68, 1.));
        self.hold.cy -= height * 1.5 * (air * PI).sin();
        self.squash(
            height
                * (0.7 * (air * TAU).sin().max(0.) + 0.25 * (air * PI).sin()
                    - 0.8 * (crouch * PI).sin()
                    - 0.9 * (land * TAU).sin() * (1. - land)),
        );
    }
    /// The big eye-open: tall whites, big pupils, lids away, the mouth tucked
    /// under.
    pub fn widen(&mut self, k: f64) {
        if k <= 0. {
            return;
        }
        let up = |v: &mut f64, to: f64| *v = lerp(*v, v.max(to), k);
        for e in self.eyes.iter_mut().filter(|e| e.arch == 0.) {
            up(&mut e.w, 74.);
            up(&mut e.h, 112.);
            up(&mut e.pw, 48.);
            up(&mut e.ph, 72.);
            e.lid *= 1. - k;
            e.low *= 1. - k;
            e.brow *= 1. - k;
        }
        let m = &mut self.mouth;
        self.hold.split += 1.5 * k;
        m.y += 17. * k;
        m.w = lerp(m.w, m.w.min(30.), k);
        m.open *= 1. - 0.6 * k;
        m.curve *= 1. - 0.4 * k;
    }
    /// Look toward (`x`, `y`), -1 to 1, with head and eyes together.
    pub fn gaze(&mut self, x: f64, y: f64) {
        self.hold.yaw += x * 15.;
        self.hold.pitch -= y * 12.;
        for e in &mut self.eyes {
            e.px += x * 12.;
            e.py += y * 12.;
        }
    }

    /// Forget what is too small or faint to draw. Blending away from a pose
    /// only shrinks and fades these, so they cannot come back.
    pub fn prune(&mut self) {
        // Nearness makes a ball up to 1.12 times bigger.
        self.dots.retain(|o| o.r * 112. >= 0.3);
        self.arcs.retain(|a| a.width >= 0.2);
        self.marks.retain(|m| m.alpha > 0.01);
    }

    /// The pose `t` of the way to `to`. What cannot blend comes from `to`
    /// once `swapped`.
    pub fn mix(&self, to: &Pose, t: f64, swapped: bool) -> Pose {
        let shown = if swapped { to } else { self };
        let eye = |i: usize| Eye {
            arch: shown.eyes[i].arch,
            star: shown.eyes[i].star,
            ..self.eyes[i].mix(to.eyes[i], t)
        };
        // Turns take the short way round.
        let near = |from: f64, to: f64, full: f64| {
            to + ((from - to) % full + full * 1.5) % full - full / 2.
        };
        let from = Stance {
            yaw: near(self.hold.yaw, to.hold.yaw, 360.),
            turn: near(self.hold.turn, to.hold.turn, TAU),
            ..self.hold
        };
        // Balls leave the body and melt back into it.
        let melt = |dots: &[Dot], k: f64| -> Vec<Dot> {
            dots.iter()
                .map(|o| Dot {
                    x: lerp(to.hold.cx, o.x, k),
                    y: lerp(to.hold.cy, o.y, k),
                    r: o.r * (k * 1.6).min(1.),
                    z: if k < 0.75 { -1. } else { o.z },
                    eyes: o.eyes,
                })
                .collect()
        };
        let arcs = |arcs: &[Arc], k: f64| -> Vec<Arc> {
            arcs.iter()
                .map(|a| Arc {
                    width: a.width * k,
                    ..*a
                })
                .collect()
        };
        let marks = |marks: &[Mark], k: f64| -> Vec<Mark> {
            marks
                .iter()
                .map(|m| Mark {
                    alpha: m.alpha * k,
                    ..*m
                })
                .collect()
        };
        let out = 1. - t;
        Pose {
            eyes: [eye(0), eye(1)],
            mouth: Mouth {
                teeth: shown.mouth.teeth,
                grit: shown.mouth.grit,
                tongue: shown.mouth.tongue,
                ..self.mouth.mix(to.mouth, t)
            },
            hold: Stance {
                show: lerp(self.hold.show, to.hold.show, smooth(part(t, 0.25, 0.45))),
                ..from.mix(to.hold, t)
            },
            radii: std::array::from_fn(|i| lerp(self.radii[i], to.radii[i], t)),
            dots: [melt(&self.dots, out), melt(&to.dots, t)].concat(),
            arcs: [arcs(&self.arcs, out), arcs(&to.arcs, t)].concat(),
            marks: [marks(&self.marks, out), marks(&to.marks, t)].concat(),
        }
    }
}
