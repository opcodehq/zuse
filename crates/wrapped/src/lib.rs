//! Wrapped, the engine's half: adding up a computer's year from the turns its
//! chats took, and telling several of them as one story in posters to share.
//!
//! Everything here works on what the caller already holds. Nothing is read
//! from disk or sent anywhere.
mod canvas;
mod cards;
mod dither;
mod fonts;
mod story;
mod style;
mod told;
mod words;
mod year;

pub use story::tell;
pub use year::{Sources, year};

#[cfg(test)]
mod tests;
