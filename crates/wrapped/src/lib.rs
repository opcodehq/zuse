//! Wrapped, the engine's half: adding up a computer's year from the turns its
//! chats took, and telling several of them as one story with a card to share.
//!
//! Everything here works on what the caller already holds. Nothing is read
//! from disk or sent anywhere.
mod picture;
mod story;
mod year;

pub use story::tell;
pub use year::{Sources, year};

#[cfg(test)]
mod tests;
