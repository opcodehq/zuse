//! One answer per chat to "is a turn running, and what does the line under
//! the messages say". Two adapters feed it: a chat on an engine reads its
//! session row and the send in flight ([`Local`]); a cloud chat adds its
//! composer's outbox, the server's command records and its computer
//! ([`cloud`]). The transcript's working line, the composer's Stop and Queue
//! and the sidebar row all read the value; nothing pushes it into them.
use chrono::{DateTime, Utc};
use gpui::SharedString;
use zuse_protocol::ChatIndicator;

use crate::state::{AppState, Indicator};

pub(crate) mod cloud;

/// A chat's turn activity.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct TurnActivity {
    /// What the line under the messages says.
    pub line: Line,
    pub turn: Turn,
}

/// Where the chat's turn stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Turn {
    #[default]
    Idle,
    /// A message is on its way and no turn runs for it yet (a cloud chat's
    /// outbox): the sidebar row spins, the composer still sends.
    Sending,
    /// The agent's turn runs. A send the host holds for it counts: the
    /// queued command is as good as running.
    Running,
    /// The turn waits on the user.
    AwaitingInput,
}

/// The line under the messages.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum Line {
    #[default]
    None,
    /// A send the host hasn't taken yet, inside its grace window. No timer:
    /// the session row still carries the previous turn.
    Sending { since: DateTime<Utc> },
    /// A send waiting on a degraded delivery path; it goes on its own.
    Queued { since: DateTime<Utc> },
    /// The turn runs, or is about to: a rolling word (or the agent's notice)
    /// and, once it runs, a timer from `since`.
    Working {
        since: Option<DateTime<Utc>>,
        notice: Option<String>,
    },
    /// The turn settled but subagents it spawned still run; the agent
    /// resumes when they report.
    Subagents {
        count: u32,
        since: Option<DateTime<Utc>>,
    },
    /// A send sat unadopted past its grace window or was rejected by the host:
    /// the line shows the reason (when known) and its Retry affordance.
    NotDelivered { reason: Option<SharedString> },
    /// A cloud chat's message its computer refused is back in the draft.
    Refused,
    /// The computer this conversation is on was refused its start: why.
    /// Nothing runs, and its last message waits.
    NotStarted(&'static str),
    /// A cloud chat's message is on its way to the server.
    Stage(SharedString),
}

impl TurnActivity {
    /// A chat on an engine, from its session row and the send in flight.
    pub(crate) fn local(state: &AppState, chat: &str, now: DateTime<Utc>) -> Self {
        Local::read(state, chat, now)
            .activity()
            .intern_starting(state, chat)
    }

    /// A new Intern speaks first: its coordinator shows the same thinking
    /// line a running turn does, from the moment it is created until its
    /// first reply has finished (below that reply while it streams), on this
    /// computer or another (a cloud computer still
    /// starting or enrolling included). Starting is never its own state on
    /// screen: no banner, no "Starting" word, never an empty chat. Only the
    /// line changes: nothing runs yet that the composer could stop. A turn
    /// already running, or one waiting on the user, keeps its own line.
    pub(crate) fn intern_starting(mut self, state: &AppState, chat: &str) -> Self {
        let quiet = self.turn == Turn::Idle && self.line == Line::None;
        let new_intern = state
            .coordinator_for_chat(chat)
            .is_some_and(|intern| intern.coordinator_chat_id == chat);
        // Its opening has reached its agent: from here its own turn says what
        // runs, and a Stop before any text leaves nothing.
        let opened = state
            .transcript
            .iter()
            .any(|entry| zuse_protocol::presentation::intern_message::is_introduction(&entry.id));
        // A first reply still streaming has not ended the start: the line
        // moves below it and stays while the agent keeps going.
        let replied = state.selected_chat.as_deref() != Some(chat)
            || state.transcript.iter().any(|entry| {
                entry.role == zuse_model::MessageRole::Assistant
                    && entry.status != Some(zuse_model::MessageStatus::Streaming)
            });
        if quiet && new_intern && !opened && !replied {
            self.line = Line::Working {
                since: None,
                notice: None,
            };
        }
        self
    }

    /// The composer offers Stop and queues new messages instead of starting
    /// a turn.
    pub(crate) fn running(&self) -> bool {
        matches!(self.turn, Turn::Running | Turn::AwaitingInput)
    }

    /// The live status a sidebar row or tab shows, when there is one.
    pub(crate) fn indicator(&self) -> Option<ChatIndicator> {
        match self.turn {
            Turn::Idle => None,
            Turn::Sending | Turn::Running => Some(ChatIndicator::Working),
            Turn::AwaitingInput => Some(ChatIndicator::AwaitingInput),
        }
    }
}

/// What the app state knows about a chat on an engine.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Local {
    /// The session's staleness-checked indicator; a send in flight reads as
    /// Working.
    pub indicator: Indicator,
    /// A send sat unadopted past its grace window or was rejected by the host.
    pub undelivered: bool,
    /// Host-provided rejection reason when `undelivered` came from a rejected
    /// command.
    pub undelivered_reason: Option<String>,
    /// When the send in flight (inside its grace window, or held on a
    /// degraded path) was fired.
    pub send_started: Option<DateTime<Utc>>,
    /// The session row's turn start, which belongs to the previous turn
    /// until the host takes a new send.
    pub turn_started: Option<DateTime<Utc>>,
    /// The send in flight waits on a degraded delivery path.
    pub degraded: bool,
    /// Subagents still running under the chat.
    pub subagents: u32,
    /// A transient status the agent reported (a model reconnect).
    pub notice: Option<String>,
    /// The turn completed but its reply isn't drawn here yet
    /// ([`AppState::reply_landing`]).
    pub reply_landing: bool,
    /// The newest message was just sent and its host hasn't answered yet
    /// ([`AppState::reply_awaited`]).
    pub reply_awaited: bool,
}

impl Default for Local {
    fn default() -> Self {
        Self {
            indicator: Indicator::None,
            undelivered: false,
            undelivered_reason: None,
            send_started: None,
            turn_started: None,
            degraded: false,
            subagents: 0,
            notice: None,
            reply_landing: false,
            reply_awaited: false,
        }
    }
}

impl Local {
    pub(crate) fn read(state: &AppState, chat: &str, now: DateTime<Utc>) -> Self {
        let session = state.session_for(chat);
        let send_started = state.pending_send_started(chat, now);
        Self {
            indicator: state.indicator_for(chat, now),
            undelivered: state.send_undelivered(chat, now),
            undelivered_reason: state.send_failure_reason(chat, now),
            send_started,
            turn_started: session.and_then(|session| session.started_at),
            degraded: send_started.is_some() && state.chat_delivery_degraded(chat),
            subagents: crate::state::running_subagents(session, now),
            notice: session.and_then(|session| session.notice.clone()),
            reply_landing: state.reply_landing(chat, now),
            reply_awaited: state.reply_awaited(chat, now),
        }
    }

    pub(crate) fn activity(&self) -> TurnActivity {
        let turn = match self.indicator {
            Indicator::Working => Turn::Running,
            Indicator::AwaitingInput => Turn::AwaitingInput,
            // A message just sent that nothing has answered yet: its turn
            // is about to run, so Stop shows and the next message queues.
            Indicator::None if self.reply_awaited => Turn::Running,
            _ => Turn::Idle,
        };
        let line = if self.undelivered {
            Line::NotDelivered {
                reason: self.undelivered_reason.clone().map(SharedString::from),
            }
        } else if self.indicator != Indicator::Working {
            if self.subagents > 0 {
                Line::Subagents {
                    count: self.subagents,
                    since: self.turn_started,
                }
            } else if (self.reply_landing || self.reply_awaited)
                && self.indicator == Indicator::None
            {
                // The turn completed; its reply is still on its way here.
                // The line stays until it is drawn, never a blank gap.
                Line::Working {
                    since: None,
                    notice: None,
                }
            } else {
                Line::None
            }
        } else {
            match self.bridged_send() {
                Some(since) if self.degraded => Line::Queued { since },
                Some(since) => Line::Sending { since },
                None => Line::Working {
                    since: self.turn_started,
                    notice: self.notice.clone(),
                },
            }
        };
        TurnActivity { line, turn }
    }

    /// The send in flight while it is fresher than the session row's turn
    /// start: a timer then would count the send's round trip and restart
    /// when the turn actually begins.
    fn bridged_send(&self) -> Option<DateTime<Utc>> {
        let send = self.send_started?;
        self.turn_started
            .is_none_or(|turn| turn <= send)
            .then_some(send)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeDelta;

    fn at(secs: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000 + secs, 0).unwrap()
    }

    /// A local send in its grace window reads Sending with no timer, while
    /// the session row still carries the previous turn; once the host's turn
    /// starts after the send, the word and timer start from that turn.
    #[test]
    fn a_local_send_bridges_as_sending_until_its_turn_starts() {
        let mut chat = Local {
            indicator: Indicator::Working,
            send_started: Some(at(100)),
            turn_started: Some(at(10)),
            ..Local::default()
        };
        assert_eq!(
            chat.activity(),
            TurnActivity {
                line: Line::Sending { since: at(100) },
                turn: Turn::Running,
            },
            "the previous turn's start never times the send"
        );
        assert!(chat.activity().running(), "a held send queues the next one");
        chat.turn_started = Some(at(100));
        assert_eq!(
            chat.activity().line,
            Line::Sending { since: at(100) },
            "a turn that started with the send still bridges"
        );
        chat.turn_started = Some(at(101));
        chat.send_started = None;
        assert_eq!(
            chat.activity().line,
            Line::Working {
                since: Some(at(101)),
                notice: None,
            }
        );
        chat.turn_started = None;
        chat.send_started = Some(at(100));
        assert_eq!(
            chat.activity().line,
            Line::Sending { since: at(100) },
            "a first send has no turn to time yet"
        );
    }

    /// The degraded path says Queued instead of faking progress; past the
    /// grace window the line is the Retry, whatever the indicator says.
    #[test]
    fn a_degraded_send_reads_queued_and_an_unadopted_one_not_delivered() {
        let mut chat = Local {
            indicator: Indicator::Working,
            send_started: Some(at(100)),
            degraded: true,
            ..Local::default()
        };
        assert_eq!(chat.activity().line, Line::Queued { since: at(100) });
        chat.undelivered = true;
        assert_eq!(chat.activity().line, Line::NotDelivered { reason: None });
        assert_eq!(
            chat.activity().turn,
            Turn::Running,
            "the sidebar still spins while the degraded path holds the send"
        );
        chat.indicator = Indicator::None;
        chat.send_started = None;
        assert_eq!(
            chat.activity(),
            TurnActivity {
                line: Line::NotDelivered { reason: None },
                turn: Turn::Idle,
            }
        );
    }

    /// ZAP-48. A turn that completed while its reply is still on its way
    /// keeps the working line (a relayed computer settles its session before
    /// the transcript frame lands); the composer is free at once, and
    /// subagents still running keep their own line.
    #[test]
    fn a_completed_turn_keeps_its_line_until_the_reply_is_drawn() {
        let mut chat = Local {
            indicator: Indicator::None,
            reply_landing: true,
            ..Local::default()
        };
        assert_eq!(
            chat.activity(),
            TurnActivity {
                line: Line::Working {
                    since: None,
                    notice: None,
                },
                turn: Turn::Idle,
            }
        );
        chat.subagents = 1;
        assert!(matches!(chat.activity().line, Line::Subagents { .. }));
        chat.subagents = 0;
        chat.indicator = Indicator::Errored;
        assert_eq!(chat.activity().line, Line::None, "a failure never spins");
        chat.indicator = Indicator::None;
        chat.reply_landing = false;
        assert_eq!(chat.activity().line, Line::None);
        // Just sent, nothing answered yet: the line and Stop, at once.
        chat.reply_awaited = true;
        assert_eq!(
            chat.activity(),
            TurnActivity {
                line: Line::Working {
                    since: None,
                    notice: None,
                },
                turn: Turn::Running,
            }
        );
    }

    /// A settled turn whose subagents still run waits for them instead of
    /// reading done; a turn waiting on the user shows no line but still
    /// counts as running for the composer.
    #[test]
    fn subagents_hold_the_line_and_input_requests_hold_the_turn() {
        let mut chat = Local {
            indicator: Indicator::None,
            turn_started: Some(at(5)),
            subagents: 2,
            ..Local::default()
        };
        assert_eq!(
            chat.activity(),
            TurnActivity {
                line: Line::Subagents {
                    count: 2,
                    since: Some(at(5)),
                },
                turn: Turn::Idle,
            }
        );
        assert!(!chat.activity().running());
        chat.subagents = 0;
        chat.indicator = Indicator::AwaitingInput;
        assert_eq!(
            chat.activity(),
            TurnActivity {
                line: Line::None,
                turn: Turn::AwaitingInput,
            }
        );
        assert!(chat.activity().running());
        assert_eq!(
            chat.activity().indicator(),
            Some(ChatIndicator::AwaitingInput)
        );
        chat.indicator = Indicator::Errored;
        assert_eq!(chat.activity(), TurnActivity::default());
    }

    /// A new Intern (made from its create command, as the app makes it).
    fn new_intern() -> zuse_protocol::interns::Intern {
        let launch = serde_json::json!({"internId": "gtm", "commandId": "intern-launch-gtm",
            "action": {"type": "create", "config": {"name": "gtm engineer", "purpose": "",
                "homeDeviceId": "cloud-device", "workerDeviceId": "cloud-device",
                "repositories": [],
                "coordinatorModel": {"harness": "claude-code", "model": "claude-sonnet-5"},
                "maxConcurrentWorkers": 4, "maxFollowups": 3}}});
        zuse_protocol::interns::launch_placeholder(&launch).unwrap()
    }

    /// A new Intern before its first reply shows the thinking line a running
    /// turn shows (no notice: no "Starting" word, no banner) and nothing the
    /// composer could stop; its first reply ends it, and a chat that is not
    /// a new Intern's stays quiet.
    #[test]
    fn a_new_intern_reads_as_thinking_until_its_first_reply() {
        let intern = new_intern();
        let chat = intern.coordinator_chat_id.clone();
        let mut state = AppState::new();
        state.interns = vec![intern];
        state.selected_chat = Some(chat.clone());
        let thinking = TurnActivity::local(&state, &chat, Utc::now());
        assert_eq!(
            thinking.line,
            Line::Working {
                since: None,
                notice: None,
            }
        );
        assert!(!thinking.running(), "nothing runs yet to stop");

        let mut hello: zuse_model::SessionMessageEntry =
            serde_json::from_value(serde_json::json!({
                "id": "hello", "role": "assistant", "parts": [], "createdAt": 0,
                "deviceId": "cloud-device", "status": "streaming"}))
            .unwrap();
        state.apply_transcript(vec![hello.clone()]);
        assert_eq!(
            TurnActivity::local(&state, &chat, Utc::now()).line,
            thinking.line,
            "the line moves below a first reply still streaming"
        );
        hello.status = Some(zuse_model::MessageStatus::Complete);
        state.apply_transcript(vec![hello]);
        assert_eq!(
            TurnActivity::local(&state, &chat, Utc::now()).line,
            Line::None
        );

        let other = AppState::new();
        assert_eq!(
            TurnActivity::local(&other, "chat", Utc::now()).line,
            Line::None
        );
    }

    /// Staging, 2026-12-25: Stop before the first word of a new Intern left
    /// "Thinking it through" for good, with nothing to stop. The Intern is
    /// ready, also after its computer started again and lists no session.
    #[test]
    fn a_new_intern_stopped_before_its_first_word_is_ready() {
        let intern = new_intern();
        let chat = intern.coordinator_chat_id.clone();
        let now = Utc::now();
        let mut state = AppState::new();
        state.interns = vec![intern];
        state.selected_chat = Some(chat.clone());
        let id = zuse_protocol::presentation::intern_message::introduction_id(&chat);
        let opening = |at: DateTime<Utc>| {
            serde_json::from_value(serde_json::json!({
                "id": id, "role": "user", "parts": [], "deviceId": "cloud-device",
                "createdAt": at.timestamp_millis()}))
            .unwrap()
        };
        let session = |status: &str, at: DateTime<Utc>| {
            serde_json::from_value(serde_json::json!({
                "chatId": chat, "deviceId": "cloud-device", "status": status,
                "startedAt": null, "updatedAt": at}))
            .unwrap()
        };
        let shown = |state: &AppState| TurnActivity::local(state, &chat, now);

        // It has just reached its agent: at work, before a session says so.
        state.apply_transcript(vec![opening(now)]);
        assert!(shown(&state).running());
        let asked = now - TimeDelta::seconds(3);
        state.apply_transcript(vec![opening(asked)]);
        state.sessions = vec![session("working", now)];
        assert!(shown(&state).running());

        state.sessions = vec![session("idle", now)];
        assert_eq!(shown(&state), TurnActivity::default(), "stopped");
        state.sessions.clear();
        state.apply_transcript(vec![opening(now - TimeDelta::hours(1))]);
        assert_eq!(shown(&state), TurnActivity::default(), "started again");
    }

    /// The adapter reads the app state's own clocks: a send fresh inside its
    /// grace window is Sending, and the same send past it is Not delivered
    /// with nothing running.
    #[test]
    fn the_local_adapter_follows_the_pending_send_clock() {
        let mut state = AppState::new();
        let now = Utc::now();
        state.begin_pending_send("chat", "message", now);
        assert_eq!(
            TurnActivity::local(&state, "chat", now),
            TurnActivity {
                line: Line::Sending { since: now },
                turn: Turn::Running,
            }
        );
        let later = now + TimeDelta::minutes(5);
        assert_eq!(
            TurnActivity::local(&state, "chat", later),
            TurnActivity {
                line: Line::NotDelivered { reason: None },
                turn: Turn::Idle,
            }
        );
    }
}
