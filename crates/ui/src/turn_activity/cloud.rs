//! The cloud adapter: a cloud chat's outbox, the server's message records
//! and the computer's live session, read as one [`TurnActivity`].
//! Presentation follows what the records say, never elapsed guesses.
//!
//! ```text
//! record            the agent's side says
//! accepted          thinking, as in any chat
//! delivered         thinking
//! started           thinking, with the turn's timer
//! started, waiting  Agent needs your input
//! held, intent run  thinking while what it waits for clears by itself (its
//!                   computer wakes, updates, …); nothing when a person has
//!                   to act: its notice says why
//! intent queue      nothing: it waits in the queue
//! any ended state   nothing: one that ended badly has its own row
//! ```
//!
//! Where a message waits is the record's `intent`, the server's placement:
//! `queue` is a row of the queue, `run` is about to run and shows only as
//! the working line, however long its computer takes. The line never says
//! what the computer does: one that starts or sleeps is not a person's
//! concern, and one that can't start is a failure with its code.
use gpui::SharedString;
use zuse_message_trace::code::{Class, lookup};
use zuse_model::SessionMessageEntry;
use zuse_protocol::messages::{Intent, MessageRecord, MessageState, held};

use super::{Line, Local, Turn, TurnActivity};
use crate::state::Indicator;

/// Before the id of the stand-in for a launch prompt: no message of the
/// server's.
pub(crate) const LAUNCH_ECHO: &str = "launch-echo:";
/// The label of a turn waiting on the user.
pub(crate) const NEEDS_INPUT: &str = "Agent needs your input";
/// The label of a turn the agent is working on.
pub(crate) const WORKING: &str = "Agent working…";
/// The label of a message this device has not handed to the server yet.
pub(crate) const SENDING: &str = "Sending message…";

/// Whether `record` waits as a row of the queue: the server placed it there
/// and still takes Edit, Move, Send next and Remove for it.
pub(crate) fn queued(record: &MessageRecord) -> bool {
    record.intent == Intent::Queue && record.position.is_some()
}

/// Whether the held `reason` ends without anyone doing anything: the shared
/// code table classes it as waiting.
pub(crate) fn clears_by_itself(reason: &str) -> bool {
    lookup(reason).is_some_and(|listed| listed.class == Class::Waiting)
}

/// Whether a message held for `reason` needs a notice of its own: everything
/// but a wait that clears by itself and the two holds the queue shows. A
/// reason this app does not know is one.
pub(crate) fn held_needs_notice(reason: &str) -> bool {
    !clears_by_itself(reason) && !matches!(reason, held::BEING_EDITED | held::PAUSED_BY_PERSON)
}

/// What one source says about the agent and the newest message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Report {
    pub label: String,
    pub busy: bool,
    /// When the turn started (ms), once the server's record says so.
    pub since: Option<i64>,
}

/// The turn of `record`'s message ended without finishing.
pub(crate) fn ended_early(record: &MessageRecord) -> bool {
    use MessageState::{Cancelled, Failed, Interrupted};
    matches!(record.state, Cancelled | Failed | Interrupted)
}

/// Whether the message `id` waits for no turn anymore: its record says that
/// its turn ended early.
pub(crate) fn given_up(records: &[MessageRecord], id: &str) -> bool {
    let mut records = records.iter();
    records.any(|record| record.message_id == id && ended_early(record))
}

/// `local` while its computer is cut off: its live session is what the
/// computer said last, and stays "working" when a sleep ended the turn. The
/// server's record of the message says that the turn is over. A turn that
/// `Finished` can go on by itself in the background, so that one is over
/// once the transcript shows its end.
pub(crate) fn cut_off(
    mut local: Local,
    records: &[MessageRecord],
    transcript: &[SessionMessageEntry],
) -> Local {
    let newest = records
        .iter()
        .filter(|record| !queued(record))
        .max_by_key(|record| record.accepted_at);
    let early = newest.is_some_and(ended_early);
    let finished = newest.is_some_and(|record| {
        record.state == MessageState::Finished
            && turn_ended(transcript, &record.message_id, Some(&record.input.text))
    });
    // A send of this device in flight is its own fact, not the session's.
    let running = matches!(
        local.indicator,
        Indicator::Working | Indicator::AwaitingInput
    );
    if (early || finished) && command(records, transcript).is_none() && local.send_started.is_none()
    {
        if running {
            local.indicator = Indicator::None;
        }
        local.turn_started = None;
        local.notice = None;
        if early {
            local.subagents = 0;
        }
    }
    local
}

/// What a cloud chat's sources say right now.
pub(crate) struct Facts<'a> {
    /// The computer's live session (and any send the app state holds), read
    /// like a chat on an engine.
    pub local: Local,
    /// The outbox's stage for a message still on its way to the server.
    pub outbox: Option<&'a str>,
    /// A message its computer refused is back in the draft, whose tray says
    /// why.
    pub refused: bool,
    /// The server's message records for the chat.
    pub records: &'a [MessageRecord],
    pub transcript: &'a [SessionMessageEntry],
}

/// The chat's turn activity. `computer_starting`: its computer is starting
/// and the latest message has no answer yet. It only shapes the line.
pub(crate) fn activity(facts: &Facts, computer_starting: bool) -> TurnActivity {
    let local = facts.local.activity();
    let command = command(facts.records, facts.transcript);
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
        Line::NotDelivered { reason } => Line::NotDelivered { reason },
        // The live session's own turn: its word and timer.
        line if facts.local.indicator == Indicator::Working => line,
        line => {
            let agent = strongest([outbox(facts), command, session(facts.local.indicator)]);
            thinking(agent.as_ref(), computer_starting).unwrap_or(line)
        }
    };
    TurnActivity { line, turn }
}

/// What the agent's side reports for the newest message: a send in flight
/// first, then whichever record knows the turn runs (the server's record
/// can trail the live session, and the other way round), else the first
/// that says anything.
pub(crate) fn agent(facts: &Facts) -> Option<Report> {
    let report = strongest([
        outbox(facts),
        command(facts.records, facts.transcript),
        session(facts.local.indicator),
    ]);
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
        since: None,
    })
}

fn session(indicator: Indicator) -> Option<Report> {
    match indicator {
        Indicator::Working => Some(Report {
            label: WORKING.into(),
            busy: true,
            since: None,
        }),
        Indicator::AwaitingInput => Some(Report {
            label: NEEDS_INPUT.into(),
            busy: false,
            since: None,
        }),
        _ => None,
    }
}

/// The line when the live session isn't working: the thinking line every
/// chat shows, from the moment the message is sent.
fn thinking(agent: Option<&Report>, computer_starting: bool) -> Option<Line> {
    let agent = agent.filter(|agent| agent.busy);
    match agent {
        Some(agent) if agent.label == SENDING => Some(Line::Stage(SharedString::from(SENDING))),
        None if !computer_starting => None,
        agent => Some(Line::Working {
            since: agent
                .and_then(|agent| agent.since)
                .and_then(chrono::DateTime::from_timestamp_millis),
            notice: None,
        }),
    }
}

/// The message whose turn runs or is about to, by the server's records: the
/// one the working line is about.
fn current<'a>(
    records: &'a [MessageRecord],
    messages: &[zuse_model::SessionMessageEntry],
) -> Option<&'a MessageRecord> {
    use MessageState::{Accepted, Delivered, Held, Started};
    newest(records, messages, &[Delivered, Started])
        .or_else(|| newest(records, messages, &[Accepted, Held]))
}

/// The message Stop is for: the one whose turn runs, before one that is only
/// on its way to it.
pub(crate) fn to_stop<'a>(
    records: &'a [MessageRecord],
    messages: &[zuse_model::SessionMessageEntry],
) -> Option<&'a MessageRecord> {
    newest(records, messages, &[MessageState::Started]).or_else(|| current(records, messages))
}

/// The newest message in one of `states` that has a turn or is about to.
fn newest<'a>(
    records: &'a [MessageRecord],
    messages: &[zuse_model::SessionMessageEntry],
    states: &[MessageState],
) -> Option<&'a MessageRecord> {
    use MessageState::{Held, Started};
    // A message placed in the queue is not inference. One placed to run is,
    // also while it is held for something that clears by itself; one a
    // person has to free shows its notice instead.
    // A turn the transcript shows finished is over, whatever an older read
    // of its record still says (a missed change, an app restart).
    let eligible = |record: &&MessageRecord| {
        let id = record.message_id.as_str();
        let reason = record.held_reason.as_deref();
        !queued(record)
            && (record.state != Held || reason.is_none_or(clears_by_itself))
            && !turn_ended(messages, id, Some(&record.input.text))
            && (record.state == Started || !zuse_viewport::cloud_response_started(messages, id))
    };
    records
        .iter()
        .filter(eligible)
        .filter(|record| states.contains(&record.state))
        .max_by_key(|record| record.accepted_at)
}

/// What the server's records say the agent does about the newest message.
pub(crate) fn command(
    records: &[MessageRecord],
    messages: &[zuse_model::SessionMessageEntry],
) -> Option<Report> {
    use MessageState::{Delivered, Started};
    let record = current(records, messages)?;
    let (label, busy) = match record.state {
        Delivered => ("Starting agent turn…", true),
        Started if record.waiting_for_person => (NEEDS_INPUT, false),
        Started => (WORKING, true),
        _ => ("Waiting for agent…", true),
    };
    Some(Report {
        label: label.into(),
        busy,
        since: record.started_at.filter(|_| record.state == Started),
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
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use zuse_model::{MessagePart, MessageRole, MessageStatus};

    const THINKING: Line = Line::Working {
        since: None,
        notice: None,
    };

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

    /// The server's record of message `id`, accepted at `at`.
    fn record(id: &str, text: &str, state: MessageState, at: i64) -> MessageRecord {
        serde_json::from_value(json!({
            "messageId": id, "sessionId": "session", "state": state, "attempt": 1,
            "revision": at, "acceptedAt": at, "input": {"text": text},
        }))
        .expect("a record")
    }
    fn waiting(id: &str, reason: &str, position: i64) -> MessageRecord {
        MessageRecord {
            held_reason: Some(reason.into()),
            position: Some(position),
            intent: Intent::Queue,
            ..record(id, id, MessageState::Held, position)
        }
    }

    fn facts<'a>(records: &'a [MessageRecord], transcript: &'a [SessionMessageEntry]) -> Facts<'a> {
        Facts {
            local: Local::default(),
            outbox: None,
            refused: false,
            records,
            transcript,
        }
    }
    fn said(records: &[MessageRecord]) -> Option<(String, bool)> {
        command(records, &[]).map(|report| (report.label, report.busy))
    }

    /// A computer that is cut off said "working" last. A turn that finished
    /// is over once its end is here, and one that went on by itself in the
    /// background keeps its line and timer through a short drop.
    #[test]
    fn a_cut_off_computers_last_word_ends_with_its_turn() {
        let live = Local {
            indicator: Indicator::Working,
            turn_started: chrono::DateTime::from_timestamp(5, 0),
            ..Local::default()
        };
        let records = [record("m1", "Go", MessageState::Finished, 1)];
        let mut rows = vec![message("m1", MessageRole::User, "Go", None)];
        let read = |rows: &[SessionMessageEntry]| cut_off(live.clone(), &records, rows);
        assert_eq!(read(&rows), live, "its end is not here yet");
        let done = Some(MessageStatus::Complete);
        rows.push(message("a", MessageRole::Assistant, "Done", done));
        assert_eq!(read(&rows), Local::default());
        let going = Some(MessageStatus::Streaming);
        rows.push(message("b", MessageRole::Assistant, "More", going));
        assert_eq!(read(&rows), live, "it went on by itself");
        let next = [
            records[0].clone(),
            record("m2", "And this", MessageState::Started, 2),
        ];
        assert_eq!(cut_off(live.clone(), &next, &rows), live, "a newer turn");
    }

    /// The owner's "you are stuck?" report (#415): a message still on its way
    /// says so, whatever became of the one before it, and a lost earlier
    /// message never holds the one after it.
    #[test]
    fn a_message_behind_a_lost_one_is_on_its_way_like_any_other() {
        let mut lost = record(
            "earlier-message",
            "what was the issue?",
            MessageState::Interrupted,
            1,
        );
        lost.notice_open = true;
        let stale = [lost.clone()];
        let mut chat = facts(&stale, &[]);
        chat.outbox = Some(SENDING);
        assert_eq!(
            activity(&chat, false),
            TurnActivity {
                line: Line::Stage(SENDING.into()),
                turn: Turn::Sending,
            }
        );
        let next = [
            lost,
            record("next-message", "you are stuck?", MessageState::Accepted, 2),
        ];
        assert_eq!(activity(&facts(&next, &[]), false).line, THINKING);
    }

    /// The owner's rule: a computer that starts or sleeps shows nothing, only
    /// that the agent thinks. The same line from the moment the message left
    /// this device until its turn runs.
    #[test]
    fn a_starting_computer_shows_only_that_the_agent_thinks() {
        assert_eq!(activity(&facts(&[], &[]), true).line, THINKING);
        let mut admitted = facts(&[], &[]);
        admitted.outbox = Some("Waiting for agent…");
        assert_eq!(activity(&admitted, true).line, THINKING);
        for state in [MessageState::Accepted, MessageState::Delivered] {
            let records = [record("m", "hi", state, 1)];
            for starting in [true, false] {
                assert_eq!(activity(&facts(&records, &[]), starting).line, THINKING);
            }
        }
        let mut held = record("m", "hi", MessageState::Held, 1);
        held.held_reason = Some(held::COMPUTER_ASLEEP.into());
        assert_eq!(activity(&facts(&[held], &[]), false).line, THINKING);
        // Its turn runs: the timer starts with it.
        let mut runs = record("m", "hi", MessageState::Started, 1);
        runs.started_at = Some(5_000);
        assert_eq!(
            activity(&facts(&[runs], &[]), true).line,
            Line::Working {
                since: chrono::DateTime::from_timestamp_millis(5_000),
                notice: None,
            }
        );
    }

    /// The working line follows the record's state: delivered, started,
    /// waiting for a person, and nothing once it is over, however it ended.
    #[test]
    fn activity_follows_the_records_state() {
        let one = |state| [record("message", "test", state, 1)];
        for over in [
            MessageState::Finished,
            MessageState::Failed,
            MessageState::Cancelled,
            MessageState::Interrupted,
            MessageState::Other,
        ] {
            assert_eq!(said(&one(over)), None, "{over:?}");
            assert_eq!(
                activity(&facts(&one(over), &[]), false),
                TurnActivity::default()
            );
        }
        assert_eq!(
            said(&one(MessageState::Accepted)),
            Some(("Waiting for agent…".into(), true))
        );
        assert_eq!(
            said(&one(MessageState::Delivered)),
            Some(("Starting agent turn…".into(), true))
        );
        assert_eq!(
            said(&one(MessageState::Started)),
            Some((WORKING.into(), true))
        );
        assert_eq!(
            activity(&facts(&one(MessageState::Started), &[]), false),
            TurnActivity {
                line: THINKING,
                turn: Turn::Running,
            }
        );
        // The turn that runs wins over a message accepted after it.
        let both = [
            record("run", "run", MessageState::Started, 1),
            record("next", "next", MessageState::Accepted, 2),
        ];
        assert_eq!(said(&both), Some((WORKING.into(), true)));
    }

    /// A message the server placed in the queue is waiting, not working:
    /// the queue lists it, and the turn it waits behind is the one that
    /// shows.
    #[test]
    fn a_queued_message_is_never_a_running_turn() {
        for reason in [
            held::TURN_RUNNING,
            held::EARLIER_MESSAGE,
            held::COMPUTER_ASLEEP,
            held::PAUSED_BY_PERSON,
            "a-reason-from-a-newer-server",
        ] {
            let held = [waiting("held", reason, 1)];
            assert_eq!(said(&held), None, "{reason}");
            assert_eq!(activity(&facts(&held, &[]), false), TurnActivity::default());
        }
        // Next in line with nothing in its way: still the queue's.
        let mut next = waiting("next", held::TURN_RUNNING, 1);
        next.state = MessageState::Accepted;
        next.held_reason = None;
        assert_eq!(said(&[next]), None);
        let behind = [
            record("run", "run", MessageState::Started, 1),
            waiting("queued", held::TURN_RUNNING, 2),
        ];
        assert_eq!(said(&behind), Some((WORKING.into(), true)));
    }

    /// A message the server placed to run is about to run, however long its
    /// computer takes: held for a wake, an update or a restart it reads as
    /// the working line and nothing else, with or without a position. Held
    /// for something a person has to clear, or that this app does not know,
    /// it is no working line: its notice says why.
    #[test]
    fn a_message_placed_to_run_thinks_while_it_waits_for_its_computer() {
        let run = |reason: &str, position: Option<i64>| MessageRecord {
            position,
            intent: Intent::Run,
            ..waiting("sent", reason, 1)
        };
        let waits = lookup_all(Class::Waiting);
        assert!(waits.contains(&held::COMPUTER_ASLEEP) && waits.contains(&held::AGENT_UPDATING));
        for reason in waits {
            for position in [Some(1), None] {
                let records = [run(reason, position)];
                assert!(!queued(&records[0]));
                assert_eq!(
                    activity(&facts(&records, &[]), false),
                    TurnActivity {
                        line: THINKING,
                        turn: Turn::Running,
                    },
                    "{reason} {position:?}"
                );
            }
        }
        for reason in [
            held::PLAN_OR_CREDITS_NEEDED,
            held::COMPUTER_NEEDS_ATTENTION,
            held::SENDER_ACCESS_CHANGED,
            held::PAUSED_BY_PERSON,
            "a-reason-from-a-newer-server",
        ] {
            assert_eq!(said(&[run(reason, Some(1))]), None, "{reason}");
        }
    }
    /// The held reasons the shared code table gives `class`.
    fn lookup_all(class: Class) -> Vec<&'static str> {
        let all = held::ALL.into_iter();
        all.filter(|reason| lookup(reason).is_some_and(|listed| listed.class == class))
            .collect()
    }

    /// Only what clears by itself, and what the queue already shows, goes
    /// without a notice. Every other reason has one: also a word this app
    /// has never heard.
    #[test]
    fn every_held_reason_but_an_everyday_wait_needs_a_notice() {
        let quiet: Vec<_> = held::ALL
            .into_iter()
            .filter(|reason| !held_needs_notice(reason))
            .collect();
        assert_eq!(
            quiet,
            [
                held::COMPUTER_ASLEEP,
                held::COMPUTER_WAKING,
                held::COMPUTER_UPDATING,
                held::AGENT_UPDATING,
                held::COMPUTER_RESTARTING,
                held::COMPUTER_RECREATING,
                held::COMPUTER_STARTING,
                held::TURN_RUNNING,
                held::EARLIER_MESSAGE,
                held::PAUSED_BY_PERSON,
                held::BEING_EDITED,
                held::MOVING,
            ]
        );
        assert!(held_needs_notice("a-reason-from-a-newer-server"));
    }

    /// 90558712: a turn split across reply segments keeps running until its
    /// newest segment ends, from the server's record alone; with the live
    /// session attached and working, its own word and timer take the line.
    #[test]
    fn a_turn_runs_until_its_newest_reply_segment_ends() {
        let records = [record(
            "admitted",
            "compare features",
            MessageState::Started,
            1,
        )];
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
        assert!(!turn_ended(
            &transcript,
            "admitted",
            Some("compare features")
        ));
        assert_eq!(
            activity(&facts(&records, &transcript), false),
            TurnActivity {
                line: THINKING,
                turn: Turn::Running,
            }
        );
        let started = chrono::Utc::now();
        let mut live = facts(&records, &transcript);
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
        assert!(turn_ended(
            &transcript,
            "admitted",
            Some("compare features")
        ));
        assert_eq!(
            activity(&facts(&records, &transcript), false),
            TurnActivity::default()
        );
    }

    /// An agent waiting on the user, by the server's record or the live
    /// session, holds the turn like a local chat's: the composer queues.
    #[test]
    fn a_turn_waiting_on_the_user_holds_the_composer_by_either_record() {
        let mut ask = record("ask", "which one?", MessageState::Started, 1);
        ask.waiting_for_person = true;
        let records = [ask];
        let by_record = activity(&facts(&records, &[]), false);
        assert_eq!(
            by_record,
            TurnActivity {
                line: Line::None,
                turn: Turn::AwaitingInput,
            }
        );
        assert!(by_record.running());
        assert_eq!(
            agent(&facts(&records, &[])).map(|report| (report.label, report.busy)),
            Some((NEEDS_INPUT.into(), false))
        );
        let mut by_session = facts(&[], &[]);
        by_session.local.indicator = Indicator::AwaitingInput;
        assert_eq!(activity(&by_session, false), by_record);
        assert_eq!(
            agent(&by_session).map(|report| report.label),
            Some(NEEDS_INPUT.into())
        );
    }

    /// A completed turn shows no working line, also when its record still
    /// reads started (the change was missed, or the app restarted), under
    /// the message's own id or the one its computer recorded it under.
    #[test]
    fn a_finished_turn_shows_no_working_line_even_with_a_stale_started_record() {
        let records = [record(
            "ask",
            "do you have access?",
            MessageState::Started,
            1,
        )];
        let mut messages = vec![
            message("ask", MessageRole::User, "do you have access?", None),
            message(
                "reply",
                MessageRole::Assistant,
                "I'll check",
                Some(MessageStatus::Streaming),
            ),
        ];
        assert_eq!(
            command(&records, &messages).map(|report| report.label),
            Some(WORKING.into()),
            "a streaming turn is still working"
        );
        messages[1].status = Some(MessageStatus::Complete);
        assert!(command(&records, &messages).is_none());
        messages[0].id = "runtime-id".into();
        assert!(command(&records, &messages).is_none());
    }

    /// #587: a message its computer refused is back in the draft. The line
    /// under the chat points there and the status line keeps quiet; an agent
    /// still working keeps its Stop.
    #[test]
    fn a_refused_message_points_at_the_draft_without_ending_a_turn() {
        let mut chat = facts(&[], &[]);
        chat.refused = true;
        assert_eq!(activity(&chat, false).line, Line::Refused);
        assert_eq!(agent(&chat), None);
        let running = [record(
            "admitted",
            "compare features",
            MessageState::Started,
            1,
        )];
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
    }
}
