//! Cloud-chat computer requests against a real PostgreSQL: approval scopes,
//! deadlines, stop, unknown outcomes and attachment boundaries.
use super::bridge_approvals::{Decision, decide_for, pending_for};
use super::bridge_computers::primary_for;
use super::bridge_tasks::{Action, cancel_for, host_action, results_for, runtime_request};
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};
use zuse_protocol::computer_tasks::Request;

const STUBS: &str = "
CREATE TABLE api_cloud_workspaces(workspace_id text PRIMARY KEY, account_id text NOT NULL,
    desired_state text NOT NULL, state text NOT NULL);
CREATE TABLE zuse_rust_task_command_sessions(workspace_id text NOT NULL, session_id text NOT NULL,
    state text NOT NULL, PRIMARY KEY(workspace_id, session_id));
INSERT INTO api_cloud_workspaces VALUES ('w','owner','ready','ready'),('w2','owner','ready','ready'),
    ('other-w','intruder','ready','ready'),
    -- A team workspace's shared chat, and Alice's own personal chat.
    ('team-w','organization:team','ready','ready'),('alice-w','alice','ready','ready');
CREATE TABLE zuse_rust_task_command_actions(workspace_id text NOT NULL, command_id text NOT NULL,
    session_id text NOT NULL, actor_id text NOT NULL, created_at bigint NOT NULL,
    PRIMARY KEY(workspace_id, command_id));
INSERT INTO zuse_rust_task_command_actions(workspace_id,command_id,session_id,actor_id,created_at)
    VALUES ('w','cmd-1','chat','owner',1000),('w','cmd-2','chat','owner',2000),
    ('w','cmd-3','chat','owner',3000),
    ('team-w','cmd-a','chat','alice',1000),('team-w','cmd-b','chat','bruno',2000);
CREATE TABLE zuse_rust_task_command_execution(workspace_id text NOT NULL, command_id text NOT NULL,
    session_id text NOT NULL, message_id text, created_at bigint NOT NULL,
    state text NOT NULL DEFAULT 'running',
    PRIMARY KEY(workspace_id, command_id));
INSERT INTO zuse_rust_task_command_execution(workspace_id,command_id,session_id,message_id,created_at)
    SELECT workspace_id,command_id,session_id,'message-'||command_id,created_at
    FROM zuse_rust_task_command_actions;
CREATE TABLE zuse_rust_task_command_queue(workspace_id text NOT NULL, session_id text NOT NULL,
    queue_id text NOT NULL, actor_id text NOT NULL, claimed_command_id text,
    PRIMARY KEY(workspace_id, session_id, queue_id));
INSERT INTO zuse_rust_task_command_sessions VALUES ('w','chat','active'),('w','chat2','active'),
    ('w2','chat','active'),('other-w','chat','active'),('team-w','chat','active'),('alice-w','chat','active');
INSERT INTO api_bridge_computers VALUES ('owner','mac','key-mac','Mac','macos'),
    ('owner','linux','key-linux','Build box','linux'),('intruder','pc','key-pc','PC','windows'),
    ('alice','alice-mac','key-alice','MacBook','macos'),('bruno','bruno-mac','key-bruno','MacBook Pro','macos');
";

async fn database() -> Option<PgPool> {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").ok()?;
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("127.0.0.1" | "localhost" | "::1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    let schema = format!("bridge_{}", uuid::Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let pool = PgPoolOptions::new()
        .max_connections(6)
        .after_connect(move |c, _| {
            let schema = schema.clone();
            Box::pin(async move {
                sqlx::query(&format!("SET search_path={schema}"))
                    .execute(c)
                    .await?;
                Ok(())
            })
        })
        .connect(&url)
        .await
        .unwrap();
    let migration = include_str!("../../migrations/0055_device_command_approvals.sql");
    // The stubs must exist before the migration's foreign keys and triggers.
    let (computers, _) = STUBS
        .split_once("INSERT INTO api_bridge_computers")
        .unwrap();
    sqlx::raw_sql(computers).execute(&pool).await.unwrap();
    sqlx::raw_sql(migration).execute(&pool).await.unwrap();
    sqlx::raw_sql(include_str!(
        "../../migrations/0056_bridge_synced_checkout.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    // The account event outbox, then the hint kind request changes add.
    let (outbox, _) = include_str!("../../migrations/0017_account_events.sql")
        .split_once("CREATE TABLE zuse_rust_account_event_cursors")
        .unwrap();
    sqlx::raw_sql(outbox).execute(&pool).await.unwrap();
    sqlx::raw_sql(include_str!(
        "../../migrations/0057_computer_request_hints.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(include_str!(
        "../../migrations/0079_bridge_team_workspaces.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(&format!(
        "INSERT INTO api_bridge_computers{}",
        STUBS
            .split_once("INSERT INTO api_bridge_computers")
            .unwrap()
            .1
    ))
    .execute(&pool)
    .await
    .unwrap();
    Some(pool)
}

async fn attach(pool: &PgPool, workspace: &str, chat: &str, device: &str) {
    sqlx::query("INSERT INTO api_bridge_attachments VALUES ('owner',$1,$2,$3)")
        .bind(workspace)
        .bind(chat)
        .bind(device)
        .execute(pool)
        .await
        .unwrap();
}

/// The device's shell connector offers its task, as the host does every loop.
async fn offer(pool: &PgPool, device: &str, task: uuid::Uuid) {
    host_action(
        pool,
        "owner",
        device,
        Action::Offer {
            task,
            dynamic: true,
            command: "/bin/sh".into(),
            cwd: "/home/me".into(),
            user: "me".into(),
        },
    )
    .await
    .unwrap();
}

async fn command(
    pool: &PgPool,
    workspace: &str,
    chat: &str,
    device: &str,
    text: &str,
    timeout: Option<u32>,
) -> Result<uuid::Uuid, crate::error::ApiError> {
    let id = uuid::Uuid::new_v4();
    runtime_request(
        pool,
        "owner",
        workspace,
        chat,
        Request::Command {
            device_id: Some(device.into()),
            command: text.into(),
            cwd: None,
            request_id: id,
            timeout_seconds: timeout,
        },
    )
    .await?;
    Ok(id)
}

async fn claim(pool: &PgPool, device: &str, task: uuid::Uuid) -> Value {
    host_action(pool, "owner", device, Action::Claim { task })
        .await
        .unwrap()
}

async fn check(pool: &PgPool, device: &str, task: uuid::Uuid, request: uuid::Uuid) -> Value {
    host_action(
        pool,
        "owner",
        device,
        Action::Check {
            task,
            request,
            output: Some("partial".into()),
        },
    )
    .await
    .unwrap()
}

async fn state_of(pool: &PgPool, workspace: &str, chat: &str, id: uuid::Uuid) -> Value {
    results_for(pool, "owner", workspace, chat)
        .await
        .unwrap()
        .into_iter()
        .find(|row| row["id"] == id.to_string())
        .map(|row| json!({"state":row["state"],"status":row["result"]["status"]}))
        .unwrap_or(Value::Null)
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL"]
async fn approved_command_runs_once_with_its_deadline_and_streams_output() {
    let Some(pool) = database().await else { return };
    let task = uuid::Uuid::new_v4();
    attach(&pool, "w", "chat", "mac").await;
    offer(&pool, "mac", task).await;
    let id = command(&pool, "w", "chat", "mac", "cargo test", Some(1800))
        .await
        .unwrap();
    assert_eq!(
        state_of(&pool, "w", "chat", id).await,
        json!({"state":"pending","status":"Waiting for approval"})
    );
    // Nothing runs before the owner decides.
    assert_eq!(claim(&pool, "mac", task).await, Value::Null);
    let pending = pending_for(&pool, "owner", "w", "chat").await.unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0]["command"], "cargo test");
    assert_eq!(pending[0]["timeoutMs"], 1_800_000);
    // Another owner can neither see nor decide it.
    assert!(
        pending_for(&pool, "intruder", "w", "chat")
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        decide_for(&pool, "intruder", "w", "chat", id, Decision::Once)
            .await
            .is_err()
    );
    decide_for(&pool, "owner", "w", "chat", id, Decision::Once)
        .await
        .unwrap();
    // A decision is final.
    assert!(
        decide_for(&pool, "owner", "w", "chat", id, Decision::Deny)
            .await
            .is_err()
    );
    let claimed = claim(&pool, "mac", task).await;
    assert_eq!(
        claimed,
        json!({"id":id,"command":"cargo test","cwd":"/home/me","timeoutMs":1_800_000})
    );
    assert_eq!(claim(&pool, "mac", task).await, Value::Null, "claimed once");
    assert_eq!(check(&pool, "mac", task, id).await, json!(true));
    let rows = results_for(&pool, "owner", "w", "chat").await.unwrap();
    assert_eq!(rows[0]["state"], "running");
    assert_eq!(rows[0]["result"]["output"], "partial");
    host_action(
        &pool,
        "owner",
        "mac",
        Action::Finish {
            task,
            request: id,
            output: "ok".into(),
            status: "exit status: 0".into(),
        },
    )
    .await
    .unwrap();
    assert_eq!(
        state_of(&pool, "w", "chat", id).await,
        json!({"state":"finished","status":"exit status: 0"})
    );
    // Its once-approval does not cover a later command.
    let next = command(&pool, "w", "chat", "mac", "ls", None)
        .await
        .unwrap();
    assert_eq!(claim(&pool, "mac", task).await, Value::Null);
    let pending = pending_for(&pool, "owner", "w", "chat").await.unwrap();
    assert_eq!(pending[0]["id"], next.to_string());
    assert_eq!(pending[0]["timeoutMs"], 600_000, "default deadline");
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL"]
async fn session_and_always_grants_cover_only_their_scope_and_end_on_revoke_or_detach() {
    let Some(pool) = database().await else { return };
    let task = uuid::Uuid::new_v4();
    for (workspace, chat) in [("w", "chat"), ("w", "chat2"), ("w2", "chat")] {
        attach(&pool, workspace, chat, "mac").await;
    }
    offer(&pool, "mac", task).await;
    let first = command(&pool, "w", "chat", "mac", "a", None).await.unwrap();
    decide_for(&pool, "owner", "w", "chat", first, Decision::Session)
        .await
        .unwrap();
    assert_eq!(claim(&pool, "mac", task).await["id"], first.to_string());
    // The same chat's next command needs no decision; another chat's does.
    let same = command(&pool, "w", "chat", "mac", "b", None).await.unwrap();
    let elsewhere = command(&pool, "w", "chat2", "mac", "c", None)
        .await
        .unwrap();
    assert_eq!(claim(&pool, "mac", task).await["id"], same.to_string());
    assert_eq!(claim(&pool, "mac", task).await, Value::Null);
    assert_eq!(
        state_of(&pool, "w", "chat2", elsewhere).await["state"],
        "pending"
    );
    // Detaching ends the chat's grant and its requests, including a running one.
    assert_eq!(check(&pool, "mac", task, same).await, json!(true));
    sqlx::query("DELETE FROM api_bridge_attachments WHERE workspace_id='w' AND chat_id='chat'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(check(&pool, "mac", task, same).await, json!(false));
    assert!(
        results_for(&pool, "owner", "w", "chat")
            .await
            .unwrap()
            .is_empty()
    );
    attach(&pool, "w", "chat", "mac").await;
    let after = command(&pool, "w", "chat", "mac", "d", None).await.unwrap();
    assert_eq!(
        state_of(&pool, "w", "chat", after).await["state"],
        "pending"
    );

    // "Always" covers the owner's other chats on this computer only.
    decide_for(&pool, "owner", "w", "chat2", elsewhere, Decision::Always)
        .await
        .unwrap();
    assert_eq!(claim(&pool, "mac", task).await["id"], elsewhere.to_string());
    let other_computer = uuid::Uuid::new_v4();
    attach(&pool, "w2", "chat", "linux").await;
    offer(&pool, "linux", other_computer).await;
    let linux = command(&pool, "w2", "chat", "linux", "e", None)
        .await
        .unwrap();
    assert_eq!(
        state_of(&pool, "w2", "chat", linux).await["state"],
        "pending"
    );
    let covered = command(&pool, "w2", "chat", "mac", "f", None)
        .await
        .unwrap();
    assert_eq!(
        state_of(&pool, "w2", "chat", covered).await["state"],
        "approved"
    );
    assert_eq!(claim(&pool, "mac", task).await["id"], covered.to_string());
    // Revoking stops work that relied on it.
    assert_eq!(check(&pool, "mac", task, covered).await, json!(true));
    sqlx::query(
        "DELETE FROM api_bridge_always_grants WHERE owner_id='owner' AND enrollment_id='mac'",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(check(&pool, "mac", task, covered).await, json!(false));
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL"]
async fn denied_and_stopped_requests_never_run_and_keep_their_outcome() {
    let Some(pool) = database().await else { return };
    let task = uuid::Uuid::new_v4();
    attach(&pool, "w", "chat", "mac").await;
    offer(&pool, "mac", task).await;
    let denied = command(&pool, "w", "chat", "mac", "rm -rf ~", None)
        .await
        .unwrap();
    decide_for(&pool, "owner", "w", "chat", denied, Decision::Deny)
        .await
        .unwrap();
    assert_eq!(claim(&pool, "mac", task).await, Value::Null);
    assert_eq!(
        state_of(&pool, "w", "chat", denied).await,
        json!({"state":"denied","status":"Denied"})
    );

    // Stopped before approval: it can no longer be approved or claimed.
    let waiting = command(&pool, "w", "chat", "mac", "sleep 1", None)
        .await
        .unwrap();
    cancel_for(&pool, "owner", "w", "chat", waiting)
        .await
        .unwrap();
    assert!(
        pending_for(&pool, "owner", "w", "chat")
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        decide_for(&pool, "owner", "w", "chat", waiting, Decision::Once)
            .await
            .is_err()
    );
    assert_eq!(claim(&pool, "mac", task).await, Value::Null);

    // Stopped while running: the host's next check stops it, and its own
    // late result does not replace the stop.
    let running = command(&pool, "w", "chat", "mac", "sleep 100", None)
        .await
        .unwrap();
    decide_for(&pool, "owner", "w", "chat", running, Decision::Once)
        .await
        .unwrap();
    assert_eq!(claim(&pool, "mac", task).await["id"], running.to_string());
    assert_eq!(check(&pool, "mac", task, running).await, json!(true));
    cancel_for(&pool, "owner", "w", "chat", running)
        .await
        .unwrap();
    assert_eq!(check(&pool, "mac", task, running).await, json!(false));
    host_action(
        &pool,
        "owner",
        "mac",
        Action::Finish {
            task,
            request: running,
            output: String::new(),
            status: "authorization ended".into(),
        },
    )
    .await
    .unwrap();
    let rows = results_for(&pool, "owner", "w", "chat").await.unwrap();
    let row = rows
        .iter()
        .find(|r| r["id"] == running.to_string())
        .unwrap();
    assert_eq!(row["state"], "cancelled");
    assert_eq!(
        row["result"]["output"], "partial",
        "keeps output seen so far"
    );
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL"]
async fn silent_or_overdue_runs_show_unknown_and_are_never_claimed_again() {
    let Some(pool) = database().await else { return };
    let task = uuid::Uuid::new_v4();
    attach(&pool, "w", "chat", "mac").await;
    offer(&pool, "mac", task).await;
    let silent = command(&pool, "w", "chat", "mac", "make", Some(3600))
        .await
        .unwrap();
    decide_for(&pool, "owner", "w", "chat", silent, Decision::Session)
        .await
        .unwrap();
    assert_eq!(claim(&pool, "mac", task).await["id"], silent.to_string());
    // Long runs stay "running" while the host keeps reporting...
    sqlx::query("UPDATE api_bridge_runs SET claimed_at=now()-interval '30 minutes' WHERE request_id=$1::text::uuid")
        .bind(silent.to_string())
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(check(&pool, "mac", task, silent).await, json!(true));
    assert_eq!(
        state_of(&pool, "w", "chat", silent).await["state"],
        "running"
    );
    // ...and turn unknown once it goes quiet. Nothing re-runs it.
    sqlx::query("UPDATE api_bridge_runs SET heartbeat_at=now()-interval '81 seconds' WHERE request_id=$1::text::uuid")
        .bind(silent.to_string())
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        state_of(&pool, "w", "chat", silent).await,
        json!({"state":"unknown","status":"Outcome unknown"})
    );
    assert_eq!(claim(&pool, "mac", task).await, Value::Null);

    // Past its own deadline a run is no longer authorized, even while reporting.
    let overdue = command(&pool, "w", "chat", "mac", "sleep 999", Some(60))
        .await
        .unwrap();
    assert_eq!(claim(&pool, "mac", task).await["id"], overdue.to_string());
    sqlx::query("UPDATE api_bridge_runs SET claimed_at=now()-interval '141 seconds' WHERE request_id=$1::text::uuid")
        .bind(overdue.to_string())
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(check(&pool, "mac", task, overdue).await, json!(false));
    assert_eq!(
        state_of(&pool, "w", "chat", overdue).await["state"],
        "unknown"
    );
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL"]
async fn requests_are_bounded_idempotent_and_bound_to_their_chat() {
    let Some(pool) = database().await else { return };
    let task = uuid::Uuid::new_v4();
    attach(&pool, "w", "chat", "mac").await;
    offer(&pool, "mac", task).await;
    for timeout in [0, 3601] {
        let error = command(&pool, "w", "chat", "mac", "pwd", Some(timeout))
            .await
            .unwrap_err();
        assert_eq!(error.code, "invalid_computer_timeout");
    }
    // An offline computer is reported as such, attached or not.
    assert_eq!(
        command(&pool, "w", "chat", "linux", "pwd", None)
            .await
            .unwrap_err()
            .code,
        "computer_offline"
    );
    attach(&pool, "w", "chat", "linux").await;
    assert_eq!(
        command(&pool, "w", "chat", "linux", "pwd", None)
            .await
            .unwrap_err()
            .code,
        "computer_offline"
    );
    // Another owner's enrollment is never reachable from this chat, and
    // the owner's computers never serve another owner's chat.
    assert_eq!(
        command(&pool, "w", "chat", "pc", "pwd", None)
            .await
            .unwrap_err()
            .code,
        "computer_not_found"
    );
    assert_eq!(
        command(&pool, "other-w", "chat", "mac", "pwd", None)
            .await
            .unwrap_err()
            .code,
        "bridge_chat_unavailable"
    );

    // A retried submission is recognized; the same ID from another chat is not.
    let id = uuid::Uuid::new_v4();
    let submit = |chat: &'static str| {
        let pool = pool.clone();
        async move {
            runtime_request(
                &pool,
                "owner",
                "w",
                chat,
                Request::Command {
                    device_id: Some("mac".into()),
                    command: "pwd".into(),
                    cwd: None,
                    request_id: id,
                    timeout_seconds: None,
                },
            )
            .await
        }
    };
    submit("chat").await.unwrap();
    submit("chat").await.unwrap();
    attach(&pool, "w", "chat2", "mac").await;
    assert_eq!(
        submit("chat2").await.unwrap_err().code,
        "computer_request_id_reused"
    );
    assert_eq!(
        pending_for(&pool, "owner", "w", "chat")
            .await
            .unwrap()
            .len(),
        1
    );

    // A chat can't pile up unbounded approvals.
    for _ in 1..10 {
        command(&pool, "w", "chat", "mac", "pwd", None)
            .await
            .unwrap();
    }
    assert_eq!(
        command(&pool, "w", "chat", "mac", "pwd", None)
            .await
            .unwrap_err()
            .code,
        "too_many_pending_computer_requests"
    );
    // Output a host publishes is bounded.
    let error = host_action(
        &pool,
        "owner",
        "mac",
        Action::Check {
            task,
            request: id,
            output: Some("x".repeat(98_305)),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "output_too_large");
}

/// The agent's default target, without a device ID.
async fn on_primary(pool: &PgPool, text: &str) -> Result<Value, crate::error::ApiError> {
    runtime_request(
        pool,
        "owner",
        "w",
        "chat",
        Request::Command {
            device_id: None,
            command: text.into(),
            cwd: None,
            request_id: uuid::Uuid::new_v4(),
            timeout_seconds: None,
        },
    )
    .await
}

fn id_of(created: &Value) -> uuid::Uuid {
    uuid::Uuid::parse_str(created["id"].as_str().unwrap()).unwrap()
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL"]
async fn another_computer_runs_only_when_named_and_keeps_its_own_approvals() {
    let Some(pool) = database().await else { return };
    let (mac, linux) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    offer(&pool, "mac", mac).await;
    offer(&pool, "linux", linux).await;
    primary_for(&pool, "owner", "w", "chat", "mac", Some("cmd-1"))
        .await
        .unwrap();
    // The owner's other computers need no attaching; they run when named.
    // The default still goes to the primary...
    let default = on_primary(&pool, "pwd").await.unwrap();
    assert_eq!(default["deviceId"], "mac");
    // ...and the secondary only when named, shown as such.
    let named = command(&pool, "w", "chat", "linux", "uname", None)
        .await
        .unwrap();
    let pending = pending_for(&pool, "owner", "w", "chat").await.unwrap();
    let secondary = pending
        .iter()
        .find(|row| row["id"] == named.to_string())
        .unwrap();
    assert_eq!(
        (
            secondary["computerName"].as_str(),
            secondary["role"].as_str()
        ),
        (Some("Build box"), Some("secondary"))
    );
    // "Always" on the primary never covers the secondary.
    decide_for(
        &pool,
        "owner",
        "w",
        "chat",
        id_of(&default),
        Decision::Always,
    )
    .await
    .unwrap();
    let again = command(&pool, "w", "chat", "linux", "uname -a", None)
        .await
        .unwrap();
    assert_eq!(
        state_of(&pool, "w", "chat", again).await["state"],
        "pending"
    );
    let covered = id_of(&on_primary(&pool, "ls").await.unwrap());
    assert_eq!(
        state_of(&pool, "w", "chat", covered).await["state"],
        "approved"
    );
    // The agent sees which is which.
    let computers = runtime_request(&pool, "owner", "w", "chat", Request::Computers)
        .await
        .unwrap();
    let roles: Vec<_> = computers
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["name"].as_str().unwrap(), c["role"].as_str().unwrap()))
        .collect();
    assert_eq!(roles, [("Mac", "primary"), ("Build box", "secondary")]);
}

async fn submit_as(
    pool: &PgPool,
    id: uuid::Uuid,
    device: &str,
) -> Result<Value, crate::error::ApiError> {
    runtime_request(
        pool,
        "owner",
        "w",
        "chat",
        Request::Command {
            device_id: Some(device.into()),
            command: "make".into(),
            cwd: None,
            request_id: id,
            timeout_seconds: None,
        },
    )
    .await
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL"]
async fn a_request_id_never_runs_again_after_detach_and_retries_survive_going_offline() {
    let Some(pool) = database().await else { return };
    let task = uuid::Uuid::new_v4();
    attach(&pool, "w", "chat", "mac").await;
    offer(&pool, "mac", task).await;
    let id = uuid::Uuid::new_v4();
    submit_as(&pool, id, "mac").await.unwrap();
    // The computer drops off; a retry of the same submission is still
    // recognized instead of failing as offline.
    sqlx::query("UPDATE api_bridge_tasks SET expires_at=now()-interval '1 second'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        submit_as(&pool, id, "mac").await.unwrap()["id"],
        id.to_string()
    );
    // Detach deletes its rows; the same ID is refused after reattaching.
    sqlx::query("DELETE FROM api_bridge_attachments")
        .execute(&pool)
        .await
        .unwrap();
    attach(&pool, "w", "chat", "mac").await;
    offer(&pool, "mac", task).await;
    assert_eq!(
        submit_as(&pool, id, "mac").await.unwrap_err().code,
        "computer_request_settled"
    );
    assert!(
        pending_for(&pool, "owner", "w", "chat")
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL"]
async fn revoking_always_returns_unstarted_requests_to_waiting() {
    let Some(pool) = database().await else { return };
    attach(&pool, "w", "chat", "mac").await;
    sqlx::query("INSERT INTO api_bridge_always_grants VALUES ('owner','mac')")
        .execute(&pool)
        .await
        .unwrap();
    let id = command(&pool, "w", "chat", "mac", "make", None).await;
    // Offline at first: queue it while the computer reconnects.
    assert_eq!(id.unwrap_err().code, "computer_offline");
    let task = uuid::Uuid::new_v4();
    offer(&pool, "mac", task).await;
    let id = command(&pool, "w", "chat", "mac", "make", None)
        .await
        .unwrap();
    assert_eq!(state_of(&pool, "w", "chat", id).await["state"], "approved");
    super::bridge_approvals::revoke_always_for(&pool, "owner", "mac")
        .await
        .unwrap();
    assert_eq!(state_of(&pool, "w", "chat", id).await["state"], "pending");
    // Granting "always" again later doesn't revive the old approval.
    sqlx::query("INSERT INTO api_bridge_always_grants VALUES ('owner','mac')")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(claim(&pool, "mac", task).await, Value::Null);
}
// Team workspaces: computers belong to a person, and a shared chat's commands
// run on the computers of whoever sent the message the agent is answering.

use super::bridge_approvals::{Who, member_departed, revoke_always_for};
use super::bridge_tasks::{computers_for, hint, owners_for};

const TEAM: &str = "organization:team";

/// A member of the team workspace, as the bridge sees them.
fn member(person: &'static str, name: &'static str) -> Who<'static> {
    Who {
        person,
        account: TEAM,
        name: Some(name),
        revision: None,
    }
}

async fn offer_as(pool: &PgPool, person: &str, device: &str) -> uuid::Uuid {
    let task = uuid::Uuid::new_v4();
    host_action(
        pool,
        person,
        device,
        Action::Offer {
            task,
            dynamic: true,
            command: "/bin/zsh".into(),
            cwd: format!("/Users/{person}"),
            user: person.into(),
        },
    )
    .await
    .unwrap();
    task
}

async fn run_as(
    pool: &PgPool,
    who: Who<'_>,
    workspace: &str,
    device: Option<&str>,
    text: &str,
) -> Result<Value, crate::error::ApiError> {
    runtime_request(
        pool,
        who,
        workspace,
        "chat",
        Request::Command {
            device_id: device.map(str::to_owned),
            command: text.into(),
            cwd: None,
            request_id: uuid::Uuid::new_v4(),
            timeout_seconds: None,
        },
    )
    .await
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL"]
async fn teammates_in_one_shared_chat_each_use_their_own_computers() {
    let Some(pool) = database().await else { return };
    let (alice, bruno) = (member("alice", "Alice"), member("bruno", "Bruno"));
    let alice_task = offer_as(&pool, "alice", "alice-mac").await;
    let bruno_task = offer_as(&pool, "bruno", "bruno-mac").await;
    // Each proves their own message: a message someone else sent is never
    // theirs to claim, and their computer never serves another's claim.
    assert_eq!(
        primary_for(&pool, alice, "team-w", "chat", "alice-mac", Some("cmd-b"))
            .await
            .unwrap_err()
            .code,
        "bridge_message_unavailable"
    );
    assert!(
        primary_for(&pool, alice, "team-w", "chat", "bruno-mac", Some("cmd-a"))
            .await
            .is_err()
    );
    primary_for(&pool, alice, "team-w", "chat", "alice-mac", Some("cmd-a"))
        .await
        .unwrap();
    primary_for(&pool, bruno, "team-w", "chat", "bruno-mac", Some("cmd-b"))
        .await
        .unwrap();
    // Each has their own primary in the same chat.
    let mine = run_as(&pool, alice, "team-w", None, "make").await.unwrap();
    let theirs = run_as(&pool, bruno, "team-w", None, "make").await.unwrap();
    assert_eq!(mine["deviceId"], "alice-mac");
    assert_eq!(theirs["deviceId"], "bruno-mac");
    assert_eq!(theirs["ownerName"], "Bruno");
    // Another member's computer is never reachable, even by its ID.
    assert_eq!(
        run_as(&pool, alice, "team-w", Some("bruno-mac"), "ls")
            .await
            .unwrap_err()
            .code,
        "computer_not_found"
    );
    // The agent sees only the sender's computers, named as theirs.
    let listed = computers_for(&pool, bruno, "team-w", "chat").await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(
        (
            &listed[0]["deviceId"],
            &listed[0]["owner"],
            &listed[0]["role"]
        ),
        (&json!("bruno-mac"), &json!("Bruno"), &json!("primary"))
    );
    // Each member sees and decides only requests for their own computers.
    let pending = pending_for(&pool, alice, "team-w", "chat").await.unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0]["id"], mine["id"]);
    assert!(
        decide_for(
            &pool,
            alice,
            "team-w",
            "chat",
            id_of(&theirs),
            Decision::Once
        )
        .await
        .is_err()
    );
    assert!(
        cancel_for(&pool, alice, "team-w", "chat", id_of(&theirs))
            .await
            .is_ok()
    );
    assert_eq!(
        pending_for(&pool, bruno, "team-w", "chat")
            .await
            .unwrap()
            .len(),
        1,
        "stopping someone else's request does nothing"
    );
    // "This chat" for Alice never covers Bruno's computer.
    decide_for(
        &pool,
        alice,
        "team-w",
        "chat",
        id_of(&mine),
        Decision::Session,
    )
    .await
    .unwrap();
    let again = run_as(&pool, alice, "team-w", None, "make test")
        .await
        .unwrap();
    let other = run_as(&pool, bruno, "team-w", None, "make test")
        .await
        .unwrap();
    let rows = results_for(&pool, alice, "team-w", "chat").await.unwrap();
    assert_eq!(rows.len(), 2, "only Alice's own requests: {rows:?}");
    assert!(rows.iter().all(|r| r["deviceId"] == "alice-mac"));
    assert_eq!(
        rows.iter().find(|r| r["id"] == again["id"]).unwrap()["state"],
        "approved"
    );
    let bruno_rows = results_for(&pool, bruno, "team-w", "chat").await.unwrap();
    assert_eq!(
        bruno_rows.iter().find(|r| r["id"] == other["id"]).unwrap()["state"],
        "pending"
    );
    // Only each computer's own approvals reach it.
    assert_eq!(
        host_action(
            &pool,
            "bruno",
            "bruno-mac",
            Action::Claim { task: bruno_task }
        )
        .await
        .unwrap(),
        Value::Null
    );
    let claimed = host_action(
        &pool,
        "alice",
        "alice-mac",
        Action::Claim { task: alice_task },
    )
    .await
    .unwrap();
    assert_eq!(claimed["id"], mine["id"]);
    // Teammates' transcripts can say whose computer ran a command, without
    // its output.
    let labels = owners_for(&pool, bruno, "team-w", "chat").await.unwrap();
    assert!(!labels.is_empty());
    assert!(labels.iter().all(|l| l["ownerName"] == "Alice"
        && l["computer"] == "MacBook"
        && l.get("result").is_none()));
    // The approval hint reaches only the computer owner's apps.
    hint(&pool, id_of(&other)).await.unwrap();
    let (owner, payload): (String, Value) = sqlx::query_as(
        "SELECT owner_id,payload FROM zuse_rust_account_event_outbox ORDER BY outbox_id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (owner.as_str(), payload),
        (TEAM, json!({"actorId":"bruno"}))
    );
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL"]
async fn losing_edit_cancels_approved_requests_and_session_grants() {
    let Some(pool) = database().await else { return };
    let alice = member("alice", "Alice");
    let bruno = member("bruno", "Bruno");
    offer_as(&pool, "alice", "alice-mac").await;
    offer_as(&pool, "bruno", "bruno-mac").await;
    let request = run_as(&pool, alice, "team-w", Some("alice-mac"), "same")
        .await
        .unwrap();
    let other = run_as(&pool, bruno, "team-w", Some("bruno-mac"), "same")
        .await
        .unwrap();
    decide_for(
        &pool,
        alice,
        "team-w",
        "chat",
        id_of(&request),
        Decision::Session,
    )
    .await
    .unwrap();
    let mut tx = pool.begin().await.unwrap();
    super::bridge_approvals::revoke_chat_edit(&mut tx, "team-w", "alice")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let own = results_for(&pool, alice, "team-w", "chat").await.unwrap();
    assert_eq!(own[0]["state"], "cancelled");
    assert_eq!(own[0]["deviceId"], "alice-mac");
    assert_eq!(own[0]["ownerName"], "Alice");
    let labels = owners_for(&pool, bruno, "team-w", "chat").await.unwrap();
    assert_eq!(labels[0]["id"], request["id"]);
    assert_eq!(
        results_for(&pool, bruno, "team-w", "chat").await.unwrap()[0]["id"],
        other["id"]
    );
    let grants: i64 = sqlx::query_scalar("SELECT count(*) FROM api_bridge_session_grants WHERE workspace_id='team-w' AND owner_id='alice'")
        .fetch_one(&pool).await.unwrap();
    assert_eq!(grants, 0);
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL"]
async fn the_sender_is_whoever_sent_the_message_the_agent_is_answering() {
    let Some(pool) = database().await else { return };
    let sender = || async {
        let mut conn = pool.acquire().await.unwrap();
        crate::runtime::bridge_sender(&mut conn, "team-w", "chat")
            .await
            .unwrap()
    };
    sqlx::query("DELETE FROM zuse_rust_task_command_execution WHERE workspace_id='team-w'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(sender().await, None, "no message yet");
    // Alice created the chat with her first message.
    sqlx::raw_sql(
        "INSERT INTO zuse_rust_task_command_execution VALUES ('team-w','cmd-a','chat','m-a',1000)",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(sender().await.as_deref(), Some("alice"));
    // An admitted but unapplied send does not change whose turn is active.
    sqlx::raw_sql(
        "INSERT INTO zuse_rust_task_command_execution VALUES ('team-w','cmd-b','chat','m-b',2000,'queued')",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(sender().await.as_deref(), Some("alice"));
    sqlx::query("UPDATE zuse_rust_task_command_execution SET state='running' WHERE workspace_id='team-w' AND command_id='cmd-b'")
        .execute(&pool).await.unwrap();
    assert_eq!(sender().await.as_deref(), Some("bruno"));
    // Alice stopping the turn (no message) doesn't change whose it is.
    sqlx::raw_sql(
        "INSERT INTO zuse_rust_task_command_actions VALUES ('team-w','stop-a','chat','alice',3000);
         INSERT INTO zuse_rust_task_command_execution VALUES ('team-w','stop-a','chat',NULL,3000)",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(sender().await.as_deref(), Some("bruno"));
    // A message Alice queued counts once it is sent.
    sqlx::raw_sql(
        "INSERT INTO zuse_rust_task_command_queue VALUES ('team-w','chat','q-1','alice','queue:1');
         INSERT INTO zuse_rust_task_command_execution VALUES ('team-w','queue:1','chat','m-q',4000)",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(sender().await.as_deref(), Some("alice"));

    // The creator's computer is never used for a teammate's message: Bruno
    // hasn't sent from an enabled computer, so he has no default, even
    // though Alice (the creator) does.
    offer_as(&pool, "alice", "alice-mac").await;
    assert_eq!(
        primary_for(
            &pool,
            member("alice", "Alice"),
            "team-w",
            "chat",
            "alice-mac",
            Some("stop-a")
        )
        .await
        .unwrap_err()
        .code,
        "bridge_message_unavailable"
    );
    primary_for(
        &pool,
        member("alice", "Alice"),
        "team-w",
        "chat",
        "alice-mac",
        Some("cmd-a"),
    )
    .await
    .unwrap();
    assert_eq!(
        run_as(&pool, member("bruno", "Bruno"), "team-w", None, "ls")
            .await
            .unwrap_err()
            .code,
        "no_primary_computer"
    );
    // The agent sees only Bruno's own computer, which isn't his default.
    let listed = computers_for(&pool, member("bruno", "Bruno"), "team-w", "chat")
        .await
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(
        (&listed[0]["deviceId"], &listed[0]["role"]),
        (&json!("bruno-mac"), &json!("secondary"))
    );
}

/// A team Intern always acts as its owner: a teammate's message makes the
/// teammate its author, never the person whose computers, GitHub access and
/// agent accounts the turn uses. An ordinary team chat still acts as its
/// sender.
#[tokio::test]
#[ignore = "requires isolated PostgreSQL"]
async fn a_team_intern_acts_as_its_owner_whoever_sent_the_message() {
    let Some(pool) = database().await else { return };
    let sender = || async {
        let mut conn = pool.acquire().await.unwrap();
        crate::runtime::bridge_sender(&mut conn, "team-w", "chat")
            .await
            .unwrap()
    };
    // Bruno sent the message the agent is answering.
    assert_eq!(sender().await.as_deref(), Some("bruno"));
    sqlx::raw_sql(
        "ALTER TABLE api_cloud_workspaces ADD COLUMN request_config jsonb NOT NULL DEFAULT '{}';
         UPDATE api_cloud_workspaces SET request_config='{\"computerPurpose\":\"zapper\",\"rustActorId\":\"alice\",
             \"sharingPolicy\":{\"audience\":\"private\",\"permission\":\"view\",\"creatorSubject\":\"alice\",
             \"creatorMembershipId\":\"alice-member\",\"grants\":[],\"revision\":1}}' WHERE workspace_id='team-w'",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(sender().await.as_deref(), Some("alice"));
    // Its scheduled check-in (2026-12-21) has no human sender and no active
    // message: it still acts as its owner, so its first hand-off to a
    // worker thread is admitted rather than refused as "source actor
    // unavailable".
    sqlx::query("DELETE FROM zuse_rust_task_command_execution WHERE workspace_id='team-w'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(sender().await.as_deref(), Some("alice"));
    let mut conn = pool.acquire().await.unwrap();
    assert_eq!(
        crate::runtime::cloud_orchestration::orchestration_sender(&mut conn, "team-w", "chat")
            .await
            .unwrap(),
        "alice"
    );
    drop(conn);
    // An ordinary team chat with no message still acts as no one.
    sqlx::raw_sql(
        "UPDATE api_cloud_workspaces SET request_config='{}' WHERE workspace_id='team-w'",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(sender().await, None);
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL"]
async fn always_grants_hold_only_in_the_account_they_were_granted_in() {
    let Some(pool) = database().await else { return };
    let alice = member("alice", "Alice");
    offer_as(&pool, "alice", "alice-mac").await;
    let team = run_as(&pool, alice, "team-w", Some("alice-mac"), "ls")
        .await
        .unwrap();
    decide_for(
        &pool,
        alice,
        "team-w",
        "chat",
        id_of(&team),
        Decision::Always,
    )
    .await
    .unwrap();
    // Later commands in the workspace's chats run without asking...
    let later = run_as(&pool, alice, "team-w", Some("alice-mac"), "pwd")
        .await
        .unwrap();
    let state = |who: Who<'static>, workspace: &'static str, id: Value| {
        let pool = pool.clone();
        async move {
            results_for(&pool, who, workspace, "chat")
                .await
                .unwrap()
                .into_iter()
                .find(|r| r["id"] == id)
                .unwrap()["state"]
                .clone()
        }
    };
    assert_eq!(
        state(alice, "team-w", later["id"].clone()).await,
        "approved"
    );
    // ...but not in her personal chats, and the reverse holds too.
    let personal = run_as(&pool, "alice".into(), "alice-w", Some("alice-mac"), "pwd")
        .await
        .unwrap();
    assert_eq!(
        state("alice".into(), "alice-w", personal["id"].clone()).await,
        "pending"
    );
    decide_for(
        &pool,
        "alice",
        "alice-w",
        "chat",
        id_of(&personal),
        Decision::Always,
    )
    .await
    .unwrap();
    let grants: Vec<String> = sqlx::query_scalar(
        "SELECT account_id FROM api_bridge_always_grants WHERE owner_id='alice' ORDER BY account_id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(grants, ["alice", TEAM]);
    // Revoking in the workspace leaves the personal grant, and sends the
    // workspace's unstarted requests back to waiting.
    revoke_always_for(&pool, alice, "alice-mac").await.unwrap();
    assert_eq!(state(alice, "team-w", later["id"].clone()).await, "pending");
    let personal_again = run_as(&pool, "alice".into(), "alice-w", Some("alice-mac"), "id")
        .await
        .unwrap();
    assert_eq!(
        state("alice".into(), "alice-w", personal_again["id"].clone()).await,
        "approved"
    );
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL"]
async fn a_member_leaving_stops_their_computers_serving_the_workspace() {
    let Some(pool) = database().await else { return };
    let (alice, bruno) = (member("alice", "Alice"), member("bruno", "Bruno"));
    let task = offer_as(&pool, "bruno", "bruno-mac").await;
    offer_as(&pool, "alice", "alice-mac").await;
    primary_for(&pool, bruno, "team-w", "chat", "bruno-mac", Some("cmd-b"))
        .await
        .unwrap();
    let pending = run_as(&pool, bruno, "team-w", None, "rm -rf build")
        .await
        .unwrap();
    assert_eq!(pending["deviceId"], "bruno-mac");
    let running = run_as(&pool, bruno, "team-w", None, "sleep 60")
        .await
        .unwrap();
    decide_for(
        &pool,
        bruno,
        "team-w",
        "chat",
        id_of(&running),
        Decision::Session,
    )
    .await
    .unwrap();
    let claimed = host_action(&pool, "bruno", "bruno-mac", Action::Claim { task })
        .await
        .unwrap();
    assert_eq!(claimed["id"], running["id"]);
    // Approved by "this chat", not started yet.
    let approved = run_as(&pool, bruno, "team-w", None, "make").await.unwrap();
    assert_eq!(state_in(&pool, bruno, &approved).await, json!("approved"));
    let alices = run_as(&pool, alice, "team-w", Some("alice-mac"), "ls")
        .await
        .unwrap();
    // His "always" in this workspace goes; the one for his personal chats
    // is his to keep.
    sqlx::query(
        "INSERT INTO api_bridge_always_grants VALUES ('bruno','bruno-mac','organization:team'),
            ('bruno','bruno-mac','bruno')",
    )
    .execute(&pool)
    .await
    .unwrap();

    let mut conn = pool.acquire().await.unwrap();
    member_departed(&mut conn, TEAM, "bruno").await.unwrap();
    drop(conn);
    // Nothing of his runs in the workspace any more: unstarted requests are
    // gone and the running one stops at its next check.
    assert!(
        pending_for(&pool, bruno, "team-w", "chat")
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        results_for(&pool, bruno, "team-w", "chat")
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        host_action(&pool, "bruno", "bruno-mac", Action::Claim { task })
            .await
            .unwrap(),
        Value::Null
    );
    assert_eq!(
        host_action(
            &pool,
            "bruno",
            "bruno-mac",
            Action::Check {
                task,
                request: id_of(&running),
                output: None,
            },
        )
        .await
        .unwrap(),
        json!(false)
    );
    let left: Vec<String> = sqlx::query_scalar(
        "SELECT account_id FROM api_bridge_always_grants WHERE owner_id='bruno'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(left, ["bruno"]);
    let primaries: i64 =
        sqlx::query_scalar("SELECT count(*) FROM api_bridge_primaries WHERE owner_id='bruno'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(primaries, 0);
    // His computers stay his; teammates' requests are untouched.
    assert_eq!(
        pending_for(&pool, alice, "team-w", "chat").await.unwrap()[0]["id"],
        alices["id"]
    );
    let computers: i64 =
        sqlx::query_scalar("SELECT count(*) FROM api_bridge_computers WHERE owner_id='bruno'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(computers, 1);
}

async fn state_in(pool: &PgPool, who: Who<'_>, created: &Value) -> Value {
    results_for(pool, who, "team-w", "chat")
        .await
        .unwrap()
        .into_iter()
        .find(|r| r["id"] == created["id"])
        .map_or(Value::Null, |r| r["state"].clone())
}
