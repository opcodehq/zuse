//! The fields every log line about a message carries, with the same names on
//! every hop: `event, workspace, session, message_id, ref, attempt,
//! command, code, duration_ms`. Call [`emit`] at each transition instead of writing a
//! `tracing` line by hand, and the trace command finds all of them by any of
//! the ids.
//!
//! Never put into a line: message text, file names or contents, URLs with a
//! query, tokens or headers. Ids, sizes, counts and codes only.

use crate::{Event, code, reference::ref_of};

/// Which message. `command` is the id of the attempt on the computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ids<'a> {
    pub workspace: &'a str,
    pub session: &'a str,
    pub message: &'a str,
    pub attempt: Option<i32>,
    pub command: Option<&'a str>,
}

impl<'a> Ids<'a> {
    pub fn new(workspace: &'a str, session: &'a str, message: &'a str) -> Self {
        Self {
            workspace,
            session,
            message,
            attempt: None,
            command: None,
        }
    }

    pub fn attempt(mut self, attempt: i32) -> Self {
        self.attempt = Some(attempt);
        self
    }

    pub fn command(mut self, command: &'a str) -> Self {
        self.command = Some(command);
        self
    }
}

/// The field names [`emit`] writes. A line may carry others; these mean one
/// thing everywhere. `message_id`, not `message`: that name is the text of a
/// `tracing` line.
pub const FIELDS: &[&str] = &[
    "event",
    "workspace",
    "session",
    "message_id",
    "ref",
    "attempt",
    "command",
    "code",
    "duration_ms",
];

fn failure(event: Event) -> bool {
    matches!(
        event,
        Event::Refused
            | Event::WakeFailed
            | Event::WakeExhausted
            | Event::Interrupted
            | Event::Failed
            | Event::UploadFailed
    )
}

/// Log one event of a message through `tracing`, with the shared field
/// names. Failures log at warn so they stand out without a filter.
pub fn emit(event: Event, ids: Ids<'_>, code: Option<&str>, duration_ms: Option<u64>) {
    let code = code.filter(|code| code::valid(code)).unwrap_or("");
    let reference = ref_of(ids.message);
    let attempt = ids.attempt.unwrap_or(0);
    let command = ids.command.unwrap_or("");
    let duration_ms = duration_ms.unwrap_or(0);
    if failure(event) {
        tracing::warn!(event = event.as_str(), workspace = ids.workspace, session = ids.session, message_id = ids.message,
            "ref" = %reference, attempt, command, code, duration_ms, "message event");
    } else {
        tracing::info!(event = event.as_str(), workspace = ids.workspace, session = ids.session, message_id = ids.message,
            "ref" = %reference, attempt, command, code, duration_ms, "message event");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A diagnostics bundle keeps a field only when its name is listed
    /// there, so every field `emit` writes must be.
    #[test]
    fn the_bundle_keeps_every_field_emit_writes() {
        for field in FIELDS {
            let listed = crate::bundle::WORDS.contains(field)
                || crate::bundle::NUMBERS.contains(field)
                || field.ends_with("_ms");
            assert!(listed, "{field}");
        }
    }

    #[test]
    fn ids_build_up() {
        let ids = Ids::new("workspace_1", "s-1", "m-1")
            .attempt(2)
            .command("c-1");
        assert_eq!(
            (ids.attempt, ids.command, ids.message),
            (Some(2), Some("c-1"), "m-1")
        );
    }
}
