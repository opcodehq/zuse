//! The timeline a message leaves behind (`zuse_rust_message_events`): one
//! row for each change of its state, findable by the reference on a
//! person's screen. Real PG under the restricted role.
use super::asset_release::{DISK, Fixture, SESSION, WS, access, execute};
use super::message_record::{drain, idle, progress};
use super::*;
use crate::runtime::messages::refusal;
use zuse_message_trace::{
    ref_of,
    store::{self, By, Stored},
};
use zuse_protocol::cloud_task_commands::ExecutionState as E;
use zuse_protocol::messages::{MessageState as S, Receipt, RefusalReason, Submit, held};

fn message(id: &str, intent: &str) -> Submit {
    serde_json::from_value(json!({"messageId":id,"content":{"text":"Run"},"intent":intent,
        "settings":{"harness":"codex","model":"fixture","reasoning":null,"modelOptions":{},"sandbox":"workspace-write"}}))
    .unwrap()
}
async fn submit(f: &Fixture, submit: Submit, now: i64) -> Result<Receipt, ApiError> {
    f.control
        .message_submit(WS, &access(), SESSION, submit, now)
        .await
}
async fn timeline(f: &Fixture, message: &str) -> Vec<Stored> {
    store::timeline(
        &f.application,
        By::Message {
            workspace: WS,
            message,
        },
        100,
    )
    .await
    .unwrap()
}
fn events(rows: &[Stored]) -> Vec<(&str, Option<&str>)> {
    rows.iter()
        .map(|row| (row.event.as_str(), row.code.as_deref()))
        .collect()
}

/// A message sent through the route leaves a row for each step of its life,
/// under its id, its reference, its attempt and its command. One that waits
/// says for what, and that the wait ended.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_message_leaves_a_row_for_each_step_of_its_life() {
    let f = idle().await;
    let receipt = submit(&f, message("m1", "run"), f.now).await.unwrap();
    assert_eq!(receipt.reference, Some(ref_of("m1")));
    assert_eq!(events(&timeline(&f, "m1").await), [("accepted", None)]);
    execute(&f.control, "send:m1", &[E::Starting, E::Running], f.now + 1).await;
    // Behind a running turn, and behind the one that waits for it.
    let second = submit(&f, message("m2", "queue"), f.now + 2).await.unwrap();
    assert_eq!(
        (second.state, second.held_reason.as_deref()),
        (S::Held, Some(held::TURN_RUNNING))
    );
    let third = submit(&f, message("m3", "queue"), f.now + 3).await.unwrap();
    assert_eq!(third.held_reason.as_deref(), Some(held::EARLIER_MESSAGE));
    assert_eq!(
        events(&timeline(&f, "m2").await),
        [("accepted", None), ("held", Some(held::TURN_RUNNING))]
    );
    assert_eq!(
        events(&timeline(&f, "m3").await),
        [("accepted", None), ("held", Some(held::EARLIER_MESSAGE))]
    );
    progress(&f, "send:m1", 3, E::Completed, None, f.now + 4)
        .await
        .unwrap();
    let first = timeline(&f, "m1").await;
    assert_eq!(
        events(&first),
        [
            ("accepted", None),
            ("delivered", None),
            ("claimed", None),
            ("started", None),
            ("finished", None),
        ]
    );
    for row in &first {
        assert_eq!(row.reference, ref_of("m1"), "{}", row.event);
        assert_eq!(row.session_id, SESSION, "{}", row.event);
        assert_eq!(row.attempt, Some(1), "{}", row.event);
        assert_eq!(row.command_id.as_deref(), Some("send:m1"), "{}", row.event);
    }
    assert_eq!(
        first
            .iter()
            .map(|row| row.source.as_str())
            .collect::<Vec<_>>(),
        ["server", "server", "runtime", "runtime", "runtime"]
    );
    assert_eq!(first[4].duration_ms, Some(3), "from its start to its end");
    // The turn is over: the next one is sent.
    drain(&f, f.now + 5).await;
    let second = timeline(&f, "m2").await;
    assert_eq!(
        events(&second)[..3],
        [
            ("accepted", None),
            ("held", Some(held::TURN_RUNNING)),
            ("released", None),
        ]
    );
    assert!(second[2].command_id.is_some(), "sealed as a command");
    // Found by what a person reads off the screen, typed carelessly.
    let typed = format!(" {} ", ref_of("m1").to_lowercase());
    let found = store::timeline(&f.application, By::Reference(&typed), 100)
        .await
        .unwrap();
    assert_eq!(found, first);
    f.close().await;
}

/// 2026-12-24: a chat deleted a second after its message was sent told the
/// operator again and again that the message had not started. Deleting a
/// computer ends its messages (MSG-32): each one's timeline says so, and none
/// looks stuck from then on.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn deleting_a_computer_ends_its_messages() {
    let f = idle().await;
    submit(&f, message("over", "run"), f.now).await.unwrap();
    let states = [E::Starting, E::Running, E::Completed];
    execute(&f.control, "send:over", &states, f.now + 1).await;
    submit(&f, message("taken", "run"), f.now + 2)
        .await
        .unwrap();
    execute(&f.control, "send:taken", &[E::Starting], f.now + 3).await;
    submit(&f, message("waits", "queue"), f.now + 4)
        .await
        .unwrap();
    for at in [5, 6] {
        f.control
            .delete_workspace(WS, &access(), Some("delete"), f.now + at)
            .await
            .unwrap();
    }
    for id in ["taken", "waits"] {
        let rows = timeline(&f, id).await;
        let ended: Vec<_> = events(&rows)
            .into_iter()
            .filter(|(event, _)| *event == "cancelled")
            .collect();
        assert_eq!(ended, [("cancelled", Some("computer-deleted"))], "{id}");
        assert_eq!(rows.last().unwrap().event, "cancelled", "{id}");
    }
    let over = timeline(&f, "over").await;
    assert!(!events(&over).iter().any(|(event, _)| *event == "cancelled"));
    let open: i64 = sqlx::query_scalar("SELECT (SELECT count(*) FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND state IN ('queued','starting','running','waiting-input'))+(SELECT count(*) FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND state='queued')")
        .bind(WS).fetch_one(&f.application).await.unwrap();
    assert_eq!(open, 0);
    let limits = store::Limits::default();
    let stuck = store::stuck(&f.application, f.now + 3_600_000, &limits, 100);
    assert_eq!(stuck.await.unwrap(), []);
    f.close().await;
}

/// The chat list says which computer has a turn going and when something last
/// happened there, from the messages alone, and apps are told to read it again
/// each time that changes, not for a turn's progress.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn the_chat_list_says_which_chat_works_and_when_it_last_did() {
    let f = idle().await;
    let store = crate::store::Store::from_pool(f.application.clone());
    let row = async || {
        let list = store
            .workspaces(&access(), None, true, crate::store::computers::Which::Open)
            .await
            .unwrap();
        let row = list.into_iter().find(|row| row["workspaceId"] == WS);
        let row = row.expect("the computer is listed");
        (row["turn"].clone(), row["lastMessageAt"].clone())
    };
    // The list events since the last look.
    let changes = async || -> i64 {
        sqlx::query_scalar("WITH seen AS (DELETE FROM zuse_rust_account_event_outbox RETURNING kind) SELECT count(*) FROM seen WHERE kind='workspace'")
            .fetch_one(&f.pool).await.unwrap()
    };
    changes().await;
    let now = f.now + 1_000;
    submit(&f, message("m1", "run"), now).await.unwrap();
    assert_eq!(row().await, (Value::Null, json!(now)), "sent, not running");
    assert_eq!(changes().await, 1);
    execute(&f.control, "send:m1", &[E::Starting, E::Running], now + 1).await;
    assert_eq!(row().await, (json!("running"), json!(now)));
    assert_eq!(changes().await, 1, "one for the start");
    // The turn goes on: nothing the list shows.
    progress(&f, "send:m1", 3, E::Running, None, now + 2)
        .await
        .unwrap();
    assert_eq!(changes().await, 0);
    progress(&f, "send:m1", 4, E::WaitingInput, None, now + 3)
        .await
        .unwrap();
    assert_eq!(row().await, (json!("waiting-input"), json!(now)));
    assert_eq!(changes().await, 1);
    // Another conversation of the computer runs while this one waits.
    sqlx::query("INSERT INTO zuse_rust_task_command_sessions SELECT (jsonb_populate_record(s,'{\"session_id\":\"other\"}')).* FROM zuse_rust_task_command_sessions s WHERE workspace_id=$1 AND session_id=$2")
        .bind(WS).bind(SESSION).execute(&f.pool).await.unwrap();
    sqlx::query("INSERT INTO zuse_rust_task_command_execution(workspace_id,command_id,session_id,message_id,fingerprint,state,presentation_ciphertext,created_at,updated_at) VALUES($1,'other','other','other','x','running','x',$2,$2)")
        .bind(WS).bind(now).execute(&f.pool).await.unwrap();
    assert_eq!(row().await.0, "running");
    // The computer is lost with both: nothing runs on it.
    changes().await;
    let mut tx = f.application.begin().await.unwrap();
    use crate::runtime::messages::transitions::{Lost, lost_tx};
    lost_tx(&mut tx, WS, Lost::ProcessGone, now + 4)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(row().await, (Value::Null, json!(now + 4)));
    assert_eq!(changes().await, 1, "one for the transaction");
    f.close().await;
}

/// The chat list says how the last turn that ended did, in the words of the
/// message's record. A turn that runs again by itself has not ended.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn the_chat_list_says_how_the_last_turn_ended() {
    let f = idle().await;
    let store = crate::store::Store::from_pool(f.application.clone());
    let last = async || {
        let list = store
            .workspaces(&access(), None, true, crate::store::computers::Which::Open)
            .await
            .unwrap();
        let row = list.into_iter().find(|row| row["workspaceId"] == WS);
        row.expect("the computer is listed")["lastTurn"].clone()
    };
    let runs = async |id: &str, states: &[E], now: i64| {
        submit(&f, message(id, "run"), now).await.unwrap();
        execute(&f.control, &format!("send:{id}"), states, now).await;
    };
    use crate::runtime::messages::transitions::{Lost, lost_tx};
    let lost = async |now: i64| {
        let mut tx = f.application.begin().await.unwrap();
        lost_tx(&mut tx, WS, Lost::ProcessGone, now).await.unwrap();
        tx.commit().await.unwrap();
    };
    assert_eq!(last().await, json!({"state":"finished"}), "the first one");
    let mut now = f.now + 1_000;
    runs("m1", &[E::Starting, E::Running], now).await;
    assert_eq!(last().await, json!({"state":"finished"}), "it still runs");
    let limit = Some("model_capacity");
    progress(&f, "send:m1", 3, E::Failed, limit, now + 1)
        .await
        .unwrap();
    let failed = json!({"state":"failed","outcomeCode":"model_capacity"});
    assert_eq!(last().await, failed);
    now += 1_000;
    runs("m2", &[E::Starting, E::Running], now).await;
    lost(now + 1).await;
    let interrupted = json!({"state":"interrupted","outcomeCode":"runtime_lost"});
    assert_eq!(last().await, interrupted);
    now += 1_000;
    runs("m3", &[E::Starting, E::Running], now).await;
    progress(&f, "send:m3", 3, E::Cancelled, None, now + 1)
        .await
        .unwrap();
    assert_eq!(last().await, json!({"state":"cancelled"}));
    // The record of each says the same.
    let query = zuse_protocol::messages::ReadQuery::default();
    let reader = access();
    let read = f.control.message_records(WS, &reader, SESSION, &query);
    let mut told = vec![];
    for record in read.await.unwrap().records {
        if ["m1", "m2", "m3"].contains(&record.message_id.as_str()) {
            let mut turn = json!({"state":record.state});
            if let Some(code) = record.outcome_code {
                turn["outcomeCode"] = json!(code);
            }
            told.push(turn);
        }
    }
    assert_eq!(told, [failed, interrupted, json!({"state":"cancelled"})]);
    f.close().await;
}

/// A chat list of an account with many long chats: every part of the
/// statement reads its index from one end and stops, so no chat's history
/// is read or sorted.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_chat_list_reads_no_chats_history() {
    use crate::runtime::messages::read::TURNS;
    const CHATS: i64 = 150;
    const LONG: i64 = 1_000;
    let f = idle().await;
    let mut tx = f.pool.begin().await.unwrap();
    for sql in [
        // Only these two tables matter: no computers, conversations or events.
        "SET LOCAL session_replication_role=replica".into(),
        format!(
            "INSERT INTO zuse_rust_task_command_execution(workspace_id,command_id,session_id,message_id,fingerprint,state,presentation_ciphertext,created_at,updated_at,finished_at) SELECT 'chat-'||c,'c'||n,'s','m'||n,'x',CASE n%9 WHEN 0 THEN 'failed' ELSE 'completed' END,'x',n,n,n FROM generate_series(1,{CHATS}) c,generate_series(1,{LONG}) n"
        ),
        format!(
            "INSERT INTO zuse_rust_task_command_queue(workspace_id,session_id,queue_id,message_id,actor_id,revision,position,state,hold_for_turn_end,ciphertext,claimed_command_id,created_at,updated_at) SELECT 'chat-'||c,'s','q'||n,'m'||n,'a',1,n,'claimed',false,'x','c'||n,n,n FROM generate_series(1,{CHATS}) c,generate_series(1,{LONG}) n"
        ),
        "ANALYZE zuse_rust_task_command_execution".into(),
        "ANALYZE zuse_rust_task_command_queue".into(),
    ] {
        sqlx::query(&sql).execute(&mut *tx).await.unwrap();
    }
    tx.commit().await.unwrap();
    let ids: Vec<String> = (1..=CHATS).map(|chat| format!("chat-{chat}")).collect();
    let plan: Vec<String> =
        sqlx::query_scalar(&format!("EXPLAIN (ANALYZE,BUFFERS,TIMING OFF) {TURNS}"))
            .bind(&ids)
            .fetch_all(&f.application)
            .await
            .unwrap();
    let text = plan.join("\n");
    println!("{text}");
    assert!(
        !text.contains("Sort") && !text.contains("Seq Scan"),
        "{text}"
    );
    assert!(
        text.contains("zuse_rust_task_command_execution_ended"),
        "{text}"
    );
    // A few rows for each chat, not its thousand.
    let read: f64 = plan
        .iter()
        .filter(|line| line.contains("Scan"))
        .filter_map(|line| {
            let actual = line.split("(actual rows=").nth(1)?;
            let (rows, loops) = actual.split_once(" loops=")?;
            let loops = loops.trim_end_matches(')');
            Some(rows.parse::<f64>().ok()? * loops.parse::<f64>().ok()?)
        })
        .sum();
    assert!(read <= (CHATS * 6) as f64, "{read} rows: {text}");
    f.close().await;
}

/// A refused message has no record, but it has a row: its refusal carries
/// the reference that finds it, and the row says why.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_refusal_carries_the_reference_of_its_row() {
    let f = idle().await;
    let mut other = message("m1", "run");
    other.settings.as_mut().unwrap().model = "another".into();
    let error = submit(&f, other, f.now).await.unwrap_err();
    let body = refusal::refusal_of(&error, Some("m1")).expect("a refusal");
    assert_eq!(body.reason, RefusalReason::ModelNotOffered);
    assert_eq!(body.reference, Some(ref_of("m1")));
    let rows = timeline(&f, "m1").await;
    assert_eq!(events(&rows), [("refused", Some("model-not-offered"))]);
    assert_eq!(Some(&rows[0].reference), body.reference.as_ref());
    assert_eq!(rows[0].detail["cause"], error.code);
    f.close().await;
}

/// A turn the computer started itself is accepted like any message: its
/// timeline begins with that, once, however often the computer tells.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_turn_the_computer_started_itself_is_on_the_timeline_as_accepted() {
    let f = idle().await;
    let message = "automation-message:timeline";
    let turn: crate::runtime::messages::SelfStarted = serde_json::from_value(json!({
        "commandId":"automation-command:timeline","sessionId":"automation-chat","messageId":message,
        "automationId":"automation-1","text":"Sweep the inbox","fingerprint":"self-started",
        "storageIncarnationId":DISK}))
    .unwrap();
    for at in [1, 2] {
        f.control
            .self_started_turn(WS, "runtime-fixture", &turn, f.now + at)
            .await
            .unwrap();
    }
    let rows = timeline(&f, message).await;
    assert_eq!(events(&rows), [("accepted", None)]);
    f.close().await;
}
