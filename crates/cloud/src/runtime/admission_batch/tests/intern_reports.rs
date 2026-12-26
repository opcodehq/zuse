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
    stores_reply_of(f, WORKER, TURN, status).await;
}
async fn stores_reply_of(f: &Fixture, worker: &str, turn: &str, status: &str) {
    let owner = access().owner_id;
    sqlx::query("INSERT INTO zuse_rust_task_history_sessions(workspace_id,session_id,runtime_generation,stream_epoch,stream_version,message_count,ciphertext,updated_at) VALUES($1,$2,1,'epoch',1,1,'not-opened',$3) ON CONFLICT DO NOTHING")
        .bind(worker).bind(SESSION).bind(f.now).execute(&f.pool).await.unwrap();
    let entry = json!({"id":turn,"role":"assistant","status":status,"parts":[{"kind":"text","text":"Done"}]});
    let context = crate::runtime::task_history::history_context(&owner, worker, SESSION, Some(1));
    let sealed = f
        .control
        .master
        .seal_api(&context, &entry.to_string())
        .unwrap();
    sqlx::query("INSERT INTO zuse_rust_task_history_messages(workspace_id,session_id,message_sequence,projection_cursor,ciphertext) VALUES($1,$2,1,'1:epoch:1',$3) ON CONFLICT(workspace_id,session_id,message_sequence) DO UPDATE SET ciphertext=EXCLUDED.ciphertext")
        .bind(worker).bind(SESSION).bind(sealed).execute(&f.pool).await.unwrap();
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
    told_on(f, WS).await
}
async fn told_on(f: &Fixture, intern: &str) -> Vec<String> {
    let query = zuse_protocol::messages::ReadQuery::default();
    f.control
        .message_records(intern, &access(), SESSION, &query)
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

/// The computer refuses `command`: no turn of it ever runs.
async fn refuse(f: &Fixture, command: &str, now: i64) {
    acknowledge(f, command, "rejected", now).await;
}
/// Its computer asks for `command` and answers for it with `state`.
async fn acknowledge(f: &Fixture, command: &str, state: &str, now: i64) {
    let given = super::message_record::lease(f, now).await;
    assert_eq!(given.len(), 1, "{command} is handed out");
    assert_eq!(given[0].command.command_id, command);
    let answer = serde_json::from_value(json!({
        "commandId": command, "leaseToken": given[0].lease_token,
        "fingerprint": given[0].command.fingerprint, "state": state
    }))
    .unwrap();
    f.control
        .command_ack(WS, "runtime-fixture", &answer, now)
        .await
        .unwrap();
}
/// What waits to be told to the Intern: the ended command, how, and why.
async fn reports(f: &Fixture) -> Vec<(String, Option<String>)> {
    sqlx::query_as("SELECT command_id,error_code FROM zuse_rust_zapper_thread_reports WHERE child_workspace=$1 ORDER BY command_id")
        .bind(WS).fetch_all(&f.application).await.unwrap()
}
/// A thread that works for an Intern, awake, with its first turn long over.
async fn a_thread() -> Fixture {
    a_thread_of(true).await
}
/// The same; when not `begun`, its computer has yet to take the first turn.
async fn a_thread_of(begun: bool) -> Fixture {
    let setup = concat!(
        include_str!("../../../../migrations/0094_zapper_threads.sql"),
        include_str!("../../../../migrations/0098_drive_cleanup_and_thread_delivery.sql")
    );
    let mut f = fixture_as(&[], &access(), json!({}), setup).await;
    std::sync::Arc::get_mut(&mut f.control)
        .unwrap()
        .creation_accounts = vec!["user-test".to_owned()].into();
    if begun {
        super::asset_release::execute(
            &f.control,
            &super::message_record::launch(),
            &[E::Starting, E::Completed],
            f.now,
        )
        .await;
    }
    paid(&f).await;
    super::message_record::restarted(&f, 1, true).await;
    super::message_record::awake(&f).await;
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{runtimeBootstrapReceipt,capabilities}',$2) WHERE workspace_id=$1")
        .bind(WS).bind(json!([w::MESSAGE_LIFECYCLE_CAPABILITY, w::LIVENESS_CAPABILITY])).execute(&f.pool).await.unwrap();
    sqlx::query("INSERT INTO zuse_rust_zapper_threads(child_workspace,parent_workspace,coordinator_chat,zapper_id,worker_chat,name,initial_delivery,created_at) VALUES($1,$1,$2,'release','zapper-worker-1','Fix login','delegate-1',0)")
        .bind(WS).bind(SESSION).execute(&f.pool).await.unwrap();
    f
}

/// A thread's turn is over, whoever ended it: its computer, or the server
/// because that computer was lost, replaced, put to sleep, silent, refused the
/// message or was deleted, or because a person stopped it or its files are
/// gone. The Intern hears each once, also when both ends of it are told, and
/// of a turn that runs again by itself only once it is over. Unheard, the
/// thread also keeps one of the Intern's places, and takes no other message.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn an_intern_hears_how_its_threads_turn_ended_whoever_ended_it() {
    use super::message_record::{asked, drain, lease, progress, restarted, starts};
    const WINDOW: i64 = 600_000;
    let gone = Some("runtime-process-lost");
    let mut wrong = vec![];
    for (case, command, state, code) in [
        ("reported", COMMAND, "outcome-unknown", gone),
        (
            "replaced",
            COMMAND,
            "outcome-unknown",
            Some("runtime-execution-replaced"),
        ),
        ("put to sleep", COMMAND, "outcome-unknown", gone),
        ("silent", COMMAND, "failed", Some("stalled")),
        (
            "refused",
            COMMAND,
            "failed",
            Some("command-admission-rejected"),
        ),
        (
            "delivery unknown",
            COMMAND,
            "outcome-unknown",
            Some("delivery-outcome-unknown"),
        ),
        (
            "removed",
            COMMAND,
            "cancelled",
            Some("cancelled-before-dispatch"),
        ),
        ("stopped", COMMAND, "outcome-unknown", Some("stopped")),
        ("deleted", COMMAND, "cancelled", Some("computer-deleted")),
        ("runs again", "work:2", "completed", None),
    ] {
        let f = a_thread().await;
        let mut now = f.now + 10;
        let work = Some(settings("codex", "fixture"));
        assert_eq!(submit(&f, "work", "run", work, now).await.held_reason, None);
        match case {
            "refused" | "delivery unknown" | "removed" | "stopped" => {}
            // Its computer took it and never started it.
            "runs again" => starts(&f, COMMAND, now).await,
            _ => runs(&f, COMMAND, now + 1).await,
        }
        match case {
            "reported" => {
                progress(&f, COMMAND, 9, E::OutcomeUnknown, gone, now + 2)
                    .await
                    .unwrap();
            }
            "replaced" | "runs again" => {
                restarted(&f, 2, false).await;
                lease(&f, now + 2).await;
            }
            "put to sleep" => {
                now += 3_600_000 + 600_000;
                assert!(f.control.backstop_sleep_once(now).await.unwrap());
            }
            "silent" => {
                now += WINDOW + 10;
                assert_eq!(f.control.stall_silent_turns(now, WINDOW).await.unwrap(), 1);
            }
            "refused" => refuse(&f, COMMAND, now + 2).await,
            "delivery unknown" => {
                acknowledge(&f, COMMAND, "outcome-unknown", now + 2).await;
            }
            "removed" => {
                let cancel = serde_json::from_value(json!({"verb":"cancel"})).unwrap();
                f.control
                    .message_act(WS, &access(), SESSION, "work", &cancel, now + 2)
                    .await
                    .unwrap();
            }
            "stopped" => {
                let stop = serde_json::from_value(json!({"commandId":"stop","sessionId":SESSION,"action":{"type":"submit","messageId":"work","payload":{"kind":"interrupt"}}})).unwrap();
                super::message_record::send(&f, stop, now + 2)
                    .await
                    .unwrap();
            }
            _ => {
                f.control
                    .delete_workspace(WS, &access(), Some("delete"), now + 2)
                    .await
                    .unwrap();
            }
        }
        if case == "runs again" {
            assert_eq!(reports(&f).await, [], "it goes on by itself");
            drain(&f, now + 3).await;
            super::asset_release::execute(
                &f.control,
                command,
                &[E::Starting, E::Running, E::Completed],
                now + 4,
            )
            .await;
        }
        let ended = attempt(&f, command).await;
        assert_eq!(ended["state"], state, "{case}: the turn is over");
        let expected = vec![(format!("{command}:{state}"), code.map(str::to_owned))];
        let told = reports(&f).await;
        if told != expected {
            wrong.push((case, told));
        }
        // Both ends of it are told: the computer's own report of an end the
        // server wrote comes late, or its computer is replaced after it.
        if case != "deleted" {
            let _ = progress(&f, command, 20, E::OutcomeUnknown, gone, now + 5).await;
            restarted(&f, 3, false).await;
            let _ = asked(&f, now + 6).await;
            let told = reports(&f).await;
            if told != expected {
                wrong.push((case, told));
            }
        }
        if case == "stopped" {
            // In the words of any other Stop: nothing tells the Intern to
            // send again what a person stopped.
            sweep(&f, now + 10).await;
            let told = told_on(&f, WS).await;
            assert_eq!(told.len(), 1, "{told:?}");
            assert!(
                told[0].contains("Status: cancelled (stopped)\n"),
                "{told:?}"
            );
            assert!(
                told[0].contains("The thread's turn was stopped."),
                "{told:?}"
            );
        }
        f.close().await;
    }
    assert!(wrong.is_empty(), "what the Intern was told: {wrong:?}");
}

/// Stop on a thread before its turn started, wherever the message is: its
/// Intern waits for this turn, so it hears of the Stop once, and not again
/// when the computer is there.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn an_intern_hears_of_a_stop_before_its_threads_turn_started() {
    use super::message_record::{awake, drain, queue, send, sleep, stored};
    let turn = format!("turn:{WS}");
    // The thread's computer starts; it starts and the next message waits; it
    // sleeps, with a message sent out or waiting; it works on another one.
    for (case, message, waits) in [
        ("starting", turn.as_str(), false),
        ("behind the first", "work", true),
        ("asleep, sent out", "work", false),
        ("asleep", "work", true),
        ("busy", "work", true),
    ] {
        let f = a_thread_of(!matches!(case, "starting" | "behind the first")).await;
        let mut now = f.now + 10;
        match case {
            "asleep, sent out" | "asleep" => sleep(&f, "slept", "paused").await,
            "busy" => {
                submit(&f, "before", "run", Some(settings("codex", "fixture")), now).await;
                runs(&f, "send:before", now).await;
            }
            _ => {}
        }
        now += 1;
        if waits {
            // As an Intern sends to its thread.
            send(&f, queue("work", "Go on"), now).await.unwrap();
        } else if message == "work" {
            submit(&f, "work", "run", Some(settings("codex", "fixture")), now).await;
        }
        let row = stored(&f, message).await;
        assert_eq!(row["state"] == "queued", waits, "{case}: {}", row["state"]);
        let stop = json!({"commandId":"stop","sessionId":SESSION,"action":{"type":"submit","messageId":message,"payload":{"kind":"interrupt"}}});
        let said = send(&f, serde_json::from_value(stop).unwrap(), now + 1)
            .await
            .unwrap();
        assert_eq!(said["noCurrentRun"], false, "{case}");
        let command = stored(&f, message).await["claimed_command_id"].clone();
        let expected = format!("{}:outcome-unknown", command.as_str().unwrap());
        let told: Vec<_> = reports(&f).await;
        assert_eq!(told, [(expected, Some("stopped".to_owned()))], "{case}");
        sweep(&f, now + 2).await;
        awake(&f).await;
        drain(&f, now + 3).await;
        sweep(&f, now + 60_000).await;
        let told = told_on(&f, WS).await;
        assert_eq!(told.len(), 1, "{case}: {told:?}");
        assert!(
            told[0].contains("Status: cancelled (stopped)\n"),
            "{case}: {told:?}"
        );
        let delivery = match message {
            "work" if waits => "c:work",
            // Not the Intern's own: a person sent it from an app.
            "work" => "",
            _ => "delegate-1",
        };
        assert!(
            told[0].contains(&format!("\nDelivery: {delivery}\n")),
            "{case}: {told:?}"
        );
        assert_eq!(reports(&f).await, [], "{case}: once");
        f.close().await;
    }
}

/// A thread's message whose files are gone ends before any computer has it,
/// and its Intern hears of that too.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn an_intern_hears_of_a_message_whose_files_are_gone() {
    use super::message_record::{drain, queue, send};
    let f = a_thread().await;
    let file = super::asset_release::upload(&f.control, "waited", f.now).await;
    let mut waiting = queue("waited", "Read it");
    if let w::Action::Queue { input, .. } = &mut waiting.action {
        input.attachments = vec![serde_json::from_value(file).unwrap()];
    }
    send(&f, waiting, f.now + 1).await.unwrap();
    sqlx::query("UPDATE zuse_rust_launch_assets SET state='released',release_reason='expired',released_at=1 WHERE workspace_id=$1 AND state='ready'")
        .bind(WS).execute(&f.pool).await.unwrap();
    drain(&f, f.now + 2).await;
    let told = reports(&f).await;
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].0.ends_with(":failed"), "{told:?}");
    f.close().await;
}

/// A report that ended before its Intern could hear it runs again, though its
/// turn may have acted: nobody is there to be asked about it. It waits while a
/// person has the queue paused, and gives up after the third time, without a
/// notice and without holding up what the person sends next.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_report_that_ended_unheard_runs_again() {
    use super::message_record::{drain, queue, record, says, send, starts, stored};
    use zuse_protocol::messages::held::PAUSED_BY_PERSON;
    let gone = Some("runtime-process-lost");
    let f = a_thread().await;
    let command = |id: &'static str| {
        let f = &f;
        async move {
            stored(f, id).await["claimed_command_id"]
                .as_str()
                .unwrap_or_else(|| panic!("{id} is not sealed"))
                .to_owned()
        }
    };
    let pause = |paused: bool, now: i64| {
        let mut request = queue(&format!("pause-{paused}"), "");
        request.action = w::Action::PauseQueue { paused };
        send(&f, request, now)
    };
    let mut now = f.now;
    for (id, how) in [
        ("lost-early", "starting"),
        ("lost-late", "acted"),
        ("refused", "refused"),
        ("paused", "acted"),
        ("too-often", "acted"),
    ] {
        now += 100;
        let report = crate::runtime::messages::NewMessage {
            session: SESSION.into(),
            command: format!("{id}-command"),
            id: id.into(),
            input: w::Input::text("Status: completed".into()),
            origin: crate::runtime::messages::Origin::Report,
        };
        f.control
            .accept_message(WS, &access(), report, now)
            .await
            .unwrap();
        let times = if id == "too-often" { 4 } else { 1 };
        for time in 1..=times {
            now += 10;
            drain(&f, now).await;
            let command = command(id).await;
            if id == "paused" {
                pause(true, now + 1).await.unwrap();
            }
            if how == "refused" {
                refuse(&f, &command, now + 1).await;
            } else {
                starts(&f, &command, now + 1).await;
                let mut revision = 2;
                if how == "acted" {
                    says(&f, &command, 2, E::Running, None, Some(true), now + 1)
                        .await
                        .unwrap();
                    revision = 3;
                }
                let acted = Some(how == "acted");
                says(
                    &f,
                    &command,
                    revision,
                    E::OutcomeUnknown,
                    gone,
                    acted,
                    now + 2,
                )
                .await
                .unwrap();
            }
            let left = record(&f, id).await;
            assert!(!left.notice_open && !left.can_retry, "{id} {time}");
            if time < 4 {
                assert_eq!(left.attempt, time + 1, "{id} runs again");
                assert!(!left.settled(), "{id} {time}");
            }
        }
        now += 10;
        if id == "too-often" {
            let left = record(&f, id).await;
            assert_eq!(
                (left.state, left.attempt),
                (w::MessageState::Interrupted, 4)
            );
            assert!(left.settled(), "nobody is asked about it");
            send(&f, queue("next", "And this"), now).await.unwrap();
            drain(&f, now + 1).await;
            assert_eq!(record(&f, "next").await.state, w::MessageState::Accepted);
            break;
        }
        if id == "paused" {
            drain(&f, now).await;
            let waits = record(&f, id).await;
            assert_eq!(waits.state, w::MessageState::Held);
            assert_eq!(waits.held_reason.as_deref(), Some(PAUSED_BY_PERSON));
            pause(false, now + 1).await.unwrap();
            now += 10;
        }
        drain(&f, now).await;
        super::asset_release::execute(
            &f.control,
            &command(id).await,
            &[E::Starting, E::Running, E::Completed],
            now + 1,
        )
        .await;
        let heard = record(&f, id).await;
        assert_eq!((heard.state, heard.attempt), (w::MessageState::Finished, 2));
    }
    f.close().await;
}

/// MSG-30 for an Intern: computers up to 0.29.4 end a thread's message as
/// stopped when another one joins its turn, and the turn goes on. The Intern
/// must not read that as a stop and hand the work out again. It hears once how
/// the turn ends, for the message it sent, and before that when the thread
/// asks something. The computer names the joining message only in its next
/// report, so a report due in between waits for it. A turn that a person
/// stopped, or that stopped with nobody joining, is told as stopped at once.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_turn_another_message_joined_on_an_older_computer_is_told_when_it_ends() {
    use super::message_record::{drain, in_turn, progress, queue, restarted, send, stored};
    let status = |report: &String| {
        let line = report.lines().find(|line| line.starts_with("Status: "));
        line.unwrap_or_default().to_owned()
    };
    for case in ["late", "early", "asks", "lost", "stopped", "alone"] {
        let f = a_thread().await;
        restarted(&f, 2, false).await;
        let mut now = f.now + 10;
        send(&f, queue("work", "Fix the login"), now).await.unwrap();
        drain(&f, now).await;
        runs(&f, "work:1", now).await;
        let mut joins = String::new();
        if case != "alone" {
            submit(&f, "more", "join-turn", None, now + 1).await;
            joins = stored(&f, "more").await["claimed_command_id"]
                .as_str()
                .unwrap()
                .to_owned();
            super::asset_release::execute(&f.control, &joins, &[E::Starting], now + 1).await;
        }
        if case == "stopped" {
            let mut stop = queue("stop", "");
            stop.action = serde_json::from_value(json!({
                "type": "submit", "messageId": "m:stop", "payload": {"kind": "interrupt"},
                "basedOn": {"turnId": "turn-of-work:1"},
            }))
            .unwrap();
            send(&f, stop, now + 2).await.unwrap();
        }
        now += 3;
        in_turn(&f, "work:1", 4, E::Cancelled, "turn-of-work:1", now).await;
        if matches!(case, "stopped" | "alone") {
            sweep(&f, now).await;
            let told = told(&f).await;
            assert_eq!(told.len(), 1, "{case}");
            assert_eq!(status(&told[0]), "Status: cancelled (turn-interrupted)");
            assert_eq!(reports(&f).await, [], "{case}");
            f.close().await;
            continue;
        }
        if case != "early" {
            sweep(&f, now).await;
            assert_eq!(told(&f).await, Vec::<String>::new(), "{case}: not said yet");
        }
        in_turn(&f, &joins, 2, E::Running, "reply-2", now + 1).await;
        now += 60_000;
        sweep(&f, now).await;
        assert_eq!(told(&f).await, Vec::<String>::new(), "{case}: it goes on");
        let mut expected = vec![];
        let mut revision = 3;
        if case == "asks" {
            in_turn(&f, &joins, 3, E::WaitingInput, "reply-2", now).await;
            for later in [60_000, 120_000] {
                sweep(&f, now + later).await;
            }
            now += 120_000;
            expected.push("Status: waiting-input");
            revision = 4;
        }
        if case == "lost" {
            let gone = Some("runtime-process-lost");
            progress(&f, &joins, revision, E::OutcomeUnknown, gone, now)
                .await
                .unwrap();
            expected.push("Status: outcome-unknown (runtime-process-lost)");
        } else {
            in_turn(&f, &joins, revision, E::Completed, "reply-2", now).await;
            stores_reply_of(&f, WS, "reply-2", "complete").await;
            expected.push("Status: completed");
        }
        for later in [60_000, 120_000] {
            sweep(&f, now + later).await;
        }
        let told = told(&f).await;
        assert_eq!(told.iter().map(status).collect::<Vec<_>>(), expected);
        let last = told.last().unwrap();
        assert!(last.contains(&format!("\nTurn: {joins}\n")), "{last}");
        assert!(!last.contains("\nDelivery: \n"), "the Intern's own: {last}");
        assert_eq!(
            last.contains("\nReply: reply-2\n"),
            case != "lost",
            "{last}"
        );
        assert_eq!(reports(&f).await, [], "{case}: told once");
        f.close().await;
    }
}

const INTERN: &str = "intern-computer";
/// The thread's Intern has a computer of its own, which the thread's end does
/// not touch.
async fn its_intern_elsewhere(f: &Fixture) {
    for (table, own) in [
        (
            "api_cloud_workspaces",
            json!({"workspace_id":INTERN,"chat_id":"chat-intern","idempotency_key":"key:intern","branch":"task/intern","provider_sandbox_id":"intern-machine"}),
        ),
        (
            "zuse_rust_task_command_policies",
            json!({"workspace_id":INTERN}),
        ),
        (
            "zuse_rust_task_command_sessions",
            json!({"workspace_id":INTERN}),
        ),
    ] {
        sqlx::query(&format!("INSERT INTO {table} SELECT (jsonb_populate_record(NULL::{table},to_jsonb(t)||$2)).* FROM {table} t WHERE t.workspace_id=$1"))
            .bind(WS).bind(own).execute(&f.pool).await.unwrap();
    }
    sqlx::query("INSERT INTO zuse_rust_control_owners SELECT (jsonb_populate_record(NULL::zuse_rust_control_owners,to_jsonb(o)||jsonb_build_object('resource_id',$2::text))).* FROM zuse_rust_control_owners o WHERE resource_kind='workspace' AND resource_id=$1")
        .bind(WS).bind(INTERN).execute(&f.pool).await.unwrap();
    // What is sealed names its computer.
    for (table, column, session, kind, key) in [
        (
            "zuse_rust_task_command_policies",
            "ciphertext",
            "",
            "policy",
            "1",
        ),
        (
            "zuse_rust_task_command_sessions",
            "metadata_ciphertext",
            SESSION,
            "session",
            "metadata",
        ),
    ] {
        let context =
            |id| crate::runtime::task_commands::context(&access().owner_id, id, session, kind, key);
        let sealed: String = sqlx::query_scalar(&format!(
            "SELECT {column} FROM {table} WHERE workspace_id=$1"
        ))
        .bind(INTERN)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        let master = &f.control.master;
        let open = master.open_api(&context(WS), &sealed).unwrap();
        let sealed = master
            .seal_api(&context(INTERN), std::str::from_utf8(&open).unwrap())
            .unwrap();
        sqlx::query(&format!(
            "UPDATE {table} SET {column}=$2 WHERE workspace_id=$1"
        ))
        .bind(INTERN)
        .bind(sealed)
        .execute(&f.pool)
        .await
        .unwrap();
    }
    sqlx::query("UPDATE zuse_rust_zapper_threads SET parent_workspace=$1")
        .bind(INTERN)
        .execute(&f.pool)
        .await
        .unwrap();
}

/// An Intern hears of every message it sent its thread once that is over,
/// whatever became of it, and by the message's own name: it counts on that,
/// and the thread keeps one of its places until then. A person removed the
/// message before the thread began it, sent it on into the running turn, or
/// archived or deleted the thread; `work` runs meanwhile. What the Intern's
/// own Stop ended is not told (`message_order.rs`).
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn an_intern_hears_once_of_each_message_it_sent_whatever_became_of_it() {
    use super::message_order::{act, from};
    use super::message_record::{awake, drain, in_turn, progress, sleep, stored};
    use crate::runtime::messages::Origin;
    use zuse_protocol::cloud_lifecycle::Action;
    const REPLY: &str = "turn-of-work:1";
    let mut wrong = vec![];
    for (case, expected) in [
        (
            "removed",
            vec![("c:next", "cancelled (removed-before-sent)")],
        ),
        (
            "sent now",
            vec![("c:next", "completed"), ("c:work", "completed")],
        ),
        (
            "sent now, taken at the end",
            vec![("c:next", "completed"), ("c:work", "completed")],
        ),
        (
            "sent now, refused",
            vec![("c:next", "failed (command-admission-rejected)")],
        ),
        (
            "deleted",
            vec![
                ("c:next", "cancelled (computer-deleted)"),
                ("c:work", "cancelled (computer-deleted)"),
            ],
        ),
        (
            "archived",
            vec![("c:next", "cancelled (archived-before-sent)")],
        ),
        (
            "archived asleep",
            vec![("c:next", "cancelled (archived-before-sent)")],
        ),
        // Its computer stored nothing yet: it is deleted, the chat stays.
        (
            "archived, retired",
            vec![
                ("c:next", "cancelled (archived-before-sent)"),
                ("c:work", "outcome-unknown (runtime-process-lost)"),
            ],
        ),
    ] {
        let f = a_thread().await;
        its_intern_elsewhere(&f).await;
        let mut now = f.now + 10;
        from(&f, Origin::OwnThread, "work", now).await;
        drain(&f, now).await;
        runs(&f, "work:1", now).await;
        now += 1;
        from(&f, Origin::OwnThread, "next", now).await;
        // Whatever ends it, only the Intern's own is told.
        submit(
            &f,
            "typed",
            "queue",
            Some(settings("codex", "fixture")),
            now,
        )
        .await;
        drain(&f, now).await;
        for message in ["next", "typed"] {
            assert_eq!(stored(&f, message).await["state"], "queued", "{case}");
        }
        now += 1;
        match case {
            "removed" => {
                for _ in 0..2 {
                    act(&f, "next", "cancel", now).await;
                }
                act(&f, "typed", "cancel", now).await;
            }
            "deleted" => {
                f.control
                    .delete_workspace(WS, &access(), Some("delete"), now)
                    .await
                    .unwrap();
            }
            "archived" | "archived asleep" | "archived, retired" => {
                match case {
                    "archived, retired" => {
                        sqlx::query("UPDATE api_cloud_workspaces SET request_config=request_config-'rustStorageEnrollment'-'sessionHeadVersion' WHERE workspace_id=$1")
                            .bind(WS).execute(&f.pool).await.unwrap();
                    }
                    _ => sleep(&f, "slept", "paused").await,
                }
                if case == "archived" {
                    awake(&f).await;
                }
                f.control
                    .lifecycle_action(WS, &access(), Action::Archive, Some("archive"), now)
                    .await
                    .unwrap();
                assert_eq!(stored(&f, "typed").await["state"], "queued", "{case}");
            }
            _ => {
                act(&f, "next", "send-now", now).await;
                let joins = stored(&f, "next").await["claimed_command_id"].clone();
                let joins = joins.as_str().expect("it joins the turn");
                if case == "sent now, refused" {
                    refuse(&f, joins, now).await;
                } else {
                    super::asset_release::execute(&f.control, joins, &[E::Starting], now).await;
                    if case == "sent now" {
                        // The turn asks something: one question, told once.
                        in_turn(&f, joins, 2, E::Running, REPLY, now).await;
                        in_turn(&f, "work:1", 4, E::WaitingInput, REPLY, now).await;
                        in_turn(&f, joins, 3, E::WaitingInput, REPLY, now).await;
                        let asks = vec![("work:1:waiting-input".to_owned(), None)];
                        assert_eq!(reports(&f).await, asks);
                        sqlx::query("DELETE FROM zuse_rust_zapper_thread_reports")
                            .execute(&f.pool)
                            .await
                            .unwrap();
                        now += 1;
                        in_turn(&f, "work:1", 5, E::Completed, REPLY, now).await;
                        in_turn(&f, joins, 4, E::Completed, REPLY, now).await;
                    } else {
                        in_turn(&f, "work:1", 4, E::Completed, REPLY, now).await;
                        progress(&f, joins, 2, E::Completed, None, now + 1)
                            .await
                            .unwrap();
                    }
                    stores_reply_of(&f, WS, REPLY, "complete").await;
                }
            }
        }
        for later in [10, 60_000, 3_600_000] {
            sweep(&f, now + later).await;
        }
        let told = told_on(&f, INTERN).await;
        let line = |report: &str, name: &str| {
            let line = report.lines().find_map(|line| line.strip_prefix(name));
            line.unwrap_or_default().to_owned()
        };
        let mut heard: Vec<_> = told
            .iter()
            .map(|report| (line(report, "Delivery: "), line(report, "Status: ")))
            .collect();
        heard.sort();
        let expected: Vec<_> = expected
            .iter()
            .map(|(delivery, status)| (delivery.to_string(), status.to_string()))
            .collect();
        // A finished turn names its reply, a deleted thread never one: it
        // can't be read any more.
        let replies = told.iter().all(|report| {
            let reply = line(report, "Reply: ");
            match line(report, "Status: ").as_str() {
                "completed" => reply == REPLY,
                "cancelled (computer-deleted)" => reply.is_empty(),
                _ => true,
            }
        });
        if heard != expected || !replies || reports(&f).await != [] {
            wrong.push((case, told));
        }
        f.close().await;
    }
    assert!(wrong.is_empty(), "what the Intern was told: {wrong:#?}");
}

/// The report that waits always ends, once: when the message that might join
/// ends without starting, whichever way; at the last of several that joined;
/// and when the thread is archived meanwhile. While it waits, other reports
/// go out, and a pass comes to an end (`sweep`).
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_report_that_waits_for_a_joined_turn_always_ends_once() {
    use super::message_record::{in_turn, progress, restarted, stored};
    let gone = Some("runtime-process-lost");
    let cut = "Status: cancelled (turn-interrupted)";
    for (case, expected) in [
        ("lost", cut),
        ("asleep", cut),
        ("deleted", cut),
        ("deleted after weeks", cut),
        ("refused", cut),
        ("cancelled", cut),
        ("twice", "Status: completed"),
        ("at once", "Status: completed"),
        ("archived", "Status: outcome-unknown (runtime-process-lost)"),
    ] {
        let f = a_thread().await;
        restarted(&f, 2, false).await;
        its_intern_elsewhere(&f).await;
        let mut now = f.now + 10;
        let work = Some(settings("codex", "fixture"));
        submit(&f, "work", "run", work, now).await;
        runs(&f, COMMAND, now).await;
        let join = async |id: &str, now: i64| {
            submit(&f, id, "join-turn", None, now).await;
            stored(&f, id).await["claimed_command_id"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let joins = join("more", now + 1).await;
        let given = super::message_record::lease(&f, now + 1).await;
        assert_eq!(given.len(), 1, "{case}");
        let answer = |state: &str| {
            serde_json::from_value(json!({
                "commandId": joins, "leaseToken": given[0].lease_token,
                "fingerprint": given[0].command.fingerprint, "state": state
            }))
            .unwrap()
        };
        if case != "refused" {
            f.control
                .command_ack(WS, "runtime-fixture", &answer("applied"), now + 1)
                .await
                .unwrap();
            progress(&f, &joins, 1, E::Starting, None, now + 1)
                .await
                .unwrap();
        }
        now += 3;
        in_turn(&f, COMMAND, 4, E::Cancelled, TURN, now).await;
        // Another report, due after the one that waits.
        sqlx::query("INSERT INTO zuse_rust_zapper_thread_reports(child_workspace,command_id,state,error_code,created_at,due_at) VALUES($1,'other:failed','failed','runtime_lost',$2,$2)")
            .bind(WS).bind(now).execute(&f.pool).await.unwrap();
        sweep(&f, now).await;
        let others = told_on(&f, INTERN).await;
        assert_eq!(others.len(), 1, "{case}: only the other one: {others:?}");
        assert!(others[0].contains("\nTurn: other\n"), "{case}");

        match case {
            "lost" => {
                progress(&f, &joins, 2, E::OutcomeUnknown, gone, now)
                    .await
                    .unwrap();
            }
            "asleep" => {
                now += 3_600_000 + 600_000;
                assert!(f.control.backstop_sleep_once(now).await.unwrap());
            }
            "deleted" | "deleted after weeks" => {
                // The computer sleeps on: hardly anything is looked at.
                let weeks = if case == "deleted" {
                    0
                } else {
                    21 * 86_400_000
                };
                let (until, mut looks) = (now + weeks, 0);
                while now < until {
                    sweep(&f, now).await;
                    looks += 1;
                    now = sqlx::query_scalar(
                        "SELECT min(due_at) FROM zuse_rust_zapper_thread_reports",
                    )
                    .fetch_one(&f.pool)
                    .await
                    .unwrap();
                }
                assert!(looks < 650, "{looks} looks in three weeks");
                let mut tx = f.pool.begin().await.unwrap();
                let (ended, _) =
                    crate::runtime::messages::transitions::deleted_tx(&mut tx, WS, now)
                        .await
                        .unwrap();
                f.control
                    .queue_intern_reports_tx(&mut tx, WS, &ended, now)
                    .await
                    .unwrap();
                tx.commit().await.unwrap();
            }
            "refused" => f
                .control
                .command_ack(WS, "runtime-fixture", &answer("rejected"), now)
                .await
                .map(|_| ())
                .unwrap(),
            "cancelled" => {
                progress(&f, &joins, 2, E::Cancelled, None, now)
                    .await
                    .unwrap();
            }
            "twice" | "at once" => {
                // The second one joins the turn too, in the same moment the
                // first one ends or later.
                let later = if case == "twice" { 5 } else { 0 };
                in_turn(&f, &joins, 2, E::Running, "reply-2", now).await;
                let last = join("last", now).await;
                super::asset_release::execute(&f.control, &last, &[E::Starting], now).await;
                in_turn(&f, &joins, 3, E::Cancelled, "reply-2", now + later).await;
                sweep(&f, now + 20_000).await;
                in_turn(&f, &last, 2, E::Running, "reply-3", now + later).await;
                sweep(&f, now + 40_000).await;
                assert_eq!(told_on(&f, INTERN).await.len(), 1, "{case}: it goes on");
                stores_reply_of(&f, WS, "reply-3", "complete").await;
                in_turn(&f, &last, 3, E::Completed, "reply-3", now + 40_000).await;
                now += 40_000;
            }
            _ => {
                in_turn(&f, &joins, 2, E::Running, "reply-2", now).await;
                sqlx::query("UPDATE api_cloud_workspaces SET desired_state='archived' WHERE workspace_id=$1")
                    .bind(WS).execute(&f.pool).await.unwrap();
                sweep(&f, now + 20_000).await;
                assert_eq!(told_on(&f, INTERN).await.len(), 1, "{case}: it goes on");
                now += 20_000;
                progress(&f, &joins, 3, E::OutcomeUnknown, gone, now)
                    .await
                    .unwrap();
            }
        }
        // At once, not when it would have been looked at next.
        for later in [0, 20_000, 3_600_000] {
            sweep(&f, now + later).await;
            let told = told_on(&f, INTERN).await;
            assert_eq!(told.len(), 2, "{case}: {later}: {told:?}");
        }
        let told = told_on(&f, INTERN).await;
        let report = told.iter().find(|told| !told.contains("\nTurn: other\n"));
        let report = report.unwrap();
        assert!(
            report.contains(&format!("\n{expected}\n")),
            "{case}: {report}"
        );
        assert_eq!(
            report.contains("archived before its turn ended"),
            case == "archived",
            "{report}"
        );
        assert_eq!(reports(&f).await, [], "{case}: nothing waits");
        f.close().await;
    }
}
