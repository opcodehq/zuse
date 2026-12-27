//! Flows 12-17: what the owner does every day with a cloud chat or a cloud
//! Intern, each a scenario that broke on staging or in production.
//!
//! 12. A cloud chat replies; the model picker takes another model; the next
//!     message runs on it. Each place the model lives is checked, and a
//!     failure names the one that disagreed: the composer's chip, the
//!     dispatch record the computer put on the message, the server's record
//!     of the conversation after its history is read again, and the chip
//!     again once the chat's tab is closed and the chat opened from its row.
//! 13. The same on a personal cloud Intern, after its kickoff and question:
//!     the chip, the dispatch record, and its computer's row for the chat.
//! 14. A message steered (Cmd/Ctrl+Enter) into a running turn is delivered
//!     into that turn: never left queued, never "Not delivered".
//! 15. An Intern's question waits while its computer goes to sleep; the card
//!     is still there, the answer is accepted, the computer wakes and the
//!     Intern replies. Asleep again, a message with an image is taken like
//!     any message (never held for the computer): the computer wakes and
//!     the Intern answers it.
//! 16. With a cloud chat's computer asleep, the model picker lists its models
//!     (never an endless "Checking available agents…"), takes another one,
//!     and the next message runs on it, checked as in flow 12.
//! 17. On a cloud Intern, a message queued behind a running turn goes with
//!     Send next exactly once, with no stale-revision notice.
//!
//! At every step the window must not show "Cloud access ended", "Chat
//! choices unavailable", "Couldn't send" or "The queue changed", and the
//! working line must never read Not delivered or Refused. Each
//! flow deletes what it made (chat computer or Intern), however it ends.
//!
//! Where a chat's model lives differs by surface. An Intern's computer keeps
//! it on the chat's row, and every turn runs with that row. A plain cloud
//! chat's computer keeps the settings the chat was created with: a pick
//! rides the next message, and the server's record of the conversation
//! follows it, which is what seeds the composer when the chat opens again.
use super::cloud_chat;
use super::everyday::{self, Screen};
use super::intern;
use super::team_intern;
use super::*;
use crate::shell::cloud_conversation::CloudConversation;
use zuse_protocol::messages::{MessageRecord, MessageState};

/// How long a sleeping computer may take to read as asleep, and to wake
/// (about two minutes on Boxd).
const SLEEP_LIMIT: Duration = Duration::from_secs(240);
const WAKE_LIMIT: Duration = Duration::from_secs(300);

const INTERN_PURPOSE: &str = "Release gate check. When you start, say hello in one sentence and \
ask your first question with your question tool, as you always do. After that, do exactly what \
each message asks, in as few words as possible, and never ask another question. Do not start any \
work of your own.";

/// The working line when it says a message did not go: Not delivered or
/// Refused. One that was not sent is back in the draft under "Couldn't send",
/// a forbidden notice ([`Gate::forbidden`]).
fn undelivered(screen: &Screen) -> Option<String> {
    ["NotDelivered", "Refused"]
        .iter()
        .any(|kind| screen.line.starts_with(kind))
        .then(|| screen.line.clone())
}

/// Two names of one model: equal, or one is the other behind its agent's
/// prefix (`managed/kimi-k2.6` and `kimi-k2.6`).
fn same_model(a: &str, b: &str) -> bool {
    a == b || a.ends_with(&format!("/{b}")) || b.ends_with(&format!("/{a}"))
}

/// Whether a store's `model` is the `picked` one.
fn is_model(model: &Option<String>, picked: &str) -> bool {
    model
        .as_deref()
        .is_some_and(|model| same_model(model, picked))
}

impl Gate<'_> {
    /// The conversation in front and the model on its computer's row for it.
    /// An Intern's turns run with that row; a plain cloud chat's row keeps
    /// the model the chat was created with (see the module notes).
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

    /// The model chip of the composer in front, as shown: its label and the
    /// model behind it.
    fn chip(&mut self) -> (Option<String>, Option<String>) {
        let shell = self.shell.clone();
        self.cx.update(|_, cx| {
            shell
                .read(cx)
                .conversation_composer(cx)
                .read(cx)
                .pickers()
                .read(cx)
                .gate_chip(cx)
        })
    }

    /// Fail unless the model chip in front shows `picked`.
    fn chip_shows(&mut self, picked: &str, when: &str) -> Result<(), String> {
        let (label, model) = self.chip();
        self.expect(
            &format!("the composer's model chip shows the picked model {when}"),
            is_model(&model, picked),
            format!(
                "store: the composer's model chip; it shows {label:?} (model {model:?}); picked {picked:?}"
            ),
        )
    }

    /// What the computer put on the latest message reading `text` when it
    /// dispatched it: the agent and model its turn ran on, and the ones
    /// before when they differ (the conversation shows that switch above
    /// the message). `Err` says what the conversation holds instead.
    fn dispatched(
        &mut self,
        text: &str,
    ) -> Result<(zuse_model::AgentIdentity, Option<zuse_model::AgentIdentity>), String> {
        let shell = self.shell.clone();
        self.cx.update(|_, cx| {
            let state = shell.read(cx).conversation_state(cx);
            let state = state.read(cx);
            let message = state
                .transcript
                .iter()
                .rev()
                .find(|entry| {
                    entry.role == zuse_model::MessageRole::User
                        && entry.parts.iter().any(|part| match part {
                            zuse_model::MessagePart::Text { text: sent, .. } => sent.contains(text),
                            _ => false,
                        })
                })
                .ok_or_else(|| format!("the conversation shows no message reading {text:?}"))?;
            message
                .parts
                .iter()
                .find_map(|part| match part {
                    zuse_model::MessagePart::AgentContext {
                        agent,
                        previous_agent,
                        ..
                    } => Some((agent.clone(), previous_agent.clone())),
                    _ => None,
                })
                .ok_or_else(|| {
                    format!(
                        "the message {text:?} carries no record of the model it was dispatched on"
                    )
                })
        })
    }

    /// Fail when the working line says the last message did not go, or a
    /// forbidden notice shows, after `step`.
    fn delivered(&mut self, step: &str) -> Result<(), String> {
        let screen = self.screen();
        if let Some(line) = undelivered(&screen) {
            return Err(self.failure(
                &format!("{step}, never Not delivered or Refused"),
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
    pub(super) fn running(&mut self, command: &str) -> Result<(), String> {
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
    body: impl FnOnce(&mut Gate, Entity<CloudConversation>) -> Result<(), String>,
) -> Result<(), String> {
    let chat = cloud_chat::start_cloud_chat(gate)?;
    // The body owns the view: a flow that closes the chat's tab lets go of
    // it, as the app does.
    let workspace = gate
        .cx
        .update(|_, cx| chat.read(cx).target.workspace.clone());
    let checked = body(gate, chat);
    let deleted = cloud_chat::delete_computer(gate, &workspace);
    checked.and(deleted)
}

/// The picker takes another model and the next message gets a reply with
/// no refusal. Then every place the model lives must agree with the pick:
/// the composer's chip, the computer's dispatch record on the message, and
/// the store that owns the model on this surface. `cloud` is the plain cloud
/// chat in front; `None` is an Intern, whose computer's row owns its model.
fn model_change(gate: &mut Gate, cloud: Option<Entity<CloudConversation>>) -> Result<(), String> {
    let (chat, row_before) = gate.chat_model();
    let chip_before = gate.chip();
    let saved_before = cloud.as_ref().map(|view| models(gate, view));
    gate.note(format!(
        "before the change: chat {chat:?}; chip {chip_before:?}; its computer's row {row_before:?}; chat settings and server's record {saved_before:?}"
    ));
    let next = team_intern::change_model(gate)?;
    gate.delivered("the message after the model change")?;
    gate.chip_shows(&next, "after the reply")?;
    ran_on(gate, &next)?;
    let Some(view) = cloud else {
        let recorded = gate.wait_clean(
            "the Intern's computer records the new model on the chat's row",
            Duration::from_secs(60),
            |gate| {
                let (chat, model) = gate.chat_model();
                if is_model(&model, &next) {
                    Ok(model)
                } else {
                    Err(format!(
                        "store: the computer's row for chat {chat:?}; it holds model {model:?}; picked {next:?}; before the change {row_before:?}"
                    ))
                }
            },
        )?;
        gate.note(format!(
            "the computer's row holds {recorded:?} for the new turn"
        ));
        return Ok(());
    };
    let (_, row) = gate.chat_model();
    gate.note(format!(
        "its computer's row holds {row:?} (a plain cloud chat's computer keeps the model the chat was created with; not checked)"
    ));
    reread_history(gate, &view, "after the reply")?;
    saved_model(gate, &view, &next, "after the reply")?;
    let reopened = reopen(gate, view)?;
    saved_model(gate, &reopened, &next, "in the reopened chat")?;
    // A later read or the computer's own list must not put the old one back.
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until {
        let (label, model) = gate.chip();
        if !is_model(&model, &next) {
            return Err(gate.failure(
                "the reopened chat's model chip keeps the picked model",
                &format!(
                    "store: the composer's model chip; it went back to {label:?} (model {model:?}); picked {next:?}"
                ),
            ));
        }
        gate.tick();
    }
    gate.note("the reopened chat's chip kept the picked model for 10s");
    Ok(())
}

/// The turn after the change ran on the picked model, by the record its
/// computer put on the message when it dispatched it (never the picker's
/// own draft).
fn ran_on(gate: &mut Gate, picked: &str) -> Result<(), String> {
    let (agent, previous) = gate.wait_clean(
        "the message after the change carries its computer's dispatch record",
        Duration::from_secs(60),
        |gate| gate.dispatched(team_intern::AFTER_MODEL_CHANGE),
    )?;
    gate.expect(
        "the turn after the change ran on the picked model (its computer's dispatch record)",
        is_model(&agent.model, picked),
        format!(
            "store: the dispatch record on the message (the conversation's transcript); it names {agent:?}, switched from {previous:?}; picked {picked:?}"
        ),
    )?;
    gate.note(format!(
        "dispatched on {agent:?}; the conversation shows the switch above the message: {} (from {previous:?})",
        previous.is_some()
    ));
    Ok(())
}

/// Read the chat's saved history again, as opening it does, and wait for
/// the answer to be applied: it carries the server's record of the
/// conversation and seeds the composer again.
fn reread_history(
    gate: &mut Gate,
    view: &Entity<CloudConversation>,
    when: &str,
) -> Result<(), String> {
    view.update(gate.cx, |view, cx| view.gate_reread_history(cx));
    history_read(gate, view, when)
}

fn history_read(
    gate: &mut Gate,
    view: &Entity<CloudConversation>,
    when: &str,
) -> Result<(), String> {
    let view = view.clone();
    gate.wait_clean(
        &format!("the chat's saved history is read from the server {when}"),
        Duration::from_secs(120),
        |gate| {
            gate.cx.update(|_, cx| {
                let view = view.read(cx);
                if view.gate_history_settled() {
                    Ok(())
                } else {
                    Err(format!(
                        "no fresh history applied yet; error {:?}; {}",
                        view.gate_error(),
                        view.gate_availability(cx)
                    ))
                }
            })
        },
    )
}

/// The model in the chat's settings, which the picker shows and the next
/// message uses, and the one in the server's record of the conversation. A
/// pick still waiting to be saved doesn't count: this is what is on record.
fn models(gate: &mut Gate, view: &Entity<CloudConversation>) -> (Option<String>, Option<String>) {
    gate.cx.update(|_, cx| {
        let view = view.read(cx);
        let (target, server) = (view.target.clone(), view.gate_server_model());
        let settings = crate::cloud_settings::CloudSettings::of(&target, cx);
        let saved = settings.unsaved().is_none();
        let settings = settings.current().filter(|_| saved);
        (settings.and_then(|config| config.model), server)
    })
}

/// A plain cloud chat's saved model, once its history has been read: the
/// server's record of the conversation holds the pick, the chat's settings
/// read from that record hold it, and the chip they seed shows it. `view`
/// is the conversation in front.
fn saved_model(
    gate: &mut Gate,
    view: &Entity<CloudConversation>,
    picked: &str,
    when: &str,
) -> Result<(), String> {
    let (settings, server) = models(gate, view);
    let error = gate.cx.update(|_, cx| view.read(cx).gate_error());
    gate.expect(
        &format!("the server's record of the conversation holds the picked model {when}"),
        is_model(&server, picked),
        format!(
            "store: the server's record of the conversation (registeredConversations in the history read); it holds model {server:?}; picked {picked:?}; the chat's settings hold {settings:?}; history error {error:?}"
        ),
    )?;
    gate.expect(
        &format!("the chat's settings, read from that record, hold the picked model {when}"),
        is_model(&settings, picked),
        format!(
            "store: the chat's settings (cloud_settings.rs, which the picker shows), once no pick is unsaved; they hold model {settings:?}; picked {picked:?}; the server's record holds {server:?}; history error {error:?}"
        ),
    )?;
    gate.chip_shows(picked, when)
}

/// The chat's sidebar row is clicked, once it is listed, and the chat is in
/// front.
pub(super) fn open_from_sidebar(
    gate: &mut Gate,
    workspace: &str,
    conversation: &str,
) -> Result<Entity<CloudConversation>, String> {
    let shell = gate.shell.clone();
    let front = |gate: &mut Gate| {
        gate.cx
            .update(|_, cx| shell.read(cx).chat(cx).front.cloud().cloned())
    };
    let mut opened = Instant::now() - Duration::from_secs(60);
    gate.wait_clean(
        "the chat opens again from its sidebar row",
        Duration::from_secs(120),
        |gate| {
            if let Some(view) = front(gate) {
                let session = gate
                    .cx
                    .update(|_, cx| view.read(cx).target.initial_session.clone());
                return if session == conversation {
                    Ok(view)
                } else {
                    Err(format!(
                        "the row opened conversation {session}, not {conversation}"
                    ))
                };
            }
            let listed = gate
                .cx
                .update(|_, cx| shell.read(cx).cloud_sidebar_row(workspace, cx).is_some());
            if listed && opened.elapsed() > Duration::from_secs(10) {
                opened = Instant::now();
                shell.update(gate.cx, |shell, cx| {
                    shell.open_cloud_workspace(workspace, cx)
                });
            }
            Err(format!(
                "the chat is not in front; its sidebar row is listed: {listed}"
            ))
        },
    )
}

/// Leave the chat and come back, as a person does: its tab's close button,
/// then its sidebar row. The view is let go with the tab, so the chat opens
/// in a new one, seeded only from what is saved.
pub(super) fn reopen(
    gate: &mut Gate,
    view: Entity<CloudConversation>,
) -> Result<Entity<CloudConversation>, String> {
    let shell = gate.shell.clone();
    let target = gate.cx.update(|_, cx| view.read(cx).target.clone());
    let closed_view = view.entity_id();
    let front = |gate: &mut Gate| {
        gate.cx
            .update(|_, cx| shell.read(cx).chat(cx).front.cloud().cloned())
    };
    // The close button waits while the account scope settles, as it does
    // for a person; press it again then.
    let mut pressed = Instant::now() - Duration::from_secs(60);
    gate.wait_clean(
        "the chat's tab closes and the chat leaves the front",
        Duration::from_secs(60),
        |gate| {
            if front(gate).as_ref() != Some(&view) {
                return Ok(());
            }
            if pressed.elapsed() > Duration::from_secs(5) {
                pressed = Instant::now();
                shell.update(gate.cx, |shell, cx| {
                    shell.close_strip_tab(&target.initial_session, cx)
                });
            }
            Err(format!(
                "conversation {} is still in front; its strip shows tabs {:?}",
                target.initial_session,
                gate.cx
                    .update(|_, cx| shell.read(cx).front_strip(cx).map(|front| front.strip.open))
            ))
        },
    )?;
    drop(view);
    gate.tick();
    let reopened = open_from_sidebar(gate, &target.workspace, &target.initial_session)?;
    let new_view = reopened.entity_id() != closed_view;
    gate.note(format!(
        "reopened conversation {} in a new view: {new_view}",
        target.initial_session
    ));
    if new_view {
        // Opening reads the saved history by itself.
        history_read(gate, &reopened, "in the reopened chat")?;
    } else {
        // The app kept the view (its turn was still settling): read again.
        reread_history(gate, &reopened, "in the reopened chat")?;
    }
    Ok(reopened)
}

/// Flow 12.
pub(super) fn cloud_chat_model_change(gate: &mut Gate) -> Result<(), String> {
    on_cloud_chat(gate, |gate, chat| {
        gate.delivered("the first reply")?;
        model_change(gate, Some(chat))
    })
}

/// Flow 13.
pub(super) fn intern_model_change(gate: &mut Gate) -> Result<(), String> {
    let id = intern::create(gate, INTERN_PURPOSE)?;
    let checked = everyday::kickoff(gate, &id)
        .and_then(|()| gate.delivered("the kickoff and the answered question"))
        .and_then(|()| model_change(gate, None));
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
            return Err(gate.failure("the steer is accepted (never Not delivered)", &seen));
        }
    };
    gate.note(format!(
        "steer shown in the conversation; turn running then: {working}; turn had already replied: {finished_first}"
    ));
    let reply = gate.replied(
        "the steered turn finishes with a reply",
        super::Reply {
            to: &code,
            says: "",
        },
    )?;
    let reflects = reply.to_lowercase().contains(&code.to_lowercase());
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
    )?;
    six_in_order(gate)
}

/// Six messages about two seconds apart, the first to a turn that outlasts
/// them all: each shows once, in the order sent, and the last is answered.
fn six_in_order(gate: &mut Gate) -> Result<(), String> {
    const COMMAND: &str = "sleep 14";
    let nonce = team_intern::nonce();
    let tag = |at: usize| format!("row{at}of{nonce}");
    gate.send(&format!(
        "{}: Run the shell command `{COMMAND}` and then reply with the single word: slept{nonce}.",
        tag(1)
    ))?;
    for at in 2..=6 {
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until {
            team_intern::allow_permission(gate);
            gate.tick();
        }
        gate.send(&format!(
            "{}: reply with the single word: number{at}",
            tag(at)
        ))?;
    }
    gate.note("sent six messages two seconds apart");
    gate.replied(
        "the last of six messages is answered",
        super::Reply {
            to: &tag(6),
            says: "number6",
        },
    )?;
    let shown: Vec<usize> = gate
        .sent()
        .iter()
        .filter_map(|sent| (1..=6).find(|at| sent.text.contains(&tag(*at))))
        .collect();
    let (rows, held) = gate.queue();
    let queued = rows.iter().filter(|row| row.text.contains(&nonce)).count();
    gate.expect(
        "six messages show once each, in the order they were sent",
        shown == [1, 2, 3, 4, 5, 6] && queued == 0,
        format!("shown {shown:?}, {queued} still queued; queue {rows:?}, header {held:?}"),
    )?;
    // The command may still run in the background when the last message is
    // answered. Its end brings the first message's answer.
    gate.wait_clean(
        "each of the six messages is answered",
        Duration::from_secs(90),
        |gate| {
            team_intern::allow_permission(gate);
            let screen = gate.screen();
            let said = screen.assistant.join("\n");
            let unanswered: Vec<_> = std::iter::once(format!("slept{nonce}"))
                .chain((2..=6).map(|at| format!("number{at}")))
                .filter(|word| !said.contains(word.as_str()))
                .collect();
            if unanswered.is_empty() {
                Ok(())
            } else {
                let last: Vec<_> = screen.assistant.iter().rev().take(8).rev().collect();
                Err(format!(
                    "no reply has {unanswered:?}; the last replies: {last:?}; {}",
                    screen.brief()
                ))
            }
        },
    )?;
    if target().fault_command.is_some() {
        let printed = gate.fault("given", &[&nonce])?;
        let read: Value = serde_json::from_str(&printed).unwrap_or_default();
        let given: Vec<Option<usize>> = read["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|text| {
                // An Intern's turn also lists the owner's recent messages; the
                // one it is given stands last.
                let text = text.as_str()?;
                let last = (1..=6)
                    .filter_map(|at| Some((text.rfind(&tag(at))?, at)))
                    .max();
                last.map(|(_, at)| at)
            })
            .collect();
        gate.expect(
            "the agent got each of the six messages once, in the order they were sent",
            given == (1..=6).map(Some).collect::<Vec<_>>(),
            printed,
        )?;
    } else {
        gate.note("what the agent was given can't be read here; not checked");
    }
    // The reply shows a moment before the server hears that the turn is over;
    // deleting the computer in between would cut the messages off.
    gate.wait_clean(
        "the server has each of the six messages as over",
        Duration::from_secs(15),
        |gate| {
            let open: Vec<_> = (1..=6)
                .map(|at| (at, gate.record(&tag(at))))
                .filter(|(at, record)| !over(record.as_ref(), *at < 6))
                .map(|(at, record)| format!("{at}: {}", super::faults::told(&record)))
                .collect();
            if open.is_empty() {
                Ok(())
            } else {
                Err(open.join("; "))
            }
        },
    )?;
    gate.delivered("six messages in a row")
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
    // The Intern speaks while its project is still being fetched. Until that
    // is done its computer is being set up, and cannot go to sleep yet.
    intern::computer_comes_up(gate, id)?;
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
    image_while_asleep(gate, id, &workspace, &coordinator, &key)
}

/// A message with an image sent to the Intern while its computer sleeps is
/// a message like any other: in the conversation at once and out of the
/// draft, never held for the computer ("Sends when this computer is back").
/// The computer wakes for it and the Intern answers it, once. (ZUSE-317)
fn image_while_asleep(
    gate: &mut Gate,
    id: &str,
    workspace: &str,
    coordinator: &str,
    key: &str,
) -> Result<(), String> {
    use zuse_protocol::interns::ComputerStatus;
    let shell = gate.shell.clone();
    let state = gate.state.clone();
    let said = gate.screen().assistant.join("\n");
    let latest: String = {
        let chars: Vec<char> = said.chars().collect();
        chars[chars.len().saturating_sub(40)..].iter().collect()
    };
    // Away and asleep, as before the question was answered.
    shell.update(gate.cx, |shell, cx| shell.open_threads(cx));
    gate.tick();
    gate.sleep_computer(workspace)?;
    gate.wait(
        "the Intern's computer goes to sleep again",
        SLEEP_LIMIT,
        |gate| {
            gate.cx.update(
                |_, cx| match state.read(cx).cloud_intern_computer_status(id) {
                    Some(ComputerStatus::Asleep) => Ok(()),
                    status => Err(format!("computer status {status:?}")),
                },
            )
        },
    )?;
    let mut last_open = Instant::now() - Duration::from_secs(60);
    let composer = gate.wait_clean(
        "the sleeping Intern opens with what it said, its computer still asleep",
        Duration::from_secs(120),
        |gate| {
            if last_open.elapsed() > Duration::from_secs(15) {
                last_open = Instant::now();
                let coordinator = coordinator.to_owned();
                shell.update(gate.cx, |shell, cx| {
                    shell.open_intern_chat_on(key, coordinator, cx)
                });
            }
            let screen = gate.screen();
            let (composer, away) = gate.cx.update(|_, cx| {
                let composer = shell.read(cx).conversation_composer(cx);
                let computer = composer.read(cx).state_entity();
                let away = computer.read(cx).cloud_computer_coming_up();
                (composer, away)
            });
            if screen.intern && away && screen.assistant.join("\n").contains(&latest) {
                Ok(composer)
            } else {
                Err(format!(
                    "its chat reads its computer away: {away}; {}",
                    screen.brief()
                ))
            }
        },
    )?;
    let directory = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = directory.path().join("asleep-image.png");
    image::RgbImage::from_pixel(64, 64, image::Rgb([30, 60, 220]))
        .save(&path)
        .map_err(|error| format!("writing the test image: {error}"))?;
    let nonce = team_intern::nonce();
    composer.update(gate.cx, |composer, cx| {
        composer.gate_type(
            &format!(
                "Asleep {nonce}: reply with the main color of the attached image, in one word."
            ),
            cx,
        );
        composer.gate_attach(vec![path.clone()], cx);
    });
    gate.wait_clean(
        "the image is attached to the draft",
        Duration::from_secs(30),
        |gate| {
            gate.cx
                .update(|_, cx| composer.read(cx).gate_attached())
                .filter(|files| !files.is_empty())
                .ok_or_else(|| "the draft has no attachment yet".to_owned())
        },
    )?;
    composer.update(gate.cx, |composer, cx| composer.submit_for_test(cx));
    // From the first frame to the reply, as a person sees it: in the
    // conversation once, with its image, out of the draft and not held. The
    // copy this app shows may be gone in the first frame already, when the
    // computer answered that fast; the conversation has the message then.
    let to = format!("Asleep {nonce}");
    let (mut frames, mut wrong) = (0, None);
    gate.tick();
    let reply = gate.wait_clean(
        "the computer wakes and the Intern answers the message with the image",
        Duration::from_secs(420),
        |gate| {
            frames += 1;
            let shown = gate.on_screen(&nonce);
            let (held, draft, attached) = gate.cx.update(|_, cx| {
                let composer = composer.read(cx);
                let held = composer.pending_held_send(cx);
                (
                    held.or(composer.held_send.clone()),
                    composer.input.read(cx).text().to_owned(),
                    composer.gate_attached(),
                )
            });
            let once = matches!(&shown[..], [sent] if sent.image || sent.text.contains("asleep-image"));
            let out = draft.is_empty() && attached.as_ref().is_some_and(|files| files.is_empty());
            if !once || !out || held.is_some() {
                wrong = Some(format!(
                    "frame {frames} after Send: on screen {shown:?}; held {held:?}; draft {draft:?} with files {attached:?}; {:?}; {}",
                    gate.notices(),
                    gate.screen().brief()
                ));
                return Ok(String::new());
            }
            gate.reply_to(super::Reply { to: &to, says: "" })
        },
    )?;
    gate.expect(
        "sent to the sleeping computer, the message with an image is on screen once in every frame until its reply, out of the draft, never held for the computer",
        wrong.is_none(),
        wrong.unwrap_or_default(),
    )?;
    gate.note(format!("watched {frames} frames"));
    gate.delivered("the message with an image sent while the computer slept")?;
    gate.wait("the Intern's computer is awake again", WAKE_LIMIT, |gate| {
        gate.cx.update(
            |_, cx| match state.read(cx).cloud_intern_computer_status(id) {
                Some(ComputerStatus::Running) => Ok(()),
                status => Err(format!("computer status {status:?}")),
            },
        )
    })?;
    let copies: Vec<_> = gate
        .sent()
        .into_iter()
        .filter(|sent| sent.text.contains(&nonce))
        .collect();
    gate.expect(
        "the message shows in the conversation once, with its image",
        matches!(&copies[..], [sent] if sent.image || sent.text.contains("asleep-image")),
        format!("{copies:?}"),
    )?;
    gate.note(format!(
        "reply to the image sent while asleep: {:?}",
        reply.chars().take(160).collect::<String>()
    ));
    drop(directory);
    // The local stack's model says what it was given.
    if target().fault_command.is_none() {
        return Ok(());
    }
    let (requests, images) = gate.prompts(&nonce)?;
    gate.expect(
        "the message reached the model once, with its image",
        requests == 1 && (images == 1 || reply.contains("1 attached image")),
        format!("{requests} requests, {images} images; reply {reply:?}"),
    )
}

/// Flow 16.
pub(super) fn models_while_asleep(gate: &mut Gate) -> Result<(), String> {
    on_cloud_chat(gate, models_asleep)
}

/// Sleep in the computer menu, until the chat reads its computer as asleep.
pub(super) fn sleep_from_menu(
    gate: &mut Gate,
    chat: &Entity<CloudConversation>,
) -> Result<(), String> {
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
    )
}

fn models_asleep(gate: &mut Gate, chat: Entity<CloudConversation>) -> Result<(), String> {
    sleep_from_menu(gate, &chat)?;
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
    model_change(gate, Some(chat))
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
    // Still the one act, well after the reply.
    team_intern::acted_once(gate, &nonce, "The press")?;
    gate.delivered("Send next")?;
    six_in_order(gate)
}

/// Whether `record` says its message is over as it should be: finished on its
/// first attempt. A computer up to 0.29.4 records one that another `joined` as
/// stopped (MSG-30); the first release after it no longer does, and then
/// `stops_joined_messages` is false and this exception ends. The record gives no
/// reason for a stopped message; `flows.py` checks it in the server's log.
fn over(record: Option<&MessageRecord>, joined: bool) -> bool {
    record.is_some_and(|record| {
        record.attempt == 1
            && match record.state {
                MessageState::Finished => true,
                MessageState::Cancelled => joined && target().stops_joined_messages,
                _ => false,
            }
    })
}
