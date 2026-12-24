//! What servers up to 0.29.4 left standing for weeks, as the production
//! tables had it before this server (2026-12-24): attempts still `queued` (many
//! in one conversation), one still `running`, and messages still waiting. None
//! may run, start its computer, or keep its conversation from a new message.
use super::asset_release::{Fixture, SESSION, WS, execute, run};
use super::message_order::runs_dry;
use super::message_record::{
    attempt, awake, count, idle, lease, progress, queue, record, restarted, send, sleep,
};
use super::steer_settings::{runs, settings, submit};
use super::*;
use zuse_protocol::cloud_task_commands::{self as w, ExecutionState as E};
use zuse_protocol::messages::MessageState as S;

const WEEKS: i64 = 13 * 86_400_000;

/// A server whose worker looks at this account's computers.
async fn watched() -> Fixture {
    let mut f = idle().await;
    std::sync::Arc::get_mut(&mut f.control)
        .unwrap()
        .creation_accounts = vec!["user-test".to_owned()].into();
    f
}
/// Sealed for the computer at once, as `command`; its message is `m:<command>`.
async fn sealed(f: &Fixture, command: &str, now: i64) {
    send(f, run(command, &[]), now).await.unwrap();
    assert_eq!(attempt(f, command).await["state"], "queued");
}
/// All of it happened weeks ago, and is stored as the server of then did.
async fn weeks_ago(f: &Fixture) {
    for sql in [
        "UPDATE zuse_rust_task_command_execution SET created_at=created_at-$2,updated_at=updated_at-$2,delivered_at=NULL,started_at=NULL,acted=NULL WHERE workspace_id=$1",
        "UPDATE zuse_rust_task_command_queue SET created_at=created_at-$2,updated_at=updated_at-$2,origin=NULL,held_reason=NULL WHERE workspace_id=$1",
        "UPDATE zuse_rust_mailbox_commands SET accepted_at=accepted_at-$2,updated_at=updated_at-$2 WHERE workspace_id=$1",
    ] {
        sqlx::query(sql)
            .bind(WS)
            .bind(WEEKS)
            .execute(&f.pool)
            .await
            .unwrap();
    }
}
async fn wakes(f: &Fixture) -> i64 {
    count(f, "SELECT count(*) FROM zuse_rust_lifecycle_operations WHERE workspace_id=$1 AND action='resume'").await
}
/// Not sent, and offered again. It ended when it was last heard of.
async fn over(f: &Fixture, message: &str, state: S, code: &str, case: &str) {
    let record = record(f, message).await;
    assert_eq!(record.state, state, "{case}: {message}");
    assert_eq!(
        record.outcome_code.as_deref(),
        Some(code),
        "{case}: {message}"
    );
    assert!(record.can_retry && record.notice_open, "{case}: {message}");
    assert!(record.finished_at.unwrap() < f.now - WEEKS / 2, "{case}");
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn messages_from_weeks_ago_never_run_and_the_chat_takes_a_new_one() {
    // Never taken by a computer; taken and never started; started and never
    // ended. Asleep or awake, and whichever the server looks at first.
    for had in ["nothing", "the first", "the first, running"] {
        for (asleep, first) in [
            (true, "queue"),
            (true, "sweep"),
            (false, "sweep"),
            (false, "computer"),
        ] {
            let case = format!("computer had {had}, asleep: {asleep}, first: {first}");
            let f = watched().await;
            restarted(&f, 1, false).await;
            awake(&f).await;
            let now = f.now;
            for id in ["old-1", "old-2", "old-3"] {
                sealed(&f, id, now).await;
            }
            if had != "nothing" {
                execute(&f.control, "old-1", &[], now).await;
            }
            if had == "the first, running" {
                for (revision, state) in [(1, E::Starting), (2, E::Running)] {
                    progress(&f, "old-1", revision, state, None, now)
                        .await
                        .unwrap();
                }
            }
            send(&f, queue("waits-1", "waits-1"), now).await.unwrap();
            send(&f, queue("waits-2", "waits-2"), now).await.unwrap();
            weeks_ago(&f).await;
            let before = lease_count(&f).await;
            if asleep {
                sleep(&f, "slept", "paused").await;
            }
            match first {
                "queue" => {
                    for _ in 0..8 {
                        f.control.work_task_drain_for(WS, now + 1).await.unwrap();
                    }
                }
                "computer" => assert!(lease(&f, now + 1).await.is_empty(), "{case}"),
                _ => {}
            }
            for _ in 0..3 {
                f.control.idle_sleep_once(now + 2).await.unwrap();
                for _ in 0..4 {
                    f.control.work_task_drain_for(WS, now + 2).await.unwrap();
                }
            }
            assert_eq!(wakes(&f).await, 0, "{case}: no computer starts for them");
            assert_eq!(lease_count(&f).await, before, "{case}: none is given one");
            let taken = if had == "nothing" {
                (S::Failed, "not_started")
            } else {
                (S::Interrupted, "runtime_lost")
            };
            over(&f, "m:old-1", taken.0, taken.1, &case).await;
            for id in ["m:old-2", "m:old-3", "waits-1", "waits-2"] {
                over(&f, id, S::Failed, "not_started", &case).await;
            }

            // A new message is a message like any other.
            submit(
                &f,
                "new",
                "run",
                Some(settings("codex", "fixture")),
                now + 3,
            )
            .await;
            assert_eq!(wakes(&f).await, i64::from(asleep), "{case}");
            awake(&f).await;
            assert_eq!(runs_dry(&f, now + 4).await, ["new"], "{case}");
            assert_eq!(record(&f, "new").await.state, S::Finished, "{case}");
            f.close().await;
        }
    }
}
async fn lease_count(f: &Fixture) -> i64 {
    count(
        f,
        "SELECT count(*) FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND ever_leased",
    )
    .await
}

/// A Stop from weeks ago stops nothing today, a question still waits for its
/// answer, and a message somebody asked for again is not old.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn an_old_stop_reaches_no_computer_and_an_old_question_still_waits() {
    let f = watched().await;
    let now = f.now;
    submit(&f, "asks", "run", Some(settings("codex", "fixture")), now).await;
    runs(&f, "send:asks", now).await;
    progress(&f, "send:asks", 4, E::WaitingInput, None, now)
        .await
        .unwrap();
    let stop = json!({"commandId":"stop","sessionId":SESSION,"action":{"type":"submit","messageId":"m:stop","payload":{"kind":"interrupt"}}});
    send(&f, serde_json::from_value::<w::Request>(stop).unwrap(), now)
        .await
        .unwrap();
    weeks_ago(&f).await;
    f.control.idle_sleep_once(now + 1).await.unwrap();
    assert_eq!(attempt(&f, "stop").await["state"], "cancelled");
    assert!(lease(&f, now + 1).await.is_empty());
    assert_eq!(attempt(&f, "send:asks").await["state"], "waiting-input");
    f.close().await;

    let f = watched().await;
    sealed(&f, "old", f.now).await;
    weeks_ago(&f).await;
    f.control.idle_sleep_once(f.now + 1).await.unwrap();
    let act = serde_json::from_value(json!({"verb":"retry"})).unwrap();
    f.control
        .message_act(
            WS,
            &super::asset_release::access(),
            SESSION,
            "m:old",
            &act,
            f.now + 2,
        )
        .await
        .unwrap();
    f.control.idle_sleep_once(f.now + 3).await.unwrap();
    assert_eq!(runs_dry(&f, f.now + 3).await, ["m:old:2"]);
    f.close().await;
}

/// What this server took waits as long as its person lets it.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_message_this_server_took_waits_for_its_computer_however_long() {
    let f = watched().await;
    let now = f.now;
    submit(&f, "m1", "run", Some(settings("codex", "fixture")), now).await;
    runs(&f, "send:m1", now).await;
    send(&f, queue("waits", "waits"), now).await.unwrap();
    progress(&f, "send:m1", 4, E::WaitingInput, None, now)
        .await
        .unwrap();
    f.control.idle_sleep_once(now + WEEKS).await.unwrap();
    let kept = record(&f, "waits").await;
    assert!(
        matches!(kept.state, S::Accepted | S::Held),
        "{:?}",
        kept.state
    );
    assert!(kept.finished_at.is_none() && !kept.notice_open);
    f.close().await;
}

/// The rows production had on 2026-12-24, when this server starts on them: 24
/// attempts `queued` from 11-24 to 12-15, eight of them in one conversation;
/// one `running` and two messages waiting since 12-11. Some conversations had
/// a Stop that is done, which this server also looks at when it starts.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn the_rows_production_had_end_and_nothing_runs_or_wakes() {
    const DAY: i64 = 86_400_000;
    for asleep in [true, false] {
        let f = watched().await;
        restarted(&f, 1, false).await;
        awake(&f).await;
        let now = f.now;
        sealed(&f, "runs", now).await;
        execute(&f.control, "runs", &[E::Starting, E::Running], now).await;
        for n in 0..24 {
            sealed(&f, &format!("old-{n}"), now).await;
        }
        send(&f, queue("waits-1", "waits-1"), now).await.unwrap();
        send(&f, queue("waits-2", "waits-2"), now).await.unwrap();
        let stop = json!({"commandId":"stop","sessionId":SESSION,"action":{"type":"submit","messageId":"m:stop","payload":{"kind":"interrupt"}}});
        send(&f, serde_json::from_value(stop).unwrap(), now)
            .await
            .unwrap();
        sqlx::query("UPDATE zuse_rust_task_command_execution SET state='completed' WHERE workspace_id=$1 AND command_id='stop'")
            .bind(WS).execute(&f.pool).await.unwrap();
        // Sixteen of them each in a conversation of its own; `old-20` is the
        // one with the Stop.
        for sql in [
            "INSERT INTO zuse_rust_task_command_sessions SELECT (jsonb_populate_record(s,jsonb_build_object('session_id','chat-'||n))).* FROM zuse_rust_task_command_sessions s,generate_series(8,23) n WHERE s.workspace_id=$1",
            "UPDATE zuse_rust_task_command_queue SET session_id='chat-'||substr(message_id,7) WHERE workspace_id=$1 AND message_id LIKE 'm:old-%' AND substr(message_id,7)::int>7",
            "UPDATE zuse_rust_task_command_execution SET session_id=CASE command_id WHEN 'stop' THEN 'chat-20' ELSE 'chat-'||substr(command_id,5) END WHERE workspace_id=$1 AND (command_id='stop' OR (command_id LIKE 'old-%' AND substr(command_id,5)::int>7))",
            "UPDATE zuse_rust_mailbox_commands c SET lane=split_part(c.lane,':',1)||':'||e.session_id FROM zuse_rust_task_command_execution e WHERE c.workspace_id=$1 AND e.workspace_id=$1 AND e.command_id=c.command_id",
            "UPDATE zuse_rust_mailbox_commands SET ever_leased=true WHERE workspace_id=$1 AND command_id='old-20'",
        ] {
            sqlx::query(sql).bind(WS).execute(&f.pool).await.unwrap();
        }
        weeks_ago(&f).await;
        // Between 9 and 30 days ago.
        sqlx::query("UPDATE zuse_rust_task_command_execution SET created_at=$2-(9+substr(command_id,5)::bigint*21/23)*$3,updated_at=$2-(9+substr(command_id,5)::bigint*21/23)*$3 WHERE workspace_id=$1 AND command_id LIKE 'old-%'")
            .bind(WS).bind(now).bind(DAY).execute(&f.pool).await.unwrap();
        const LEFT: &str = "SELECT count(*) FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND state IN ('queued','starting','running')";
        assert_eq!(count(&f, LEFT).await, 25);
        if asleep {
            sleep(&f, "slept", "paused").await;
        }
        let leased = lease_count(&f).await;

        // The worker's first rounds, with its other work beside them.
        for _ in 0..3 {
            for _ in 0..30 {
                f.control.work_task_drain_for(WS, now + 1).await.unwrap();
            }
            for _ in 0..30 {
                if !f.control.idle_sleep_once(now + 1).await.unwrap() {
                    break;
                }
            }
        }
        assert!(asleep || lease(&f, now + 1).await.is_empty());
        assert_eq!(count(&f, LEFT).await, 0, "asleep: {asleep}");
        assert_eq!(count(&f, "SELECT count(*) FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND state='queued'").await, 0);
        assert_eq!(wakes(&f).await, 0, "asleep: {asleep}: none wakes it");
        assert_eq!(lease_count(&f).await, leased, "none is given a computer");
        // Their settings are sealed for the conversation they were copied from.
        sqlx::query("UPDATE zuse_rust_task_command_sessions SET state='archived' WHERE workspace_id=$1 AND session_id LIKE 'chat-%'")
            .bind(WS).execute(&f.pool).await.unwrap();
        for id in ["waits-1", "waits-2"] {
            over(&f, id, S::Failed, "not_started", "waited").await;
        }
        over(&f, "m:runs", S::Interrupted, "runtime_lost", "ran").await;
        for n in 0..8 {
            let kept = record(&f, &format!("m:old-{n}")).await;
            assert!(
                kept.can_retry && kept.state != S::Finished,
                "{:?}",
                kept.state
            );
        }
        submit(
            &f,
            "new",
            "run",
            Some(settings("codex", "fixture")),
            now + 2,
        )
        .await;
        awake(&f).await;
        assert_eq!(runs_dry(&f, now + 3).await, ["new"], "asleep: {asleep}");
        f.close().await;
    }
}
