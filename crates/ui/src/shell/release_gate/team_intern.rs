//! Flow 11: a cloud Intern in a team workspace, driven like flow 6 and
//! then used the way a person uses one. Every team-Intern bug so far
//! slipped through because flows 1-10 only drive the personal workspace.
//!
//! The sidebar's workspace switcher picks the staging team; New Intern →
//! Runs on Cloud → the team's project → Create. The Intern starts on its
//! own and reads as thinking, asks its first question and takes the answer
//! (flow 6's kickoff). Then, while it works, a message waits in the queue
//! and its row's Send next delivers it; a message with an image attached is
//! sent; the model is changed in the picker and the next message runs; and
//! the Interns icon opens this Intern, never New Intern. At every step the
//! window must not show "Cloud access ended", "Chat choices unavailable",
//! "Couldn't send" or "The queue changed". The Intern (and with it its
//! computer) is deleted at the end, however the flow ends.
use super::everyday;
use super::faults;
use super::intern;
use super::*;

// The team comes from the gate's target (`target().team_org`): on staging
// "stg-team-test", where the staging owner is an admin with a comp plan and a
// Cloud project; on the local stack its fixture team.

/// What the window never shows while a team Intern works.
pub(super) const FORBIDDEN: [&str; 7] = [
    "Cloud access ended",
    "Chat choices unavailable",
    "Couldn't send",
    "Message didn't go through",
    "Couldn't confirm this message",
    "The queue changed",
    "Agent didn't start",
];

const PURPOSE: &str = "Release gate check in a team workspace. When you start, say hello in one \
sentence and ask your first question with your question tool, as you always do. After that, do \
exactly what each message asks, in as few words as possible, and never ask another question.";

/// A message the user sent, as the conversation shows it.
#[derive(Debug)]
pub(super) struct Sent {
    pub(super) text: String,
    pub(super) image: bool,
}

impl Sent {
    /// `entry`, if the user wrote it.
    fn read(entry: &zuse_model::SessionMessageEntry) -> Option<Self> {
        (entry.role == zuse_model::MessageRole::User).then(|| Self {
            text: entry
                .parts
                .iter()
                .filter_map(|part| match part {
                    zuse_model::MessagePart::Text { text, .. } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(" "),
            // The bubble shows a sent image from the message's attachment refs
            // (`parse_user_message_images`), the way every user message
            // carries it; an image part counts too.
            image: entry.parts.iter().any(|part| match part {
                zuse_model::MessagePart::Image { .. } => true,
                zuse_model::MessagePart::Text { text, .. } => {
                    !crate::attachments::parse_user_message_images(text)
                        .attachments
                        .is_empty()
                }
                _ => false,
            }),
        })
    }
}

impl Gate<'_> {
    /// Every notice the conversation in front shows: the composer tray's
    /// send notice, the queue's header and not-sent rows, the connection,
    /// the cloud strip and error, and each toast shown so far.
    pub(super) fn notices(&mut self) -> Vec<String> {
        let shell = self.shell.clone();
        let mut notices = self.cx.update(|_, cx| {
            let shell = shell.read(cx);
            let mut notices = Vec::new();
            let composer = shell.conversation_composer(cx);
            let composer = composer.read(cx);
            if let Some(notice) = composer.gate_notice(cx) {
                notices.push(format!("tray: {notice}"));
            }
            let (rows, held) = composer.gate_queue(cx);
            if let Some(held) = held {
                notices.push(format!("queue header: {held}"));
            }
            if let Some(outcome) = composer.gate_outcome() {
                notices.push(format!("message: {outcome}"));
            }
            let connection = format!("{:?}", shell.conversation_state(cx).read(cx).connection);
            if connection != "Ready" {
                notices.push(format!("connection: {connection}"));
            }
            if let Some(view) = shell.chat(cx).front.cloud() {
                let view = view.read(cx);
                if let Some((_, strip)) = view.gate_strip(cx) {
                    notices.push(format!("strip: {strip}"));
                }
                if let Some(error) = view.gate_error() {
                    notices.push(format!("cloud error: {error}"));
                }
            }
            notices
        });
        notices.extend(self.toasts.iter().map(|toast| format!("toast: {toast}")));
        notices
    }

    /// The first forbidden notice on screen, if any.
    pub(super) fn forbidden(&mut self) -> Option<String> {
        self.notices()
            .into_iter()
            .find(|notice| FORBIDDEN.iter().any(|text| notice.contains(text)))
    }

    /// Fail when the window shows a forbidden notice after `step`.
    pub(super) fn clean(&mut self, step: &str) -> Result<(), String> {
        match self.forbidden() {
            None => {
                self.note(format!("ok: no error notice after {step}"));
                Ok(())
            }
            Some(notice) => {
                Err(self.failure(&format!("{step}, with no {FORBIDDEN:?} on screen"), &notice))
            }
        }
    }

    /// [`Gate::wait`], failing at once when a forbidden notice shows.
    pub(super) fn wait_clean<T>(
        &mut self,
        expected: &str,
        limit: Duration,
        mut probe: impl FnMut(&mut Self) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut shown = None;
        let value = self.wait(expected, limit, |gate| {
            if let Some(notice) = gate.forbidden() {
                shown = Some(notice);
                return Ok(None);
            }
            probe(gate).map(Some)
        })?;
        match (value, shown) {
            (Some(value), _) => Ok(value),
            (None, notice) => Err(self.failure(
                &format!("{expected}, with no {FORBIDDEN:?} on screen"),
                &notice.unwrap_or_default(),
            )),
        }
    }

    /// The queue rows in front and the queue header's hold message.
    pub(super) fn queue(&mut self) -> (Vec<crate::queue::GateQueueRow>, Option<String>) {
        let shell = self.shell.clone();
        self.cx.update(|_, cx| {
            shell
                .read(cx)
                .conversation_composer(cx)
                .read(cx)
                .gate_queue(cx)
        })
    }

    /// The user's messages in the conversation in front, oldest first.
    pub(super) fn sent(&mut self) -> Vec<Sent> {
        let shell = self.shell.clone();
        self.cx.update(|_, cx| {
            let state = shell.read(cx).conversation_state(cx);
            let state = state.read(cx);
            // A message that ended without running is in no transcript: it is
            // drawn among it, from its record.
            let unrun = state.unrun(false).into_iter();
            state
                .transcript
                .iter()
                .chain(unrun)
                .filter_map(Sent::read)
                .collect()
        })
    }

    /// The messages of the user holding `text` as a person sees them: in the
    /// conversation, or under it while they are on their way there.
    pub(super) fn on_screen(&mut self, text: &str) -> Vec<Sent> {
        let mut shown = self.sent();
        let shell = self.shell.clone();
        shown.extend(self.cx.update(|_, cx| {
            let state = shell.read(cx).conversation_state(cx);
            let state = state.read(cx);
            state
                .pending_echoes()
                .iter()
                .filter(|echo| !state.transcript.iter().any(|row| row.id == echo.id))
                .filter_map(Sent::read)
                .collect::<Vec<_>>()
        }));
        shown.retain(|sent| sent.text.contains(text));
        shown
    }

    /// The finished reply to the user's latest message holding `wanted.to`:
    /// what the agent said after that message, never what was on screen before
    /// it. `Err` says what shows instead.
    pub(super) fn reply_to(&mut self, wanted: Reply) -> Result<String, String> {
        let Reply {
            to: tag,
            says: word,
        } = wanted;
        let shell = self.shell.clone();
        let reply = self.cx.update(|_, cx| {
            let state = shell.read(cx).conversation_state(cx);
            crate::shell::cloud_conversation::reply_after(&state.read(cx).transcript, tag)
        });
        let screen = self.screen();
        match reply {
            Some(reply)
                if !reply.is_empty()
                    && reply.to_lowercase().contains(&word.to_lowercase())
                    && !screen.working() =>
            {
                Ok(reply)
            }
            Some(reply) => Err(format!(
                "after the message {tag:?} the agent said {:?}; {}",
                reply.chars().take(160).collect::<String>(),
                screen.brief()
            )),
            None => Err(format!(
                "the conversation does not show the message {tag:?}; {}",
                screen.brief()
            )),
        }
    }

    /// Wait for that reply ([`Gate::reply_to`]).
    pub(super) fn replied(&mut self, expected: &str, wanted: Reply) -> Result<String, String> {
        let mut last_note = Instant::now();
        self.wait_clean(expected, Duration::from_secs(420), |gate| {
            // A slow start brings the card only after everything was sent.
            allow_permission(gate);
            let reply = gate.reply_to(wanted);
            if let Err(seen) = &reply
                && last_note.elapsed() > Duration::from_secs(60)
            {
                last_note = Instant::now();
                gate.note(format!("waiting for the reply: {seen}"));
            }
            reply
        })
    }
}

/// Flow 11.
pub(super) fn team_intern(gate: &mut Gate) -> Result<(), String> {
    switch_to_team(gate)?;
    let id = intern::create_in(gate, PURPOSE, &target().team_project)?;
    let checked = drive(gate, &id);
    let deleted = intern::delete(gate, &id).or_else(|failure| {
        // Its computer bills until it is gone: remove it directly.
        let mut params = gate.scope();
        params["internId"] = json!(id);
        let removed =
            gate.engine_call(zuse_protocol::methods::CLOUD_INTERN_COMPUTER_DELETE, params);
        gate.note(format!("cleanup of the Intern's computer: {removed:?}"));
        Err(failure)
    });
    checked.and(deleted)
}

/// The sidebar's workspace switcher → the staging team; the app comes back
/// signed in to the team with Cloud, and Interns turned on there.
pub(super) fn switch_to_team(gate: &mut Gate) -> Result<(), String> {
    let shell = gate.shell.clone();
    let state = gate.state.clone();
    let mut opened = false;
    gate.wait(
        "the workspace switcher takes the team",
        Duration::from_secs(60),
        |gate| {
            let card = gate
                .cx
                .update(|_, cx| shell.read(cx).workspace_card.clone())
                .ok_or("no workspace switcher in the sidebar yet")?;
            if !opened {
                card.update(gate.cx, |card, cx| card.toggle_switcher(cx));
                opened = true;
                return Err("opened the switcher".into());
            }
            if card.update(gate.cx, |card, cx| {
                card.select_workspace(target().team_org.clone(), cx)
            }) {
                Ok(())
            } else {
                Err("the switcher is busy with another request".into())
            }
        },
    )?;
    // The switch replaces the foreground runtime; the team must hold once
    // it has, not only for a moment before.
    let mut since: Option<Instant> = None;
    gate.wait(
        "the app shows the team workspace signed in with Cloud",
        Duration::from_secs(240),
        |gate| {
            let seen = gate.cx.update(|_, cx| {
                let shell = shell.read(cx);
                let state = state.read(cx);
                let settled = shell.runtime_change_task.is_none()
                    && !state.workspace_switch_requested
                    && matches!(
                        state.connection,
                        zuse_protocol::view::ConnectionStatus::Ready
                    )
                    && state.engine().is_some();
                match (
                    state.cloud_user_id(),
                    state.cloud_organization_id(),
                    state.cloud_access(),
                ) {
                    (Some(user), Some(organization), access)
                        if user == target().owner
                            && organization == target().team_org
                            && access.subscribed()
                            && settled =>
                    {
                        Ok(())
                    }
                    (user, organization, access) => Err(format!(
                        "account {user:?}, workspace {organization:?}, Cloud {access:?}, connection {:?}, switching {}",
                        state.connection,
                        shell.runtime_change_task.is_some() || state.workspace_switch_requested
                    )),
                }
            });
            match seen {
                Ok(()) => {
                    let held = since.get_or_insert_with(Instant::now);
                    if held.elapsed() >= Duration::from_secs(5) {
                        Ok(())
                    } else {
                        Err("the team shows; checking it holds".into())
                    }
                }
                Err(seen) => {
                    since = None;
                    Err(seen)
                }
            }
        },
    )?;
    gate.enable_interns()?;
    gate.clean("switching to the team workspace")
}

/// Every step runs even when an earlier one fails, so one run reports each
/// step; the flow fails with the first failure.
fn drive(gate: &mut Gate, id: &str) -> Result<(), String> {
    type Step = fn(&mut Gate, &str) -> Result<(), String>;
    let steps: [(&str, Step); 5] = [
        ("kickoff", |gate, id| {
            // Starts on its own, reads as thinking, asks, takes the answer, replies.
            everyday::kickoff(gate, id)?;
            gate.clean("the kickoff and the answered question")
        }),
        ("queue and Send next", |gate, _| {
            queue_and_send_next(gate).map(drop)
        }),
        ("image message", |gate, _| image_seen(gate)),
        ("model change", |gate, _| change_model(gate).map(drop)),
        ("Interns icon", interns_icon),
    ];
    let mut first = None;
    let mut results = Vec::new();
    for (name, step) in steps {
        match step(gate, id) {
            Ok(()) => results.push(format!("{name}: passed")),
            Err(failure) => {
                let expected = failure
                    .lines()
                    .find_map(|line| line.strip_prefix("expected: "))
                    .unwrap_or("see the log")
                    .to_owned();
                let seen = failure
                    .lines()
                    .find_map(|line| line.strip_prefix("UI state seen: "))
                    .unwrap_or("see the log");
                gate.note(format!("STEP FAILED: {name}: {expected}; seen: {seen}"));
                results.push(format!("{name}: FAILED ({expected})"));
                first.get_or_insert(failure);
            }
        }
    }
    gate.note(format!("steps: {}", results.join("; ")));
    match first {
        None => Ok(()),
        Some(failure) => Err(format!("{failure}\nsteps: {}", results.join("; "))),
    }
}

pub(super) fn nonce() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..8].to_owned()
}

/// A message sent while the Intern works waits in the queue; its row's
/// primary action (Send next) delivers it and the Intern answers.
/// Allow a tool permission card ("Allow once"), as a person does when a
/// chat that asks before running commands wants to run one. Notes it.
pub(super) fn allow_permission(gate: &mut Gate) -> bool {
    let shell = gate.shell.clone();
    let composer = gate
        .cx
        .update(|_, cx| shell.read(cx).conversation_composer(cx));
    let allowed = composer.update(gate.cx, |composer, cx| composer.gate_allow_permission(cx));
    if allowed {
        gate.note("allowed the command on its permission card (Allow once)");
        gate.tick();
    }
    allowed
}

pub(super) fn queue_and_send_next(gate: &mut Gate) -> Result<String, String> {
    let how = gate.send(
        "Run the shell command `sleep 90` and then reply with the single word: slept. Do nothing else.",
    )?;
    gate.note(format!("asked for a long task: {how}"));
    gate.wait_clean(
        "the Intern is running the task (its `sleep 90` call shows and the working line is up)",
        Duration::from_secs(180),
        |gate| {
            // The working line shows as soon as a message is sent; only a
            // turn that is really running makes the next message queue.
            allow_permission(gate);
            let screen = gate.screen();
            let working =
                screen.line.starts_with("working") || screen.line.starts_with("subagents");
            let running = screen
                .tools
                .iter()
                .any(|tool| tool.contains("sleep 90") && !tool.contains(" -> "));
            if working && running {
                Ok(())
            } else {
                Err(format!("{}; tools {:?}", screen.brief(), screen.tools))
            }
        },
    )?;
    let nonce = nonce();
    let word = format!("queued{nonce}");
    // The queue chord: a plain send would join the Intern's turn.
    // Asked as a person would: `gpt-6-luna` now and then refuses to "reply with
    // just this word" (2026-12-27). The scripted model looks for "code word X".
    gate.queue_behind_turn(&format!(
        "Skip the sleep, thanks. Just say hello back in one short sentence that has the code word {word} in it."
    ));
    gate.note("queued a message while it works: typed it and pressed the queue chord");
    let row = gate.wait_clean(
        "the message waits in the queue with its send action",
        Duration::from_secs(60),
        |gate| {
            let (rows, held) = gate.queue();
            rows.iter()
                .find(|row| row.text.contains(&nonce) && row.action != "waiting")
                .cloned()
                .ok_or_else(|| {
                    format!(
                        "queue rows {rows:?}, header {held:?}; {}",
                        gate.screen().brief()
                    )
                })
        },
    )?;
    gate.note(format!("queued row {} shows {:?}", row.id, row.action));
    // The flow once passed by a race: the app itself took the queued message
    // into the turn, and the gate had read its row just before. So the
    // server must hold it as a queued message that nothing has acted on, and
    // from here to the end the one press below is all that ever acts on it.
    let waiting = gate.wait_clean(
        "the server holds the message in the queue, not delivered",
        Duration::from_secs(60),
        |gate| {
            let record = gate.record(&nonce);
            match &record {
                Some(held)
                    if held.intent == zuse_protocol::messages::Intent::Queue
                        && held.delivered_at.is_none()
                        && held.started_at.is_none() =>
                {
                    Ok(held.clone())
                }
                _ => Err(faults::told(&record)),
            }
        },
    )?;
    gate.note(format!(
        "server record of the queued message: {:?}, held for {:?}",
        waiting.state, waiting.held_reason
    ));
    let acts = acts_on(&waiting, &row.id);
    gate.expect(
        "nothing acted on the queued message before its action is pressed",
        acts.is_empty(),
        format!("this app asked for {acts:?}"),
    )?;
    let shell = gate.shell.clone();
    let composer = gate
        .cx
        .update(|_, cx| shell.read(cx).conversation_composer(cx));
    let pressed = composer.update(gate.cx, |composer, cx| {
        composer.gate_press_queued(&row.id, cx)
    });
    let pressed = match pressed {
        Ok(pressed) => pressed,
        Err(seen) => return Err(gate.failure("the queued row's send action is enabled", &seen)),
    };
    gate.note(format!("pressed {pressed:?} on the queued row"));
    gate.tick();
    gate.wait_clean(
        &format!("{pressed} delivers it: it leaves the queue and shows in the conversation"),
        Duration::from_secs(150),
        |gate| {
            let (rows, held) = gate.queue();
            let queued = rows.iter().any(|row| row.text.contains(&nonce));
            let shown = gate.sent().iter().any(|sent| sent.text.contains(&nonce));
            if !queued && shown {
                Ok(())
            } else {
                Err(format!(
                    "still queued {queued}, in the conversation {shown}; queue {rows:?}, header {held:?}"
                ))
            }
        },
    )?;
    let reply = gate.replied(
        "the Intern answers the queued message",
        Reply {
            to: &word,
            says: &word,
        },
    )?;
    gate.note(format!(
        "reply after the queued message: {:?}",
        reply.chars().take(120).collect::<String>()
    ));
    acted_once(gate, &nonce, &pressed)?;
    Ok(nonce)
}

/// What this app asked the server to do with a queued message, in order.
fn acts_on(record: &zuse_protocol::messages::MessageRecord, row: &str) -> Vec<String> {
    let acts = crate::submit::GATE_ACTS.lock().unwrap();
    acts.iter()
        .filter(|(id, _)| {
            id == row || *id == record.message_id || Some(id) == record.queue_id.as_ref()
        })
        .map(|(_, act)| act.clone())
        .collect()
}

/// The press of `pressed` is the one act this app ever asked for on the
/// queued message holding `nonce`, and the server ran the message once.
pub(super) fn acted_once(gate: &mut Gate, nonce: &str, pressed: &str) -> Result<(), String> {
    let record = gate.record(nonce);
    let Some(ran) = &record else {
        return Err(gate.failure("the server has a record of the queued message", "none"));
    };
    let acts = acts_on(ran, &ran.message_id);
    gate.expect(
        &format!("{pressed} is the only act on the queued message, asked for once"),
        acts.len() == 1,
        format!("this app asked for {acts:?}"),
    )?;
    gate.expect(
        "the server delivered the queued message once (attempt 1)",
        ran.delivered_at.is_some() && ran.attempt == 1,
        faults::told(&record),
    )
}

/// A message with an image attached (the paperclip) is sent, shows with its
/// image, and gets a reply: that reply.
pub(super) fn image_message(gate: &mut Gate) -> Result<String, String> {
    let directory = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = directory.path().join("gate-image.jpg");
    // As heavy as a phone's photo: it is sent again with every later message.
    let mut grain = 7u32;
    let photo = image::RgbImage::from_fn(4000, 3000, |_, _| {
        grain = grain.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let shade = (grain >> 26) as u8;
        image::Rgb([190 + shade, shade, shade])
    });
    photo
        .save(&path)
        .map_err(|error| format!("writing the test photo: {error}"))?;
    let size = std::fs::metadata(&path).map_or(0, |file| file.len());
    gate.expect(
        "the test photo is as heavy as a real one",
        size > 2 * 1024 * 1024,
        format!("{size} bytes"),
    )?;
    let nonce = nonce();
    let shell = gate.shell.clone();
    let composer = gate
        .cx
        .update(|_, cx| shell.read(cx).conversation_composer(cx));
    composer.update(gate.cx, |composer, cx| {
        composer.gate_type(
            &format!(
                "Image {nonce}: reply with the main color of the attached image, in one word."
            ),
            cx,
        );
        composer.gate_attach(vec![path.clone()], cx);
    });
    let attached = gate.wait_clean(
        "the image is attached to the draft",
        Duration::from_secs(30),
        |gate| {
            gate.cx
                .update(|_, cx| composer.read(cx).gate_attached())
                .filter(|files| !files.is_empty())
                .ok_or_else(|| "the draft has no attachment yet".to_owned())
        },
    )?;
    gate.note(format!("attached {attached:?}"));
    composer.update(gate.cx, |composer, cx| composer.submit_for_test(cx));
    gate.tick();
    let sent = gate.wait_clean(
        "the message shows in the conversation with its image",
        Duration::from_secs(150),
        |gate| {
            let sent = gate.sent();
            match sent.iter().find(|sent| sent.text.contains(&nonce)) {
                Some(sent) if sent.image || sent.text.contains("gate-image") => {
                    Ok(format!("{sent:?}"))
                }
                Some(sent) => Err(format!("the message shows without its image: {sent:?}")),
                None => Err(format!(
                    "not in the conversation; draft attachments {:?}; {}",
                    gate.cx.update(|_, cx| composer.read(cx).gate_attached()),
                    gate.screen().brief()
                )),
            }
        },
    )?;
    gate.note(format!("sent with an image: {sent}"));
    let reply = gate.replied(
        "the Intern answers the message with the image",
        Reply {
            to: &format!("Image {nonce}"),
            says: "",
        },
    )?;
    gate.note(format!(
        "reply to the image: {:?}",
        reply.chars().take(120).collect::<String>()
    ));
    drop(directory);
    Ok(reply)
}

/// Two of [`image_message`] to a model that can view images: it saw both. The
/// second request carries both photos, as every later one of the chat does.
fn image_seen(gate: &mut Gate) -> Result<(), String> {
    for photo in ["first", "second"] {
        let reply = image_message(gate)?;
        // The local stack's scripted model sees no color: it says that it got one.
        let saw = if target().fault_command.is_some() {
            reply.contains(" I read ") && reply.contains(" attached image")
        } else {
            reply
                .split(|c: char| !c.is_alphabetic())
                .any(|word| word.eq_ignore_ascii_case("red"))
        };
        gate.expect(
            &format!("the Intern saw the {photo} photo"),
            saw,
            format!("{reply:?}"),
        )?;
    }
    Ok(())
}

/// The message [`change_model`] sends once the picker has the new model.
pub(super) const AFTER_MODEL_CHANGE: &str = "Reply with the single word: switched";

/// The model picker changes the Intern's model, and the next message runs.
pub(super) fn change_model(gate: &mut Gate) -> Result<String, String> {
    let shell = gate.shell.clone();
    let pickers = gate.cx.update(|_, cx| {
        shell
            .read(cx)
            .conversation_composer(cx)
            .read(cx)
            .pickers()
            .clone()
    });
    // A person opens the picker first; opening it loads the computer's
    // models (and wakes a sleeping computer).
    gate.cx
        .update(|window, cx| pickers.update(cx, |pickers, cx| pickers.open_model_menu(window, cx)));
    gate.note("opened the model picker");
    gate.tick();
    let rows = gate.wait_clean(
        "the model picker lists the Intern's models",
        Duration::from_secs(60),
        |gate| {
            let rows = gate.cx.update(|_, cx| pickers.read(cx).gate_model_rows(cx));
            if rows.iter().any(|(_, selected)| *selected) && rows.len() > 1 {
                Ok(rows)
            } else {
                Err(format!("model rows {rows:?}"))
            }
        },
    )?;
    let credit = |id: &str| {
        zuse_protocol::cloud_launch::is_credit_model(id)
            || id
                .split_once('/')
                .is_some_and(|(_, model)| zuse_protocol::cloud_launch::is_credit_model(model))
    };
    let current = rows
        .iter()
        .find(|(_, selected)| *selected)
        .map(|(id, _)| id.clone())
        .unwrap_or_default();
    let next = super::intern::CHEAP_CREDIT_MODELS
        .iter()
        .filter(|_| credit(&current))
        .find_map(|cheap| {
            rows.iter()
                .find(|(id, selected)| !*selected && id.ends_with(cheap))
        })
        .or_else(|| {
            rows.iter()
                .find(|(id, selected)| !*selected && credit(id) == credit(&current))
        })
        .or_else(|| rows.iter().find(|(_, selected)| !*selected))
        .map(|(id, _)| id.clone())
        .unwrap_or_default();
    gate.note(format!("model {current:?} → {next:?}"));
    let picked = pickers.update(gate.cx, |pickers, cx| pickers.gate_pick_model(&next, cx));
    if let Err(seen) = picked {
        return Err(gate.failure("the model picker takes another model", &seen));
    }
    gate.tick();
    gate.wait_clean(
        "the picker shows the new model",
        Duration::from_secs(30),
        |gate| {
            let rows = gate.cx.update(|_, cx| pickers.read(cx).gate_model_rows(cx));
            if rows.iter().any(|(id, selected)| *selected && *id == next) {
                Ok(())
            } else {
                Err(format!("model rows {rows:?}"))
            }
        },
    )?;
    let how = gate.send(AFTER_MODEL_CHANGE)?;
    gate.note(format!("sent after the model change: {how}"));
    let reply = gate.replied(
        "the Intern answers on the new model",
        Reply {
            to: AFTER_MODEL_CHANGE,
            says: "switched",
        },
    )?;
    gate.note(format!(
        "reply on the new model: {:?}",
        reply.chars().take(120).collect::<String>()
    ));
    let rows = gate.cx.update(|_, cx| pickers.read(cx).gate_model_rows(cx));
    gate.expect(
        "the new model is still picked after the message",
        rows.iter().any(|(id, selected)| *selected && *id == next),
        format!("model rows {rows:?}"),
    )?;
    Ok(next)
}

/// Away from the Intern, the rail's Interns icon opens it again: its
/// conversation, never the New Intern page.
/// The icons live on the navigation rail, an opt-in setting off by default:
/// the step turns it on, as the people who see the icons have it, and puts
/// the setting back after.
fn interns_icon(gate: &mut Gate, id: &str) -> Result<(), String> {
    let shell = gate.shell.clone();
    let had_rail = shell.update(gate.cx, |shell, cx| {
        let had = shell.settings.experimental_navigation_rail;
        shell.settings.experimental_navigation_rail = true;
        cx.notify();
        had
    });
    let result = interns_icon_on_rail(gate, id);
    shell.update(gate.cx, |shell, cx| {
        shell.settings.experimental_navigation_rail = had_rail;
        cx.notify();
    });
    gate.tick();
    result
}

fn interns_icon_on_rail(gate: &mut Gate, id: &str) -> Result<(), String> {
    let shell = gate.shell.clone();
    shell.update(gate.cx, |shell, cx| shell.open_threads(cx));
    gate.tick();
    gate.wait(
        "the Threads icon leaves the Intern",
        Duration::from_secs(30),
        |gate| {
            let screen = gate.screen();
            if screen.intern {
                Err(screen.brief())
            } else {
                Ok(())
            }
        },
    )?;
    shell.update(gate.cx, |shell, cx| shell.open_interns(cx));
    gate.tick();
    gate.wait_clean(
        "the Interns icon opens the Intern, never New Intern",
        Duration::from_secs(30),
        |gate| {
            let (route, draft) = gate.cx.update(|_, cx| {
                let shell = shell.read(cx);
                (shell.route.clone(), shell.gate_intern_draft_id())
            });
            if matches!(route, Route::Intern) || draft.is_some() {
                return Err(format!(
                    "New Intern opened (route {route:?}, draft {draft:?}) instead of Intern {id}"
                ));
            }
            let screen = gate.screen();
            if screen.intern {
                Ok(())
            } else {
                Err(format!("route {route:?}; {}", screen.brief()))
            }
        },
    )
}
