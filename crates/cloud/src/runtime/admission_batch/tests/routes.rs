//! The three message routes against the published contract
//! (`crates/protocol/src/messages.rs` and its fixtures), and the route
//! released apps still use. Real PG under the restricted role.
use super::asset_release::{DISK, Fixture, SESSION, WS, access, execute, upload};
use super::message_record::{
    attempt, count, drain, history, idle, lease, progress, queue_events, send, stored,
};
use super::*;
use crate::runtime::messages::{reference, refusal};
use zuse_protocol::cloud_task_commands::{self as w, ExecutionState as E};
use zuse_protocol::messages::{
    Act, Answer, MAX_READ, MessageRecord, MessageState as S, RECENT_FINISHED, ReadQuery, Receipt,
    Records, RefusalReason, Submit, answer_of,
};

pub(super) fn contract(name: &str) -> Value {
    let path = format!(
        "{}/../protocol/fixtures/messages/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}
/// The contract's settings name a model this computer does not have.
fn on_this_computer(mut body: Value) -> Value {
    fn walk(value: &mut Value) {
        match value {
            Value::Object(fields) => {
                if fields.contains_key("harness") && fields.contains_key("model") {
                    fields.insert("model".into(), json!("fixture"));
                    fields.insert("reasoning".into(), Value::Null);
                    fields.remove("plan");
                }
                fields.values_mut().for_each(walk);
            }
            Value::Array(items) => items.iter_mut().for_each(walk),
            _ => {}
        }
    }
    walk(&mut body);
    body
}
fn message(id: &str, text: &str, intent: &str) -> Submit {
    serde_json::from_value(json!({"messageId":id,"content":{"text":text},"intent":intent,
        "settings":{"harness":"codex","model":"fixture","reasoning":null,"modelOptions":{},"sandbox":"workspace-write"}}))
    .unwrap()
}
async fn submit(f: &Fixture, submit: Submit, now: i64) -> Result<Receipt, ApiError> {
    f.control
        .message_submit(WS, &access(), SESSION, submit, now)
        .await
}
async fn act(f: &Fixture, id: &str, act: Value, now: i64) -> Result<Receipt, ApiError> {
    let act: Act = serde_json::from_value(act).unwrap();
    f.control
        .message_act(WS, &access(), SESSION, id, &act, now)
        .await
}
async fn read(f: &Fixture, query: Value) -> Records {
    let query: ReadQuery = serde_json::from_value(query).unwrap();
    f.control
        .message_records(WS, &access(), SESSION, &query)
        .await
        .unwrap()
}
fn ids(records: &Records) -> Vec<&str> {
    records
        .records
        .iter()
        .map(|record| record.message_id.as_str())
        .collect()
}
/// How a sender reads the route's reply to this outcome.
async fn answer(outcome: Result<Receipt, ApiError>, about: &str) -> Answer {
    use axum::response::IntoResponse;
    let response = match outcome {
        Ok(receipt) => axum::Json(receipt).into_response(),
        Err(error) => refusal::reply(error, Some(about)),
    };
    let status = response.status().as_u16();
    let body = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    answer_of(status, &body)
}
/// The record's revision as a person looking at it now sees it.
async fn seen(f: &Fixture, id: &str) -> i64 {
    stored(f, id).await["record_revision"].as_i64().unwrap()
}
async fn attempts(f: &Fixture, id: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND message_id=$2")
        .bind(WS).bind(id).fetch_one(&f.application).await.unwrap()
}
/// A message that has ended failed, showing its notice.
async fn failed(f: &Fixture, id: &str, now: i64) {
    submit(f, message(id, "Fails", "run"), now).await.unwrap();
    let command = format!("send:{id}");
    execute(&f.control, &command, &[E::Starting, E::Failed], now).await;
}

async fn record(f: &Fixture, id: &str) -> MessageRecord {
    let mut read = read(f, json!({"ids":id})).await;
    read.records.pop().expect("the message has a record")
}
/// The computer's process is gone, with what it had.
async fn lost(f: &Fixture, now: i64) {
    use crate::runtime::messages::transitions::{Lost, lost_tx};
    let mut tx = f.application.begin().await.unwrap();
    lost_tx(&mut tx, WS, Lost::ProcessGone, now).await.unwrap();
    tx.commit().await.unwrap();
}

/// MSG-31: a message that ended without running is in no history, so its
/// record has what the person wrote: in every read, however old it is, and
/// after its computer and that computer's disk are gone.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_message_that_never_ran_keeps_its_text_and_files_as_long_as_the_chat() {
    let f = idle().await;
    let file: zuse_protocol::cloud_assets::Asset =
        serde_json::from_value(upload(&f.control, "asset-1", f.now).await).unwrap();
    // Each way a message ends without running. The computer that is lost with
    // one it took, twice, after which the server does not run it again.
    let with_file = |id: &str| {
        let mut sent = message(id, &format!("Text of {id}"), "run");
        sent.content.attachments = vec![file.clone()];
        sent
    };
    submit(&f, with_file("lost"), f.now).await.unwrap();
    let mut now = f.now;
    while record(&f, "lost").await.state != S::Interrupted {
        assert!(record(&f, "lost").await.attempt < 9, "it ends some time");
        now += 60_000;
        drain(&f, now).await;
        let command = stored(&f, "lost").await["claimed_command_id"]
            .as_str()
            .unwrap()
            .to_owned();
        execute(&f.control, &command, &[E::Starting], now).await;
        lost(&f, now).await;
    }
    submit(&f, with_file("failed"), now).await.unwrap();
    execute(&f.control, "send:failed", &[E::Starting, E::Failed], now).await;
    // The person dismisses both: nothing asks about them any more.
    for id in ["lost", "failed"] {
        if record(&f, id).await.notice_open {
            let dismissed = json!({"verb":"dismiss","revision":seen(&f, id).await});
            act(&f, id, dismissed, now).await.unwrap();
        }
    }
    // A long conversation later.
    for n in 0..RECENT_FINISHED + 5 {
        now += 1;
        let id = format!("m{n}");
        submit(&f, message(&id, "Hi", "run"), now).await.unwrap();
        let command = format!("send:{id}");
        execute(
            &f.control,
            &command,
            &[E::Starting, E::Running, E::Completed],
            now,
        )
        .await;
    }
    let told = async |about: &str| {
        for query in [json!({}), json!({"ids":"lost,failed"})] {
            let read = read(&f, query).await;
            for id in ["lost", "failed"] {
                let record = read.records.iter().find(|record| record.message_id == id);
                let record = record.unwrap_or_else(|| panic!("{id} is read, {about}"));
                assert_eq!(record.input.text, format!("Text of {id}"), "{about}");
                assert_eq!(record.input.attachments, [file.clone()], "{about}");
                assert_eq!(record.started_at, None);
            }
        }
    };
    told("in a long conversation").await;
    assert!(!ids(&read(&f, json!({})).await).contains(&"m0"));
    // Its files go when nobody can send it again; what they were stays.
    let later = now + 30 * 86_400_000;
    while f.control.sweep_asset_releases_once(later).await.unwrap() {}
    told("after its files expired").await;
    // The computer is gone for good, and its disk.
    sqlx::query("UPDATE api_cloud_workspaces SET state='archived',status_code='archived',runtime_state='offline',provider_sandbox_id=NULL WHERE workspace_id=$1")
        .bind(WS).execute(&f.pool).await.unwrap();
    lost(&f, later).await;
    told("after its computer is gone").await;
    f.close().await;
}

/// Every request of the contract is taken as it is written there and answers
/// what the contract says it answers.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn every_request_of_the_contract_is_taken_and_answered() {
    let f = idle().await;
    let asset = upload(&f.control, "asset-1", f.now).await;
    let Value::Object(cases) = contract("requests.json") else {
        unreachable!()
    };
    let mut seen = 0;
    for (index, (name, case)) in cases.iter().enumerate() {
        let now = f.now + index as i64;
        let body = on_this_computer(case["body"].clone());
        if name.starts_with("submit") {
            let mut body = body;
            body["messageId"] = json!(name);
            if body["content"]["attachments"] != json!([]) {
                body["content"]["attachments"] = json!([asset]);
            }
            let sent: Submit = serde_json::from_value(body).unwrap();
            let receipt = submit(&f, sent, now).await.unwrap_or_else(|refused| {
                panic!("{name} was refused: {}", refused.code);
            });
            assert_eq!(receipt.message_id, *name);
            assert!(matches!(receipt.state, S::Accepted | S::Held), "{name}");
            assert_eq!(receipt.reference, Some(reference(name)), "{name}");
            assert_eq!(receipt.attempt, 1);
            assert!(receipt.revision > 0, "{name}");
        } else if name.starts_with("act") {
            // On a message that waits, seen at the revision it has.
            let waits = submit(&f, message(name, "Waits", "queue"), now)
                .await
                .unwrap();
            let mut body = body;
            if body.get("revision").is_some() {
                body["revision"] = json!(waits.revision);
            }
            let receipt = act(&f, name, body, now).await.unwrap_or_else(|refused| {
                panic!("{name} was refused: {}", refused.code);
            });
            assert_eq!(receipt.message_id, *name);
        } else {
            let page = read(&f, case["query"].clone()).await;
            let page = json!(page);
            assert!(
                page["records"].is_array() && page["revision"].is_i64(),
                "{name}"
            );
            assert_eq!(page["settings"]["sessionId"], SESSION, "{name}");
        }
        seen += 1;
    }
    assert!(seen >= 14, "the contract has {seen} requests");
    f.close().await;
}

/// Dedupe is the id alone: a repeat answers the stored receipt whatever it
/// says, on either route, and nothing is written for it.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn the_same_id_with_other_bytes_answers_the_stored_receipt() {
    let f = idle().await;
    let first = submit(&f, message("m1", "Fix the build", "run"), f.now)
        .await
        .unwrap();
    assert_eq!(first.state, S::Accepted);
    let again = submit(&f, message("m1", "Something else", "queue"), f.now + 1)
        .await
        .unwrap();
    assert_eq!(again, first);
    // An app from before the routes, wording the same id its own way.
    let old = serde_json::from_value(json!({"commandId":"another-command","sessionId":SESSION,"action":{"type":"queue","queueId":"m1","messageId":"m1","holdForTurnEnd":true,"input":{"text":"A third wording"}}})).unwrap();
    let landed = send(&f, old, f.now + 2).await.unwrap();
    assert_eq!(landed["durablyAdmitted"], true);
    assert_eq!(landed["executionCommandId"], "send:m1");
    assert_eq!(json!(first), landed["message"]);
    assert_eq!(attempts(&f, "m1").await, 1);
    assert_eq!(count(&f, "SELECT count(*) FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND message_id='m1'").await, 1);
    let kept = read(&f, json!({"ids":"m1"})).await;
    assert_eq!(kept.records[0].input.text, "Fix the build");

    // It runs; a repeat says where it is now.
    execute(&f.control, "send:m1", &[E::Starting, E::Running], f.now + 3).await;
    let later = submit(&f, message("m1", "Fix the build", "run"), f.now + 4)
        .await
        .unwrap();
    assert_eq!(later.state, S::Started);
    assert!(later.revision > first.revision);
    f.close().await;
}

/// Cancel is always answered with a receipt. An id cancelled before its
/// message arrived is remembered, so the late message is cancelled too, and a
/// cancelled id never runs whichever came first.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_cancelled_id_never_runs_whichever_came_first() {
    let f = idle().await;
    // The cancel first.
    let early = act(&f, "ghost", json!({"verb":"cancel"}), f.now)
        .await
        .unwrap();
    assert_eq!((early.state, early.attempt), (S::Cancelled, 1));
    assert_eq!(early.reference, Some(reference("ghost")));
    assert_eq!(
        act(&f, "ghost", json!({"verb":"cancel"}), f.now + 1)
            .await
            .unwrap(),
        early
    );
    let row = stored(&f, "ghost").await;
    assert_eq!(
        (&row["state"], &row["ciphertext"]),
        (&json!("deleted"), &json!(""))
    );
    // Nobody's record: only a read that names it sees it.
    assert!(!ids(&read(&f, json!({})).await).contains(&"ghost"));
    assert!(!ids(&read(&f, json!({"since":0})).await).contains(&"ghost"));
    let named = read(&f, json!({"ids":"ghost"})).await;
    assert_eq!(ids(&named), ["ghost"]);
    assert_eq!(named.records[0].state, S::Cancelled);
    assert!(
        history(&f).await["messages"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["messageId"] != "ghost")
    );
    let late = submit(&f, message("ghost", "Too late", "run"), f.now + 2)
        .await
        .unwrap();
    assert_eq!(late.state, S::Cancelled);
    drain(&f, f.now + 3).await;
    assert_eq!(attempts(&f, "ghost").await, 0);
    assert!(lease(&f, f.now + 4).await.is_empty());

    // The message first: a waiting one is cancelled, and so is one sealed
    // that no computer has taken.
    execute_nothing(&f).await;
    let waits = submit(&f, message("waits", "Later", "queue"), f.now + 5)
        .await
        .unwrap();
    assert!(matches!(waits.state, S::Accepted | S::Held));
    let gone = act(&f, "waits", json!({"verb":"cancel"}), f.now + 6)
        .await
        .unwrap();
    assert_eq!(gone.state, S::Cancelled);
    assert!(gone.revision > waits.revision);
    let sealed = submit(&f, message("sealed", "Now", "run"), f.now + 7)
        .await
        .unwrap();
    assert_eq!(sealed.state, S::Accepted);
    assert_eq!(stored(&f, "sealed").await["state"], "claimed");
    let gone = act(&f, "sealed", json!({"verb":"cancel"}), f.now + 8)
        .await
        .unwrap();
    assert_eq!(gone.state, S::Cancelled);
    // Sending either again is the same cancelled message: the draft gets a
    // new id.
    for id in ["waits", "sealed"] {
        let again = submit(&f, message(id, "Again", "run"), f.now + 9)
            .await
            .unwrap();
        assert_eq!(again.state, S::Cancelled, "{id}");
    }
    drain(&f, f.now + 10).await;
    assert!(lease(&f, f.now + 11).await.is_empty());
    assert_eq!(attempts(&f, "waits").await, 0);
    assert_eq!(attempt(&f, "send:sealed").await["state"], "cancelled");
    f.close().await;
}
/// Nothing is leased before the test asks.
async fn execute_nothing(f: &Fixture) {
    assert!(lease(f, f.now).await.is_empty());
}

/// A message its computer has started is the computer's: the receipt says
/// so and the record stands.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_cancel_of_a_started_message_changes_nothing() {
    let f = idle().await;
    submit(&f, message("m1", "Run", "run"), f.now)
        .await
        .unwrap();
    execute(&f.control, "send:m1", &[E::Starting, E::Running], f.now + 1).await;
    let before = read(&f, json!({"ids":"m1"})).await.records[0].revision;
    let receipt = act(&f, "m1", json!({"verb":"cancel"}), f.now + 2)
        .await
        .unwrap();
    assert_eq!(receipt.state, S::Started);
    assert_eq!(receipt.revision, before, "the record did not change");
    assert_eq!(attempt(&f, "send:m1").await["state"], "running");
    progress(&f, "send:m1", 3, E::Completed, None, f.now + 3)
        .await
        .unwrap();
    let done = act(&f, "m1", json!({"verb":"cancel"}), f.now + 4)
        .await
        .unwrap();
    assert_eq!(done.state, S::Finished);
    f.close().await;
}

/// Every verb can be sent again: the second time changes nothing and answers
/// the same receipt.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn every_act_sent_twice_answers_the_same_receipt() {
    let f = idle().await;
    failed(&f, "retried", f.now).await;
    failed(&f, "dismissed", f.now + 1).await;
    // A turn runs, so what is sent next waits.
    submit(&f, message("turn", "Run", "run"), f.now + 2)
        .await
        .unwrap();
    execute(
        &f.control,
        "send:turn",
        &[E::Starting, E::Running],
        f.now + 3,
    )
    .await;
    for id in ["cancelled", "edited", "moved", "sent-now", "joined"] {
        let waits = submit(&f, message(id, "Waits", "queue"), f.now + 4)
            .await
            .unwrap();
        assert_eq!(waits.state, S::Held, "{id}");
    }
    let acts = [
        ("retried", json!({"verb":"retry"}), Some(S::Held)),
        ("dismissed", json!({"verb":"dismiss"}), Some(S::Failed)),
        ("cancelled", json!({"verb":"cancel"}), Some(S::Cancelled)),
        (
            "edited",
            json!({"verb":"edit","content":{"text":"Edited"},"revision":0}),
            Some(S::Held),
        ),
        (
            "moved",
            json!({"verb":"move","toIndex":0,"revision":0}),
            Some(S::Held),
        ),
        // The turn names no turn id yet: it can't be joined, and they wait
        // for its end, first in line.
        ("joined", json!({"verb":"join-turn"}), Some(S::Held)),
        ("sent-now", json!({"verb":"send-now"}), Some(S::Held)),
    ];
    let commands = "SELECT count(*) FROM zuse_rust_task_command_actions WHERE workspace_id=$1";
    for (index, (id, mut body, state)) in acts.into_iter().enumerate() {
        let now = f.now + 10 + index as i64;
        if body.get("revision").is_some() {
            body["revision"] = json!(seen(&f, id).await);
        }
        let once = act(&f, id, body.clone(), now)
            .await
            .unwrap_or_else(|refused| {
                panic!("{id} was refused: {}", refused.code);
            });
        if let Some(state) = state {
            assert_eq!(once.state, state, "{id}");
        }
        let taken = count(&f, commands).await;
        let twice = act(&f, id, body, now + 1).await.unwrap_or_else(|refused| {
            panic!("{id} again was refused: {}", refused.code);
        });
        assert_eq!(twice, once, "{id}");
        assert_eq!(count(&f, commands).await, taken, "{id}: no second command");
    }
    assert_eq!(stored(&f, "retried").await["attempt"], 2);
    assert_eq!(
        read(&f, json!({"ids":"edited"})).await.records[0]
            .input
            .text,
        "Edited"
    );
    assert_eq!(attempts(&f, "cancelled").await, 0);
    f.close().await;
}

/// An edit or move of a message that changed since the person saw it is
/// refused with `message-changed`, as is any act but cancel on an id the
/// conversation does not have. A refusal is a body every sender reads the
/// same way; a failure of the server is no answer.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_stale_edit_is_refused_and_a_refusal_is_read_as_one() {
    let f = idle().await;
    submit(&f, message("turn", "Run", "run"), f.now)
        .await
        .unwrap();
    execute(&f.control, "send:turn", &[E::Starting, E::Running], f.now).await;
    let waits = submit(&f, message("m1", "First", "queue"), f.now + 1)
        .await
        .unwrap();
    let edit = |text: &str, revision: i64| json!({"verb":"edit","content":{"text":text},"revision":revision});
    let edited = act(&f, "m1", edit("Second", waits.revision), f.now + 2)
        .await
        .unwrap();
    assert!(edited.revision > waits.revision);
    // Somebody who still sees the first text.
    let stale = act(&f, "m1", edit("Third", waits.revision), f.now + 3).await;
    let refused = stale.clone().unwrap_err();
    assert_eq!(
        (refused.status.as_u16(), refused.code),
        (409, "cloud_task_queue_changed")
    );
    let Answer::Refused(body) = answer(stale, "m1").await else {
        panic!("a stale edit is a refusal");
    };
    assert_eq!(body.reason, RefusalReason::MessageChanged);
    assert_eq!(body.reference, Some(reference("m1")));
    // To what it already says: its receipt, at any revision.
    assert_eq!(
        act(&f, "m1", edit("Second", waits.revision), f.now + 4)
            .await
            .unwrap(),
        edited
    );
    let moved = act(
        &f,
        "m1",
        json!({"verb":"move","toIndex":3,"revision":waits.revision}),
        f.now + 5,
    )
    .await;
    assert_eq!(moved.unwrap_err().code, "cloud_task_queue_changed");
    for verb in ["retry", "dismiss", "send-now", "join-turn"] {
        let unknown = act(&f, "nobody", json!({"verb":verb}), f.now + 6).await;
        let Answer::Refused(body) = answer(unknown, "nobody").await else {
            panic!("{verb} of an unknown id is a refusal");
        };
        assert_eq!(body.reason, RefusalReason::MessageChanged, "{verb}");
    }
    // A model this computer does not offer is the sender's to hear at once.
    let mut other = message("m2", "Run", "run");
    other.settings.as_mut().unwrap().model = "another".into();
    let Answer::Refused(body) = answer(submit(&f, other, f.now + 7).await, "m2").await else {
        panic!("a model nobody offers is a refusal");
    };
    assert_eq!(body.reason, RefusalReason::ModelNotOffered);
    assert_eq!(
        count(&f, "SELECT count(*) FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND message_id='m2'").await,
        0,
        "nothing is kept of a refused message"
    );
    // What is not a refusal is no answer: the same bytes are sent again.
    for error in [
        ApiError::unavailable("cloud_database_unavailable"),
        ApiError::unauthorized("unauthorized"),
        ApiError::conflict("cloud_task_command_idempotency_conflict"),
    ] {
        assert_eq!(answer(Err(error), "m1").await, Answer::None);
    }
    f.close().await;
}

/// I9: every record is reachable at any history length. A read since a
/// revision is what changed, oldest change first, in pages; a record whose
/// attempt alone moved on has changed too.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_read_since_a_revision_pages_through_every_change() {
    let f = idle().await;
    let start = read(&f, json!({})).await.revision;
    let total = MAX_READ + 5;
    for n in 0..total {
        let id = format!("m{n}");
        submit(&f, message(&id, "Waits", "queue"), f.now)
            .await
            .unwrap();
        act(&f, &id, json!({"verb":"cancel"}), f.now).await.unwrap();
    }
    let first = read(&f, json!({"since":start})).await;
    assert_eq!(first.records.len(), MAX_READ);
    assert!(first.more);
    let revisions: Vec<i64> = first.records.iter().map(|record| record.revision).collect();
    assert!(revisions.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(first.revision, *revisions.last().unwrap());
    let rest = read(&f, json!({"since":first.revision})).await;
    assert!(!rest.more);
    let mut all = ids(&first);
    all.extend(ids(&rest));
    all.sort_unstable();
    all.dedup();
    assert_eq!(all.len(), total, "each record once, none left out");
    // Nothing changed since: nothing to read, and the place stays.
    let idle_read = read(&f, json!({"since":rest.revision})).await;
    assert!(idle_read.records.is_empty() && !idle_read.more);
    assert_eq!(idle_read.revision, rest.revision);
    // Smaller pages come to the same.
    let mut at = start;
    let mut paged = 0;
    loop {
        let page = read(&f, json!({"since":at,"limit":90})).await;
        assert!(page.records.len() <= 90);
        paged += page.records.len();
        at = page.revision;
        if !page.more {
            break;
        }
    }
    assert_eq!(paged, total);

    // Without `since`: the newest finished ones; any other by its id.
    let newest = read(&f, json!({})).await;
    assert!(newest.records.len() <= RECENT_FINISHED + 1);
    assert!(!ids(&newest).contains(&"m0"));
    let old = read(&f, json!({"ids":"m0,m3,nobody","limit":50})).await;
    assert_eq!(ids(&old), ["m0", "m3"]);

    // A message whose attempt moves on changes with it.
    let sent = submit(&f, message("runs", "Run", "run"), f.now + 1)
        .await
        .unwrap();
    assert_eq!(ids(&read(&f, json!({"since":at})).await), ["runs"]);
    let mut at = sent.revision;
    for (state, shown) in [(E::Starting, S::Delivered), (E::Running, S::Started)] {
        if state == E::Starting {
            execute(&f.control, "send:runs", &[state], f.now + 2).await;
        } else {
            progress(&f, "send:runs", 2, state, None, f.now + 3)
                .await
                .unwrap();
        }
        let changed = read(&f, json!({"since":at})).await;
        assert_eq!(ids(&changed), ["runs"], "{shown:?}");
        assert_eq!(changed.records[0].state, shown);
        assert!(changed.records[0].revision > at);
        at = changed.revision;
    }
    f.close().await;
}

/// I12: a server from before the column writes these rows without naming it,
/// and the database stamps them all the same. A stamp alone is nothing the
/// queue shows.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn the_database_stamps_what_an_older_server_writes() {
    let f = idle().await;
    let revision = || async {
        count(
            &f,
            "SELECT revision FROM zuse_rust_mailboxes WHERE workspace_id=$1",
        )
        .await
    };
    let before = revision().await;
    sqlx::query("INSERT INTO zuse_rust_task_command_queue(workspace_id,session_id,queue_id,message_id,actor_id,revision,position,state,hold_for_turn_end,ciphertext,created_at,updated_at) VALUES($1,$2,'old','old','user-test',1,7,'queued',true,'sealed',$3,$3)")
        .bind(WS).bind(SESSION).bind(f.now).execute(&f.application).await.unwrap();
    let added = seen(&f, "old").await;
    assert!(added > before);
    assert_eq!(added, revision().await);
    sqlx::query("UPDATE zuse_rust_task_command_queue SET position=8 WHERE workspace_id=$1 AND queue_id='old'")
        .bind(WS).execute(&f.application).await.unwrap();
    let moved = seen(&f, "old").await;
    assert!(moved > added);
    // Its attempt, written by the older server's own statements.
    sqlx::query("INSERT INTO zuse_rust_task_command_execution(workspace_id,command_id,session_id,message_id,fingerprint,state,presentation_ciphertext,created_at,updated_at) VALUES($1,'old:1',$2,'old','print','queued','sealed',$3,$3)")
        .bind(WS).bind(SESSION).bind(f.now).execute(&f.application).await.unwrap();
    sqlx::query("UPDATE zuse_rust_task_command_queue SET state='claimed',claimed_command_id='old:1' WHERE workspace_id=$1 AND queue_id='old'")
        .bind(WS).execute(&f.application).await.unwrap();
    let sealed = seen(&f, "old").await;
    let events = queue_events(&f).await;
    sqlx::query("UPDATE zuse_rust_task_command_execution SET state='running',updated_at=$2 WHERE workspace_id=$1 AND command_id='old:1'")
        .bind(WS).bind(f.now + 1).execute(&f.application).await.unwrap();
    let running = seen(&f, "old").await;
    assert!(running > sealed);
    assert_eq!(running, revision().await);
    assert_eq!(queue_events(&f).await, events, "a stamp is no queue event");
    // Nothing a record shows changed: no new revision.
    sqlx::query("UPDATE zuse_rust_task_command_execution SET runtime_revision=4 WHERE workspace_id=$1 AND command_id='old:1'")
        .bind(WS).execute(&f.application).await.unwrap();
    assert_eq!(seen(&f, "old").await, running);
    f.close().await;
}

/// Released desktop 0.29.4 and its web app: each request it sends, through
/// the route it sends it to, gets the reply fields it reads.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn each_request_of_the_released_app_gets_the_reply_it_reads() {
    let f = idle().await;
    let pinned = contract("legacy-0.29.4.json");
    let mut driven = std::collections::BTreeSet::new();
    // One of its requests, about this conversation and these ids.
    let mut old =
        |name: &str, command: &str, with: &[(&str, &str)], change: &dyn Fn(&mut Value)| {
            let case = pinned["cases"]
                .as_array()
                .unwrap()
                .iter()
                .find(|case| case["name"] == name)
                .unwrap_or_else(|| panic!("0.29.4 sends no {name}"));
            driven.insert(name.to_owned());
            let mut text = on_this_computer(case["request"].clone()).to_string();
            for (from, to) in [("session-1", SESSION), ("command-1", command)]
                .iter()
                .chain(with)
            {
                text = text.replace(from, to);
            }
            let mut request: Value = serde_json::from_str(&text).unwrap();
            change(&mut request);
            let reads: Vec<String> = serde_json::from_value(case["reads"].clone()).unwrap();
            let request: w::Request = serde_json::from_value(request).unwrap();
            (request, reads)
        };
    let same = |_: &mut Value| {};
    let check = |name: &str, command: &str, reply: &Value, reads: &[String]| {
        assert_eq!(reply["commandId"], command, "{name}");
        assert_eq!(reply["durablyAdmitted"], true, "{name}");
        for field in reads {
            assert!(
                !reply[field].is_null(),
                "{name}: 0.29.4 reads `{field}` of {reply}"
            );
        }
    };
    macro_rules! drive {
        ($name:expr, $command:expr, $with:expr, $change:expr, $now:expr) => {{
            let (request, reads) = old($name, $command, $with, $change);
            let reply = send(&f, request, $now).await.unwrap_or_else(|refused| {
                panic!("{} was refused: {}", $name, refused.code);
            });
            check($name, $command, &reply, &reads);
            reply
        }};
    }
    let now = f.now;
    // A turn, then what waits behind it.
    drive!("submit-run", "c-run", &[("message-1", "run-1")], &same, now);
    execute(&f.control, "c-run", &[E::Starting, E::Running], now).await;
    drive!(
        "submit-steer",
        "c-steer",
        &[("message-1", "steer-1")],
        &same,
        now + 1
    );
    let ids = [("queue-1", "q1"), ("message-1", "qm1")];
    drive!("queue-hold-for-turn-end", "q1", &ids, &same, now + 2);
    let row = stored(&f, "qm1").await;
    assert_eq!(
        (&row["queue_id"], &row["state"]),
        (&json!("q1"), &json!("queued"))
    );
    drive!("queue", "c-queue", &[], &same, now + 2);
    assert_eq!(
        stored(&f, "message:c-queue").await["queue_id"],
        "message:c-queue"
    );
    drive!(
        "queue-moved-to-cloud",
        "handoff-1:queue:0",
        &[("queue-1", "q3")],
        &same,
        now + 2
    );
    // Its edit of a waiting row holds a lease.
    let begun = drive!("begin-edit", "c-begin", &ids, &same, now + 3);
    let lease_id = begun["leaseId"].as_str().unwrap().to_owned();
    let leased = [("queue-1", "q1"), ("lease-1", lease_id.as_str())];
    drive!("renew-edit", "c-renew", &leased, &same, now + 4);
    let edited = drive!("edit", "c-edit", &leased, &same, now + 5);
    assert_eq!(edited["changed"], true);
    let revision = |row: &Value| row["revision"].as_i64().unwrap();
    let at = revision(&stored(&f, "qm1").await);
    let seen = move |request: &mut Value| request["action"]["revision"] = json!(at);
    let begun = drive!("begin-edit", "c-begin-2", &ids, &seen, now + 6);
    let lease_id = begun["leaseId"].as_str().unwrap().to_owned();
    let leased = [("queue-1", "q1"), ("lease-1", lease_id.as_str())];
    drive!("cancel-edit", "c-cancel-edit", &leased, &same, now + 7);
    drive!("edit-waiting-files", "c-edit-files", &ids, &seen, now + 8);
    let at = revision(&stored(&f, "qm1").await);
    let seen = move |request: &mut Value| request["action"]["revision"] = json!(at);
    let moved = drive!("move", "c-move", &[("queue-1", "q3")], &same, now + 9);
    assert_eq!(moved["changed"], true);
    // What it reads while they wait.
    let queue = f
        .control
        .task_command_queue(WS, &access(), SESSION)
        .await
        .unwrap();
    let first = &queue["items"][0];
    assert_eq!(first["id"], "q3");
    for field in pinned["queue"].as_array().unwrap() {
        assert!(
            !first[field.as_str().unwrap()].is_null(),
            "queue list `{field}`"
        );
    }
    let removed = drive!("delete", "c-delete", &[("queue-1", "q3")], &same, now + 10);
    assert_eq!(removed["removed"], true);
    let begun = drive!("begin-edit", "c-begin-3", &ids, &seen, now + 11);
    let lease_id = begun["leaseId"].as_str().unwrap().to_owned();
    let leased = [("queue-1", "q1"), ("lease-1", lease_id.as_str())];
    drive!("delete-discard-edit", "c-discard", &leased, &seen, now + 12);
    assert_eq!(stored(&f, "qm1").await["state"], "deleted");
    drive!("pause-queue", "c-pause", &[], &same, now + 13);
    // Into the running turn, once it has named its turn, and ahead of
    // everything.
    let fingerprint = attempt(&f, "c-run").await["fingerprint"]
        .as_str()
        .unwrap()
        .to_owned();
    f.control
        .task_command_progress(
            WS,
            "runtime-fixture",
            &w::Progress {
                command_id: "c-run".into(),
                fingerprint,
                storage_incarnation_id: DISK.into(),
                revision: 3,
                state: E::Running,
                turn_id: Some("turn-1".into()),
                error_code: None,
                acted: None,
            },
            now + 14,
        )
        .await
        .unwrap();
    for (name, command) in [
        ("steer-now", "c-steer-now"),
        ("steer-now-implicit", "c-steer-implicit"),
        ("send-now", "c-send-now"),
    ] {
        let waits = format!("c-wait-{name}");
        let row = format!("message:{waits}");
        drive!("queue", &waits, &[], &same, now + 15);
        drive!(name, command, &[("queue-1", row.as_str())], &same, now + 16);
        let row = stored(&f, &row).await;
        if name == "steer-now-implicit" {
            // Nobody pressed Send now: it joins when it is its turn.
            assert_eq!(
                (&row["state"], &row["joins_turn"]),
                (&json!("queued"), &json!(true))
            );
        } else {
            assert_eq!(row["claimed_command_id"], command);
        }
    }
    drive!(
        "submit-interrupt",
        "c-stop",
        &[("message-1", "stop-1")],
        &same,
        now + 20
    );
    // A turn lost with its computer, which it reviews before it sends on.
    let lost: Vec<(String, String)> = {
        let mut conn = f.application.acquire().await.unwrap();
        crate::runtime::messages::transitions::lost_tx(
            &mut conn,
            WS,
            crate::runtime::messages::transitions::Lost::ProcessGone,
            now + 21,
        )
        .await
        .unwrap()
    };
    assert!(lost.iter().any(|(command, _)| command == "c-run"));
    let admissions = history(&f).await["commandAdmissions"].clone();
    let shown = admissions
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["commandId"] == "c-run")
        .expect("0.29.4 finds the lost turn in commandAdmissions");
    for field in pinned["history"].as_array().unwrap() {
        assert!(
            shown.get(field.as_str().unwrap()).is_some(),
            "commandAdmissions `{field}`"
        );
    }
    assert_eq!(
        (&shown["executionState"], &shown["unknownReviewed"]),
        (&json!("outcome-unknown"), &json!(false))
    );
    let reviewed = drive!(
        "review-unknown",
        "c-review",
        &[("command-2", "c-review")],
        &|request: &mut Value| {
            request["commandId"] = json!("c-review");
            request["action"]["interruptedCommandId"] = json!("c-run");
        },
        now + 22
    );
    assert_eq!(reviewed["reviewed"], true);
    drive!(
        "create-session",
        "c-session",
        &[("session-1", "session-new")],
        &|request: &mut Value| {
            request["sessionId"] = json!("session-new");
        },
        now + 23
    );
    // A computer that can't take a run now keeps it, and says so.
    super::message_record::sleep(&f, "pause-legacy", "quiesced").await;
    let waits = drive!(
        "submit-run-to-a-computer-that-cannot-take-it",
        "c-run-asleep",
        &[("message-1", "run-2")],
        &same,
        now + 24
    );
    assert_eq!(waits["queuedItemId"], "run-2");
    // The codes it reads as done are the codes it still gets.
    let (gone, _) = old("delete", "c-delete-again", &[("queue-1", "q3")], &same);
    let code = send(&f, gone, now + 25).await.unwrap_err().code;
    assert!(
        pinned["errorsReadAsDone"]
            .as_array()
            .unwrap()
            .contains(&json!(code)),
        "{code}"
    );
    let all: std::collections::BTreeSet<String> = pinned["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|case| case["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(driven, all, "every request 0.29.4 sends is driven here");
    f.close().await;
}

/// The one turn the server does not accept itself: an automation's, started
/// inside its computer. The computer tells of it before its first report, and
/// from then on it is a record like any other: read with the conversation,
/// moved on by its computer's reports. Telling twice is telling once. The
/// server never runs it again by itself and starts no computer for it.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_turn_the_computer_started_itself_has_one_record() {
    let f = idle().await;
    let (chat, command, message) = (
        "automation-chat",
        "automation-command:run-1",
        "automation-message:run-1",
    );
    let turn: crate::runtime::messages::SelfStarted = serde_json::from_value(json!({
        "commandId":command,"sessionId":chat,"messageId":message,"automationId":"automation-1",
        "text":"Sweep the inbox","fingerprint":"self-started","storageIncarnationId":DISK}))
    .unwrap();
    let operations = "SELECT count(*) FROM zuse_rust_lifecycle_operations WHERE workspace_id=$1";
    let before = count(&f, operations).await;
    for at in [1, 2] {
        f.control
            .self_started_turn(WS, "runtime-fixture", &turn, f.now + at)
            .await
            .unwrap();
    }
    let records = || async {
        f.control
            .message_records(WS, &access(), chat, &ReadQuery::default())
            .await
            .unwrap()
    };
    let read = records().await;
    assert_eq!(ids(&read), [message]);
    assert_eq!(read.records[0].input.text, "Sweep the inbox");
    assert_eq!(
        (read.records[0].state, read.records[0].attempt),
        (S::Delivered, 1)
    );
    let row = stored(&f, message).await;
    assert_eq!(
        (&row["origin"], &row["state"], &row["session_id"]),
        (&json!("self-started"), &json!("claimed"), &json!(chat))
    );
    assert_eq!(attempts(&f, message).await, 1);
    assert!(read.revision >= read.records[0].revision && read.records[0].revision > 0);

    // Its computer's reports are taken like any turn's.
    progress(&f, command, 1, E::Starting, None, f.now + 3)
        .await
        .unwrap();
    progress(&f, command, 2, E::Running, None, f.now + 4)
        .await
        .unwrap();
    assert_eq!(records().await.records[0].state, S::Started);
    // Told again after it moved on: still one record, where it is now.
    f.control
        .self_started_turn(WS, "runtime-fixture", &turn, f.now + 5)
        .await
        .unwrap();
    assert_eq!(ids(&records().await), [message]);
    assert_eq!(attempt(&f, command).await["state"], "running");
    progress(&f, command, 3, E::Completed, None, f.now + 6)
        .await
        .unwrap();
    assert_eq!(records().await.records[0].state, S::Finished);

    // One lost with its computer before it did anything: the server would
    // run any other message again. This one is its computer's to start.
    let (command, message) = ("automation-command:run-2", "automation-message:run-2");
    let turn = crate::runtime::messages::SelfStarted {
        command_id: command.into(),
        message_id: message.into(),
        ..turn
    };
    f.control
        .self_started_turn(WS, "runtime-fixture", &turn, f.now + 7)
        .await
        .unwrap();
    progress(&f, command, 1, E::Starting, None, f.now + 8)
        .await
        .unwrap();
    progress(
        &f,
        command,
        2,
        E::OutcomeUnknown,
        Some("runtime-process-lost"),
        f.now + 9,
    )
    .await
    .unwrap();
    drain(&f, f.now + 10).await;
    let row = stored(&f, message).await;
    assert_eq!(
        (&row["state"], &row["attempt"]),
        (&json!("claimed"), &json!(1))
    );
    let read = records().await;
    assert_eq!(ids(&read), ["automation-message:run-1", message]);
    assert_eq!(read.records[1].state, S::Interrupted);
    assert!(
        !read.records[1].can_retry,
        "nobody but its computer runs it"
    );
    let retry = serde_json::from_value(json!({"verb":"retry"})).unwrap();
    let refused = f
        .control
        .message_act(WS, &access(), chat, message, &retry, f.now + 11)
        .await
        .unwrap_err();
    assert_eq!(refused.code, "cloud_task_message_not_retryable");
    assert!(lease(&f, f.now + 12).await.is_empty());
    assert_eq!(count(&f, operations).await, before, "it wakes nothing");
    f.close().await;
}

/// A record says who sent it and what they asked, as stored; a read says
/// that the conversation's queue is paused, also when nothing waits.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_record_says_its_origin_and_intent_and_a_read_says_paused() {
    use crate::runtime::messages::{NewMessage, Origin};
    use zuse_protocol::messages::{Intent, origin};
    let f = idle().await;
    let now = f.now;
    submit(&f, message("runs", "Go", "run"), now).await.unwrap();
    execute(&f.control, "send:runs", &[E::Starting], now).await;
    submit(&f, message("waits", "Then", "queue"), now + 1)
        .await
        .unwrap();
    f.control
        .accept_message(
            WS,
            &access(),
            NewMessage {
                session: SESSION.into(),
                command: "from-chat".into(),
                id: "from-chat-message".into(),
                input: w::Input::text("From a chat app".into()),
                origin: Origin::Chat,
            },
            now + 2,
        )
        .await
        .unwrap();
    let page = read(&f, json!({})).await;
    assert!(page.paused.is_none());
    let of = |id: &str| {
        let record = page
            .records
            .iter()
            .find(|record| record.message_id == id)
            .unwrap_or_else(|| panic!("no record of {id}"));
        (record.origin.clone().unwrap(), record.intent)
    };
    assert_eq!(of("runs"), (origin::APP.to_owned(), Intent::Run));
    assert_eq!(of("waits"), (origin::APP.to_owned(), Intent::Queue));
    // It waits behind the turn, whatever its sender asked.
    assert_eq!(
        of("from-chat-message"),
        (origin::CHAT.to_owned(), Intent::Queue)
    );
    assert_eq!(
        of(&format!("turn:{WS}")),
        (origin::LAUNCH.to_owned(), Intent::Run)
    );
    assert!(
        page.records
            .iter()
            .all(|record| origin::ALL.contains(&record.origin.as_deref().unwrap()))
    );
    let written = json!(page);
    assert_eq!(written["records"][0]["intent"], "run");
    assert!(written.get("paused").is_none());

    sqlx::query("UPDATE zuse_rust_task_command_sessions SET queue_paused=true WHERE workspace_id=$1 AND session_id=$2")
        .bind(WS).bind(SESSION).execute(&f.pool).await.unwrap();
    for query in [
        json!({}),
        json!({"since":page.revision}),
        json!({"ids":"nothing"}),
    ] {
        let paused = read(&f, query.clone()).await;
        assert!(paused.paused.is_some(), "{query}");
        assert_eq!(json!(paused)["paused"], json!({}), "{query}");
    }
    f.close().await;
}

/// A released app holds an edit lease on a waiting message. A new client
/// has no leases: its act wins and ends the lease, and the released app's
/// own finish is then refused the way it already knows.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn an_act_ends_the_edit_lease_of_a_released_app() {
    let f = idle().await;
    let now = f.now;
    submit(&f, message("runs", "Go", "run"), now).await.unwrap();
    execute(&f.control, "send:runs", &[E::Starting], now).await;
    let old = |command: &str, action: w::Action| w::Request {
        command_id: command.into(),
        session_id: SESSION.into(),
        wake: Default::default(),
        action,
    };
    for (index, (id, verb)) in [
        ("edited", json!({"verb":"edit","content":{"text":"Edited"}})),
        ("moved", json!({"verb":"move","toIndex":0})),
        ("removed", json!({"verb":"cancel"})),
        ("sent", json!({"verb":"send-now"})),
    ]
    .into_iter()
    .enumerate()
    {
        let at = now + 10 * (index as i64 + 1);
        submit(&f, message(id, "Waits", "queue"), at).await.unwrap();
        let begin = w::Action::BeginEdit {
            queue_id: id.into(),
            revision: 1,
            editor_device_id: "device".into(),
            editor_instance_id: "instance".into(),
        };
        let begun = send(&f, old(&format!("begin:{id}"), begin), at + 1)
            .await
            .unwrap();
        let lease = begun["leaseId"].as_str().unwrap().to_owned();
        assert!(stored(&f, id).await["edit_lease_hash"].is_string());

        let mut body = verb;
        body["revision"] = json!(seen(&f, id).await);
        let receipt = act(&f, id, body, at + 2)
            .await
            .unwrap_or_else(|refused| panic!("{id} was refused: {}", refused.code));
        assert_eq!(receipt.message_id, id);
        assert!(stored(&f, id).await["edit_lease_hash"].is_null(), "{id}");
        let finish = w::Action::Edit {
            queue_id: id.into(),
            revision: 1,
            input: w::Input::text("The old app's words".into()),
            lease_id: Some(lease),
        };
        let refused = send(&f, old(&format!("finish:{id}"), finish), at + 3)
            .await
            .unwrap_err();
        assert!(
            [
                "cloud_task_queue_edit_locked",
                "cloud_task_queue_changed",
                "cloud_task_queue_not_found",
                "cloud_task_queue_already_claimed"
            ]
            .contains(&refused.code),
            "{id}: {}",
            refused.code
        );
    }
    let page = read(&f, json!({"ids":"edited"})).await;
    assert_eq!(page.records[0].input.text, "Edited");
    f.close().await;
}

/// The act path takes the message id, and for a message an older app queued
/// under another queue id, that queue id too.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn an_act_finds_a_message_by_its_message_id_or_its_queue_id() {
    let f = idle().await;
    let now = f.now;
    submit(&f, message("runs", "Go", "run"), now).await.unwrap();
    execute(&f.control, "send:runs", &[E::Starting], now).await;
    for (queue, id) in [("q-one", "m-one"), ("q-two", "m-two")] {
        let queued = w::Request {
            command_id: format!("c-{id}"),
            session_id: SESSION.into(),
            wake: Default::default(),
            action: w::Action::Queue {
                queue_id: queue.into(),
                message_id: id.into(),
                input: w::Input::text("From an older app".into()),
                hold_for_turn_end: true,
                join_turn: false,
            },
        };
        send(&f, queued, now + 1).await.unwrap();
    }
    let by_queue = act(&f, "q-one", json!({"verb":"cancel"}), now + 2)
        .await
        .unwrap();
    assert_eq!(
        (by_queue.message_id.as_str(), by_queue.state),
        ("m-one", S::Cancelled)
    );
    let by_message = act(&f, "m-two", json!({"verb":"cancel"}), now + 3)
        .await
        .unwrap();
    assert_eq!(
        (by_message.message_id.as_str(), by_message.state),
        ("m-two", S::Cancelled)
    );
    // Again by either id: the same receipt, and no row for the queue id.
    for id in ["q-one", "m-one"] {
        let again = act(&f, id, json!({"verb":"cancel"}), now + 4)
            .await
            .unwrap();
        assert_eq!(again, by_queue, "{id}");
    }
    assert_eq!(
        count(&f, "SELECT count(*) FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND message_id IN ('q-one','q-two')").await,
        0
    );
    f.close().await;
}

/// A message for the running turn that brings a file can't join it: it is
/// taken all the same and waits as the next turn, and its record says so the
/// way any queued message's does. With nothing running it is simply next.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_steer_with_files_waits_as_an_ordinary_queued_message() {
    use zuse_protocol::messages::Intent;
    let f = idle().await;
    let now = f.now;
    let asset = upload(&f.control, "asset-1", now).await;
    let steer = |id: &str, files: Value| -> Submit {
        serde_json::from_value(json!({"messageId":id,"intent":"join-turn",
            "content":{"text":"Use this too","attachments":files}}))
        .unwrap()
    };
    let record = |page: &Records, id: &str| {
        page.records
            .iter()
            .find(|record| record.message_id == id)
            .unwrap_or_else(|| panic!("no record of {id}"))
            .clone()
    };
    // Nothing runs: it is the next turn, not a queue row.
    let alone = submit(&f, steer("alone", json!([])), now).await.unwrap();
    assert_ne!(alone.held_reason.as_deref(), Some("turn-running"));
    assert_eq!(
        record(&read(&f, json!({})).await, "alone").intent,
        Intent::Run
    );
    drain(&f, now + 1).await;
    let running = stored(&f, "alone").await["claimed_command_id"]
        .as_str()
        .expect("it runs")
        .to_owned();
    execute(&f.control, &running, &[E::Starting], now + 2).await;
    let fingerprint = attempt(&f, &running).await["fingerprint"]
        .as_str()
        .unwrap()
        .to_owned();
    f.control
        .task_command_progress(
            WS,
            "runtime-fixture",
            &w::Progress {
                command_id: running.clone(),
                fingerprint,
                storage_incarnation_id: DISK.into(),
                revision: 3,
                state: E::Running,
                turn_id: Some("turn-1".into()),
                error_code: None,
                acted: None,
            },
            now + 3,
        )
        .await
        .unwrap();

    let taken = submit(&f, steer("with-file", json!([asset])), now + 4)
        .await
        .unwrap_or_else(|refused| panic!("refused: {}", refused.code));
    assert_eq!(
        (taken.state, taken.held_reason.as_deref()),
        (S::Held, Some("turn-running"))
    );
    let shown = record(&read(&f, json!({})).await, "with-file");
    assert_eq!(shown.intent, Intent::Queue);
    assert_eq!(shown.state, S::Held);
    assert!(shown.position.is_some() && !shown.notice_open && shown.outcome_code.is_none());
    assert_eq!(shown.input.attachments.len(), 1);
    assert_eq!(attempts(&f, "with-file").await, 0);

    // The turn ends and it runs as the next one, with its file.
    progress(&f, &running, 4, E::Completed, None, now + 5)
        .await
        .unwrap();
    drain(&f, now + 40_000).await;
    assert_eq!(attempts(&f, "with-file").await, 1);
    f.close().await;
}

/// Someone sends a queued message now. The running turn is never stopped:
/// text joins it; a message with a file, which the turn can't take, becomes
/// the first of the waiting and runs next, also when the queue was paused.
/// `send-now` is the same act by an older name.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_queued_message_sent_now_joins_the_turn_or_runs_next_and_never_stops_it() {
    use zuse_protocol::messages::Intent;
    let f = idle().await;
    let interrupts = "SELECT count(*) FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND envelope->>'kind' LIKE '%interrupt%'";
    let steers = "SELECT count(*) FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND envelope->>'kind'='zuse.session.steer'";
    for (index, (verb, paused)) in [
        ("join-turn", false),
        ("send-now", false),
        ("join-turn", true),
    ]
    .into_iter()
    .enumerate()
    {
        let now = f.now + 200_000 * index as i64;
        let case = format!("{verb}, paused {paused}");
        let id = |name: &str| format!("{name}-{index}");
        // Its own file: one is released once its message ran.
        let asset = upload(&f.control, &id("asset"), now).await;
        let turn = format!("send:{}", id("turn"));
        submit(&f, message(&id("turn"), "Run", "run"), now)
            .await
            .unwrap();
        super::steer_settings::runs(&f, &turn, now + 1).await;
        for name in ["first", "text", "file"] {
            let mut waits = message(&id(name), "Waits", "queue");
            if name == "file" {
                waits.content.attachments = vec![serde_json::from_value(asset.clone()).unwrap()];
            }
            let waits = submit(&f, waits, now + 2).await.unwrap();
            assert_eq!(waits.state, S::Held, "{case}: {name}");
        }
        if paused {
            pause(&f).await;
        }
        let steered = count(&f, steers).await;
        let joined = act(&f, &id("text"), json!({"verb":verb}), now + 3)
            .await
            .unwrap();
        assert_ne!(joined.state, S::Held, "{case}: text joins the turn");
        assert_eq!(count(&f, steers).await, steered + 1, "{case}");

        let next = act(&f, &id("file"), json!({"verb":verb}), now + 4)
            .await
            .unwrap_or_else(|refused| panic!("{case}: {}", refused.code));
        assert_eq!(
            (next.state, next.held_reason.as_deref()),
            (S::Held, Some("turn-running")),
            "{case}"
        );
        // Again, as after a lost reply: the same answer.
        let again = act(&f, &id("file"), json!({"verb":verb}), now + 5)
            .await
            .unwrap();
        assert_eq!(again, next, "{case}");
        drain(&f, now + 6).await;
        let page = read(&f, json!({})).await;
        let shown = |name: &str| {
            page.records
                .iter()
                .find(|record| record.message_id == id(name))
                .unwrap_or_else(|| panic!("{case}: no record of {name}"))
        };
        assert_eq!(shown("file").intent, Intent::Queue, "{case}");
        assert_eq!(
            shown("file").held_reason.as_deref(),
            Some("turn-running"),
            "{case}"
        );
        assert!(shown("file").position < shown("first").position, "{case}");
        assert_eq!(attempts(&f, &id("file")).await, 0, "{case}");
        assert_eq!(shown("turn").state, S::Started, "{case}: it runs on");
        assert_eq!(count(&f, interrupts).await, 0, "{case}: nothing stops it");

        // The turn ends: it runs, with its file, before the one queued first.
        let joined = stored(&f, &id("text")).await["claimed_command_id"].clone();
        execute(
            &f.control,
            joined.as_str().unwrap(),
            &[E::Starting, E::Completed],
            now + 7,
        )
        .await;
        progress(&f, &turn, 4, E::Completed, None, now + 8)
            .await
            .unwrap();
        drain(&f, now + 40_000).await;
        for (name, runs) in [("file", 1), ("first", 0)] {
            assert_eq!(attempts(&f, &id(name)).await, runs, "{case}: {name}");
        }
        let command = format!("{}:1", id("file"));
        let sent = super::message_record::sealed(&f, &command).await;
        assert_eq!(
            sent["runtimeBinding"]["attachments"][0]["assetId"], asset["assetId"],
            "{case}"
        );
        execute(
            &f.control,
            &command,
            &[E::Starting, E::Completed],
            now + 40_001,
        )
        .await;
        drain(&f, now + 80_000).await;
        let command = format!("{}:1", id("first"));
        execute(
            &f.control,
            &command,
            &[E::Starting, E::Completed],
            now + 80_001,
        )
        .await;
    }
    f.close().await;
}

/// With nothing running, a message with a file that someone sends now runs,
/// also from a paused queue, which stays paused for the others; on a sleeping
/// computer it wakes it. So does one sent for the running turn when none runs.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_message_with_files_sent_now_runs_when_nothing_else_does() {
    for (verb, asleep) in [
        ("join-turn", false),
        ("send-now", false),
        ("join-turn", true),
    ] {
        let f = idle().await;
        let now = f.now;
        let asset = upload(&f.control, "asset-1", now).await;
        let with_file = |id: &str, intent: &str, asset: &Value| {
            let mut sent = message(id, "Look at this", intent);
            sent.content.attachments = vec![serde_json::from_value(asset.clone()).unwrap()];
            sent
        };
        submit(&f, message("first", "Waits", "queue"), now)
            .await
            .unwrap();
        submit(&f, with_file("file", "queue", &asset), now + 1)
            .await
            .unwrap();
        // A new message resumes a paused queue, so the pause comes last.
        pause(&f).await;
        drain(&f, now + 2).await;
        for id in ["first", "file"] {
            let row = stored(&f, id).await;
            assert_eq!(row["state"], "queued", "the queue is paused: {row}");
        }
        if asleep {
            super::message_record::sleep(&f, "op-sleep", "paused").await;
        }
        let case = format!("{verb}, asleep {asleep}");
        let sent = act(&f, "file", json!({"verb":verb}), now + 3)
            .await
            .unwrap_or_else(|refused| panic!("{case}: {}", refused.code));
        assert_eq!(
            (sent.state, sent.held_reason),
            (S::Accepted, None),
            "{case}"
        );
        assert_eq!(attempts(&f, "file").await, 1, "{case}: it runs");
        let command = stored(&f, "file").await["claimed_command_id"].clone();
        let sealed = super::message_record::sealed(&f, command.as_str().unwrap()).await;
        assert_eq!(sealed["payload"]["kind"], "run", "{case}");
        assert_eq!(
            sealed["runtimeBinding"]["attachments"][0]["assetId"],
            asset["assetId"]
        );
        let woken = count(&f, "SELECT count(*) FROM zuse_rust_lifecycle_operations WHERE workspace_id=$1 AND action='resume'").await;
        assert_eq!(woken, i64::from(asleep), "{case}");
        drain(&f, now + 4).await;
        assert_eq!(attempts(&f, "first").await, 0, "{case}: still paused");
        if !asleep {
            execute(
                &f.control,
                command.as_str().unwrap(),
                &[E::Starting, E::Completed],
                now + 5,
            )
            .await;
            // A new one, sent for a turn that is not there.
            let another = upload(&f.control, "asset-2", now + 5).await;
            let new = submit(&f, with_file("new", "join-turn", &another), now + 6)
                .await
                .unwrap();
            assert_eq!((new.state, new.held_reason), (S::Accepted, None), "{case}");
            assert_eq!(attempts(&f, "new").await, 1, "{case}: it runs");
        }
        f.close().await;
    }
}

/// 0.29.4 is still refused the steer of a queued message with files, whether
/// or not a turn runs, and its `send-now` still stops the running turn.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn the_released_app_steers_and_sends_now_as_it_always_did() {
    let f = idle().await;
    let asset = upload(&f.control, "asset-1", f.now).await;
    let old = async |command: &str, action: Value, now: i64| {
        let request = json!({"commandId":command,"sessionId":SESSION,"action":action});
        f.control
            .released_app_submit(WS, &access(), serde_json::from_value(request).unwrap(), now)
            .await
            .map_err(|refused| refused.code)
    };
    let interrupts = "SELECT count(*) FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND envelope->>'kind' LIKE '%interrupt%'";
    let waits = |id: &str| {
        let mut waits = message(id, "Waits", "queue");
        waits.content.attachments = vec![serde_json::from_value(asset.clone()).unwrap()];
        waits
    };
    let steer = |id: &str| json!({"type":"steer-now","explicit":true,"queueId":id,"revision":1});
    let refused = Err("cloud_task_steer_attachments_unsupported");
    submit(&f, waits("early"), f.now).await.unwrap();
    assert_eq!(old("idle", steer("early"), f.now + 1).await, refused);
    let gone = json!({"type":"delete","queueId":"early","revision":1});
    old("gone", gone, f.now + 1).await.unwrap();
    submit(&f, message("turn", "Run", "run"), f.now + 2)
        .await
        .unwrap();
    super::steer_settings::runs(&f, "send:turn", f.now + 3).await;
    submit(&f, waits("file"), f.now + 4).await.unwrap();
    assert_eq!(old("running", steer("file"), f.now + 4).await, refused);
    assert_eq!(attempts(&f, "file").await, 0);
    assert_eq!(count(&f, interrupts).await, 0);
    let now = json!({"type":"send-now","queueId":"file","revision":1});
    old("now", now, f.now + 5).await.unwrap();
    assert_eq!(count(&f, interrupts).await, 1);
    f.close().await;
}
async fn pause(f: &Fixture) {
    sqlx::query("UPDATE zuse_rust_task_command_sessions SET queue_paused=true WHERE workspace_id=$1 AND session_id=$2")
        .bind(WS).bind(SESSION).execute(&f.pool).await.unwrap();
}

/// W1: a message that names a model this computer does not offer is refused
/// when it is sent, whichever way it is sent and whatever the computer is
/// doing. Nothing waits for a model that is not there; a message this
/// computer can run still waits for a turn, a sleeping computer or a pause.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_model_that_is_not_offered_is_refused_for_every_intent() {
    let f = idle().await;
    let other = |id: &str, intent: &str| {
        let mut sent = message(id, "Hello", intent);
        sent.settings.as_mut().unwrap().model = "another".into();
        sent
    };
    let kept = "SELECT count(*) FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND message_id LIKE 'other-%'";
    let mut now = f.now;
    for doing in ["idle", "running", "paused", "asleep"] {
        match doing {
            "running" => {
                let turn = submit(&f, message("turn", "Run", "run"), now)
                    .await
                    .unwrap();
                assert_eq!(turn.state, S::Accepted, "{turn:?}");
                execute(&f.control, "send:turn", &[E::Starting, E::Running], now).await;
            }
            "paused" => {
                progress(&f, "send:turn", 3, E::Completed, None, now)
                    .await
                    .unwrap();
                sqlx::query("UPDATE zuse_rust_task_command_sessions SET queue_paused=true WHERE workspace_id=$1 AND session_id=$2")
                    .bind(WS).bind(SESSION).execute(&f.pool).await.unwrap();
            }
            "asleep" => super::message_record::sleep(&f, "op-sleep", "paused").await,
            _ => {}
        }
        for intent in ["run", "queue", "join-turn"] {
            now += 1;
            let id = format!("other-{doing}-{intent}");
            let outcome = submit(&f, other(&id, intent), now).await;
            assert_eq!(
                outcome
                    .as_ref()
                    .map(|receipt| receipt.state)
                    .map_err(|e| e.code),
                Err("cloud_task_model_not_installed"),
                "{intent} while {doing}"
            );
            let Answer::Refused(body) = answer(outcome, &id).await else {
                panic!("{intent} while {doing} is a refusal");
            };
            assert_eq!(body.reason, RefusalReason::ModelNotOffered);
            assert_eq!(count(&f, kept).await, 0, "{intent} while {doing}");
        }
        // A message this computer can run still waits for what is in its way.
        if doing != "idle" {
            now += 1;
            let id = format!("offered-{doing}");
            let waits = submit(&f, message(&id, "Hello", "queue"), now)
                .await
                .unwrap_or_else(|refused| panic!("while {doing}: {}", refused.code));
            // After a Stop the next message goes first; the ones that waited
            // follow it.
            let first = doing == "paused";
            let state = if first { S::Accepted } else { S::Held };
            assert_eq!(waits.state, state, "while {doing}");
            assert_eq!(stored(&f, &id).await["state"], "queued", "while {doing}");
        }
    }
    f.close().await;
}

/// W2: a read of a conversation this computer does not have is refused, so a
/// wrong id is never read as an empty chat. A conversation that has no
/// message yet still reads empty.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_read_of_an_unknown_conversation_is_refused_and_an_empty_one_reads_empty() {
    let f = idle().await;
    let records = async |session: &str| {
        f.control
            .message_records(WS, &access(), session, &ReadQuery::default())
            .await
    };
    // The computer's first conversation.
    records(SESSION).await.unwrap();
    // A new chat opened empty.
    let opened = w::Request {
        command_id: "c:open".into(),
        session_id: "opened-empty".into(),
        action: w::Action::CreateSession { title: None },
        wake: Default::default(),
    };
    send(&f, opened, f.now).await.unwrap();
    assert!(records("opened-empty").await.unwrap().records.is_empty());
    let unknown = records("never-opened").await.map(|read| read.records.len());
    assert_eq!(
        unknown.as_ref().map_err(|refused| refused.code),
        Err("cloud_task_session_not_registered")
    );
    let response = refusal::reply(unknown.unwrap_err(), None);
    let status = response.status().as_u16();
    let body = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let Answer::Refused(body) = answer_of(status, &body) else {
        panic!("an unknown conversation is a refusal");
    };
    assert_eq!(body.reason, RefusalReason::ConversationUnavailable);
    // The read released apps use answers as it always has.
    let legacy = f
        .control
        .task_history(&access(), WS, "never-opened", None)
        .await
        .map(|page| page["messages"].clone())
        .map_err(|refused| (refused.status.as_u16(), refused.code));
    assert_eq!(legacy, Err((404, "cloud_task_session_not_registered")));
    f.close().await;
}
