//! Flows 12-17: what the owner does every day with a cloud chat or a cloud
//! Intern, each a scenario that broke on staging or in production.
//!
//! 12. A cloud chat replies; the model picker takes another model; the next
//!     message runs, and the chat records the new model for its turn.
//! 13. The same on a personal cloud Intern, after its kickoff and question.
//! 14. A message steered (Cmd/Ctrl+Enter) into a running turn is delivered
//!     into that turn: never left queued, never "Not delivered".
//! 15. An Intern's question waits while its computer goes to sleep; the card
//!     is still there, the answer is accepted, the computer wakes and the
//!     Intern replies.
//! 16. With a cloud chat's computer asleep, the model picker lists its models
//!     (never an endless "Checking available agents…"), takes another one,
//!     and the next message runs on it.
//! 17. On a cloud Intern, a message queued behind a running turn goes with
//!     Send next exactly once, with no stale-revision notice.
//!
//! At every step the window must not show "Cloud access ended", "Chat
//! choices unavailable", "Couldn't send" or "The queue changed", and the
//! working line must never read Not delivered, Not sent or Refused. Each
//! flow deletes what it made (chat computer or Intern), however it ends.
use super::cloud_chat;
use super::everyday::{self, Screen};
use super::intern;
use super::team_intern;
use super::*;
use crate::shell::cloud_conversation::CloudConversation;

/// How long a sleeping computer may take to read as asleep, and to wake
/// (about two minutes on Boxd).
const SLEEP_LIMIT: Duration = Duration::from_secs(240);
const WAKE_LIMIT: Duration = Duration::from_secs(300);

const INTERN_PURPOSE: &str = "Release gate check. When you start, say hello in one sentence and \
ask your first question with your question tool, as you always do. After that, do exactly what \
each message asks, in as few words as possible, and never ask another question. Do not start any \
work of your own.";

/// The working line when it says a message did not go: Not delivered, Not
/// sent or Refused.
fn undelivered(screen: &Screen) -> Option<String> {
    ["NotDelivered", "NotSent", "Refused"]
        .iter()
        .any(|kind| screen.line.starts_with(kind))
        .then(|| screen.line.clone())
}

/// Two names of one model: equal, or one is the other behind its agent's
/// prefix (`managed/kimi-k2.6` and `kimi-k2.6`).
fn same_model(a: &str, b: &str) -> bool {
    a == b || a.ends_with(&format!("/{b}")) || b.ends_with(&format!("/{a}"))
}

impl Gate<'_> {
    /// The conversation in front and the model its computer records for it
    /// (the chat's run configuration, which each turn runs with).
    fn chat_model(&mut self) -> (Option<String>, Option<String>) {
        let shell = self.shell.clone();
        self.cx.update(|_, cx| {
            let state = shell.read(cx).conversation_state(cx);
            let state = state.read(cx);
            let chat = state.selected_chat.clone();
            let model = chat
                .as_deref()
                .and_then(|id| state.chats.iter().find(|row| row.id == id))
                .and_then(|row| row.config.as_ref())
                .and_then(|config| config.model.clone());
            (chat, model)
        })
    }

    /// Fail when the working line says the last message did not go, or a
    /// forbidden notice shows, after `step`.
    fn delivered(&mut self, step: &str) -> Result<(), String> {
        let screen = self.screen();
        if let Some(line) = undelivered(&screen) {
            return Err(self.failure(
                &format!("{step}, never Not delivered, Not sent or Refused"),
                &format!("working line {line}; {}", screen.brief()),
            ));
        }
        self.clean(step)
    }

    /// A notice that names a stale queue revision, if one shows.
    fn stale_revision(&mut self) -> Option<String> {
        self.notices().into_iter().find(|notice| {
            let notice = notice.to_lowercase();
            notice.contains("revision") || notice.contains("queue changed")
        })
    }

    /// Wait until the turn in front is really running the shell command
    /// `command`: its call shows with no output yet, and the working line is up.
    fn running(&mut self, command: &str) -> Result<(), String> {
        self.wait_clean(
            &format!("the agent is running the task (its `{command}` call shows and the working line is up)"),
            Duration::from_secs(180),
            |gate| {
                team_intern::allow_permission(gate);
                let screen = gate.screen();
                let running = screen
                    .tools
                    .iter()
                    .any(|tool| tool.contains(command) && !tool.contains(" -> "));
                if screen.working() && running {
                    Ok(())
                } else {
                    Err(format!("{}; tools {:?}", screen.brief(), screen.tools))
                }
            },
        )
    }

    /// Put the cloud computer `workspace` to sleep, as its idle timer does.
    fn sleep_computer(&mut self, workspace: &str) -> Result<(), String> {
        let mut params = self.scope();
        params["workspaceId"] = json!(workspace);
        params["commandId"] = json!(uuid::Uuid::new_v4().to_string());
        match self.engine_call(zuse_protocol::methods::CLOUD_PAUSE, params) {
            Ok(value) => {
                self.note(format!(
                    "asked computer {workspace} to sleep: state {}",
                    value["workspace"]["state"]
                ));
                Ok(())
            }
            Err(error) => Err(self.failure(
                "the computer accepts going to sleep",
                &format!("CloudPause {workspace}: {error}"),
            )),
        }
    }
}

/// Delete the Intern; when that fails, remove its computer directly (it
/// bills until it is gone) and keep the failure.
fn delete_intern(gate: &mut Gate, id: &str) -> Result<(), String> {
    intern::delete(gate, id).or_else(|failure| {
        let mut params = gate.scope();
        params["internId"] = json!(id);
        let removed =
            gate.engine_call(zuse_protocol::methods::CLOUD_INTERN_COMPUTER_DELETE, params);
        gate.note(format!("cleanup of the Intern's computer: {removed:?}"));
        Err(failure)
    })
}

/// Run `body` on a new cloud chat that has replied once, then delete its
/// computer, keeping the body's failure first.
fn on_cloud_chat(
    gate: &mut Gate,
    body: impl FnOnce(&mut Gate, &Entity<CloudConversation>) -> Result<(), String>,
) -> Result<(), String> {
    let chat = cloud_chat::start_cloud_chat(gate)?;
    let checked = body(gate, &chat);
    let deleted = cloud_chat::delete_cloud_chat(gate, &chat);
    checked.and(deleted)
}

/// The picker takes another model, the next message gets a reply with no
/// refusal, and the chat records the new model for that turn.
fn model_change(gate: &mut Gate) -> Result<(), String> {
    let (chat, before) = gate.chat_model();
    gate.note(format!(
        "chat {chat:?} records model {before:?} before the change"
    ));
    let next = team_intern::change_model(gate)?;
    gate.delivered("the message after the model change")?;
    let recorded = gate.wait_clean(
        "the turn after the change ran on the new model (the chat records it)",
        Duration::from_secs(60),
        |gate| {
            let (chat, model) = gate.chat_model();
            match model {
                Some(model) if same_model(&model, &next) => Ok(model),
                model => Err(format!(
                    "chat {chat:?} records model {model:?}; picked {next:?}; before the change {before:?}"
                )),
            }
        },
    )?;
    gate.note(format!("the chat records {recorded:?} for the new turn"));
    Ok(())
}

/// Flow 12.
pub(super) fn cloud_chat_model_change(gate: &mut Gate) -> Result<(), String> {
    on_cloud_chat(gate, |gate, _| {
        gate.delivered("the first reply")?;
        model_change(gate)
    })
}

/// Flow 13.
pub(super) fn intern_model_change(gate: &mut Gate) -> Result<(), String> {
    let id = intern::create(gate, INTERN_PURPOSE)?;
    let checked = everyday::kickoff(gate, &id)
        .and_then(|()| gate.delivered("the kickoff and the answered question"))
        .and_then(|()| model_change(gate));
    let deleted = delete_intern(gate, &id);
    checked.and(deleted)
}

/// Flow 14.
pub(super) fn steer_running_turn(gate: &mut Gate) -> Result<(), String> {
    on_cloud_chat(gate, |gate, _| steer(gate))
}

fn steer(gate: &mut Gate) -> Result<(), String> {
    const COMMAND: &str = "sleep 75";
    let before = gate.screen().assistant.join("\n");
    let how = gate.send(&format!(
        "Run the shell command `{COMMAND}` and then reply with the single word: slept. Do nothing else."
    ))?;
    gate.note(format!("asked for a long task: {how}"));
    gate.running(COMMAND)?;
    let code = format!("steer{}", team_intern::nonce());
    let shell = gate.shell.clone();
    let composer = gate
        .cx
        .update(|_, cx| shell.read(cx).conversation_composer(cx));
    composer.update(gate.cx, |composer, cx| {
        composer.gate_steer(
            &format!("Also write the code word {code} in your final reply."),
            cx,
        )
    });
    gate.note(format!(
        "steered {code} into the running turn (Cmd/Ctrl+Enter)"
    ));
    gate.tick();
    // Delivered: out of the queue and in the conversation. Whether the turn
    // was still running then tells a steer from a message that only went
    // once the turn was over.
    let outcome = gate.wait_clean(
        "the steer is delivered: it leaves the queue and shows in the conversation",
        Duration::from_secs(180),
        |gate| {
            let screen = gate.screen();
            if let Some(line) = undelivered(&screen) {
                return Ok(Err(format!("working line {line}; {}", screen.brief())));
            }
            let (rows, held) = gate.queue();
            if let Some(row) = rows
                .iter()
                .find(|row| row.text.contains(&code) && row.action.starts_with("Not sent"))
            {
                return Ok(Err(format!("queue row {:?}: {}", row.text, row.action)));
            }
            let queued = rows.iter().any(|row| row.text.contains(&code));
            let shown = gate.sent().iter().any(|sent| sent.text.contains(&code));
            if !queued && shown {
                let now = screen.assistant.join("\n");
                let finished_first = now
                    .strip_prefix(before.as_str())
                    .unwrap_or(&now)
                    .to_lowercase()
                    .contains("slept");
                Ok(Ok((screen.working(), finished_first)))
            } else {
                Err(format!(
                    "still queued {queued}, in the conversation {shown}; queue {rows:?}, header {held:?}; {}",
                    screen.brief()
                ))
            }
        },
    )?;
    let (working, finished_first) = match outcome {
        Ok(seen) => seen,
        Err(seen) => {
            return Err(gate.failure(
                "the steer is accepted (never Not delivered or Not sent)",
                &seen,
            ));
        }
    };
    gate.note(format!(
        "steer shown in the conversation; turn running then: {working}; turn had already replied: {finished_first}"
    ));
    let reply = gate.replied("the steered turn finishes with a reply", &before)?;
    let reflects = reply.contains(&code);
    gate.note(format!(
        "reply after the steer (has the code word: {reflects}): {:?}",
        reply.chars().take(160).collect::<String>()
    ));
    gate.delivered("the steered turn's reply")?;
    gate.expect(
        "the steer went into the running turn (shown while it ran, or its reply has the code word), not after it",
        !finished_first && (working || reflects),
        format!(
            "shown while the turn ran: {working}; the turn had replied before the steer showed: {finished_first}; reply has {code}: {reflects}"
        ),
    )
}

/// Flow 15.
pub(super) fn intern_answer_while_asleep(gate: &mut Gate) -> Result<(), String> {
    let id = intern::create(gate, INTERN_PURPOSE)?;
    let checked = answer_while_asleep(gate, &id);
    let deleted = delete_intern(gate, &id);
    checked.and(deleted)
}

fn answer_while_asleep(gate: &mut Gate, id: &str) -> Result<(), String> {
    let shell = gate.shell.clone();
    let state = gate.state.clone();
    everyday::ask(gate)?;
    let (workspace, coordinator, key) = gate.cx.update(|_, cx| {
        let state = state.read(cx);
        (
            state.cloud_intern_workspaces.get(id).cloned(),
            state
                .interns
                .iter()
                .find(|z| z.id == id)
                .map(|z| z.coordinator_chat_id.clone()),
            shell.read(cx).chat_surface.read(cx).front_computer_key(),
        )
    });
    let (Some(workspace), Some(coordinator)) = (workspace, coordinator) else {
        return Err(gate.failure(
            "the Intern lists its computer and its conversation",
            "missing from the app's Intern rows",
        ));
    };
    // Away from the Intern, as a person who leaves its question waiting.
    shell.update(gate.cx, |shell, cx| shell.open_threads(cx));
    gate.tick();
    gate.sleep_computer(&workspace)?;
    gate.wait("the Intern's computer goes to sleep", SLEEP_LIMIT, |gate| {
        gate.cx.update(
            |_, cx| match state.read(cx).cloud_intern_computer_status(id) {
                Some(zuse_protocol::interns::ComputerStatus::Asleep) => Ok(()),
                status => Err(format!("computer status {status:?}")),
            },
        )
    })?;
    // Back to the Intern, by its row: the question card still waits.
    let mut last_open = Instant::now() - Duration::from_secs(60);
    let asked = gate.wait_clean(
        "the sleeping Intern opens with its question card still waiting",
        Duration::from_secs(120),
        |gate| {
            if last_open.elapsed() > Duration::from_secs(15) {
                last_open = Instant::now();
                let coordinator = coordinator.clone();
                shell.update(gate.cx, |shell, cx| {
                    shell.open_intern_chat_on(&key, coordinator, cx)
                });
            }
            let screen = gate.screen();
            if screen.intern && screen.question.is_some() {
                Ok(screen)
            } else {
                Err(screen.brief())
            }
        },
    )?;
    let status = gate
        .cx
        .update(|_, cx| state.read(cx).cloud_intern_computer_status(id));
    gate.note(format!(
        "question {:?} on screen; computer {status:?}",
        asked.question.as_ref().map(|(q, _)| q)
    ));
    // The card takes the answer while the computer sleeps, the computer
    // wakes, and the Intern replies (`answer` waits for both).
    let reply = everyday::answer(gate, &asked, WAKE_LIMIT)?;
    gate.delivered("the answer given while the computer slept")?;
    gate.wait("the Intern's computer is awake again", WAKE_LIMIT, |gate| {
        gate.cx.update(
            |_, cx| match state.read(cx).cloud_intern_computer_status(id) {
                Some(zuse_protocol::interns::ComputerStatus::Running) => Ok(()),
                status => Err(format!("computer status {status:?}")),
            },
        )
    })?;
    gate.note(format!(
        "the Intern continued after waking: {:?}",
        reply.chars().take(120).collect::<String>()
    ));
    Ok(())
}

/// Flow 16.
pub(super) fn models_while_asleep(gate: &mut Gate) -> Result<(), String> {
    on_cloud_chat(gate, models_asleep)
}

fn models_asleep(gate: &mut Gate, chat: &Entity<CloudConversation>) -> Result<(), String> {
    let chat = chat.clone();
    // The computer menu's Sleep (it refuses a computer with a draft; the
    // composer is empty after the first message).
    // The menu's Sleep is disabled while the computer finishes an update
    // or another operation; a person clicks it again once it is enabled.
    chat.update(gate.cx, |view, cx| view.gate_request_sleep(cx));
    gate.tick();
    let mut last_request = Instant::now();
    gate.wait(
        "Sleep puts the chat's computer to sleep",
        SLEEP_LIMIT,
        |gate| {
            let asleep = gate.cx.update(|_, cx| {
                let view = chat.read(cx);
                if view.gate_asleep(cx) {
                    Ok(())
                } else {
                    Err(view.gate_availability(cx))
                }
            });
            if asleep.is_err() && last_request.elapsed() > Duration::from_secs(20) {
                last_request = Instant::now();
                chat.update(gate.cx, |view, cx| view.gate_request_sleep(cx));
            }
            asleep
        },
    )?;
    let pickers = gate
        .cx
        .update(|_, cx| chat.read(cx).composer.read(cx).pickers().clone());
    gate.cx
        .update(|window, cx| pickers.update(cx, |pickers, cx| pickers.open_model_menu(window, cx)));
    gate.note("opened the model picker on the sleeping computer");
    gate.tick();
    let rows = gate.wait_clean(
        "the model picker lists the models on the sleeping computer (never an endless \"Checking available agents…\")",
        Duration::from_secs(180),
        |gate| {
            let (rows, cloud) = gate.cx.update(|_, cx| {
                let pickers = pickers.read(cx);
                (pickers.gate_model_rows(cx), pickers.gate_cloud(cx))
            });
            if rows.len() > 1 && rows.iter().any(|(_, selected)| *selected) {
                Ok(rows)
            } else {
                Err(format!(
                    "{} model rows (none: the menu reads Checking available agents or Waking the computer); model error {:?}; {}",
                    rows.len(),
                    cloud.model_error,
                    cloud.brief()
                ))
            }
        },
    )?;
    let asleep = gate.cx.update(|_, cx| chat.read(cx).gate_asleep(cx));
    gate.note(format!(
        "{} models listed; computer still asleep: {asleep}",
        rows.len()
    ));
    model_change(gate)
}

/// Flow 17, on a personal cloud Intern: a cloud chat delivers a message
/// sent during a turn straight into it (flow 14), an Intern queues it.
pub(super) fn queue_send_next_once(gate: &mut Gate) -> Result<(), String> {
    let id = intern::create(gate, INTERN_PURPOSE)?;
    let checked = everyday::kickoff(gate, &id)
        .and_then(|()| gate.delivered("the kickoff and the answered question"))
        .and_then(|()| queue_once(gate));
    let deleted = delete_intern(gate, &id);
    checked.and(deleted)
}

fn queue_once(gate: &mut Gate) -> Result<(), String> {
    let nonce = team_intern::queue_and_send_next(gate)?;
    // A second copy, or a stale revision refusal, shows shortly after.
    let until = Instant::now() + Duration::from_secs(20);
    while Instant::now() < until {
        if let Some(notice) = gate.stale_revision() {
            return Err(gate.failure("Send next shows no stale-revision notice", &notice));
        }
        gate.tick();
    }
    let copies = gate
        .sent()
        .iter()
        .filter(|sent| sent.text.contains(&nonce))
        .count();
    let (rows, held) = gate.queue();
    let queued = rows.iter().filter(|row| row.text.contains(&nonce)).count();
    gate.expect(
        "the queued message was sent exactly once and left the queue",
        copies == 1 && queued == 0,
        format!("{copies} copies in the conversation, {queued} still queued; queue {rows:?}, header {held:?}"),
    )?;
    gate.delivered("Send next")
}
