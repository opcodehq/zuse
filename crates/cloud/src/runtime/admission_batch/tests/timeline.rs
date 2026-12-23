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
