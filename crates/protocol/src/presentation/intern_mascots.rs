//! Intern avatars, shared by every client: soft flat mascots that turn
//! toward you.
//!
//! Each mascot is a [`Body`]: a flat-colour blob (a superellipse, optionally
//! tapered into a drop) with big capsule or oval eyes. A [`Pose`] turns it in
//! fake 3D: the eyes ride the curved front of the body, sliding and
//! foreshortening as it yaws and pitches, lift hops the silhouette, and
//! lids, worry and smile change the eyes' shape. [`raster`] samples the
//! posed mascot onto a coarse grid in whole cells, so it reads as crisp
//! pixel art at every size. [`idle_pose`] supplies the life: irregular
//! blinks, glances, a head that follows a look target (the pointer), and a
//! [`Mood`] that shows what the Intern is doing, from closed eyes at rest
//! to a focused bounce at work and happy arcs when it is done. An
//! [`Animator`] blends one mood into the next. Mascot and colour ids are saved with
//! each Intern, so art and names can change but ids cannot; every id saved
//! by an earlier version still names one of these.
use crate::interns::InternAvatar;

/// The flat round face an earlier version drew for each mascot. The Slack
/// persona renderer still draws these until it learns the sprites.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Face {
    /// Round eyes and a small smile.
    Smile,
    /// Tall pill eyes, no mouth.
    Tall,
    /// One wide visor with two glints.
    Visor,
    /// A single large eye.
    Cyclops,
    /// Closed, smiling eyes.
    Happy,
    /// Square shades and a flat mouth.
    Shades,
    /// One open eye, one closed, a sideways smirk.
    Wink,
    /// Closed, resting eyes and a small round mouth.
    Sleepy,
    /// Round eyes, rosy cheeks and a button mouth.
    Blush,
}

/// An eye's outline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EyeShape {
    /// A pill: rounded ends on the long axis.
    Capsule,
    /// An ellipse.
    Oval,
}

/// One eye, in avatar units (the avatar spans -1..1 on both axes) relative
/// to the body's centre: centre `x`, `y`, full width `w` and height `h`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Eye {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub shape: EyeShape,
}

/// How often a mascot blinks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Temper {
    Calm,
    Normal,
    Bright,
    Sleepy,
}

impl Temper {
    /// Gaps between blinks in ms, cycled, so blinks never feel metronomic.
    fn intervals(self) -> &'static [u64] {
        match self {
            Temper::Calm => &[6800, 5300, 7900, 6100],
            Temper::Normal => &[5100, 7200, 4300, 6400, 5600],
            Temper::Bright => &[3900, 5700, 4500, 6900],
            Temper::Sleepy => &[7600, 9100, 6800],
        }
    }

    fn blink_ms(self) -> u64 {
        if self == Temper::Sleepy { 320 } else { 205 }
    }
}

/// A mascot's body, in avatar units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Body {
    /// Half width and half height.
    pub a: f32,
    pub b: f32,
    /// Superellipse exponent: 2 is an ellipse, higher is squarer.
    pub n: f32,
    /// Narrows the top into a drop: 0 is none, 0.4 is a clear point.
    pub taper: f32,
    /// Body centre below the avatar centre, leaving room to sway.
    pub dy: f32,
    pub eyes: &'static [Eye],
    pub temper: Temper,
}

pub struct Mascot {
    pub id: &'static str,
    pub name: &'static str,
    /// One line for tooltips and accessibility.
    pub about: &'static str,
    pub face: Face,
    pub body: Body,
}

const fn capsule(x: f32, y: f32, w: f32, h: f32) -> Eye {
    Eye {
        x,
        y,
        w,
        h,
        shape: EyeShape::Capsule,
    }
}

const fn oval(x: f32, y: f32, w: f32, h: f32) -> Eye {
    Eye {
        x,
        y,
        w,
        h,
        shape: EyeShape::Oval,
    }
}

pub const MASCOTS: &[Mascot] = &[
    Mascot {
        id: "bolt",
        name: "Pebble",
        about: "Round and steady, with tall pill eyes",
        face: Face::Smile,
        body: Body {
            a: 0.70,
            b: 0.64,
            n: 2.4,
            taper: 0.,
            dy: 0.06,
            eyes: &[
                capsule(-0.21, -0.06, 0.18, 0.38),
                capsule(0.21, -0.06, 0.18, 0.38),
            ],
            temper: Temper::Normal,
        },
    },
    Mascot {
        id: "ace",
        name: "Comet",
        about: "A bright drop that blinks a lot",
        face: Face::Tall,
        body: Body {
            a: 0.64,
            b: 0.72,
            n: 2.2,
            taper: 0.38,
            dy: 0.04,
            eyes: &[
                capsule(-0.18, 0.06, 0.17, 0.34),
                capsule(0.18, 0.06, 0.17, 0.34),
            ],
            temper: Temper::Bright,
        },
    },
    Mascot {
        id: "brawler",
        name: "Brick",
        about: "A squared-off block with steady eyes",
        face: Face::Visor,
        body: Body {
            a: 0.76,
            b: 0.62,
            n: 3.6,
            taper: 0.,
            dy: 0.08,
            eyes: &[
                capsule(-0.22, -0.04, 0.2, 0.3),
                capsule(0.22, -0.04, 0.2, 0.3),
            ],
            temper: Temper::Calm,
        },
    },
    Mascot {
        id: "hex",
        name: "Orbit",
        about: "A perfect circle with close-set round eyes",
        face: Face::Cyclops,
        body: Body {
            a: 0.68,
            b: 0.68,
            n: 2.,
            taper: 0.,
            dy: 0.06,
            eyes: &[oval(-0.15, -0.04, 0.2, 0.24), oval(0.15, -0.04, 0.2, 0.24)],
            temper: Temper::Normal,
        },
    },
    Mascot {
        id: "squire",
        name: "Bean",
        about: "Tall and curious, eyes set high",
        face: Face::Happy,
        body: Body {
            a: 0.56,
            b: 0.80,
            n: 2.5,
            taper: 0.,
            dy: 0.04,
            eyes: &[oval(-0.17, -0.16, 0.2, 0.3), oval(0.17, -0.16, 0.2, 0.3)],
            temper: Temper::Bright,
        },
    },
    Mascot {
        id: "shade",
        name: "Slab",
        about: "Wide and low, with broad eyes",
        face: Face::Shades,
        body: Body {
            a: 0.82,
            b: 0.54,
            n: 3.2,
            taper: 0.,
            dy: 0.10,
            eyes: &[
                capsule(-0.25, -0.02, 0.26, 0.22),
                capsule(0.25, -0.02, 0.26, 0.22),
            ],
            temper: Temper::Calm,
        },
    },
    Mascot {
        id: "rogue",
        name: "Wink",
        about: "One tall eye and one round one",
        face: Face::Wink,
        body: Body {
            a: 0.70,
            b: 0.66,
            n: 2.6,
            taper: 0.,
            dy: 0.06,
            eyes: &[
                capsule(-0.21, -0.06, 0.18, 0.38),
                oval(0.22, 0., 0.22, 0.22),
            ],
            temper: Temper::Normal,
        },
    },
    Mascot {
        id: "viking",
        name: "Doze",
        about: "Broad, soft and half asleep",
        face: Face::Sleepy,
        body: Body {
            a: 0.80,
            b: 0.64,
            n: 2.8,
            taper: 0.,
            dy: 0.08,
            eyes: &[
                capsule(-0.23, 0.04, 0.28, 0.12),
                capsule(0.23, 0.04, 0.28, 0.12),
            ],
            temper: Temper::Sleepy,
        },
    },
    Mascot {
        id: "bones",
        name: "Rosy",
        about: "A round face with friendly oval eyes",
        face: Face::Blush,
        body: Body {
            a: 0.66,
            b: 0.70,
            n: 2.2,
            taper: 0.,
            dy: 0.06,
            eyes: &[oval(-0.2, -0.08, 0.2, 0.3), oval(0.2, -0.08, 0.2, 0.3)],
            temper: Temper::Calm,
        },
    },
];

pub struct MascotColor {
    pub id: &'static str,
    pub body: u32,
    pub shade: u32,
}

pub const COLORS: &[MascotColor] = &[
    MascotColor {
        id: "coral",
        body: 0xef6b5f,
        shade: 0xc94a45,
    },
    MascotColor {
        id: "yellow",
        body: 0xf6c94a,
        shade: 0xe0a92c,
    },
    MascotColor {
        id: "green",
        body: 0x7fd05a,
        shade: 0x5aae3c,
    },
    MascotColor {
        id: "lime",
        body: 0xc3e45a,
        shade: 0x9ec43a,
    },
    MascotColor {
        id: "violet",
        body: 0xa98bf5,
        shade: 0x8263dc,
    },
    MascotColor {
        id: "teal",
        body: 0x5fd0c0,
        shade: 0x36ab9c,
    },
    MascotColor {
        id: "blue",
        body: 0x6ea8ff,
        shade: 0x4b82e0,
    },
    MascotColor {
        id: "pink",
        body: 0xff8fbf,
        shade: 0xe2669c,
    },
];

fn hash(text: &str) -> u32 {
    text.bytes().fold(0x811c_9dc5, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

/// A stable avatar for a seed, so Interns saved without one keep their look.
pub fn default_avatar(seed: &str) -> InternAvatar {
    let value = hash(seed);
    InternAvatar {
        mascot: MASCOTS[value as usize % MASCOTS.len()].id.into(),
        color: COLORS[(value >> 8) as usize % COLORS.len()].id.into(),
    }
}

/// The mascot and colour an avatar draws, unknown ids falling back to the
/// first of each so an Intern saved by a newer client still has a face.
pub fn resolve(avatar: &InternAvatar) -> (&'static Mascot, &'static MascotColor) {
    let mascot = MASCOTS
        .iter()
        .find(|m| m.id == avatar.mascot)
        .unwrap_or(&MASCOTS[0]);
    let color = COLORS
        .iter()
        .find(|c| c.id == avatar.color)
        .unwrap_or(&COLORS[0]);
    (mascot, color)
}

/// The eye colour on every body colour.
pub const EYE: u32 = 0x18181c;

/// Where a mascot is looking, how it is held and what its eyes say, in
/// degrees and avatar units.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Pose {
    /// Turn: positive faces right.
    pub yaw: f32,
    /// Nod: positive faces down.
    pub pitch: f32,
    /// Vertical offset: positive is lower.
    pub lift: f32,
    /// Eye offset across the face.
    pub gaze: (f32, f32),
    /// 0 is open, 1 is shut.
    pub blink: f32,
    /// Extra eye size: 0 is normal, 0.25 is a quarter larger.
    pub wide: f32,
    /// Upper lids lowered into a focused look: 0 is open, 1 covers half the eye.
    pub lid: f32,
    /// Lids slanting down toward the outer corners, a worried look: 0 is
    /// level, 1 is a clear droop.
    pub worry: f32,
    /// Eyes curved into happy arcs: 0 is round, 1 is an arc.
    pub smile: f32,
}

impl Pose {
    /// The pose `t` of the way from `self` to `to`.
    pub fn mix(self, to: Pose, t: f32) -> Pose {
        let m = |a: f32, b: f32| a + (b - a) * t;
        Pose {
            yaw: m(self.yaw, to.yaw),
            pitch: m(self.pitch, to.pitch),
            lift: m(self.lift, to.lift),
            gaze: (m(self.gaze.0, to.gaze.0), m(self.gaze.1, to.gaze.1)),
            blink: m(self.blink, to.blink),
            wide: m(self.wide, to.wide),
            lid: m(self.lid, to.lid),
            worry: m(self.worry, to.worry),
            smile: m(self.smile, to.smile),
        }
    }
}

/// What an Intern is doing, as its mascot shows it. Each mood comes from
/// state the client already has: `mood_of` in the shell and `moodOf` in
/// the web client hold the mapping.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Mood {
    /// Active with nothing running, or nothing known: calm and a little
    /// curious, glancing around now and then.
    #[default]
    Awake,
    /// Paused or stopped: eyes closed, head dipped, still.
    Resting,
    /// Its home device is offline: eyes closed and the picture dimmed, so
    /// stale state never reads as activity.
    Offline,
    /// The Intern itself is running a turn, thinking or using tools: focused
    /// eyes and a steady bounce.
    Working,
    /// Only its threads are working: eyes scanning back and forth.
    Delegating,
    /// Waiting on you: wide eyes on the pointer and a hop now and then.
    NeedsYou,
    /// Its last turn failed: worried eyes and a small shake now and then.
    Blocked,
    /// Finished, with the result not seen yet: happy arcs for eyes.
    Done,
}

impl Mood {
    /// Words for the mood, for tooltips and screen readers.
    pub fn label(self) -> &'static str {
        match self {
            Mood::Awake => "Idle",
            Mood::Resting => "Resting",
            Mood::Offline => "Offline",
            Mood::Working => "Working",
            Mood::Delegating => "Threads working",
            Mood::NeedsYou => "Needs you",
            Mood::Blocked => "Needs attention",
            Mood::Done => "Done",
        }
    }

    /// Whether the mood moves all the time rather than in short moments.
    pub fn busy(self) -> bool {
        matches!(self, Mood::Working | Mood::Delegating)
    }
}

/// The largest turn toward a look target.
pub const LOOK_YAW: f32 = 12.;
pub const LOOK_PITCH: f32 = 8.;
/// How quickly eyes and head catch up with a look target, in ms.
pub const EYES_FOLLOW_MS: f32 = 72.;
pub const HEAD_FOLLOW_MS: f32 = 190.;
/// How long a change of mood takes to blend, in ms.
pub const TRANSITION_MS: u64 = 420;
/// How long the gesture that greets a new mood lasts, in ms.
pub const GREETING_MS: u64 = 620;

fn ease_quick(t: f32) -> f32 {
    1. - (1. - t).powi(4)
}

fn ease_gentle(t: f32) -> f32 {
    t * t * t * (t * (6. * t - 15.) + 10.)
}

/// How shut the eyes are at `ms`: blinks fall at the temper's cycled gaps,
/// close quickly, hold a moment and reopen gently.
pub fn blink_at(mascot: &Mascot, ms: u64) -> f32 {
    let temper = mascot.body.temper;
    let gaps = temper.intervals();
    let cycle: u64 = gaps.iter().sum();
    // Each mascot starts at its own point in the cycle.
    let t = (ms + u64::from(hash(mascot.id)) % cycle) % cycle;
    let mut end = 0;
    for gap in gaps {
        end += gap;
        let length = temper.blink_ms().min(*gap);
        if (end - length..end).contains(&t) {
            let p = (t - (end - length)) as f32 / length as f32;
            return if p < 0.23 {
                ease_quick(p / 0.23)
            } else if p < 0.39 {
                1.
            } else {
                1. - ease_gentle((p - 0.39) / 0.61)
            };
        }
    }
    0.
}

/// Where the eyes rest at `ms` when they move between fixed points: every
/// `period` they travel to the next point in `travel` ms, then hold, so
/// between glances nothing moves.
fn glance(mascot: &Mascot, ms: u64, period: u64, travel: f32, points: &[(f32, f32)]) -> (f32, f32) {
    let t = ms + u64::from(hash(mascot.id)) % period;
    let step = (t / period) as usize;
    let k = ease_gentle(((t % period) as f32 / travel).min(1.));
    let (from, to) = (
        points[(step + points.len() - 1) % points.len()],
        points[step % points.len()],
    );
    (from.0 + (to.0 - from.0) * k, from.1 + (to.1 - from.1) * k)
}

/// A brief gesture repeating every `period` ms: how far through it the
/// mascot is at `ms`, or `None` between gestures.
fn now_and_then(mascot: &Mascot, ms: u64, period: u64, length: u64) -> Option<f32> {
    let t = (ms + u64::from(hash(mascot.id)) % period) % period;
    (t < length).then(|| t as f32 / length as f32)
}

/// The pose at `ms` in `mood`, turned by `eyes` and `head`: smoothed look
/// targets in -1..1, positive toward the right and down. Only the busy moods
/// move all the time; the others hold still between blinks, glances and
/// gestures, so a quiet roster costs nothing to draw.
pub fn idle_pose(mascot: &Mascot, mood: Mood, ms: u64, eyes: (f32, f32), head: (f32, f32)) -> Pose {
    let s = (ms as f32 / 1000.) + (hash(mascot.id) % 1000) as f32 / 37.;
    let sway = |rate: f32, phase: f32| (s * rate + phase).sin();
    let looking = Pose {
        yaw: head.0 * LOOK_YAW,
        pitch: head.1 * LOOK_PITCH,
        gaze: (eyes.0 * 0.08, eyes.1 * 0.06),
        blink: blink_at(mascot, ms),
        ..Pose::default()
    };
    match mood {
        Mood::Awake => {
            // Mostly looking ahead, now and then a curious glance.
            const AROUND: [(f32, f32); 6] = [
                (0., 0.),
                (0.8, -0.2),
                (0., 0.),
                (-0.7, 0.3),
                (0., 0.),
                (0.3, 0.6),
            ];
            let g = glance(mascot, ms, 3100, 260., &AROUND);
            Pose {
                yaw: looking.yaw + g.0 * 4.,
                pitch: looking.pitch + g.1 * 3.,
                gaze: (looking.gaze.0 + g.0 * 0.08, looking.gaze.1 + g.1 * 0.05),
                ..looking
            }
        }
        Mood::Resting => Pose {
            pitch: 5.,
            blink: 1.,
            ..Pose::default()
        },
        Mood::Offline => Pose {
            pitch: 2.,
            blink: 1.,
            ..Pose::default()
        },
        Mood::Working => {
            // Focused: lids lowered, eyes moving between points of work, a
            // steady light bounce.
            const WORK: [(f32, f32); 4] = [(0., 0.3), (0.6, 0.35), (-0.5, 0.3), (0.1, 0.)];
            let g = glance(mascot, ms, 1500, 170., &WORK);
            let bounce = sway(3.8, 0.).abs();
            Pose {
                yaw: g.0 * 5. + head.0 * LOOK_YAW * 0.5,
                pitch: g.1 * 3. + head.1 * LOOK_PITCH * 0.5,
                lift: -bounce * 0.07,
                gaze: (g.0 * 0.08 + eyes.0 * 0.04, g.1 * 0.05 + eyes.1 * 0.03),
                wide: 0.04,
                lid: 0.38,
                ..looking
            }
        }
        Mood::Delegating => {
            // Watching its threads: eyes sweep side to side, the head trails.
            let sweep = sway(1.9, 0.);
            Pose {
                yaw: sway(1.9, -0.6) * 5. + head.0 * LOOK_YAW * 0.4,
                gaze: (sweep * 0.11 + eyes.0 * 0.03, looking.gaze.1),
                lid: 0.2,
                ..looking
            }
        }
        Mood::NeedsYou => {
            // Calling for you: wide eyes on the pointer, a hop now and then.
            let mut pose = Pose {
                pitch: looking.pitch - 3.,
                gaze: (eyes.0 * 0.11, eyes.1 * 0.08),
                wide: 0.3,
                ..looking
            };
            if let Some(p) = now_and_then(mascot, ms, 2400, 380) {
                let hop = (p * std::f32::consts::PI).sin();
                pose.lift = -hop * 0.12;
                pose.blink = 0.;
            }
            pose
        }
        Mood::Blocked => {
            // Worried: lids slanting down, eyes low, a small shake now and then.
            let mut pose = Pose {
                pitch: looking.pitch + 4.,
                gaze: (looking.gaze.0, looking.gaze.1 + 0.04),
                lid: 0.1,
                worry: 1.,
                ..looking
            };
            if let Some(p) = now_and_then(mascot, ms, 3400, 520) {
                pose.yaw += (p * std::f32::consts::TAU * 2.).sin() * 6. * (1. - p);
            }
            pose
        }
        Mood::Done => Pose {
            pitch: looking.pitch - 2.,
            smile: 1.,
            blink: 0.,
            ..looking
        },
    }
}

/// A still pose that still says what the Intern is doing, for reduced motion.
pub fn still_pose(mood: Mood) -> Pose {
    match mood {
        Mood::Awake => Pose::default(),
        Mood::Resting => Pose {
            pitch: 5.,
            blink: 1.,
            ..Pose::default()
        },
        Mood::Offline => Pose {
            pitch: 2.,
            blink: 1.,
            ..Pose::default()
        },
        Mood::Working => Pose {
            wide: 0.04,
            lid: 0.38,
            gaze: (0., 0.04),
            ..Pose::default()
        },
        Mood::Delegating => Pose {
            yaw: 4.,
            gaze: (0.1, 0.),
            lid: 0.2,
            ..Pose::default()
        },
        Mood::NeedsYou => Pose {
            wide: 0.3,
            pitch: -5.,
            ..Pose::default()
        },
        Mood::Blocked => Pose {
            pitch: 4.,
            gaze: (0., 0.04),
            lid: 0.1,
            worry: 1.,
            ..Pose::default()
        },
        Mood::Done => Pose {
            pitch: -2.,
            smile: 1.,
            ..Pose::default()
        },
    }
}

/// The gesture a mascot makes on entering `to` from `from`, `p` of the way
/// through [`GREETING_MS`], added to its pose.
fn greet(from: Mood, to: Mood, p: f32, pose: &mut Pose) {
    let arc = (p * std::f32::consts::PI).sin();
    match to {
        // Work arrived: a quick, wide-eyed hop before it settles to focus.
        Mood::Working | Mood::Delegating if !from.busy() => {
            pose.lift -= arc * 0.08;
            pose.wide += arc * 0.25 * (1. - p);
            pose.lid *= p;
            pose.blink *= p;
        }
        // Finished: a small happy bounce.
        Mood::Done => {
            pose.lift -= arc * 0.06;
        }
        // Calling: look up sharply.
        Mood::NeedsYou => {
            pose.lift -= arc * 0.07;
            pose.wide += arc * 0.1;
        }
        // Something went wrong: one shake.
        Mood::Blocked => {
            pose.yaw += (p * std::f32::consts::TAU * 2.).sin() * 7. * (1. - p);
        }
        _ => {}
    }
}

/// One mascot's mood over time: blends each change of mood from wherever the
/// mascot was, and greets the new mood with a gesture. The first mood shows
/// at once, so a mascot drawn for the first time never replays a change.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Animator {
    mood: Mood,
    previous: Mood,
    from: Option<Pose>,
    changed: u64,
}

impl Animator {
    pub fn new(mood: Mood) -> Self {
        Self {
            mood,
            previous: mood,
            from: None,
            changed: 0,
        }
    }

    pub fn mood(&self) -> Mood {
        self.mood
    }

    /// Move to `mood` at `ms`, starting from the pose shown at that moment.
    pub fn set(
        &mut self,
        mascot: &Mascot,
        mood: Mood,
        ms: u64,
        eyes: (f32, f32),
        head: (f32, f32),
    ) {
        if mood == self.mood {
            return;
        }
        self.from = Some(self.pose(mascot, ms, eyes, head));
        self.previous = self.mood;
        self.mood = mood;
        self.changed = ms;
    }

    /// Whether a change of mood is still blending or greeting at `ms`.
    pub fn changing(&self, ms: u64) -> bool {
        self.from.is_some() && ms.saturating_sub(self.changed) < TRANSITION_MS.max(GREETING_MS)
    }

    /// The pose at `ms`.
    pub fn pose(&self, mascot: &Mascot, ms: u64, eyes: (f32, f32), head: (f32, f32)) -> Pose {
        let mut pose = idle_pose(mascot, self.mood, ms, eyes, head);
        let Some(from) = self.from else {
            return pose;
        };
        let since = ms.saturating_sub(self.changed);
        if since < TRANSITION_MS {
            pose = from.mix(pose, ease_gentle(since as f32 / TRANSITION_MS as f32));
        }
        if since < GREETING_MS {
            greet(
                self.previous,
                self.mood,
                since as f32 / GREETING_MS as f32,
                &mut pose,
            );
        }
        pose
    }
}

/// A grid cell of a drawn mascot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Cell {
    Body,
    Eye,
}

/// Cells across for an avatar `size` logical pixels wide.
pub fn grid_for(size: f32) -> usize {
    // About one and a half logical pixels per cell: pixel art, but fine.
    (((size / 1.5).round() as usize).clamp(16, 44) / 2) * 2
}

/// Mascots are modelled with room to sway, then drawn this much larger so
/// they fill their tile.
const ZOOM: f32 = 1.16;

/// `mascot` in `pose` on a `grid` x `grid` raster, row by row. Everything
/// lands on whole cells: the body only ever moves by a whole cell, and the
/// eyes are whole-cell boxes whose lids, worry and smile add or remove cells,
/// so a face never smears between pixels.
pub fn raster(mascot: &Mascot, grid: usize, pose: Pose) -> Vec<Option<Cell>> {
    raster_eyes(mascot, grid, pose).0
}

/// [`raster`], with which eye (1, 2, ...) drew each cell, 0 for none.
fn raster_eyes(mascot: &Mascot, grid: usize, pose: Pose) -> (Vec<Option<Cell>>, Vec<u8>) {
    let body = mascot.body;
    let (yaw, pitch) = (pose.yaw.to_radians(), pose.pitch.to_radians());
    let g = grid as f32;
    let cell = 2. / g / ZOOM;
    let depth = 0.9 * body.a.min(body.b);
    // A turned body looks a touch narrower.
    let a = body.a * (1. - 0.08 * yaw.sin().powi(2));
    let centre_y = body.dy + (pose.lift / cell).round() * cell;
    let inside = |qx: f32, qy: f32| {
        let along = (qy / body.b).clamp(-1., 1.);
        let half = a * (1. - body.taper * (0.5 - 0.5 * along));
        (qx / half).abs().powf(body.n) + (qy / body.b).abs().powf(body.n) <= 1.
    };
    let mut out = vec![None; grid * grid];
    for y in 0..grid {
        for x in 0..grid {
            let px = ((x as f32 + 0.5) / g * 2. - 1.) / ZOOM;
            let py = ((y as f32 + 0.5) / g * 2. - 1.) / ZOOM - centre_y;
            if inside(px, py) {
                out[y * grid + x] = Some(Cell::Body);
            }
        }
    }
    let bodies: Vec<bool> = out.iter().map(Option::is_some).collect();
    // Keep a ring of body around every eye cell, so an eye near the rim
    // never bites into the silhouette.
    let solid = |x: isize, y: isize| {
        (0..grid as isize).contains(&x)
            && (0..grid as isize).contains(&y)
            && bodies[y as usize * grid + x as usize]
    };
    let min_side = 2. / g * 1.05 / ZOOM;
    // Which eye drew each cell, so two eyes never run together into one bar.
    let mut owner = vec![0u8; grid * grid];
    for (n, eye) in body.eyes.iter().enumerate() {
        let id = n as u8 + 1;
        // The eye sits on the front of an ellipsoid; turn it with the head.
        let (u, v) = (eye.x / body.a, eye.y / body.b);
        let z0 = depth * (1. - u * u - v * v).max(0.05).sqrt();
        let (x1, z1) = (
            eye.x * yaw.cos() + z0 * yaw.sin(),
            -eye.x * yaw.sin() + z0 * yaw.cos(),
        );
        let (y2, z2) = (
            eye.y * pitch.cos() + z1 * pitch.sin(),
            -eye.y * pitch.sin() + z1 * pitch.cos(),
        );
        // Past the rim it is out of sight.
        if z2 < 0.12 * depth {
            continue;
        }
        let squeeze = |turned: f32, rest: f32| (turned.cos() / rest.cos()).clamp(0.6, 1.2);
        let grow = 1. + pose.wide;
        let shut = pose.blink > 0.8;
        // Closed eyes are a line; a slit, already a line, narrows instead.
        let slit = eye.h * ZOOM * g / 2. < 2.5;
        let w = (eye.w
            * grow
            * squeeze(x1.atan2(z1), eye.x.atan2(z0))
            * if shut && slit { 0.7 } else { 1. })
        .max(min_side);
        let h = (eye.h * grow * squeeze(y2.atan2(z2), eye.y.atan2(z0)) * (1. - pose.blink))
            .max(min_side);
        // Whole-cell boxes keep eyes crisp; trimmed corners round them.
        let cx = ((x1 + pose.gaze.0) * ZOOM + 1.) / 2. * g;
        // An eye centred on a grid line needs an even width, one centred in
        // a cell an odd one, or it lands a cell off and the face goes lopsided.
        let mut wc = ((w * ZOOM * g / 2.).round() as isize).max(1);
        if wc % 2 != ((cx * 2.).round() as isize).rem_euclid(2) {
            wc += if (w * ZOOM * g / 2.) > wc as f32 {
                1
            } else {
                -1
            };
            wc = wc.max(1);
        }
        let hc = ((h * ZOOM * g / 2.).round() as isize).max(1);
        let cy = ((y2 + pose.gaze.1 + centre_y) * ZOOM + 1.) / 2. * g;
        let x0 = (cx - wc as f32 / 2. + 0.5).floor() as isize;
        let y0 = (cy - hc as f32 / 2. + 0.5).floor() as isize;
        let mut put = |xx: isize, yy: isize| {
            let ring = [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)];
            // A full cell of body between eyes, diagonals included.
            let around = (-1..=1).flat_map(|dy| (-1..=1).map(move |dx| (dx, dy)));
            let apart = around.into_iter().all(|(dx, dy)| {
                let (x, y) = (xx + dx, yy + dy);
                !(0..grid as isize).contains(&x)
                    || !(0..grid as isize).contains(&y)
                    || [0, id].contains(&owner[y as usize * grid + x as usize])
            });
            if apart && ring.iter().all(|(dx, dy)| solid(xx + dx, yy + dy)) {
                out[yy as usize * grid + xx as usize] = Some(Cell::Eye);
                owner[yy as usize * grid + xx as usize] = id;
            }
        };
        if pose.smile > 0.5 {
            // Happy: an arch of cells, widened so it reads even when the eye
            // is two cells across.
            let aw = if wc < 3 { wc + 2 } else { wc };
            let xs = x0 - (aw - wc) / 2;
            let top = y0 + hc / 4;
            for xx in xs + 1..xs + aw - 1 {
                put(xx, top);
            }
            for yy in top + 1..=top + (hc / 4).max(1) {
                put(xs, yy);
                put(xs + aw - 1, yy);
            }
            continue;
        }
        // Lids come down from the top, straight across when focused and
        // lower at the outer corner when worried.
        let lowered = ((hc as f32 * pose.lid * 0.7).round() as isize).min(hc - 1);
        let outer_left = eye.x < 0.;
        let round = wc >= 3 && hc >= 3 && wc + hc >= 7;
        for yy in y0..y0 + hc {
            for xx in x0..x0 + wc {
                let outward = if wc > 1 {
                    let i = if outer_left {
                        x0 + wc - 1 - xx
                    } else {
                        xx - x0
                    };
                    i as f32 / (wc - 1) as f32
                } else {
                    0.
                };
                let worried = (outward * hc as f32 * 0.5 * pose.worry).round() as isize;
                let lid = y0 + (lowered + worried).min(hc - 1);
                let corner = (xx == x0 || xx == x0 + wc - 1)
                    && ((yy == y0 && lowered == 0) || yy == y0 + hc - 1);
                if yy < lid
                    || (corner && round)
                    || xx < 0
                    || yy < 0
                    || xx >= grid as isize
                    || yy >= grid as isize
                {
                    continue;
                }
                put(xx, yy);
            }
        }
    }
    (out, owner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configs_saved_before_custom_images_still_load() {
        use crate::interns::{InternConfig, avatar_image_ok};
        let old = r#"{"name":"Ops","purpose":"","homeDeviceId":"d","repositories":[],
            "coordinatorModel":{"harness":"claude-code","model":null},"workerDeviceId":"d",
            "maxConcurrentWorkers":4,"maxFollowups":3,"avatar":{"mascot":"hex","color":"pink"}}"#;
        let config: InternConfig = serde_json::from_str(old).unwrap();
        assert_eq!(config.avatar_image, None);
        assert_eq!(resolve(config.avatar.as_ref().unwrap()).0.name, "Orbit");
        // Without an image the saved shape is unchanged, so older clients
        // and engines read what newer ones write.
        let saved = serde_json::to_value(&config).unwrap();
        assert!(saved.get("avatarImage").is_none());
        assert_eq!(
            saved["avatar"],
            serde_json::json!({"mascot":"hex","color":"pink"})
        );
        let image = "data:image/png;base64,iVBORw0KGgo=";
        let with = InternConfig {
            avatar_image: Some(image.into()),
            ..config
        };
        let text = serde_json::to_string(&with).unwrap();
        assert!(text.contains(r#""avatarImage":"data:image/png;base64,iVBORw0KGgo=""#));
        assert_eq!(serde_json::from_str::<InternConfig>(&text).unwrap(), with);
        // The avatar itself never gains fields, so personas stay small.
        let avatar: InternAvatar =
            serde_json::from_str(r#"{"mascot":"bolt","color":"teal","future":1}"#).unwrap();
        assert_eq!(
            serde_json::to_string(&avatar).unwrap(),
            r#"{"mascot":"bolt","color":"teal"}"#
        );

        assert!(avatar_image_ok(image));
        assert!(avatar_image_ok("data:image/jpeg;base64,/9j/4AAQ"));
        for bad in [
            "",
            "data:image/png;base64,",
            "data:image/svg+xml;base64,PHN2Zz4=",
            "https://example.com/a.png",
            "data:image/png;base64,abc\"<x>",
        ] {
            assert!(!avatar_image_ok(bad), "{bad}");
        }
        let huge = format!(
            "data:image/png;base64,{}",
            "A".repeat(crate::interns::AVATAR_IMAGE_MAX_LEN)
        );
        assert!(!avatar_image_ok(&huge));
    }
}
