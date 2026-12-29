//! Restart round-trip + harness resume continuity (the "chats forget everything
//! after an app restart" regression): the EMBED assembly (`EngineCore::assemble`)
//! is run twice over one data dir, asserting
//! - chats + transcripts survive a graceful shutdown → relaunch;
//! - the next run in an existing chat carries the chat's stored harness-native
//!   session id as `RunRequest.resume` (engine-owned, zuse sessions.ts:736);
//! - a kill -9 style crash recovers the session id from the run journal
//!   (zuse recoverDraft, sessions.ts:538-552) and stamps streaming entries
//!   `aborted`;
//! - resume is cwd-scoped (harness session stores are keyed by cwd);
//! - a startup crash retries once with the resume kept, and a helper that is
//!   down hard never tombstones the stored session id;
//! - a steer with no live run after a restart dispatches as a new turn that
//!   still resumes the prior conversation.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;

use zuse_doc::{
    MessagePart, MessageRole, MessageStatus, SessionCommandPayload, SessionDoc, SessionMessageEntry,
};
use zuse_engine::{EngineCore, HarnessRegistry, RunJournal};
use zuse_protocol::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SteeringMode,
};
use zuse_providers::{Harness, HarnessError, RunControls};
use zuse_sync::DocsStore;

const CHAT: &str = "chat-restart";

type RequestLog = Arc<Mutex<Vec<RunRequest>>>;

fn run_request(prompt: &str, cwd: &str) -> RunRequest {
    RunRequest {
        plan: false,
        mcp: None,
        prompt: prompt.into(),
        harness: None,
        model: None,
        reasoning: None,
        model_options: Default::default(),
        cwd: cwd.into(),
        sandbox: SandboxLevel::DangerFullAccess,
        auto_approve: true,
        attachments: Vec::new(),
        worktree: None,
        resume: None,
    }
}

/// Records every `RunRequest` it receives (the resume-injection probe). A
/// successful run emits `SessionStarted{session_id}` … `Done{session_id}`;
/// while `fail_starts` is positive, a run dies the way a crashed agent child
/// does — an errored Done before any session starts — decrementing the
/// counter (so a transient spawn blip is one failure, a helper that is down
/// hard is `u32::MAX`).
struct RecordingHarness {
    requests: RequestLog,
    session_id: String,
    fail_starts: Arc<Mutex<u32>>,
}

#[async_trait]
impl Harness for RecordingHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Recording"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[ReasoningLevel::Medium]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        _controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        self.requests
            .lock()
            .expect("request log")
            .push(request.clone());
        let fail = {
            let mut left = self.fail_starts.lock().expect("fail counter");
            if *left > 0 {
                *left -= 1;
                true
            } else {
                false
            }
        };
        let events: Vec<Result<AgentEvent, HarnessError>> = if fail {
            vec![Ok(AgentEvent::Done {
                status: DoneStatus::Errored,
                result: None,
                error: Some("Recording exited unexpectedly (exit code 1): boom".into()),
                session_id: None,
            })]
        } else {
            vec![
                Ok(AgentEvent::SessionStarted {
                    harness: HarnessId::Mock,
                    model: "mock-1".into(),
                    tools: vec![],
                    cwd: request.cwd.clone(),
                    session_id: self.session_id.clone(),
                    assistant_message_id: "a-1".into(),
                }),
                Ok(AgentEvent::TextDelta {
                    text: format!("ack: {}", request.prompt),
                }),
                Ok(AgentEvent::Done {
                    status: DoneStatus::Completed,
                    result: None,
                    error: None,
                    session_id: Some(self.session_id.clone()),
                }),
            ]
        };
        Ok(futures::stream::iter(events).boxed())
    }
}

struct UpdatingHarness;

#[async_trait]
impl Harness for UpdatingHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Updating"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[ReasoningLevel::Medium]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let started = AgentEvent::SessionStarted {
            harness: HarnessId::Mock,
            model: "mock-1".into(),
            tools: vec![],
            cwd: request.cwd,
            session_id: "update-session".into(),
            assistant_message_id: "update-reply".into(),
        };
        Ok(futures::stream::once(async { Ok(started) })
            .chain(futures::stream::once(async move {
                controls.interrupt.cancelled().await;
                Ok(AgentEvent::Done {
                    status: DoneStatus::Interrupted,
                    result: None,
                    error: None,
                    session_id: Some("update-session".into()),
                })
            }))
            .boxed())
    }
}

#[tokio::test]
async fn update_restart_resumes_unfinished_turn_without_duplicate_user_message() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("data");
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(UpdatingHarness));
    let core = EngineCore::assemble(&dir, Arc::new(registry), HarnessId::Mock, None).unwrap();
    pre_title(&core);
    queue_run(&core, "finish this task", "/tmp", "update-user");
    wait_for(
        || stored_harness_session(&core).is_some(),
        "agent session to start",
    )
    .await;
    core.sessions.checkpoint_for_update().unwrap();
    core.shutdown().await;
    drop(core);

    let requests: RequestLog = Default::default();
    let core = assemble(
        &dir,
        RecordingHarness {
            requests: requests.clone(),
            session_id: "updated-session".into(),
            fail_starts: Default::default(),
        },
    );
    wait_for(
        || complete_assistant_count(&core) == 1,
        "unfinished task to resume after update",
    )
    .await;
    {
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert!(requests[0].prompt.contains("finish this task"));
        assert!(
            requests[0]
                .prompt
                .contains("Your last turn was interrupted before it finished."),
            "a resumed turn must not read as a brand new request"
        );
        assert!(
            requests[0].auto_approves_tools(),
            "a resumed turn keeps the access it started with"
        );
        assert_eq!(requests[0].cwd, "/tmp");
        assert_eq!(requests[0].resume.as_deref(), Some("update-session"));
    }
    let users: Vec<_> = entries_now(&core)
        .into_iter()
        .filter(|entry| entry.role == MessageRole::User)
        .collect();
    assert_eq!(users.len(), 1);
    assert!(
        matches!(&users[0].parts[0], MessagePart::Text { text, .. } if text == "finish this task"),
        "the transcript keeps what the user wrote"
    );
    core.shutdown().await;
    drop(core);

    // A later launch must not repeat the already resumed, completed turn.
    let core = assemble(
        &dir,
        RecordingHarness {
            requests: requests.clone(),
            session_id: "later-session".into(),
            fail_starts: Default::default(),
        },
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(requests.lock().unwrap().len(), 1);
    core.shutdown().await;
}

fn assemble(dir: &std::path::Path, harness: RecordingHarness) -> EngineCore {
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(harness));
    EngineCore::assemble(dir, Arc::new(registry), HarnessId::Mock, None)
        .expect("engine core assembles")
}

fn queue_run(core: &EngineCore, prompt: &str, cwd: &str, message_id: &str) {
    core.doc_host
        .queue_command(
            CHAT,
            SessionCommandPayload::Run {
                request: run_request(prompt, cwd),
                message_id: message_id.into(),
            },
        )
        .expect("queue run command");
}

async fn wait_for<F>(predicate: F, what: &str)
where
    F: FnMut() -> bool,
{
    wait_for_within(predicate, what, Duration::from_secs(10)).await;
}

async fn wait_for_within<F>(mut predicate: F, what: &str, deadline: Duration)
where
    F: FnMut() -> bool,
{
    let deadline = tokio::time::Instant::now() + deadline;
    while !predicate() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
}

/// Tolerant read for hot-polling predicates (mirrors e2e.rs `entries_now`).
fn entries_now(core: &EngineCore) -> Vec<SessionMessageEntry> {
    core.doc_host
        .open(CHAT)
        .ok()
        .and_then(|h| h.doc().read_entries().ok())
        .unwrap_or_default()
}

fn complete_assistant_count(core: &EngineCore) -> usize {
    entries_now(core)
        .iter()
        .filter(|e| e.role == MessageRole::Assistant && e.status == Some(MessageStatus::Complete))
        .count()
}

fn stored_harness_session(core: &EngineCore) -> Option<(String, Option<String>)> {
    let chat = core
        .workspace
        .chat(CHAT)
        .expect("read chat row")
        .expect("chat row exists");
    chat.harness_session_id
        .map(|id| (id, chat.harness_session_cwd))
}

/// Create + name the chat row up front so the auto-titler (which runs its own
/// harness request after a completed exchange on an UNTITLED chat) stays out
/// of the recorded request log.
fn pre_title(core: &EngineCore) {
    core.workspace
        .create_space("space-restart", &core.device_id, "/tmp", None, false)
        .expect("create space row");
    core.workspace
        .create_chat(CHAT, Some("space-restart"), None, None, None)
        .expect("create chat row");
    core.workspace
        .rename_chat(CHAT, "Pre-titled")
        .expect("rename chat");
}

/// One full turn in a fresh engine over `dir`, then graceful shutdown — the
/// "before restart" phase shared by the tests below.
async fn run_one_turn_and_shutdown(dir: &std::path::Path, requests: &RequestLog, session: &str) {
    let core = assemble(
        dir,
        RecordingHarness {
            requests: requests.clone(),
            session_id: session.into(),
            fail_starts: Default::default(),
        },
    );
    pre_title(&core);
    queue_run(
        &core,
        "remember the codeword PINEAPPLE",
        "/tmp",
        "msg-user-1",
    );
    wait_for(
        || complete_assistant_count(&core) == 1,
        "first turn to complete",
    )
    .await;
    core.shutdown().await;
    drop(core);
}

#[tokio::test]
async fn restart_roundtrip_restores_chats_transcript_and_resume() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("data");
    let requests: RequestLog = Arc::new(Mutex::new(Vec::new()));

    run_one_turn_and_shutdown(&dir, &requests, "hs-restart-1").await;
    assert_eq!(
        requests.lock().unwrap()[0].resume,
        None,
        "a chat's first run must start a fresh harness session"
    );

    // Relaunch over the same data dir (the embedded-engine restart path).
    let core = assemble(
        &dir,
        RecordingHarness {
            requests: requests.clone(),
            session_id: "hs-restart-2".into(),
            fail_starts: Default::default(),
        },
    );

    // Sidebar state survived: the chat row is back with its cwd, preview, and
    // the stored harness session (cwd-scoped).
    let chats = core.workspace.read_chats().expect("read chats");
    assert_eq!(chats.len(), 1, "chat row survives restart: {chats:#?}");
    assert_eq!(chats[0].id, CHAT);
    assert_eq!(chats[0].cwd.as_deref(), Some("/tmp"));
    assert!(chats[0].last_message_preview.is_some());
    assert_eq!(
        stored_harness_session(&core),
        Some(("hs-restart-1".into(), Some("/tmp".into())))
    );

    // Transcript survived: user + completed assistant entry, texts intact.
    let entries = entries_now(&core);
    assert_eq!(
        entries.len(),
        2,
        "transcript survives restart: {entries:#?}"
    );
    assert_eq!(entries[0].id, "msg-user-1");
    assert_eq!(entries[0].role, MessageRole::User);
    assert_eq!(entries[1].role, MessageRole::Assistant);
    assert_eq!(entries[1].status, Some(MessageStatus::Complete));
    assert!(matches!(
        &entries[1].parts[0],
        MessagePart::Text { text, .. } if text.contains("PINEAPPLE")
    ));

    // The next run resumes the SAME harness conversation: the engine injects
    // the stored session id even though the caller sent `resume: None`.
    queue_run(&core, "what was the codeword?", "/tmp", "msg-user-2");
    wait_for(
        || complete_assistant_count(&core) == 2,
        "second turn to complete",
    )
    .await;
    {
        let log = requests.lock().unwrap();
        assert_eq!(log.len(), 2);
        assert_eq!(
            log[1].resume.as_deref(),
            Some("hs-restart-1"),
            "post-restart dispatch must resume the stored harness session"
        );
    }
    // The fresh turn's session id replaces the stored one.
    assert_eq!(
        stored_harness_session(&core),
        Some(("hs-restart-2".into(), Some("/tmp".into())))
    );
    core.shutdown().await;
}

#[tokio::test]
async fn kill_crash_recovers_resume_from_journal_and_stamps_aborted() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("data");
    std::fs::create_dir_all(&dir).unwrap();
    // Pin the device id so the manufactured streaming entry counts as OURS.
    std::fs::write(dir.join("device-id"), "dev-crash").unwrap();

    // Manufacture the on-disk state a kill -9 mid-run leaves behind:
    // - a chat doc snapshot whose assistant entry is still `streaming`;
    // - a journal whose last event is NOT `Done` (run died mid-stream), holding
    //   the only copy of the harness session id (the debounced workspace-row
    //   write never landed).
    {
        let store = DocsStore::open(dir.join("workspaces/local/local")).unwrap();
        let doc = SessionDoc::init(CHAT).unwrap();
        doc.push_message(&SessionMessageEntry {
            id: "msg-user-1".into(),
            role: MessageRole::User,
            parts: vec![MessagePart::Text {
                id: "t0".into(),
                text: "long task".into(),
            }],
            created_at: 1,
            device_id: "dev-crash".into(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        })
        .unwrap();
        doc.push_message(&SessionMessageEntry {
            id: "msg-assistant-1".into(),
            role: MessageRole::Assistant,
            parts: vec![MessagePart::Text {
                id: "t0".into(),
                text: "partial…".into(),
            }],
            created_at: 2,
            device_id: "dev-crash".into(),
            status: Some(MessageStatus::Streaming),
            continuation_of: None,
            duration_ms: None,
        })
        .unwrap();
        store
            .save_snapshot(CHAT, &doc.export_snapshot().unwrap())
            .unwrap();

        let journal = RunJournal::open(dir.join("workspaces/local/local/journals")).unwrap();
        journal
            .append(
                CHAT,
                &AgentEvent::SessionStarted {
                    harness: HarnessId::Mock,
                    model: "mock-1".into(),
                    tools: vec![],
                    cwd: "/tmp".into(),
                    session_id: "hs-crash".into(),
                    assistant_message_id: "msg-assistant-1".into(),
                },
            )
            .unwrap();
        journal
            .append(
                CHAT,
                &AgentEvent::TextDelta {
                    text: "partial…".into(),
                },
            )
            .unwrap();
    }

    let requests: RequestLog = Arc::new(Mutex::new(Vec::new()));
    let core = assemble(
        &dir,
        RecordingHarness {
            requests: requests.clone(),
            session_id: "hs-after-crash".into(),
            fail_starts: Default::default(),
        },
    );
    assert_eq!(core.device_id, "dev-crash");

    // Boot recovery stamped the abandoned streaming entry `aborted` …
    let entries = entries_now(&core);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[1].status, Some(MessageStatus::Aborted));
    // … and closed the stale journal with a synthetic Done.
    let journal = RunJournal::open(dir.join("workspaces/local/local/journals")).unwrap();
    assert!(matches!(
        journal.last_event(CHAT).unwrap(),
        Some((_, AgentEvent::Done { .. }))
    ));

    // The next run resumes the crashed conversation: the session id was
    // recovered from the journal (its only surviving home).
    pre_title(&core);
    queue_run(&core, "keep going", "/tmp", "msg-user-2");
    wait_for(
        || complete_assistant_count(&core) == 1,
        "post-crash turn to complete",
    )
    .await;
    assert_eq!(
        requests.lock().unwrap()[0].resume.as_deref(),
        Some("hs-crash"),
        "journal-recovered session id must ride the next dispatch"
    );
    core.shutdown().await;
}

#[tokio::test]
async fn fresh_crash_auto_resumes_and_notes_the_interruption() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("data");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("device-id"), "dev-crash").unwrap();

    // Same manufactured kill -9 state as above, but FRESH: the streaming entry
    // crashed moments ago, inside the 12h revival window.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    {
        let store = DocsStore::open(dir.join("workspaces/local/local")).unwrap();
        let doc = SessionDoc::init(CHAT).unwrap();
        doc.push_message(&SessionMessageEntry {
            id: "msg-user-1".into(),
            role: MessageRole::User,
            parts: vec![MessagePart::Text {
                id: "t0".into(),
                text: "long task".into(),
            }],
            created_at: now - 60_000,
            device_id: "dev-crash".into(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        })
        .unwrap();
        doc.push_message(&SessionMessageEntry {
            id: "msg-assistant-1".into(),
            role: MessageRole::Assistant,
            parts: vec![MessagePart::Text {
                id: "t0".into(),
                text: "partial…".into(),
            }],
            created_at: now - 30_000,
            device_id: "dev-crash".into(),
            status: Some(MessageStatus::Streaming),
            continuation_of: None,
            duration_ms: None,
        })
        .unwrap();
        store
            .save_snapshot(CHAT, &doc.export_snapshot().unwrap())
            .unwrap();

        let journal = RunJournal::open(dir.join("workspaces/local/local/journals")).unwrap();
        journal
            .append(
                CHAT,
                &AgentEvent::SessionStarted {
                    harness: HarnessId::Mock,
                    model: "mock-1".into(),
                    tools: vec![],
                    cwd: "/tmp".into(),
                    session_id: "hs-crash".into(),
                    assistant_message_id: "msg-assistant-1".into(),
                },
            )
            .unwrap();
        journal
            .append(
                CHAT,
                &AgentEvent::TextDelta {
                    text: "partial…".into(),
                },
            )
            .unwrap();
    }

    let requests: RequestLog = Arc::new(Mutex::new(Vec::new()));
    let core = assemble(
        &dir,
        RecordingHarness {
            requests: requests.clone(),
            session_id: "hs-after-crash".into(),
            fail_starts: Default::default(),
        },
    );

    // The run is PICKED BACK UP without any user action (zuse: "not just
    // eulogized"): recovery re-dispatches the crashed prompt itself.
    wait_for(
        || complete_assistant_count(&core) == 1,
        "auto-resumed turn to complete",
    )
    .await;

    let entries = entries_now(&core);
    // The aborted entry SAYS why it ended — and that the run is resuming.
    let aborted = entries
        .iter()
        .find(|e| e.status == Some(MessageStatus::Aborted))
        .expect("crashed entry stays, stamped aborted");
    assert!(
        aborted.parts.iter().any(|p| matches!(
            p,
            MessagePart::Error { message, .. }
                if message.contains("engine restart") && message.contains("resuming")
        )),
        "aborted entry carries the visible interruption note"
    );
    // Re-dispatch reuses the original user message id — never a duplicate.
    assert_eq!(
        entries
            .iter()
            .filter(|e| e.role == MessageRole::User)
            .count(),
        1
    );
    // The revived run continues the journal-recovered harness conversation.
    // (An auto-title request may precede it — titling fires at dispatch.)
    let recorded = requests.lock().unwrap().clone();
    let revived = recorded
        .iter()
        .find(|r| r.prompt.contains("long task"))
        .expect("auto-resumed dispatch reached the harness");
    assert_eq!(
        revived.resume.as_deref(),
        Some("hs-crash"),
        "auto-resume must reattach the crashed harness session"
    );
    core.shutdown().await;
}

/// A kill moments into a turn: the journal shows the run, but the doc's
/// debounced save never stored a reply entry, so the user's message is the
/// transcript's last word. That is a crashed turn too — it is picked back
/// up, not left unanswered.
#[tokio::test]
async fn a_crash_before_the_reply_reached_disk_still_auto_resumes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("data");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("device-id"), "dev-crash").unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    {
        let store = DocsStore::open(dir.join("workspaces/local/local")).unwrap();
        let doc = SessionDoc::init(CHAT).unwrap();
        doc.push_message(&SessionMessageEntry {
            id: "msg-user-1".into(),
            role: MessageRole::User,
            parts: vec![MessagePart::Text {
                id: "t0".into(),
                text: "long task".into(),
            }],
            created_at: now - 5_000,
            device_id: "dev-crash".into(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        })
        .unwrap();
        store
            .save_snapshot(CHAT, &doc.export_snapshot().unwrap())
            .unwrap();
        let journal = RunJournal::open(dir.join("workspaces/local/local/journals")).unwrap();
        journal
            .append(
                CHAT,
                &AgentEvent::SessionStarted {
                    harness: HarnessId::Mock,
                    model: "mock-1".into(),
                    tools: vec![],
                    cwd: "/tmp".into(),
                    session_id: "hs-crash".into(),
                    assistant_message_id: "msg-assistant-1".into(),
                },
            )
            .unwrap();
    }

    let requests: RequestLog = Arc::new(Mutex::new(Vec::new()));
    let core = assemble(
        &dir,
        RecordingHarness {
            requests: requests.clone(),
            session_id: "hs-after-crash".into(),
            fail_starts: Default::default(),
        },
    );
    wait_for(
        || complete_assistant_count(&core) == 1,
        "the crashed turn to be picked back up",
    )
    .await;
    let recorded = requests.lock().unwrap().clone();
    let revived = recorded
        .iter()
        .find(|r| r.prompt.contains("long task"))
        .expect("auto-resumed dispatch reached the harness");
    assert_eq!(revived.resume.as_deref(), Some("hs-crash"));
    core.shutdown().await;
}

struct UsageLimitedHarness {
    requests: RequestLog,
    /// How long after the limit is reported it resets.
    reset_in: Option<Duration>,
    clock: Arc<Mutex<LimitClock>>,
}
/// The harness's own times: the reset it reported with the limit, and when
/// the continuation reached it.
#[derive(Default)]
struct LimitClock {
    resets_at: Option<i64>,
    resumed_at: Option<i64>,
}
#[async_trait]
impl Harness for UsageLimitedHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Usage limited"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[ReasoningLevel::Medium]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let first = self.requests.lock().unwrap().is_empty();
        if !first {
            self.clock
                .lock()
                .unwrap()
                .resumed_at
                .get_or_insert_with(|| chrono::Utc::now().timestamp_millis());
            return RecordingHarness {
                requests: self.requests.clone(),
                session_id: "limited-session".into(),
                fail_starts: Default::default(),
            }
            .run(request, controls)
            .await;
        }
        self.requests.lock().unwrap().push(request.clone());
        // Counted from here, not from the start of the test: a reset that has
        // already passed when the limit is recorded schedules nothing.
        let resets_at = self
            .reset_in
            .map(|after| chrono::Utc::now().timestamp_millis() + after.as_millis() as i64);
        self.clock.lock().unwrap().resets_at = resets_at;
        Ok(futures::stream::iter(vec![
            Ok(AgentEvent::SessionStarted {
                harness: HarnessId::Mock,
                model: "mock-1".into(),
                tools: vec![],
                cwd: request.cwd,
                session_id: "limited-session".into(),
                assistant_message_id: "limited-assistant".into(),
            }),
            Ok(AgentEvent::UsageLimit {
                resets_at,
                window: None,
            }),
            Ok(AgentEvent::Done {
                status: DoneStatus::Errored,
                result: None,
                error: Some("Usage limit reached".into()),
                session_id: Some("limited-session".into()),
            }),
        ])
        .boxed())
    }
}
fn assemble_usage_limited(
    dir: &std::path::Path,
    requests: RequestLog,
    reset_in: Option<Duration>,
) -> (EngineCore, Arc<Mutex<LimitClock>>) {
    let registry = HarnessRegistry::new();
    let clock: Arc<Mutex<LimitClock>> = Default::default();
    registry.register(Arc::new(UsageLimitedHarness {
        requests,
        reset_in,
        clock: clock.clone(),
    }));
    let core = EngineCore::assemble(dir, Arc::new(registry), HarnessId::Mock, None).unwrap();
    (core, clock)
}
async fn wait_usage_limit(core: &EngineCore) {
    wait_for(
        || {
            core.sessions.usage_resume_status(Some(CHAT))["pending"].is_object()
                && !core.sessions.has_run(CHAT)
        },
        "usage limit continuation",
    )
    .await;
}

#[tokio::test]
async fn usage_limit_stop_cancels_its_schedule() {
    let tmp = tempfile::tempdir().unwrap();
    let requests: RequestLog = Default::default();
    let (core, _) =
        assemble_usage_limited(tmp.path(), requests.clone(), Some(Duration::from_secs(60)));
    pre_title(&core);
    core.sessions.set_usage_resume(None, true).unwrap();
    queue_run(&core, "stop this", "/tmp", "limited-user");
    wait_usage_limit(&core).await;
    core.sessions.interrupt(CHAT).await.unwrap();
    assert!(core.sessions.usage_resume_status(Some(CHAT))["pending"].is_null());
    assert_eq!(requests.lock().unwrap().len(), 1);
    core.shutdown().await;
}

#[tokio::test]
async fn usage_limit_auto_resume_waits_for_reset_and_dispatches_once() {
    let tmp = tempfile::tempdir().unwrap();
    let requests: RequestLog = Default::default();
    let (core, clock) =
        assemble_usage_limited(tmp.path(), requests.clone(), Some(Duration::from_secs(2)));
    pre_title(&core);
    queue_run(&core, "finish the task", "/tmp", "limited-user");
    // Nothing turned auto-resume on: it is the default.
    wait_usage_limit(&core).await;
    wait_for(
        || requests.lock().unwrap().len() == 2,
        "scheduled usage continuation",
    )
    .await;
    // Both times are the harness's own. Comparing the test's clock with a
    // reset fixed before the engine was even assembled fails whenever the
    // steps before the limit take longer than the reset is away.
    let (reset, resumed) = {
        let clock = clock.lock().unwrap();
        (clock.resets_at.unwrap(), clock.resumed_at.unwrap())
    };
    assert!(resumed >= reset, "continued {} ms early", reset - resumed);
    assert_eq!(
        requests.lock().unwrap()[1].resume.as_deref(),
        Some("limited-session")
    );
    assert!(core.sessions.usage_resume_status(Some(CHAT))["pending"].is_null());
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert_eq!(requests.lock().unwrap().len(), 2);
    core.shutdown().await;
}

/// Mock harness that establishes a session and crashes mid-turn on the first
/// `crash_runs` dispatches, then succeeds (or emits a non-crash error).
struct MidTurnCrashHarness {
    requests: RequestLog,
    crashes_left: std::sync::Mutex<usize>,
    error_message: String,
    session_id: String,
    steerable: bool,
}

#[async_trait]
impl Harness for MidTurnCrashHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "MidTurnCrash"
    }
    fn supports_steering(&self) -> bool {
        self.steerable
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
        self.requests.lock().unwrap().push(request.clone());
        let should_crash = {
            let mut left = self.crashes_left.lock().unwrap();
            if *left > 0 {
                *left -= 1;
                true
            } else {
                false
            }
        };
        let sid = self.session_id.clone();
        let cwd = request.cwd.clone();
        let err_msg = self.error_message.clone();
        if should_crash {
            return Ok(futures::stream::iter(vec![
                Ok(AgentEvent::SessionStarted {
                    harness: HarnessId::Mock,
                    model: "mock-1".into(),
                    tools: vec![],
                    cwd,
                    session_id: sid.clone(),
                    assistant_message_id: "a-crash".into(),
                }),
                Ok(AgentEvent::TextDelta {
                    text: "partial progress ".into(),
                }),
                Ok(AgentEvent::Done {
                    status: DoneStatus::Errored,
                    result: None,
                    error: Some(err_msg),
                    session_id: Some(sid),
                }),
            ])
            .boxed());
        }
        let events = vec![
            Ok(AgentEvent::SessionStarted {
                harness: HarnessId::Mock,
                model: "mock-1".into(),
                tools: vec![],
                cwd,
                session_id: sid.clone(),
                assistant_message_id: "a-ok".into(),
            }),
            Ok(AgentEvent::TextDelta {
                text: format!("resumed ok (resume={:?})", request.resume),
            }),
            Ok(AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: Some(sid),
            }),
        ];
        if !self.steerable {
            return Ok(futures::stream::iter(events).boxed());
        }
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            for ev in events {
                if tx.send(ev).is_err() {
                    return;
                }
            }
            controls.interrupt.cancelled().await;
            drop(tx);
        });
        let stream =
            futures::stream::unfold(
                rx,
                |mut rx| async move { rx.recv().await.map(|ev| (ev, rx)) },
            );
        Ok(stream.boxed())
    }
}

fn assemble_crash_harness(
    dir: &std::path::Path,
    requests: RequestLog,
    crashes: usize,
    error_message: &str,
    steerable: bool,
) -> EngineCore {
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(MidTurnCrashHarness {
        requests,
        crashes_left: std::sync::Mutex::new(crashes),
        error_message: error_message.into(),
        session_id: "sid-crash-1".into(),
        steerable,
    }));
    EngineCore::assemble(dir, Arc::new(registry), HarnessId::Mock, None).unwrap()
}

#[tokio::test]
async fn mid_turn_harness_crash_auto_resumes_once_with_session_id() {
    use zuse_protocol::SessionStatus;
    let tmp = tempfile::tempdir().unwrap();
    let requests: RequestLog = Default::default();
    let core = assemble_crash_harness(
        tmp.path(),
        requests.clone(),
        1,
        "claude exited unexpectedly (signal 9)",
        false,
    );
    pre_title(&core);
    queue_run(&core, "finish my task", "/tmp", "u-crash-1");

    wait_for(
        || {
            requests.lock().unwrap().len() == 2
                && core.sessions.session_status(CHAT).map(|s| s.status) == Some(SessionStatus::Idle)
                && !core.sessions.has_run(CHAT)
        },
        "mid-turn crash to auto-resume and complete cleanly",
    )
    .await;

    let log = requests.lock().unwrap().clone();
    assert_eq!(log.len(), 2);
    assert_eq!(log[0].resume, None);
    assert_eq!(log[1].resume.as_deref(), Some("sid-crash-1"));
    assert!(log[1].prompt.contains("finish my task"));

    // User entry must NOT be duplicated in the transcript.
    let entries = core
        .doc_host
        .open(CHAT)
        .unwrap()
        .doc()
        .read_entries()
        .unwrap();
    let user_entries: Vec<_> = entries
        .iter()
        .filter(|e| e.role == MessageRole::User)
        .collect();
    assert_eq!(
        user_entries.len(),
        1,
        "auto-resume must dedupe user message"
    );
    assert!(
        entries.iter().any(|e| {
            e.role == MessageRole::Assistant
                && e.parts.iter().any(
                    |p| matches!(p, MessagePart::Text { text, .. } if text.contains("resumed ok")),
                )
        }),
        "resumed reply should land in transcript"
    );
    core.shutdown().await;
}

#[tokio::test]
async fn mid_turn_consecutive_crashes_stop_after_one_auto_resume() {
    use zuse_protocol::SessionStatus;
    let tmp = tempfile::tempdir().unwrap();
    let requests: RequestLog = Default::default();
    let core = assemble_crash_harness(
        tmp.path(),
        requests.clone(),
        5,
        "claude exited unexpectedly (signal 9)",
        false,
    );
    pre_title(&core);
    queue_run(&core, "keep crashing", "/tmp", "u-crash-2");

    wait_for(
        || {
            core.sessions.session_status(CHAT).map(|s| s.status) == Some(SessionStatus::Errored)
                && !core.sessions.has_run(CHAT)
        },
        "second crash to terminate in Errored without looping",
    )
    .await;

    assert_eq!(
        requests.lock().unwrap().len(),
        2,
        "must attempt at most 1 auto-resume"
    );
    core.shutdown().await;
}

#[tokio::test]
async fn mid_turn_non_crash_error_does_not_auto_resume() {
    use zuse_protocol::SessionStatus;
    let tmp = tempfile::tempdir().unwrap();
    let requests: RequestLog = Default::default();
    let core = assemble_crash_harness(
        tmp.path(),
        requests.clone(),
        1,
        "401 Unauthorized: invalid api key",
        false,
    );
    pre_title(&core);
    queue_run(&core, "auth error test", "/tmp", "u-auth-1");

    wait_for(
        || {
            core.sessions.session_status(CHAT).map(|s| s.status) == Some(SessionStatus::Errored)
                && !core.sessions.has_run(CHAT)
        },
        "auth error to end in Errored immediately",
    )
    .await;

    assert_eq!(
        requests.lock().unwrap().len(),
        1,
        "auth failures must never auto-resume"
    );
    core.shutdown().await;
}

#[tokio::test]
async fn parked_runtime_lru_evicts_oldest_parked_and_keeps_newest_warm() {
    use zuse_protocol::SessionStatus;
    let tmp = tempfile::tempdir().unwrap();
    let requests: RequestLog = Default::default();
    let core = assemble_crash_harness(tmp.path(), requests.clone(), 0, "", true);

    let chat_a = "chat-lru-a";
    let chat_b = "chat-lru-b";
    let chat_c = "chat-lru-c";
    for (chat, msg_id) in [(chat_a, "u-a"), (chat_b, "u-b"), (chat_c, "u-c")] {
        core.doc_host
            .queue_command(
                chat,
                SessionCommandPayload::Run {
                    request: run_request(&format!("hi {chat}"), "/tmp"),
                    message_id: msg_id.into(),
                },
            )
            .expect("queue run");
        wait_for(
            || {
                core.sessions.session_status(chat).map(|s| s.status) == Some(SessionStatus::Idle)
                    && core.sessions.has_run(chat)
            },
            "chat turn to complete and park warm",
        )
        .await;
    }

    // With default DEFAULT_MAX_PARKED_RUNTIMES = 1, chat_a and chat_b must be
    // evicted while the most recently parked chat_c stays warm.
    wait_for(
        || !core.sessions.has_run(chat_a) && !core.sessions.has_run(chat_b),
        "older parked runtimes to be evicted by LRU budget",
    )
    .await;
    assert!(
        core.sessions.has_run(chat_c),
        "most recently parked runtime should remain warm"
    );
    core.shutdown().await;
}

struct PreStartCrashHarness {
    requests: RequestLog,
    crashes_left: std::sync::Mutex<usize>,
}

#[async_trait]
impl Harness for PreStartCrashHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "PreStartCrash"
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
        _controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        self.requests.lock().unwrap().push(request.clone());
        let should_crash = {
            let mut left = self.crashes_left.lock().unwrap();
            if *left > 0 {
                *left -= 1;
                true
            } else {
                false
            }
        };
        if should_crash {
            return Ok(futures::stream::iter(vec![Ok(AgentEvent::Done {
                status: DoneStatus::Errored,
                result: None,
                error: Some("claude exited unexpectedly (signal 9)".into()),
                session_id: None,
            })])
            .boxed());
        }
        Ok(futures::stream::iter(vec![
            Ok(AgentEvent::SessionStarted {
                harness: HarnessId::Mock,
                model: "mock-1".into(),
                tools: vec![],
                cwd: request.cwd,
                session_id: "sid-prestart-ok".into(),
                assistant_message_id: "a-prestart-ok".into(),
            }),
            Ok(AgentEvent::TextDelta {
                text: "recovered after pre-start crash".into(),
            }),
            Ok(AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: Some("sid-prestart-ok".into()),
            }),
        ])
        .boxed())
    }
}

#[tokio::test]
async fn fresh_turn_pre_start_harness_crash_retries_once() {
    use zuse_protocol::SessionStatus;
    let tmp = tempfile::tempdir().unwrap();
    let requests: RequestLog = Default::default();
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(PreStartCrashHarness {
        requests: requests.clone(),
        crashes_left: std::sync::Mutex::new(1),
    }));
    let core = EngineCore::assemble(tmp.path(), Arc::new(registry), HarnessId::Mock, None).unwrap();
    pre_title(&core);
    queue_run(&core, "hello before init", "/tmp", "u-prestart-1");

    wait_for(
        || {
            requests.lock().unwrap().len() == 2
                && core.sessions.session_status(CHAT).map(|s| s.status) == Some(SessionStatus::Idle)
                && !core.sessions.has_run(CHAT)
        },
        "pre-start crash to retry once and complete cleanly",
    )
    .await;

    let entries = core
        .doc_host
        .open(CHAT)
        .unwrap()
        .doc()
        .read_entries()
        .unwrap();
    let user_entries: Vec<_> = entries
        .iter()
        .filter(|e| e.role == MessageRole::User)
        .collect();
    assert_eq!(
        user_entries.len(),
        1,
        "pre-start retry must dedupe user message"
    );
    core.shutdown().await;
}
