//! A worker thread's finished turn reaches its Intern with what the turn
//! wrote. The worker's computer says that a turn ended before it stores the
//! turn's reply; an Intern told in between runs a turn that finds no reply
//! (F11, flow 7 on runtime 0.29.1). Real PG under the restricted role.
use super::asset_release::{DISK, Fixture, SESSION, WS, access, fixture_as};
use super::message_record::{attempt, count, drain, paid, sealed, stored};
use super::steer_settings::{runs, settings, submit};
use super::*;
use zuse_protocol::cloud_task_commands::{self as w, ExecutionState as E};

const COMMAND: &str = "send:work";
const TURN: &str = "turn-of-send:work";

/// One computer that is both the Intern's and its worker's, whose worker
/// turn completed at the returned time.
async fn a_worker_turn_completed() -> (Fixture, i64) {
    let setup = concat!(
        include_str!("../../../../migrations/0094_zapper_threads.sql"),
        include_str!("../../../../migrations/0098_drive_cleanup_and_thread_delivery.sql")
    );
    let f = fixture_as(&[], &access(), json!({}), setup).await;
    super::asset_release::execute(
        &f.control,
        &super::message_record::launch(),
        &[E::Starting, E::Completed],
        f.now,
    )
    .await;
    paid(&f).await;
    let work = Some(settings("codex", "fixture"));
    let receipt = submit(&f, "work", "run", work, f.now + 100_000).await;
    assert_eq!(receipt.held_reason, None, "the work runs at once");
    runs(&f, COMMAND, f.now + 100_001).await;
    sqlx::query("INSERT INTO zuse_rust_zapper_threads(child_workspace,parent_workspace,coordinator_chat,zapper_id,worker_chat,name,initial_delivery,created_at) VALUES($1,$1,$2,'release','zapper-worker-1','Fix login','delegate-1',0)")
        .bind(WS).bind(SESSION).execute(&f.pool).await.unwrap();
    let ended = f.now + 100_002;
    let fingerprint = attempt(&f, COMMAND).await["fingerprint"]
        .as_str()
        .unwrap()
        .to_owned();
    f.control
        .task_command_progress(
            WS,
            "runtime-fixture",
            &w::Progress {
                command_id: COMMAND.into(),
                fingerprint,
                storage_incarnation_id: DISK.into(),
                revision: 4,
                state: E::Completed,
                turn_id: Some(TURN.into()),
                error_code: None,
                acted: None,
            },
            ended,
        )
        .await
        .unwrap();
    assert_eq!(due(&f).await, 1, "the ended turn has a report");
    (f, ended)
}
/// The worker stored its conversation, with the turn's reply as `status`.
async fn stores_reply(f: &Fixture, status: &str) {
    let owner = access().owner_id;
    sqlx::query("INSERT INTO zuse_rust_task_history_sessions(workspace_id,session_id,runtime_generation,stream_epoch,stream_version,message_count,ciphertext,updated_at) VALUES($1,$2,1,'epoch',1,1,'not-opened',$3) ON CONFLICT DO NOTHING")
        .bind(WS).bind(SESSION).bind(f.now).execute(&f.pool).await.unwrap();
    let entry = json!({"id":TURN,"role":"assistant","status":status,"parts":[{"kind":"text","text":"Done"}]});
    let context = crate::runtime::task_history::history_context(&owner, WS, SESSION, Some(1));
    let sealed = f
        .control
        .master
        .seal_api(&context, &entry.to_string())
        .unwrap();
    sqlx::query("INSERT INTO zuse_rust_task_history_messages(workspace_id,session_id,message_sequence,projection_cursor,ciphertext) VALUES($1,$2,1,'1:epoch:1',$3) ON CONFLICT(workspace_id,session_id,message_sequence) DO UPDATE SET ciphertext=EXCLUDED.ciphertext")
        .bind(WS).bind(SESSION).bind(sealed).execute(&f.pool).await.unwrap();
}
/// The reports not posted yet.
async fn due(f: &Fixture) -> i64 {
    count(
        f,
        "SELECT count(*) FROM zuse_rust_zapper_thread_reports WHERE child_workspace=$1",
    )
    .await
}
/// The reports the Intern's conversation was sent.
async fn posted(f: &Fixture) -> i64 {
    count(f, "SELECT count(*) FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND message_id LIKE 'zapper-report-%' AND origin='report'").await
}
/// What the Intern's conversation was told, once it was sent.
async fn report_text(f: &Fixture) -> String {
    drain(f, f.now + 300_000).await;
    let message: String = sqlx::query_scalar("SELECT message_id FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND origin='report'")
        .bind(WS).fetch_one(&f.pool).await.unwrap();
    let command = stored(f, &message).await["claimed_command_id"].clone();
    let sealed = sealed(f, command.as_str().expect("the report is sent")).await;
    sealed["payload"]["request"]["prompt"]
        .as_str()
        .unwrap()
        .to_owned()
}
/// One pass of the worker that posts reports.
async fn sweep(f: &Fixture, now: i64) {
    for _ in 0..20 {
        if !f.control.deliver_intern_reports_once(now).await.unwrap() {
            return;
        }
    }
    panic!("a pass never ends");
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_worker_report_is_posted_once_the_turns_reply_can_be_read() {
    let (f, ended) = a_worker_turn_completed().await;
    sweep(&f, ended + 1).await;
    assert_eq!((posted(&f).await, due(&f).await), (0, 1), "no reply yet");
    // Still being written is not the reply.
    stores_reply(&f, "streaming").await;
    sweep(&f, ended + 1_100).await;
    assert_eq!((posted(&f).await, due(&f).await), (0, 1), "half a reply");
    stores_reply(&f, "complete").await;
    sweep(&f, ended + 2_200).await;
    assert_eq!(
        (posted(&f).await, due(&f).await),
        (1, 0),
        "the reply is there"
    );
    let text = report_text(&f).await;
    assert!(text.contains("\nStatus: completed\n"), "{text}");
    assert!(text.contains(&format!("\nReply: {TURN}\n")), "{text}");
    sweep(&f, ended + 60_000).await;
    assert_eq!(posted(&f).await, 1, "one report for one turn");
    f.close().await;
}

/// The computer was lost before it stored the reply: the Intern hears once
/// that the turn failed, with the code, and never that it completed. A reply
/// stored later changes nothing.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_worker_report_whose_reply_never_comes_is_one_failed_report_with_a_code() {
    let (f, ended) = a_worker_turn_completed().await;
    sweep(&f, ended + 29_000).await;
    assert_eq!((posted(&f).await, due(&f).await), (0, 1));
    sweep(&f, ended + 30_000).await;
    assert_eq!((posted(&f).await, due(&f).await), (1, 0));
    let text = report_text(&f).await;
    assert!(text.contains("\nStatus: failed (runtime_lost)\n"), "{text}");
    assert!(text.contains("\nReply: \n"), "names no reply: {text}");
    assert!(!text.contains("completed"), "{text}");
    stores_reply(&f, "complete").await;
    sweep(&f, ended + 600_000).await;
    assert_eq!((posted(&f).await, due(&f).await), (1, 0), "no second one");
    f.close().await;
}
