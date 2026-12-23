//! An interrupted message as released desktop 0.29.4 handles it, through the
//! route it uses (`messages/legacy.rs`). It reviews the message
//! (`review-unknown`), and its Retry then sends the same text and files again
//! under a new id. Real PG under the restricted role.
use super::asset_release::{Fixture, SESSION, WS, access, execute, run, state, upload};
use super::message_record::{admission, attempt, history, idle, progress, send, shown};
use super::routes::contract;
use super::*;
use crate::runtime::messages::transitions as t;
use zuse_protocol::cloud_task_commands::{self as w, ExecutionState as E, MessageState as S};

/// The turns that run are lost with their computer's process.
async fn lose(f: &Fixture, now: i64) -> Vec<String> {
    let mut tx = f.application.begin().await.unwrap();
    let lost = t::lost_tx(&mut *tx, WS, t::Lost::ProcessGone, now)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    lost.into_iter().map(|(command, _)| command).collect()
}
/// A message 0.29.4 sent, which started and was then lost.
async fn interrupted(f: &Fixture, command: &str, files: &[&Value], now: i64) {
    send(f, run(command, files), now).await.unwrap();
    execute(&f.control, command, &[E::Starting, E::Running], now).await;
    assert_eq!(lose(f, now + 1).await, [command]);
    let message = format!("m:{command}");
    assert_eq!(shown(f, &message).await, (S::Interrupted, None));
    let row = admission(f, &message).await;
    assert_eq!(
        (&row["executionState"], &row["unknownReviewed"]),
        (&json!("outcome-unknown"), &json!(false)),
        "0.29.4 offers Retry and Discard for {command}"
    );
}
/// 0.29.4's `review-unknown` of `lost`, as the contract pins it, and the
/// reply fields it reads.
async fn review(f: &Fixture, command: &str, lost: &str, now: i64) {
    let pinned = contract("legacy-0.29.4.json");
    let case = pinned["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == "review-unknown")
        .expect("0.29.4 sends review-unknown");
    let mut request = case["request"].clone();
    request["commandId"] = json!(command);
    request["sessionId"] = json!(SESSION);
    request["action"]["interruptedCommandId"] = json!(lost);
    let reply = send(f, serde_json::from_value(request).unwrap(), now)
        .await
        .unwrap_or_else(|refused| panic!("review of {lost} was refused: {}", refused.code));
    for field in case["reads"].as_array().unwrap() {
        assert!(
            !reply[field.as_str().unwrap()].is_null(),
            "0.29.4 reads `{field}` of {reply}"
        );
    }
    assert_eq!(reply["reviewed"], true);
    assert_eq!(reply["interruptedCommandId"], lost);
}
/// Whether 0.29.4 shows "Waiting for you to review the previous message" for
/// these `commandAdmissions` rows (v0.29.4
/// `crates/ui/src/turn_activity/cloud.rs`, `command`), with no reply in the
/// transcript yet.
fn reads_as_held_for_review(rows: &Value) -> bool {
    let rows = rows.as_array().unwrap();
    let state = |row: &Value| {
        row["executionState"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    let at = |row: &Value| row["createdAt"].as_i64().unwrap_or_default();
    let eligible = |row: &&Value| {
        row["messageId"].as_str().is_some_and(|id| !id.is_empty()) && row["text"].is_string()
    };
    let waits = |row: &&Value| matches!(state(row).as_str(), "admitted" | "accepted" | "queued");
    let active = |row: &&Value| {
        matches!(
            state(row).as_str(),
            "starting" | "running" | "waiting-input"
        )
    };
    let newest = |of: &dyn Fn(&&Value) -> bool| {
        rows.iter()
            .filter(eligible)
            .filter(|row| of(row))
            .max_by_key(|row| at(row))
    };
    let Some(row) = newest(&active).or_else(|| newest(&waits)) else {
        return false;
    };
    waits(&row)
        && rows.iter().any(|unknown| {
            unknown["executionState"] == "outcome-unknown"
                && unknown["unknownReviewed"] != true
                && at(unknown) <= at(row)
        })
}

/// 0.29.4's Retry of an interrupted message with a file: it reviews the
/// message, then sends its text and the same file under a new id. A review,
/// like a cancel, lets go of no file: the new message gets it, and it goes
/// when that message is over. One nobody sends again goes seven days after
/// its upload. The app's own Dismiss follows the same rule.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_released_apps_retry_of_an_interrupted_message_gets_its_files() {
    let f = idle().await;
    let now = f.now;
    let file = upload(&f.control, "retried", now).await;
    interrupted(&f, "run:lost", &[&file], now).await;
    assert_eq!(
        admission(&f, "m:run:lost").await["attachments"],
        json!([file]),
        "0.29.4 takes the files of its Retry from here"
    );
    review(&f, "c-review", "run:lost", now + 2).await;
    assert_eq!(admission(&f, "m:run:lost").await["unknownReviewed"], true);
    f.control.sweep_asset_releases_once(now + 3).await.unwrap();
    assert_eq!(state(&f.application, &file).await.0, "ready");

    // The same text and file, as a new message.
    send(&f, run("run:again", &[&file]), now + 4)
        .await
        .unwrap_or_else(|refused| panic!("its Retry was refused: {}", refused.code));
    execute(&f.control, "run:again", &[E::Starting, E::Running], now + 5).await;
    f.control.sweep_asset_releases_once(now + 6).await.unwrap();
    assert_eq!(state(&f.application, &file).await.0, "ready");
    progress(&f, "run:again", 3, E::Completed, None, now + 7)
        .await
        .unwrap();
    assert_eq!(
        state(&f.application, &file).await,
        ("released".into(), Some("delivered".into()))
    );

    // Dismissed in the app, and never sent again: seven days from upload.
    let other = upload(&f.control, "dismissed", now + 10).await;
    interrupted(&f, "run:dropped", &[&other], now + 10).await;
    let dismiss = serde_json::from_value(json!({"verb":"dismiss"})).unwrap();
    f.control
        .message_act(WS, &access(), SESSION, "m:run:dropped", &dismiss, now + 12)
        .await
        .unwrap();
    let ttl = crate::runtime::assets::UNDELIVERED_ASSET_TTL_MS;
    f.control
        .sweep_asset_releases_once(now + 10 + ttl - 1)
        .await
        .unwrap();
    assert_eq!(state(&f.application, &other).await.0, "ready");
    f.control
        .sweep_asset_releases_once(now + 10 + ttl)
        .await
        .unwrap();
    assert_eq!(
        state(&f.application, &other).await,
        ("released".into(), Some("expired".into()))
    );
    f.close().await;
}

/// Nothing waits for a review any more, so 0.29.4 must not read that from
/// what it is given: a message sent past an interrupted one, by another
/// device or by the server, is on its way.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_released_app_reads_no_message_as_held_for_review() {
    let f = idle().await;
    let now = f.now;
    interrupted(&f, "run:lost", &[], now).await;
    send(&f, run("run:new", &[]), now + 10).await.unwrap();
    assert_eq!(attempt(&f, "run:new").await["state"], "queued");
    let read = history(&f).await;
    assert!(
        !reads_as_held_for_review(&read["commandAdmissions"]),
        "0.29.4 says it waits for a review: {}",
        read["commandAdmissions"]
    );
    assert!(
        !read.to_string().contains(w::QUEUE_REVIEW_REQUIRED),
        "no hold names a review"
    );
    // The interrupted one still offers Retry and Discard.
    assert_eq!(admission(&f, "m:run:lost").await["unknownReviewed"], false);
    // Once its computer has it, it reads as what it is.
    execute(&f.control, "run:new", &[E::Starting, E::Running], now + 11).await;
    assert_eq!(
        admission(&f, "m:run:new").await["executionState"],
        "running"
    );
    assert!(!reads_as_held_for_review(
        &history(&f).await["commandAdmissions"]
    ));
    f.close().await;
}

/// 0.29.4 shows the notice of the newest interrupted message only. The older
/// ones are over, hold nothing back, and each is still reviewed or sent again
/// by its id.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn older_interrupted_messages_block_nothing_and_each_is_still_reviewed_by_id() {
    let f = idle().await;
    let now = f.now;
    interrupted(&f, "run:first", &[], now).await;
    interrupted(&f, "run:second", &[], now + 10).await;
    for message in ["m:run:first", "m:run:second"] {
        assert_eq!(shown(&f, message).await, (S::Interrupted, None));
    }

    // A new message runs past both.
    send(&f, run("run:new", &[]), now + 20).await.unwrap();
    execute(
        &f.control,
        "run:new",
        &[E::Starting, E::Completed],
        now + 21,
    )
    .await;
    assert_eq!(shown(&f, "m:run:new").await.0, S::Finished);

    // Discard of the older one, which the app no longer shows.
    review(&f, "c-review-first", "run:first", now + 30).await;
    assert_eq!(admission(&f, "m:run:first").await["unknownReviewed"], true);
    assert_eq!(
        admission(&f, "m:run:second").await["unknownReviewed"],
        false
    );
    // Retry of the other: reviewed, then sent again under a new id.
    review(&f, "c-review-second", "run:second", now + 31).await;
    send(&f, run("run:second-again", &[]), now + 32)
        .await
        .unwrap();
    execute(
        &f.control,
        "run:second-again",
        &[E::Starting, E::Completed],
        now + 33,
    )
    .await;
    assert_eq!(shown(&f, "m:run:second-again").await.0, S::Finished);
    for message in ["m:run:first", "m:run:second"] {
        assert_eq!(shown(&f, message).await, (S::Interrupted, None));
        assert_eq!(admission(&f, message).await["unknownReviewed"], true);
    }
    f.close().await;
}
