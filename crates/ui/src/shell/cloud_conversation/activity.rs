//! Presentation follows durable preparation facts, never elapsed guesses.
use crate::turn_activity::cloud::{REVIEW_FIRST, Report};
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
    // review prompt is the action.
    computer
        .filter(|stage| !stage.busy)
        .map(|stage| stage.label.clone())
        .or(agent
            .filter(|report| !report.busy && report.label != REVIEW_FIRST)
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
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn status_line_hides_routine_startup_phases_and_keeps_issues() {
        let line = |row: Value| status_line(preparation(&row, false).as_ref(), None);
        for routine in [
            json!({"state":"provisioning"}),
            json!({"state":"provisioning","startupPhase":"syncing-repository",
                "preparation":{"repository":{"state":"running"}}}),
            json!({"state":"provisioning","preparation":{
                "repository":{"state":"completed"},"environment":{"state":"running"}}}),
            json!({"state":"provisioning","preparation":{
                "repository":{"state":"completed"},"credentials":{"state":"running"}}}),
            json!({"state":"ready","connectionState":"reconnecting"}),
        ] {
            assert_eq!(line(routine.clone()), None, "{routine}");
        }
        for issue in [
            json!({"state":"failed"}),
            json!({"state":"provisioning","preparation":{"repository":{"state":"failed"}}}),
            json!({"state":"provisioning","statusCode":"credential_preparation_failed"}),
            json!({"state":"ready","connectionState":"blocked"}),
        ] {
            let (text, busy) = line(issue.clone()).expect("issues stay visible");
            assert!(!text.is_empty() && !busy, "{issue}");
        }
        // A finished message that needs checking still shows; a busy agent
        // turn belongs to the working line instead.
        let agent = |busy| Report {
            label: "Needs checking".into(),
            busy,
        };
        assert_eq!(
            status_line(None, Some(&agent(false))),
            Some(("Needs checking".into(), false))
        );
        assert_eq!(status_line(None, Some(&agent(true))), None);
        // Messages held for review: the composer's review prompt is the
        // action, not the status line.
        let held = Report {
            label: REVIEW_FIRST.into(),
            busy: false,
        };
        assert!(status_line(None, Some(&held)).is_none());
    }
    #[test]
    fn launch_prompt_shows_until_the_transcript_owns_a_user_message() {
        assert_eq!(
            pending_initial_prompt(Some("First prompt"), &json!([]), &[]).as_deref(),
            Some("First prompt")
        );
        let rows =
            json!([{"commandId":"launch:task", "text":"Saved prompt", "executionState":"queued"}]);
        assert_eq!(
            pending_initial_prompt(None, &rows, &[]).as_deref(),
            Some("Saved prompt")
        );
        let messages = vec![
            serde_json::from_value::<zuse_model::SessionMessageEntry>(
                json!({"id":"message","role":"user","parts":[],"createdAt":0,"deviceId":"fixture"}),
            )
            .expect("valid user message"),
        ];
        assert!(pending_initial_prompt(Some("First prompt"), &rows, &messages).is_none());
        // A launch past its queue (running, waiting) still has no transcript
        // message of its own; the chat must not go blank meanwhile.
        let running =
            json!([{"commandId":"launch:task", "text":"Saved prompt", "executionState":"running"}]);
        assert_eq!(
            pending_initial_prompt(None, &running, &[]).as_deref(),
            Some("Saved prompt")
        );
        assert!(pending_initial_prompt(None, &json!([{"commandId":"follow-up", "text":"Next prompt", "executionState":"queued"}]), &[]).is_none());
    }
    #[test]
    fn preparation_uses_actual_stages() {
        assert_eq!(
            preparation(&json!({"state":"allocating"}), true)
                .unwrap()
                .label,
            "Starting computer"
        );
        assert_eq!(
            preparation(
                &json!({"preparation":{"repository":{"state":"running"}}}),
                true
            )
            .unwrap()
            .next,
            Some("Next: environment setup")
        );
        assert!(
            !preparation(
                &json!({"preparation":{"environment":{"state":"failed"}}}),
                true
            )
            .unwrap()
            .busy
        );
        assert!(preparation(&json!({"state":"paused"}), true).is_none());
    }
}
