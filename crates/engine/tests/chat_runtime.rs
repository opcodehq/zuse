//! The chat runtime's lifecycle, driven only through `ChatRuntime` the way the
//! cloud guest's mailbox drives it:
//! - an admitted run drains once and records its outcome, even when the
//!   admission is retried;
//! - a Stop sent right after a steer stops the turn (00560822);
//! - a held queue stays held across an engine restart;
//! - a Stop admitted while the computer is still preparing cancels the first
//!   message before it can start;
//! - an outside message (Slack, pull request, Intern) is one message and one
//!   turn however often it is delivered, context-only activity starts no
//!   turn and reaches the next one once, and archived or unattended chats
//!   are not woken.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;

use zuse_doc::{
    MessageRole, SessionCommandEntry, SessionCommandPayload, SessionCommandStatus,
    SessionMessageEntry,
};
use zuse_engine::chat_runtime::{Delivered, Delivery, Wake};
use zuse_engine::execution_progress::State;
use zuse_engine::{EngineCore, EngineProfile, HarnessRegistry};
use zuse_protocol::pull_request_links::PullRequestEventKind;
use zuse_protocol::session_commands::CommandBasedOn;
use zuse_protocol::slack::MessageSource;
use zuse_protocol::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SteeringMode,
};
use zuse_providers::{Harness, HarnessError, RunControls};

const CHAT: &str = "chat-runtime";
const MAILBOX: &str = "cloud-mailbox:hmac-sha256:fixture";

/// A turn that runs until the test finishes it and takes steers mid-turn.
/// Every prompt it receives, run or steer, is recorded in order.
struct HeldHarness {
    finish: tokio::sync::broadcast::Sender<()>,
    prompts: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl Harness for HeldHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Held"
    }
    fn supports_steering(&self) -> bool {
        true
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::StepBoundary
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
        let finish = self.finish.subscribe();
        self.prompts.lock().unwrap().push(request.prompt.clone());
        let started = futures::stream::iter(vec![
            Ok(AgentEvent::SessionStarted {
                harness: HarnessId::Mock,
                model: "mock-1".into(),
                tools: vec![],
                cwd: request.cwd.clone(),
                session_id: "held-session".into(),
                assistant_message_id: format!("a-{}", request.prompt),
            }),
            Ok(AgentEvent::TextDelta {
                text: "working".into(),
            }),
        ]);
        let done = || {
            Ok(AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: Some("held-session".into()),
            })
        };
        let rest = futures::stream::unfold(
            (finish, controls.steering, self.prompts.clone(), false),
            move |(mut finish, mut steering, prompts, ended)| async move {
                if ended {
                    return None;
                }
                let (event, ended) = tokio::select! {
                    _ = finish.recv() => (done(), true),
                    steer = steering.recv() => match steer {
                        Some(message) => {
                            prompts.lock().unwrap().push(message.prompt);
                            (Ok(AgentEvent::Steered {
                                assistant_message_id: None,
                                next_assistant_message_id: Some(uuid::Uuid::new_v4().to_string()),
                                message_id: None,
                            }), false)
                        }
                        None => (done(), true),
                    },
                };
                Some((event, (finish, steering, prompts, ended)))
            },
        );
        Ok(started.chain(rest).boxed())
    }
}

struct Rig {
    core: EngineCore,
    prompts: Arc<Mutex<Vec<String>>>,
    finish: tokio::sync::broadcast::Sender<()>,
}

async fn start(path: &Path, preparing: bool) -> Rig {
    let (finish, _) = tokio::sync::broadcast::channel(16);
    let prompts = Arc::new(Mutex::new(Vec::new()));
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(HeldHarness {
        finish: finish.clone(),
        prompts: prompts.clone(),
    }));
    let mut profile = EngineProfile::legacy_personal(path, "owner").with_durable_command_commits();
    if preparing {
        profile = profile.with_preparation_pending();
    }
    let core =
        EngineCore::assemble_with_profile(profile, Arc::new(registry), HarnessId::Mock, None)
            .expect("engine core assembles");
    if core.workspace.chat(CHAT).unwrap().is_none() {
        let client = zuse_rpc::memory_client(core.rpc_service());
        client
            .call(
                zuse_rpc::methods::MUTATE,
                serde_json::json!({
                    "op": "createChat",
                    "chatId": CHAT,
                    "deviceId": core.device_id,
                    "cwd": path,
                    "config": {"harness": "mock", "model": "fixture", "sandbox": "workspace-write"},
                }),
            )
            .await
            .expect("createChat");
        // Pre-titled, so the titler never sends the harness a prompt of its own.
        core.workspace.rename_chat(CHAT, "Pre-titled").unwrap();
    }
    Rig {
        core,
        prompts,
        finish,
    }
}

fn run(message: &str, prompt: &str) -> SessionCommandPayload {
    SessionCommandPayload::Run {
        message_id: message.into(),
        request: RunRequest {
            plan: false,
            mcp: None,
            prompt: prompt.into(),
            harness: Some(HarnessId::Mock),
            model: Some("fixture".into()),
            reasoning: None,
            model_options: Default::default(),
            cwd: std::env::temp_dir().to_string_lossy().into_owned(),
            sandbox: SandboxLevel::WorkspaceWrite,
            auto_approve: false,
            attachments: Vec::new(),
            resume: None,
            worktree: None,
        },
    }
}

fn mailbox(
    id: &str,
    payload: SessionCommandPayload,
    based_on: Option<&str>,
) -> SessionCommandEntry {
    SessionCommandEntry {
        id: id.into(),
        payload,
        issued_by: MAILBOX.into(),
        issued_at: chrono::Utc::now().timestamp_millis(),
        based_on: based_on.map(|turn| CommandBasedOn {
            turn_id: Some(turn.into()),
            frontier: None,
        }),
        expires_at: Some(9_007_199_254_740_991),
        status: SessionCommandStatus::Pending,
        resolution: None,
    }
}

impl Rig {
    fn prompts(&self) -> Vec<String> {
        self.prompts.lock().unwrap().clone()
    }
    fn command(&self, id: &str) -> Option<SessionCommandEntry> {
        self.core
            .chat_runtime
            .reopen(CHAT)
            .unwrap()
            .doc()
            .read_commands()
            .unwrap()
            .into_iter()
            .find(|entry| entry.id == id)
    }
    fn entries(&self) -> Vec<SessionMessageEntry> {
        self.core
            .chat_runtime
            .reopen(CHAT)
            .unwrap()
            .doc()
            .read_entries()
            .unwrap()
    }
}

async fn wait_for<F>(mut predicate: F, what: &str)
where
    F: FnMut() -> bool,
{
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !predicate() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// A boundary the runtime is owed, asked for as the runtime asks: again each
/// time it is declined. `ExecutionAdmission::try_close_idle` declines while
/// any admitted operation is in flight, and the chat worker's routine queue
/// drain is one for a moment after a turn starts or ends. The runtime asks
/// again when the admission goes idle (`updates::retry`).
async fn granted(
    what: &str,
    mut ask: impl FnMut() -> Option<zuse_engine::chat_runtime::ParkedExecution>,
) -> zuse_engine::chat_runtime::ParkedExecution {
    let mut parked = None;
    wait_for(
        || {
            parked = ask();
            parked.is_some()
        },
        what,
    )
    .await;
    parked.unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_admitted_run_drains_once_and_records_its_outcome_across_a_retried_admission() {
    let dir = tempfile::tempdir().unwrap();
    let rig = start(dir.path(), false).await;
    let runtime = &rig.core.chat_runtime;
    let entry = mailbox("run-1", run("message-1", "do the thing"), None);

    runtime.admit(CHAT, entry.clone(), None).await.unwrap();
    runtime.drain(CHAT).await.unwrap();
    wait_for(|| !rig.prompts().is_empty(), "the admitted turn to start").await;
    assert!(runtime.turn_in_flight(CHAT));
    assert!(runtime.run_alive_at(CHAT).is_some());
    rig.finish.send(()).unwrap();
    wait_for(|| !runtime.turn_in_flight(CHAT), "the turn to finish").await;
    wait_for(
        || {
            rig.command("run-1")
                .is_some_and(|c| c.status != SessionCommandStatus::Pending)
        },
        "the run's outcome",
    )
    .await;
    assert_eq!(
        rig.command("run-1").unwrap().status,
        SessionCommandStatus::Applied
    );
    assert!(
        runtime
            .admitted(CHAT, "run-1", "hmac-sha256:fixture")
            .unwrap()
    );

    // The mailbox lost its receipt and delivers the same command again.
    runtime.admit(CHAT, entry, None).await.unwrap();
    runtime.drain(CHAT).await.unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(rig.prompts(), vec!["do the thing".to_owned()]);
    assert_eq!(
        rig.entries()
            .iter()
            .filter(|entry| entry.id == "message-1")
            .count(),
        1
    );
    rig.core.shutdown().await;
}

/// 00560822: a Stop sent right after a steer was marked superseded, because
/// the steer's message made the Stop's target turn look over, and the chat
/// stayed Working.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_sent_right_after_a_steer_stops_the_turn() {
    let dir = tempfile::tempdir().unwrap();
    let rig = start(dir.path(), false).await;
    let runtime = &rig.core.chat_runtime;

    runtime
        .admit(
            CHAT,
            mailbox("run-1", run("message-1", "long task"), None),
            None,
        )
        .await
        .unwrap();
    wait_for(|| runtime.turn_in_flight(CHAT), "the turn to start").await;
    runtime
        .admit(
            CHAT,
            mailbox(
                "steer-1",
                SessionCommandPayload::Steer {
                    prompt: "also do this".into(),
                    message_id: Some("message-2".into()),
                },
                Some("message-1"),
            ),
            None,
        )
        .await
        .unwrap();
    wait_for(
        || rig.prompts().iter().any(|prompt| prompt == "also do this"),
        "the steer to reach the agent",
    )
    .await;
    wait_for(
        || {
            rig.entries()
                .iter()
                .any(|entry| entry.id == "message-2" && entry.role == MessageRole::User)
        },
        "the steer's message in the transcript",
    )
    .await;

    // The Stop was pressed while the first turn was on screen: its target
    // precedes the steer's message.
    runtime
        .admit(
            CHAT,
            mailbox(
                "stop-1",
                SessionCommandPayload::Interrupt {},
                Some("message-1"),
            ),
            None,
        )
        .await
        .unwrap();
    runtime.drain(CHAT).await.unwrap();
    wait_for(|| !runtime.turn_in_flight(CHAT), "the Stop to end the turn").await;
    wait_for(
        || rig.command("stop-1").unwrap().status != SessionCommandStatus::Pending,
        "the Stop's outcome",
    )
    .await;
    let stop = rig.command("stop-1").unwrap();
    assert_eq!(stop.status, SessionCommandStatus::Applied);
    assert_eq!(stop.resolution, None);
    rig.core.shutdown().await;
}

/// Rows waiting behind a turn when the computer pauses or archives must not
/// run when that turn ends, nor after the engine restarts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_queue_stays_held_across_an_engine_restart() {
    let dir = tempfile::tempdir().unwrap();
    {
        let rig = start(dir.path(), false).await;
        let runtime = &rig.core.chat_runtime;
        runtime
            .admit(
                CHAT,
                mailbox("run-1", run("message-1", "long task"), None),
                None,
            )
            .await
            .unwrap();
        wait_for(|| !rig.prompts().is_empty(), "the turn to start").await;
        rig.core
            .doc_host
            .queue_message(CHAT, "held message", Vec::new())
            .unwrap();
        runtime.pause(CHAT).unwrap();
        rig.finish.send(()).unwrap();
        wait_for(|| !runtime.turn_in_flight(CHAT), "the turn to end").await;
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(rig.prompts(), vec!["long task".to_owned()]);
        let swap = runtime
            .try_park_idle()
            .expect("held queued messages survive swaps");
        runtime.resume(swap).unwrap();
        rig.core.shutdown().await;
    }

    let rig = start(dir.path(), false).await;
    let runtime = &rig.core.chat_runtime;
    let handle = runtime.reopen(CHAT).unwrap();
    assert!(handle.queue_paused());
    runtime.kick();
    runtime.drain(CHAT).await.unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(
        rig.prompts().is_empty(),
        "a held row was sent after restart"
    );
    let queued = handle.doc().read_queue().unwrap();
    assert_eq!(queued.len(), 1);

    // Held, not lost: an explicit send still delivers it.
    assert!(
        rig.core
            .doc_host
            .send_queued_now(CHAT, &queued[0].id)
            .await
            .unwrap()
    );
    wait_for(
        || {
            let prompts = rig.prompts();
            prompts.len() == 1 && prompts[0].ends_with("held message")
        },
        "the explicit send",
    )
    .await;
    rig.finish.send(()).unwrap();
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_admitted_while_preparing_cancels_the_first_message() {
    let dir = tempfile::tempdir().unwrap();
    let rig = start(dir.path(), true).await;
    let runtime = &rig.core.chat_runtime;
    runtime.require_canonical_commands();
    assert!(!runtime.preparation_ready());
    let facts = Arc::new(Mutex::new(Vec::new()));
    let observed = facts.clone();
    runtime
        .set_execution_observer(Arc::new(move |fact| {
            observed.lock().unwrap().push(fact.clone());
            Ok(())
        }))
        .unwrap();

    runtime
        .admit(
            CHAT,
            mailbox("run-1", run("message-1", "first message"), None),
            None,
        )
        .await
        .unwrap();
    runtime
        .bind_interrupt(CHAT, "stop-1", Some(("run-1", "message-1")))
        .unwrap();
    runtime
        .admit(
            CHAT,
            mailbox("stop-1", SessionCommandPayload::Interrupt {}, None),
            None,
        )
        .await
        .unwrap();
    runtime.drain(CHAT).await.unwrap();
    // The admission's own drain may be the one applying the Stop.
    wait_for(
        || rig.command("stop-1").unwrap().status == SessionCommandStatus::Applied,
        "the Stop to apply before preparation",
    )
    .await;
    assert_eq!(
        rig.command("run-1").unwrap().status,
        SessionCommandStatus::Pending,
        "the run waits for preparation"
    );

    runtime
        .complete_preparation(runtime.preparation_epoch())
        .unwrap();
    runtime.drain(CHAT).await.unwrap();
    wait_for(
        || {
            rig.command("run-1")
                .is_some_and(|c| c.status != SessionCommandStatus::Pending)
        },
        "the stopped run's outcome",
    )
    .await;
    // A cancelled turn, never a completed or failed one.
    assert_eq!(
        rig.command("run-1").unwrap().status,
        SessionCommandStatus::Applied
    );
    let run_facts: Vec<_> = facts
        .lock()
        .unwrap()
        .iter()
        .filter(|fact| fact.command_id.as_deref() == Some("run-1"))
        .map(|fact| fact.state)
        .collect();
    assert_eq!(run_facts, [State::Cancelled]);
    assert!(
        rig.prompts().is_empty(),
        "the stopped message reached the agent"
    );
    assert!(!runtime.turn_in_flight(CHAT));
    assert!(rig.entries().iter().all(|entry| entry.id != "message-1"));
    rig.core.shutdown().await;
}

fn outside(id: &str, text: &str, source: MessageSource, wake: Wake) -> Delivery {
    Delivery {
        id: id.into(),
        text: text.into(),
        instruction: Some("Handle it."),
        source: Some(source),
        wake,
        worktree: None,
    }
}

fn slack() -> MessageSource {
    MessageSource::Slack {
        text: "ship it".into(),
        author: Some("Ada".into()),
        channel: None,
    }
}

fn github() -> MessageSource {
    MessageSource::GitHub {
        text: "merged".into(),
        repository: "acme/app".into(),
        number: 7,
        url: "https://github.com/acme/app/pull/7".into(),
        event: PullRequestEventKind::Merged,
        author: None,
    }
}

impl Rig {
    fn runs_for(&self, id: &str) -> usize {
        self.core
            .chat_runtime
            .reopen(CHAT)
            .unwrap()
            .doc()
            .read_commands()
            .unwrap()
            .iter()
            .filter(|c| matches!(&c.payload, SessionCommandPayload::Run { message_id, .. } if message_id == id))
            .count()
    }
}

/// An inbox redelivers after a crash between delivering and acknowledging:
/// the second delivery must not write a second message or start a second
/// turn, and the message keeps its attribution.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_outside_message_delivered_twice_is_one_message_and_one_turn() {
    let dir = tempfile::tempdir().unwrap();
    let rig = start(dir.path(), false).await;
    let runtime = &rig.core.chat_runtime;
    let reply = outside("slack-1", "Reply from Ada", slack(), Wake::Always);
    assert_eq!(
        runtime.deliver(CHAT, reply.clone()).unwrap(),
        Delivered::Woke
    );
    wait_for(|| !rig.prompts().is_empty(), "the turn to start").await;
    assert_eq!(runtime.deliver(CHAT, reply).unwrap(), Delivered::Woke);
    runtime.drain(CHAT).await.unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;

    assert_eq!(
        rig.prompts(),
        vec!["Reply from Ada\n\nHandle it.".to_owned()]
    );
    assert_eq!(rig.runs_for("slack-1"), 1);
    let written: Vec<_> = rig
        .entries()
        .into_iter()
        .filter(|e| e.id == "slack-1")
        .collect();
    assert_eq!(written.len(), 1);
    assert!(written[0].parts.iter().any(|p| matches!(
        p,
        zuse_model::MessagePart::MessageSource { source, .. } if source.is_slack()
    )));
    rig.finish.send(()).unwrap();
    rig.core.shutdown().await;
}

/// An archived chat never wakes for activity that asks politely (it is
/// kept as context), refuses a message that must start a turn (the sender
/// retries), and a source that keeps talking with nobody answering stops
/// waking the chat.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn archived_and_unattended_chats_are_not_woken() {
    let dir = tempfile::tempdir().unwrap();
    let rig = start(dir.path(), false).await;
    let runtime = &rig.core.chat_runtime;
    let followed = Wake::WhileFollowed { recent: None };

    rig.core.workspace.set_chat_archived(CHAT, true).unwrap();
    let review = outside("github-1", "bob reviewed", github(), followed);
    assert_eq!(runtime.deliver(CHAT, review).unwrap(), Delivered::Kept);
    let reply = outside("slack-1", "Reply from Ada", slack(), Wake::Always);
    assert!(runtime.deliver(CHAT, reply).is_err());
    assert_eq!(rig.runs_for("github-1") + rig.runs_for("slack-1"), 0);

    rig.core.workspace.set_chat_archived(CHAT, false).unwrap();
    // The refused reply was still written, so ten more from this source.
    for i in 2..12 {
        let note = outside(
            &format!("github-{i}"),
            "more activity",
            github(),
            Wake::Never,
        );
        runtime.deliver(CHAT, note).unwrap();
    }
    let review = outside("github-12", "bob reviewed again", github(), followed);
    assert_eq!(runtime.deliver(CHAT, review).unwrap(), Delivered::Kept);
    let from_slack = outside("slack-2", "Reply from Ada", slack(), followed);
    assert_eq!(
        runtime.deliver(CHAT, from_slack).unwrap(),
        Delivered::Woke,
        "another source's messages count as a person"
    );
    wait_for(|| !rig.prompts().is_empty(), "the turn to start").await;
    rig.finish.send(()).unwrap();
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn update_boundary_excludes_live_turn_and_replays_message_arriving_during_swap_once() {
    let dir = tempfile::tempdir().unwrap();
    let rig = start(dir.path(), false).await;
    let runtime = &rig.core.chat_runtime;
    runtime
        .admit(
            CHAT,
            mailbox("before-swap", run("before-message", "before"), None),
            None,
        )
        .await
        .unwrap();
    runtime.drain(CHAT).await.unwrap();
    wait_for(|| !rig.prompts().is_empty(), "first turn").await;
    assert!(
        runtime.try_park_idle().is_none(),
        "a live turn excludes every swap"
    );
    assert!(runtime.any_working(), "a working turn is work");
    assert!(
        runtime.try_park_for_cli(&[HarnessId::Mock]).is_none(),
        "a working turn holds its own agent's CLI adoption"
    );
    // What is asserted is that the working turn itself never holds another
    // agent's adoption: it is still working when the boundary is granted.
    let other = granted("another agent's working turn holds no CLI adoption", || {
        runtime.try_park_for_cli(&[HarnessId::Codex])
    })
    .await;
    assert!(runtime.any_working(), "the turn is still working");
    runtime.resume(other).unwrap();
    rig.finish.send(()).unwrap();
    wait_for(|| !runtime.turn_in_flight(CHAT), "idle boundary").await;
    assert!(!runtime.any_working());
    wait_for(
        || {
            rig.command("before-swap")
                .is_some_and(|c| c.status == SessionCommandStatus::Applied)
        },
        "first durable outcome",
    )
    .await;
    let parked = granted("idle swap", || runtime.try_park_idle()).await;
    let arriving = mailbox("during-swap", run("during-message", "during"), None);
    assert!(runtime.admit(CHAT, arriving.clone(), None).await.is_err());
    assert!(
        rig.command("during-swap").is_none(),
        "closed admission cannot partially deliver"
    );
    runtime.resume(parked).unwrap();
    // The mailbox retains and retries the very same envelope after the
    // bounded swap; duplicate acknowledgements cannot cause a second turn.
    runtime.admit(CHAT, arriving.clone(), None).await.unwrap();
    runtime.drain(CHAT).await.unwrap();
    wait_for(|| rig.prompts().len() == 2, "message arriving during swap").await;
    runtime.admit(CHAT, arriving, None).await.unwrap();
    rig.finish.send(()).unwrap();
    wait_for(|| !runtime.turn_in_flight(CHAT), "second completion").await;
    assert_eq!(rig.prompts(), vec!["before", "during"]);
    assert_eq!(
        rig.entries()
            .iter()
            .filter(|e| e.id == "during-message")
            .count(),
        1
    );
    rig.core.shutdown().await;
}

/// Even an idle hint racing the queue drainer cannot let an update overtake
/// work that is already runnable on the current CLI.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn runnable_follow_up_starts_before_any_update_swap() {
    let dir = tempfile::tempdir().unwrap();
    let rig = start(dir.path(), false).await;
    let runtime = &rig.core.chat_runtime;
    runtime
        .admit(
            CHAT,
            mailbox("first", run("first-message", "first"), None),
            None,
        )
        .await
        .unwrap();
    wait_for(|| rig.prompts().len() == 1, "first turn").await;
    rig.core
        .doc_host
        .queue_message(CHAT, "follow-up", Vec::new())
        .unwrap();
    rig.finish.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while rig.prompts().len() < 2 {
            assert!(
                runtime.try_park_idle().is_none(),
                "the runnable follow-up must win the idle boundary"
            );
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(rig.prompts()[1].ends_with("follow-up"));
    assert!(
        runtime.try_park_idle().is_none(),
        "follow-up is now executing"
    );
    rig.finish.send(()).unwrap();
    rig.core.shutdown().await;
}

#[tokio::test]
async fn pending_doc_run_excludes_update_swap() {
    let dir = tempfile::tempdir().unwrap();
    let rig = start(dir.path(), true).await;
    let handle = rig.core.chat_runtime.reopen(CHAT).unwrap();
    handle
        .doc()
        .queue_command(&mailbox("pending", run("pending-message", "pending"), None))
        .unwrap();
    assert!(!rig.core.chat_runtime.any_active());
    assert!(rig.core.chat_runtime.try_park_idle().is_none());
    handle
        .doc()
        .set_command_status("pending", SessionCommandStatus::Cancelled, None)
        .unwrap();
    let swap = rig
        .core
        .chat_runtime
        .try_park_idle()
        .expect("cancelled commands are not runnable");
    rig.core.chat_runtime.resume(swap).unwrap();
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn review_gated_local_queue_does_not_exclude_update_swap() {
    let dir = tempfile::tempdir().unwrap();
    let rig = start(dir.path(), false).await;
    let runtime = &rig.core.chat_runtime;
    runtime
        .admit(
            CHAT,
            mailbox("first", run("first-message", "first"), None),
            None,
        )
        .await
        .unwrap();
    wait_for(|| rig.prompts().len() == 1, "first turn").await;
    let id = rig
        .core
        .doc_host
        .queue_message(CHAT, "review-held", Vec::new())
        .unwrap();
    let handle = runtime.reopen(CHAT).unwrap();
    handle
        .doc()
        .set_queued_delivery_gate(
            &id,
            Some(
                &zuse_protocol::chat_queue::QueueDeliveryGate::ReviewRequired {
                    previous_lease_id: "review".into(),
                    owner_device_id: "owner".into(),
                    since_ms: 1,
                    base_text_hash: "review".into(),
                },
            ),
        )
        .unwrap();
    rig.finish.send(()).unwrap();
    wait_for(|| !runtime.any_active(), "first turn ended").await;
    let swap = runtime
        .try_park_idle()
        .expect("review-held followers survive the swap");
    runtime.resume(swap).unwrap();
    assert_eq!(rig.prompts().len(), 1);
    rig.core.shutdown().await;
}

/// Asks one question on its first turn and waits for the answer until the
/// process ends. Every later turn (the answer resuming the conversation)
/// replies and completes. Records each turn's request.
struct AskingHarness {
    requests: Arc<Mutex<Vec<RunRequest>>>,
}

#[async_trait]
impl Harness for AskingHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Asking"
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
        self.requests.lock().unwrap().push(request.clone());
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<AgentEvent, HarnessError>>(16);
        tokio::spawn(async move {
            let _ = tx
                .send(Ok(AgentEvent::SessionStarted {
                    harness: HarnessId::Mock,
                    model: "mock-1".into(),
                    tools: vec![],
                    cwd: request.cwd.clone(),
                    session_id: "asking-session".into(),
                    assistant_message_id: uuid::Uuid::new_v4().to_string(),
                }))
                .await;
            if first {
                // The agent waits on its question; only the process ending
                // (the update's restart) stops it.
                let _ = (controls.request_input)(vec![zuse_protocol::UserInputQuestion {
                    approval_prompt: None,
                    approval: None,
                    id: "q1".into(),
                    header: "Start".into(),
                    question: "Where should we start?".into(),
                    options: vec!["here".into(), "there".into()],
                    prefill: None,
                    multiline: false,
                    multi_select: false,
                }])
                .await;
                std::future::pending::<()>().await;
            }
            let _ = tx
                .send(Ok(AgentEvent::TextDelta {
                    text: "starting here".into(),
                }))
                .await;
            let _ = tx
                .send(Ok(AgentEvent::Done {
                    status: DoneStatus::Completed,
                    result: None,
                    error: None,
                    session_id: Some("asking-session".into()),
                }))
                .await;
        });
        Ok(futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|event| (event, rx))
        })
        .boxed())
    }
}

fn asking_core(path: &Path, requests: Arc<Mutex<Vec<RunRequest>>>) -> EngineCore {
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(AskingHarness { requests }));
    let profile = EngineProfile::legacy_personal(path, "owner")
        .with_durable_command_commits()
        .with_managed_recovery();
    let core =
        EngineCore::assemble_with_profile(profile, Arc::new(registry), HarnessId::Mock, None)
            .expect("engine core assembles");
    core.chat_runtime.require_canonical_commands();
    core
}

fn open_question(entries: &[SessionMessageEntry]) -> Option<String> {
    entries.iter().find_map(|e| {
        e.parts.iter().find_map(|p| match p {
            zuse_model::MessagePart::Input {
                request_id,
                resolved: false,
                ..
            } => Some(request_id.clone()),
            _ => None,
        })
    })
}

fn answer(id: &str, request_id: &str) -> SessionCommandEntry {
    mailbox(
        id,
        SessionCommandPayload::RespondInput {
            request_id: request_id.into(),
            answers: vec![zuse_protocol::UserInputAnswer {
                question_id: "q1".into(),
                labels: vec!["here".into()],
            }],
        },
        None,
    )
}

/// INVARIANT UPD-17 (2026-12-21: an Intern question held a staged runtime
/// update on a paying team's computer until someone restarted its
/// supervisor by hand): a turn waiting only for the answer to a question
/// does not hold the in-place runtime update. The update carries the
/// question across its restart: nothing in the transcript says it failed,
/// the question stays open, the answer that arrives during the swap waits in
/// the mailbox, and on the restarted runtime it resumes the same message's
/// conversation exactly once, however often it is delivered.
#[test]
fn update_carries_a_question_and_its_answer_resumes_the_turn_once() {
    if let Some(dir) = std::env::var_os(OLD_PROCESS) {
        ask_and_end(Path::new(&dir));
    }
    let dir = tempfile::tempdir().unwrap();
    let (request_id, delivered, asked) = old_process(
        "update_carries_a_question_and_its_answer_resumes_the_turn_once",
        dir.path(),
    );
    let requests = Arc::new(Mutex::new(asked));

    let after = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    after.block_on(async {
        let core = asking_core(dir.path(), requests.clone());
        let facts = Arc::new(Mutex::new(Vec::new()));
        let observed = facts.clone();
        core.chat_runtime
            .set_execution_observer(Arc::new(move |fact| {
                observed.lock().unwrap().push(fact.clone());
                Ok(())
            }))
            .unwrap();
        let rig = Rig {
            core,
            prompts: Default::default(),
            finish: tokio::sync::broadcast::channel(1).0,
        };
        let runtime = &rig.core.chat_runtime;
        let entries = rig.entries();
        assert_eq!(
            open_question(&entries).as_deref(),
            Some(request_id.as_str()),
            "the question stays open across the update"
        );
        assert!(
            !entries.iter().any(|e| e
                .parts
                .iter()
                .any(|p| matches!(p, zuse_model::MessagePart::Error { .. }))),
            "nothing says the turn failed"
        );
        assert!(
            !entries
                .iter()
                .any(|e| e.status == Some(zuse_model::MessageStatus::Streaming)),
            "no reply streams without an agent"
        );
        assert!(!runtime.turn_in_flight(CHAT));
        assert!(!runtime.update_would_interrupt());

        // The mailbox delivers the answer again, twice.
        for _ in 0..2 {
            runtime
                .admit(CHAT, delivered.clone(), None)
                .await
                .unwrap();
            runtime.drain(CHAT).await.unwrap();
        }
        wait_for(
            || {
                rig.command("answer")
                    .is_some_and(|c| c.status != SessionCommandStatus::Pending)
            },
            "the answer's outcome",
        )
        .await;
        wait_for(
            || {
                rig.entries().iter().any(|e| {
                    e.status == Some(zuse_model::MessageStatus::Complete)
                        && e.parts.iter().any(|p| {
                            matches!(p, zuse_model::MessagePart::Text { text, .. } if text == "starting here")
                        })
                })
            },
            "the resumed turn's reply",
        )
        .await;
        wait_for(|| !runtime.turn_in_flight(CHAT), "the resumed turn to end").await;
        assert_eq!(
            rig.command("answer").unwrap().status,
            SessionCommandStatus::Applied
        );
        {
            let requests = requests.lock().unwrap();
            assert_eq!(requests.len(), 2, "one question, one resumed turn");
            assert!(
                requests[1]
                    .prompt
                    .contains("Where should we start? — here"),
                "the agent gets the answer: {}",
                requests[1].prompt
            );
            assert_eq!(
                requests[1].resume.as_deref(),
                Some("asking-session"),
                "the answer continues the agent's conversation"
            );
        }
        assert_eq!(open_question(&rig.entries()), None);
        assert_eq!(
            rig.entries()
                .iter()
                .filter(|e| e.role == MessageRole::User)
                .count(),
            1,
            "the answer adds no message of its own"
        );
        // The resumed turn reports under the message that asked, which the
        // server still shows as waiting for its answer.
        let states: Vec<State> = facts
            .lock()
            .unwrap()
            .iter()
            .filter(|f| f.message_id == "ask-message")
            .map(|f| f.state)
            .collect();
        assert!(states.contains(&State::Running), "{states:?}");
        assert_eq!(states.last(), Some(&State::Completed), "{states:?}");

        // A second answer to the same question finds nothing to resume.
        runtime
            .admit(CHAT, answer("answer-again", &request_id), None)
            .await
            .unwrap();
        runtime.drain(CHAT).await.unwrap();
        wait_for(
            || {
                rig.command("answer-again")
                    .is_some_and(|c| c.status != SessionCommandStatus::Pending)
            },
            "the second answer's outcome",
        )
        .await;
        assert_eq!(
            rig.command("answer-again").unwrap().status,
            SessionCommandStatus::Rejected
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(requests.lock().unwrap().len(), 2);
        assert_eq!(runtime.carried_question_message(CHAT), None);
        rig.core.shutdown().await;
    });
}

/// What the process that asked leaves for the one after it: the question's
/// request id, the answer its mailbox still holds, and what its agent was sent.
type Left = (String, SessionCommandEntry, Vec<RunRequest>);
const OLD_PROCESS: &str = "ZUSE_TEST_OLD_PROCESS";
const LEFT: &str = "left.json";

/// Run `test` in a process of its own, up to where that process ends. An
/// update replaces the process at once. Ending its tasks one by one instead
/// let a dying one record that the agent had stopped.
fn old_process(test: &str, dir: &Path) -> Left {
    let old = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env(OLD_PROCESS, dir)
        .output()
        .unwrap();
    let left = std::fs::read(dir.join(LEFT)).unwrap_or_else(|_| {
        panic!(
            "the old process failed first:\n{}{}",
            String::from_utf8_lossy(&old.stdout),
            String::from_utf8_lossy(&old.stderr)
        )
    });
    serde_json::from_slice(&left).unwrap()
}

/// End this process where it stands: nothing in it runs after this.
fn end_process(dir: &Path, left: &Left) -> ! {
    std::fs::write(dir.join(LEFT), serde_json::to_vec(left).unwrap()).unwrap();
    std::process::abort()
}

fn ask_and_end(dir: &Path) -> ! {
    let requests: Arc<Mutex<Vec<RunRequest>>> = Default::default();
    let before = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    before.block_on(async {
        let core = asking_core(dir, requests.clone());
        let rig = Rig {
            core,
            prompts: Default::default(),
            finish: tokio::sync::broadcast::channel(1).0,
        };
        let client = zuse_rpc::memory_client(rig.core.rpc_service());
        client
            .call(
                zuse_rpc::methods::MUTATE,
                serde_json::json!({
                    "op": "createChat",
                    "chatId": CHAT,
                    "deviceId": rig.core.device_id,
                    "cwd": dir,
                    "config": {"harness": "mock", "model": "fixture", "sandbox": "workspace-write"},
                }),
            )
            .await
            .expect("createChat");
        rig.core.workspace.rename_chat(CHAT, "Pre-titled").unwrap();
        let runtime = &rig.core.chat_runtime;
        runtime
            .admit(
                CHAT,
                mailbox("ask", run("ask-message", "plan the work"), None),
                None,
            )
            .await
            .unwrap();
        runtime.drain(CHAT).await.unwrap();
        wait_for(|| open_question(&rig.entries()).is_some(), "the question").await;
        wait_for(
            || {
                rig.core.sessions.session_status(CHAT).map(|s| s.status)
                    == Some(zuse_protocol::SessionStatus::AwaitingInput)
            },
            "the turn to wait for its answer",
        )
        .await;
        let request_id = open_question(&rig.entries()).unwrap();
        assert!(runtime.turn_in_flight(CHAT));
        assert!(
            runtime.try_park_idle().is_none(),
            "an idle boundary still waits for the answer"
        );
        assert!(
            !runtime.update_would_interrupt(),
            "a question waiting for its answer does not hold the update"
        );
        let swap = granted("the update to carry the waiting question", || {
            runtime.try_park_for_update()
        })
        .await;
        // An update that does not happen leaves the live turn as it was.
        runtime.resume(swap).unwrap();
        assert_eq!(runtime.carried_question_message(CHAT), None);
        let _swap = granted("the update to carry the waiting question", || {
            runtime.try_park_for_update()
        })
        .await;
        assert_eq!(
            runtime.carried_question_message(CHAT).as_deref(),
            Some("ask-message")
        );
        // The answer arrives during the swap: closed admission refuses it
        // whole, and the mailbox keeps it for the restarted runtime.
        let delivered = answer("answer", &request_id);
        assert!(runtime.admit(CHAT, delivered.clone(), None).await.is_err());
        let left = (request_id, delivered, requests.lock().unwrap().clone());
        end_process(dir, &left)
    })
}

/// A wait the answer cannot bring back still holds the update: here the
/// agent's conversation never started, so nothing could resume it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_without_a_resumable_conversation_still_holds_the_update() {
    struct Unresumable;
    #[async_trait]
    impl Harness for Unresumable {
        fn id(&self) -> HarnessId {
            HarnessId::Mock
        }
        fn display_name(&self) -> &str {
            "Unresumable"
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
            _request: RunRequest,
            controls: RunControls,
        ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
            let (tx, rx) = tokio::sync::mpsc::channel::<Result<AgentEvent, HarnessError>>(1);
            tokio::spawn(async move {
                let _tx = tx;
                let _ = (controls.request_input)(vec![zuse_protocol::UserInputQuestion {
                    approval_prompt: None,
                    approval: None,
                    id: "q1".into(),
                    header: "Start".into(),
                    question: "Where should we start?".into(),
                    options: vec!["here".into()],
                    prefill: None,
                    multiline: false,
                    multi_select: false,
                }])
                .await;
                std::future::pending::<()>().await;
            });
            Ok(futures::stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|event| (event, rx))
            })
            .boxed())
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(Unresumable));
    let profile =
        EngineProfile::legacy_personal(dir.path(), "owner").with_durable_command_commits();
    let core =
        EngineCore::assemble_with_profile(profile, Arc::new(registry), HarnessId::Mock, None)
            .unwrap();
    let client = zuse_rpc::memory_client(core.rpc_service());
    client
        .call(
            zuse_rpc::methods::MUTATE,
            serde_json::json!({
                "op": "createChat",
                "chatId": CHAT,
                "deviceId": core.device_id,
                "cwd": dir.path(),
                "config": {"harness": "mock", "model": "fixture", "sandbox": "workspace-write"},
            }),
        )
        .await
        .unwrap();
    core.workspace.rename_chat(CHAT, "Pre-titled").unwrap();
    let runtime = &core.chat_runtime;
    runtime
        .admit(
            CHAT,
            mailbox("ask", run("ask-message", "plan the work"), None),
            None,
        )
        .await
        .unwrap();
    runtime.drain(CHAT).await.unwrap();
    wait_for(
        || {
            core.sessions.session_status(CHAT).map(|s| s.status)
                == Some(zuse_protocol::SessionStatus::AwaitingInput)
        },
        "the turn to wait for its answer",
    )
    .await;
    assert!(!runtime.any_working(), "waiting is not work");
    assert!(runtime.update_would_interrupt());
    assert!(runtime.try_park_for_update().is_none());
    assert_eq!(runtime.carried_question_message(CHAT), None);
    core.shutdown().await;
}
