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
        sandbox: SandboxPolicy::default(),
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
