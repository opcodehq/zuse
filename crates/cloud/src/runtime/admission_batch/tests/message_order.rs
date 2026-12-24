//! The order of a conversation is the server's alone: its messages run, or
//! join the running turn, in the order they were typed. Real PG under the
//! restricted role.
use super::asset_release::{Fixture, SESSION, WS, access, execute};
use super::message_record::{attempt, idle, progress, queue, sealed, send, shown, stored};
use super::steer_settings::{names_its_turn, runs, settings, submit};
use super::*;
use crate::runtime::messages::{NewMessage, Origin};
use zuse_protocol::cloud_task_commands::{self as w, ExecutionState as E};
use zuse_protocol::messages::{Act, MessageState as S};

const JOIN: &str = "join-turn";
const AFTER: &str = "queue";

fn fixed() -> Option<Value> {
    Some(settings("codex", "fixture"))
}
/// Everything that can be sent now is.
async fn drained(f: &Fixture, now: i64) {
    for _ in 0..8 {
        f.control.work_task_drain_for(WS, now).await.unwrap();
    }
}
/// What was sent to the computer since the launch, in that order: `run m1`,
/// `steer m2`.
async fn sent(f: &Fixture) -> Vec<String> {
    sqlx::query_scalar("SELECT replace(c.envelope->>'kind','zuse.session.','')||' '||e.message_id FROM zuse_rust_mailbox_commands c JOIN zuse_rust_task_command_execution e USING(workspace_id,command_id) WHERE c.workspace_id=$1 AND e.message_id IS NOT NULL AND c.command_id NOT LIKE 'launch:%' ORDER BY c.workspace_sequence")
        .bind(WS).fetch_all(&f.application).await.unwrap()
}
async fn waiting(f: &Fixture) -> Vec<String> {
    sqlx::query_scalar("SELECT message_id FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND state='queued' ORDER BY position,queue_id")
        .bind(WS).fetch_all(&f.application).await.unwrap()
}
async fn command(f: &Fixture, message: &str) -> String {
    let row = stored(f, message).await;
    let command = row["claimed_command_id"].as_str();
    command
        .unwrap_or_else(|| panic!("{message} was not sent"))
        .to_owned()
}
/// `turn` and the messages that joined it (the computer has taken none of
/// them yet) end.
async fn ends(f: &Fixture, turn: &str, joined: &[&str], now: i64) {
    for message in joined {
        let steer = command(f, message).await;
        execute(&f.control, &steer, &[E::Starting, E::Completed], now).await;
    }
    let turn = command(f, turn).await;
    progress(f, &turn, 4, E::Completed, None, now)
        .await
        .unwrap();
}
async fn act(f: &Fixture, message: &str, verb: &str, now: i64) -> S {
    let act: Act = serde_json::from_value(json!({"verb":verb})).unwrap();
    let done = f
        .control
        .message_act(WS, &access(), SESSION, message, &act, now)
        .await;
    done.unwrap_or_else(|refused| panic!("{verb} {message}: {}", refused.code))
        .state
}
/// A message the server sends for someone who is not in an app.
async fn from(f: &Fixture, origin: Origin, id: &str, now: i64) {
    let message = NewMessage {
        session: SESSION.into(),
        command: format!("c:{id}"),
        id: id.into(),
        input: w::Input::text(id.into()),
        origin,
    };
    f.control
        .accept_message(WS, &access(), message, now)
        .await
        .unwrap();
}

/// As it happened on 2026-12-24: messages sent to join, quickly one after
/// the other. The turn takes seconds to tell its id, and nothing can join it
/// before. The early ones waited for its end while a later one joined.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn messages_sent_to_join_a_turn_join_it_in_order_as_soon_as_it_has_an_id() {
    let f = idle().await;
    let now = f.now;
    submit(&f, "c1", "run", fixed(), now).await;
    // Accepted before the turn starts, while it starts, and while it runs
    // without an id.
    submit(&f, "c2", JOIN, fixed(), now + 1).await;
    execute(&f.control, "send:c1", &[E::Starting], now + 2).await;
    submit(&f, "c3", JOIN, fixed(), now + 2).await;
    progress(&f, "send:c1", 2, E::Running, None, now + 3)
        .await
        .unwrap();
    submit(&f, "c4", JOIN, fixed(), now + 3).await;
    drained(&f, now + 4).await;
    assert_eq!(sent(&f).await, ["run c1"]);
    assert_eq!(waiting(&f).await, ["c2", "c3", "c4"]);
    assert_eq!(
        shown(&f, "c2").await,
        (S::Held, Some("turn-running".into()))
    );

    // The turn tells its id. A message typed before the server has looked
    // at the ones that wait does not pass them.
    names_its_turn(&f, "send:c1", now + 5).await;
    let c5 = submit(&f, "c5", JOIN, fixed(), now + 5).await;
    assert_eq!(c5.state, S::Held, "it is behind c2");
    drained(&f, now + 5).await;
    let all = ["run c1", "steer c2", "steer c3", "steer c4", "steer c5"];
    assert_eq!(sent(&f).await, all, "none waits for the turn's end");
    assert!(waiting(&f).await.is_empty());
    for message in ["c2", "c5"] {
        let steer = sealed(&f, &command(&f, message).await).await;
        assert_eq!(steer["basedOn"]["turnId"], "turn-of-send:c1");
    }
    // With nobody waiting the next one joins at once.
    let c6 = submit(&f, "c6", JOIN, fixed(), now + 6).await;
    assert_ne!(c6.state, S::Held);
    assert_eq!(sent(&f).await.last().unwrap(), "steer c6");
    f.close().await;
}

/// The turn ends before it told its id: the first message that was to join
/// it is the next turn, and the ones behind it join that one.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_turn_that_ends_without_an_id_is_followed_by_the_first_message_that_was_to_join_it() {
    let f = idle().await;
    let now = f.now;
    submit(&f, "m1", "run", fixed(), now).await;
    execute(&f.control, "send:m1", &[E::Starting], now).await;
    submit(&f, "m2", JOIN, fixed(), now + 1).await;
    submit(&f, "m3", JOIN, fixed(), now + 1).await;
    progress(&f, "send:m1", 2, E::Completed, None, now + 2)
        .await
        .unwrap();
    // Between the turn's end and the server's next look.
    submit(&f, "m4", "run", fixed(), now + 2).await;
    submit(&f, "m5", JOIN, fixed(), now + 2).await;
    drained(&f, now + 3).await;
    assert_eq!(sent(&f).await, ["run m1", "run m2"]);
    assert_eq!(waiting(&f).await, ["m3", "m4", "m5"]);
    runs(&f, "m2:1", now + 4).await;
    drained(&f, now + 4).await;
    // m4 was sent to run by itself, so m5 waits behind it.
    assert_eq!(sent(&f).await, ["run m1", "run m2", "steer m3"]);
    ends(&f, "m2", &["m3"], now + 5).await;
    drained(&f, now + 5).await;
    assert_eq!(sent(&f).await.last().unwrap(), "run m4");
    runs(&f, "m4:1", now + 6).await;
    drained(&f, now + 6).await;
    assert_eq!(sent(&f).await.last().unwrap(), "steer m5");
    f.close().await;
}

/// A message sent to run after the turn waits for its end, and nothing typed
/// behind it passes it, however it was sent. Only a person's Send now does.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn nothing_passes_a_message_that_is_to_run_after_the_turn_but_send_now() {
    let f = idle().await;
    let now = f.now;
    submit(&f, "m1", "run", fixed(), now).await;
    runs(&f, "send:m1", now).await;
    submit(&f, "after", AFTER, fixed(), now + 1).await;
    for (id, intent, named) in [
        ("join", JOIN, fixed()),
        ("run", "run", fixed()),
        ("plain", "run", None),
        ("now", JOIN, fixed()),
    ] {
        let held = submit(&f, id, intent, named, now + 2).await;
        assert_eq!(held.state, S::Held, "{id}");
    }
    // The released app: a steer, and the steer it asks for by itself after
    // it queued a message.
    let steer = json!({"commandId":"old","sessionId":SESSION,"action":{"type":"submit","messageId":"old","payload":{"kind":"steer","messageId":"old","prompt":"old"}}});
    let kept = send(&f, serde_json::from_value(steer).unwrap(), now + 3).await;
    let kept = kept.unwrap();
    assert_eq!(
        (&kept["state"], &kept["queuedItemId"]),
        (&json!("queued"), &json!("old"))
    );
    send(&f, queue("old-2", "old-2"), now + 3).await.unwrap();
    let steer = json!({"commandId":"steer-old-2","sessionId":SESSION,"wake":"preserve-sleep","action":{"type":"steer-now","queueId":"old-2","revision":1}});
    let kept = send(&f, serde_json::from_value(steer).unwrap(), now + 3).await;
    assert_eq!(kept.unwrap()["state"], "queued", "kept, not refused");
    drained(&f, now + 4).await;
    assert_eq!(sent(&f).await, ["run m1"]);
    let order = ["after", "join", "run", "plain", "now", "old", "old-2"];
    assert_eq!(waiting(&f).await, order);
    for (message, joins) in [
        ("after", false),
        ("join", true),
        ("plain", false),
        ("old", true),
        ("old-2", true),
    ] {
        assert_eq!(stored(&f, message).await["joins_turn"], joins, "{message}");
    }

    assert_ne!(act(&f, "now", JOIN, now + 5).await, S::Held);
    assert_eq!(sent(&f).await, ["run m1", "steer now"]);

    // One after the other, each with what may join it.
    ends(&f, "m1", &["now"], now + 6).await;
    drained(&f, now + 6).await;
    assert_eq!(sent(&f).await.last().unwrap(), "run after");
    runs(&f, "after:1", now + 7).await;
    drained(&f, now + 7).await;
    assert_eq!(sent(&f).await.last().unwrap(), "steer join");
    assert_eq!(waiting(&f).await, ["run", "plain", "old", "old-2"]);
    ends(&f, "after", &["join"], now + 8).await;
    drained(&f, now + 8).await;
    runs(&f, "run:1", now + 9).await;
    drained(&f, now + 9).await;
    assert_eq!(waiting(&f).await, ["plain", "old", "old-2"]);
    ends(&f, "run", &[], now + 10).await;
    drained(&f, now + 10).await;
    runs(&f, "plain:1", now + 11).await;
    drained(&f, now + 11).await;
    assert!(waiting(&f).await.is_empty());
    let all = sent(&f).await;
    assert_eq!(
        all[4..],
        ["run run", "run plain", "steer old", "steer old-2"]
    );
    f.close().await;
}

/// Send now before the turn has an id: the message is the first of those
/// that wait and joins as soon as it can, by the act and by a released app.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn send_now_before_the_turn_has_an_id_joins_as_soon_as_it_has() {
    let f = idle().await;
    for (round, old) in [false, true].into_iter().enumerate() {
        let now = f.now + 1000 * (round as i64 + 1);
        let id = |name: &str| format!("{name}-{round}");
        let (turn, first, second) = (id("turn"), id("first"), id("second"));
        submit(&f, &turn, "run", fixed(), now).await;
        let run = format!("send:{turn}");
        execute(&f.control, &run, &[E::Starting, E::Running], now).await;
        submit(&f, &first, AFTER, fixed(), now + 1).await;
        submit(&f, &second, AFTER, fixed(), now + 1).await;
        if old {
            let steer = json!({"commandId":format!("old-{round}"),"sessionId":SESSION,"wake":"preserve-sleep","action":{"type":"steer-now","explicit":true,"queueId":second,"revision":1}});
            let kept = send(&f, serde_json::from_value(steer).unwrap(), now + 2).await;
            assert_eq!(kept.unwrap()["state"], "queued");
        } else {
            assert_eq!(act(&f, &second, JOIN, now + 2).await, S::Held);
        }
        assert_eq!(waiting(&f).await, [second.clone(), first.clone()]);
        names_its_turn(&f, &run, now + 3).await;
        drained(&f, now + 3).await;
        assert_eq!(sent(&f).await.last().unwrap(), &format!("steer {second}"));
        assert_eq!(waiting(&f).await, [first.clone()]);
        ends(&f, &turn, &[&second], now + 4).await;
        drained(&f, now + 4).await;
        runs(&f, &command(&f, &first).await, now + 5).await;
        ends(&f, &first, &[], now + 6).await;
    }
    f.close().await;
}

/// A message is on its way into a turn when that turn ends. The computer
/// then runs it by itself, so until the computer has said what became of it
/// nothing else is sent: two messages once shared one turn that way.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn nothing_is_released_beside_a_message_on_its_way_into_a_turn_that_ended() {
    let f = idle().await;
    let now = f.now;
    submit(&f, "m1", "run", fixed(), now).await;
    runs(&f, "send:m1", now).await;
    submit(&f, "joins", JOIN, fixed(), now + 1).await;
    submit(&f, "next", AFTER, fixed(), now + 1).await;
    progress(&f, "send:m1", 4, E::Completed, None, now + 2)
        .await
        .unwrap();
    drained(&f, now + 2).await;
    assert_eq!(sent(&f).await, ["run m1", "steer joins"]);
    assert_eq!(act(&f, "next", "cancel", now + 3).await, S::Cancelled);
    // Nobody waits now, and it is still not beside it.
    let run = submit(&f, "run", "run", fixed(), now + 3).await;
    assert_eq!(run.state, S::Held);
    submit(&f, "joins-too", JOIN, fixed(), now + 3).await;
    drained(&f, now + 3).await;
    assert_eq!(sent(&f).await, ["run m1", "steer joins"]);
    // It became a turn of its own.
    runs(&f, "send:joins", now + 4).await;
    drained(&f, now + 4).await;
    assert_eq!(waiting(&f).await, ["run", "joins-too"]);
    ends(&f, "joins", &[], now + 5).await;
    drained(&f, now + 5).await;
    assert_eq!(sent(&f).await.last().unwrap(), "run run");
    f.close().await;
}

/// Accepted in the very moment the turn's end is recorded, from two
/// connections, while two passes release what waits: the one that waited
/// goes first every time, and nobody is told that a sender lost access.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn messages_accepted_as_a_turn_ends_never_pass_the_one_that_waits() {
    let f = idle().await;
    for round in 0..25 {
        let now = f.now + 100 * (round + 1);
        let id = |name: &str| format!("{name}-{round}");
        let (turn, first, a, b) = (id("turn"), id("first"), id("a"), id("b"));
        let run = format!("send:{turn}");
        submit(&f, &turn, "run", fixed(), now).await;
        runs(&f, &run, now).await;
        submit(&f, &first, AFTER, fixed(), now + 1).await;
        drained(&f, now + 1).await;
        let before = sent(&f).await.len();
        let pass = || async {
            for _ in 0..3 {
                f.control.work_task_drain_for(WS, now + 2).await.unwrap();
            }
        };
        let ended = async {
            progress(&f, &run, 4, E::Completed, None, now + 2)
                .await
                .unwrap();
        };
        tokio::join!(
            ended,
            submit(&f, &a, "run", fixed(), now + 2),
            submit(&f, &b, JOIN, fixed(), now + 2),
            pass(),
            pass(),
        );
        for message in [&first, &a, &b] {
            let held = stored(&f, message).await["held_reason"].clone();
            assert_eq!(held, Value::Null, "round {round}: {message}");
        }
        // The computer runs them, one after the other.
        for step in 0..6 {
            let now = now + 3 + step;
            drained(&f, now).await;
            let open: Vec<String> = sqlx::query_scalar("SELECT e.command_id FROM zuse_rust_task_command_execution e JOIN zuse_rust_mailbox_commands c USING(workspace_id,command_id) WHERE e.workspace_id=$1 AND e.state='queued' ORDER BY c.workspace_sequence")
                .bind(WS).fetch_all(&f.application).await.unwrap();
            let Some(next) = open.first() else { break };
            execute(&f.control, next, &[E::Starting, E::Completed], now).await;
        }
        assert!(waiting(&f).await.is_empty(), "round {round}");
        let ran = sent(&f).await[before..].to_vec();
        assert_eq!(ran.len(), 3, "round {round}: {ran:?}");
        assert_eq!(ran[0], format!("run {first}"), "round {round}: {ran:?}");
    }
    f.close().await;
}

/// After a Stop the queue waits. What the person types next is what they
/// want now: it goes first however it was sent, and the older ones follow in
/// their order. A second one typed then is behind them.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn the_message_after_a_stop_goes_first_and_the_queue_follows_in_its_order() {
    let f = idle().await;
    for (round, (intent, named)) in [
        ("run", fixed()),
        ("run", None),
        (JOIN, fixed()),
        (AFTER, fixed()),
    ]
    .into_iter()
    .enumerate()
    {
        let now = f.now + 1000 * (round as i64 + 1);
        let id = |name: &str| format!("{name}-{round}");
        let run = format!("send:{}", id("turn"));
        submit(&f, &id("turn"), "run", fixed(), now).await;
        runs(&f, &run, now).await;
        submit(&f, &id("old1"), AFTER, fixed(), now + 1).await;
        submit(&f, &id("old2"), AFTER, fixed(), now + 1).await;
        let pause = json!({"commandId":format!("pause-{round}"),"sessionId":SESSION,"action":{"type":"pause-queue","paused":true}});
        send(&f, serde_json::from_value(pause).unwrap(), now + 2)
            .await
            .unwrap();
        progress(&f, &run, 4, E::Cancelled, None, now + 2)
            .await
            .unwrap();
        drained(&f, now + 2).await;
        let before = sent(&f).await.len();
        assert_eq!(waiting(&f).await, [id("old1"), id("old2")]);

        submit(&f, &id("new"), intent, named, now + 3).await;
        submit(&f, &id("second"), "run", fixed(), now + 3).await;
        for step in 0..4 {
            let now = now + 4 + step;
            drained(&f, now).await;
            let last = sent(&f).await.last().unwrap().replace("run ", "");
            let command = command(&f, &last).await;
            execute(&f.control, &command, &[E::Starting, E::Completed], now).await;
        }
        let order = ["new", "old1", "old2", "second"].map(|name| format!("run {}", id(name)));
        assert_eq!(sent(&f).await[before..], order, "{intent}");
    }
    f.close().await;
}

/// What came from a chat app, a pull request or a thread waits for the
/// turn's end in its own order and holds up nobody who types in an app.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_message_nobody_typed_in_an_app_does_not_hold_up_a_typed_one() {
    let f = idle().await;
    let now = f.now;
    submit(&f, "m1", "run", fixed(), now).await;
    execute(&f.control, "send:m1", &[E::Starting, E::Running], now).await;
    from(&f, Origin::Chat, "slack", now + 1).await;
    from(&f, Origin::Report, "report", now + 1).await;
    submit(&f, "early", JOIN, fixed(), now + 2).await;
    from(&f, Origin::PullRequest, "review", now + 2).await;
    names_its_turn(&f, "send:m1", now + 3).await;
    drained(&f, now + 3).await;
    submit(&f, "typed", JOIN, fixed(), now + 4).await;
    assert_eq!(sent(&f).await, ["run m1", "steer early", "steer typed"]);
    let mut now = now + 5;
    ends(&f, "m1", &["early", "typed"], now).await;
    for message in ["slack", "report", "review"] {
        now += 1;
        drained(&f, now).await;
        assert_eq!(sent(&f).await.last().unwrap(), &format!("run {message}"));
        runs(&f, &format!("{message}:1"), now).await;
        drained(&f, now).await;
        ends(&f, message, &[], now).await;
    }
    f.close().await;
}

/// A message that is taken away, or that failed and is dismissed, holds up
/// nobody.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_cancelled_failed_or_dismissed_message_does_not_hold_up_the_next() {
    let f = idle().await;
    let now = f.now;
    submit(&f, "m1", "run", fixed(), now).await;
    runs(&f, "send:m1", now).await;
    for id in ["cancelled", "fails", "dismissed", "last"] {
        submit(&f, id, AFTER, fixed(), now + 1).await;
    }
    assert_eq!(act(&f, "cancelled", "cancel", now + 2).await, S::Cancelled);
    ends(&f, "m1", &[], now + 3).await;
    let mut now = now + 3;
    for id in ["fails", "dismissed"] {
        now += 1;
        drained(&f, now).await;
        let command = format!("{id}:1");
        assert_eq!(sent(&f).await.last().unwrap(), &format!("run {id}"));
        execute(&f.control, &command, &[E::Starting, E::Running], now).await;
        progress(&f, &command, 3, E::Failed, Some("agent_failed"), now)
            .await
            .unwrap();
        if id == "dismissed" {
            act(&f, id, "dismiss", now).await;
        }
    }
    drained(&f, now + 1).await;
    assert_eq!(attempt(&f, "last:1").await["state"], "queued");
    f.close().await;
}
