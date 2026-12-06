//! The cloud adapter: a cloud chat's outbox, the server's command records
//! and the computer's live session, read as one [`TurnActivity`].
//! Presentation follows durable command facts, never elapsed guesses.
use gpui::SharedString;
use serde_json::Value;
use zuse_model::SessionMessageEntry;

use super::{Line, Local, Turn, TurnActivity};
use crate::state::Indicator;

/// The label of a turn waiting on the user.
pub(crate) const NEEDS_INPUT: &str = "Agent needs your input";
/// The label of messages held behind one whose outcome is unknown.
pub(crate) const REVIEW_FIRST: &str = "Waiting for you to review the previous message";
/// The label of a turn the agent is working on.
pub(crate) const WORKING: &str = "Agent working…";
/// The line while the computer starts under a message it hasn't answered.
const WAITING_FOR_COMPUTER: &str = "Waiting for computer…";

/// What one source says about the agent and the newest message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Report {
    pub label: String,
    pub busy: bool,
}

/// What a cloud chat's sources say right now.
pub(crate) struct Facts<'a> {
    /// The computer's live session (and any send the app state holds), read
    /// like a chat on an engine.
    pub local: Local,
    /// The outbox's stage for a message still on its way to the server.
    pub outbox: Option<&'a str>,
    /// That message waits for the connection and is retried on its own.
    pub waiting_for_connection: bool,
    /// The server never took the newest messages.
    pub not_sent: bool,
    /// A message its computer refused is back in the draft, whose tray says
    /// why.
    pub refused: bool,
    /// The server's command records for the chat.
    pub admissions: &'a Value,
    pub transcript: &'a [SessionMessageEntry],
}

/// The chat's turn activity. `computer_starting`: its computer is starting
/// and the latest message has no answer yet. It only shapes the line.
pub(crate) fn activity(facts: &Facts, computer_starting: bool) -> TurnActivity {
    let local = facts.local.activity();
    if facts.not_sent {
        // No turn starts for messages the server never took, whatever an
        // older read of its records still says. Only the live session can
        // still say its agent works.
        return TurnActivity {
            line: Line::NotSent,
            turn: local.turn,
        };
    }
    let command = command(facts.admissions, facts.transcript);
    let turn = if local.turn == Turn::Running || command.as_ref().is_some_and(|c| c.busy) {
        Turn::Running
    } else if local.turn == Turn::AwaitingInput
        || command.as_ref().is_some_and(|c| c.label == NEEDS_INPUT)
    {
        Turn::AwaitingInput
    } else if facts.outbox.is_some() {
        Turn::Sending
    } else {
        Turn::Idle
    };
    let line = match local.line {
        _ if facts.refused => Line::Refused,
        Line::NotDelivered => Line::NotDelivered,
        // The live session's own turn: its word and timer.
        line if facts.local.indicator == Indicator::Working => line,
        line => {
            let agent = strongest([outbox(facts), command, session(facts.local.indicator)]);
            stage(facts, agent.as_ref(), computer_starting)
                .map(Line::Stage)
                .unwrap_or(line)
        }
    };
    TurnActivity { line, turn }
}

/// What the agent's side reports for the newest message: a send in flight
/// first, then whichever record knows the turn runs (the server's command
/// row can trail the live session, and the other way round), else the
/// first that says anything. The composer's status line shows it when it
/// is not busy: a refused message's record never is one, its draft's tray
/// says why.
pub(crate) fn agent(facts: &Facts) -> Option<Report> {
    let report = if facts.not_sent {
        session(facts.local.indicator)
    } else {
        strongest([
            outbox(facts),
            command(facts.admissions, facts.transcript),
            session(facts.local.indicator),
        ])
    };
    report.filter(|report| !facts.refused || report.busy)
}

fn strongest(reports: [Option<Report>; 3]) -> Option<Report> {
    let busy = reports.iter().flatten().find(|report| report.busy).cloned();
    busy.or_else(|| reports.into_iter().flatten().next())
}

fn outbox(facts: &Facts) -> Option<Report> {
    facts.outbox.map(|label| Report {
        label: label.into(),
        busy: true,
    })
}

fn session(indicator: Indicator) -> Option<Report> {
    match indicator {
        Indicator::Working => Some(Report {
            label: WORKING.into(),
            busy: true,
        }),
        Indicator::AwaitingInput => Some(Report {
            label: NEEDS_INPUT.into(),
            busy: false,
        }),
        _ => None,
    }
}

/// The stage the line shows when the live session isn't working.
fn stage(facts: &Facts, agent: Option<&Report>, computer_starting: bool) -> Option<SharedString> {
    // A message still on its way says so first: what the computer was last
    // read doing is not news about it. Nothing runs before a held message is
    // reviewed, however the computer is doing.
    let held = agent.is_some_and(|agent| agent.label == REVIEW_FIRST);
    if computer_starting && !facts.waiting_for_connection && !held {
        return Some(WAITING_FOR_COMPUTER.into());
    }
    agent
        .filter(|agent| agent.busy || agent.label == REVIEW_FIRST)
        .map(|agent| agent.label.clone().into())
}

pub(crate) fn command(
    rows: &Value,
    messages: &[zuse_model::SessionMessageEntry],
) -> Option<Report> {
    let rows = rows.as_array()?;
    // A held queue is not inference. These are execution records, not queue items.
    // A message with an unknown outcome is not progress either: the composer
    // shows it with Retry and Discard instead.
    // A turn the transcript shows finished is over, whatever an older read
    // of its command row still says (a missed end event, an app restart).
    let eligible = |row: &&Value| {
        row["messageId"].as_str().is_some_and(|id| {
            !id.is_empty()
                && !turn_ended(messages, id, row["text"].as_str())
                && (matches!(
                    row["executionState"].as_str(),
                    Some("running" | "waiting-input")
                ) || !zuse_viewport::cloud_response_started(messages, id))
        }) && row["text"].is_string()
    };
    let active = |row: &&Value| {
        matches!(
            row["executionState"].as_str(),
            Some("starting" | "running" | "waiting-input")
        )
    };
    let Some(row) = rows
        .iter()
        .filter(eligible)
        .filter(active)
        .max_by_key(|row| row["createdAt"].as_i64().unwrap_or_default())
        .or_else(|| {
            rows.iter()
                .filter(eligible)
                .filter(|row| {
                    matches!(
                        row["executionState"].as_str(),
                        Some("admitted" | "accepted" | "queued")
                    )
                })
                .max_by_key(|row| row["createdAt"].as_i64().unwrap_or_default())
        })
    else {
        return refused(rows, messages);
    };
    // A message whose outcome is unknown holds every later one until it is
    // reviewed: say so instead of a turn that never comes.
    let held = matches!(
        row["executionState"].as_str(),
        Some("admitted" | "accepted" | "queued")
    ) && rows.iter().any(|unknown| {
        unknown["executionState"] == "outcome-unknown"
            && unknown["unknownReviewed"] != true
            && unknown["createdAt"].as_i64().unwrap_or_default()
                <= row["createdAt"].as_i64().unwrap_or_default()
    });
    if held {
        return Some(Report {
            label: REVIEW_FIRST.into(),
            busy: false,
        });
    }
    let (label, busy) = match row["executionState"].as_str()? {
        "starting" => ("Starting agent turn…", true),
        "running" => (WORKING, true),
        "waiting-input" => (NEEDS_INPUT, false),
        _ => ("Waiting for agent…", true),
    };
    Some(Report {
        label: label.into(),
        busy,
    })
}
/// Whether the agent's turn for `message` has ended in the transcript: an
/// assistant message after it is complete or aborted. A message the computer
/// recorded under its own id is found by its text, as the latest such user
/// message.
pub(crate) fn turn_ended(
    messages: &[zuse_model::SessionMessageEntry],
    message: &str,
    text: Option<&str>,
) -> bool {
    use zuse_model::{MessagePart, MessageRole, MessageStatus};
    let text_of = |entry: &zuse_model::SessionMessageEntry| {
        entry
            .parts
            .iter()
            .filter_map(|part| match part {
                MessagePart::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<String>()
    };
    let start = messages
        .iter()
        .position(|entry| entry.id == message)
        .or_else(|| {
            let text = text?.trim();
            messages
                .iter()
                .rposition(|entry| entry.role == MessageRole::User && text_of(entry).trim() == text)
        });
    let Some(start) = start else {
        return false;
    };
    // One turn can hold several assistant entries: the engine finishes a
    // segment at a steer boundary, a new agent round or a self-continued
    // resume and streams the rest into the next one. Only the newest entry
    // says whether the turn is over; an earlier finished segment does not.
    messages[start + 1..]
        .iter()
        .rev()
        .find(|entry| entry.role == MessageRole::Assistant)
        .is_some_and(|entry| {
            matches!(
                entry.status,
                Some(MessageStatus::Complete | MessageStatus::Aborted)
            )
        })
}
/// The newest message failed for a known reason before it ran (the computer
/// refused it): say why until another message is sent. A refusal older than
/// the latest turn in the transcript is stale, whether or not that turn's
/// command row was among the rows read, and is never shown again.
fn refused(rows: &[Value], messages: &[zuse_model::SessionMessageEntry]) -> Option<Report> {
    let newest = rows
        .iter()
        .filter(|row| row["messageId"].as_str().is_some_and(|id| !id.is_empty()))
        .max_by_key(|row| row["createdAt"].as_i64().unwrap_or_default())?;
    if newest["executionState"] != "failed" {
        return None;
    }
    let refused_at = newest["createdAt"].as_i64().unwrap_or_default();
    if messages
        .iter()
        .any(|entry| entry.created_at > refused_at || newest["messageId"] == entry.id.as_str())
    {
        return None;
    }
    let label = zuse_engine::cloud::task_commands::refusal_message(newest["errorCode"].as_str()?)?;
    Some(Report {
        label: label.into(),
        busy: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use zuse_model::{MessagePart, MessageRole, MessageStatus};

    fn message(
        id: &str,
        role: MessageRole,
        text: &str,
        status: Option<MessageStatus>,
    ) -> SessionMessageEntry {
        SessionMessageEntry {
            id: id.into(),
            role,
            parts: vec![MessagePart::Text {
                id: format!("text:{id}"),
                text: text.into(),
            }],
            created_at: 1,
            device_id: String::new(),
            status,
            continuation_of: None,
            duration_ms: None,
        }
    }

    fn facts<'a>(admissions: &'a Value, transcript: &'a [SessionMessageEntry]) -> Facts<'a> {
        Facts {
            local: Local::default(),
            outbox: None,
            waiting_for_connection: false,
            not_sent: false,
            refused: false,
            admissions,
            transcript,
        }
    }

    /// The owner's "you are stuck?" report (#415): a message the server never
    /// took reads as waiting for the connection, then as not sent, and once
    /// the renewed credential's lost turn comes back unknown, the message
    /// behind it waits for review. Never "Starting agent turn…" from an older
    /// read of a command row, and never running.
    #[test]
    fn an_unadmitted_send_through_a_credential_renewal_never_reads_working() {
        let stale = json!([{"commandId":"earlier","messageId":"earlier-message",
            "text":"what was the issue?","executionState":"starting","createdAt":1}]);
        let mut chat = facts(&stale, &[]);
        chat.outbox = Some("Waiting for connection");
        chat.waiting_for_connection = true;
        assert_eq!(
            activity(&chat, true).line,
            Line::Stage("Waiting for connection".into()),
            "the message on its way, not the computer or the stale row"
        );
        chat.not_sent = true;
        assert_eq!(
            activity(&chat, true),
            TurnActivity {
                line: Line::NotSent,
                turn: Turn::Idle,
            }
        );
        assert_eq!(agent(&chat), None, "no status line claims a turn either");
        let renewed = json!([
            {"commandId":"earlier","executionState":"outcome-unknown","unknownReviewed":false,
                "messageId":"earlier-message","text":"what was the issue?","createdAt":1},
            {"commandId":"next","executionState":"queued","messageId":"next-message",
                "text":"you are stuck?","createdAt":2}]);
        let held = facts(&renewed, &[]);
        assert_eq!(
            activity(&held, true),
            TurnActivity {
                line: Line::Stage(REVIEW_FIRST.into()),
                turn: Turn::Idle,
            },
            "held for review, whatever the computer is doing"
        );
    }

    /// #587: a message its computer refused is back in the draft. The line
    /// under the chat points there and the status line keeps quiet; an agent
    /// still working keeps its Stop, and a message the server never took
    /// says so first.
    #[test]
    fn a_refused_message_points_at_the_draft_without_ending_a_turn() {
        let refused = json!([{"commandId":"refused","messageId":"refused-message",
            "text":"twenty files","executionState":"failed",
            "errorCode":"cloud_task_upload_limit","createdAt":1}]);
        let mut chat = facts(&refused, &[]);
        assert!(agent(&chat).is_some_and(|report| !report.busy));
        chat.refused = true;
        assert_eq!(activity(&chat, false).line, Line::Refused);
        assert_eq!(agent(&chat), None);
        let running = json!([{"commandId":"launch:task","messageId":"admitted",
            "text":"compare features","executionState":"running","createdAt":1}]);
        let mut busy = facts(&running, &[]);
        busy.refused = true;
        assert_eq!(
            activity(&busy, false),
            TurnActivity {
                line: Line::Refused,
                turn: Turn::Running,
            }
        );
        assert!(agent(&busy).is_some_and(|report| report.busy));
        busy.not_sent = true;
        assert_eq!(activity(&busy, false).line, Line::NotSent);
    }

    /// 90558712: a turn split across reply segments keeps running until its
    /// newest segment ends, from the server's record alone; with the live
    /// session attached and working, its own word and timer take the line.
    #[test]
    fn a_turn_runs_until_its_newest_reply_segment_ends() {
        let rows = json!([{"commandId":"launch:task","messageId":"admitted",
            "text":"compare features","executionState":"running","createdAt":1}]);
        let mut transcript = vec![
            message("runtime-user", MessageRole::User, "compare features", None),
            message(
                "segment-1",
                MessageRole::Assistant,
                "I'll inspect the app first.",
                Some(MessageStatus::Complete),
            ),
            message(
                "segment-2",
                MessageRole::Assistant,
                "Running the build now.",
                Some(MessageStatus::Streaming),
            ),
        ];
        assert_eq!(
            activity(&facts(&rows, &transcript), false),
            TurnActivity {
                line: Line::Stage(WORKING.into()),
                turn: Turn::Running,
            }
        );
        let started = chrono::Utc::now();
        let mut live = facts(&rows, &transcript);
        live.local.indicator = Indicator::Working;
        live.local.turn_started = Some(started);
        assert_eq!(
            activity(&live, false).line,
            Line::Working {
                since: Some(started),
                notice: None,
            }
        );
        transcript[2].status = Some(MessageStatus::Complete);
        assert_eq!(
            activity(&facts(&rows, &transcript), false),
            TurnActivity::default()
        );
    }

    /// A message on its way spins the sidebar row without offering Stop; the
    /// computer starting under it shows instead, until the agent answered.
    #[test]
    fn a_send_in_flight_spins_the_row_and_yields_the_line_to_a_starting_computer() {
        let mut chat = facts(&Value::Null, &[]);
        chat.outbox = Some("Sending message…");
        let sending = activity(&chat, false);
        assert_eq!(
            sending,
            TurnActivity {
                line: Line::Stage("Sending message…".into()),
                turn: Turn::Sending,
            }
        );
        assert!(!sending.running());
        assert_eq!(
            sending.indicator(),
            Some(zuse_protocol::ChatIndicator::Working)
        );
        assert_eq!(
            activity(&chat, true).line,
            Line::Stage(WAITING_FOR_COMPUTER.into())
        );
    }

    /// An agent waiting on the user, by the server's record or the live
    /// session, holds the turn like a local chat's: the composer queues.
    #[test]
    fn a_turn_waiting_on_the_user_holds_the_composer_by_either_record() {
        let rows = json!([{"commandId":"c","messageId":"ask","text":"which one?",
            "executionState":"waiting-input","createdAt":1}]);
        let by_record = activity(&facts(&rows, &[]), false);
        assert_eq!(
            by_record,
            TurnActivity {
                line: Line::None,
                turn: Turn::AwaitingInput,
            }
        );
        assert!(by_record.running());
        let mut by_session = facts(&Value::Null, &[]);
        by_session.local.indicator = Indicator::AwaitingInput;
        assert_eq!(activity(&by_session, false), by_record);
        assert_eq!(
            agent(&by_session).map(|report| report.label),
            Some(NEEDS_INPUT.into())
        );
    }

    #[test]
    fn command_activity_follows_execution_states() {
        for terminal in [
            "completed",
            "failed",
            "cancelled",
            "rejected",
            "outcome-unknown",
        ] {
            assert!(
                command(&json!([{"executionState":terminal,"messageId":"message","text":"test"}]))
                    .is_none()
            );
        }
        assert_eq!(
            command(&json!([{"executionState":"queued","messageId":"message","text":"test"}]))
                .unwrap()
                .label,
            "Waiting for agent…"
        );
        assert_eq!(
            command(&json!([{"executionState":"running","messageId":"message","text":"test"}]))
                .unwrap()
                .label,
            "Agent working…"
        );
        assert!(
            command(&json!([{"executionState":"running","messageId":null}])).is_none(),
            "control rows are not inference"
        );
        assert_eq!(command(&json!([{"executionState":"queued","messageId":"q","text":"queued","createdAt":2},{"executionState":"running","messageId":"r","text":"run","createdAt":1}])).unwrap().label,"Agent working…");
    }
    fn command(rows: &Value) -> Option<Report> {
        super::command(rows, &[])
    }
    /// A completed turn shows no working line, also when its command row
    /// still reads running (the end event was missed, or the app restarted
    /// and refreshed history).
    #[test]
    fn a_finished_turn_shows_no_working_line_even_with_a_stale_running_row() {
        let entry = |id: &str, role, text: &str, status| zuse_model::SessionMessageEntry {
            id: id.into(),
            role,
            parts: vec![zuse_model::MessagePart::Text {
                id: format!("text:{id}"),
                text: text.into(),
            }],
            created_at: 1,
            device_id: String::new(),
            status,
            continuation_of: None,
            duration_ms: None,
        };
        let rows = json!([{"commandId":"c1","messageId":"ask","text":"do you have access?",
            "executionState":"running","createdAt":1}]);
        let mut messages = vec![
            entry(
                "ask",
                zuse_model::MessageRole::User,
                "do you have access?",
                None,
            ),
            entry(
                "reply",
                zuse_model::MessageRole::Assistant,
                "I'll check",
                Some(zuse_model::MessageStatus::Streaming),
            ),
        ];
        assert_eq!(
            super::command(&rows, &messages).unwrap().label,
            "Agent working…",
            "a streaming turn is still working"
        );
        messages[1].status = Some(zuse_model::MessageStatus::Complete);
        assert!(
            super::command(&rows, &messages).is_none(),
            "completed turn: no working line"
        );
        // The same, with the message recorded under the computer's own id.
        messages[0].id = "runtime-id".into();
        assert!(super::command(&rows, &messages).is_none());
    }
    /// A long turn the runtime splits into several assistant entries (text,
    /// a finished segment, then a command still running in the next one)
    /// keeps working until its newest entry finishes.
    #[test]
    fn an_earlier_finished_segment_does_not_end_a_running_turn() {
        use zuse_model::{MessagePart, MessageRole, MessageStatus, SessionMessageEntry};
        let entry = |id: &str, role, parts: Vec<MessagePart>, status| SessionMessageEntry {
            id: id.into(),
            role,
            parts,
            created_at: 1,
            device_id: String::new(),
            status,
            continuation_of: None,
            duration_ms: None,
        };
        let text = |id: &str, text: &str| MessagePart::Text {
            id: format!("text:{id}"),
            text: text.into(),
        };
        let rows = json!([{"commandId":"launch:task","messageId":"admitted","text":"compare features",
            "executionState":"running","createdAt":1}]);
        let mut messages = vec![
            entry(
                "runtime-user",
                MessageRole::User,
                vec![text("u", "compare features")],
                None,
            ),
            entry(
                "segment-1",
                MessageRole::Assistant,
                vec![text("a", "I'll inspect the app first.")],
                Some(MessageStatus::Complete),
            ),
            entry(
                "segment-2",
                MessageRole::Assistant,
                vec![text("b", "Running the build now.")],
                Some(MessageStatus::Streaming),
            ),
        ];
        assert!(!turn_ended(&messages, "admitted", Some("compare features")));
        assert_eq!(
            super::command(&rows, &messages).map(|activity| (activity.label, activity.busy)),
            Some(("Agent working…".into(), true)),
            "the turn's newest entry still streams"
        );
        messages[2].status = Some(MessageStatus::Complete);
        assert!(turn_ended(&messages, "admitted", Some("compare features")));
        assert!(super::command(&rows, &messages).is_none());
    }
    #[test]
    fn messages_held_behind_an_unreviewed_unknown_say_review_it() {
        let unknown = json!({"commandId":"lost","executionState":"outcome-unknown",
            "unknownReviewed":false,"messageId":"m1","text":"what was the issue?","createdAt":1});
        let queued = json!({"commandId":"next","executionState":"queued",
            "messageId":"m2","text":"what?","createdAt":2});
        let held = command(&json!([unknown, queued])).unwrap();
        assert_eq!(
            (held.label.as_str(), held.busy),
            (REVIEW_FIRST, false),
            "not a turn starting, and not running"
        );
        // Reviewed: the queued message is simply waiting for the agent again.
        let mut reviewed = unknown.clone();
        reviewed["unknownReviewed"] = json!(true);
        assert_eq!(
            command(&json!([reviewed, queued])).unwrap().label,
            "Waiting for agent…"
        );
    }
    #[test]
    fn a_refused_newest_message_says_why_until_another_is_sent() {
        let refused = json!({"executionState":"failed","errorCode":"cloud_command_upload_outside_uploads","messageId":"refused","text":"see file","createdAt":2});
        let shown = command(&json!([refused])).unwrap();
        assert!(shown.label.contains("Attach it again"));
        assert!(!shown.label.contains("didn't run"), "calm, not alarming");
        assert!(!shown.busy);
        // A failure with no known refusal reason (a turn that ran and failed)
        // is not described as a refusal.
        assert!(
            command(&json!([{"executionState":"failed","errorCode":"agent_turn_failed","messageId":"m","text":"t"}]))
                .is_none()
        );
        // A later message replaces the explanation, whether waiting or done.
        let later =
            json!({"executionState":"completed","messageId":"later","text":"again","createdAt":3});
        assert!(command(&json!([refused, later])).is_none());
        let waiting =
            json!({"executionState":"queued","messageId":"later","text":"again","createdAt":3});
        assert_eq!(
            command(&json!([refused, waiting])).unwrap().label,
            "Waiting for agent…"
        );
    }
    fn entry(id: &str, role: &str, created_at: i64) -> zuse_model::SessionMessageEntry {
        serde_json::from_value(json!({"id":id,"role":role,"parts":[{"kind":"text","id":format!("text:{id}"),"text":"done"}],
            "createdAt":created_at,"deviceId":"fixture"}))
        .expect("valid message")
    }
    #[test]
    fn a_refusal_older_than_the_latest_turn_in_the_transcript_is_not_shown() {
        let refused = json!([{"executionState":"failed","errorCode":"cloud_command_upload_missing","messageId":"refused","text":"see file","createdAt":2}]);
        // The transcript only holds turns from before the refusal: it shows.
        let before = vec![entry("old", "user", 1), entry("reply", "assistant", 1)];
        assert!(super::command(&refused, &before).is_some());
        // A later turn ran (its command row may not be among the rows read):
        // the refusal is stale and never shown again.
        let after = vec![entry("old", "user", 1), entry("later", "user", 3)];
        assert!(super::command(&refused, &after).is_none());
        let answered = vec![entry("old", "user", 1), entry("reply", "assistant", 5)];
        assert!(super::command(&refused, &answered).is_none());
        // The refused message itself reaching the transcript means it ran.
        let itself = vec![entry("refused", "user", 1)];
        assert!(super::command(&refused, &itself).is_none());
    }
}
