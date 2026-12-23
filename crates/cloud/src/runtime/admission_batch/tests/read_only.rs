//! A member who may only read a shared chat never makes its computer run:
//! every way of sending, acting or uploading refuses them before anything is
//! written, and reading wakes a computer for nobody. Real PG under the
//! restricted role.
use super::asset_release::{Fixture, SESSION, WS, execute, fixture_as, run};
use super::intern_calls::{OWNER, Team, member};
use super::message_record::{launch, progress, sleep};
use super::*;
use base64::Engine as _;
use sha2::Digest as _;
use zuse_protocol::cloud_task_commands::{self as w, ExecutionState as E};
use zuse_protocol::messages::{Act, ReadQuery, Submit};

/// How many rows every table holds, and the computer's own row.
async fn everything(f: &Fixture) -> (std::collections::BTreeMap<String, i64>, Value) {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.tables WHERE table_schema=current_schema() AND table_type='BASE TABLE' ORDER BY 1",
    )
    .fetch_all(&f.pool)
    .await
    .unwrap();
    let mut rows = std::collections::BTreeMap::new();
    for table in tables {
        let count: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
            .fetch_one(&f.pool)
            .await
            .unwrap();
        rows.insert(table, count);
    }
    let computer =
        sqlx::query_scalar("SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1")
            .bind(WS)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    (rows, computer)
}
async fn wakes(f: &Fixture) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM zuse_rust_lifecycle_operations WHERE workspace_id=$1 AND action='resume'")
        .bind(WS).fetch_one(&f.pool).await.unwrap()
}
fn command(id: &str, action: Value) -> w::Request {
    serde_json::from_value(
        json!({"commandId":id,"sessionId":SESSION,"wake":"explicit-resume","action":action}),
    )
    .unwrap()
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_read_only_member_cannot_wake_a_computer() {
    let alice = member("user-alice");
    let bob = member("user-bob");
    let paid = format!(
        "ALTER TABLE api_cloud_billing_periods ADD COLUMN IF NOT EXISTS plan_id text;
         INSERT INTO api_entitlements(entitlement_id,account_id,kind,offer_id,provider,provider_subscription_id,status,period_start,paid_through,created_at,updated_at) VALUES('team-plan','{OWNER}','cloud-workspace','{offer}','polar','team-subscription','active',0,9000000000000,0,0);
         INSERT INTO api_cloud_billing_periods(period_id,account_id,provider_subscription_id,billing_provider,status,period_start,period_end,base_price_micros,included_provider_cost_micros,markup_basis_points,price_catalog_version,overage_cap_micros,created_at,updated_at,plan_id) VALUES('team-period','{OWNER}','team-subscription','polar','active',0,9000000000000,0,5000000,0,'fixture',0,0,0,'cloud');",
        offer = zuse_protocol::cloud_billing::plans::CLOUD_OFFER,
    );
    // Alice's chat, which everyone in the team may read and nobody else change.
    let shared = json!({
        "rustActorId": "user-alice",
        "sharingPolicy": {"audience":"organization","permission":"view","creatorSubject":"user-alice",
            "creatorMembershipId":"m-user-alice","grants":[],"revision":1},
    });
    let f = fixture_as(&[], &alice, shared, &paid).await;
    f.control
        .configure_scope_authority(Arc::new(Team), None, true)
        .unwrap();
    let now = f.now;
    execute(&f.control, &launch(), &[E::Starting, E::Completed], now).await;
    // A message of Alice's that shows Retry, for the acts to name.
    f.control
        .task_command_submit(WS, &alice, run("run:lost", &[]), now + 1)
        .await
        .unwrap();
    execute(&f.control, "run:lost", &[E::Starting], now + 2).await;
    progress(
        &f,
        "run:lost",
        2,
        E::OutcomeUnknown,
        Some("unknown"),
        now + 3,
    )
    .await
    .unwrap();
    let lost = "m:run:lost";
    sleep(&f, "pause", "paused").await;
    let before = everything(&f).await;
    let at = now + 10;

    let text = json!({"text":"Wake up"});
    let run_payload = |id: &str| json!({"kind":"run","messageId":id,"request":{"prompt":"Wake up","harness":"codex","model":"fixture","cwd":".","sandbox":"workspace-write"}});
    // What released apps send, and the controls of a running turn.
    let commands = [
        (
            "interrupt",
            json!({"type":"submit","messageId":"bob-stop","payload":{"kind":"interrupt"}}),
        ),
        (
            "respond-input",
            json!({"type":"submit","messageId":"bob-answer","payload":{"kind":"respondInput","requestId":"request","answers":[]}}),
        ),
        (
            "run",
            json!({"type":"submit","messageId":"bob-run","payload":run_payload("bob-run")}),
        ),
        (
            "queue",
            json!({"type":"queue","queueId":"bob-queue","messageId":"bob-queue","input":text,"holdForTurnEnd":true}),
        ),
        (
            "join",
            json!({"type":"queue","queueId":"bob-join","messageId":"bob-join","input":text,"joinTurn":true}),
        ),
        (
            "send-now",
            json!({"type":"send-now","queueId":lost,"revision":1}),
        ),
        (
            "steer-now",
            json!({"type":"steer-now","queueId":lost,"revision":1}),
        ),
        ("retry", json!({"type":"retry","messageId":lost})),
        ("dismiss", json!({"type":"dismiss","messageId":lost})),
        (
            "review",
            json!({"type":"review-unknown","interruptedCommandId":"run:lost"}),
        ),
        ("resume-queue", json!({"type":"pause-queue","paused":false})),
        ("pause-queue", json!({"type":"pause-queue","paused":true})),
        (
            "delete",
            json!({"type":"delete","queueId":lost,"revision":1}),
        ),
        (
            "move",
            json!({"type":"move","queueId":lost,"revision":1,"toIndex":0}),
        ),
        ("session", json!({"type":"create-session","title":"Bob's"})),
    ];
    let mut refused: Vec<(String, ApiError)> = vec![];
    for (name, action) in commands {
        let request = command(&format!("bob-{name}"), action);
        let answer = f.control.task_command_submit(WS, &bob, request, at).await;
        refused.push((format!("command {name}"), answer.map(|_| ()).unwrap_err()));
    }
    // The message routes.
    for intent in ["run", "queue", "join-turn"] {
        let id = format!("bob-message-{intent}");
        let submit: Submit = serde_json::from_value(json!({"messageId":id,"content":{"text":"Wake up"},"intent":intent,
            "settings":{"harness":"codex","model":"fixture","reasoning":null,"modelOptions":{},"sandbox":"workspace-write"}})).unwrap();
        let answer = f
            .control
            .message_submit(WS, &bob, SESSION, submit, at)
            .await;
        refused.push((format!("submit {intent}"), answer.map(|_| ()).unwrap_err()));
    }
    for act in [
        json!({"verb":"retry"}),
        json!({"verb":"send-now"}),
        json!({"verb":"join-turn"}),
        json!({"verb":"dismiss"}),
        json!({"verb":"cancel"}),
        json!({"verb":"move","toIndex":0,"revision":1}),
        json!({"verb":"edit","content":{"text":"Other"},"revision":1}),
    ] {
        let name = format!("act {}", act["verb"]);
        let act: Act = serde_json::from_value(act).unwrap();
        let answer = f
            .control
            .message_act(WS, &bob, SESSION, lost, &act, at)
            .await;
        refused.push((name, answer.map(|_| ()).unwrap_err()));
    }
    // Uploads.
    let bytes = b"private bytes".to_vec();
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let key = format!("workspace:{WS}");
    let commit = || zuse_protocol::cloud_assets::Commit {
        idempotency_key: key.clone(),
        upload_id: "bob-file".into(),
        mime_type: "text/plain".into(),
        original_name: "bob.txt".into(),
        size_bytes: bytes.len(),
        sha256: b64.encode(sha2::Sha256::digest(&bytes)),
    };
    let chunk = zuse_protocol::cloud_assets::Chunk {
        idempotency_key: key.clone(),
        upload_id: "bob-file".into(),
        seq: 0,
        bytes: b64.encode(&bytes),
    };
    let start = zuse_protocol::cloud_assets::DirectStart {
        idempotency_key: key.clone(),
        upload_id: "bob-direct".into(),
        size_bytes: bytes.len(),
    };
    let control = &f.control;
    let uploads = [
        (
            "chunk",
            control
                .workspace_asset_chunk(WS, &bob, chunk, at)
                .await
                .map(|_| ()),
        ),
        (
            "commit",
            control
                .workspace_asset_commit(WS, &bob, commit(), at)
                .await
                .map(|_| ()),
        ),
        (
            "direct start",
            control
                .workspace_asset_direct_start(WS, &bob, start, at)
                .await
                .map(|_| ()),
        ),
        (
            "direct commit",
            control
                .workspace_asset_direct_commit(WS, &bob, commit(), at)
                .await
                .map(|_| ()),
        ),
    ];
    for (name, answer) in uploads {
        refused.push((format!("upload {name}"), answer.unwrap_err()));
    }
    // The computer itself.
    let resume = control
        .lifecycle_action(
            WS,
            &bob,
            zuse_protocol::cloud_lifecycle::Action::Resume,
            Some("bob-resume"),
            at,
        )
        .await;
    refused.push(("resume".into(), resume.map(|_| ()).unwrap_err()));

    for (path, error) in &refused {
        assert_eq!(
            (error.status, error.code),
            (axum::http::StatusCode::FORBIDDEN, "workspace_access_denied"),
            "{path}"
        );
    }
    assert_eq!(wakes(&f).await, 0);
    assert_eq!(everything(&f).await, before, "a refusal wrote something");

    // Reading wakes a computer for nobody.
    let query: ReadQuery = serde_json::from_value(json!({})).unwrap();
    for reader in [&bob, &alice] {
        let records = control
            .message_records(WS, reader, SESSION, &query)
            .await
            .unwrap();
        assert!(records.records.iter().any(|r| r.message_id == lost));
    }
    assert_eq!(wakes(&f).await, 0);
    assert_eq!(everything(&f).await.0, before.0, "a read wrote a row");

    // The same message from someone who may write does wake it.
    let request = command(
        "alice-run",
        json!({"type":"submit","messageId":"alice-run","payload":run_payload("alice-run")}),
    );
    control
        .task_command_submit(WS, &alice, request, at + 1)
        .await
        .unwrap();
    assert_eq!(wakes(&f).await, 1);
    f.close().await;
}
