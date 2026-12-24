//! Flows 6-10: the owner's everyday flows from AGENTS.md ("Verification
//! means real usage") that flows 1-5 do not cover, asserted on what the
//! window shows: the conversation in front, its working line, its question
//! card and its connection strip. Each reads the conversation in front
//! through the shell's own resolver (`conversation_state`), so the same
//! checks hold whether a cloud Intern opens as a cloud conversation (main)
//! or as another computer's conversation (`swarajbachu/intern-kickoff-on-start`).
//!
//! 6. A new cloud Intern reads as starting at once, then says hello and asks
//!    its first question without the user sending anything; answering the
//!    card is accepted and gets a reply.
//! 7. An Intern worker thread starts, stays in the bar above the composer and
//!    is working in the Threads tab until it ends, also in an app opened
//!    meanwhile; its transcript is visible while it runs, and its result
//!    reaches the Intern.
//! 8. A team computer's chat stays connected for two minutes with no socket
//!    churn and no strip.
//! 9. A staging API restart under an open chat shows no reconnect strip at
//!    all (flow 3 tolerates "Reconnecting"; this one does not).
//! 10. A Slack @mention (a signed event replayed by the staging host) starts a
//!     chat the app lists and opens, the agent replies, and a reply in the
//!     Slack thread reaches the same chat.
use super::cloud_chat;
use super::intern;
use super::*;
use crate::turn_activity::Line;
use zuse_protocol::presentation::intern_threads::ThreadMark;

/// The conversation in front, as the window shows it.
#[derive(Debug, Default)]
pub(super) struct Screen {
    /// Which view hosts it: "cloud", "other computer" or "this computer".
    pub(super) host: &'static str,
    pub(super) chat: Option<String>,
    pub(super) intern: bool,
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
            "{} conversation {:?} (Intern {}), {} entries, {} agent messages (last ends {:?}), line {}, question {:?}, strip {:?}, live {:?}",
            self.host,
            self.chat,
            self.intern,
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
    pub(super) fn working(&self) -> bool {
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
            // The one test for the Intern surface (`front_is_intern_coordinator`).
            let intern = state.selected_chat_is_intern_coordinator();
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
                intern,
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

    /// The thread opened last in the side panel beside the chat, as
    /// subagents open there: what it shows and whether it runs.
    fn side_thread(&mut self) -> Option<SideThread> {
        let shell = self.shell.clone();
        self.cx.update(|_, cx| {
            let surface = shell.read(cx).chat(cx);
            let (_, tab) = surface.subagent_tabs.iter().max_by_key(|(id, _)| **id)?;
            let state = tab.state.read(cx);
            let transcript = state.sub_transcript(&tab.doc_id);
            let streaming = transcript.iter().any(|entry| {
                entry.role == zuse_model::MessageRole::Assistant
                    && entry.status == Some(zuse_model::MessageStatus::Streaming)
            });
            let working = state
                .session_for(&tab.doc_id)
                .is_some_and(|session| session.status == zuse_protocol::SessionStatus::Working);
            Some(SideThread {
                title: tab.title.to_string(),
                entries: transcript.len(),
                running: streaming || working,
                answered: transcript
                    .iter()
                    .any(|entry| entry.role == zuse_model::MessageRole::Assistant),
            })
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
    /// Type `text` and press the queue chord: it waits behind the running
    /// turn.
    pub(super) fn queue_behind_turn(&mut self, text: &str) {
        let shell = self.shell.clone();
        let composer = self
            .cx
            .update(|_, cx| shell.read(cx).conversation_composer(cx));
        composer.update(self.cx, |composer, cx| {
            composer
                .input
                .update(cx, |input, cx| input.set_text(text, cx));
            composer.queue_for_test(cx);
        });
        self.tick();
    }
}

/// A thread open beside the chat, as [`Gate::side_thread`] reads it.
struct SideThread {
    title: String,
    entries: usize,
    running: bool,
    answered: bool,
}

impl SideThread {
    fn brief(&self) -> String {
        format!(
            "thread {:?} beside the chat: {} entries, {}",
            self.title,
            self.entries,
            if self.running { "running" } else { "idle" }
        )
    }
}

const KICKOFF_PURPOSE: &str = "Release gate check. When you start, say hello in one sentence and ask \
your first question with your question tool, as you always do. After the answer, reply in one \
short sentence and stop. Do not start any work.";

/// Flow 6: the kickoff, the first question and its answer.
pub(super) fn intern_kickoff(gate: &mut Gate) -> Result<(), String> {
    let id = intern::create(gate, KICKOFF_PURPOSE)?;
    let checked = kickoff(gate, &id);
    let deleted = intern::delete(gate, &id);
    checked.and(deleted)
}

pub(super) fn kickoff(gate: &mut Gate, _id: &str) -> Result<(), String> {
    let asked = ask(gate)?;
    answer(gate, &asked, Duration::from_secs(60))?;
    Ok(())
}

/// A new Intern's conversation is in front, reads as starting at once, and
/// says hello and asks its first question with nothing sent. Returns the
/// screen showing the question card.
pub(super) fn ask(gate: &mut Gate) -> Result<Screen, String> {
    // At once: the Intern's conversation in front, reading as starting.
    let starting = gate.wait(
        "the new Intern's conversation is in front and reads as starting at once",
        Duration::from_secs(10),
        |gate| {
            let screen = gate.screen();
            if screen.intern && (screen.working() || !screen.assistant.is_empty()) {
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
        "the Intern says hello and asks its first question without the user sending anything",
        Duration::from_secs(480),
        |gate| {
            let screen = gate.screen();
            if lines.last() != Some(&screen.line) {
                lines.push(screen.line.clone());
            }
            if screen.line.contains("Agent working") {
                return Err(format!(
                    "the generic \"Agent working…\" line instead of the Intern's: {}",
                    screen.brief()
                ));
            }
            match &screen.question {
                Some(_) if !screen.assistant.is_empty() && screen.intern => Ok(screen),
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
    Ok(asked)
}

/// Answer the question card in front as a person does, every page of it;
/// the card goes away and the Intern replies. `asked` is the screen that
/// showed the card; the card must go away within `accepted`. Returns the
/// reply.
pub(super) fn answer(
    gate: &mut Gate,
    asked: &Screen,
    accepted: Duration,
) -> Result<String, String> {
    // Answer the card as a person does. A reply after an answered question
    // continues the same agent message (the question is a tool call inside
    // the turn), so it is told by a code word only the answer holds.
    let code = format!("hello{}", super::team_intern::nonce());
    let text = format!(
        "Just say hello back in one short sentence that has the code word {code} in it; \
         there is no work today."
    );
    let before = asked.assistant.join("\n");
    let mut answered = gate.question_page();
    let how = gate.send(&text)?;
    gate.note(format!("answered the question: {how}"));
    // A card with several questions shows them one page at a time and
    // submits after the last: answer each page, as a person does. Pages are
    // told apart by card and page, since two can ask the same text.
    let mut pages = 1;
    gate.wait(
        "the answer is accepted: the question card goes away",
        accepted,
        |gate| {
            let screen = gate.screen();
            let page = gate.question_page();
            match &screen.question {
                None => Ok(()),
                Some((next, _)) if page.is_some() && page != answered && pages < 8 => {
                    answered = page;
                    let how = gate.send(&text)?;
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
        "the Intern replies to the answer",
        Duration::from_secs(420),
        |gate| {
            let screen = gate.screen();
            if last_note.elapsed() > Duration::from_secs(60) {
                last_note = Instant::now();
                gate.note(format!("waiting for the reply: {}", screen.brief()));
            }
            let now = screen.assistant.join("\n");
            if now.contains(&code) && !screen.working() {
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
    Ok(reply)
}

const WORKER_PURPOSE: &str = "Release gate check for worker threads. Do exactly what the owner asks \
and nothing more. Never ask questions; when the owner gives you a task, start it at once.";

/// How soon after a thread starts its transcript must be on screen. The
/// loopback stack's computers start in about a second; a hosted one has to
/// boot first.
const TRANSCRIPT_LIMIT: Duration = Duration::from_secs(10);
const TRANSCRIPT_LIMIT_HOSTED: Duration = Duration::from_secs(120);

/// Flow 7: a worker thread starts, shows its transcript while it runs, and
/// its result reaches the Intern.
pub(super) fn intern_worker_thread(gate: &mut Gate) -> Result<(), String> {
    let id = intern::create(gate, WORKER_PURPOSE)?;
    let checked = worker_thread(gate, &id);
    let deleted = intern::delete(gate, &id);
    checked.and(deleted)
}

fn worker_thread(gate: &mut Gate, id: &str) -> Result<(), String> {
    let state = gate.state.clone();
    intern::computer_comes_up(gate, id)?;
    gate.wait(
        "the Intern's conversation is in front",
        Duration::from_secs(60),
        |gate| {
            let screen = gate.screen();
            if screen.intern {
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
                .interns
                .iter()
                .find(|z| z.id == id)
                .map(|z| z.coordinator_chat_id.clone())
        })
        .ok_or_else(|| gate.failure("the Intern is listed", "missing"))?;
    // The request holds a sum, never the token: only the command's output does.
    let (left, right) = (
        uuid::Uuid::new_v4().as_fields().0 % 900_000,
        uuid::Uuid::new_v4().as_fields().0 % 900_000,
    );
    let token = format!("gate-worker-{}", 100_000 + left + right);
    let how = gate.send(&format!(
        "Start one worker thread now. Its objective: run the shell command `sleep 90; echo gate-worker-$((100000 + {left} + {right}))` \
         and report the output. When it reports, tell me the output in one sentence. Do nothing else."
    ))?;
    gate.note(format!("asked for a worker thread: {how}"));
    // A thread appears where the user sees it: the strip above the
    // Intern's composer, read from the same entries it paints.
    let mut last_note = Instant::now();
    let worker = gate.wait(
        "a worker thread starts under the Intern",
        Duration::from_secs(480),
        |gate| {
            let (strip, _) = gate.threads();
            if let Some((chat, _)) = strip.iter().find(|(_, mark)| {
                *mark != ThreadMark::Queued
            }) {
                return Ok(chat.clone());
            }
            let listed = gate.cx.update(|_, cx| {
                state
                    .read(cx)
                    .interns
                    .iter()
                    .find(|z| z.id == id)
                    .map_or(0, |z| z.workers.len())
            });
            // What the coordinator did with the request, read fresh each
            // time, so a timeout names its latest tool calls.
            let screen = gate.screen();
            if last_note.elapsed() > Duration::from_secs(60) {
                last_note = Instant::now();
                gate.note(format!(
                    "waiting for a thread: strip {strip:?}; this computer's Intern row lists {listed}; {}; coordinator tools {:?}",
                    screen.brief(),
                    screen.tools
                ));
            }
            Err(format!(
                "{} threads in the strip, none started (this computer's Intern row lists {listed}; coordinator tools {:?})",
                strip.len(),
                screen.tools
            ))
        },
    )?;
    let screen = gate.screen();
    gate.note(format!(
        "worker thread {worker}; coordinator tools {:?}",
        screen.tools
    ));
    // The bar and the Threads tab say it works for as long as it does: past
    // its computer being ready, with nothing opened, and in an app that was
    // closed and opened again meanwhile.
    thread_stays_at_work(gate, &worker, AT_WORK)?;
    gate.restart_app()?;
    gate.wait(
        "the opened app shows the running thread above the Intern's composer",
        Duration::from_secs(20),
        |gate| match gate.thread_at_work(&worker) {
            true => Ok(()),
            false => {
                let threads = gate.threads();
                Err(format!("(bar, tab) {threads:?}; {}", gate.screen().brief()))
            }
        },
    )?;
    thread_stays_at_work(gate, &worker, Duration::from_secs(3))?;
    let shell = gate.shell.clone();
    // Click the thread's row once, as a person does. Clicking again until it
    // had content hid a thread that opened on the wrong computer and only
    // filled 20-30 s later (ZUSE-314).
    let started = Instant::now();
    shell.update(gate.cx, |shell, cx| {
        let key = shell.chat_surface.read(cx).front_computer_key();
        shell.open_intern_chat_on(&key, worker.clone(), cx)
    });
    let limit = if target().name == "staging" {
        TRANSCRIPT_LIMIT_HOSTED
    } else {
        TRANSCRIPT_LIMIT
    };
    let mut seen_running = false;
    let mut last_side = String::new();
    let opened = gate.wait(
        "the thread's transcript is visible while it runs",
        limit,
        |gate| {
            // It opens beside the Intern's chat, which stays in front.
            let screen = gate.screen();
            let side = gate.side_thread();
            // When it opened, filled and finished, for a failure to be read.
            let now = side
                .as_ref()
                .map_or("nothing beside the chat".into(), SideThread::brief);
            if last_side != now {
                gate.note(format!("beside the chat: {now}"));
                last_side = now;
            }
            let Some(side) = side else {
                return Err(format!("no thread beside the chat; {}", screen.brief()));
            };
            if !screen.intern {
                return Err(format!(
                    "the thread replaced the Intern's chat: {}",
                    screen.brief()
                ));
            }
            let on_thread = side.entries > 0;
            if on_thread && side.running {
                seen_running = true;
                return Ok(side.brief());
            }
            if on_thread && !side.running && side.answered {
                return Err(format!(
                    "the thread's transcript only showed once it had finished: {}",
                    side.brief()
                ));
            }
            Err(side.brief())
        },
    )?;
    gate.note(format!(
        "thread while running, {:.1}s after it started: {opened}",
        started.elapsed().as_secs_f32()
    ));
    gate.expect(
        "the thread was seen running with its transcript",
        seen_running,
        opened,
    )?;
    // The result reaches the Intern: its conversation reports the token.
    let mut last_open = Instant::now() - Duration::from_secs(60);
    let reported = gate.wait(
        "the thread's result reaches the Intern's conversation",
        Duration::from_secs(480),
        |gate| {
            if last_open.elapsed() > Duration::from_secs(30) {
                last_open = Instant::now();
                let coordinator = coordinator.clone();
                shell.update(gate.cx, |shell, cx| {
                    let key = shell.chat_surface.read(cx).front_computer_key();
                    shell.open_intern_chat_on(&key, coordinator, cx)
                });
            }
            let screen = gate.screen();
            match screen.assistant.iter().find(|text| text.contains(&token)) {
                Some(text) if screen.intern => Ok(text.clone()),
                _ => Err(screen.brief()),
            }
        },
    )?;
    gate.wait(
        "the finished thread leaves the bar and is done in the Threads tab",
        Duration::from_secs(10),
        |gate| {
            let (bar, tab) = gate.threads();
            let done = tab
                .iter()
                .any(|(chat, mark)| *chat == worker && *mark == ThreadMark::Done);
            if bar.is_empty() && done {
                Ok(())
            } else {
                let row = gate.thread_row(&worker);
                Err(format!("bar {bar:?}, tab {tab:?}, listed computer {row}"))
            }
        },
    )?;
    gate.note(format!(
        "Intern reported: {:?}",
        reported.chars().take(160).collect::<String>()
    ));
    Ok(())
}

/// How long a running thread is watched: well past its computer's start.
const AT_WORK: Duration = Duration::from_secs(35);

/// Fail the moment the bar or the Threads tab says thread `worker` is not at
/// work, for `time`.
fn thread_stays_at_work(gate: &mut Gate, worker: &str, time: Duration) -> Result<(), String> {
    let since = Instant::now();
    while since.elapsed() < time {
        if !gate.thread_at_work(worker) {
            let (bar, tab) = gate.threads();
            let row = gate.thread_row(worker);
            return Err(gate.failure(
                "a running thread stays in the bar and is working in the Threads tab",
                &format!(
                    "after {:.1}s: bar {bar:?}, tab {tab:?}, listed computer {row}",
                    since.elapsed().as_secs_f32()
                ),
            ));
        }
        gate.tick();
    }
    let row = gate.thread_row(worker);
    gate.note(format!("ok: at work for {time:?}; listed computer {row}"));
    Ok(())
}

impl Gate<'_> {
    /// The Intern's threads in front: the bar above its composer, then its
    /// Threads tab.
    fn threads(&mut self) -> (Vec<(String, ThreadMark)>, Vec<(String, ThreadMark)>) {
        let shell = self.shell.clone();
        shell.read_with(self.cx, |shell, cx| {
            let surface = shell.chat_surface.read(cx);
            (surface.gate_thread_strip(cx), surface.gate_threads_tab(cx))
        })
    }

    fn thread_at_work(&mut self, worker: &str) -> bool {
        let (bar, tab) = self.threads();
        let working = |list: &[(String, ThreadMark)]| {
            list.iter()
                .any(|(chat, mark)| chat == worker && *mark == ThreadMark::Working)
        };
        working(&bar) && working(&tab)
    }

    /// What the account's list says of the thread's computer.
    fn thread_row(&mut self, worker: &str) -> String {
        let state = self.state.clone();
        self.cx.update(|_, cx| {
            let state = state.read(cx);
            state
                .interns
                .iter()
                .flat_map(|z| state.cloud_intern_thread_rows(&z.id, cx))
                .find(|(owner, _)| owner.thread_id == worker)
                .map_or("not listed".into(), |(_, row)| {
                    format!("state {}, turn {}", row["state"], row["turn"])
                })
        })
    }
}

/// How long a team computer's chat is watched.
const TEAM_WATCH: Duration = Duration::from_secs(120);

/// Flow 8: a team computer's chat stays connected, quietly, for two minutes.
pub(super) fn team_chat_stays_connected(gate: &mut Gate) -> Result<(), String> {
    if target().team_chat {
        super::team_intern::switch_to_team(gate)?;
    }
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
    let word = format!("again{}", super::team_intern::nonce());
    gate.send(&format!("Reply with the single word: {word}"))?;
    gate.wait(
        "a message after the deploy gets its reply",
        Duration::from_secs(420),
        |gate| gate.reply_to(&word, &word).map(drop),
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
        |gate| gate.reply_to(nonce, "").map(drop),
    )?;
    let again = format!("{nonce}-again");
    let thread = mention["ts"].as_str().unwrap_or_default().to_owned();
    if let Err(error) = gate.slack_mention(&again, Some(&thread)) {
        return Err(infra(gate.flow, &format!("{error:?}")));
    }
    gate.wait(
        "a reply in the Slack thread reaches the same chat and gets an answer",
        Duration::from_secs(420),
        |gate| gate.reply_to(&again, "").map(drop),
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
