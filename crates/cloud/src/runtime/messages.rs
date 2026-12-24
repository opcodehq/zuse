//! One record per message, one way in, one writer per transition
//! (internal-docs/foundation/one-message-pipeline.md).
//!
//! ```text
//!  accepted ─▶ held(reason) ◀─▶ accepted ─▶ delivered ─▶ started ─▶ finished
//!     │            │                                        ├────▶ failed
//!     └────────────┴──▶ cancelled                           ├────▶ cancelled
//!                                                           └────▶ interrupted
//! ```
//!
//! The queue row is the message and its execution row is the latest attempt.
//! [`state::state_of`] derives the state from those facts; it is never stored.
//! Only [`transitions`] writes the two tables' `state` columns, which
//! [`writers_lint`] checks: liveness, the backstop, Stop, handoff and the
//! mailbox call it with what they learned. Every message enters through
//! [`accept`], which [`accept_lint`] checks.
pub(in crate::runtime) use super::task_commands::{authorized_actor, context, error};
use super::*;
use zuse_protocol::cloud_task_commands as wire;

mod accept;
#[cfg(test)]
mod accept_lint;
mod act;
pub(in crate::runtime) mod held;
pub(crate) mod legacy;
mod promote;
pub(crate) mod read;
mod reference;
pub mod refusal;
mod retry;
mod self_started;
mod settings;
mod state;
pub(in crate::runtime) mod trace;
pub(in crate::runtime) mod transitions;
pub(in crate::runtime) mod wake;
#[cfg(test)]
mod writers_lint;

pub(in crate::runtime) use accept::{Accepted, Named, is_message, named};
pub use accept::{NewMessage, Origin};
pub(in crate::runtime) use promote::{FRONT, attempt_id};
pub use reference::reference;
pub(in crate::runtime) use refusal::ID_TAKEN;
pub use self_started::SelfStarted;
pub const MIGRATION: &str = concat!(
    include_str!("../../migrations/0116_message_record.sql"),
    include_str!("../../migrations/0117_conversation_settings.sql"),
    include_str!("../../migrations/0119_workspace_turns.sql"),
    include_str!("../../migrations/0120_messages_that_join.sql"),
);
