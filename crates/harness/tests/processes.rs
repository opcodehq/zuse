#![cfg(unix)]
use async_trait::async_trait;
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio_util::sync::CancellationToken;
use zuse_harness::{Error, PermissionMode, ToolContext, processes::*};
#[derive(Default)]
struct Notices {
    values: Mutex<Vec<ProcessNotice>>,
    fail: AtomicBool,
}
#[async_trait]
impl ProcessNotifier for Notices {
    async fn notify(&self, notice: ProcessNotice) -> Result<(), Error> {
        if self.fail.load(Ordering::Acquire) {
            return Err(Error::Storage);
        }
        let mut values = self.values.lock().unwrap();
        if !values.iter().any(|prior| prior.id == notice.id) {
            values.push(notice);
        }
        Ok(())
    }
}
fn context(agent: &str) -> ToolContext {
    ToolContext {
        agent_id: agent.into(),
        call_id: "fixture-call".into(),
        cancel: CancellationToken::new(),
        permission_mode: PermissionMode::Default,
        read_only: false,
    }
}
fn command(text: &str, cwd: PathBuf) -> ProcessStart {
    ProcessStart {
        file: "/bin/bash".into(),
        args: vec!["-c".into(), text.into()],
        cwd,
        label: "fixture command".into(),
        timeout_ms: 10000,
        notify_on_output: None,
        notify: true,
    }
}
fn options(root: &std::path::Path, notices: Arc<Notices>) -> ProcessOptions {
    let mut options = ProcessOptions::new("root".into(), root.join("artifacts"), notices).unwrap();
    options.command_host = PathBuf::from(env!("CARGO_BIN_EXE_zuse-command-host"));
    options
}
async fn completed(manager: &Processes, id: &str) -> ProcessRecord {
    tokio::time::timeout(
        Duration::from_secs(6),
        manager.wait(id, "root", 30000, &CancellationToken::new()),
    )
    .await
    .unwrap()
    .unwrap()
}
#[tokio::test]
async fn output_limits_deadlines_and_agent_interrupts_reap_commands() {
    let root = tempfile::tempdir().unwrap();
    let mut settings = options(root.path(), Arc::new(Notices::default()));
    settings.max_output_bytes = 128;
    let manager = Processes::open(settings).await.unwrap();
    let owner = context("child-a");
    let loud = manager
        .start(
            command(
                "while :; do printf 'abcdefghijklmno'; done",
                root.path().into(),
            ),
            &owner,
        )
        .await
        .unwrap();
    assert_eq!(
        completed(&manager, &loud.id).await.status,
        ProcessStatus::OutputLimit
    );
    let output = manager.output(&loud.id, "root", 0, 64000).await.unwrap();
    assert_eq!(output.next_cursor, 128);
    assert_eq!(std::fs::metadata(output.artifact).unwrap().len(), 128);
    let mut short = command("sleep 30", root.path().into());
    short.timeout_ms = 100;
    let short = manager.start(short, &owner).await.unwrap();
    assert_eq!(
        completed(&manager, &short.id).await.status,
        ProcessStatus::TimedOut
    );
    let waiting = manager
        .start(command("sleep 30", root.path().into()), &owner)
        .await
        .unwrap();
    manager.interrupt_agents(&["child-a".into()]).await;
    assert_eq!(
        manager
            .output(&waiting.id, "root", 0, 100)
            .await
            .unwrap()
            .process
            .status,
        ProcessStatus::Cancelled
    );
    manager.close().await;
    assert!(
        manager
            .start(command("touch must-not-exist", root.path().into()), &owner)
            .await
            .is_err()
    );
    assert!(!root.path().join("must-not-exist").exists());
}
/// A result that says a command ended is enough: a notice as well would be
/// one more message in every later request, or wake an idle agent for nothing.
#[tokio::test]
async fn only_a_command_nobody_waited_for_sends_a_notice() {
    let root = tempfile::tempdir().unwrap();
    let notices = Arc::new(Notices::default());
    let manager = Processes::open(options(root.path(), notices.clone()))
        .await
        .unwrap();
    let waited = manager
        .start(command("sleep 0.2", root.path().into()), &context("root"))
        .await
        .unwrap();
    let waited = completed(&manager, &waited.id).await;
    assert_eq!(waited.status, ProcessStatus::Exited);
    assert!(waited.completion_notified);
    let alone = manager
        .start(command("true", root.path().into()), &context("root"))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(6), async {
        while notices.values.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("no notice");
    let told = notices.values.lock().unwrap().clone();
    assert_eq!(told.len(), 1);
    assert_eq!(told[0].process_id, alone.id);
    manager.close().await;
}

#[tokio::test]
async fn a_wait_returns_only_output_nobody_has_read() {
    let root = tempfile::tempdir().unwrap();
    let manager = Processes::open(options(root.path(), Arc::new(Notices::default())))
        .await
        .unwrap();
    let owner = context("root");
    let text = "printf one; read line; printf two; exit 3";
    let started = manager
        .start(command(text, root.path().into()), &owner)
        .await
        .unwrap();
    let first = tokio::time::timeout(Duration::from_secs(6), async {
        loop {
            let output = manager.unread(&started.id, "root", 100).await.unwrap();
            if !output.text.is_empty() {
                break output;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        first.to_string(),
        format!("Still running. process_id: {}\none", started.id)
    );
    let nothing = manager.unread(&started.id, "root", 100).await.unwrap();
    assert!(nothing.to_string().ends_with("No new output."));
    manager
        .write(&started.id, "root", "\n", true, &owner.cancel)
        .await
        .unwrap();
    completed(&manager, &started.id).await;
    let rest = manager.unread(&started.id, "root", 100).await.unwrap();
    assert_eq!(rest.to_string(), "Exit code 3\nOutput from byte 3:\ntwo");
    let cut = manager.output(&started.id, "root", 0, 4).await.unwrap();
    let cut = cut.to_string();
    assert!(
        cut.starts_with("Exit code 3\nonet\n[2 more bytes:"),
        "{cut}"
    );
    manager.close().await;
}

#[tokio::test]
async fn only_returned_commands_outlive_turn_cancellation_and_explicit_stop_still_owns_them() {
    let root = tempfile::tempdir().unwrap();
    let manager = Processes::open(options(root.path(), Arc::new(Notices::default())))
        .await
        .unwrap();
    let owner = context("child-a");
    let waiting = manager
        .start(
            command("read line; printf '%s' \"$line\"", root.path().into()),
            &owner,
        )
        .await
        .unwrap();
    assert!(
        manager
            .handoff(&waiting.id, "child-b", &owner.cancel)
            .is_err()
    );
    manager
        .handoff(&waiting.id, "child-a", &owner.cancel)
        .unwrap();
    owner.cancel.cancel();
    manager
        .write(
            &waiting.id,
            "child-a",
            "survived\n",
            true,
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(
        completed(&manager, &waiting.id).await.status,
        ProcessStatus::Exited
    );
    assert_eq!(
        manager
            .output(&waiting.id, "root", 0, 100)
            .await
            .unwrap()
            .text,
        "survived"
    );

    let abandoned = context("child-a");
    let pending = manager
        .start(command("sleep 30", root.path().into()), &abandoned)
        .await
        .unwrap();
    abandoned.cancel.cancel();
    assert!(
        manager
            .handoff(&pending.id, "child-a", &abandoned.cancel)
            .is_err()
    );
    assert_eq!(
        completed(&manager, &pending.id).await.status,
        ProcessStatus::Cancelled
    );

    let owner = context("child-a");
    let owned = manager
        .start(command("sleep 30", root.path().into()), &owner)
        .await
        .unwrap();
    manager
        .handoff(&owned.id, "child-a", &owner.cancel)
        .unwrap();
    owner.cancel.cancel();
    manager.interrupt_agents(&["child-a".into()]).await;
    assert_eq!(
        completed(&manager, &owned.id).await.status,
        ProcessStatus::Cancelled
    );

    let owner = context("root");
    let owned = manager
        .start(command("sleep 30", root.path().into()), &owner)
        .await
        .unwrap();
    manager.handoff(&owned.id, "root", &owner.cancel).unwrap();
    manager.close().await;
    assert_eq!(
        completed(&manager, &owned.id).await.status,
        ProcessStatus::Cancelled
    );
}

#[tokio::test]
async fn os_sandbox_blocks_writes_in_read_only_mode_and_allows_reads_and_workspace_writes() {
    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::write(workspace.join("hello.txt"), "sandbox-ok").unwrap();

    // 1. ReadOnly mode: reading works, writing fails at the OS level.
    let mut ro_opts = options(root.path(), Arc::new(Notices::default()));
    ro_opts.sandbox = SandboxPolicy::read_only();
    let ro_manager = Processes::open(ro_opts).await.unwrap();
    let owner = context("root");

    let read_proc = ro_manager
        .start(command("cat hello.txt", workspace.clone()), &owner)
        .await
        .unwrap();
    let read_done = completed(&ro_manager, &read_proc.id).await;
    // Exit code 126 indicates the host kernel lacks Landlock LSM support.
    if read_done.exit_code == Some(126) {
        ro_manager.close().await;
        return;
    }
    assert_eq!(read_done.status, ProcessStatus::Exited);
    assert_eq!(read_done.exit_code, Some(0));
    assert_eq!(
        ro_manager
            .output(&read_proc.id, "root", 0, 100)
            .await
            .unwrap()
            .text,
        "sandbox-ok"
    );

    let write_proc = ro_manager
        .start(
            command("echo blocked > forbidden.txt", workspace.clone()),
            &owner,
        )
        .await
        .unwrap();
    let write_done = completed(&ro_manager, &write_proc.id).await;
    assert_eq!(write_done.status, ProcessStatus::Exited);
    assert_ne!(write_done.exit_code, Some(0));
    assert!(!workspace.join("forbidden.txt").exists());
    ro_manager.close().await;

    // 2. WorkspaceWrite mode: writing inside workspace succeeds.
    let mut ws_opts = options(root.path(), Arc::new(Notices::default()));
    ws_opts.sandbox = SandboxPolicy::workspace_write(workspace.clone());
    let ws_manager = Processes::open(ws_opts).await.unwrap();
    let ok_write = ws_manager
        .start(
            command("printf 'written' > allowed.txt", workspace.clone()),
            &owner,
        )
        .await
        .unwrap();
    let ok_done = completed(&ws_manager, &ok_write.id).await;
    assert_eq!(ok_done.status, ProcessStatus::Exited);
    assert_eq!(ok_done.exit_code, Some(0));
    assert_eq!(
        std::fs::read_to_string(workspace.join("allowed.txt")).unwrap(),
        "written"
    );
    ws_manager.close().await;
}
