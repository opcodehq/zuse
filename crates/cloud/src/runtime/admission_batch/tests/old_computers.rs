//! What computers from older releases are sent: one from before the server
//! accepted messages is never brought back, and one that reads commands
//! strictly gets nothing it does not know.
use super::asset_release::{DISK, SESSION, WS, access, execute, run, upload};
use super::message_record::{attempt, drain, idle, progress, queue, restarted, sealed, send};
use super::*;
use crate::runtime::messages::refusal;
use zuse_protocol::cloud_lifecycle::Action;
use zuse_protocol::cloud_task_commands::{self as w, ExecutionState as E};
use zuse_protocol::messages::RefusalReason;

const RECREATE: &str = "cloud_computer_recreate_required";

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn an_archived_computer_from_before_server_messages_is_not_brought_back() {
    let f = idle().await;
    let archive = "UPDATE api_cloud_workspaces SET state='archived',desired_state='archived' WHERE workspace_id=$1";
    sqlx::query(archive)
        .bind(WS)
        .execute(&f.pool)
        .await
        .unwrap();
    // One the server accepts messages for is not refused for its age.
    let current = f
        .control
        .lifecycle_action(WS, &access(), Action::Unarchive, Some("current"), f.now)
        .await;
    assert_ne!(current.err().map(|refused| refused.code), Some(RECREATE));
    for key in [
        "commandDeliveryMode",
        "rustCommandAdmissionVersion",
        "rustCommandMailboxEnabled",
        "runtimeRpcProtocol",
    ] {
        sqlx::query(archive)
            .bind(WS)
            .execute(&f.pool)
            .await
            .unwrap();
        let before: Value =
            sqlx::query_scalar("UPDATE api_cloud_workspaces SET request_config=request_config-$2 WHERE workspace_id=$1 RETURNING to_jsonb(api_cloud_workspaces)-'request_config'")
                .bind(WS)
                .bind(key)
                .fetch_one(&f.pool)
                .await
                .unwrap();
        let refused = f
            .control
            .lifecycle_action(WS, &access(), Action::Unarchive, Some(key), f.now)
            .await
            .unwrap_err();
        assert_eq!(
            (refused.status.as_u16(), refused.code),
            (409, RECREATE),
            "without {key}"
        );
        // A final answer, named for support like every refusal.
        let body = refusal::refusal_of(&refused, Some("message-1")).expect("a refusal");
        assert_eq!(body.reason, RefusalReason::ConversationUnavailable);
        assert_eq!(body.code, RECREATE);
        assert_eq!(body.reference.as_deref(), Some("KQNRG2T3"));
        let after: Value = sqlx::query_scalar(
            "SELECT to_jsonb(w)-'request_config' FROM api_cloud_workspaces w WHERE workspace_id=$1",
        )
        .bind(WS)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        assert_eq!(after, before, "nothing of it changed");
        sqlx::query("UPDATE api_cloud_workspaces SET request_config=request_config||$2 WHERE workspace_id=$1")
            .bind(WS)
            .bind(json!({"commandDeliveryMode":zuse_protocol::cloud_task_commands::MODE,"rustCommandAdmissionVersion":zuse_protocol::cloud_task_commands::VERSION,"rustCommandMailboxEnabled":true,"runtimeRpcProtocol":zuse_protocol::cloud_gateway::RUST_RPC}))
            .execute(&f.pool)
            .await
            .unwrap();
    }
    f.close().await;
}

/// A command as runtimes up to 0.27.x read one: a field they do not know
/// refuses the whole command (`command-payload-invalid`), so the message never
/// runs. Copied from 0.26.1 to 0.27.19, which are the same; never add to it.
#[allow(dead_code, reason = "only parsed")]
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StrictCommand {
    #[serde(default)]
    runtime_binding: Option<StrictBinding>,
    command_id: String,
    session_id: String,
    payload: zuse_protocol::session_commands::SessionCommandPayload,
    #[serde(default)]
    based_on: Option<zuse_protocol::session_commands::CommandBasedOn>,
    #[serde(default)]
    expires_at: Option<i64>,
}
#[allow(dead_code, reason = "only parsed")]
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StrictBinding {
    version: u32,
    policy_revision: i64,
    #[serde(default)]
    interrupt_command_id: Option<String>,
    #[serde(default)]
    interrupt_message_id: Option<String>,
    cwd_relative: String,
    #[serde(default)]
    attachments: Vec<zuse_protocol::cloud_assets::Asset>,
    #[serde(default)]
    session: Option<StrictSession>,
}
#[allow(dead_code, reason = "only parsed")]
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StrictSession {
    session_id: String,
    thread_id: String,
    title: Option<String>,
    created_at: i64,
}

/// MSG-30: every kind of command this server seals for a computer that named
/// none of the newer capabilities is one its runtime reads. The released
/// runtimes themselves are run against this server in CI (cloud.yml).
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_runtime_that_reads_commands_strictly_reads_every_command_it_is_sent() {
    let f = idle().await;
    restarted(&f, 1, false).await;
    let mut now = f.now;

    // A message sent at once, one with a file, and one that waited its turn.
    send(&f, run("run:plain", &[]), now).await.unwrap();
    execute(&f.control, "run:plain", &[E::Starting, E::Completed], now).await;
    now += 1;
    let file = upload(&f.control, "strict-file", now).await;
    send(&f, run("run:file", &[&file]), now).await.unwrap();
    execute(&f.control, "run:file", &[E::Starting, E::Running], now).await;
    send(&f, queue("waits", "And then this"), now)
        .await
        .unwrap();
    let from_slack = crate::runtime::messages::NewMessage {
        session: SESSION.into(),
        command: "slack".into(),
        id: "slack-message".into(),
        input: w::Input {
            source: Some(zuse_protocol::slack::MessageSource::Slack {
                text: "Also update the docs".into(),
                author: Some("Sam".into()),
                channel: Some("web".into()),
            }),
            ..w::Input::text("Request from Slack".into())
        },
        origin: crate::runtime::messages::Origin::Chat,
    };
    f.control
        .accept_message(WS, &access(), from_slack, now)
        .await
        .unwrap();

    // Into its running turn: a message that joins it, an answer and a Stop.
    let running = w::Progress {
        command_id: "run:file".into(),
        fingerprint: attempt(&f, "run:file").await["fingerprint"]
            .as_str()
            .unwrap()
            .into(),
        storage_incarnation_id: DISK.into(),
        revision: 3,
        state: E::Running,
        turn_id: Some("turn-1".into()),
        error_code: None,
        acted: None,
    };
    f.control
        .task_command_progress(WS, "runtime-fixture", &running, now)
        .await
        .unwrap();
    for (command, action) in [
        (
            "join",
            json!({"type":"queue","queueId":"joins","messageId":"joins","input":{"text":"Also this"},"joinTurn":true}),
        ),
        (
            "answer",
            json!({"type":"submit","messageId":"m:answer","payload":{"kind":"respondInput","requestId":"request","answers":[]}}),
        ),
        (
            "stop",
            json!({"type":"submit","messageId":"m:stop","payload":{"kind":"interrupt"}}),
        ),
    ] {
        let request = serde_json::from_value(json!({
            "commandId": command, "sessionId": SESSION, "action": action,
        }))
        .unwrap();
        send(&f, request, now).await.unwrap();
    }

    // Lost with its computer, then sent again by a person.
    progress(
        &f,
        "run:file",
        4,
        E::Cancelled,
        Some("turn-interrupted"),
        now,
    )
    .await
    .unwrap();
    now += 40_000;
    let again = json!({
        "commandId": "again", "sessionId": SESSION,
        "action": {"type": "retry", "messageId": "m:run:file"},
    });
    send(&f, serde_json::from_value(again).unwrap(), now)
        .await
        .unwrap();
    drain(&f, now).await;

    let sealed_now: Vec<(String, String)> = sqlx::query_as("SELECT command_id,envelope->>'kind' FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND command_id<>$2 ORDER BY workspace_sequence")
        .bind(WS).bind(super::message_record::launch()).fetch_all(&f.application).await.unwrap();
    for (command, kind) in &sealed_now {
        let command_sent = sealed(&f, command).await;
        if let Err(refused) = serde_json::from_value::<StrictCommand>(command_sent) {
            panic!("a released runtime refuses {command} ({kind}): {refused}");
        }
    }
    let kinds: std::collections::BTreeSet<&str> =
        sealed_now.iter().map(|(_, kind)| kind.as_str()).collect();
    assert_eq!(
        kinds.into_iter().collect::<Vec<_>>(),
        [
            "zuse.session.interrupt",
            "zuse.session.respond-input",
            "zuse.session.run",
            "zuse.session.steer"
        ]
    );
    assert!(sealed_now.len() >= 6, "{sealed_now:?}");
    f.close().await;
}
