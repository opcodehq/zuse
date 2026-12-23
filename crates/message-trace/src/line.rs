//! The fields every log line about a message carries, with the same names on
//! every hop: `event, workspace, session, message_id, ref, attempt,
//! command, code, duration_ms`. Call [`emit`] at each transition instead of writing a
//! `tracing` line by hand, and the trace command finds all of them by any of
//! the ids.
//!
//! Never put into a line: message text, file names or contents, URLs with a
//! query, tokens or headers. Ids, sizes, counts and codes only.

use crate::{Event, code, reference::ref_of};
use serde::Serialize;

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

/// The reserved field names. A line may carry others; these mean one thing.
pub const FIELDS: &[&str] = &[
    "ts",
    "level",
    "component",
    "event",
    "workspace",
    "session",
    "message_id",
    "ref",
    "attempt",
    "command",
    "request",
    "code",
    "duration_ms",
    "msg",
];

/// One line of the fixed shape, for parts that write their own log file
/// (the supervisor, the phones) instead of going through `tracing`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Line<'a> {
    pub ts: &'a str,
    pub level: &'a str,
    pub component: &'a str,
    pub event: &'a str,
    pub workspace: &'a str,
    pub session: &'a str,
    /// Not `message`: that name is the text of a `tracing` line.
    pub message_id: &'a str,
    #[serde(rename = "ref")]
    pub reference: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

impl<'a> Line<'a> {
    /// `ts` is RFC 3339 in UTC. A code that is not shaped like one is
    /// dropped: error text must not ride in the code field.
    pub fn new(
        ts: &'a str,
        component: &'a str,
        event: Event,
        ids: Ids<'a>,
        code: Option<&'a str>,
    ) -> Self {
        let code = code.filter(|code| code::valid(code));
        Self {
            ts,
            level: if code.is_some() && !event.rests() || failure(event) {
                "WARN"
            } else {
                "INFO"
            },
            component,
            event: event.as_str(),
            workspace: ids.workspace,
            session: ids.session,
            message_id: ids.message,
            reference: ref_of(ids.message),
            attempt: ids.attempt,
            command: ids.command,
            code,
            duration_ms: None,
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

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

    #[test]
    fn a_line_has_the_reserved_names_and_nothing_else() {
        let ids = Ids::new("workspace_1", "s-1", "m-1")
            .attempt(2)
            .command("c-1");
        let mut line = Line::new(
            "2026-12-23T11:00:00Z",
            "runtime",
            Event::Failed,
            ids,
            Some("stalled"),
        );
        line.duration_ms = Some(1200);
        let value: serde_json::Value = serde_json::from_str(&line.to_json()).unwrap();
        let object = value.as_object().unwrap();
        for key in object.keys() {
            assert!(FIELDS.contains(&key.as_str()), "{key}");
        }
        assert_eq!(value["event"], "failed");
        assert_eq!(value["ref"], ref_of("m-1"));
        assert_eq!(value["level"], "WARN");
        assert_eq!(
            (value["attempt"].as_i64(), value["duration_ms"].as_i64()),
            (Some(2), Some(1200))
        );
    }

    #[test]
    fn error_text_cannot_ride_in_the_code_field() {
        let ids = Ids::new("workspace_1", "s-1", "m-1");
        let line = Line::new(
            "2026-12-23T11:00:00Z",
            "api",
            Event::Refused,
            ids,
            Some("GET https://x/?token=abc failed"),
        );
        assert_eq!(line.code, None);
        assert!(!line.to_json().contains("token"));
    }

    #[test]
    fn waiting_with_a_reason_is_not_a_warning() {
        let ids = Ids::new("workspace_1", "s-1", "m-1");
        assert_eq!(
            Line::new("t", "api", Event::Held, ids, Some("computer-asleep")).level,
            "INFO"
        );
        assert_eq!(
            Line::new("t", "api", Event::WakeExhausted, ids, None).level,
            "WARN"
        );
    }
}
