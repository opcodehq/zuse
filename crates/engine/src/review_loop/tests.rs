//! The loop against a real engine and a real checkout; only the two agents
//! are fixtures, and they answer from a script.
use super::*;
use crate::EngineCore;
use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use std::collections::VecDeque;
use zuse_protocol::{AgentEvent, DoneStatus, Model, ReasoningLevel, RunRequest, SteeringMode};
use zuse_providers::{Harness, HarnessError, RunControls};

const WRITER: HarnessId = HarnessId::Mock;
const REVIEWER: HarnessId = HarnessId::Codex;

#[derive(Clone)]
enum Turn {
    /// Write this to `code.txt` and finish.
    Write(&'static str),
    Say(&'static str),
    Fail(&'static str),
    /// Never finish on its own.
    Hang,
}

#[derive(Default)]
struct Script {
    turns: Mutex<VecDeque<Turn>>,
    requests: Mutex<Vec<RunRequest>>,
}

struct Agent {
    id: HarnessId,
    script: Arc<Script>,
}

fn done(status: DoneStatus, error: Option<&str>) -> Result<AgentEvent, HarnessError> {
    Ok(AgentEvent::Done {
        status,
        result: None,
        error: error.map(Into::into),
        session_id: None,
    })
}

#[async_trait]
impl Harness for Agent {
    fn id(&self) -> HarnessId {
        self.id
    }
    fn display_name(&self) -> &str {
        "Fixture"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let cwd = request.cwd.clone();
        self.script.requests.lock().unwrap().push(request);
        let turn = self.script.turns.lock().unwrap().pop_front();
        let say = |text: &str| Ok(AgentEvent::TextDelta { text: text.into() });
        let events = match turn.expect("the agent was asked for a turn it has no script for") {
            Turn::Write(text) => {
                std::fs::write(Path::new(&cwd).join("code.txt"), text).unwrap();
                vec![say("Changed code.txt."), done(DoneStatus::Completed, None)]
            }
            Turn::Say(text) => vec![say(text), done(DoneStatus::Completed, None)],
            Turn::Fail(error) => vec![done(DoneStatus::Errored, Some(error))],
            Turn::Hang => {
                let stop = controls.interrupt.clone();
                return Ok(futures::stream::iter([say("Reading…")])
                    .chain(futures::stream::once(async move {
                        stop.cancelled().await;
                        done(DoneStatus::Interrupted, None)
                    }))
                    .boxed());
            }
        };
        Ok(futures::stream::iter(events).boxed())
    }
}

const CLEAN: Turn = Turn::Say("Reads well.\n\nVerdict: clean");
const FINDING: Turn = Turn::Say(
    "[Blocking] code.txt:1 Wrong value\nIt says one.\n[Note] code.txt:1 Terse\n\nVerdict: changes needed",
);

struct Fixture {
    core: EngineCore,
    writer: Arc<Script>,
    reviewer: Arc<Script>,
    dir: tempfile::TempDir,
}

fn git(dir: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

fn assemble(dir: &Path, writer: &[Turn], reviewer: &[Turn]) -> (EngineCore, [Arc<Script>; 2]) {
    let registry = HarnessRegistry::new();
    let scripts = [(WRITER, writer), (REVIEWER, reviewer)].map(|(id, turns)| {
        let script = Arc::new(Script {
            turns: Mutex::new(turns.iter().cloned().collect()),
            requests: Mutex::default(),
        });
        registry.register(Arc::new(Agent {
            id,
            script: script.clone(),
        }));
        script
    });
    let core = EngineCore::assemble(&dir.join("data"), Arc::new(registry), WRITER, None).unwrap();
    core.sessions.set_ipc_port(1);
    (core, scripts)
}

impl Fixture {
    async fn new(max_rounds: u32, writer: &[Turn], reviewer: &[Turn]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("code.txt"), "zero\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-qm", "start"]);
        let (core, [writer, reviewer]) = assemble(dir.path(), writer, reviewer);
        let config = ChatConfig {
            harness: WRITER,
            model: None,
            reasoning: None,
            model_options: Default::default(),
            sandbox: SandboxLevel::WorkspaceWrite,
            plan: false,
        };
        core.workspace
            .create_chat(
                "chat",
                None,
                Some(&core.device_id),
                Some(config),
                Some(repo.to_string_lossy().into_owned()),
            )
            .unwrap();
        core.workspace.rename_chat("chat", "Writer").unwrap();
        core.review_loops
            .set(
                "chat",
                ReviewLoopSettings {
                    enabled: true,
                    reviewer: Some(Reviewer {
                        harness: REVIEWER,
                        model: Some("second".into()),
                        reasoning: None,
                    }),
                    max_rounds,
                },
            )
            .await
            .unwrap();
        Self {
            core,
            writer,
            reviewer,
            dir,
        }
    }

    fn send(&self, text: &str) {
        self.send_to("chat", text);
    }

    fn send_to(&self, chat: &str, text: &str) {
        let request = self
            .core
            .doc_host
            .request_from_chat_row(chat, text)
            .unwrap();
        self.core
            .doc_host
            .queue_command(
                chat,
                SessionCommandPayload::Run {
                    request,
                    message_id: crate::new_id(),
                },
            )
            .unwrap();
    }

    fn rows(&self) -> Vec<ReviewRound> {
        self.core
            .doc_host
            .chat_entries("chat")
            .unwrap()
            .into_iter()
            .flat_map(|e| e.parts)
            .filter_map(|part| match part {
                MessagePart::Review { review, .. } => Some(review),
                _ => None,
            })
            .collect()
    }

    async fn until(&self, what: &str, ready: impl Fn(&Self) -> bool) {
        for _ in 0..1500 {
            if ready(self) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("timed out waiting for {what}: {:?}", self.rows());
    }

    /// Wait for the rounds to read exactly `states` with the loop idle.
    async fn ends_with(&self, states: &[ReviewState]) -> Vec<ReviewRound> {
        self.until(&format!("{states:?}"), |f| {
            f.phase() == ReviewLoopPhase::Idle
                && f.rows().iter().map(|r| r.state).eq(states.iter().copied())
        })
        .await;
        self.rows()
    }

    /// Another conversation works in the same checkout until it is stopped.
    async fn occupy(&self) {
        let chat = self.core.workspace.chat("chat").unwrap().unwrap();
        self.core
            .workspace
            .create_chat(
                "other",
                None,
                Some(&self.core.device_id),
                chat.config,
                chat.cwd,
            )
            .unwrap();
        self.send_to("other", "Read around");
        self.asked(1).await;
    }

    /// Wait until the writer's agent was given its `n`th turn.
    async fn asked(&self, n: usize) {
        self.until("the writer's turn", |f| {
            f.writer.requests.lock().unwrap().len() == n
        })
        .await;
    }

    async fn found(&self) {
        self.until("the findings to wait", |f| {
            f.rows().last().map(|r| r.state) == Some(ReviewState::Found)
        })
        .await;
    }

    fn phase(&self) -> ReviewLoopPhase {
        self.core.review_loops.status("chat").unwrap().phase
    }

    fn reviewing(&self) -> bool {
        self.rows()
            .last()
            .is_some_and(|r| r.state == ReviewState::Reviewing)
            && !self.reviewer.requests.lock().unwrap().is_empty()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clean_first_review_ends_the_loop() {
    let f = Fixture::new(2, &[Turn::Write("one\n")], &[CLEAN]).await;
    f.send("Say one");
    let rows = f.ends_with(&[ReviewState::Clean]).await;
    assert_eq!((rows[0].round, rows[0].findings), (1, 0));

    // The reviewer is an ordinary conversation of the same thread, read-only,
    // and was given the request and this turn's diff.
    let reviewer = f
        .core
        .workspace
        .chat(&rows[0].reviewer_chat_id)
        .unwrap()
        .unwrap();
    assert_eq!(reviewer.thread_id(), "chat");
    assert_eq!(reviewer.title.as_deref(), Some("Review"));
    let request = f.reviewer.requests.lock().unwrap()[0].clone();
    assert!(request.plan && !request.auto_approve);
    assert_eq!(request.model.as_deref(), Some("second"));
    assert!(request.prompt.contains("Say one"));
    assert!(request.prompt.contains("-zero\n+one"));
    f.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn findings_go_to_the_writer_and_the_fix_is_reviewed() {
    let f = Fixture::new(
        3,
        &[Turn::Write("one\n"), Turn::Write("two\n")],
        &[FINDING, CLEAN],
    )
    .await;
    f.send("Say two");
    let rows = f
        .ends_with(&[ReviewState::Findings, ReviewState::Clean])
        .await;
    assert_eq!((rows[0].findings, rows[0].notes, rows[1].round), (1, 1, 2));
    assert_eq!(rows[0].reviewer_chat_id, rows[1].reviewer_chat_id);

    let fix = f.writer.requests.lock().unwrap()[1].prompt.clone();
    assert!(fix.contains("Wrong value\n   It says one."));
    assert!(!fix.contains("Terse"), "notes stay with the reviewer");
    // The second review sees only the fix, and still what was asked.
    let second = f.reviewer.requests.lock().unwrap()[1].prompt.clone();
    assert!(second.contains("-one\n+two") && second.contains("Say two"));
    // The writer's transcript shows the findings, not the whole prompt.
    let entries = f.core.doc_host.chat_entries("chat").unwrap();
    assert!(entries.iter().flat_map(|e| &e.parts).any(|part| matches!(
        part,
        MessagePart::MessageSource { source: MessageSource::Review { text, to_reviewer: false }, .. }
            if text.starts_with("1. code.txt:1 Wrong value")
    )));
    f.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_cap_leaves_the_findings_for_the_next_message() {
    let f = Fixture::new(
        2,
        &[
            Turn::Write("one\n"),
            Turn::Write("three\n"),
            Turn::Say("ok"),
        ],
        &[FINDING, FINDING],
    )
    .await;
    f.send("Say two");
    let rows = f
        .ends_with(&[ReviewState::Findings, ReviewState::CapReached])
        .await;
    assert_eq!(rows[1].findings, 1);
    assert_eq!(f.writer.requests.lock().unwrap().len(), 2);

    f.send("Fix the rest");
    f.until("the next turn", |f| {
        f.writer.requests.lock().unwrap().len() == 3
    })
    .await;
    let next = f.writer.requests.lock().unwrap()[2].prompt.clone();
    assert!(next.contains("Wrong value") && next.ends_with("Fix the rest"));
    // That turn changed nothing, so nothing is reviewed.
    f.until("the turn to be looked at", |f| {
        f.core.review_loops.record("chat").unwrap().at.round == 0
    })
    .await;
    assert_eq!(f.rows().len(), 2);
    f.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_ends_the_review_and_keeps_the_loop_on() {
    let f = Fixture::new(2, &[Turn::Write("one\n")], &[Turn::Hang]).await;
    f.send("Say one");
    f.until("the review", Fixture::reviewing).await;
    // A running turn is not a missing one.
    f.until("the turn to be seen", |f| {
        f.core.review_loops.missing().is_empty()
    })
    .await;
    let status = f.core.review_loops.stop("chat").await.unwrap();
    assert_eq!(status.phase, ReviewLoopPhase::Idle);
    assert!(status.settings.enabled);
    let rows = f.ends_with(&[ReviewState::Stopped]).await;
    let reviewer = rows[0].reviewer_chat_id.clone();
    f.until("the reviewer to stop", |f| {
        !f.core.sessions.turn_in_flight(&reviewer)
    })
    .await;
    f.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_interrupts_the_review_and_its_change_is_reviewed_afresh() {
    let f = Fixture::new(
        2,
        &[Turn::Write("one\n"), Turn::Write("two\n")],
        &[Turn::Hang, CLEAN],
    )
    .await;
    f.send("Say one");
    f.until("the review", Fixture::reviewing).await;
    f.send("Say two instead");
    let rows = f
        .ends_with(&[ReviewState::Interrupted, ReviewState::Clean])
        .await;
    assert_eq!(rows[1].round, 1);
    let second = f.reviewer.requests.lock().unwrap()[1].prompt.clone();
    assert!(second.contains("Say two instead"));
    f.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failing_or_unreadable_review_says_so() {
    let f = Fixture::new(
        2,
        &[Turn::Write("one\n"), Turn::Write("two\n")],
        &[Turn::Fail("Sign in first."), Turn::Say("Looks fine to me")],
    )
    .await;
    f.send("Say one");
    let rows = f.ends_with(&[ReviewState::Failed]).await;
    assert_eq!(rows[0].detail.as_deref(), Some("Sign in first"));
    f.send("Say two");
    let rows = f
        .ends_with(&[ReviewState::Failed, ReviewState::Failed])
        .await;
    assert_eq!(
        rows[1].detail.as_deref(),
        Some("the reviewer gave no verdict")
    );
    f.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_review_cut_short_by_a_restart_runs_again() {
    let mut f = Fixture::new(2, &[Turn::Write("one\n")], &[Turn::Hang]).await;
    f.send("Say one");
    f.until("the review", Fixture::reviewing).await;
    let before = f.rows();
    f.core.shutdown().await;
    let dir = f.dir;
    drop(f.core);
    let (core, [writer, reviewer]) = assemble(dir.path(), &[], &[CLEAN]);
    f = Fixture {
        core,
        writer,
        reviewer,
        dir,
    };
    let rows = f.ends_with(&[ReviewState::Clean]).await;
    assert_eq!(rows[0].reviewer_chat_id, before[0].reviewer_chat_id);
    let again = f.reviewer.requests.lock().unwrap()[0].clone();
    assert!(again.plan && again.prompt.contains("-zero\n+one"));
    f.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn findings_wait_for_a_busy_checkout_and_go_once_it_is_free() {
    let f = Fixture::new(
        2,
        &[Turn::Hang, Turn::Write("one\n"), Turn::Write("two\n")],
        &[FINDING, CLEAN],
    )
    .await;
    f.occupy().await;
    f.send("Say two");
    f.found().await;
    assert_eq!(f.writer.requests.lock().unwrap().len(), 2);
    f.core.sessions.interrupt("other").await.unwrap();
    f.ends_with(&[ReviewState::Findings, ReviewState::Clean])
        .await;
    f.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_before_the_findings_went_out_keeps_them() {
    let f = Fixture::new(
        2,
        &[
            Turn::Hang,
            Turn::Write("one\n"),
            Turn::Say("ok"),
            Turn::Say("ok"),
        ],
        &[FINDING],
    )
    .await;
    f.occupy().await;
    f.send("Say two");
    f.found().await;
    f.send("Wait, why?");
    let rows = f.ends_with(&[ReviewState::Interrupted]).await;
    assert_eq!(
        rows[0].summary(),
        "Stopped by your message, 1 finding left, 1 note"
    );
    f.asked(3).await;
    f.until("that turn's end", |f| {
        !f.core.sessions.turn_in_flight("chat")
    })
    .await;
    f.send("Go on");
    f.asked(4).await;
    let requests = f.writer.requests.lock().unwrap().clone();
    assert!(
        requests[2..]
            .iter()
            .any(|r| r.prompt.contains("Wrong value"))
    );
    f.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_before_the_findings_went_out_keeps_them() {
    let f = Fixture::new(
        2,
        &[Turn::Hang, Turn::Write("one\n"), Turn::Say("ok")],
        &[FINDING],
    )
    .await;
    f.occupy().await;
    f.send("Say two");
    f.found().await;
    f.core.review_loops.stop("chat").await.unwrap();
    let rows = f.ends_with(&[ReviewState::Stopped]).await;
    assert_eq!(rows[0].summary(), "Stopped, 1 finding left, 1 note");
    f.send("Fix it");
    f.asked(3).await;
    let next = f.writer.requests.lock().unwrap()[2].prompt.clone();
    assert!(next.contains("Wrong value"));
    f.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fix_that_is_stopped_or_fails_is_not_reviewed() {
    let f = Fixture::new(
        3,
        &[
            Turn::Write("one\n"),
            Turn::Hang,
            Turn::Write("three\n"),
            Turn::Fail("Out of credits."),
        ],
        &[FINDING, FINDING],
    )
    .await;
    f.send("Say two");
    f.asked(2).await;
    f.until("the fix", |f| f.phase() == ReviewLoopPhase::Fixing)
        .await;
    f.core.review_loops.stop("chat").await.unwrap();
    // The findings did go out, and the row still says so.
    f.ends_with(&[ReviewState::Findings]).await;
    f.core.sessions.interrupt("chat").await.unwrap();
    f.until("the fix to stop", |f| {
        !f.core.sessions.turn_in_flight("chat")
    })
    .await;

    f.send("Say two, please");
    f.asked(4).await;
    f.ends_with(&[ReviewState::Findings, ReviewState::Findings])
        .await;
    assert_eq!(f.reviewer.requests.lock().unwrap().len(), 2);
    f.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fix_cut_short_by_a_restart_ends_the_loop() {
    let mut f = Fixture::new(2, &[Turn::Write("one\n"), Turn::Hang], &[FINDING]).await;
    f.send("Say two");
    f.asked(2).await;
    f.core.shutdown().await;
    let dir = f.dir;
    drop(f.core);
    let (core, [writer, reviewer]) = assemble(dir.path(), &[], &[]);
    f = Fixture {
        core,
        writer,
        reviewer,
        dir,
    };
    assert_eq!(f.phase(), ReviewLoopPhase::Fixing);
    f.ends_with(&[ReviewState::Findings]).await;
    f.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_round_that_cannot_start_gets_a_row_of_its_own() {
    let f = Fixture::new(2, &[Turn::Write("one\n")], &[CLEAN]).await;
    f.send("Say one");
    f.ends_with(&[ReviewState::Clean]).await;
    let loops = &f.core.review_loops;
    let turn = loops.turn_of("chat");
    let held = turn.lock().await;
    let mut record = loops.record("chat").unwrap();
    record.at = Position {
        stage: Stage::Checking,
        round: 2,
    };
    loops.commit(record).unwrap();
    loops.fail("chat", "No agent here can review");
    drop(held);
    let rows = f
        .ends_with(&[ReviewState::Clean, ReviewState::Failed])
        .await;
    assert_eq!((rows[0].round, rows[1].round), (1, 2));
    f.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deleted_chat_takes_its_loop_along() {
    let f = Fixture::new(2, &[], &[]).await;
    assert!(f.core.review_loops.record("chat").is_some());
    f.core.workspace.delete_chat("chat").unwrap();
    f.until("the loop to go", |f| {
        f.core.review_loops.record("chat").is_none()
    })
    .await;
    f.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_default_covers_new_chats_only_and_never_the_reviewer() {
    let f = Fixture::new(2, &[Turn::Write("one\n")], &[CLEAN]).await;
    let loops = &f.core.review_loops;
    f.core
        .workspace
        .create_chat("old", None, Some(&f.core.device_id), None, None)
        .unwrap();
    tokio::time::sleep(Duration::from_millis(5)).await;
    loops
        .set_defaults(ReviewLoopSettings {
            enabled: true,
            max_rounds: 40,
            ..Default::default()
        })
        .unwrap();
    let repo = f.dir.path().join("repo").to_string_lossy().into_owned();
    f.core
        .workspace
        .create_chat("new", None, Some(&f.core.device_id), None, Some(repo))
        .unwrap();
    assert!(!loops.observe("old").await.unwrap().settings.enabled);
    let new = loops.observe("new").await.unwrap();
    assert!(new.settings.enabled);
    assert_eq!(new.settings.max_rounds, 5);
    // The writer's agent is not the one that reviews.
    assert_eq!(new.automatic_reviewer.unwrap().harness, REVIEWER);
    // Without a Git project there is nothing to review.
    let folder = f.dir.path().to_string_lossy().into_owned();
    f.core
        .workspace
        .create_chat("folder", None, Some(&f.core.device_id), None, Some(folder))
        .unwrap();
    let folder = loops.observe("folder").await.unwrap();
    assert!(!folder.settings.enabled && folder.unavailable.is_some());

    f.send("Say one");
    let rows = f.ends_with(&[ReviewState::Clean]).await;
    let reviewer = loops.observe(&rows[0].reviewer_chat_id).await.unwrap();
    assert!(!reviewer.settings.enabled && reviewer.unavailable.is_some());
    f.core.shutdown().await;
}
