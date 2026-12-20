//! Flows 6-10: the owner's everyday flows from AGENTS.md ("Verification
//! means real usage") that flows 1-5 do not cover, asserted on what the
//! window shows: the conversation in front, its working line, its question
//! card and its connection strip. Each reads the conversation in front
//! through the shell's own resolver (`conversation_state`), so the same
//! checks hold whether a cloud Zapper opens as a cloud conversation (main)
//! or as another computer's conversation (`swarajbachu/zapper-kickoff-on-start`).
//!
//! 6. A new cloud Zapper reads as starting at once, then says hello and asks
//!    its first question without the user sending anything; answering the
//!    card is accepted and gets a reply.
//! 7. A Zapper worker thread starts, its transcript is visible while it
//!    runs, and its result reaches the Zapper.
//! 8. A team computer's chat stays connected for two minutes with no socket
//!    churn and no strip.
//! 9. A staging API restart under an open chat shows no reconnect strip at
//!    all (flow 3 tolerates "Reconnecting"; this one does not).
//! 10. A Slack @mention (a signed event replayed by the staging host) starts a
//!     chat the app lists and opens, the agent replies, and a reply in the
//!     Slack thread reaches the same chat.
use super::cloud_chat;
use super::zapper;
use super::*;
use crate::turn_activity::Line;

/// The conversation in front, as the window shows it.
#[derive(Debug, Default)]
pub(super) struct Screen {
    /// Which view hosts it: "cloud", "other computer" or "this computer".
    pub(super) host: &'static str,
    pub(super) chat: Option<String>,
    pub(super) zapper: bool,
    pub(super) entries: usize,
    pub(super) assistant: Vec<String>,
    /// The working line under the last message, as painted.
    pub(super) line: String,
    pub(super) question: Option<(String, Vec<String>)>,
    /// The connection strip of a cloud conversation: `(stopped, text)`.
    pub(super) strip: Option<(bool, String)>,
    pub(super) live: Option<bool>,
    /// The agent's tool calls, oldest first, each as its call (shortened),
    /// whether it failed and its one-line output: what the agent did, for a
    /// failure that turns on how it went about a request.
    pub(super) tools: Vec<String>,
}

impl Screen {
    pub(super) fn brief(&self) -> String {
        format!(
            "{} conversation {:?} (Zapper {}), {} entries, {} agent messages (last ends {:?}), line {}, question {:?}, strip {:?}, live {:?}",
            self.host,
            self.chat,
            self.zapper,
            self.entries,
            self.assistant.len(),
            self.assistant.last().map(|text| {
                let chars: Vec<char> = text.chars().collect();
                chars[chars.len().saturating_sub(60)..]
                    .iter()
                    .collect::<String>()
            }),
            self.line,
            self.question.as_ref().map(|(q, _)| q),
            self.strip,
            self.live
        )
    }
    /// The line reads as working: the rolling word, a notice or subagents.
    fn working(&self) -> bool {
        self.line.starts_with("working") || self.line.starts_with("subagents")
    }
}

fn describe(line: &Line) -> String {
    match line {
        Line::None => "none".into(),
        Line::Working { notice, .. } => format!("working ({})", notice.as_deref().unwrap_or("")),
        Line::Subagents { count, .. } => format!("subagents ({count})"),
        Line::Stage(label) => format!("stage \"{label}\""),
        other => format!("{other:?}"),
    }
}

impl Gate<'_> {
    /// What the conversation in front shows right now.
    pub(super) fn screen(&mut self) -> Screen {
        let shell = self.shell.clone();
        self.cx.update(|_, cx| {
            let shell = shell.read(cx);
            let surface = shell.chat(cx);
            let cloud = surface.front.cloud().cloned();
            let host = if cloud.is_some() {
                "cloud"
            } else if surface.front.remote().is_some() {
                "other computer"
            } else {
                "this computer"
            };
            let state = shell.conversation_state(cx);
            let state = state.read(cx);
            // The one test for the Zapper surface (`front_is_zapper_coordinator`).
            let zapper = state.selected_chat_is_zapper_coordinator();
            let chat = state.selected_chat.clone();
            let line = match &cloud {
                Some(view) => view.read(cx).turn_activity(cx).line,
                None => chat
                    .as_deref()
                    .map(|chat| {
                        crate::turn_activity::TurnActivity::local(state, chat, chrono::Utc::now())
                            .line
                    })
                    .unwrap_or_default(),
            };
            let assistant = state
                .transcript
                .iter()
                .filter(|entry| entry.role == zuse_model::MessageRole::Assistant)
                .map(|entry| {
                    entry
                        .parts
                        .iter()
                        .filter_map(|part| match part {
                            zuse_model::MessagePart::Text { text, .. } => Some(text.trim()),
                            _ => None,
                        })
                        .filter(|text| !text.is_empty())
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .filter(|text| !text.is_empty())
                .collect();
            let tools = state
                .transcript
                .iter()
                .filter(|entry| entry.role == zuse_model::MessageRole::Assistant)
                .flat_map(|entry| entry.parts.iter())
                .filter_map(|part| match part {
                    zuse_model::MessagePart::Tool {
                        call,
                        is_error,
                        output,
                        ..
                    } => {
                        let call = serde_json::to_string(call).unwrap_or_default();
                        Some(format!(
                            "{}{}{}",
                            call.chars().take(240).collect::<String>(),
                            if *is_error { " (failed)" } else { "" },
                            output
                                .as_deref()
                                .map(|out| format!(
                                    " -> {}",
                                    out.chars().take(160).collect::<String>()
                                ))
                                .unwrap_or_default()
                        ))
                    }
                    _ => None,
                })
                .collect();
            Screen {
                host,
                chat,
                zapper,
                entries: state.transcript.len(),
                assistant,
                line: describe(&line),
                question: shell.conversation_composer(cx).read(cx).gate_question(),
                strip: cloud.as_ref().and_then(|view| view.read(cx).gate_strip(cx)),
                live: cloud.as_ref().map(|view| view.read(cx).gate_live(cx)),
                tools,
            }
        })
    }

    /// The question card in front and its page, while unanswered.
    fn question_page(&mut self) -> Option<(String, usize)> {
        let shell = self.shell.clone();
        self.cx.update(|_, cx| {
            shell
                .read(cx)
                .conversation_composer(cx)
                .read(cx)
                .gate_question_page()
        })
    }

    /// Type `text` in the composer in front and press Send. A question card
    /// in front takes it as its answer, as it does for a person.
    pub(super) fn send(&mut self, text: &str) -> Result<String, String> {
        let shell = self.shell.clone();
        let composer = self
            .cx
            .update(|_, cx| shell.read(cx).conversation_composer(cx));
        let asked = self.cx.update(|_, cx| composer.read(cx).gate_question());
        let how = composer.update(self.cx, |composer, cx| {
            if asked.is_some() {
                composer.gate_answer_question(text, cx)
            } else {
                composer
                    .input
                    .update(cx, |input, cx| input.set_text(text, cx));
                composer.submit_for_test(cx);
                Ok("typed it and pressed Send".into())
            }
        });
        self.tick();
        how
    }
}

const KICKOFF_PURPOSE: &str = "Release gate check. When you start, say hello in one sentence and ask \
your first question with your question tool, as you always do. After the answer, reply in one \
short sentence and stop. Do not start any work.";

/// Flow 6: the kickoff, the first question and its answer.
pub(super) fn zapper_kickoff(gate: &mut Gate) -> Result<(), String> {
    let id = zapper::create(gate, KICKOFF_PURPOSE)?;
    let checked = kickoff(gate, &id);
    let deleted = zapper::delete(gate, &id);
    checked.and(deleted)
}

fn kickoff(gate: &mut Gate, _id: &str) -> Result<(), String> {
    // At once: the Zapper's conversation in front, reading as starting.
    let starting = gate.wait(
        "the new Zapper's conversation is in front and reads as starting at once",
        Duration::from_secs(10),
        |gate| {
            let screen = gate.screen();
            if screen.zapper && (screen.working() || !screen.assistant.is_empty()) {
                Ok(screen)
            } else {
                Err(screen.brief())
            }
        },
    )?;
    gate.note(format!("first screen: {}", starting.brief()));
    // Then, with nothing sent: hello and the first question, live. The
    // line never becomes the generic "Agent working…" (ZAP-9).
    let mut lines: Vec<String> = vec![starting.line.clone()];
    let asked = gate.wait(
        "the Zapper says hello and asks its first question without the user sending anything",
        Duration::from_secs(480),
        |gate| {
            let screen = gate.screen();
            if lines.last() != Some(&screen.line) {
                lines.push(screen.line.clone());
            }
            if screen.line.contains("Agent working") {
                return Err(format!(
                    "the generic \"Agent working…\" line instead of the Zapper's: {}",
                    screen.brief()
                ));
            }
            match &screen.question {
                Some(_) if !screen.assistant.is_empty() && screen.zapper => Ok(screen),
                _ => Err(screen.brief()),
            }
        },
    )?;
    gate.note(format!("working lines seen before the question: {lines:?}"));
    gate.expect(
        "the working line was never the generic \"Agent working…\"",
        !lines.iter().any(|line| line.contains("Agent working")),
        format!("lines {lines:?}"),
    )?;
    let (question, options) = asked.question.clone().unwrap_or_default();
    gate.note(format!(
        "hello {:?}; question {question:?} with options {options:?}",
        asked
            .assistant
            .first()
            .map(|t| t.chars().take(120).collect::<String>())
    ));
    // Answer the card as a person does.
    // A reply after an answered question continues the same agent message
    // (the question is a tool call inside the turn), so the reply is new
    // agent text on screen, not a new message.
    const ANSWER: &str = "Just say hello back in one short sentence; there is no work today.";
    let before = asked.assistant.join("\n");
    let mut answered = gate.question_page();
    let how = gate.send(ANSWER)?;
    gate.note(format!("answered the question: {how}"));
    // A card with several questions shows them one page at a time and
    // submits after the last: answer each page, as a person does. Pages are
    // told apart by card and page, since two can ask the same text.
    let mut pages = 1;
    gate.wait(
        "the answer is accepted: the question card goes away",
        Duration::from_secs(60),
        |gate| {
            let screen = gate.screen();
            let page = gate.question_page();
            match &screen.question {
                None => Ok(()),
                Some((next, _)) if page.is_some() && page != answered && pages < 8 => {
                    answered = page;
                    let how = gate.send(ANSWER)?;
                    gate.note(format!("answered the card's next page {next:?}: {how}"));
                    pages += 1;
                    Err(screen.brief())
                }
                Some(_) => Err(screen.brief()),
            }
        },
    )?;
    let mut last_note = Instant::now();
    let reply = gate.wait(
        "the Zapper replies to the answer",
        Duration::from_secs(420),
        |gate| {
            let screen = gate.screen();
            if last_note.elapsed() > Duration::from_secs(60) {
                last_note = Instant::now();
                gate.note(format!("waiting for the reply: {}", screen.brief()));
            }
            let now = screen.assistant.join("\n");
            if now != before && now.len() > before.len() && !screen.working() {
                Ok(now
                    .strip_prefix(before.as_str())
                    .map(str::trim)
                    .map(str::to_owned)
                    .unwrap_or_else(|| screen.assistant.last().cloned().unwrap_or_default()))
            } else {
                Err(screen.brief())
            }
        },
    )?;
    gate.note(format!(
        "reply to the answer: {:?}",
        reply.chars().take(120).collect::<String>()
    ));
    Ok(())
}

const WORKER_PURPOSE: &str = "Release gate check for worker threads. Do exactly what the owner asks \
and nothing more. Never ask questions; when the owner gives you a task, start it at once.";

/// Flow 7: a worker thread starts, shows its transcript while it runs, and
/// its result reaches the Zapper.
pub(super) fn zapper_worker_thread(gate: &mut Gate) -> Result<(), String> {
    let id = zapper::create(gate, WORKER_PURPOSE)?;
    let checked = worker_thread(gate, &id);
    let deleted = zapper::delete(gate, &id);
    checked.and(deleted)
}

fn worker_thread(gate: &mut Gate, id: &str) -> Result<(), String> {
    let state = gate.state.clone();
    let shell = gate.shell.clone();
    zapper::computer_comes_up(gate, id)?;
    gate.wait(
        "the Zapper's conversation is in front",
        Duration::from_secs(60),
        |gate| {
            let screen = gate.screen();
            if screen.zapper {
                Ok(())
            } else {
                Err(screen.brief())
            }
        },
    )?;
    let coordinator = gate
        .cx
        .update(|_, cx| {
            state
                .read(cx)
                .zappers
                .iter()
                .find(|z| z.id == id)
                .map(|z| z.coordinator_chat_id.clone())
        })
        .ok_or_else(|| gate.failure("the Zapper is listed", "missing"))?;
    let token = format!(
        "gate-worker-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    );
    let how = gate.send(&format!(
        "Start one worker thread now. Its objective: run the shell command `sleep 60; echo {token}` \
         and report the output. When it reports, tell me the output in one sentence. Do nothing else."
    ))?;
    gate.note(format!("asked for a worker thread: {how}"));
    // A thread appears where the user sees it: the strip above the
    // Zapper's composer, read from the same entries it paints.
    let mut last_note = Instant::now();
    // What the coordinator did with the request, for a failure to name.
    let mut tools: Vec<String> = Vec::new();
    let worker = gate.wait(
        "a worker thread starts under the Zapper",
        Duration::from_secs(480),
        |gate| {
            let strip = shell.read_with(gate.cx, |shell, cx| {
                shell.chat_surface.read(cx).gate_thread_strip(cx)
            });
            let listed = gate.cx.update(|_, cx| {
                state
                    .read(cx)
                    .zappers
                    .iter()
                    .find(|z| z.id == id)
                    .map_or(0, |z| z.workers.len())
            });
            if last_note.elapsed() > Duration::from_secs(60) {
                last_note = Instant::now();
                let screen = gate.screen();
                gate.note(format!(
                    "waiting for a thread: strip {strip:?}; this computer's Zapper row lists {listed}; {}; coordinator tools {:?}",
                    screen.brief(),
                    screen.tools
                ));
                tools = screen.tools;
            }
            strip
                .iter()
                .find(|(_, mark)| *mark != zuse_protocol::presentation::zapper_threads::ThreadMark::Queued)
                .map(|(chat, _)| chat.clone())
                .ok_or_else(|| {
                    format!(
                        "{} threads in the strip, none started (this computer's Zapper row lists {listed}; coordinator tools {tools:?})",
                        strip.len()
                    )
                })
        },
    )?;
    let screen = gate.screen();
    gate.note(format!(
        "worker thread {worker}; coordinator tools {:?}",
        screen.tools
    ));
    // Click the thread's row until its conversation opens with content.
    let mut last_open = Instant::now() - Duration::from_secs(60);
    let mut seen_running = false;
    let opened = gate.wait(
        "the thread's transcript is visible while it runs",
        Duration::from_secs(420),
        |gate| {
            if last_open.elapsed() > Duration::from_secs(10) {
                last_open = Instant::now();
                let worker = worker.clone();
                shell.update(gate.cx, |shell, cx| {
                    let key = shell.chat_surface.read(cx).front_computer_key();
                    shell.open_zapper_chat_on(&key, worker, cx)
                });
            }
            let screen = gate.screen();
            let on_thread = !screen.zapper && screen.entries > 0;
            let running = screen.working() || screen.line.starts_with("stage");
            if on_thread && running {
                seen_running = true;
                return Ok(screen);
            }
            if on_thread && !running && !screen.assistant.is_empty() {
                return Err(format!(
                    "the thread's transcript only showed once it had finished: {}",
                    screen.brief()
                ));
            }
            Err(screen.brief())
        },
    )?;
    gate.note(format!("thread while running: {}", opened.brief()));
    gate.expect(
        "the thread was seen running with its transcript",
        seen_running,
        opened.brief(),
    )?;
    // The result reaches the Zapper: its conversation reports the token.
    let mut last_open = Instant::now() - Duration::from_secs(60);
    let reported = gate.wait(
        "the thread's result reaches the Zapper's conversation",
        Duration::from_secs(480),
        |gate| {
            if last_open.elapsed() > Duration::from_secs(30) {
                last_open = Instant::now();
                let coordinator = coordinator.clone();
                shell.update(gate.cx, |shell, cx| {
                    let key = shell.chat_surface.read(cx).front_computer_key();
                    shell.open_zapper_chat_on(&key, coordinator, cx)
                });
            }
            let screen = gate.screen();
            match screen.assistant.iter().find(|text| text.contains(&token)) {
                Some(text) if screen.zapper => Ok(text.clone()),
                _ => Err(screen.brief()),
            }
        },
    )?;
    gate.note(format!(
        "Zapper reported: {:?}",
        reported.chars().take(160).collect::<String>()
    ));
    Ok(())
}

/// How long a team computer's chat is watched.
const TEAM_WATCH: Duration = Duration::from_secs(120);

/// Flow 8: a team computer's chat stays connected, quietly, for two minutes.
pub(super) fn team_chat_stays_connected(gate: &mut Gate) -> Result<(), String> {
    let state = gate.state.clone();
    let organization = gate
        .cx
        .update(|_, cx| state.read(cx).cloud_organization_id().map(str::to_owned));
    let Some(organization) = organization else {
        return Err(gate.skipped(
            "the staging account is not in a team, so it has no team computer (needs the owner: \
             add the staging owner to a staging organization)",
        ));
    };
    gate.note(format!("team {organization}"));
    let chat = cloud_chat::start_cloud_chat(gate)?;
    let checked = watch_connection(gate, &chat);
    let deleted = cloud_chat::delete_cloud_chat(gate, &chat);
    checked.and(deleted)
}

fn watch_connection(
    gate: &mut Gate,
    chat: &Entity<crate::shell::cloud_conversation::CloudConversation>,
) -> Result<(), String> {
    let chat = chat.clone();
    let organization = gate
        .cx
        .update(|_, cx| chat.read(cx).target.organization.clone());
    gate.expect(
        "the chat runs on a team computer",
        organization.is_some(),
        "the computer is personal".into(),
    )?;
    gate.wait(
        "the team chat's computer is connected",
        Duration::from_secs(120),
        |gate| {
            gate.cx.update(|_, cx| {
                let view = chat.read(cx);
                if view.gate_live(cx) {
                    Ok(())
                } else {
                    Err(view.gate_availability(cx))
                }
            })
        },
    )?;
    let until = Instant::now() + TEAM_WATCH;
    let mut drops = 0;
    let mut was_live = true;
    let mut strips: Vec<String> = vec![];
    while Instant::now() < until {
        let (live, strip, availability) = gate.cx.update(|_, cx| {
            let view = chat.read(cx);
            (
                view.gate_live(cx),
                view.gate_strip(cx),
                view.gate_availability(cx),
            )
        });
        if was_live && !live {
            drops += 1;
            gate.note(format!("connection dropped ({availability})"));
        }
        was_live = live;
        if let Some((_, text)) = strip
            && strips.last() != Some(&text)
        {
            gate.note(format!("strip: {text}"));
            strips.push(text);
        }
        gate.tick();
    }
    gate.expect(
        "the team chat stays connected for two minutes: no socket churn and no strip",
        drops == 0 && strips.is_empty(),
        format!("{drops} drops, strips {strips:?}"),
    )
}

/// How long after the restart the chat is watched for any strip.
const RESTART_WATCH: Duration = Duration::from_secs(120);

/// Flow 9: a staging API restart (a deploy) under an open chat shows no
/// reconnect strip at all, and the chat keeps answering.
pub(super) fn deploy_shows_no_reconnect(gate: &mut Gate) -> Result<(), String> {
    let chat = cloud_chat::start_cloud_chat(gate)?;
    let checked = quiet_through_restart(gate, &chat);
    let deleted = cloud_chat::delete_cloud_chat(gate, &chat);
    checked.and(deleted)
}

fn quiet_through_restart(
    gate: &mut Gate,
    chat: &Entity<crate::shell::cloud_conversation::CloudConversation>,
) -> Result<(), String> {
    let chat = chat.clone();
    gate.wait(
        "the chat's computer is connected",
        Duration::from_secs(120),
        |gate| {
            gate.cx.update(|_, cx| {
                let view = chat.read(cx);
                if view.gate_live(cx) {
                    Ok(())
                } else {
                    Err(view.gate_availability(cx))
                }
            })
        },
    )?;
    // A strip that comes and goes while the restart command runs counts too.
    let mut during: Vec<String> = Vec::new();
    gate.restart_staging_api_watching(|gate| {
        let strip = gate.cx.update(|_, cx| chat.read(cx).gate_strip(cx));
        if let Some((_, text)) = strip
            && during.last() != Some(&text)
        {
            during.push(text);
        }
    })?;
    if !during.is_empty() {
        return Err(gate.failure(
            "a deploy (staging API restart) shows no reconnect strip",
            &format!("strips during the restart {during:?}"),
        ));
    }
    let until = Instant::now() + RESTART_WATCH;
    while Instant::now() < until {
        let (strip, availability) = gate.cx.update(|_, cx| {
            let view = chat.read(cx);
            (view.gate_strip(cx), view.gate_availability(cx))
        });
        if let Some((_, text)) = strip {
            return Err(gate.failure(
                "a deploy (staging API restart) shows no reconnect strip",
                &format!("strip \"{text}\"; {availability}"),
            ));
        }
        gate.tick();
    }
    gate.note("no strip for two minutes after the restart");
    let before = gate.screen().assistant.len();
    gate.send("Reply with the single word: again")?;
    gate.wait(
        "a message after the deploy gets a reply",
        Duration::from_secs(420),
        |gate| {
            let screen = gate.screen();
            if screen.assistant.len() > before && !screen.working() {
                Ok(())
            } else {
                Err(screen.brief())
            }
        },
    )
}

/// Flow 10: a chat started from Slack, through a signed event replay.
pub(super) fn slack_started_chat(gate: &mut Gate) -> Result<(), String> {
    let nonce = uuid::Uuid::new_v4().simple().to_string()[..10].to_owned();
    let mention = match gate.slack_mention(&nonce, None) {
        Ok(mention) => mention,
        Err(SlackAccess::Missing(why)) => return Err(gate.skipped(&why)),
        Err(SlackAccess::Failed(error)) => return Err(infra(gate.flow, &error)),
    };
    gate.note(format!(
        "Slack mention {nonce} sent in {}",
        mention["channel"]
    ));
    let state = gate.state.clone();
    let workspace = gate.wait(
        "the Slack-started chat is listed in the app",
        Duration::from_secs(240),
        |gate| {
            gate.cx.update(|_, cx| {
                let rows = state.read(cx).cloud_sidebar_workspaces(cx);
                rows.iter()
                    .find(|row| row.to_string().contains(&nonce))
                    .and_then(|row| row["workspaceId"].as_str().map(str::to_owned))
                    .ok_or_else(|| {
                        format!("{} cloud chats listed, none from the mention", rows.len())
                    })
            })
        },
    )?;
    // The Slack worker keeps the computer it made: remove it however the
    // checks end, keeping the check's error first.
    let checked = slack_chat_answers(gate, &workspace, &nonce, &mention);
    let deleted = cloud_chat::delete_computer(gate, &workspace);
    checked.and(deleted)
}

fn slack_chat_answers(
    gate: &mut Gate,
    workspace: &str,
    nonce: &str,
    mention: &serde_json::Value,
) -> Result<(), String> {
    let shell = gate.shell.clone();
    shell.update(gate.cx, |shell, cx| {
        shell.open_cloud_workspace(workspace, cx)
    });
    gate.tick();
    gate.wait(
        "the Slack chat opens and shows the agent's reply",
        Duration::from_secs(480),
        |gate| {
            let screen = gate.screen();
            if !screen.assistant.is_empty() && !screen.working() {
                Ok(())
            } else {
                Err(screen.brief())
            }
        },
    )?;
    let before = gate.screen().assistant.len();
    let thread = mention["ts"].as_str().unwrap_or_default().to_owned();
    if let Err(error) = gate.slack_mention(&format!("{nonce}-again"), Some(&thread)) {
        return Err(infra(gate.flow, &format!("{error:?}")));
    }
    gate.wait(
        "a reply in the Slack thread reaches the same chat and gets an answer",
        Duration::from_secs(420),
        |gate| {
            let screen = gate.screen();
            if screen.assistant.len() > before && !screen.working() {
                Ok(())
            } else {
                Err(screen.brief())
            }
        },
    )
}

pub(in crate::shell) enum SlackAccess {
    /// The staging host can't replay Slack events for the gate yet.
    Missing(String),
    Failed(String),
}

impl std::fmt::Debug for SlackAccess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing(why) | Self::Failed(why) => f.write_str(why),
        }
    }
}
