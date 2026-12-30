//! Intern avatars, shared by every client: soft blobs with block eyes that
//! look at you, change shape with what they are doing, and melt from one act
//! into the next.
//!
//! This is the one place they are designed. A [`Mascot`] is a body and an
//! expression; an [`Act`] is something it can be seen doing. [`act_pose`] gives
//! the [`Pose`] for any moment of an act, an [`Animator`] carries one act into
//! the next, and [`draw`] turns a pose into flat filled outlines. The web client
//! ports this in `apps/web-solid/src/features/interns/mascot-*.ts`; phones show
//! still faces. The tests here write what those clients need (run them with
//! `UPDATE_MASCOTS=1`) and fail when it is stale.
//!
//! Mascot and colour ids are saved with each Intern, so art and names can
//! change but ids cannot.
use crate::interns::InternAvatar;

mod draw;
mod motion;
mod pose;
mod shape;
pub use draw::{Layer, SIDE, Step, draw};
pub use motion::{Act, Animator, act_pose, still_pose};
pub use pose::{LookId, Pose};
pub use shape::BodyId;

#[derive(Debug, PartialEq)]
pub struct Mascot {
    pub id: &'static str,
    pub name: &'static str,
    /// One line for tooltips and accessibility.
    pub about: &'static str,
    pub body: BodyId,
    pub look: LookId,
}

const fn mascot(
    id: &'static str,
    name: &'static str,
    about: &'static str,
    body: BodyId,
    look: LookId,
) -> Mascot {
    Mascot {
        id,
        name,
        about,
        body,
        look,
    }
}

/// New Interns start with one of the first this many mascots and colours.
const DEFAULT_MASCOTS: usize = 9;
const DEFAULT_COLORS: usize = 8;

#[rustfmt::skip]
pub static MASCOTS: &[Mascot] = &[
    mascot("bolt", "Pebble", "Wide awake and ready to start", BodyId::Squircle, LookId::Neutral),
    mascot("ace", "Comet", "Thrilled about everything", BodyId::Ball, LookId::Excited),
    mascot("brawler", "Brick", "Heavy lids and nothing to prove", BodyId::Pill, LookId::Unimpressed),
    mascot("hex", "Hex", "Knows it did a good job", BodyId::Hexagon, LookId::Proud),
    mascot("squire", "Bean", "Eyebrows up, always asking", BodyId::Egg, LookId::Curious),
    mascot("shade", "Slab", "Tall, with no comment", BodyId::Tall, LookId::Unimpressed),
    mascot("rogue", "Wink", "In on the joke", BodyId::Squircle, LookId::Wink),
    mascot("viking", "Doze", "Half asleep, floating along", BodyId::Cloud, LookId::Sleepy),
    mascot("bones", "Rosy", "Round and happy", BodyId::Ball, LookId::Happy),
    mascot("cheeky", "Cheeky", "Tongue out, up to something", BodyId::Pebble, LookId::Cheeky),
    mascot("giggles", "Giggles", "Laughs at its own jokes", BodyId::Squircle, LookId::Laughing),
    mascot("nova", "Nova", "Stars in both eyes", BodyId::Gem, LookId::Excited),
    mascot("puzzle", "Puzzle", "Still working it out", BodyId::Squircle, LookId::Confused),
    mascot("blush", "Blush", "Peeks, then looks away", BodyId::Egg, LookId::Shy),
    mascot("gasp", "Gasp", "Did not see that coming", BodyId::Tall, LookId::Surprised),
    mascot("schemer", "Schemer", "Has a plan and won't say", BodyId::Triangle, LookId::Suspicious),
    mascot("champ", "Champ", "Chin up, chest out", BodyId::Squircle, LookId::Proud),
    mascot("sleuth", "Sleuth", "Checks everything twice", BodyId::Hexagon, LookId::Suspicious),
    mascot("goggles", "Goggles", "Enormous eyes, misses nothing", BodyId::Ball, LookId::Wide),
    mascot("dizzy", "Dizzy", "One eye each way", BodyId::Pebble, LookId::Dizzy),
    mascot("dew", "Dewdrop", "Sad, but still showing up", BodyId::Drop, LookId::Sad),
    mascot("jitter", "Jitter", "Had too much coffee", BodyId::Cloud, LookId::Scared),
    mascot("ember", "Ember", "Gritted teeth and full focus", BodyId::Triangle, LookId::Angry),
    mascot("napper", "Napper", "Five more minutes", BodyId::Pill, LookId::Sleepy),
    mascot("facet", "Facet", "Sees every side", BodyId::Gem, LookId::Curious),
    mascot("breeze", "Breeze", "Nothing but blue skies", BodyId::Cloud, LookId::Happy),
];

/// How mascots are drawn. Each app has a setting for it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MascotStyle {
    #[default]
    Flat,
    /// Shaded as if round: the body and balls go through [`Layer::shaded`].
    Solid,
}

impl MascotStyle {
    pub const ALL: [Self; 2] = [Self::Flat, Self::Solid];
    pub const fn label(self) -> &'static str {
        match self {
            Self::Flat => "Flat",
            Self::Solid => "3D",
        }
    }
}

pub struct MascotColor {
    pub id: &'static str,
    pub body: u32,
}

#[rustfmt::skip]
pub const COLORS: &[MascotColor] = &[
    MascotColor { id: "coral", body: 0xfb2f2f },
    MascotColor { id: "yellow", body: 0xffc400 },
    MascotColor { id: "green", body: 0x00c853 },
    MascotColor { id: "lime", body: 0xc9ec10 },
    MascotColor { id: "violet", body: 0x743fe5 },
    MascotColor { id: "teal", body: 0x00c9bd },
    MascotColor { id: "blue", body: 0x108dfb },
    MascotColor { id: "pink", body: 0xfa167f },
    MascotColor { id: "orange", body: 0xff6a00 },
];

fn hash(text: &str) -> u32 {
    text.bytes().fold(0x811c_9dc5, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

/// A stable avatar for a seed, so Interns saved without one keep their look.
/// It draws from a fixed first few, so adding mascots never changes it.
pub fn default_avatar(seed: &str) -> InternAvatar {
    let value = hash(seed);
    InternAvatar {
        mascot: MASCOTS[value as usize % DEFAULT_MASCOTS].id.into(),
        color: COLORS[(value >> 8) as usize % DEFAULT_COLORS].id.into(),
    }
}

/// An Intern's saved avatar, or the one its id gives it.
pub fn avatar_of(intern: &crate::interns::Intern) -> InternAvatar {
    intern
        .config
        .avatar
        .clone()
        .unwrap_or_else(|| default_avatar(&intern.id))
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

/// What an Intern is doing, as its mascot shows it. Each mood comes from
/// state the client already has: `mood_of` in the shell and `moodOf` in
/// the web client hold the mapping.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Mood {
    /// Nothing to report on, as in a picker or a message's sender line: calm
    /// and a little curious, glancing around now and then.
    #[default]
    Awake,
    /// Nothing running, or paused or stopped: asleep, eyes closed and head
    /// dipped, so it never looks like one at work.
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

    /// The mood to show on a surface in the mascot's own color, where only
    /// its face can be seen: some moods hide it to make a shape of the body.
    pub fn on_own_color(self) -> Self {
        match self {
            Mood::NeedsYou | Mood::Done => Mood::Awake,
            mood => mood,
        }
    }
}

/// How quickly eyes and head catch up with a look target, in ms.
pub const EYES_FOLLOW_MS: f32 = 72.;
pub const HEAD_FOLLOW_MS: f32 = 190.;

#[cfg(test)]
mod tests;
