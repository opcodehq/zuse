//! Flows 18-22: what a person sees when something under the chat breaks, and
//! 23, a question of the built-in agent, whose model is scripted here. Each
//! breaks it through the target's fault switches ([`Gate::fault`]), so they run
//! on the local stack; the other two breakages are everyday flows: a computer
//! asleep under a waiting question (15) and a server restart (3 and 9).
use super::cloud_chat;
use super::team_intern;
use super::*;

/// The scripted credit models (`services.py`, `CREDIT_MODELS`): only the
/// second views images.
const TEXT_ONLY_MODEL: &str = "managed/scripted-text";
/// What a model that stopped responding reads as.
const STOPPED: &str = "The model stopped responding. Try again.";

impl Gate<'_> {
    /// Skip a flow whose target cannot break anything, before it starts one.
    fn needs_faults(&mut self) -> Result<(), String> {
        self.fault("prompts", &["none"]).map(drop)
    }

    /// How often a model was given a message holding `text`, and how many
    /// images came with it.
    fn prompts(&mut self, text: &str) -> Result<(u64, u64), String> {
        let printed = self.fault("prompts", &[text])?;
        let counted: Value = serde_json::from_str(&printed).unwrap_or_default();
        match (counted["requests"].as_u64(), counted["images"].as_u64()) {
            (Some(requests), Some(images)) => Ok((requests, images)),
            _ => Err(self.failure("the stack counts the model's requests", &printed)),
        }
    }

    /// How often the conversation shows a message of the user holding `text`.
    fn copies(&mut self, text: &str) -> usize {
        let sent = self.sent();
        sent.iter().filter(|sent| sent.text.contains(text)).count()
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
        let how = self.send(&format!("{tag}: reply with the single word: {word}"))?;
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

/// Flow 18: the runtime dies while a turn runs, and a message is sent before
/// it is back. The running turn's message stays, once; the new one is
/// delivered to the model exactly once and answered.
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
        gate.ask_word(
            Reply {
                to: &second,
                says: "recovered",
            },
            "the message sent while the runtime was down gets its reply",
        )?;
        // A second copy or a second run shows shortly after.
        let until = Instant::now() + Duration::from_secs(20);
        while Instant::now() < until {
            gate.tick();
        }
        let (shown_first, shown_second) = (gate.copies(&first), gate.copies(&second));
        let (ran_first, _) = gate.prompts(&first)?;
        let (ran_second, _) = gate.prompts(&second)?;
        let shown = gate.screen().brief();
        gate.note(format!(
            "the interrupted message ran {ran_first} times; {shown}"
        ));
        gate.expect(
            "both messages are in the conversation once",
            shown_first == 1 && shown_second == 1,
            format!("{shown_first} copies of the first, {shown_second} of the second"),
        )?;
        gate.expect(
            "the message sent while the runtime was down reached the model exactly once",
            ran_second == 1,
            format!("{ran_second} times"),
        )?;
        gate.clean("the restart of the runtime")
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
