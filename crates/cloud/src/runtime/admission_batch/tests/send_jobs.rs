//! Every waiting message has a job that sends it. Real PG under the
//! restricted role.
use super::asset_release::{Fixture, SESSION, WS, access};
use super::message_record::{count, idle, queue, record, stored};
use super::*;
use crate::runtime::messages::{Named, Origin};
use crate::runtime::{WorkspaceLock, locked_workspace_with};
use std::time::Duration;
use zuse_protocol::messages::MessageState as S;

const JOBS: &str = "SELECT count(*) FROM zuse_rust_task_command_drains WHERE workspace_id=$1";

async fn send(f: &Fixture, id: &str, now: i64) {
    super::message_record::send(f, queue(id, id), now)
        .await
        .unwrap();
}
async fn drained(f: &Fixture, now: i64) {
    for _ in 0..4 {
        f.control.work_task_drain_for(WS, now).await.unwrap();
    }
}
/// `message` was given to its computer.
async fn sent(f: &Fixture, message: &str) -> bool {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_mailbox_commands c JOIN zuse_rust_task_command_execution e USING(workspace_id,command_id) WHERE e.workspace_id=$1 AND e.message_id=$2)")
        .bind(WS).bind(message).fetch_one(&f.pool).await.unwrap()
}

/// The API and the worker look at a conversation in which nothing waits, both
/// for its job number 1. The worker ends the job. A message comes, and its
/// job is number 1 again. Then the API is done looking.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_message_accepted_while_two_servers_look_at_an_empty_queue_keeps_its_job() {
    let f = idle().await;
    let now = f.now;
    let mut tx = f.application.begin().await.unwrap();
    let (row, _, _) = locked_workspace_with(&mut tx, WS, WorkspaceLock::Command)
        .await
        .unwrap();
    let job = json!({"workspace_id":WS,"session_id":SESSION,"revision":1});
    let api = {
        let (control, job) = (f.control.clone(), job.clone());
        tokio::spawn(async move { control.promote_next(&job, now).await })
    };
    // It has seen the empty queue, and waits for the computer's lock.
    tokio::time::timeout(Duration::from_secs(10), async {
        while !sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM pg_locks WHERE NOT granted AND pg_backend_pid()=ANY(pg_blocking_pids(pid)))")
            .fetch_one(&mut *tx).await.unwrap()
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    // What the worker does first, and then the message.
    sqlx::query("DELETE FROM zuse_rust_task_command_drains WHERE workspace_id=$1")
        .bind(WS)
        .execute(&mut *tx)
        .await
        .unwrap();
    f.control
        .task_command_submit_tx(
            &mut tx,
            &row,
            &access(),
            &queue("m1", "m1"),
            Origin::App,
            Named::Judged,
            now,
        )
        .await
        .unwrap();
    let made: i64 = sqlx::query_scalar(
        "SELECT revision::bigint FROM zuse_rust_task_command_drains WHERE workspace_id=$1",
    )
    .bind(WS)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(made, 1, "the new job has the number the old one had");
    tx.commit().await.unwrap();
    api.await.unwrap().unwrap();

    assert_eq!(count(&f, JOBS).await, 1, "the message has its job");
    drained(&f, now + 1).await;
    assert!(sent(&f, "m1").await, "and goes to its computer");
    f.close().await;
}

/// What a server up to 0.29.4 left behind: messages that wait with no job. A
/// new one is sent. One that has waited longer than ten minutes never runs by
/// itself; it reads as not started, with Retry.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_message_that_lost_its_job_is_sent_or_offered_again() {
    const MINUTE: i64 = 60_000;
    for (waited, runs) in [
        (9 * MINUTE, true),
        (11 * MINUTE, false),
        (3 * 24 * 60 * MINUTE, false),
    ] {
        let mut f = idle().await;
        std::sync::Arc::get_mut(&mut f.control)
            .unwrap()
            .creation_accounts = vec!["user-test".to_owned()].into();
        let now = f.now;
        send(&f, "m1", now).await;
        for sql in [
            "UPDATE zuse_rust_task_command_queue SET origin=NULL,created_at=created_at-$2,updated_at=updated_at-$2 WHERE workspace_id=$1 AND message_id='m1'",
            "DELETE FROM zuse_rust_task_command_drains WHERE workspace_id=$1 AND $2::bigint>0",
        ] {
            sqlx::query(sql)
                .bind(WS)
                .bind(waited)
                .execute(&f.pool)
                .await
                .unwrap();
        }
        drained(&f, now + 1).await;
        assert!(!sent(&f, "m1").await, "nothing looks at it");
        for _ in 0..3 {
            f.control.idle_sleep_once(now + 2).await.unwrap();
            drained(&f, now + 2).await;
        }
        assert_eq!(sent(&f, "m1").await, runs, "waited {waited}");
        let shown = record(&f, "m1").await;
        if !runs {
            assert_eq!(shown.state, S::Failed);
            assert_eq!(shown.outcome_code.as_deref(), Some("not_started"));
            assert!(shown.can_retry && shown.notice_open);
            // The conversation goes on without it.
            send(&f, "m2", now + 3).await;
            drained(&f, now + 3).await;
            assert!(sent(&f, "m2").await && !sent(&f, "m1").await);
        }
        f.close().await;
    }
}

/// A queue its person paused, or a message they are editing, waits for them:
/// no ten-minute rule ends it, whether its job is there or was lost.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn what_a_person_holds_back_is_never_ended_for_waiting() {
    const PAUSED: &str =
        "UPDATE zuse_rust_task_command_sessions SET queue_paused=$2 WHERE workspace_id=$1";
    const EDITED: &str = "UPDATE zuse_rust_task_command_queue SET edit_lease_hash=CASE WHEN $2 THEN 'lease' END,edit_expires_at=CASE WHEN $2 THEN 1::bigint END WHERE workspace_id=$1 AND message_id='m1'";
    for (name, hold) in [("paused", PAUSED), ("edited", EDITED)] {
        for job in [true, false] {
            let mut f = idle().await;
            std::sync::Arc::get_mut(&mut f.control)
                .unwrap()
                .creation_accounts = vec!["user-test".to_owned()].into();
            let now = f.now;
            send(&f, "m1", now).await;
            let set = async |on: bool| {
                sqlx::query(hold)
                    .bind(WS)
                    .bind(on)
                    .execute(&f.pool)
                    .await
                    .unwrap();
            };
            set(true).await;
            drained(&f, now + 1).await;
            sqlx::query("UPDATE zuse_rust_task_command_queue SET origin=NULL,created_at=created_at-$2,updated_at=updated_at-$2 WHERE workspace_id=$1")
                .bind(WS).bind(3 * 86_400_000_i64).execute(&f.pool).await.unwrap();
            if !job {
                sqlx::query("DELETE FROM zuse_rust_task_command_drains WHERE workspace_id=$1")
                    .bind(WS)
                    .execute(&f.pool)
                    .await
                    .unwrap();
            }
            let before = stored(&f, "m1").await;
            for pass in 1..4 {
                f.control
                    .idle_sleep_once(now + pass * 60_000)
                    .await
                    .unwrap();
                drained(&f, now + pass * 60_000).await;
            }
            assert_eq!(stored(&f, "m1").await, before, "{name}, job {job}");
            assert_eq!(count(&f, JOBS).await, 1, "{name}, job {job}");

            // It runs once its person lets it.
            set(false).await;
            drained(&f, now + 300_000).await;
            assert!(sent(&f, "m1").await, "{name}, job {job}");
            f.close().await;
        }
    }
}
