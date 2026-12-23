//! One vocabulary for following a message from the app, through the server,
//! to the computer and back: the events of its life ([`event`]), the reasons
//! shown to a person ([`code`]), the short reference a person can read out
//! ([`reference`]), the fields every log line carries ([`line`]), what must
//! never be written down ([`redact`]), the bundle a person can copy out of
//! the app ([`bundle`]) and, on the server, the stored timeline (`store`).
//!
//! Design: internal-docs/reliability/untraceable-failures.md.

pub mod bundle;
pub mod code;
pub mod event;
pub mod line;
pub mod redact;
pub mod reference;
#[cfg(feature = "postgres")]
pub mod store;

pub use event::{Event, Source};
pub use line::Ids;
pub use reference::ref_of;
