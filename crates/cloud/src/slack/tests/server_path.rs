//! Slack requests go the one way every message goes, and the server alone
//! runs a lost turn again.
use super::*;

/// The chat a Slack request launched: its computer takes its messages through
/// the server, and the [`MENTION`]'s thread is bound to it.
pub(super) const CHAT: (&str, &str) = ("ws-bob", "session-bob");
pub(super) async fn launched_chat(slack: &Slack) {
    task_tables(slack).await;
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=$1 WHERE workspace_id='ws-bob'")
        .bind(
            json!({"agent":"claude-code","commandDeliveryMode":"server-admitted-v2",
            "rustCommandAdmissionVersion":2,"rustCommandMailboxEnabled":true,
            "rustSessionCommandVersion":1,
            "runtimeRpcProtocol":zuse_protocol::cloud_gateway::RUST_RPC}),
        )
        .execute(&slack.pool)
        .await
        .unwrap();
    let policy = json!({
        "agent": "claude-code",
        "runtimeMode": zuse_protocol::cloud::CloudRuntimeMode::Auto,
        "initialModel": "claude-sonnet-4-6",
        "reasoning": null,
        "modelOptions": {},
        "catalog": zuse_protocol::cloud_catalog::CloudAgentModels {
            id: zuse_protocol::HarnessId::ClaudeCode,
            name: "Claude Code".into(),
            default_model: "claude-sonnet-4-6".into(),
            // A computer offers the model it was launched with.
            models: vec![serde_json::from_value(
                json!({"id":"claude-sonnet-4-6","label":"Claude Sonnet 4.6"}),
            )
            .unwrap()],
        },
    });
    let sealed = slack
        .master
        .seal_api(
            "task-command-v2:user-bob:ws-bob::policy:1",
            &policy.to_string(),
        )
        .unwrap();
    sqlx::raw_sql("INSERT INTO zuse_rust_control_owners VALUES('workspace','ws-bob','rust',1,1) ON CONFLICT DO NOTHING")
        .execute(&slack.pool).await.unwrap();
    sqlx::query("INSERT INTO zuse_rust_task_command_policies(workspace_id,owner_id,policy_revision,ciphertext,created_at,updated_at) VALUES('ws-bob','user-bob',1,$1,1,1)")
        .bind(sealed)
        .execute(&slack.pool)
        .await
        .unwrap();
    sqlx::raw_sql("INSERT INTO zuse_rust_task_command_sessions(workspace_id,session_id,thread_id,state,created_at) VALUES('ws-bob','session-bob','chat-bob','active',1)")
        .execute(&slack.pool).await.unwrap();
    thread(slack).await;
}
/// The [`MENTION`]'s thread belongs to the chat.
async fn thread(slack: &Slack) {
    sqlx::raw_sql("INSERT INTO zuse_rust_slack_threads(team_id,channel_id,thread_ts,account_id,actor_id,workspace_id,session_id) VALUES('T_WORKSPACE','C_ENGINEERING','1793296800.000100','user-bob','user-bob','ws-bob','session-bob')")
        .execute(&slack.pool).await.unwrap();
}
/// The tables the server keeps messages in.
async fn task_tables(slack: &Slack) {
    for sql in [
        include_str!("../../../tests/fixtures/transcript.sql"),
        include_str!("../../../migrations/0011_transcript_heads.sql"),
        include_str!("../../../migrations/0016_task_history.sql"),
        include_str!("../../../migrations/0009_computers.sql"),
        include_str!("../../../migrations/0008_launch_assets.sql"),
        include_str!("../../../migrations/0015_github.sql"),
        include_str!("../../../migrations/0017_account_events.sql"),
        crate::runtime::task_commands::MIGRATION,
        crate::runtime::messages::MIGRATION,
    ] {
        sqlx::raw_sql(sql).execute(&slack.pool).await.unwrap();
    }
}
/// The messages the server keeps for the chat, in the order they came.
pub(super) async fn accepted(pool: &PgPool) -> Vec<(String, String, Option<String>)> {
    sqlx::query_as("SELECT queue_id,message_id,origin FROM zuse_rust_task_command_queue WHERE workspace_id='ws-bob' ORDER BY position,queue_id")
        .fetch_all(pool)
        .await
        .unwrap()
}
pub(super) fn bob() -> Access {
    Access {
        actor: Principal {
            account_id: "user-bob".into(),
        },
        scope: crate::access::Scope::Personal,
        owner_id: "user-bob".into(),
        membership: None,
    }
}

fn posts(calls: &std::sync::Mutex<Vec<(String, Value)>>) -> Vec<String> {
    calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(method, _)| method == "chat.postMessage")
        .map(|(_, body)| body["text"].as_str().unwrap_or_default().to_owned())
        .collect()
}
async fn phase(pool: &PgPool, event: &str) -> String {
    sqlx::query_scalar("SELECT phase FROM zuse_rust_slack_jobs WHERE event_id=$1")
        .bind(event)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// SLACK-27: a thread whose computer is from before the server took messages
/// gets the answer every sender gets there, in words. Nothing goes round the
/// server into the computer's mailbox.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_thread_on_a_computer_from_before_server_messages_is_told_so() {
    let (admin, pool, schema, slack, calls) = fixture().await;
    link(&slack).await;
    task_tables(&slack).await;
    thread(&slack).await;
    sqlx::raw_sql("INSERT INTO zuse_rust_control_owners VALUES('workspace','ws-bob','rust',1,1) ON CONFLICT DO NOTHING")
        .execute(&pool).await.unwrap();
    // A computer that takes commands in its mailbox only.
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=$1 WHERE workspace_id='ws-bob'")
        .bind(json!({"agent":"claude-code","rustCommandMailboxEnabled":true,"runtimeRpcProtocol":zuse_protocol::cloud_gateway::RUST_RPC}))
        .execute(&pool)
        .await
        .unwrap();
    ingress(&slack, MENTION).await;
    for _ in 0..2 {
        step(&slack, "Ev_MENTION").await;
    }
    // The refusal ends the step, and is what the thread is told next.
    sqlx::query("UPDATE zuse_rust_slack_jobs SET next_at=0 WHERE event_id='Ev_MENTION'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        slack.work_once().await.unwrap_err().code,
        "server_command_admission_update_required"
    );
    step(&slack, "Ev_MENTION").await;
    assert_eq!(phase(&pool, "Ev_MENTION").await, "done");
    let kept: i64 = sqlx::query_scalar("SELECT (SELECT COUNT(*) FROM zuse_rust_mailbox_commands)+(SELECT COUNT(*) FROM zuse_rust_task_command_queue)")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(kept, 0);
    assert_eq!(
        posts(&calls),
        [super::worker::refusal_text(
            "server_command_admission_update_required"
        )]
    );
    assert!(posts(&calls)[0].contains("Start a new thread"));
    drop(slack);
    finish(admin, pool, schema).await;
}

/// SLACK-24: Slack never sends a request again. While the server runs a lost
/// turn again the request is on its way; a turn the server left interrupted
/// is told once, in words.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn slack_waits_for_the_servers_retry_and_never_sends_again() {
    let (admin, pool, schema, mut slack, calls) = fixture().await;
    link(&slack).await;
    launched_chat(&slack).await;
    // Its computer has published nothing yet.
    slack.app.store = slack.app.store.clone().with_transcripts(
        Arc::new(OneObject {
            key: String::new(),
            bytes: vec![],
        }),
        MasterKey::parse(&{
            use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
            B64.encode([27; 32])
        })
        .unwrap(),
    );
    ingress(&slack, MENTION).await;
    for _ in 0..3 {
        step(&slack, "Ev_MENTION").await;
    }
    assert_eq!(phase(&pool, "Ev_MENTION").await, "poll");
    let sent = accepted(&pool).await;
    assert_eq!(sent.len(), 1);
    let message = sent[0].1.clone();

    // Its computer was lost under the turn and the server runs it again.
    sqlx::query("UPDATE zuse_rust_task_command_queue SET attempt=2,retry_cause='runtime-process-lost' WHERE message_id=$1")
        .bind(&message)
        .execute(&pool)
        .await
        .unwrap();
    step(&slack, "Ev_MENTION").await;
    assert_eq!(phase(&pool, "Ev_MENTION").await, "poll");
    assert!(posts(&calls).is_empty());

    // Lost again, and the server leaves it to a person.
    sqlx::query("INSERT INTO zuse_rust_task_command_execution(workspace_id,command_id,session_id,message_id,fingerprint,state,error_code,presentation_ciphertext,created_at,updated_at) VALUES('ws-bob','attempt-4','session-bob',$1,'fixture','outcome-unknown','runtime-process-lost','',1,1)")
        .bind(&message)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE zuse_rust_task_command_queue SET attempt=4,state='claimed',claimed_command_id='attempt-4' WHERE message_id=$1")
        .bind(&message)
        .execute(&pool)
        .await
        .unwrap();
    for _ in 0..3 {
        step(&slack, "Ev_MENTION").await;
    }
    assert_eq!(phase(&pool, "Ev_MENTION").await, "done");
    assert_eq!(posts(&calls), [crate::intern_chat::INTERRUPTED]);
    assert_eq!(accepted(&pool).await, sent, "never sent again");
    drop(slack);
    finish(admin, pool, schema).await;
}
