//! A message meant for the running turn always joins it, whatever settings
//! it carries. The turn keeps the settings it runs with; the message's
//! become the conversation's, for the next turn. Real PG under the
//! restricted role.
use super::asset_release::{DISK, Fixture, SESSION, WS, access, execute};
use super::message_record::{attempt, count, drain, idle, progress, sealed, stored};
use super::*;
use zuse_protocol::cloud_task_commands::{self as w, ExecutionState as E};
use zuse_protocol::messages::{Act, MessageState as S, Receipt, Submit};

const CODEX: &str = "codex";
const CLAUDE: &str = "claude-code";

pub(super) fn settings(harness: &str, model: &str) -> Value {
    json!({"harness":harness,"model":model,"reasoning":null,"modelOptions":{},"sandbox":"workspace-write"})
}
pub(super) async fn submit(
    f: &Fixture,
    id: &str,
    intent: &str,
    settings: Option<Value>,
    now: i64,
) -> Receipt {
    let mut body = json!({"messageId":id,"content":{"text":format!("Say {id}")},"intent":intent});
    if let Some(settings) = settings {
        body["settings"] = settings;
    }
    let submit: Submit = serde_json::from_value(body).unwrap();
    f.control
        .message_submit(WS, &access(), SESSION, submit, now)
        .await
        .unwrap_or_else(|refused| panic!("{id} was refused: {}", refused.code))
}
/// This computer also offers a second model of its agent, and another agent.
async fn offers_more(f: &Fixture) {
    let owner = access().owner_id;
    let cipher: String = sqlx::query_scalar(
        "SELECT ciphertext FROM zuse_rust_task_command_policies WHERE workspace_id=$1",
    )
    .bind(WS)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    let context = format!("task-command-v2:{owner}:{WS}::policy:1");
    let master = &f.control.master;
    let mut policy: Value =
        serde_json::from_slice(&master.open_api(&context, &cipher).unwrap()).unwrap();
    policy["catalog"]["models"] =
        json!([{"id":"fixture","label":"Fixture"},{"id":"other","label":"Other"}]);
    policy["catalogs"]["claude"] = json!({"id":CLAUDE,"name":"Fixture","defaultModel":"fixture","models":[{"id":"fixture","label":"Fixture"}]});
    let cipher = master.seal_api(&context, &policy.to_string()).unwrap();
    sqlx::query("UPDATE zuse_rust_task_command_policies SET ciphertext=$2 WHERE workspace_id=$1")
        .bind(WS)
        .bind(cipher)
        .execute(&f.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO cloud_agent_connections(connection_id,owner_id,idempotency_key,request_digest,agent,method,state,credential_ciphertext,created_at,updated_at) VALUES('steer-claude',$1,'steer-claude','fixture','claude','api-key','connected','synthetic-not-opened',$2,$2)")
        .bind(&owner).bind(f.now).execute(&f.pool).await.unwrap();
}
/// The sealed command is leased, runs, and names its turn.
pub(super) async fn runs(f: &Fixture, command: &str, now: i64) {
    execute(&f.control, command, &[E::Starting, E::Running], now).await;
    names_its_turn(f, command, now).await;
}
/// A running command, two reports in, tells which turn it is.
pub(super) async fn names_its_turn(f: &Fixture, command: &str, now: i64) {
    let fingerprint = attempt(f, command).await["fingerprint"]
        .as_str()
        .unwrap()
        .to_owned();
    f.control
        .task_command_progress(
            WS,
            "runtime-fixture",
            &w::Progress {
                command_id: command.into(),
                fingerprint,
                storage_incarnation_id: DISK.into(),
                revision: 3,
                state: E::Running,
                turn_id: Some(format!("turn-of-{command}")),
                error_code: None,
                acted: None,
            },
            now,
        )
        .await
        .unwrap();
}
/// What the conversation runs with now.
async fn conversation(f: &Fixture) -> Value {
    let view = f
        .control
        .conversation_settings(WS, &access(), SESSION)
        .await
        .unwrap();
    let settings = json!(view)["settings"].clone();
    json!([settings["harness"], settings["model"]])
}
async fn steers(f: &Fixture) -> i64 {
    count(f, "SELECT count(*) FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND envelope->>'kind'='zuse.session.steer'").await
}
async fn waiting(f: &Fixture) -> i64 {
    count(
        f,
        "SELECT count(*) FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND state='queued'",
    )
    .await
}
/// The message joined the turn of `turn`, which still runs with what it was
/// sealed with: one steer that carries only the text.
async fn joined(f: &Fixture, id: &str, command: &str, turn: &str, case: &str) {
    let row = stored(f, id).await;
    assert_eq!(row["state"], "claimed", "{case}: {id} does not wait");
    assert_eq!(row["claimed_command_id"], command, "{case}");
    assert_eq!(row["held_reason"], Value::Null, "{case}");
    assert_eq!(waiting(f).await, 0, "{case}: nothing is left waiting");
    let steer = sealed(f, command).await;
    assert_eq!(steer["payload"]["kind"], "steer", "{case}");
    assert_eq!(steer["payload"]["prompt"], format!("Say {id}"), "{case}");
    assert_eq!(steer["basedOn"]["turnId"], format!("turn-of-{turn}"));
    let running = sealed(f, turn).await["payload"]["request"].clone();
    assert_eq!(
        json!([running["harness"], running["model"]]),
        json!([CODEX, "fixture"]),
        "{case}: the running turn keeps its settings"
    );
}
/// The turn and what joined it end, and the next message runs.
async fn next_runs_with(f: &Fixture, ended: &[&str], next: &str, with: &Value, now: i64) {
    let (turn, steers) = ended.split_first().unwrap();
    for steer in steers {
        execute(&f.control, steer, &[E::Starting, E::Completed], now).await;
    }
    progress(f, turn, 4, E::Completed, None, now).await.unwrap();
    drain(f, now + 40_000).await;
    let command = format!("{next}:1");
    let held = stored(f, next).await["held_reason"].clone();
    assert_eq!(
        stored(f, next).await["claimed_command_id"],
        command.as_str(),
        "{next} runs next (held: {held})"
    );
    let run = sealed(f, &command).await["payload"]["request"].clone();
    assert_eq!(&json!([run["harness"], run["model"]]), with, "{next}");
    execute(
        &f.control,
        &command,
        &[E::Starting, E::Completed],
        now + 40_001,
    )
    .await;
}

/// ZUSE-316: a turn runs with settings A. A message for that turn sent with
/// settings B (another model, then another agent) joins it; nothing waits
/// "until this turn ends" for the difference. B is the conversation's from
/// then on, and the next message that names no settings runs with B.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_steer_with_other_settings_joins_the_running_turn_and_the_new_settings_apply_to_the_next_turn()
 {
    let f = idle().await;
    offers_more(&f).await;
    let a = settings(CODEX, "fixture");
    for (index, (case, harness, model)) in [("model", CODEX, "other"), ("agent", CLAUDE, "fixture")]
        .into_iter()
        .enumerate()
    {
        let now = f.now + 100_000 * (index as i64 + 1);
        let b = json!([harness, model]);
        let (turn, steer, next) = (
            format!("{case}-turn"),
            format!("{case}-steer"),
            format!("{case}-next"),
        );
        let turn_command = format!("send:{turn}");
        let steer_command = format!("send:{steer}");
        submit(&f, &turn, "run", Some(a.clone()), now).await;
        runs(&f, &turn_command, now + 1).await;
        assert_eq!(conversation(&f).await, json!([CODEX, "fixture"]), "{case}");

        let sent = steers(&f).await;
        let receipt = submit(
            &f,
            &steer,
            "join-turn",
            Some(settings(harness, model)),
            now + 2,
        )
        .await;
        assert_ne!(receipt.state, S::Held, "{case}: it does not wait");
        assert_eq!(receipt.held_reason, None, "{case}");
        assert_eq!(steers(&f).await, sent + 1, "{case}: one steer");
        joined(&f, &steer, &steer_command, &turn_command, case).await;
        assert_eq!(conversation(&f).await, b, "{case}: the conversation's now");

        // The next plain message runs with them.
        submit(&f, &next, "run", None, now + 3).await;
        assert_eq!(conversation(&f).await, b, "{case}");
        next_runs_with(&f, &[&turn_command, &steer_command], &next, &b, now + 4).await;
    }

    // A message that already waits, asked to join: by the act, and by the
    // request released apps send, which never said the choice was deliberate.
    let now = f.now + 300_000;
    submit(&f, "waits-turn", "run", Some(a.clone()), now).await;
    runs(&f, "send:waits-turn", now + 1).await;
    let other = settings(CODEX, "other");
    let claude = settings(CLAUDE, "fixture");
    let by_act = submit(&f, "by-act", "queue", Some(other), now + 2).await;
    assert_eq!(by_act.state, S::Held);
    submit(&f, "by-old-app", "queue", Some(claude), now + 3).await;
    // The latest accepted message's settings are the conversation's.
    assert_eq!(conversation(&f).await, json!([CLAUDE, "fixture"]));

    let act: Act = serde_json::from_value(json!({"verb":"join-turn"})).unwrap();
    let receipt = f
        .control
        .message_act(WS, &access(), SESSION, "by-act", &act, now + 4)
        .await
        .unwrap();
    assert_ne!(receipt.state, S::Held, "the act joins the turn");
    let by_act = stored(&f, "by-act").await;
    assert_eq!(by_act["state"], "claimed");
    let by_act = by_act["claimed_command_id"].as_str().unwrap().to_owned();
    assert_eq!(sealed(&f, &by_act).await["payload"]["kind"], "steer");
    assert_eq!(conversation(&f).await, json!([CODEX, "other"]));
    execute(&f.control, &by_act, &[E::Starting, E::Completed], now + 4).await;

    let old: w::Request = serde_json::from_value(
        json!({"commandId":"c-old-steer","sessionId":SESSION,"wake":"preserve-sleep",
        "action":{"type":"steer-now","queueId":"by-old-app","revision":1,"basedOn":null}}),
    )
    .unwrap();
    f.control
        .task_command_submit(WS, &access(), old, now + 5)
        .await
        .unwrap_or_else(|refused| panic!("a released app's steer: {}", refused.code));
    joined(
        &f,
        "by-old-app",
        "c-old-steer",
        "send:waits-turn",
        "old app",
    )
    .await;
    let b = json!([CLAUDE, "fixture"]);
    assert_eq!(conversation(&f).await, b);
    submit(&f, "waits-next", "run", None, now + 6).await;
    next_runs_with(
        &f,
        &["send:waits-turn", "c-old-steer"],
        "waits-next",
        &b,
        now + 7,
    )
    .await;
    f.close().await;
}

/// The record of `id` as the records read gives it.
async fn record(f: &Fixture, id: &str) -> Value {
    let query = serde_json::from_value(json!({"ids":id})).unwrap();
    let read = f
        .control
        .message_records(WS, &access(), SESSION, &query)
        .await
        .unwrap();
    assert_eq!(read.records.len(), 1, "{id} has one record");
    json!(read.records[0])
}

/// ZUSE-316: a settings difference never stops a steer. A message for the
/// running turn that names a model or an agent this computer does not offer
/// joins the turn, which keeps what it runs with. The conversation keeps its
/// own settings, and the receipt and the record say so: nothing is swapped
/// silently.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_steer_naming_a_model_that_is_not_offered_joins_the_turn_and_the_conversation_keeps_its_settings()
 {
    let f = idle().await;
    let a = settings(CODEX, "fixture");
    for (index, (case, harness, model)) in
        [("model", CODEX, "another"), ("agent", CLAUDE, "fixture")]
            .into_iter()
            .enumerate()
    {
        let now = f.now + 100_000 * (index as i64 + 1);
        let (turn, steer) = (format!("{case}-turn"), format!("{case}-steer"));
        let turn_command = format!("send:{turn}");
        let steer_command = format!("send:{steer}");
        submit(&f, &turn, "run", Some(a.clone()), now).await;
        runs(&f, &turn_command, now + 1).await;
        let before = f
            .control
            .conversation_settings(WS, &access(), SESSION)
            .await
            .unwrap();

        let sent = steers(&f).await;
        let receipt = submit(
            &f,
            &steer,
            "join-turn",
            Some(settings(harness, model)),
            now + 2,
        )
        .await;
        assert_ne!(receipt.state, S::Held, "{case}: it does not wait");
        assert_eq!(
            json!(receipt)["settingsKept"],
            "model-not-offered",
            "{case}: the receipt says so"
        );
        assert_eq!(steers(&f).await, sent + 1, "{case}: one steer");
        joined(&f, &steer, &steer_command, &turn_command, case).await;

        let after = f
            .control
            .conversation_settings(WS, &access(), SESSION)
            .await
            .unwrap();
        assert_eq!(json!(after), json!(before), "{case}: the settings stay");
        let shown = record(&f, &steer).await;
        assert_eq!(shown["settingsKept"], "model-not-offered", "{case}");
        assert_eq!(shown["input"].get("runSelection"), None, "{case}");
        // A message whose settings were taken says nothing of the kind.
        assert_eq!(record(&f, &turn).await.get("settingsKept"), None, "{case}");
        // The same message again answers the same receipt.
        let again = submit(
            &f,
            &steer,
            "join-turn",
            Some(settings(harness, model)),
            now + 3,
        )
        .await;
        assert_eq!(json!(again)["settingsKept"], "model-not-offered", "{case}");
        // The next plain message runs with what the conversation kept.
        let next = format!("{case}-next");
        submit(&f, &next, "run", None, now + 4).await;
        next_runs_with(
            &f,
            &[&turn_command, &steer_command],
            &next,
            &json!([CODEX, "fixture"]),
            now + 5,
        )
        .await;
    }
    f.close().await;
}

/// A message for the running turn that does not join it would run with the
/// settings it names: it is refused, as a run or a queued message is, and
/// nothing of it is kept.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_steer_naming_a_model_that_is_not_offered_is_refused_when_no_turn_runs() {
    let f = idle().await;
    let asset = super::asset_release::upload(&f.control, "asset-1", f.now).await;
    let steer = |id: &str, files: Value| -> Submit {
        serde_json::from_value(
            json!({"messageId":id,"content":{"text":"Join","attachments":files},
            "intent":"join-turn","settings":settings(CODEX, "another")}),
        )
        .unwrap()
    };
    let kept = "SELECT count(*) FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND message_id LIKE 'refused-%'";
    // No turn runs.
    let refused = f
        .control
        .message_submit(
            WS,
            &access(),
            SESSION,
            steer("refused-idle", json!([])),
            f.now,
        )
        .await
        .map(|receipt| receipt.state);
    assert_eq!(
        refused.map_err(|refused| refused.code),
        Err("cloud_task_model_not_installed")
    );
    // A turn runs, and the message brings a file: it would be the next turn.
    submit(
        &f,
        "turn",
        "run",
        Some(settings(CODEX, "fixture")),
        f.now + 1,
    )
    .await;
    runs(&f, "send:turn", f.now + 2).await;
    let before = conversation(&f).await;
    let refused = f
        .control
        .message_submit(
            WS,
            &access(),
            SESSION,
            steer("refused-file", json!([asset])),
            f.now + 3,
        )
        .await
        .map(|receipt| receipt.state);
    assert_eq!(
        refused.map_err(|refused| refused.code),
        Err("cloud_task_model_not_installed")
    );
    assert_eq!(count(&f, kept).await, 0, "nothing is kept of a refusal");
    assert_eq!(conversation(&f).await, before);
    f.close().await;
}

/// Two more connected Codex accounts, on a computer whose runtime changes
/// accounts (`switches`) or one from before it did.
async fn more_accounts(f: &Fixture, switches: bool) {
    let owner = access().owner_id;
    for id in ["connection_b", "connection_c"] {
        sqlx::query("INSERT INTO cloud_agent_connections(connection_id,owner_id,idempotency_key,request_digest,agent,method,state,credential_ciphertext,created_at,updated_at) VALUES($1,$2,$1,'fixture','codex','api-key','connected','synthetic-not-opened',$3,$3)")
            .bind(id).bind(&owner).bind(f.now).execute(&f.pool).await.unwrap();
    }
    super::message_record::restarted(f, 1, true).await;
    let mut capabilities = vec![
        w::MESSAGE_LIFECYCLE_CAPABILITY,
        w::MESSAGE_ACCESS_MODE_CAPABILITY,
    ];
    if switches {
        capabilities.push(w::CHAT_ACCOUNT_CAPABILITY);
    }
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{runtimeBootstrapReceipt,capabilities}',$2) WHERE workspace_id=$1")
        .bind(WS).bind(json!(capabilities)).execute(&f.pool).await.unwrap();
}
fn on(account: &str) -> Value {
    let mut settings = settings(CODEX, "fixture");
    settings["modelOptions"] = json!({"zuseAgentAccount":account});
    settings
}
/// The account the picker shows, and the one the computer's turns use.
async fn accounts(f: &Fixture) -> (Value, Value) {
    let view = f
        .control
        .conversation_settings(WS, &access(), SESSION)
        .await
        .unwrap();
    let view = json!(view);
    assert_eq!(
        view["settings"]["modelOptions"].get("zuseAgentAccount"),
        None,
        "a released app reads its settings back unchanged"
    );
    let config: Value =
        sqlx::query_scalar("SELECT request_config FROM api_cloud_workspaces WHERE workspace_id=$1")
            .bind(WS)
            .fetch_one(&f.application)
            .await
            .unwrap();
    assert_eq!(config["agentConnectionId"], "connection");
    let used = config["agentConnectionBindings"]["codex"]["connectionId"].clone();
    (view["account"].clone(), used)
}
async fn named(f: &Fixture, command: &str) -> Value {
    sealed(f, command).await["payload"]["request"]["modelOptions"]["zuseAgentAccount"].clone()
}

/// 2026-12-28: a second Claude subscription was connected and picked, and
/// every turn of the open chat still ran on the first. The account is a
/// setting like the model: a pick is the conversation's at once, the running
/// turn keeps its own, and every turn sealed after it runs on the new one,
/// a message that already waited included.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_picked_account_is_the_one_every_later_turn_runs_on() {
    let f = idle().await;
    more_accounts(&f, true).await;
    let codex = json!([CODEX, "fixture"]);
    let now = f.now + 100_000;
    submit(&f, "one", "run", Some(settings(CODEX, "fixture")), now).await;
    assert_eq!(named(&f, "send:one").await, Value::Null, "the launch one");
    assert_eq!(accounts(&f).await, (json!("connection"), Value::Null));
    runs(&f, "send:one", now + 1).await;

    // Picked while a turn runs: that turn keeps the login it started with.
    submit(&f, "pick", "join-turn", Some(on("connection_b")), now + 2).await;
    assert_eq!(accounts(&f).await, (json!("connection_b"), Value::Null));
    submit(&f, "two", "run", None, now + 3).await;
    next_runs_with(&f, &["send:one", "send:pick"], "two", &codex, now + 4).await;
    assert_eq!(named(&f, "two:1").await, "connection_b");
    let b = json!("connection_b");
    assert_eq!(accounts(&f).await, (b.clone(), b.clone()));

    // An account saved on a device is not one of the cloud's.
    let now = now + 100_000;
    submit(&f, "three", "run", Some(on("device-account")), now).await;
    assert_eq!(accounts(&f).await, (b.clone(), b));
    runs(&f, "send:three", now + 1).await;

    // A message that waits runs on the account picked after it, and so does
    // the one that brought the pick, which stays behind it.
    submit(&f, "waits", "queue", Some(on("connection_b")), now + 2).await;
    submit(&f, "again", "join-turn", Some(on("connection_c")), now + 3).await;
    next_runs_with(&f, &["send:three"], "waits", &codex, now + 4).await;
    assert_eq!(named(&f, "waits:1").await, "connection_c");
    drain(&f, now + 80_000).await;
    execute(
        &f.control,
        "again:1",
        &[E::Starting, E::Completed],
        now + 80_001,
    )
    .await;
    assert_eq!(named(&f, "again:1").await, "connection_c");
    let c = json!("connection_c");
    assert_eq!(accounts(&f).await, (c.clone(), c.clone()));

    // One that is signed out runs nothing, and no other takes its place.
    sqlx::query("UPDATE cloud_agent_connections SET state='reconnect-required' WHERE connection_id='connection_b'")
        .execute(&f.pool).await.unwrap();
    let gone = json!({"messageId":"gone","content":{"text":"Say gone"},"intent":"run","settings":on("connection_b")});
    let _ = f
        .control
        .message_submit(
            WS,
            &access(),
            SESSION,
            serde_json::from_value(gone).unwrap(),
            now + 100_000,
        )
        .await;
    assert_eq!(attempt(&f, "send:gone").await, Value::Null);
    assert_eq!(accounts(&f).await.1, c);
    f.close().await;
}

/// A runtime from before accounts could change would keep the old login: the
/// message that needs the new one waits for its update, and one that names no
/// account, or the one in use, runs as before.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn an_older_computer_never_runs_a_picked_account_on_its_old_login() {
    let f = idle().await;
    more_accounts(&f, false).await;
    let now = f.now + 100_000;
    submit(&f, "same", "run", Some(on("connection")), now).await;
    assert_ne!(attempt(&f, "send:same").await, Value::Null, "it runs");
    execute(&f.control, "send:same", &[E::Starting, E::Completed], now).await;
    let other = json!({"messageId":"other","content":{"text":"Say other"},"intent":"run","settings":on("connection_b")});
    let _ = f
        .control
        .message_submit(
            WS,
            &access(),
            SESSION,
            serde_json::from_value(other).unwrap(),
            now + 1,
        )
        .await;
    assert_eq!(attempt(&f, "send:other").await, Value::Null, "it waits");
    assert_eq!(accounts(&f).await.1, Value::Null);
    f.close().await;
}
