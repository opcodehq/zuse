//! The order of a conversation is the server's alone: its messages run, or
//! join the running turn, in the order they were typed. Real PG under the
//! restricted role.
use super::asset_release::{Fixture, SESSION, WS, access, execute};
use super::message_record::{
    attempt, awake, idle, lease, progress, queue, record, restarted, says, sealed, send, shown,
    sleep, stored,
};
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
pub(super) async fn act(f: &Fixture, message: &str, verb: &str, now: i64) -> S {
    let act: Act = serde_json::from_value(json!({"verb":verb})).unwrap();
    let done = f
        .control
        .message_act(WS, &access(), SESSION, message, &act, now)
        .await;
    done.unwrap_or_else(|refused| panic!("{verb} {message}: {}", refused.code))
        .state
}
/// A message the server sends for someone who is not in an app.
pub(super) async fn from(f: &Fixture, origin: Origin, id: &str, now: i64) {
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

/// How far a message sent into the running turn got.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Got {
    /// Sealed; no computer was given it.
    Sealed,
    /// Handed to the computer, which never answered.
    HandedOut,
    /// The computer confirmed it has it, and says no more.
    Confirmed,
}
const GOT: [Got; 3] = [Got::Sealed, Got::HandedOut, Got::Confirmed];

/// `m1` runs, `joins` was sent into its turn and got as far as `got`, and
/// `next` waits for the turn's end. `lifecycle`: today's computer software,
/// not a released one.
async fn a_join_on_its_way(got: Got, lifecycle: bool) -> Fixture {
    let mut f = idle().await;
    std::sync::Arc::get_mut(&mut f.control)
        .unwrap()
        .creation_accounts = vec!["user-test".to_owned()].into();
    restarted(&f, 1, lifecycle).await;
    awake(&f).await;
    let now = f.now;
    submit(&f, "m1", "run", fixed(), now).await;
    runs(&f, "send:m1", now).await;
    submit(&f, "joins", JOIN, fixed(), now + 1).await;
    submit(&f, "next", AFTER, fixed(), now + 1).await;
    match got {
        Got::Sealed => {}
        Got::HandedOut => assert_eq!(lease(&f, now + 1).await.len(), 1),
        Got::Confirmed => execute(&f.control, "send:joins", &[], now + 1).await,
    }
    assert_eq!(attempt(&f, "send:joins").await["state"], "queued");
    f
}
/// The computer that is there now does all it is given, and all that waits
/// is sent: what it was given, in that order, each message once.
pub(super) async fn runs_dry(f: &Fixture, mut now: i64) -> Vec<String> {
    let mut ran = vec![];
    for _ in 0..6 {
        now += 1;
        drained(f, now).await;
        for leased in lease(f, now).await {
            let command = leased.command.command_id.clone();
            confirms(f, leased, now).await;
            for (revision, state) in [(1, E::Starting), (2, E::Running), (3, E::Completed)] {
                progress(f, &command, revision, state, None, now)
                    .await
                    .unwrap();
            }
            let row = attempt(f, &command).await;
            ran.push(row["message_id"].as_str().unwrap().to_owned());
        }
    }
    ran
}

/// MSG-40: the computer's program dies with a message on its way into the
/// turn. The computer is put to sleep three minutes after the program could
/// last have been alive (its credential, 15 minutes at most), and wakes for
/// the message: it runs, and the one behind it after it.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_join_whose_computer_died_runs_once_the_computer_is_back() {
    use crate::runtime::lifecycle::backstop::LOST_RUNTIME_GRACE_MS;
    for got in GOT {
        let f = a_join_on_its_way(got, true).await;
        let dead = f.now + 900_000;
        sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{runtimeCredentialExpiresAtMs}',to_jsonb($2::bigint)) WHERE workspace_id=$1")
            .bind(WS).bind(dead).execute(&f.pool).await.unwrap();
        let later = dead + LOST_RUNTIME_GRACE_MS;
        assert!(!f.control.backstop_sleep_once(later - 1).await.unwrap());
        assert!(
            f.control.backstop_sleep_once(later).await.unwrap(),
            "{got:?}"
        );
        let pause: String = sqlx::query_scalar("SELECT operation_id FROM zuse_rust_lifecycle_operations WHERE workspace_id=$1 AND action='pause' ORDER BY created_at DESC LIMIT 1")
            .bind(WS).fetch_one(&f.pool).await.unwrap();
        sleep(&f, &pause, "paused").await;
        let mut tx = f.pool.begin().await.unwrap();
        let woke = f
            .control
            .wake_when_paused_tx(&mut tx, WS, &pause, later + 1)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert!(woke, "{got:?}: it wakes for the message at once");
        assert_eq!(shown(&f, "m1").await.0, S::Interrupted, "{got:?}");

        restarted(&f, 2, true).await;
        awake(&f).await;
        sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{runtimeCredentialExpiresAtMs}',to_jsonb($2::bigint)) WHERE workspace_id=$1")
            .bind(WS).bind(later + 900_000).execute(&f.pool).await.unwrap();
        assert_eq!(runs_dry(&f, later + 2).await, ["joins", "next"], "{got:?}");
        f.close().await;
    }
}

/// MSG-40: the computer is replaced, or started again, with a message on its
/// way into the turn. The computer that is there now runs it; where nobody
/// knows whether the last one did, it ends with Retry. Either way the one
/// behind it goes on at once.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_join_whose_computer_was_replaced_runs_or_ends_and_holds_up_nobody() {
    for got in GOT {
        // The same disk and today's software: it still has what it confirmed.
        let f = a_join_on_its_way(got, true).await;
        restarted(&f, 2, true).await;
        let now = f.now + 2;
        if got == Got::Confirmed {
            assert!(lease(&f, now).await.is_empty(), "it has it already");
            for (revision, state) in [(1, E::Starting), (2, E::Running), (3, E::Completed)] {
                let report = says(&f, "send:joins", revision, state, None, Some(false), now);
                report.await.unwrap();
            }
            assert_eq!(runs_dry(&f, now).await, ["next"]);
        } else {
            assert_eq!(runs_dry(&f, now).await, ["joins", "next"], "{got:?}");
        }
        assert_eq!(shown(&f, "joins").await.0, S::Finished, "{got:?}");
        f.close().await;

        // Released software, before and after.
        let f = a_join_on_its_way(got, false).await;
        restarted(&f, 2, false).await;
        let ran = runs_dry(&f, f.now + 2).await;
        if got == Got::Sealed {
            assert_eq!(ran, ["joins", "next"]);
        } else {
            assert_eq!(ran, ["next"], "{got:?}");
            let (state, _) = shown(&f, "joins").await;
            assert_eq!(state, S::Interrupted, "{got:?}");
            let record = super::message_record::record(&f, "joins").await;
            assert!(record.can_retry && record.notice_open, "{got:?}");
        }
        f.close().await;
    }
}

/// `m1` runs, the computer took `alpha` and `bravo` into its turn but its agent
/// has not read them, and `charlie`, sent last, has not left the server.
/// `lifecycle` as in [`a_join_on_its_way`].
async fn two_taken_and_one_sent_after(lifecycle: bool) -> Fixture {
    let mut f = idle().await;
    std::sync::Arc::get_mut(&mut f.control)
        .unwrap()
        .creation_accounts = vec!["user-test".to_owned()].into();
    restarted(&f, 1, lifecycle).await;
    awake(&f).await;
    let now = f.now;
    submit(&f, "m1", "run", fixed(), now).await;
    runs(&f, "send:m1", now).await;
    for (at, message) in [(1, "alpha"), (2, "bravo")] {
        submit(&f, message, JOIN, fixed(), now + at).await;
        let command = format!("send:{message}");
        execute(&f.control, &command, &[], now + at).await;
        // Released software does not say whether its agent acted.
        let acted = lifecycle.then_some(false);
        says(&f, &command, 1, E::Starting, None, acted, now + at)
            .await
            .unwrap();
    }
    submit(&f, "charlie", JOIN, fixed(), now + 3).await;
    assert_eq!(attempt(&f, "send:charlie").await["state"], "queued");
    f
}

/// MSG-57, as two tests found it on 2026-12-24. The computer's program was
/// killed, starts again, and says that all it had is lost, and only then asks
/// for work. Or the computer was put to sleep during the task, and says it
/// before it sleeps. What was sent after the two that run again is not handed
/// out before them. When they end with Retry instead, it goes on alone.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn what_was_sent_after_a_lost_message_is_not_handed_out_before_it() {
    let killed = (E::OutcomeUnknown, "runtime-process-lost");
    let slept = (E::Cancelled, "turn-interrupted");
    for (task, code) in [(killed, killed.1), (slept, "runtime_lost")] {
        for (acted, order) in [
            (false, &["alpha", "bravo", "charlie"][..]),
            (true, &["charlie"][..]),
        ] {
            let f = two_taken_and_one_sent_after(true).await;
            let now = f.now + 4;
            progress(&f, "send:m1", 4, task.0, Some(task.1), now)
                .await
                .unwrap();
            for command in ["send:alpha", "send:bravo"] {
                let end = E::OutcomeUnknown;
                says(&f, command, 2, end, Some(code), Some(acted), now)
                    .await
                    .unwrap();
                drained(&f, now).await;
            }
            let ran = runs_dry(&f, now + 1).await;
            assert_eq!(ran, order, "{code}, acted: {acted}");
            for message in ["alpha", "bravo"] {
                let record = super::message_record::record(&f, message).await;
                assert_eq!(record.can_retry, acted, "{code}, {message}");
            }
            assert_eq!(shown(&f, "charlie").await.0, S::Finished);
            assert_eq!(open(&f).await, 0, "nothing keeps the chat busy");
            f.close().await;
        }
    }
}

/// MSG-57 holds nothing up: a computer that asks for work and never says what
/// became of the two (its reports are refused, or its software is older) is
/// given what was sent after them, as before.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_computer_that_never_says_what_it_lost_still_gets_work() {
    for lifecycle in [true, false] {
        for generation in [1, 2] {
            let f = two_taken_and_one_sent_after(lifecycle).await;
            restarted(&f, generation, lifecycle).await;
            let given = lease(&f, f.now + 4).await;
            let given: Vec<_> = given.iter().map(|it| &it.command.command_id).collect();
            assert_eq!(given, ["send:charlie"], "{lifecycle}, {generation}");
            f.close().await;
        }
    }
}

/// MSG-57: the computer does not come back. Three minutes after its program
/// could last have been alive the three wait in their order, on no computer,
/// and the next start runs them in it. Of released software nobody knows
/// what it did with the two: they end with Retry, and the third runs.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn what_a_dead_computer_had_and_what_was_sent_after_it_wait_in_their_order() {
    use crate::runtime::lifecycle::backstop::LOST_RUNTIME_GRACE_MS;
    let expires = "UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{runtimeCredentialExpiresAtMs}',to_jsonb($2::bigint)) WHERE workspace_id=$1";
    for (lifecycle, order) in [
        (true, &["alpha", "bravo", "charlie"][..]),
        (false, &["charlie"][..]),
    ] {
        let f = two_taken_and_one_sent_after(lifecycle).await;
        let dead = f.now + 900_000;
        let later = dead + LOST_RUNTIME_GRACE_MS;
        let died = sqlx::query(expires).bind(WS).bind(dead);
        died.execute(&f.pool).await.unwrap();
        assert!(f.control.backstop_sleep_once(later).await.unwrap());
        if lifecycle {
            assert_eq!(waiting(&f).await, order);
        }
        let pause: String = sqlx::query_scalar("SELECT operation_id FROM zuse_rust_lifecycle_operations WHERE workspace_id=$1 AND action='pause' ORDER BY created_at DESC LIMIT 1")
            .bind(WS).fetch_one(&f.pool).await.unwrap();
        sleep(&f, &pause, "paused").await;
        let mut tx = f.pool.begin().await.unwrap();
        f.control
            .wake_when_paused_tx(&mut tx, WS, &pause, later + 1)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        restarted(&f, 2, lifecycle).await;
        awake(&f).await;
        let back = sqlx::query(expires).bind(WS).bind(later + 900_000);
        back.execute(&f.pool).await.unwrap();
        let ran = runs_dry(&f, later + 2).await;
        assert_eq!(ran, order, "lifecycle: {lifecycle}");
        f.close().await;
    }
}

/// The computer answers for one command it was given.
async fn confirms(f: &Fixture, leased: zuse_protocol::cloud_commands::RuntimeLease, now: i64) {
    let ack = zuse_protocol::cloud_commands::RuntimeAcknowledgment {
        command_id: leased.command.command_id,
        lease_token: leased.lease_token,
        fingerprint: leased.command.fingerprint,
        state: zuse_protocol::cloud_commands::AcknowledgmentState::Applied,
        category: None,
        result_iv: None,
        result_ciphertext: None,
    };
    f.control
        .command_ack(WS, "runtime-fixture", &ack, now)
        .await
        .unwrap();
}
/// The computer carries out the Stop and says so; with `turn`, it first says
/// that the turn was cut off.
async fn stopped(f: &Fixture, turn: Option<&str>, now: i64) {
    execute(&f.control, "stop", &[], now).await;
    if let Some(turn) = turn {
        cut_off(f, turn, now).await;
    }
    for (revision, state) in [(1, E::Starting), (2, E::Completed)] {
        progress(f, "stop", revision, state, None, now)
            .await
            .unwrap();
    }
}
async fn cut_off(f: &Fixture, turn: &str, now: i64) {
    progress(f, turn, 4, E::Cancelled, Some("turn-interrupted"), now)
        .await
        .unwrap();
}
/// Messages that keep the conversation, and its computer, busy.
async fn open(f: &Fixture) -> i64 {
    super::message_record::count(f, "SELECT count(*) FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND state IN ('queued','starting','running','waiting-input')").await
}
/// Stopped before its agent read it, and offered again.
async fn ended_by_the_stop(f: &Fixture, message: &str, case: &str) {
    let record = super::message_record::record(f, message).await;
    assert_eq!(record.state, S::Interrupted, "{case}");
    assert!(record.can_retry && record.notice_open, "{case}");
    assert_eq!(record.outcome_code.as_deref(), Some("stopped"), "{case}");
}

/// MSG-43, as it happened on 2026-12-24 in ordinary use: a turn, a second
/// message for it seconds later, and a Stop. The computer has the message and
/// drops it with the turn. Released software never says so, and the chat
/// stood still for good. The computer's word that the Stop is done and the
/// turn over is enough: the message ends with Retry, at once, and what the
/// person typed right after the Stop runs, then what waited.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_stop_ends_what_was_on_its_way_and_the_chat_goes_on() {
    for confirmed in [false, true] {
        for says_so in [false, true] {
            for turn_first in [true, false] {
                let case = format!(
                    "confirmed: {confirmed}, says so: {says_so}, turn's end first: {turn_first}"
                );
                let f = a_join_on_its_way(Got::Sealed, says_so).await;
                let now = f.now + 2;
                let mut leased = lease(&f, now).await;
                assert_eq!(leased.len(), 1, "{case}");
                let leased = leased.remove(0);
                let mut later = None;
                if confirmed {
                    confirms(&f, leased, now).await;
                    progress(&f, "send:joins", 1, E::Starting, None, now)
                        .await
                        .unwrap();
                } else {
                    later = Some(leased);
                }
                stop(&f, "stop", "made-up", now).await;
                submit(&f, "typed", JOIN, fixed(), now + 1).await;
                assert_eq!(waiting(&f).await, ["typed", "next"], "{case}");
                if let Some(leased) = later {
                    confirms(&f, leased, now + 1).await;
                }
                if turn_first {
                    stopped(&f, Some("send:m1"), now + 2).await;
                } else {
                    stopped(&f, None, now + 2).await;
                    assert_eq!(open(&f).await, 2, "{case}: the turn is not over");
                    cut_off(&f, "send:m1", now + 2).await;
                }
                if says_so {
                    let state = if confirmed { 2 } else { 1 };
                    let code = Some("turn-interrupted");
                    progress(&f, "send:joins", state, E::Cancelled, code, now + 2)
                        .await
                        .unwrap();
                }
                ended_by_the_stop(&f, "joins", &case).await;
                assert_eq!(open(&f).await, 0, "{case}: nothing keeps it busy");
                assert_eq!(runs_dry(&f, now + 3).await, ["typed", "next"], "{case}");
                f.close().await;
            }
        }
    }
}

/// MSG-43 from a released app, which sends both as a steer of its own.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_released_apps_stop_ends_its_steer_and_the_chat_goes_on() {
    let f = idle().await;
    let now = f.now;
    let steer = |id: &str| {
        let steer = json!({"commandId":format!("send:{id}"),"sessionId":SESSION,"action":{"type":"submit","messageId":id,"payload":{"kind":"steer","messageId":id,"prompt":id}}});
        serde_json::from_value::<w::Request>(steer).unwrap()
    };
    submit(&f, "m1", "run", fixed(), now).await;
    runs(&f, "send:m1", now).await;
    send(&f, steer("joins"), now + 1).await.unwrap();
    assert_eq!(stored(&f, "joins").await["joins_turn"], false);
    execute(&f.control, "send:joins", &[E::Starting], now + 1).await;
    stop(&f, "stop", "made-up", now + 2).await;
    let kept = send(&f, steer("typed"), now + 2).await.unwrap();
    assert_eq!(kept["state"], "queued", "the turn is being stopped");
    stopped(&f, Some("send:m1"), now + 3).await;
    ended_by_the_stop(&f, "joins", "released app").await;
    assert_eq!(runs_dry(&f, now + 3).await, ["typed"]);
    send(&f, steer("later"), now + 60).await.unwrap();
    assert_eq!(runs_dry(&f, now + 60).await, ["later"]);
    f.close().await;
}

/// MSG-43: a message that no computer has yet when the Stop is pressed is
/// taken back. It waits like the others, so it neither runs before the
/// message typed after the Stop nor holds the Stop up, and it runs after it.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_stop_takes_back_what_no_computer_has_yet() {
    for lifecycle in [false, true] {
        let f = a_join_on_its_way(Got::Sealed, lifecycle).await;
        let now = f.now + 2;
        submit(&f, "joins-too", JOIN, fixed(), now).await;
        assert_eq!(waiting(&f).await, ["next", "joins-too"]);
        // Two in the lane: the first one is the computer's already.
        let mut leased = lease(&f, now).await;
        confirms(&f, leased.remove(0), now).await;
        assert_eq!(act(&f, "joins-too", JOIN, now).await, S::Accepted);
        stop(&f, "stop", "made-up", now).await;
        assert_eq!(waiting(&f).await, ["joins-too", "next"], "in their order");
        let kept = super::message_record::record(&f, "joins-too").await;
        assert_eq!(kept.state, S::Held);
        assert!(!kept.notice_open);
        submit(&f, "typed", "run", fixed(), now + 1).await;
        assert_eq!(waiting(&f).await, ["typed", "joins-too", "next"]);
        // The Stop is the next thing the computer is given.
        stopped(&f, Some("send:m1"), now + 2).await;
        drained(&f, now + 2).await;
        assert_eq!(sent(&f).await.last().unwrap(), "run typed");
        // What the computer never saw it is given as it was sent.
        runs(&f, "typed:1", now + 3).await;
        drained(&f, now + 3).await;
        let again = sealed(&f, &command(&f, "joins-too").await).await;
        assert_eq!(again["payload"]["messageId"], "joins-too");
        assert_eq!(again["payload"]["kind"], "steer");
        assert_ne!(again["runtimeBinding"]["cutOff"], true);
        f.close().await;
    }
}

/// MSG-43: released software runs a message it got after its Stop had begun.
/// It says so only when it starts, and that counts: the message runs once,
/// also when a person already asked for it again.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_message_the_computer_starts_after_the_stop_counts_and_runs_once() {
    // Asked again: not at all, waiting again, and sealed again.
    for asked in 0..3 {
        let f = a_join_on_its_way(Got::Confirmed, false).await;
        let mut now = f.now + 2;
        stop(&f, "stop", "made-up", now).await;
        stopped(&f, Some("send:m1"), now).await;
        ended_by_the_stop(&f, "joins", "the Stop is done").await;
        // Its first report was still on its way: it is over all the same.
        progress(&f, "send:joins", 1, E::Starting, None, now)
            .await
            .unwrap();
        ended_by_the_stop(&f, "joins", "it only had it").await;
        if asked > 0 {
            now += 1;
            act(&f, "joins", "retry", now).await;
            if asked == 2 {
                drained(&f, now).await;
                assert_ne!(command(&f, "joins").await, "send:joins");
            }
        } else {
            submit(&f, "typed", "run", fixed(), now).await;
        }
        now += 1;
        let said = progress(&f, "send:joins", 2, E::Running, None, now)
            .await
            .unwrap();
        assert!(said["superseded"].is_null(), "asked {asked}: it counts");
        assert_eq!(shown(&f, "joins").await.0, S::Started, "asked {asked}");
        assert_eq!(command(&f, "joins").await, "send:joins");
        drained(&f, now).await;
        assert!(lease(&f, now).await.is_empty(), "nothing runs beside it");
        progress(&f, "send:joins", 3, E::Completed, None, now)
            .await
            .unwrap();
        assert_eq!(shown(&f, "joins").await.0, S::Finished, "asked {asked}");
        let after = runs_dry(&f, now).await;
        let expected: &[&str] = if asked == 0 {
            &["typed", "next"]
        } else {
            &["next"]
        };
        assert_eq!(after, expected, "asked {asked}: it ran once");
        f.close().await;
    }
}

/// MSG-43 is no rule about joins: a message sent as a turn of its own, which
/// the computer had when the Stop was pressed and never started, is over too.
/// It ends like any other, whoever says so. What the computer got after that
/// Stop is not touched.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_stop_ends_a_turn_the_computer_had_and_never_started() {
    for says_so in [false, true] {
        let mut f = idle().await;
        std::sync::Arc::get_mut(&mut f.control)
            .unwrap()
            .creation_accounts = vec!["user-test".to_owned()].into();
        let now = f.now;
        submit(&f, "m1", "run", fixed(), now).await;
        execute(&f.control, "send:m1", &[E::Starting], now).await;
        stop(&f, "stop", "made-up", now + 1).await;
        submit(&f, "typed", "run", fixed(), now + 1).await;
        assert_eq!(open(&f).await, 3, "nothing says that it is over");
        stopped(&f, says_so.then_some("send:m1"), now + 2).await;
        ended_by_the_stop(&f, "m1", &format!("says so: {says_so}")).await;
        drained(&f, now + 2).await;
        let typed = command(&f, "typed").await;
        execute(&f.control, &typed, &[E::Starting], now + 3).await;
        f.control.idle_sleep_once(now + 4).await.unwrap();
        assert_eq!(attempt(&f, &typed).await["state"], "starting");
        for (revision, state) in [(2, E::Running), (3, E::Completed)] {
            progress(&f, &typed, revision, state, None, now + 5)
                .await
                .unwrap();
        }
        assert_eq!(shown(&f, "typed").await.0, S::Finished);
        f.close().await;
    }
}

/// MSG-43: a Stop pressed for a message on its way into a turn ends that one
/// too as stopped, with Retry, whichever way the computer drops it.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_stop_pressed_for_a_message_on_its_way_ends_it_with_retry() {
    for says_so in [false, true] {
        let f = a_join_on_its_way(Got::Confirmed, says_so).await;
        let now = f.now + 2;
        let said = stop(&f, "stop", "joins", now).await;
        assert_eq!(said["interruptCommandId"], "send:joins");
        if says_so {
            let code = Some("turn-interrupted");
            progress(&f, "send:joins", 1, E::Cancelled, code, now)
                .await
                .unwrap();
        }
        stopped(&f, Some("send:m1"), now).await;
        ended_by_the_stop(&f, "joins", &format!("says so: {says_so}")).await;
        assert_eq!(open(&f).await, 0, "says so: {says_so}");
        f.close().await;
    }
}

/// MSG-43: only the Stop of its own turn ends a message on its way. One for a
/// message that was over, or one from before the message, says nothing of it.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_stop_of_something_else_ends_nothing_on_its_way() {
    let f = a_join_on_its_way(Got::Confirmed, false).await;
    let now = f.now + 2;
    // An earlier message is over; its Stop comes late.
    let launch: Option<String> = sqlx::query_scalar("SELECT message_id FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND command_id LIKE 'launch:%'")
        .bind(WS).fetch_one(&f.application).await.unwrap();
    let said = stop(&f, "stop", &launch.unwrap(), now).await;
    assert_eq!(said["noCurrentRun"], true);
    stopped(&f, None, now).await;
    progress(&f, "send:m1", 4, E::Completed, None, now)
        .await
        .unwrap();
    assert_eq!(attempt(&f, "send:joins").await["state"], "queued");
    // The computer starts it by itself, as after any turn that just ended.
    for (revision, state) in [(1, E::Starting), (2, E::Running), (3, E::Completed)] {
        progress(&f, "send:joins", revision, state, None, now)
            .await
            .unwrap();
    }
    assert_eq!(runs_dry(&f, now).await, ["next"]);
    f.close().await;
}

/// MSG-43: a chat an earlier server left standing still comes free by itself
/// when this one starts, with nobody pressing anything and no word from the
/// computer. `asleep`: also when the computer sleeps.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_chat_that_already_stands_still_comes_free_when_the_server_starts() {
    for asleep in [false, true] {
        let f = a_join_on_its_way(Got::Confirmed, false).await;
        let now = f.now + 2;
        progress(&f, "send:joins", 1, E::Starting, None, now)
            .await
            .unwrap();
        stop(&f, "stop", "made-up", now).await;
        stopped(&f, Some("send:m1"), now).await;
        submit(&f, "typed", "run", fixed(), now + 1).await;
        // As the server before this one left it.
        sqlx::query("UPDATE zuse_rust_task_command_execution SET state='starting',error_code=NULL,finished_at=NULL,notice_open=false,unknown_reviewed=false WHERE workspace_id=$1 AND command_id='send:joins'")
            .bind(WS).execute(&f.pool).await.unwrap();
        if asleep {
            sleep(&f, "slept", "paused").await;
        }
        let later = now + 60_000;
        assert!(
            f.control.idle_sleep_once(later).await.unwrap(),
            "asleep: {asleep}"
        );
        ended_by_the_stop(&f, "joins", "the server started").await;
        if !asleep {
            assert_eq!(runs_dry(&f, later).await, ["typed", "next"]);
        }
        f.close().await;
    }
}

/// A Stop pressed for `message`, as the desktop sends it.
async fn stop(f: &Fixture, command: &str, message: &str, now: i64) -> Value {
    let stop = json!({
        "commandId": command, "sessionId": SESSION,
        "action": {"type": "submit", "messageId": message, "payload": {"kind": "interrupt"}},
    });
    send(f, serde_json::from_value(stop).unwrap(), now)
        .await
        .unwrap()
}

/// MSG-47, staging 2026-12-24: Stop was pressed 0.4 seconds after sending. No
/// computer had the message, so no transcript has its text, and it was gone
/// once the chat was left. It stays, stopped, with Retry: sealed or still
/// waiting, and whether or not the Stop names it. It never runs by itself, and
/// a Retry runs it once. What is typed next runs at once.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_message_stopped_before_any_computer_had_it_stays_and_can_be_sent_again() {
    for (waits, named, lifecycle) in [
        (false, true, true),
        (false, false, true),
        (false, true, false),
        (true, true, true),
        (true, true, false),
    ] {
        let case = format!("waits: {waits}, named: {named}, lifecycle: {lifecycle}");
        let f = idle().await;
        restarted(&f, 1, lifecycle).await;
        awake(&f).await;
        let mut now = f.now;
        if waits {
            submit(&f, "before", "run", fixed(), now).await;
            runs(&f, "send:before", now).await;
        }
        let verb = if waits { AFTER } else { "run" };
        submit(&f, "early", verb, fixed(), now + 1).await;
        let sent_at = super::message_record::record(&f, "early").await.accepted_at;
        let target = if named { "early" } else { "made-up" };
        // Pressed twice, and once more for the message that is over by then.
        let said = stop(&f, "stop", target, now + 2).await;
        assert_eq!(said["noCurrentRun"], false, "{case}: it was stopped");
        assert_eq!(
            stop(&f, "stop", target, now + 2).await["noCurrentRun"],
            false
        );
        let late = stop(&f, "stop-late", "early", now + 2).await;
        assert_eq!(late["noCurrentRun"], true, "{case}: it is over");
        ended_by_the_stop(&f, "early", &case).await;
        // A first read has it, in its place and with its text.
        let page = f
            .control
            .message_records(
                WS,
                &access(),
                SESSION,
                &serde_json::from_value(json!({})).unwrap(),
            )
            .await
            .unwrap();
        let kept = page
            .records
            .iter()
            .find(|record| record.message_id == "early")
            .unwrap_or_else(|| panic!("{case}: it is gone"));
        assert_eq!(kept.input.text, "Say early", "{case}");
        assert_eq!(kept.accepted_at, sent_at, "{case}");
        // Its command reaches no computer.
        now += 60_000;
        drained(&f, now).await;
        for given in ["stop", "stop-late"] {
            let leased = lease(&f, now).await.remove(0);
            assert_eq!(leased.command.command_id, given, "{case}");
            confirms(&f, leased, now).await;
            for (revision, state) in [(1, E::Starting), (2, E::Completed)] {
                progress(&f, given, revision, state, None, now)
                    .await
                    .unwrap();
            }
        }
        assert!(lease(&f, now).await.is_empty(), "{case}");
        ended_by_the_stop(&f, "early", &case).await;
        if waits {
            progress(&f, "send:before", 4, E::Completed, None, now)
                .await
                .unwrap();
        }
        submit(&f, "typed", "run", fixed(), now).await;
        assert_eq!(runs_dry(&f, now).await, ["typed"], "{case}");
        now += 60_000;
        act(&f, "early", "retry", now).await;
        // A released computer is given an id of its own for each attempt.
        let given = if lifecycle { "early" } else { "early:2" };
        assert_eq!(runs_dry(&f, now).await, [given], "{case}: once");
        let record = super::message_record::record(&f, "early").await;
        assert_eq!((record.state, record.attempt), (S::Finished, 2), "{case}");
        f.close().await;
    }
}

/// A message a person removed is not one they stopped: it stays gone, and a
/// Stop for it changes nothing.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_removed_message_stays_gone_whatever_is_stopped() {
    let f = idle().await;
    let now = f.now;
    submit(&f, "sealed", "run", fixed(), now).await;
    submit(&f, "waits", AFTER, fixed(), now).await;
    for id in ["waits", "sealed", "never-came"] {
        assert_eq!(act(&f, id, "cancel", now + 1).await, S::Cancelled, "{id}");
        let said = stop(&f, &format!("stop-{id}"), id, now + 2).await;
        assert_eq!(said["noCurrentRun"], true, "{id}");
        assert_eq!(act(&f, id, "cancel", now + 2).await, S::Cancelled, "{id}");
    }
    for id in ["waits", "sealed"] {
        assert_eq!(shown(&f, id).await.0, S::Cancelled, "{id}");
    }
    drained(&f, now + 3).await;
    let given = lease(&f, now + 3).await;
    assert!(
        given
            .iter()
            .all(|given| given.command.command_id.starts_with("stop-"))
    );
    f.close().await;
}

/// MSG-41: a Stop that names its message never takes another. `a` is over,
/// `b` is sealed, taken or runs, and `c` waits.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_stop_for_a_message_that_is_over_changes_nothing() {
    for step in 0..3 {
        let f = idle().await;
        let now = f.now;
        submit(&f, "a", "run", fixed(), now).await;
        runs(&f, "send:a", now).await;
        progress(&f, "send:a", 4, E::Completed, None, now)
            .await
            .unwrap();
        submit(&f, "b", "run", fixed(), now + 1).await;
        match step {
            0 => {}
            1 => execute(&f.control, "send:b", &[], now + 1).await,
            _ => runs(&f, "send:b", now + 1).await,
        }
        submit(&f, "c", AFTER, fixed(), now + 1).await;
        let before = attempt(&f, "send:b").await;
        // Late, once more, and again.
        for command in ["stop-1", "stop-1", "stop-2"] {
            let said = stop(&f, command, "a", now + 2).await;
            assert_eq!(said["noCurrentRun"], true, "step {step}");
            assert!(said["interruptCommandId"].is_null() && said["queuePaused"].is_null());
        }
        // The computer is told of no message, in the fields it always had.
        let binding = sealed(&f, "stop-1").await["runtimeBinding"].clone();
        assert!(binding["interruptCommandId"].is_null());
        assert_eq!(attempt(&f, "send:b").await, before, "step {step}");
        assert_eq!(shown(&f, "a").await.0, S::Finished);
        assert_eq!(waiting(&f).await, ["c"]);
        assert_eq!(
            shown(&f, "c").await,
            (S::Held, Some("turn-running".into())),
            "its queue was not paused"
        );
        f.close().await;
    }
}

/// MSG-41: the message a Stop names is stopped wherever it is: waiting,
/// sealed, taken, running, or in the turn it joined.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_stop_ends_the_message_it_names_and_no_other() {
    // It waits behind the turn that runs, which goes on.
    let f = idle().await;
    let now = f.now;
    submit(&f, "a", "run", fixed(), now).await;
    runs(&f, "send:a", now).await;
    submit(&f, "b", AFTER, fixed(), now + 1).await;
    submit(&f, "c", JOIN, fixed(), now + 1).await;
    assert_eq!(act(&f, "c", JOIN, now + 1).await, S::Accepted);
    let said = stop(&f, "stop", "b", now + 2).await;
    assert!(said["interruptCommandId"].is_null(), "what runs goes on");
    assert_eq!(said["noCurrentRun"], false, "it was stopped");
    assert_eq!(
        attempt(&f, &command(&f, "c").await).await["state"],
        "queued",
        "sent, and goes on"
    );
    assert_eq!(said["queuePaused"], true);
    ended_by_the_stop(&f, "b", "it waited").await;
    assert_eq!(attempt(&f, "send:a").await["state"], "running");
    f.close().await;

    // Sealed, with no computer to take it yet: it never starts.
    let f = idle().await;
    let now = f.now;
    submit(&f, "a", "run", fixed(), now).await;
    let said = stop(&f, "stop", "a", now + 1).await;
    assert_eq!(said["cancelledBeforeDispatch"], true);
    assert_eq!(said["noCurrentRun"], false);
    ended_by_the_stop(&f, "a", "no computer had it").await;
    f.close().await;

    // Taken, and running: the computer is told which.
    for running in [false, true] {
        let f = idle().await;
        let now = f.now;
        submit(&f, "a", "run", fixed(), now).await;
        if running {
            runs(&f, "send:a", now).await;
        } else {
            execute(&f.control, "send:a", &[], now).await;
        }
        let said = stop(&f, "stop", "a", now + 1).await;
        assert_eq!(said["interruptCommandId"], "send:a", "running: {running}");
        let binding = sealed(&f, "stop").await["runtimeBinding"].clone();
        assert_eq!(binding["interruptCommandId"], "send:a");
        assert_eq!(binding["interruptMessageId"], "a");
        f.close().await;
    }

    // It joined a turn: its own command is named.
    let f = idle().await;
    let now = f.now;
    submit(&f, "a", "run", fixed(), now).await;
    runs(&f, "send:a", now).await;
    submit(&f, "b", JOIN, fixed(), now + 1).await;
    execute(&f.control, "send:b", &[E::Starting, E::Running], now + 1).await;
    let said = stop(&f, "stop", "b", now + 2).await;
    assert_eq!(said["interruptMessageId"], "b");
    f.close().await;
}

/// A Stop of a released app, the web or a phone names no message of the
/// conversation: it is for what runs, as before.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_stop_that_names_no_message_is_for_what_runs() {
    let f = idle().await;
    let now = f.now;
    submit(&f, "a", "run", fixed(), now).await;
    runs(&f, "send:a", now).await;
    let said = stop(&f, "stop-1", "made-up-1", now + 1).await;
    assert_eq!(said["interruptCommandId"], "send:a");
    assert_eq!(said["queuePaused"], true);
    progress(&f, "send:a", 4, E::Cancelled, None, now + 1)
        .await
        .unwrap();
    // Nothing the server knows of runs. The computer may have a turn it
    // started itself, an Intern's own: a Stop that names itself is for that.
    let said = stop(&f, "stop-2", "made-up-2", now + 2).await;
    assert_eq!(said["noCurrentRun"], true);
    assert_eq!(said["queuePaused"], true);
    let binding = sealed(&f, "stop-2").await["runtimeBinding"].clone();
    assert_eq!(binding["interruptCommandId"], "stop-2");
    assert_eq!(binding["interruptMessageId"], "stop-2");
    // Whatever the computer did with it, "done" is all it says, also one on
    // software up to 0.29.4: the chat goes on.
    execute(&f.control, "stop-1", &[E::Starting, E::Completed], now + 3).await;
    execute(&f.control, "stop-2", &[E::Starting, E::Completed], now + 3).await;
    submit(&f, "next", "run", fixed(), now + 4).await;
    assert_eq!(runs_dry(&f, now + 4).await, ["next"]);
    f.close().await;
}

/// A worker thread's report to its Intern is on the Intern's computer when a
/// person presses Stop, and the computer says that it dropped it unread. The
/// Intern hears it all the same: it runs again, once, after what the person
/// types next. Nobody is asked about it.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_report_a_stop_dropped_unread_is_heard_after_what_is_typed_next() {
    // Not leased yet, taken by the computer, and on its way to the agent.
    for given in ["sealed", "taken", "starting"] {
        let f = idle().await;
        restarted(&f, 1, true).await;
        awake(&f).await;
        let now = f.now;
        from(&f, Origin::Report, "report", now).await;
        drained(&f, now).await;
        let sent = command(&f, "report").await;
        match given {
            "sealed" => {}
            "taken" => execute(&f.control, &sent, &[], now).await,
            _ => execute(&f.control, &sent, &[E::Starting], now).await,
        }
        let said = stop(&f, "stop", "report", now + 1).await;
        assert_eq!(said["noCurrentRun"], false, "{given}");
        stopped(&f, (given != "sealed").then_some(sent.as_str()), now + 2).await;
        let left = record(&f, "report").await;
        assert_eq!(left.attempt, 2, "{given}: it runs again");
        assert!(!left.settled() && !left.notice_open && !left.can_retry);
        submit(&f, "typed", "run", fixed(), now + 3).await;
        assert_eq!(runs_dry(&f, now + 3).await, ["typed", "report"], "{given}");
        assert_eq!(record(&f, "report").await.state, S::Finished, "{given}");
        f.close().await;
    }
}

/// A worker thread at work; its Intern's `first` and `second` wait behind the
/// turn, with the owner's `typed` between them.
async fn a_thread_with_messages_waiting() -> Fixture {
    let f = idle().await;
    let now = f.now;
    submit(&f, "work", "run", fixed(), now).await;
    runs(&f, "send:work", now).await;
    from(&f, Origin::OwnThread, "first", now + 1).await;
    submit(&f, "typed", AFTER, fixed(), now + 2).await;
    from(&f, Origin::OwnThread, "second", now + 3).await;
    drained(&f, now + 3).await;
    assert_eq!(waiting(&f).await, ["first", "typed", "second"]);
    f
}

/// An Intern stops its own thread: what it had sent there itself and the
/// thread had not begun ends with the Stop, or it would run after the
/// thread's next message. The owner's message stays. The same Stop again,
/// after a lost answer, ends nothing that was sent since.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn an_interns_stop_ends_its_own_waiting_messages_and_no_others() {
    let f = a_thread_with_messages_waiting().await;
    let now = f.now + 4;
    let stops = |origin: Origin, at: i64| {
        let stop = json!({"commandId": "stop", "sessionId": SESSION, "wake": "preserve-sleep",
            "action": {"type": "submit", "messageId": "stop:message", "payload": {"kind": "interrupt"}}});
        let stop = serde_json::from_value(stop).unwrap();
        let control = &f.control;
        async move {
            let access = access();
            let said = control.task_command_submit_with(WS, &access, stop, origin, at);
            said.await.unwrap();
        }
    };
    stops(Origin::OwnThread, now).await;
    assert_eq!(waiting(&f).await, ["typed"]);
    assert_eq!(record(&f, "second").await.state, S::Cancelled);
    stopped(&f, Some("send:work"), now + 1).await;
    from(&f, Origin::OwnThread, "later", now + 2).await;
    stops(Origin::OwnThread, now + 3).await;
    let mut ran = runs_dry(&f, now + 3).await;
    ran.sort();
    assert_eq!(ran, ["later", "typed"]);
    f.close().await;
}

/// The owner stops the thread: the Intern's messages wait in the paused queue
/// like the owner's own, can be removed there, and follow what the owner
/// types next.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_persons_stop_leaves_the_interns_messages_in_the_paused_queue() {
    let f = a_thread_with_messages_waiting().await;
    let now = f.now + 4;
    stop(&f, "stop", "work", now).await;
    stopped(&f, Some("send:work"), now + 1).await;
    drained(&f, now + 1).await;
    assert_eq!(waiting(&f).await, ["first", "typed", "second"]);
    assert_eq!(shown(&f, "first").await.0, S::Held);
    assert_eq!(act(&f, "second", "cancel", now + 2).await, S::Cancelled);
    submit(&f, "next", "run", fixed(), now + 3).await;
    assert_eq!(runs_dry(&f, now + 3).await, ["next", "first", "typed"]);
    f.close().await;
}
