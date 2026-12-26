//! The reasons a person is shown for a message that waits, was refused or
//! failed. One table: the reason's stable code, who can do something about
//! it, and the sentence. Apps take the sentence from here (web and phones
//! from `fixtures/codes.json`) and always show the code and the reference
//! after it, so what is on a screenshot is what is in the logs. The one
//! exception is [`SETTINGS_KEPT`], which reports no failure.
//!
//! Rules:
//! - a code is lowercase letters, digits, `_` and `-`, at most 64 characters;
//! - a shipped code is never renamed, reused for another meaning or removed;
//! - a code that is not listed is still shown, as itself, never swallowed by
//!   a general sentence;
//! - the server's own detailed codes (`cloud_task_…`) pass through as codes
//!   and are logged; they are worded by the reason they map to.

use crate::reference::ref_of;
use serde::Serialize;

/// Who can do something about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Class {
    /// Nothing is wrong; it will go on by itself.
    Waiting,
    /// The person sending can fix it (pick a model, connect an agent, …).
    Person,
    /// The plan or credits.
    Plan,
    /// A brief fault; trying again is right.
    Transient,
    /// The computer needs attention.
    Computer,
    /// Ours: this should not happen and is worth a report.
    Bug,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Code {
    pub code: &'static str,
    pub class: Class,
    /// Whether sending the same message again can succeed with nothing else
    /// changed.
    pub retryable: bool,
    /// The sentence, in English; also the fallback of the translation key
    /// `message-reason-<code>`.
    pub text: &'static str,
}

const fn code(code: &'static str, class: Class, retryable: bool, text: &'static str) -> Code {
    Code {
        code,
        class,
        retryable,
        text,
    }
}

use Class::{Bug, Computer, Person, Plan, Transient, Waiting};

/// Said under a message whose record carries `settingsKept`, whatever word
/// that holds. Nothing failed, so it is a quiet line with no code and no
/// reference after it.
pub const SETTINGS_KEPT: Code = code(
    "settings-kept",
    Person,
    false,
    "That model isn't available. This message ran on the chat's current one.",
);

pub const CODES: &[Code] = &[
    // Why a message waits.
    code(
        "computer-asleep",
        Waiting,
        true,
        "Waiting for the computer to wake.",
    ),
    code("computer-waking", Waiting, true, "The computer is waking."),
    code(
        "computer-starting",
        Waiting,
        true,
        "The computer is starting.",
    ),
    code(
        "computer-updating",
        Waiting,
        true,
        "The computer is updating.",
    ),
    code("agent-updating", Waiting, true, "The agent is updating."),
    code(
        "computer-restarting",
        Waiting,
        true,
        "The computer is restarting.",
    ),
    code(
        "computer-recreating",
        Waiting,
        true,
        "The computer is being rebuilt.",
    ),
    code(
        "turn-running",
        Waiting,
        true,
        "Waiting for the current turn to end.",
    ),
    code(
        "earlier-message",
        Waiting,
        true,
        "Waiting for an earlier message.",
    ),
    code("paused-by-person", Person, false, "The queue is paused."),
    code(
        "being-edited",
        Person,
        false,
        "The message is being edited.",
    ),
    code(
        "moving-to-another-computer",
        Waiting,
        true,
        "The chat is moving to another computer.",
    ),
    code(
        "computer-needs-attention",
        Computer,
        false,
        "The computer could not start and needs attention.",
    ),
    code(
        "plan-or-credits-needed",
        Plan,
        false,
        "A plan or more credits are needed to run this.",
    ),
    code(
        "sender-access-changed",
        Person,
        false,
        "Your access to this workspace changed.",
    ),
    // Why a message was refused.
    code(
        "invalid",
        Bug,
        false,
        "The message could not be read by the server.",
    ),
    code(
        "not-allowed",
        Person,
        false,
        "You are not allowed to send to this chat.",
    ),
    code(
        "conversation-unavailable",
        Person,
        false,
        "This chat is no longer available.",
    ),
    code(
        "model-not-offered",
        Person,
        false,
        "The chosen model is not available on this computer.",
    ),
    code(
        "agent-not-connected",
        Person,
        false,
        "The agent is not connected. Connect it and send again.",
    ),
    code(
        "file-missing",
        Person,
        false,
        "An attached file is no longer available. Attach it again.",
    ),
    code(
        "message-changed",
        Person,
        false,
        "The message changed elsewhere. Check it and try again.",
    ),
    // Why a turn ended early.
    code(
        "runtime-process-lost",
        Computer,
        true,
        "The computer stopped while working on this.",
    ),
    code(
        "runtime-execution-replaced",
        Computer,
        true,
        "The computer restarted while working on this.",
    ),
    code(
        "runtime_lost",
        Computer,
        true,
        "The computer was lost while working on this.",
    ),
    code("stalled", Computer, true, "The agent stopped responding."),
    code(
        "stopped",
        Person,
        true,
        "Stop was pressed before the agent read it.",
    ),
    code(
        "harness_crash",
        Computer,
        true,
        "The agent stopped unexpectedly.",
    ),
    code(
        "launch_asset_released",
        Person,
        false,
        "The files of this message are no longer stored. Send it again with its files.",
    ),
    code(
        "cloud_computer_recreate_required",
        Person,
        false,
        "This computer is too old to bring back. Create a new computer to continue.",
    ),
    // What the app itself can say.
    code(
        "upload-failed",
        Transient,
        true,
        "A file could not be uploaded.",
    ),
    code(
        "upload-expired",
        Transient,
        true,
        "The upload took too long and has to start again.",
    ),
    code(
        "no-answer",
        Transient,
        true,
        "The server has not answered yet. Still sending.",
    ),
    code(
        "signed-out",
        Person,
        false,
        "You are signed out. Sign in to send this.",
    ),
    SETTINGS_KEPT,
];

/// Whether `code` is shaped like a code at all. Anything else (a sentence,
/// an error's text) must not be stored or shown as one.
pub fn valid(code: &str) -> bool {
    (1..=64).contains(&code.len())
        && code.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
        })
}

pub fn lookup(code: &str) -> Option<&'static Code> {
    CODES.iter().find(|listed| listed.code == code)
}

/// What a person reads: the sentence, then the code and the reference. An
/// unlisted code is shown as itself.
pub fn user_text(code: &str, message_id: &str) -> String {
    let reference = ref_of(message_id);
    match lookup(code) {
        Some(listed) => format!("{} ({code}) Reference: {reference}", listed.text),
        None if valid(code) => format!("This did not work ({code}) Reference: {reference}"),
        None => format!("This did not work. Reference: {reference}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn codes_are_unique_and_well_formed() {
        let seen: BTreeSet<_> = CODES.iter().map(|listed| listed.code).collect();
        assert_eq!(seen.len(), CODES.len());
        for listed in CODES {
            assert!(valid(listed.code), "{}", listed.code);
            assert!(listed.text.ends_with('.') && !listed.text.contains(listed.code));
            // Something that goes on by itself is never a dead end.
            assert!(
                listed.class != Waiting || listed.retryable,
                "{}",
                listed.code
            );
        }
    }

    /// Web and phones read this file; it must be the table, and a shipped
    /// code must still be in it.
    #[test]
    fn the_fixture_is_the_table() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../fixtures/codes.json")).unwrap();
        assert_eq!(
            fixture,
            serde_json::to_value(CODES).unwrap(),
            "regenerate fixtures/codes.json"
        );
    }

    #[test]
    fn text_always_ends_with_code_and_reference() {
        let reference = ref_of("m-1");
        assert_eq!(
            user_text("file-missing", "m-1"),
            format!(
                "An attached file is no longer available. Attach it again. (file-missing) Reference: {reference}"
            )
        );
        // A server code nobody worded keeps its code.
        assert_eq!(
            user_text("cloud_task_command_not_found", "m-1"),
            format!("This did not work (cloud_task_command_not_found) Reference: {reference}")
        );
        // Text that is not a code is never echoed.
        let shown = user_text("connection refused: http://10.0.0.1/?token=abc", "m-1");
        assert_eq!(shown, format!("This did not work. Reference: {reference}"));
    }

    #[test]
    fn shape() {
        for good in [
            "a",
            "cloud_task_command_not_found",
            "plan-or-credits-needed",
            "http-503",
        ] {
            assert!(valid(good));
        }
        for bad in [
            "",
            "Has Space",
            "UPPER",
            "semi;colon",
            "a/b",
            &"x".repeat(65),
        ] {
            assert!(!valid(bad), "{bad}");
        }
    }
}
