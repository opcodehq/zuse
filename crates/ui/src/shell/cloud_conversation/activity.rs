//! Presentation follows durable preparation facts, never elapsed guesses.
use crate::turn_activity::cloud::{NEEDS_INPUT, REVIEW_FIRST, Report};
use serde_json::Value;
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Activity {
    pub label: String,
    pub next: Option<&'static str>,
    pub busy: bool,
}
pub(super) fn preparation(row: &Value, initial: bool) -> Option<Activity> {
    let progress = zuse_viewport::cloud_preparation_progress(row, initial);
    progress.visible.then(|| Activity {
        label: progress.title,
        next: Some(progress.next),
        busy: progress.busy,
    })
}
/// The composer's status line. Routine startup progress (starting the
/// computer, syncing the repository, preparing the environment or agent
/// access) never shows there: the environment summary card carries the
/// current phase and the transcript's working line stays neutral. Only what
/// the user must act on or know stays: a failed or blocked stage, a lost
/// connection, a credential, capacity or billing block, or an agent issue.
pub(super) fn status_line(
    computer: Option<&Activity>,
    agent: Option<&Report>,
) -> Option<(String, bool)> {
    // Messages held for review show under the messages; the composer's
    // review prompt is the action. A question is its own card, as in any
    // chat: no second line repeats that the agent waits on it.
    computer
        .filter(|stage| !stage.busy)
        .map(|stage| stage.label.clone())
        .or(agent
            .filter(|report| {
                !report.busy && report.label != REVIEW_FIRST && report.label != NEEDS_INPUT
            })
            .map(|report| report.label.clone()))
        .map(|label| (label, false))
}
/// The launch prompt, until the transcript holds a user message of its own.
/// The conversation shows it as that first message meanwhile, whatever the
/// launch command's state, so the chat never goes blank.
pub(super) fn pending_initial_prompt(
    first: Option<&str>,
    rows: &Value,
    messages: &[zuse_model::SessionMessageEntry],
) -> Option<String> {
    if messages
        .iter()
        .any(|entry| entry.role == zuse_model::MessageRole::User)
    {
        return None;
    }
    rows.as_array()
        .into_iter()
        .flatten()
        .find(|row| {
            row["commandId"]
                .as_str()
                .is_some_and(|id| id.starts_with("launch:"))
        })
        .and_then(|row| row["text"].as_str())
        .or(first)
        .map(str::to_owned)
}

#[cfg(test)]
mod status_line_tests {
    use super::*;

    /// A question shows only as its card, like a chat on this computer; an
    /// agent issue still reaches the status line.
    #[test]
    fn a_waiting_question_adds_no_status_line() {
        let waiting = Report {
            label: NEEDS_INPUT.into(),
            busy: false,
        };
        assert_eq!(status_line(None, Some(&waiting)), None);
        let issue = Report {
            label: "Agent access expired".into(),
            busy: false,
        };
        assert_eq!(
            status_line(None, Some(&issue)),
            Some(("Agent access expired".into(), false))
        );
    }
}
