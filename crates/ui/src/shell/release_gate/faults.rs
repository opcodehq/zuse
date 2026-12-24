//! Flows 18-22: what a person sees when something under the chat breaks, and
//! 23, a question of the built-in agent, whose model is scripted here, and 28,
//! what a Stop does to that model's request. Each
//! breaks it through the target's fault switches ([`Gate::fault`]), so they run
//! on the local stack; the other two breakages are everyday flows: a computer
//! asleep under a waiting question (15) and a server restart (3 and 9).
use super::cloud_chat;
use super::team_intern;
use super::*;
use crate::state::Indicator;
use zuse_protocol::messages::{MessageRecord, MessageState};

/// The scripted credit models (`services.py`, `CREDIT_MODELS`): only the
/// second views images.
const TEXT_ONLY_MODEL: &str = "managed/scripted-text";
/// What a model that stopped responding reads as.
const STOPPED: &str = "The model stopped responding. Try again.";
/// How [`Gate::notices`] lists the row about a message that ended badly.
const OUTCOME: &str = "message: ";
/// That row's Retry, as painted.
const RETRY: &str = "retry-message";

impl Gate<'_> {
    /// Skip a flow whose target cannot break anything, before it starts one.
    fn needs_faults(&mut self) -> Result<(), String> {
        self.fault("prompts", &["none"]).map(drop)
    }

    /// How often a model was given a message holding `text`, and how many
    /// images came with it.
    pub(super) fn prompts(&mut self, text: &str) -> Result<(u64, u64), String> {
        let printed = self.fault("prompts", &[text])?;
        let counted: Value = serde_json::from_str(&printed).unwrap_or_default();
        match (counted["requests"].as_u64(), counted["images"].as_u64()) {
            (Some(requests), Some(images)) => Ok((requests, images)),
            _ => Err(self.failure("the stack counts the model's requests", &printed)),
        }
    }

    /// How often the conversation shows a message of the user holding `text`.
    fn copies(&mut self, text: &str) -> usize {
        self.on_screen(text).len()
    }

    /// The message holding `tag` never ran: it is painted in the conversation,
    /// once, and under it that it was stopped, with its Retry.
    fn painted_as_stopped(&mut self, tag: &str) -> Result<(), String> {
        let Some(record) = self.record(tag) else {
            return Err(self.failure("the server has a record of the message", tag));
        };
        // Painted names are static; a flow asks for a handful.
        let painted = |what: &str| -> &'static str {
            Box::leak(format!("{what}-{}", record.message_id).into_boxed_str())
        };
        let (bubble, note) = (painted("user-message"), painted("message-failed"));
        self.scroll_up_to(note)?;
        let (bubble, note, retry) = (
            self.cx.debug_bounds(bubble),
            self.cx.debug_bounds(note),
            self.cx.debug_bounds(RETRY),
        );
        let once = self.copies(tag) == 1;
        self.expect(
            "the stopped message is on screen once, with Retry under it",
            once && matches!((bubble, note, retry), (Some(bubble), Some(note), Some(retry))
                if note.top() >= bubble.bottom() && note.intersects(&retry)),
            format!("once {once}, bubble {bubble:?}, note {note:?}, Retry {retry:?}"),
        )
    }

    /// Click what is painted as `target`.
    fn click(&mut self, target: &'static str) -> Result<(), String> {
        let Some(bounds) = self.cx.debug_bounds(target) else {
            return Err(self.failure("it is on screen to click", target));
        };
        self.cx
            .simulate_click(bounds.center(), gpui::Modifiers::default());
        self.note(format!("clicked {target}"));
        Ok(())
    }

    /// Scroll the conversation in front up, as with a wheel, until `target` is
    /// in view: the newest message is held at the top, so an older one is out
    /// of sight and not painted.
    fn scroll_up_to(&mut self, target: &'static str) -> Result<(), String> {
        let shell = self.shell.clone();
        let mut seen = String::new();
        for _ in 0..40 {
            let view = self.cx.update(|_, cx| {
                let chat = shell.read(cx).chat(cx);
                let transcript = match chat.front.cloud() {
                    Some(cloud) => cloud.read(cx).transcript_for_test().clone(),
                    None => chat.transcript().clone(),
                };
                transcript.read(cx).gate_viewport()
            });
            let at = self.cx.debug_bounds(target);
            seen = format!("it is at {at:?}, the conversation at {view:?}");
            // Clear of the title bar, which fades the first rows.
            let top = view.top() + gpui::px(crate::theme::Theme::TRANSCRIPT_FADE_BAND);
            if at.is_some_and(|at| at.top() > top && at.bottom() < view.bottom()) {
                return Ok(());
            }
            self.cx.simulate_event(gpui::ScrollWheelEvent {
                position: view.center(),
                delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(40.))),
                ..Default::default()
            });
            self.tick();
        }
        Err(self.failure("scrolling up brings it into view", &seen))
    }

    /// The failed turn in front and whether its Retry is painted.
    fn failed_turn(&mut self) -> (Option<String>, bool) {
        let shell = self.shell.clone();
        let failed = self.cx.update(|_, cx| {
            let composer = shell.read(cx).conversation_composer(cx);
            composer.read(cx).gate_failed_turn(cx)
        });
        (failed, self.cx.debug_bounds("tray-error-retry").is_some())
    }

    /// Send a message tagged `asked.to` for the word `asked.says`, and wait
    /// for it.
    fn ask_word(&mut self, asked: Reply, expected: &str) -> Result<(), String> {
        let Reply {
            to: tag,
            says: word,
        } = asked;
        let how = self.send(&format!(
            "{tag}: reply with this whole code as a single word: {word}"
        ))?;
        self.note(format!("asked for {word:?} ({tag}): {how}"));
        self.said(asked, expected)
    }

    /// Wait for that reply, with its turn over.
    fn said(&mut self, wanted: Reply, expected: &str) -> Result<(), String> {
        self.wait_clean(expected, Duration::from_secs(180), |gate| {
            gate.reply_to(wanted).map(drop).map_err(|seen| {
                format!(
                    "{seen}; failed turn {:?}; queue {:?}",
                    gate.failed_turn(),
                    gate.queue()
                )
            })
        })
    }

    /// The server's record of the message holding `text`, as the composer in
    /// front has it: what its notices and Retry are drawn from.
    pub(super) fn record(&mut self, text: &str) -> Option<MessageRecord> {
        let shell = self.shell.clone();
        self.cx.update(|_, cx| {
            let composer = shell.read(cx).conversation_composer(cx);
            let mut records = composer.read(cx).cloud_records().iter();
            let found = records.rfind(|record| record.input.text.contains(text));
            found.cloned()
        })
    }

    /// What is said under the message holding `text`, which ended badly
    /// before a newer one was sent, and whether its Retry is painted.
    fn outcome(&mut self, text: &str) -> (Option<String>, bool) {
        let id = self.record(text).map(|record| record.message_id);
        let shell = self.shell.clone();
        let said = self.cx.update(|_, cx| {
            let composer = shell.read(cx).conversation_composer(cx);
            composer.read(cx).gate_said_under(&id?, cx)
        });
        (said, self.cx.debug_bounds(RETRY).is_some())
    }
    /// The notice over the composer about a message that ended badly.
    fn outcome_notice(&mut self) -> Option<String> {
        let mut notices = self.notices().into_iter();
        notices.find(|it| it.starts_with(OUTCOME))
    }

    /// [`Gate::wait_clean`] where an interrupted message is expected to say
    /// so: its row is no error there, every other forbidden notice is.
    fn wait_beside_outcome<T>(
        &mut self,
        expected: &str,
        limit: Duration,
        mut probe: impl FnMut(&mut Self) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut shown = None;
        let value = self.wait(expected, limit, |gate| {
            let forbidden = gate.notices().into_iter().find(|notice| {
                !notice.starts_with(OUTCOME)
                    && team_intern::FORBIDDEN
                        .iter()
                        .any(|text| notice.contains(text))
            });
            if forbidden.is_some() {
                shown = forbidden;
                return Ok(None);
            }
            probe(gate).map(Some)
        })?;
        match value {
            Some(value) => Ok(value),
            None => Err(self.failure(
                &format!("{expected}, with no other error notice on screen"),
                &shown.unwrap_or_default(),
            )),
        }
    }

    /// Wait until `also` holds and a model was given the message holding
    /// `text` exactly `times` times. The stack is asked twice a second.
    fn wait_asked(
        &mut self,
        expected: &str,
        text: &str,
        times: u64,
        limit: Duration,
        mut also: impl FnMut(&mut Self) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut read = Instant::now() - Duration::from_secs(1);
        let mut requests = 0;
        self.wait_beside_outcome(expected, limit, |gate| {
            also(gate)?;
            if read.elapsed() > Duration::from_millis(500) {
                read = Instant::now();
                requests = gate.prompts(text)?.0;
            }
            if requests == times {
                Ok(())
            } else {
                Err(format!("a model was given it {requests} times"))
            }
        })
    }

    /// Let the window run on: a second copy or a second run shows shortly
    /// after.
    fn watch(&mut self, seconds: u64) {
        let until = Instant::now() + Duration::from_secs(seconds);
        while Instant::now() < until {
            self.tick();
        }
    }
}

/// What a record says of its message, for a note or a failure.
pub(super) fn told(record: &Option<MessageRecord>) -> String {
    match record {
        Some(record) => format!(
            "record: {:?}, attempt {}, notice open {}, Retry possible {}, outcome {:?}, retry cause {:?}",
            record.state,
            record.attempt,
            record.notice_open,
            record.can_retry,
            record.outcome_code,
            record.retry_cause
        ),
        None => "no record of the message".into(),
    }
}

/// Flow 26: a message is sent while the agent is busy with one long step, and
/// Stop is pressed before the agent has read it. That message ends as stopped,
/// with Retry; the two sent after the Stop run, in order; nothing runs twice.
pub(super) fn stop_with_a_message_waiting(gate: &mut Gate) -> Result<(), String> {
    on_chat(gate, None, |gate, _| {
        let nonce = team_intern::nonce();
        let [first, waits, next, last] =
            ["long", "waits", "next", "last"].map(|name| format!("{name}{nonce}"));
        const COMMAND: &str = "sleep 120";
        gate.send(&format!(
            "{first}: Run the shell command `{COMMAND}`, and read no message before it ends."
        ))?;
        gate.running(COMMAND)?;
        gate.watch(7);
        gate.send(&format!("{waits}: reply with the single word: early"))?;
        gate.watch(4);
        let (record, queue) = (gate.record(&waits), gate.queue());
        gate.note(format!(
            "before Stop, the waiting message: {}; queue {queue:?}",
            told(&record)
        ));
        let (read_early, _) = gate.prompts(&waits)?;
        gate.expect(
            "the agent had not read the waiting message before Stop",
            read_early == 0,
            format!("{read_early} requests"),
        )?;
        let shell = gate.shell.clone();
        gate.cx.update(|_, cx| {
            let composer = shell.read(cx).conversation_composer(cx);
            composer.update(cx, |composer, cx| composer.interrupt_selected(cx));
        });
        gate.note("pressed Stop");
        gate.watch(2);
        gate.send(&format!("{next}: reply with the single word: onwards"))?;
        gate.watch(3);
        gate.send(&format!("{last}: reply with the single word: again"))?;
        gate.note("sent two more messages");
        for (tag, word) in [(&next, "onwards"), (&last, "again")] {
            let answered = gate.wait_beside_outcome(
                "both messages sent after Stop are answered",
                Duration::from_secs(90),
                |gate| {
                    gate.reply_to(Reply {
                        to: tag,
                        says: word,
                    })
                    .map(drop)
                },
            );
            if let Err(failure) = answered {
                for tag in [&first, &waits, &next, &last] {
                    let record = gate.record(tag);
                    gate.note(format!("{tag}: {}", told(&record)));
                }
                return Err(failure);
            }
        }
        gate.wait_beside_outcome(
            "the waiting message ended as stopped, with Retry",
            Duration::from_secs(30),
            |gate| match gate.record(&waits) {
                Some(record)
                    if record.state == MessageState::Interrupted
                        && record.outcome_code.as_deref() == Some("stopped")
                        && record.can_retry =>
                {
                    Ok(())
                }
                seen => Err(told(&seen)),
            },
        )?;
        let stopped = gate.record(&first);
        gate.expect(
            "the message Stop was pressed for is cancelled, without Retry",
            stopped
                .as_ref()
                .is_some_and(|record| record.state == MessageState::Cancelled && !record.can_retry),
            told(&stopped),
        )?;
        gate.watch(10);
        let ran = [&first, &next, &last].map(|tag| gate.prompts(tag).map(|seen| seen.0));
        gate.expect(
            "the stopped message, and each one sent after Stop, went to the model once",
            ran == [Ok(1), Ok(1), Ok(1)],
            format!("{ran:?}"),
        )?;
        let shown: Vec<usize> = gate
            .sent()
            .iter()
            .filter_map(|sent| {
                [&next, &last]
                    .iter()
                    .position(|tag| sent.text.contains(*tag))
            })
            .collect();
        gate.expect(
            "the first message after Stop ran first, and each shows once",
            shown == [0, 1],
            format!("{shown:?}"),
        )?;
        let (given, _) = gate.prompts(&waits)?;
        // MSG-46: on releases up to 0.29.4, the same ones, the agent still
        // starts the stopped message. Exactly that is excused there, and a
        // computer without it is red, so that this can't outlive the fault.
        let expected = u64::from(target().stops_joined_messages);
        if expected == 1 {
            gate.note(format!(
                "MSG-46: known limit of this released computer: the stopped message went to the model {given} times"
            ));
        }
        gate.expect(
            &format!("the stopped waiting message went to the model {expected} times"),
            given == expected,
            format!("{given} times"),
        )?;
        gate.clean("the messages after Stop")
    })
}

/// Run `body` with a new cloud chat in front (on `model`, or the automatic
/// pick) and its computer, then delete the computer, keeping the body's
/// failure first.
fn on_chat(
    gate: &mut Gate,
    model: Option<&str>,
    body: impl FnOnce(&mut Gate, &str) -> Result<(), String>,
) -> Result<(), String> {
    gate.needs_faults()?;
    let chat = cloud_chat::start_cloud_chat_on(gate, model)?;
    let workspace = gate
        .cx
        .update(|_, cx| chat.read(cx).target.workspace.clone());
    let checked = body(gate, &workspace);
    let deleted = cloud_chat::delete_computer(gate, &workspace);
    checked.and(deleted)
}

/// Flow 18: the runtime dies while a turn runs that has already acted (its
/// first tool call shows), and a message is sent before it is back. The
/// interrupted message is not run again by itself: it shows with Retry. The
/// new one runs once and is answered, and the chat goes idle. Retry then
/// runs the interrupted message again, once, as its second attempt.
pub(super) fn runtime_killed_mid_turn(gate: &mut Gate) -> Result<(), String> {
    on_chat(gate, None, |gate, workspace| {
        const COMMAND: &str = "sleep 600";
        let first = format!("first{}", team_intern::nonce());
        let how = gate.send(&format!(
            "{first}: Run the shell command `{COMMAND}` and then reply with the single word: slept."
        ))?;
        gate.note(format!("asked for a long task: {how}"));
        gate.running(COMMAND)?;
        gate.fault("kill-runtime", &[workspace])?;
        let second = format!("second{}", team_intern::nonce());
        let how = gate.send(&format!("{second}: reply with the single word: recovered"))?;
        gate.note(format!("sent while the runtime was down: {how}"));
        gate.wait_beside_outcome(
            "the message sent while the runtime was down gets its reply and the chat goes idle",
            Duration::from_secs(180),
            |gate| {
                let reply = Reply {
                    to: &second,
                    says: "recovered",
                };
                gate.reply_to(reply).map(drop)
            },
        )?;
        let lost = gate.wait_beside_outcome(
            "the interrupted message's record says interrupted on its first attempt, with its notice open and Retry possible",
            Duration::from_secs(30),
            |gate| match gate.record(&first) {
                Some(record)
                    if record.state == MessageState::Interrupted
                        && record.attempt == 1
                        && record.notice_open
                        && record.can_retry =>
                {
                    Ok(Some(record))
                }
                seen => Err(told(&seen)),
            },
        )?;
        gate.note(told(&lost));
        gate.wait_beside_outcome(
            "the interrupted message says so under itself while the chat is idle",
            Duration::from_secs(30),
            |gate| match (gate.outcome(&first), gate.screen()) {
                ((Some(_), _), screen) if !screen.working() => Ok(()),
                (seen, screen) => Err(format!(
                    "the message's row and whether its Retry is painted {seen:?}; failed turn {:?}; {}",
                    gate.failed_turn(),
                    screen.brief()
                )),
            },
        )?;
        gate.scroll_up_to(RETRY)?;
        let over = gate.outcome_notice();
        gate.expect(
            "a newer message was sent, so nothing over the composer speaks of the interrupted one",
            over.is_none(),
            format!("{over:?}"),
        )?;
        gate.watch(20);
        let (shown_first, shown_second) = (gate.copies(&first), gate.copies(&second));
        let (ran_first, _) = gate.prompts(&first)?;
        let (ran_second, _) = gate.prompts(&second)?;
        let shown = gate.screen().brief();
        gate.note(format!(
            "before Retry the interrupted message ran {ran_first} times; {shown}"
        ));
        gate.expect(
            "both messages are in the conversation once",
            shown_first == 1 && shown_second == 1,
            format!("{shown_first} copies of the first, {shown_second} of the second"),
        )?;
        gate.expect(
            "the interrupted message was not run again by itself",
            ran_first == 1,
            format!("{ran_first} times"),
        )?;
        gate.expect(
            "the message sent while the runtime was down reached the model exactly once",
            ran_second == 1,
            format!("{ran_second} times"),
        )?;
        gate.scroll_up_to(RETRY)?;
        gate.click(RETRY)?;
        gate.wait_asked(
            "Retry runs the interrupted message again as its second attempt",
            &first,
            2,
            Duration::from_secs(180),
            |gate| match (gate.record(&first), gate.screen()) {
                (Some(record), screen)
                    if record.attempt == 2
                        && record.state == MessageState::Started
                        && screen.working() =>
                {
                    Ok(())
                }
                (seen, screen) => Err(format!("{}; {}", told(&seen), screen.brief())),
            },
        )?;
        gate.watch(10);
        let (ran_first, _) = gate.prompts(&first)?;
        let (ran_second, _) = gate.prompts(&second)?;
        let (record, row) = (gate.record(&first), gate.outcome(&first));
        let copies = gate.copies(&first);
        gate.note(format!(
            "after Retry: {copies} copies of the message in the conversation; {}",
            told(&record)
        ));
        gate.expect(
            "Retry ran the interrupted message exactly once more and nothing else again, and its row is gone",
            ran_first == 2
                && ran_second == 1
                && record.as_ref().is_some_and(|record| record.attempt == 2)
                && row == (None, false),
            format!(
                "the first ran {ran_first} times, the second {ran_second}; {}; row and Retry {row:?}",
                told(&record)
            ),
        )?;
        // The second attempt sleeps on; deleting the computer ends it.
        gate.clean("Retry")
    })
}

/// Flow 22: the runtime dies in the moment a new chat's computer is ready.
/// The computer comes back by itself and the chat goes on (KILL-13).
pub(super) fn runtime_killed_as_the_chat_starts(gate: &mut Gate) -> Result<(), String> {
    gate.needs_faults()?;
    gate.fault("kill-starting", &["arm"])?;
    let chat = cloud_chat::open_cloud_chat_on(gate, None)?;
    let workspace = gate
        .cx
        .update(|_, cx| chat.read(cx).target.workspace.clone());
    let checked = started_twice(gate);
    let deleted = cloud_chat::delete_computer(gate, &workspace);
    checked.and(deleted)
}

fn started_twice(gate: &mut Gate) -> Result<(), String> {
    let mut asked = Instant::now() - Duration::from_secs(1);
    let mut printed = String::new();
    let killed = gate.wait(
        "the runtime is killed as its chat becomes ready",
        Duration::from_secs(120),
        |gate| {
            if asked.elapsed() > Duration::from_millis(500) {
                asked = Instant::now();
                printed = gate.fault("kill-starting", &["status"])?;
            }
            if printed.contains("killed") {
                Ok(printed.clone())
            } else {
                Err(printed.clone())
            }
        },
    )?;
    gate.note(format!("killed: {killed}"));
    gate.ask_word(
        Reply {
            to: &format!("after{}", team_intern::nonce()),
            says: "recovered",
        },
        "the computer comes back and answers the next message",
    )?;
    let screen = gate.screen();
    gate.note(format!("after the kill: {}", screen.brief()));
    Ok(())
}

/// Flow 21: the app's connection drops while a turn runs, and the turn ends
/// before it is back. The reply shows without anything being sent again, the
/// chat reads as connected, and the next message is answered.
pub(super) fn connection_drops_mid_turn(gate: &mut Gate) -> Result<(), String> {
    on_chat(gate, None, |gate, _| {
        const COMMAND: &str = "sleep 8";
        const AWAY: &str = "15";
        let tag = format!("away{}", team_intern::nonce());
        let how = gate.send(&format!(
            "{tag}: Run the shell command `{COMMAND}` and then reply with the single word: kept."
        ))?;
        gate.note(format!("asked for a task: {how}"));
        gate.running(COMMAND)?;
        gate.fault("drop-connection", &[AWAY])?;
        gate.wait_clean(
            "the chat notices that its connection dropped",
            Duration::from_secs(12),
            |gate| match gate.screen() {
                screen if screen.live == Some(false) => Ok(()),
                screen => Err(screen.brief()),
            },
        )?;
        let shown = gate.screen().brief();
        gate.note(format!("while disconnected: {shown}"));
        gate.said(
            Reply {
                to: &tag,
                says: "kept",
            },
            "the reply that finished while disconnected shows once the connection is back",
        )?;
        gate.wait_clean(
            "the chat is connected again, with no strip",
            Duration::from_secs(60),
            |gate| match gate.screen() {
                screen if screen.live == Some(true) && screen.strip.is_none() => Ok(()),
                screen => Err(screen.brief()),
            },
        )?;
        let shown = gate.copies(&tag);
        let (ran, _) = gate.prompts(&tag)?;
        gate.expect(
            "the message is in the conversation once and reached the model once",
            shown == 1 && ran == 1,
            format!("{shown} copies, {ran} times"),
        )?;
        let next = format!("next{}", team_intern::nonce());
        gate.ask_word(
            Reply {
                to: &next,
                says: "again",
            },
            "a message after the drop gets its reply",
        )?;
        gate.clean("the connection came back")
    })
}

/// Flow 19: a request that fails, gets no answer or gets only keepalives is
/// tried again once, unseen. When that fails too, the turn ends saying so,
/// with a Retry that gets the reply.
pub(super) fn model_stops_responding(gate: &mut Gate) -> Result<(), String> {
    on_chat(gate, Some(TEXT_ONLY_MODEL), |gate, _| {
        for mode in ["error", "stall", "keepalive"] {
            let tag = format!("{mode}{}", team_intern::nonce());
            gate.fault("model", &[mode, "1"])?;
            gate.ask_word(
                Reply {
                    to: &tag,
                    says: "steady",
                },
                &format!("one {mode} from the model is not seen: the reply comes"),
            )?;
            let (requests, _) = gate.prompts(&tag)?;
            gate.expect(
                &format!("after one {mode} the model was asked exactly once more"),
                requests == 2,
                format!("{requests} requests"),
            )?;
        }
        for mode in ["stall", "keepalive"] {
            stopped_and_retried(gate, mode)?;
        }
        Ok(())
    })
}

fn stopped_and_retried(gate: &mut Gate, mode: &str) -> Result<(), String> {
    let tag = format!("{mode}{}", team_intern::nonce());
    gate.fault("model", &[mode, "50"])?;
    let how = gate.send(&format!("{tag}: reply with the single word: back"))?;
    gate.note(format!("sent while the model only does {mode}: {how}"));
    let shown = gate.wait_clean(
        &format!("a model that keeps doing {mode} ends the turn with {STOPPED:?} and Retry"),
        Duration::from_secs(120),
        |gate| match gate.failed_turn() {
            (Some(message), true) if message.starts_with(STOPPED) => Ok(message),
            seen => Err(format!(
                "failed turn and its Retry {seen:?}; {}",
                gate.screen().brief()
            )),
        },
    )?;
    let (requests, _) = gate.prompts(&tag)?;
    gate.note(format!("shown: {shown:?} after {requests} requests"));
    gate.expect(
        "the model was asked twice, no more, before the turn ended",
        requests == 2,
        format!("{requests} requests"),
    )?;
    gate.fault("model", &["ok"])?;
    gate.click("tray-error-retry")?;
    gate.said(
        Reply {
            to: &tag,
            says: "back",
        },
        "Retry gets the reply",
    )
}

/// Flow 20: an image sent to a model that cannot view images still gets a
/// reply, and the image does not break the turns after it.
pub(super) fn image_on_text_only_model(gate: &mut Gate) -> Result<(), String> {
    on_chat(gate, Some(TEXT_ONLY_MODEL), |gate, _| {
        team_intern::image_message(gate)?;
        let tag = format!("after{}", team_intern::nonce());
        gate.ask_word(
            Reply {
                to: &tag,
                says: "later",
            },
            "a message after the image gets its reply",
        )?;
        let (requests, images) = gate.prompts(&tag)?;
        gate.expect(
            "the message after the image went once, without the image the model cannot view",
            requests == 1 && images == 0,
            format!("{requests} requests, {images} images"),
        )
    })
}

/// Flow 23: the built-in agent asks a question with options and a person
/// clicks one. The model is given that option, and with nothing picked or
/// typed there is nothing to send.
pub(super) fn click_a_questions_option(gate: &mut Gate) -> Result<(), String> {
    on_chat(gate, Some(TEXT_ONLY_MODEL), |gate, _| {
        let tag = format!("asks{}", team_intern::nonce());
        let how = gate.send(&format!(
            "{tag}: use the question tool to ask where to start"
        ))?;
        gate.note(format!("asked for a question: {how}"));
        let options = gate.wait_clean(
            "the agent's question shows with its options",
            Duration::from_secs(180),
            |gate| match gate.screen() {
                screen if screen.question.is_some() => Ok(screen.question.unwrap().1),
                screen => Err(screen.brief()),
            },
        )?;
        let Some(picked) = options.get(1).cloned() else {
            return Err(gate.failure("the question has two options", &format!("{options:?}")));
        };
        gate.click("question-send")?;
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until {
            gate.tick();
        }
        let screen = gate.screen();
        gate.expect(
            "Submit with nothing picked or typed sends nothing",
            screen.question.is_some(),
            screen.brief(),
        )?;
        gate.click("question-option-1")?;
        gate.said(
            Reply {
                to: &tag,
                says: &format!("You answered: {picked}"),
            },
            "the model is given the option that was clicked",
        )
    })
}

/// Flow 25: Stop while the built-in agent runs a command, then a message in
/// the same chat, then a Stop as soon as it shows, then Stops for messages no
/// computer has taken up, each with another message and its own Stop after it,
/// in the chat and with an Intern. The model refuses a history whose call has
/// no result, as the real ones do, so the chat only goes on if the cut-off
/// call got one.
pub(super) fn message_after_stop(gate: &mut Gate) -> Result<(), String> {
    after_stop_in_chat(gate)?;
    let id = intern::create(gate, everyday::WORKER_PURPOSE)?;
    let checked = after_stop_with_intern(gate, &id);
    let deleted = intern::delete(gate, &id);
    checked.and(deleted)
}

fn after_stop_with_intern(gate: &mut Gate, id: &str) -> Result<(), String> {
    intern::computer_comes_up(gate, id)?;
    gate.wait(
        "the Intern's conversation is in front",
        Duration::from_secs(60),
        |gate| match gate.screen() {
            screen if screen.intern => Ok(()),
            screen => Err(screen.brief()),
        },
    )?;
    let state = gate.state.clone();
    let workspace = gate
        .cx
        .update(|_, cx| state.read(cx).cloud_intern_workspaces.get(id).cloned())
        .unwrap_or_default();
    let ready = format!("ready{}", team_intern::nonce());
    let asked = Reply {
        to: &ready,
        says: "ready",
    };
    gate.ask_word(asked, "the Intern replies")?;
    let stopped = stops_before_the_turn(gate, &workspace)?;
    // Away to the Threads and back.
    let shell = gate.shell.clone();
    let (chat, key) = gate.cx.update(|_, cx| {
        let shell = shell.read(cx);
        let chat = shell.conversation_state(cx).read(cx).selected_chat.clone();
        (chat, shell.chat_surface.read(cx).front_computer_key())
    });
    shell.update(gate.cx, |shell, cx| shell.open_threads(cx));
    gate.watch(1);
    let chat = chat.unwrap_or_default();
    shell.update(gate.cx, |shell, cx| {
        shell.open_intern_chat_on(&key, chat, cx)
    });
    gate.watch(2);
    gate.painted_as_stopped(&stopped)?;
    nothing_works(gate)
}

/// Stop for a message that has not left this app, then for one no computer has
/// taken up, before the app has its record and after, each time followed by a message whose turn runs and is stopped.
/// Returns what the last one that never ran holds.
fn stops_before_the_turn(gate: &mut Gate, workspace: &str) -> Result<String, String> {
    let mut last = String::new();
    stopped_before_it_left(gate)?;
    for (nth, recorded) in [false, true].into_iter().enumerate() {
        let early = format!("unclaimed{}", team_intern::nonce());
        let text = format!("{early}: reply with the single word: never");
        stopped_unclaimed(gate, workspace, &early, &text, recorded)?;
        if recorded {
            gate.painted_as_stopped(&early)?;
        }
        // One call each: a stopped one still shows.
        let command = format!("sleep {}", 601 + nth);
        gate.send(&format!(
            "Run the shell command `{command}` and then reply with the single word: slept. Do nothing else."
        ))?;
        gate.running(&command)?;
        press_stop(gate)?;
        gate.note("the message after an early Stop was stopped too");
        last = early;
    }
    Ok(last)
}

/// Send a message and press Stop while this app can't reach the server: once
/// it can, the server takes the message back before it ever had it. It is in
/// the composer again, in no other place, and nothing shows as working.
fn stopped_before_it_left(gate: &mut Gate) -> Result<(), String> {
    let tag = format!("kept{}", team_intern::nonce());
    gate.fault("drop-connection", &["4"])?;
    gate.send(&format!("{tag}: reply with the single word: never"))?;
    only_press_stop(gate)?;
    let shell = gate.shell.clone();
    let input = gate.cx.update(|_, cx| {
        let composer = shell.read(cx).conversation_composer(cx);
        composer.read(cx).input.clone()
    });
    gate.wait_beside_outcome(
        "a message stopped before it left is back in the composer",
        Duration::from_secs(60),
        |gate| {
            let draft = gate.cx.update(|_, cx| input.read(cx).text().to_string());
            match gate.copies(&tag) {
                0 if draft.contains(&tag) => Ok(()),
                shown => Err(format!("{shown} copies, the composer has {draft:?}")),
            }
        },
    )?;
    nothing_works(gate)?;
    gate.watch(3);
    nothing_works(gate)?;
    input.update(gate.cx, |input, cx| input.set_text("", cx));
    Ok(())
}

/// Send `text`, which holds `tag`, and press Stop while the computer stands
/// still, so no agent can have the message: the server ends it, or it had not
/// left this app. `recorded`: only once the server's record is here, which
/// leaves the server alone to end it. It keeps its place in the chat with
/// Retry, or is back in the composer, and nothing shows as working.
fn stopped_unclaimed(
    gate: &mut Gate,
    workspace: &str,
    tag: &str,
    text: &str,
    recorded: bool,
) -> Result<(), String> {
    gate.fault("pause-runtime", &[workspace])?;
    let stopped = stopped_while_paused(gate, tag, text, recorded);
    gate.fault("resume-runtime", &[workspace])?;
    stopped?;
    gate.watch(3);
    nothing_works(gate)
}

fn stopped_while_paused(
    gate: &mut Gate,
    tag: &str,
    text: &str,
    recorded: bool,
) -> Result<(), String> {
    gate.send(text)?;
    if recorded {
        gate.wait_beside_outcome(
            "the server has the message, and no agent does",
            Duration::from_secs(15),
            |gate| match gate.record(tag) {
                Some(record) if record.started_at.is_none() => Ok(()),
                record => Err(told(&record)),
            },
        )?;
    }
    press_stop(gate)?;
    let shell = gate.shell.clone();
    gate.wait_beside_outcome(
        "a message stopped before any agent had it stays once, as stopped, with Retry",
        Duration::from_secs(30),
        |gate| {
            let input = gate.cx.update(|_, cx| {
                let composer = shell.read(cx).conversation_composer(cx);
                composer.read(cx).input.clone()
            });
            let returned = gate.cx.update(|_, cx| input.read(cx).text().contains(tag));
            match (gate.copies(tag), gate.record(tag)) {
                (1, Some(record))
                    if !returned
                        && record.state == MessageState::Interrupted
                        && record.outcome_code.as_deref() == Some("stopped")
                        && record.can_retry =>
                {
                    Ok(())
                }
                // Stopped before it left this app.
                (0, _) if returned && !recorded => {
                    input.update(gate.cx, |input, cx| input.set_text("", cx));
                    gate.note("the stopped message was back in the composer");
                    Ok(())
                }
                (shown, seen) => Err(format!(
                    "{shown} copies, in the composer {returned}, {}",
                    told(&seen)
                )),
            }
        },
    )
}

fn after_stop_in_chat(gate: &mut Gate) -> Result<(), String> {
    on_chat(gate, Some(TEXT_ONLY_MODEL), |gate, workspace| {
        const COMMAND: &str = "sleep 600";
        let first = format!("stopped{}", team_intern::nonce());
        let how = gate.send(&format!(
            "{first}: Run the shell command `{COMMAND}` and then reply with the single word: slept."
        ))?;
        gate.note(format!("asked for a long task: {how}"));
        gate.running(COMMAND)?;
        press_stop(gate)?;
        let before = gate.prompts(&first)?.0;
        for word in ["onwards", "again"] {
            let tag = format!("after{}", team_intern::nonce());
            gate.ask_word(
                Reply {
                    to: &tag,
                    says: word,
                },
                "a message after Stop gets its reply",
            )?;
            let (requests, _) = gate.prompts(&tag)?;
            gate.expect(
                "the message after Stop went to the model once",
                requests == 1,
                format!("{requests} requests"),
            )?;
        }
        let again = gate.prompts(&first)?.0;
        gate.expect(
            "the stopped message did not run again",
            again == before,
            format!("{before} requests, then {again}"),
        )?;

        // Again, as soon as Stop shows: the agent of the last turn still runs
        // and may not have taken the message up.
        let early = format!("early{}", team_intern::nonce());
        gate.send(&format!(
            "{early}: Run the shell command `{COMMAND}` and then reply with the single word: slept."
        ))?;
        press_stop(gate)?;
        let shell = gate.shell.clone();
        let draft = gate.cx.update(|_, cx| {
            let composer = shell.read(cx).conversation_composer(cx);
            composer.read(cx).input.read(cx).text().to_string()
        });
        let tag = format!("after{}", team_intern::nonce());
        gate.ask_word(
            Reply {
                to: &tag,
                says: "further",
            },
            "a message after an early Stop gets its reply",
        )?;
        // Stop took nothing away: the message is back in the composer when it
        // had not left, else in its place, with Retry if no turn had begun.
        let (shown, record) = (gate.copies(&early), gate.record(&early));
        let kept = record.as_ref().is_some_and(|record| {
            record.started_at.is_some()
                || record.state == MessageState::Interrupted && record.can_retry
        });
        let seen = format!("draft {draft:?}, {shown} copies, {}", told(&record));
        gate.note(seen.clone());
        gate.expect(
            "Stop kept the text of the message it was pressed for",
            draft.contains(&early) || shown == 1 && kept,
            seen,
        )?;

        stops_before_the_turn(gate, workspace)?;
        let waits = format!("waits{}", team_intern::nonce());
        let text = format!("{waits}: reply with the single word: retried");
        stopped_unclaimed(gate, workspace, &waits, &text, true)?;
        gate.painted_as_stopped(&waits)?;
        let shell = gate.shell.clone();
        let front = gate
            .cx
            .update(|_, cx| shell.read(cx).chat(cx).front.cloud().cloned());
        let Some(front) = front else {
            return Err(gate.failure("the cloud chat is in front", "no cloud chat"));
        };
        owner_scenarios::reopen(gate, front)?;
        gate.painted_as_stopped(&waits)?;
        nothing_works(gate)?;
        let tag = format!("after{}", team_intern::nonce());
        gate.ask_word(
            Reply {
                to: &tag,
                says: "onwards",
            },
            "a message after that Stop gets its reply",
        )?;
        let ran = gate.prompts(&waits)?.0;
        gate.scroll_up_to(RETRY)?;
        gate.click(RETRY)?;
        gate.wait_asked(
            "Retry runs the stopped message, for the first time",
            &waits,
            ran + 1,
            Duration::from_secs(180),
            |gate| {
                let reply = Reply {
                    to: &waits,
                    says: "retried",
                };
                gate.reply_to(reply).map(drop)
            },
        )?;
        gate.expect(
            "the stopped message had not run",
            ran == 0,
            format!("{ran} requests"),
        )
    })
}

/// Press Stop once it shows, and see the turn end.
fn press_stop(gate: &mut Gate) -> Result<(), String> {
    only_press_stop(gate)?;
    nothing_works(gate)
}

fn only_press_stop(gate: &mut Gate) -> Result<(), String> {
    let shell = gate.shell.clone();
    gate.wait_beside_outcome("Stop shows", Duration::from_secs(15), |gate| {
        gate.cx.update(|_, cx| {
            let composer = shell.read(cx).conversation_composer(cx);
            composer.update(cx, |composer, cx| {
                if !composer.run_live(cx) {
                    return Err("nothing to stop".to_owned());
                }
                composer.interrupt_selected(cx);
                Ok(())
            })
        })
    })?;
    gate.note("pressed Stop");
    Ok(())
}

/// Nothing shows as working soon after Stop: no line and no Stop in the chat,
/// nothing on its tab or in the sidebar.
fn nothing_works(gate: &mut Gate) -> Result<(), String> {
    let shell = gate.shell.clone();
    gate.wait_beside_outcome(
        "nothing shows as working soon after Stop",
        // Shorter than the 15 s the line may wait for a reply: the turn
        // before this one has just finished, and must not hold it up.
        Duration::from_secs(3),
        |gate| {
            let (stop, row) = gate.cx.update(|_, cx| {
                let composer = shell.read(cx).conversation_composer(cx);
                let state = shell.read(cx).conversation_state(cx);
                let state = state.read(cx);
                let row = state
                    .selected_chat
                    .as_deref()
                    .map(|chat| state.indicator_for(chat, chrono::Utc::now()));
                (composer.read(cx).run_live(cx), row)
            });
            let screen = gate.screen();
            let busy = matches!(row, Some(Indicator::Working | Indicator::AwaitingInput));
            if screen.line == "none" && !stop && !busy {
                Ok(())
            } else {
                Err(format!("{}; Stop {stop}, the row {row:?}", screen.brief()))
            }
        },
    )
}

/// Flow 28: Stop in the middle of a long answer on Zuse credits. The model's
/// request is cut within seconds instead of running to its end, only what was
/// written until then is charged, and the next message is answered (ZUSE-328).
pub(super) fn stop_cuts_the_credit_request(gate: &mut Gate) -> Result<(), String> {
    on_chat(gate, Some(TEXT_ONLY_MODEL), |gate, _| {
        let tag = format!("long{}", team_intern::nonce());
        gate.fault("model", &["slow", "1"])?;
        let how = gate.send(&format!("{tag}: count for as long as you can"))?;
        gate.note(format!("asked for a long answer: {how}"));
        gate.wait_slow_answer(&tag, "the long answer is under way", 180, |answer| {
            answer["lines"].as_u64() >= Some(8) && answer["ended"].is_null()
        })?;
        press_stop(gate)?;
        gate.note("pressed Stop");
        let ended = gate.wait_slow_answer(&tag, "the model's request ends", 60, |answer| {
            !answer["ended"].is_null()
        })?;
        gate.expect(
            "Stop cut the model's request; it did not run to its end",
            ended["ended"] == "cut" && ended["lines"].as_u64() < Some(60),
            ended.to_string(),
        )?;
        let settled =
            gate.wait_slow_answer(&tag, "the server has closed the request", 30, |it| {
                it["state"] != "dispatching" && it["state"] != "streaming"
            })?;
        // Run to its end, the answer is 6000 tokens.
        let written = settled["outputTokens"].as_u64().unwrap_or_default();
        gate.expect(
            "what was written is charged at once, not the whole answer, and it was asked once",
            settled["state"] == "settled"
                && (1..500).contains(&written)
                && settled["chargedMicros"].as_u64() > Some(0)
                && settled["requests"] == 1,
            settled.to_string(),
        )?;
        let next = format!("next{}", team_intern::nonce());
        gate.ask_word(
            Reply {
                to: &next,
                says: "onwards",
            },
            "a message after Stop gets its reply",
        )
    })
}

impl Gate<'_> {
    /// Wait until the stack's reading of the slow answer to `tag` is `ready`.
    /// The stack is asked twice a second.
    fn wait_slow_answer(
        &mut self,
        tag: &str,
        expected: &str,
        seconds: u64,
        ready: impl Fn(&Value) -> bool,
    ) -> Result<Value, String> {
        let mut asked = Instant::now() - Duration::from_secs(1);
        let mut printed = String::new();
        self.wait(expected, Duration::from_secs(seconds), |gate| {
            if asked.elapsed() > Duration::from_millis(500) {
                printed = gate.fault("slow-answer", &[tag])?;
                asked = Instant::now();
            }
            let answer: Value = serde_json::from_str(&printed).unwrap_or_default();
            if ready(&answer) {
                Ok(answer)
            } else {
                Err(printed.clone())
            }
        })
    }
}
