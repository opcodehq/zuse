//! Against a real PostgreSQL (`ZUSE_CLOUD_TEST_DATABASE_URL`, localhost
//! only), each test in its own schema with the real migration.

use super::*;
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use std::sync::atomic::{AtomicU32, Ordering};

const NOW: i64 = 1_800_000_000_000;
const MINUTE: i64 = 60_000;
static NEXT: AtomicU32 = AtomicU32::new(0);

async fn schema(migrated: bool) -> PgPool {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL")
        .expect("isolated localhost PostgreSQL required");
    let options: PgConnectOptions = url.parse().unwrap();
    assert!(matches!(
        options.get_host(),
        "127.0.0.1" | "localhost" | "::1"
    ));
    let name = format!(
        "message_trace_{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let admin = PgPool::connect_with(options.clone()).await.unwrap();
    sqlx::raw_sql(&format!(
        "DROP SCHEMA IF EXISTS {name} CASCADE; CREATE SCHEMA {name}"
    ))
    .execute(&admin)
    .await
    .unwrap();
    admin.close().await;
    let pool = PgPoolOptions::new()
        .max_connections(3)
        .connect_with(options.options([("search_path", name.as_str())]))
        .await
        .unwrap();
    // The alerts table as migration 0053 makes it.
    let alerts = include_str!("../../../cloud/migrations/0053_provider_machine_reconciliation.sql");
    let start = alerts
        .find("CREATE TABLE IF NOT EXISTS zuse_rust_operator_alerts")
        .unwrap();
    let end = start + alerts[start..].find(");").unwrap() + 2;
    sqlx::raw_sql(&alerts[start..end])
        .execute(&pool)
        .await
        .unwrap();
    if migrated {
        sqlx::raw_sql(MIGRATION).execute(&pool).await.unwrap();
    }
    pool
}

fn ids<'a>(message: &'a str) -> Ids<'a> {
    Ids::new("workspace_1", "s-1", message)
}

async fn put(pool: &PgPool, event: Event, message: &str, at_ms: i64) {
    record(pool, &Record::new(event, ids(message), at_ms))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_message_reads_back_by_id_reference_conversation_and_workspace() {
    let pool = schema(true).await;
    let first = Record::new(Event::Accepted, ids("m-1").attempt(1), NOW);
    record(&pool, &first).await.unwrap();
    let held = Record::new(Event::Held, ids("m-1").attempt(1), NOW + 5).code("computer-asleep");
    record(&pool, &held).await.unwrap();
    let claimed = Record::new(
        Event::Claimed,
        ids("m-1").attempt(1).command("queue:abc"),
        NOW + 900,
    )
    .took(880)
    .detail(
        Detail::new()
            .number("bytes", 52_948)
            .flag("redelivered", false)
            .word("lane", "task-execution:s-1"),
    );
    record(&pool, &claimed).await.unwrap();
    put(&pool, Event::Accepted, "m-2", NOW + 1_000).await;
    record(
        &pool,
        &Record::new(Event::Accepted, Ids::new("workspace_2", "s-9", "m-1"), NOW),
    )
    .await
    .unwrap();

    let by_message = timeline(
        &pool,
        By::Message {
            workspace: "workspace_1",
            message: "m-1",
        },
        100,
    )
    .await
    .unwrap();
    let shape: Vec<_> = by_message
        .iter()
        .map(|event| {
            (
                event.event.as_str(),
                event.source.as_str(),
                event.code.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        shape,
        [
            ("accepted", "server", None),
            ("held", "server", Some("computer-asleep")),
            ("claimed", "runtime", None)
        ]
    );
    let last = &by_message[2];
    assert_eq!(
        (last.attempt, last.command_id.as_deref(), last.duration_ms),
        (Some(1), Some("queue:abc"), Some(880))
    );
    assert_eq!(
        last.detail,
        serde_json::json!({"bytes": 52948, "redelivered": false, "lane": "task-execution:s-1"})
    );
    assert_eq!(last.reference, crate::ref_of("m-1"));

    // The reference as a person types it finds the message in every workspace that has the id.
    let typed = format!(" {} ", crate::ref_of("m-1").to_lowercase());
    assert_eq!(
        timeline(&pool, By::Reference(&typed), 100)
            .await
            .unwrap()
            .len(),
        4
    );
    assert_eq!(
        timeline(&pool, By::Reference("not a ref"), 100)
            .await
            .unwrap(),
        Vec::new()
    );

    let conversation = By::Conversation {
        workspace: "workspace_1",
        session: "s-1",
        from_ms: NOW,
        to_ms: NOW + 950,
    };
    assert_eq!(timeline(&pool, conversation, 100).await.unwrap().len(), 3);
    let workspace = By::Workspace {
        workspace: "workspace_1",
        from_ms: NOW,
        to_ms: NOW + 2_000,
    };
    assert_eq!(timeline(&pool, workspace, 100).await.unwrap().len(), 4);
    assert_eq!(timeline(&pool, workspace, 2).await.unwrap().len(), 2);

    let json = serde_json::to_value(&by_message[1]).unwrap();
    assert_eq!(
        (
            json["ref"].as_str(),
            json["messageId"].as_str(),
            json["code"].as_str()
        ),
        (
            Some(last.reference.as_str()),
            Some("m-1"),
            Some("computer-asleep")
        )
    );
}

#[tokio::test]
async fn text_cannot_be_stored_as_a_code_an_id_or_a_detail() {
    let pool = schema(true).await;
    let sentence = Record::new(Event::Failed, ids("m-1"), NOW)
        .code("connection refused: https://x/?token=abc");
    assert!(matches!(
        record(&pool, &sentence).await,
        Err(Error::Invalid("code"))
    ));
    assert!(matches!(
        record(&pool, &Record::new(Event::Failed, ids(""), NOW)).await,
        Err(Error::Invalid("message"))
    ));
    let long = "x".repeat(513);
    assert!(matches!(
        record(
            &pool,
            &Record::new(Event::Failed, Ids::new(&long, "s", "m"), NOW)
        )
        .await,
        Err(Error::Invalid("workspace"))
    ));
    assert_eq!(
        timeline(
            &pool,
            By::Workspace {
                workspace: "workspace_1",
                from_ms: 0,
                to_ms: i64::MAX
            },
            10
        )
        .await
        .unwrap(),
        Vec::new()
    );

    let detail = Detail::new()
        .word("file", "my salary 2026.xlsx")
        .word("url", "https://x/?sig=1")
        .word("state", "running");
    record(
        &pool,
        &Record::new(Event::UploadFailed, ids("m-1"), NOW).detail(detail),
    )
    .await
    .unwrap();
    let stored = timeline(
        &pool,
        By::Message {
            workspace: "workspace_1",
            message: "m-1",
        },
        10,
    )
    .await
    .unwrap();
    assert_eq!(
        stored[0].detail,
        serde_json::json!({"file": "not-recordable", "url": "not-recordable", "state": "running"})
    );

    let mut huge = Detail::new();
    for name in ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"] {
        huge = huge.word(name, &"x".repeat(128));
    }
    record(
        &pool,
        &Record::new(Event::Accepted, ids("m-2"), NOW).detail(huge),
    )
    .await
    .unwrap();
    let stored = timeline(
        &pool,
        By::Message {
            workspace: "workspace_1",
            message: "m-2",
        },
        10,
    )
    .await
    .unwrap();
    assert_eq!(stored[0].detail, serde_json::json!({"dropped": true}));
}

/// The table is history only. On a schema without it (a rollback, a deploy
/// that ran before its migration) the transition's own writes still commit.
#[tokio::test]
async fn a_failed_write_never_fails_the_transition_around_it() {
    let pool = schema(false).await;
    sqlx::raw_sql("CREATE TABLE transitions(id text PRIMARY KEY)")
        .execute(&pool)
        .await
        .unwrap();
    let mut connection = pool.acquire().await.unwrap();
    let mut transaction = connection.begin().await.unwrap();
    sqlx::query("INSERT INTO transitions VALUES('before')")
        .execute(&mut *transaction)
        .await
        .unwrap();
    assert!(
        !record_in(
            &mut transaction,
            &Record::new(Event::Accepted, ids("m-1"), NOW)
        )
        .await
    );
    // A record that is refused before it reaches the database.
    assert!(
        !record_in(
            &mut transaction,
            &Record::new(Event::Failed, ids("m-1"), NOW).code("Not A Code")
        )
        .await
    );
    sqlx::query("INSERT INTO transitions VALUES('after')")
        .execute(&mut *transaction)
        .await
        .unwrap();
    transaction.commit().await.unwrap();
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM transitions")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(kept, 2);
}

#[tokio::test]
async fn a_write_lives_and_dies_with_its_transition() {
    let pool = schema(true).await;
    let mut connection = pool.acquire().await.unwrap();
    let mut transaction = connection.begin().await.unwrap();
    assert!(
        record_in(
            &mut transaction,
            &Record::new(Event::Accepted, ids("m-1"), NOW)
        )
        .await
    );
    transaction.rollback().await.unwrap();
    let mut transaction = connection.begin().await.unwrap();
    assert!(
        record_in(
            &mut transaction,
            &Record::new(Event::Accepted, ids("m-2"), NOW)
        )
        .await
    );
    transaction.commit().await.unwrap();
    let stored = timeline(
        &pool,
        By::Workspace {
            workspace: "workspace_1",
            from_ms: 0,
            to_ms: i64::MAX,
        },
        10,
    )
    .await
    .unwrap();
    assert_eq!(
        stored
            .iter()
            .map(|event| event.message_id.as_str())
            .collect::<Vec<_>>(),
        ["m-2"]
    );
}

#[tokio::test]
async fn only_messages_sitting_where_none_should_are_stuck() {
    let pool = schema(true).await;
    // Accepted 20 minutes ago and nothing since.
    put(&pool, Event::Accepted, "undelivered", NOW - 20 * MINUTE).await;
    // Accepted a minute ago: fine.
    put(&pool, Event::Accepted, "fresh", NOW - MINUTE).await;
    // Waits with a reason, for an hour: fine.
    put(&pool, Event::Accepted, "asleep", NOW - 61 * MINUTE).await;
    put(&pool, Event::Held, "asleep", NOW - 60 * MINUTE).await;
    // Delivered, never started.
    put(&pool, Event::Accepted, "unstarted", NOW - 6 * MINUTE).await;
    put(&pool, Event::Delivered, "unstarted", NOW - 5 * MINUTE).await;
    // Running for two hours: fine. For nine: not.
    put(&pool, Event::Started, "working", NOW - 120 * MINUTE).await;
    put(&pool, Event::Acted, "endless", NOW - 9 * 60 * MINUTE).await;
    // Finished long ago.
    put(&pool, Event::Started, "done", NOW - 50 * MINUTE).await;
    put(&pool, Event::Finished, "done", NOW - 45 * MINUTE).await;
    // Every wake failed, just now.
    put(&pool, Event::WakeExhausted, "no-wake", NOW - MINUTE).await;
    // The app's own reports after the end do not reopen a message.
    put(&pool, Event::Finished, "resent", NOW - 30 * MINUTE).await;
    put(&pool, Event::SubmitSent, "resent", NOW - 29 * MINUTE).await;
    // An event of a newer server, and a message older than the lookback.
    sqlx::query("INSERT INTO zuse_rust_message_events(workspace_id,session_id,message_id,ref,at,source,event) VALUES('workspace_1','s-1','future','00000000',$1,'server','teleported')")
        .bind(NOW - 40 * MINUTE).execute(&pool).await.unwrap();
    put(
        &pool,
        Event::Accepted,
        "ancient",
        NOW - 3 * 24 * 60 * MINUTE,
    )
    .await;

    let found = stuck(&pool, NOW, &Limits::default(), 100).await.unwrap();
    let mut shape: Vec<_> = found
        .iter()
        .map(|item| (item.message_id.as_str(), item.kind))
        .collect();
    shape.sort_by_key(|item| item.0);
    assert_eq!(
        shape,
        [
            ("endless", Kind::RunningTooLong),
            ("no-wake", Kind::WakeExhausted),
            ("undelivered", Kind::NotDelivered),
            ("unstarted", Kind::NotStarted),
        ]
    );
    let unstarted = found
        .iter()
        .find(|item| item.message_id == "unstarted")
        .unwrap();
    assert_eq!(
        (
            unstarted.event.as_str(),
            unstarted.since_ms,
            unstarted.reference.as_str()
        ),
        (
            "delivered",
            NOW - 5 * MINUTE,
            crate::ref_of("unstarted").as_str()
        )
    );
    assert_eq!(
        serde_json::to_value(unstarted).unwrap()["kind"],
        "message:not-started"
    );
}

#[test]
fn every_event_is_either_a_resting_place_or_has_a_deadline() {
    let limits = Limits::default();
    for event in Event::ALL {
        let late = classify(event.as_str(), i64::MAX / 2, &limits);
        let at_once = classify(event.as_str(), 0, &limits);
        match event {
            Event::WakeExhausted => assert_eq!(
                (at_once, late),
                (Some(Kind::WakeExhausted), Some(Kind::WakeExhausted))
            ),
            event if event.rests() => assert_eq!((at_once, late), (None, None), "{event}"),
            event => assert!(at_once.is_none() && late.is_some(), "{event}"),
        }
    }
    assert_eq!(classify("teleported", i64::MAX / 2, &limits), None);
}

#[tokio::test]
async fn alerts_follow_what_is_stuck_and_leave_other_alerts_alone() {
    let pool = schema(true).await;
    sqlx::query("INSERT INTO zuse_rust_operator_alerts(kind,subject,summary,first_seen_at,last_seen_at) VALUES('cost:awake-all-day','boxd:1','ran all day',1,1)")
        .execute(&pool).await.unwrap();
    put(&pool, Event::Accepted, "m-1", NOW - 20 * MINUTE).await;
    put(&pool, Event::Delivered, "m-2", NOW - 5 * MINUTE).await;
    let mut connection = pool.acquire().await.unwrap();
    let found = stuck(&mut *connection, NOW, &Limits::default(), 100)
        .await
        .unwrap();
    assert_eq!(alert(&mut connection, &found, NOW).await.unwrap(), 2);
    assert_eq!(
        alert(&mut connection, &found, NOW + MINUTE).await.unwrap(),
        2
    );
    let open = |pool: PgPool| async move {
        sqlx::query_as::<_, (String, String, String, i64, serde_json::Value)>(
            "SELECT kind,subject,summary,occurrences,details FROM zuse_rust_operator_alerts WHERE resolved_at IS NULL ORDER BY kind,subject")
            .fetch_all(&pool).await.unwrap()
    };
    let rows = open(pool.clone()).await;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].0, "cost:awake-all-day");
    let (kind, subject, summary, occurrences, details) = &rows[1];
    assert_eq!(
        (kind.as_str(), subject.as_str(), *occurrences),
        (
            "message:not-delivered",
            format!("workspace_1/{}", crate::ref_of("m-1")).as_str(),
            2
        )
    );
    assert_eq!(
        summary,
        &format!(
            "message {} has been at accepted for 21 min",
            crate::ref_of("m-1")
        )
    );
    assert_eq!(
        (details["messageId"].as_str(), details["sessionId"].as_str()),
        (Some("m-1"), Some("s-1"))
    );

    // m-1 gets going; m-2 is still stuck.
    put(&pool, Event::Finished, "m-1", NOW + 2 * MINUTE).await;
    let found = stuck(&mut *connection, NOW + 3 * MINUTE, &Limits::default(), 100)
        .await
        .unwrap();
    assert_eq!(
        alert(&mut connection, &found, NOW + 3 * MINUTE)
            .await
            .unwrap(),
        1
    );
    let kinds: Vec<_> = open(pool.clone())
        .await
        .into_iter()
        .map(|row| row.0)
        .collect();
    assert_eq!(kinds, ["cost:awake-all-day", "message:not-started"]);
    // Stuck again later: the same alert reopens.
    put(&pool, Event::Retried, "m-1", NOW + 4 * MINUTE).await;
    let found = stuck(&mut *connection, NOW + 30 * MINUTE, &Limits::default(), 100)
        .await
        .unwrap();
    assert_eq!(
        alert(&mut connection, &found, NOW + 30 * MINUTE)
            .await
            .unwrap(),
        2
    );
    assert_eq!(open(pool).await.len(), 3);
}

#[tokio::test]
async fn old_rows_go_in_batches_and_recent_ones_stay() {
    let pool = schema(true).await;
    for index in 0..5 {
        put(
            &pool,
            Event::Accepted,
            &format!("old-{index}"),
            NOW - RETENTION_MS - MINUTE * (index + 1),
        )
        .await;
    }
    put(
        &pool,
        Event::Accepted,
        "recent",
        NOW - RETENTION_MS + MINUTE,
    )
    .await;
    assert_eq!(prune(&pool, NOW, 3).await.unwrap(), 3);
    assert_eq!(prune(&pool, NOW, 3).await.unwrap(), 2);
    assert_eq!(prune(&pool, NOW, 3).await.unwrap(), 0);
    let left = timeline(
        &pool,
        By::Workspace {
            workspace: "workspace_1",
            from_ms: 0,
            to_ms: i64::MAX,
        },
        10,
    )
    .await
    .unwrap();
    assert_eq!(
        left.iter()
            .map(|event| event.message_id.as_str())
            .collect::<Vec<_>>(),
        ["recent"]
    );
}

/// Safe on a live database: it can run twice, and a server that knows fewer
/// or more events than another can still write.
#[tokio::test]
async fn the_migration_reruns_and_takes_events_this_build_does_not_know() {
    let pool = schema(true).await;
    put(&pool, Event::Accepted, "m-1", NOW).await;
    sqlx::raw_sql(MIGRATION).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO zuse_rust_message_events(workspace_id,session_id,message_id,ref,at,source,event,code) VALUES('workspace_1','s-1','m-1',$1,$2,'phone','teleported','some-new-code')")
        .bind(crate::ref_of("m-1")).bind(NOW + 1).execute(&pool).await.unwrap();
    let stored = timeline(
        &pool,
        By::Message {
            workspace: "workspace_1",
            message: "m-1",
        },
        10,
    )
    .await
    .unwrap();
    assert_eq!(
        stored
            .iter()
            .map(|event| event.event.as_str())
            .collect::<Vec<_>>(),
        ["accepted", "teleported"]
    );
    assert!(
        !MIGRATION.contains("REFERENCES")
            && !MIGRATION.contains("CONCURRENTLY")
            && !MIGRATION.contains("DROP ")
    );
}
