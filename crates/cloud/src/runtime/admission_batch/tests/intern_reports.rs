//! A worker thread's finished turn reaches its Intern with what the turn
//! wrote. The worker's computer says that a turn ended before it stores the
//! turn's reply; an Intern told in between runs a turn that finds no reply
//! (F11, flow 7 on runtime 0.29.1). Real PG under the restricted role.
use super::asset_release::{DISK, Fixture, SESSION, WS, access, fixture_as};
use super::message_record::{attempt, paid};
use super::steer_settings::{runs, settings, submit};
use super::*;
use zuse_protocol::cloud_task_commands::{self as w, ExecutionState as E};

const COMMAND: &str = "send:work";
const TURN: &str = "turn-of-send:work";
const WORKER: &str = "worker-computer";

/// An Intern's computer (`WS`) and its worker's own (`WORKER`), whose turn
/// completed at the returned time.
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
    // The worker's turn and its report, on a computer of its own.
    for (table, mut own) in [
        (
            "api_cloud_workspaces",
            json!({"chat_id":"chat-worker","idempotency_key":"key:worker","branch":"task/worker","provider_sandbox_id":"worker-machine"}),
        ),
        ("zuse_rust_task_command_policies", json!({})),
        ("zuse_rust_task_command_sessions", json!({})),
        ("zuse_rust_task_command_execution", json!({})),
        (
            "zuse_rust_zapper_threads",
            json!({"child_workspace":WORKER,"parent_workspace":WS}),
        ),
        (
            "zuse_rust_zapper_thread_reports",
            json!({"child_workspace":WORKER}),
        ),
    ] {
        let key = if own.get("child_workspace").is_some() {
            "child_workspace"
        } else {
            "workspace_id"
        };
        own[key] = json!(WORKER);
        sqlx::query(&format!("INSERT INTO {table} SELECT (jsonb_populate_record(NULL::{table},to_jsonb(t)||$2)).* FROM {table} t WHERE t.{key}=$1"))
            .bind(WS).bind(own).execute(&f.pool).await.unwrap();
    }
    sqlx::query("DELETE FROM zuse_rust_zapper_threads WHERE child_workspace=$1")
        .bind(WS)
        .execute(&f.pool)
        .await
        .unwrap();
    assert_eq!(due(&f).await, 1, "the ended turn has a report");
    (f, ended)
}
/// The worker's computer as the server sees it: `state`, and `config` on top
/// of its settings.
async fn worker_is(f: &Fixture, state: &str, config: Value) {
    sqlx::query("UPDATE api_cloud_workspaces SET state=$2,request_config=request_config||$3 WHERE workspace_id=$1")
        .bind(WORKER).bind(state).bind(config).execute(&f.pool).await.unwrap();
}
/// The worker stored its conversation, with the turn's reply as `status`.
async fn stores_reply(f: &Fixture, status: &str) {
    let owner = access().owner_id;
    sqlx::query("INSERT INTO zuse_rust_task_history_sessions(workspace_id,session_id,runtime_generation,stream_epoch,stream_version,message_count,ciphertext,updated_at) VALUES($1,$2,1,'epoch',1,1,'not-opened',$3) ON CONFLICT DO NOTHING")
        .bind(WORKER).bind(SESSION).bind(f.now).execute(&f.pool).await.unwrap();
    let entry = json!({"id":TURN,"role":"assistant","status":status,"parts":[{"kind":"text","text":"Done"}]});
    let context = crate::runtime::task_history::history_context(&owner, WORKER, SESSION, Some(1));
    let sealed = f
        .control
        .master
        .seal_api(&context, &entry.to_string())
        .unwrap();
    sqlx::query("INSERT INTO zuse_rust_task_history_messages(workspace_id,session_id,message_sequence,projection_cursor,ciphertext) VALUES($1,$2,1,'1:epoch:1',$3) ON CONFLICT(workspace_id,session_id,message_sequence) DO UPDATE SET ciphertext=EXCLUDED.ciphertext")
        .bind(WORKER).bind(SESSION).bind(sealed).execute(&f.pool).await.unwrap();
}
/// The reports not posted yet.
async fn due(f: &Fixture) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM zuse_rust_zapper_thread_reports WHERE child_workspace=$1",
    )
    .bind(WORKER)
    .fetch_one(&f.application)
    .await
    .unwrap()
}
/// What the Intern's conversation was told, report by report.
async fn told(f: &Fixture) -> Vec<String> {
    let query = zuse_protocol::messages::ReadQuery::default();
    f.control
        .message_records(WS, &access(), SESSION, &query)
        .await
        .unwrap()
        .records
        .into_iter()
        .filter(|record| record.origin.as_deref() == Some("report"))
        .map(|record| record.input.text)
        .collect()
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
    assert_eq!(
        (told(&f).await.len(), due(&f).await),
        (0, 1),
        "no reply yet"
    );
    // Still being written is not the reply.
    stores_reply(&f, "streaming").await;
    sweep(&f, ended + 1_100).await;
    assert_eq!((told(&f).await.len(), due(&f).await), (0, 1), "half of it");
    // A slow computer that is alive is waited for, however long it takes: its
    // runtime renews, and the result is not thrown away.
    for minutes in [1, 10, 40] {
        let now = ended + minutes * 60_000;
        worker_is(
            &f,
            "ready",
            json!({"runtimeCredentialExpiresAtMs":now+900_000}),
        )
        .await;
        sweep(&f, now).await;
        assert_eq!(
            (told(&f).await.len(), due(&f).await),
            (0, 1),
            "alive after {minutes} min"
        );
    }
    stores_reply(&f, "complete").await;
    let now = ended + 50 * 60_000;
    sweep(&f, now).await;
    let reports = told(&f).await;
    assert_eq!((reports.len(), due(&f).await), (1, 0), "it is there");
    let text = &reports[0];
    assert!(text.contains("\nStatus: completed\n"), "{text}");
    assert!(text.contains(&format!("\nReply: {TURN}\n")), "{text}");
    sweep(&f, now + 60_000).await;
    assert_eq!(told(&f).await.len(), 1, "one report for one turn");
    f.close().await;
}

/// The computer was lost before it stored the reply: the Intern hears once
/// that the turn failed, with the code, and never that it completed. It hears
/// as soon as the server knows, whichever way it learns, and not before. A
/// reply stored later changes nothing.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_worker_report_whose_reply_never_comes_is_one_failed_report_with_a_code() {
    for lost in [
        "its runtime stopped renewing",
        "it was put to sleep",
        "it was deleted",
        "its disk was replaced",
        "it stayed quiet for as long as a computer may",
    ] {
        let (f, ended) = a_worker_turn_completed().await;
        let mut now = ended + 120_000;
        let renews = |until: i64| json!({"runtimeCredentialExpiresAtMs":until});
        worker_is(&f, "ready", renews(now + 900_000)).await;
        sweep(&f, now).await;
        assert_eq!(
            (told(&f).await.len(), due(&f).await),
            (0, 1),
            "{lost}: slow"
        );
        match lost {
            "its runtime stopped renewing" => {
                // Its lease ends, and it misses the renewal by three minutes.
                now += 900_000 + 180_000;
                sweep(&f, now - 60_000).await;
                assert_eq!((told(&f).await.len(), due(&f).await), (0, 1), "{lost}");
            }
            "it was put to sleep" => {
                now += 60_000;
                worker_is(&f, "paused", json!({})).await;
            }
            "it was deleted" => {
                now += 60_000;
                worker_is(&f, "deleted", json!({})).await;
            }
            "its disk was replaced" => {
                now += 60_000;
                let disk = json!({"rustRuntimeStorage":{"storageIncarnationId":"another"}});
                worker_is(&f, "ready", disk).await;
            }
            _ => {
                now = ended + f.control.max_quiet_awake_ms();
                worker_is(&f, "ready", renews(now + 900_000)).await;
            }
        }
        sweep(&f, now).await;
        let reports = told(&f).await;
        assert_eq!((reports.len(), due(&f).await), (1, 0), "{lost}");
        let text = &reports[0];
        assert!(text.contains("\nStatus: failed (runtime_lost)\n"), "{text}");
        assert!(text.contains("\nReply: \n"), "names no reply: {text}");
        assert!(!text.contains("completed"), "{text}");
        stores_reply(&f, "complete").await;
        sweep(&f, now + 600_000).await;
        assert_eq!(told(&f).await.len(), 1, "{lost}: no second one");
        assert_eq!(due(&f).await, 0, "{lost}");
        f.close().await;
    }
}

/// The reply was stored just before the computer went away: the last look
/// finds it, and the Intern gets the result.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_worker_report_finds_the_reply_of_a_computer_that_is_gone() {
    let (f, ended) = a_worker_turn_completed().await;
    stores_reply(&f, "complete").await;
    worker_is(&f, "paused", json!({})).await;
    sweep(&f, ended + 3_600_000).await;
    let reports = told(&f).await;
    assert_eq!((reports.len(), due(&f).await), (1, 0));
    let text = &reports[0];
    assert!(text.contains("\nStatus: completed\n"), "{text}");
    f.close().await;
}

/// A thread's turn is over, whoever ended it: its computer, or the server
/// because that computer was replaced, was put to sleep, went silent or
/// refused the message. The Intern hears each once, and never of a turn that
/// runs again by itself. Unheard, the thread also keeps one of the Intern's
/// places, and takes no other message from it.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn an_intern_hears_how_its_threads_turn_ended_whoever_ended_it() {
    use super::message_record::{awake, lease, progress, restarted};
    use zuse_protocol::cloud_commands::{AcknowledgmentState, RuntimeAcknowledgment};
    const WINDOW: i64 = 600_000;
    let setup = concat!(
        include_str!("../../../../migrations/0094_zapper_threads.sql"),
        include_str!("../../../../migrations/0098_drive_cleanup_and_thread_delivery.sql")
    );
    let mut unheard = vec![];
    for (case, state, code) in [
        ("reported", "outcome-unknown", "runtime-process-lost"),
        ("replaced", "outcome-unknown", "runtime-execution-replaced"),
        ("put to sleep", "outcome-unknown", "runtime-process-lost"),
        ("silent", "failed", "stalled"),
        ("refused", "failed", "command-admission-rejected"),
        ("runs again", "", ""),
    ] {
        let mut f = fixture_as(&[], &access(), json!({}), setup).await;
        std::sync::Arc::get_mut(&mut f.control)
            .unwrap()
            .creation_accounts = vec!["user-test".to_owned()].into();
        super::asset_release::execute(
            &f.control,
            &super::message_record::launch(),
            &[E::Starting, E::Completed],
            f.now,
        )
        .await;
        paid(&f).await;
        restarted(&f, 1, true).await;
        awake(&f).await;
        sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{runtimeBootstrapReceipt,capabilities}',$2) WHERE workspace_id=$1")
            .bind(WS).bind(json!([w::MESSAGE_LIFECYCLE_CAPABILITY, w::LIVENESS_CAPABILITY])).execute(&f.pool).await.unwrap();
        sqlx::query("INSERT INTO zuse_rust_zapper_threads(child_workspace,parent_workspace,coordinator_chat,zapper_id,worker_chat,name,initial_delivery,created_at) VALUES($1,$1,$2,'release','zapper-worker-1','Fix login','delegate-1',0)")
            .bind(WS).bind(SESSION).execute(&f.pool).await.unwrap();
        let now = f.now + 10;
        let work = Some(settings("codex", "fixture"));
        assert_eq!(submit(&f, "work", "run", work, now).await.held_reason, None);
        match case {
            "refused" => {}
            // Its computer took it and never started it.
            "runs again" => {
                super::asset_release::execute(&f.control, COMMAND, &[E::Starting], now).await
            }
            _ => runs(&f, COMMAND, now + 1).await,
        }
        match case {
            "reported" => {
                let gone = Some("runtime-process-lost");
                progress(&f, COMMAND, 9, E::OutcomeUnknown, gone, now + 2)
                    .await
                    .unwrap();
            }
            "replaced" | "runs again" => {
                restarted(&f, 2, false).await;
                lease(&f, now + 2).await;
            }
            "put to sleep" => {
                let late = now + 3_600_000 + 600_000;
                assert!(f.control.backstop_sleep_once(late).await.unwrap());
            }
            "silent" => {
                let late = now + WINDOW + 10;
                assert_eq!(f.control.stall_silent_turns(late, WINDOW).await.unwrap(), 1);
            }
            _ => {
                let refusal = RuntimeAcknowledgment {
                    command_id: COMMAND.into(),
                    lease_token: String::new(),
                    fingerprint: attempt(&f, COMMAND).await["fingerprint"]
                        .as_str()
                        .unwrap()
                        .into(),
                    state: AcknowledgmentState::Rejected,
                    category: None,
                    result_iv: None,
                    result_ciphertext: None,
                };
                let mut tx = f.application.begin().await.unwrap();
                f.control
                    .task_delivery_fact_tx(&mut tx, WS, &refusal, now + 2)
                    .await
                    .unwrap();
                tx.commit().await.unwrap();
            }
        }
        let ended = attempt(&f, COMMAND).await;
        if case != "runs again" {
            assert_eq!(
                (&ended["state"], &ended["error_code"]),
                (&json!(state), &json!(code)),
                "{case}: the turn is over"
            );
        }
        let reports: Vec<(String, Option<String>)> = sqlx::query_as("SELECT state,error_code FROM zuse_rust_zapper_thread_reports WHERE child_workspace=$1 AND command_id LIKE $2||':%'")
            .bind(WS).bind(COMMAND).fetch_all(&f.application).await.unwrap();
        let expected = match case {
            "runs again" => vec![],
            _ => vec![(state.to_owned(), Some(code.to_owned()))],
        };
        if reports != expected {
            unheard.push((case, reports));
        }
        f.close().await;
    }
    assert!(unheard.is_empty(), "the Intern was not told: {unheard:?}");
}
