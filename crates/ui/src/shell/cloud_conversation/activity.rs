//! Presentation follows durable preparation facts, never elapsed guesses.
use crate::turn_activity::cloud::{NEEDS_INPUT, Report, queued};
use serde_json::Value;
use zuse_protocol::messages::{MessageRecord, MessageState, origin};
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
    // A question is its own card, as in any chat: no second line repeats
    // that the agent waits on it.
    computer
        .filter(|stage| !stage.busy)
        .map(|stage| stage.label.clone())
        .or(agent
            .filter(|report| !report.busy && report.label != NEEDS_INPUT)
            .map(|report| report.label.clone()))
        .map(|label| (label, false))
}
/// The message the conversation's computer was started with: the record
/// the server says a launch sent.
pub(super) fn launch_message(records: &[MessageRecord]) -> Option<&MessageRecord> {
    let launch = |record: &&MessageRecord| record.origin.as_deref() == Some(origin::LAUNCH);
    records.iter().find(launch)
}
/// Whether the server still has `record` to give to its computer.
pub(super) fn not_delivered(record: &MessageRecord) -> bool {
    matches!(record.state, MessageState::Accepted | MessageState::Held)
}
/// The first message, until the transcript holds a user message of its own.
/// The conversation shows it as that first message meanwhile, so the chat
/// never goes blank: from its record while that is not over, before any
/// record from the prompt the chat was started with. One this device sent
/// (`shown` has its id) shows already, and one that waits in the queue is
/// listed there.
pub(super) fn pending_initial_prompt(
    first: Option<&str>,
    records: &[MessageRecord],
    messages: &[zuse_model::SessionMessageEntry],
    shown: &[zuse_model::SessionMessageEntry],
) -> Option<String> {
    let user =
        |entry: &zuse_model::SessionMessageEntry| entry.role == zuse_model::MessageRole::User;
    if messages.iter().any(user) {
        return None;
    }
    let Some(record) = launch_message(records) else {
        return first.map(str::to_owned);
    };
    let going = not_delivered(record)
        || matches!(
            record.state,
            MessageState::Delivered | MessageState::Started
        );
    (going
        && !queued(record)
        && !record.input.text.is_empty()
        && !shown.iter().any(|echo| echo.id == record.message_id))
    .then(|| record.input.text.clone())
}

#[cfg(test)]
mod status_line_tests {
    use super::*;
    use serde_json::json;

    fn record(id: &str, state: MessageState, at: i64) -> MessageRecord {
        serde_json::from_value(json!({
            "messageId": id, "sessionId": "session", "state": state, "attempt": 1,
            "revision": at, "acceptedAt": at, "input": {"text": format!("text of {id}")},
        }))
        .expect("a record")
    }
    /// A record sent by `origin`.
    fn from(origin: &str, id: &str, state: MessageState, at: i64) -> MessageRecord {
        MessageRecord {
            origin: Some(origin.into()),
            ..record(id, state, at)
        }
    }
    fn entry(id: &str, role: &str) -> zuse_model::SessionMessageEntry {
        serde_json::from_value(json!({"id":id,"role":role,"parts":[],"createdAt":1,"deviceId":"d"}))
            .expect("an entry")
    }

    /// The first message shows before the transcript has it: from the prompt
    /// the chat was started with, then from its record, in every state it
    /// has before it is over. Never twice, never an old chat's finished one.
    #[test]
    fn the_first_message_shows_from_its_record_until_the_transcript_has_it() {
        let prompt = |records: &[MessageRecord]| {
            pending_initial_prompt(Some("typed at launch"), records, &[], &[])
        };
        assert_eq!(prompt(&[]).as_deref(), Some("typed at launch"));
        for state in [
            MessageState::Accepted,
            MessageState::Held,
            MessageState::Delivered,
            MessageState::Started,
        ] {
            // The launch is the record that says so: here an automation's
            // message was accepted before it.
            let records = [
                from(origin::AUTOMATION, "earlier", state, 1),
                from(origin::LAUNCH, "launch", state, 3),
                from(origin::APP, "later", state, 5),
            ];
            assert_eq!(
                prompt(&records).as_deref(),
                Some("text of launch"),
                "{state:?}"
            );
            assert_eq!(
                pending_initial_prompt(None, &records, &[], &[]).as_deref(),
                Some("text of launch"),
                "another device opened the chat"
            );
            // The transcript has a user message: it is the first message.
            let has = [entry("runtime-id", "user")];
            assert_eq!(pending_initial_prompt(None, &records, &has, &[]), None);
            // This device sent it and shows it under its own id.
            let echoed = [entry("launch", "user")];
            assert_eq!(pending_initial_prompt(None, &records, &[], &echoed), None);
        }
        for over in [
            MessageState::Finished,
            MessageState::Failed,
            MessageState::Cancelled,
            MessageState::Interrupted,
        ] {
            let old = [from(origin::LAUNCH, "old", over, 1)];
            assert_eq!(prompt(&old), None, "{over:?}");
        }
        // The server placed it in the queue: the queue lists it.
        let mut waits = from(origin::LAUNCH, "launch", MessageState::Held, 1);
        waits.position = Some(1);
        waits.intent = zuse_protocol::messages::Intent::Queue;
        assert_eq!(prompt(&[waits.clone()]), None);
        // Placed to run and waiting for its computer: it shows.
        waits.intent = zuse_protocol::messages::Intent::Run;
        assert_eq!(prompt(&[waits]).as_deref(), Some("text of launch"));
        // No record says it is the launch: nothing is taken for it, whatever
        // was accepted first, and a word this app does not know is no launch.
        let others = [
            record("oldest", MessageState::Accepted, 1),
            from(origin::APP, "typed", MessageState::Accepted, 2),
            from("a-new-origin", "new", MessageState::Accepted, 3),
        ];
        assert!(launch_message(&others).is_none());
        assert_eq!(pending_initial_prompt(None, &others, &[], &[]), None);
        assert_eq!(prompt(&others).as_deref(), Some("typed at launch"));
    }

    /// The computer's stage reads as the chat's first start only while the
    /// server still has the first message to give it.
    #[test]
    fn the_first_message_is_the_launch_record_and_waits_until_delivered() {
        let records = [
            from(origin::APP, "typed", MessageState::Accepted, 1),
            from(origin::LAUNCH, "launch", MessageState::Held, 2),
        ];
        let first = launch_message(&records).expect("a first message");
        assert_eq!(first.message_id, "launch");
        assert!(not_delivered(first));
        for state in [
            MessageState::Delivered,
            MessageState::Started,
            MessageState::Finished,
            MessageState::Failed,
        ] {
            assert!(!not_delivered(&record("launch", state, 1)), "{state:?}");
        }
        assert!(launch_message(&[]).is_none());
    }

    /// A question shows only as its card, like a chat on this computer; an
    /// agent issue still reaches the status line.
    #[test]
    fn a_waiting_question_adds_no_status_line() {
        let waiting = Report {
            label: NEEDS_INPUT.into(),
            busy: false,
            since: None,
        };
        assert_eq!(status_line(None, Some(&waiting)), None);
        let issue = Report {
            label: "Agent access expired".into(),
            busy: false,
            since: None,
        };
        assert_eq!(
            status_line(None, Some(&issue)),
            Some(("Agent access expired".into(), false))
        );
    }
}
