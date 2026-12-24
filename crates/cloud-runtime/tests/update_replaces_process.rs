#![cfg(all(feature = "engine", target_os = "linux"))]
//! INVARIANT UPD-29: an update replaces the runtime before anything ends its
//! agents, with the real engine, the real Claude driver and the real exec.
//! Each test runs the old runtime in a process of its own; after the exec the
//! same process runs [`new_runtime`], and the test then starts an engine on
//! what is on disk.
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::Output,
    sync::Arc,
    time::Duration,
};
use zuse_cloud_runtime::{mailbox::Start, task_progress::Publisher, updates};
use zuse_doc::{MessagePart, SessionCommandEntry, SessionMessageEntry};
use zuse_engine::{EngineCore, EngineProfile, HarnessRegistry};
use zuse_protocol::{HarnessId, cloud::CloudRuntimeBootstrap, cloud_commands::CloudSessionCommand};
use zuse_rpc::RpcService;

/// An agent with a helper process of its own. It asks, and goes on when it is answered.
const CLI: &str = r#"#!/bin/sh
here=$(dirname "$0")
read -r first || exit 1
while :; do
  case "$first" in
    *'"request_id":"zuse_initialize"'*)
      printf '%s\n' '{"type":"control_response","response":{"subtype":"success","request_id":"zuse_initialize","response":{}}}'
      read -r first || exit 1 ;;
    *) break ;;
  esac
done
say() {
  printf '%s\n' "{\"type\":\"stream_event\",\"event\":{\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"$1\"}}}"
  printf '%s\n' "{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"$1\",\"usage\":{\"input_tokens\":1,\"output_tokens\":1},\"session_id\":\"sess-swap\"}"
}
printf '%s\n' '{"type":"system","subtype":"init","model":"fixture","tools":[],"cwd":"/tmp","session_id":"sess-swap"}'
# As a real CLI: a model call lies between its start and what it says.
sleep 0.3
case "$first $*" in
  *Answering*) say "resumed" ;;
  *finish*) say "last words" ;;
  *permission-prompt-tool*)
    sleep 600 </dev/null >/dev/null 2>&1 &
    echo $$ $! > "$here/agent.pids"
    printf '%s\n' '{"type":"control_request","request_id":"cr-1","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","input":{"questions":[{"header":"Choice","question":"Pick one","options":["A","B"],"multiSelect":false}]}}}'
    if read -r answer; then kill $!; say "went on"; else echo > "$here/input.closed"; fi ;;
  # A side request of the engine, not the chat's agent.
  *) say "aside" ;;
esac
while read -r line; do :; done
"#;
const ROOT: &str = "ZUSE_TEST_SWAP_ROOT";
const PROMPT: &str = "ZUSE_TEST_SWAP_PROMPT";

fn core(root: &Path) -> Arc<EngineCore> {
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(
        zuse_providers::ClaudeHarness::new().with_executable(root.join("claude")),
    ));
    let core = EngineCore::assemble_with_profile(
        profile(root)
            .with_durable_command_commits()
            .with_managed_recovery(),
        Arc::new(registry),
        HarnessId::ClaudeCode,
        None,
    )
    .unwrap();
    core.chat_runtime.require_canonical_commands();
    Arc::new(core)
}
fn profile(root: &Path) -> EngineProfile {
    EngineProfile::legacy_personal(&root.join("data"), "owner")
}
fn database(root: &Path) -> PathBuf {
    profile(root).store_root().join("docs.sqlite3")
}
fn boot() -> CloudRuntimeBootstrap {
    serde_json::from_value(json!({"workspaceId":"task","zuseAccountId":"owner","chatId":"session","initialSessionId":"session","runtimeCredential":"synthetic","runtimeGeneration":1,"gatewayEpoch":1,"runtimeCredentialExpiresAt":9007199254740000i64,"gatewayUrl":"wss://fixture.invalid","gatewayProtocol":"fixture","sealedTranscriptKey":"synthetic","runtimeStorage":{"format":"zuse-rust-engine-v1","storageIncarnationId":"disk"},"commandAdmissionVersion":2})).unwrap()
}
fn command(id: &str, payload: Value) -> SessionCommandEntry {
    serde_json::from_value(json!({"id":id,"issuedBy":"cloud-mailbox:hmac-sha256:fixture","issuedAt":zuse_cloud_runtime::now_ms(),"expiresAt":9_007_199_254_740_991i64,"status":"pending","payload":payload})).unwrap()
}
/// What the server is told about the turn.
fn reported(root: &Path) -> String {
    rusqlite::Connection::open(database(root))
        .unwrap()
        .query_row(
            "SELECT state FROM zuse_task_execution_progress WHERE command_id='command'",
            [],
            |row| row.get(0),
        )
        .unwrap()
}
fn entries(core: &EngineCore) -> Vec<SessionMessageEntry> {
    let chat = core.chat_runtime.reopen("session").unwrap();
    chat.doc().read_entries().unwrap()
}
/// The open question: its request and the answer "B" to it.
fn open_question(core: &EngineCore) -> Option<Value> {
    entries(core).iter().find_map(|e| {
        e.parts.iter().find_map(|p| match p {
            MessagePart::Input {
                request_id,
                questions,
                resolved: false,
                ..
            } => questions.first().map(|question| {
                json!({"kind":"respondInput","requestId":request_id,"answers":[{"questionId":question.id,"labels":["B"]}]})
            }),
            _ => None,
        })
    })
}
fn says(core: &EngineCore, wanted: &str) -> bool {
    entries(core).iter().any(|e| {
        e.parts
            .iter()
            .any(|p| matches!(p, MessagePart::Text { text, .. } if text == wanted))
    })
}
fn failure(core: &EngineCore) -> bool {
    entries(core).iter().any(|e| {
        e.parts
            .iter()
            .any(|p| matches!(p, MessagePart::Error { .. }))
    })
}
async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(tokio::time::Instant::now() < deadline, "no {what}");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}
async fn answer_goes_through(core: &EngineCore, root: &Path, answer: Value, reply: &str) {
    let chats = &core.chat_runtime;
    chats
        .admit("session", command("answer", answer), None)
        .await
        .unwrap();
    chats.drain("session").await.unwrap();
    until(reply, || {
        says(core, reply) && !chats.turn_in_flight("session")
    })
    .await;
    assert_eq!(reported(root), "completed");
    assert!(!failure(core), "nothing says the turn failed");
}

/// Runs, that is: not gone and not only waiting to be collected.
fn runs(pid: &str) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| stat.rsplit(") ").next().map(|rest| !rest.starts_with('Z')))
        .unwrap_or(false)
}
/// The children of this process, also those that ended but are not collected.
fn children() -> Vec<String> {
    let tasks = std::fs::read_dir("/proc/self/task").unwrap().flatten();
    let children = tasks.filter_map(|t| std::fs::read_to_string(t.path().join("children")).ok());
    children
        .flat_map(|c| c.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
        .collect()
}
fn all_ended(what: impl Fn() -> bool) -> bool {
    (0..1000).any(|_| {
        std::thread::sleep(Duration::from_millis(10));
        what()
    })
}

/// The old runtime, and after its exec the new one. Only a test below starts it.
#[test]
fn old_runtime() {
    let Some(root) = std::env::var_os(ROOT).map(PathBuf::from) else {
        return;
    };
    if root.join("replacing").exists() {
        return new_runtime(&root);
    }
    let prompt = std::env::var(PROMPT).unwrap();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .thread_stack_size(zuse_engine::RUNTIME_STACK_SIZE)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let core = core(&root);
        core.rpc_service().handle(zuse_protocol::methods::MUTATE,json!({"op":"createChat","chatId":"session","deviceId":core.device_id,"cwd":root,"config":{"harness":"claude-code","model":"fixture","sandbox":"workspace-write"}})).await.unwrap();
        core.workspace.rename_chat("session", "Pre-titled").unwrap();
        let progress = Publisher::open(&database(&root), &boot(), &core).unwrap();
        let run = json!({"kind":"run","messageId":"message","request":{"prompt":prompt,"cwd":root,"harness":"claude-code","model":"fixture","sandbox":"workspace-write","autoApprove":false,"attachments":[]}});
        let registered: CloudSessionCommand = serde_json::from_value(json!({"commandId":"command","sessionId":"session","runtimeBinding":{"version":2,"policyRevision":1,"cwdRelative":"."},"payload":run})).unwrap();
        progress.register(&registered, "hmac-sha256:fixture").unwrap();
        let chats = &core.chat_runtime;
        chats.admit("session", command("command", run), None).await.unwrap();
        chats.drain("session").await.unwrap();
        let waits = if prompt == "finish" { "completed" } else { "waiting-input" };
        until(waits, || reported(&root) == waits).await;
        if prompt == "ask, seen" {
            until("question on screen", || open_question(&core).is_some()).await;
        }
        let mut parked = None;
        until("update boundary", || {
            parked = chats.try_park_for_update();
            parked.is_some()
        })
        .await;
        std::fs::write(root.join("replacing"), "").unwrap();
        let next = if prompt == "ask, broken" {
            root.join("missing/bin/next")
        } else {
            std::env::current_exe().unwrap()
        };
        let error = updates::exec_after_swap(&next, "token");
        // As the runtime does when the replacement did not start.
        chats.resume(parked.unwrap()).unwrap();
        assert_eq!(prompt, "ask, broken", "not replaced: {error}");

        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let ignored = status.lines().find_map(|l| l.strip_prefix("SigIgn:")).unwrap();
        let ignored = u64::from_str_radix(ignored.trim(), 16).unwrap();
        assert_ne!(ignored & (1 << (libc::SIGPIPE - 1)), 0, "a closed pipe ends the old program");
        // Whatever still ends the turn has the time to.
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(reported(&root), "waiting-input");
        let answer = open_question(&core).expect("the question is still open");
        answer_goes_through(&core, &root, answer, "went on").await;
        core.shutdown().await;
        std::fs::write(root.join("went-on"), "").unwrap();
    });
}
/// What the new program finds, and what is left when it ended that.
fn new_runtime(root: &Path) {
    // The launcher checks the new version first.
    std::thread::sleep(Duration::from_millis(200));
    let pids = std::fs::read_to_string(root.join("agent.pids")).unwrap_or_default();
    let alive = pids.split_whitespace().filter(|pid| runs(pid)).count();
    updates::end_children();
    let ended = all_ended(|| children().is_empty() && !pids.split_whitespace().any(runs));
    let found = json!({"alive":alive,"ended":ended});
    std::fs::write(root.join("new.json"), found.to_string()).unwrap();
}

fn update(prompt: &str) -> (tempfile::TempDir, Output) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let cli = dir.path().join("claude");
    std::fs::write(&cli, CLI).unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::create_dir(dir.path().join("data")).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "old_runtime", "--nocapture"])
        .env(ROOT, dir.path())
        .env(PROMPT, prompt)
        .output()
        .unwrap();
    (dir, output)
}
fn new_program_found(dir: &Path, output: &Output) -> Value {
    let found = std::fs::read(dir.join("new.json")).unwrap_or_else(|_| {
        panic!(
            "the old runtime was not replaced: {}\n{}{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    });
    serde_json::from_slice(&found).unwrap()
}

async fn the_question_survives(prompt: &str) {
    let (dir, output) = update(prompt);
    let root = dir.path();
    // The agent and its helper: nothing ended them under the old program, and
    // the agent never saw its input close.
    assert!(!root.join("input.closed").exists());
    assert_eq!(
        new_program_found(root, &output),
        json!({"alive":2,"ended":true})
    );
    assert_eq!(reported(root), "waiting-input");
    let core = core(root);
    let _progress =
        Publisher::open_with(&database(root), &boot(), &core, Start::AfterUpdateSwap).unwrap();
    let answer = open_question(&core).expect("the question is still open");
    answer_goes_through(&core, root, answer, "resumed").await;
    core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_question_on_screen_survives_the_update() {
    the_question_survives("ask, seen").await;
}
/// INVARIANT UPD-30: a turn counts as waiting only once the transcript has its question.
#[tokio::test(flavor = "multi_thread")]
async fn a_question_asked_right_before_the_update_survives_it() {
    the_question_survives("ask").await;
}
#[tokio::test(flavor = "multi_thread")]
async fn a_finished_turn_keeps_its_last_words_across_the_update() {
    let (dir, output) = update("finish");
    let root = dir.path();
    assert_eq!(new_program_found(root, &output)["ended"], true);
    assert_eq!(reported(root), "completed");
    let core = core(root);
    assert!(says(&core, "last words"));
    assert!(!failure(&core));
    core.shutdown().await;
}
#[test]
fn an_update_that_cannot_start_leaves_the_old_program_and_its_question() {
    let (dir, output) = update("ask, broken");
    assert!(
        output.status.success() && dir.path().join("went-on").exists(),
        "{}\n{}{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// One process through a hundred updates, each with an agent and its helper.
/// Only the test below starts it.
#[test]
fn updated_again_and_again() {
    use std::os::unix::process::CommandExt;
    let Some(root) = std::env::var_os(ROOT).map(PathBuf::from) else {
        return;
    };
    let count = root.join("count");
    let updates_done: u32 = std::fs::read_to_string(&count).map_or(0, |n| n.parse().unwrap());
    let inherited = children().iter().filter(|pid| runs(pid)).count();
    updates::end_children();
    if updates_done == 100 {
        let ended = all_ended(|| children().is_empty());
        std::fs::write(
            root.join("end"),
            json!({"inherited":inherited,"ended":ended}).to_string(),
        )
        .unwrap();
        return;
    }
    std::fs::write(&count, (updates_done + 1).to_string()).unwrap();
    let _agent = std::process::Command::new("sh")
        .args(["-c", "(while :; do sleep 600; done) </dev/null >/dev/null 2>&1 & while read -r line; do :; done"])
        .arg(&root)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    panic!(
        "{}",
        updates::exec_after_swap(&std::env::current_exe().unwrap(), "token")
    );
}
#[test]
fn nothing_remains_after_a_hundred_updates() {
    let dir = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "updated_again_and_again", "--nocapture"])
        .env(ROOT, dir.path())
        .output()
        .unwrap();
    let end = std::fs::read(dir.path().join("end"))
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)));
    assert_eq!(
        serde_json::from_slice::<Value>(&end).unwrap(),
        // Each program ended the one agent before it: nothing adds up.
        json!({"inherited":1,"ended":true})
    );
    let mark = dir.path().to_string_lossy().into_owned();
    let left = || {
        std::fs::read_dir("/proc")
            .unwrap()
            .flatten()
            .filter_map(|p| std::fs::read(p.path().join("cmdline")).ok())
            .filter(|line| String::from_utf8_lossy(line).contains(&mark))
            .count()
    };
    assert!(all_ended(|| left() == 0), "{} still run", left());
}
