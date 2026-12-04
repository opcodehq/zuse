//! These tests use a private schema and a loopback HTTP server; no provider is contacted.
use super::*;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ed25519_dalek::SigningKey;
use sqlx::postgres::PgPoolOptions;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

struct Fixture {
    admin: PgPool,
    control: RuntimeControl,
    schema: String,
}
impl Fixture {
    async fn new() -> Self {
        let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL")
            .expect("explicit localhost database required");
        assert!(matches!(
            reqwest::Url::parse(&url).unwrap().host_str(),
            Some("localhost" | "127.0.0.1" | "::1")
        ));
        let admin = PgPool::connect(&url).await.unwrap();
        let schema = format!("automation_test_{}", uuid::Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let copy = schema.clone();
        let pool = PgPoolOptions::new()
            .max_connections(8)
            .after_connect(move |conn, _| {
                let schema = copy.clone();
                Box::pin(async move {
                    sqlx::query(&format!("SET search_path={schema}"))
                        .execute(conn)
                        .await?;
                    Ok(())
                })
            })
            .connect(&url)
            .await
            .unwrap();
        for migration in [
            include_str!("../../../tests/fixtures/legacy-catalog.sql"),
            crate::jobs::MIGRATION,
            MIGRATION,
        ] {
            sqlx::raw_sql(migration).execute(&pool).await.unwrap();
        }
        sqlx::raw_sql("ALTER TABLE api_cloud_workspaces ADD COLUMN idempotency_key text; CREATE TABLE api_slack_installations(team_id text PRIMARY KEY,owner_id text,generation text,account_id text,sealed text); CREATE TABLE api_slack_members(team_id text,generation text,user_id text,account_id text,sealed text,PRIMARY KEY(team_id,generation,user_id)); CREATE TABLE api_cloud_github_installations(account_id text,installation_id bigint,suspended boolean,allowed_repositories jsonb)").execute(&pool).await.unwrap();
        let mint = SigningKey::from_bytes(&[9; 32]);
        let jwk = json!({"kty":"OKP","crv":"Ed25519","d":URL_SAFE_NO_PAD.encode([9;32]),"x":URL_SAFE_NO_PAD.encode(mint.verifying_key().as_bytes())});
        let settings = Settings {
            public_origin: "https://fixture.test".into(),
            slack_signing_secret: Some("fixture-slack-secret".to_owned().into()),
            github_webhook_secret: Some("fixture-github-secret".to_owned().into()),
            email_api_key: Some("fixture-email-secret".to_owned().into()),
            email_from: Some("fixture@example.test".into()),
            slack_connect_url: Some("https://fixture.test/slack/connect".into()),
            http: reqwest::Client::new(),
            slack_origin: "http://127.0.0.1:1/".parse().unwrap(),
            email_url: "http://127.0.0.1:1/email".parse().unwrap(),
        };
        let control = RuntimeControl::from_pool(
            pool,
            MasterKey::parse(&URL_SAFE_NO_PAD.encode([10; 32])).unwrap(),
            TicketSigner::from_jwk(&jwk.to_string(), "https://fixture.test").unwrap(),
        )
        .with_automations(settings);
        let config = json!({"runtimeGeneration":1,"gatewayEpoch":1,"runtimeRpcProtocol":zuse_protocol::cloud_gateway::RUST_RPC,"runtimeBootstrapReceipt":{"workspaceId":"ws-bob","generation":1,"gatewayEpoch":1},"runtimeCredentialExpiresAtMs":now()+RETENTION*2});
        sqlx::query("UPDATE api_cloud_workspaces SET runtime_credential_hash=$1,request_config=$2 WHERE workspace_id='ws-bob'").bind(hash("fixture-credential")).bind(config).execute(&control.pool).await.unwrap();
        sqlx::query("INSERT INTO zuse_rust_control_owners VALUES('workspace','ws-bob','rust',1,0)")
            .execute(&control.pool)
            .await
            .unwrap();
        Self {
            admin,
            control,
            schema,
        }
    }
    async fn close(self) {
        self.control.pool.close().await;
        sqlx::query(&format!("DROP SCHEMA {} CASCADE", self.schema))
            .execute(&self.admin)
            .await
            .unwrap();
        self.admin.close().await;
    }
    async fn register(
        &self,
        revision: u64,
        triggers: Vec<AutomationTrigger>,
        notifications: Vec<AutomationNotification>,
        time: i64,
    ) -> Value {
        self.control
            .automation_register(
                "ws-bob",
                "fixture-credential",
                AutomationSnapshot {
                    definitions: vec![AutomationRegistration {
                        id: "triage".into(),
                        revision,
                        enabled: true,
                        triggers,
                        notifications,
                        next_run_at: None,
                    }],
                },
                time,
            )
            .await
            .unwrap()
    }
    async fn slack(&self) {
        let sealed=self.control.master.seal_api("slack-installation\nT123\nU123\ngeneration-1",&json!({"botToken":"fixture-bot-token","userToken":"fixture-user-token","botUserId":"U999","zuse":{"accountId":"user-bob"}}).to_string()).unwrap();
        sqlx::query("INSERT INTO api_slack_installations VALUES('T123','U123','generation-1','user-bob',$1)").bind(sealed).execute(&self.control.pool).await.unwrap();
    }
}
fn hook_event(key: &str) -> AutomationDispatch {
    AutomationDispatch {
        automation_id: "triage".into(),
        event_id: key.into(),
        source: "webhook".into(),
        prompt: "private event content".into(),
        context: BTreeMap::new(),
    }
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn durable_webhook_receipt_result_and_revision_fences() {
    let f = Fixture::new().await;
    let t = now();
    let registered = f
        .register(
            1,
            vec![AutomationTrigger::Webhook {}],
            vec![AutomationNotification {
                channel: NotificationChannel::Email,
                destination: "test@example.test".into(),
            }],
            t,
        )
        .await;
    assert_eq!(
        registered["integrations"]["slackConnectUrl"],
        "https://fixture.test/slack/connect"
    );
    let token = registered["hooks"][0]["token"].as_str().unwrap();
    assert_eq!(
        f.control
            .automation_webhook("ws-bob", "triage", "wrong", hook_event("one"), t)
            .await
            .unwrap_err()
            .code,
        "invalid_automation_hook"
    );
    for accepted in [true, false] {
        assert_eq!(
            f.control
                .automation_webhook("ws-bob", "triage", token, hook_event("one"), t)
                .await
                .unwrap()["accepted"],
            accepted
        );
    }
    assert!(
        f.control
            .automation_events("ws-bob", "wrong", t)
            .await
            .is_err()
    );
    let events = f
        .control
        .automation_events("ws-bob", "fixture-credential", t)
        .await
        .unwrap();
    assert_eq!(events.len(), 1);
    let result = AutomationResult {
        id: events[0].id.clone(),
        run_id: "run-one".into(),
        status: AutomationRunStatus::Completed,
        text: "private result content".into(),
    };
    assert_eq!(
        f.control
            .automation_result("ws-bob", "fixture-credential", result.clone(), t)
            .await
            .unwrap_err()
            .code,
        "automation_result_not_admitted"
    );
    f.control
        .automation_ack(
            "ws-bob",
            "fixture-credential",
            &events[0].id,
            Some("run-one"),
            None,
            t,
        )
        .await
        .unwrap();
    assert_eq!(
        f.control
            .automation_ack(
                "ws-bob",
                "fixture-credential",
                &events[0].id,
                Some("another-run"),
                None,
                t
            )
            .await
            .unwrap_err()
            .code,
        "automation_ack_conflict"
    );
    for _ in 0..2 {
        f.control
            .automation_result("ws-bob", "fixture-credential", result.clone(), t)
            .await
            .unwrap();
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM zuse_rust_automation_outbox")
        .fetch_one(&f.control.pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
    assert_eq!(
        f.control
            .automation_result(
                "ws-bob",
                "fixture-credential",
                result.clone(),
                t + RETENTION + 1
            )
            .await
            .unwrap_err()
            .code,
        "automation_event_missing"
    );
    let mut changed = result;
    changed.text = "changed".into();
    assert_eq!(
        f.control
            .automation_result("ws-bob", "fixture-credential", changed, t)
            .await
            .unwrap_err()
            .code,
        "automation_result_conflict"
    );
    let sealed: String = sqlx::query_scalar("SELECT sealed FROM zuse_rust_automation_outbox")
        .fetch_one(&f.control.pool)
        .await
        .unwrap();
    assert!(!sealed.contains("private result"));
    f.control
        .automation_webhook("ws-bob", "triage", token, hook_event("two"), t)
        .await
        .unwrap();
    f.register(2, vec![AutomationTrigger::Webhook {}], vec![], t)
        .await;
    assert!(
        f.control
            .automation_events("ws-bob", "fixture-credential", t)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        f.control
            .automation_ack(
                "ws-bob",
                "fixture-credential",
                "missing",
                Some("run"),
                None,
                t
            )
            .await
            .unwrap_err()
            .code,
        "automation_event_missing"
    );
    sqlx::query(
        "UPDATE api_cloud_workspaces SET desired_state='archived' WHERE workspace_id='ws-bob'",
    )
    .execute(&f.control.pool)
    .await
    .unwrap();
    assert_eq!(
        f.control
            .automation_events("ws-bob", "fixture-credential", t)
            .await
            .unwrap_err()
            .code,
        "cloud_workspace_unavailable"
    );
    f.close().await;
}

#[derive(Default)]
struct SlackMock {
    fail: AtomicBool,
    sent: Mutex<Vec<Value>>,
}
async fn mock_slack(
    axum::extract::State(state): axum::extract::State<Arc<SlackMock>>,
    axum::extract::Path(method): axum::extract::Path<String>,
    axum::Json(body): axum::Json<Value>,
) -> axum::Json<Value> {
    if method == "conversations.info" {
        return axum::Json(
            json!({"ok":true,"channel":{"id":body["channel"],"is_ext_shared":false}}),
        );
    }
    assert_eq!(method, "chat.postMessage");
    state.sent.lock().unwrap().push(body);
    axum::Json(if state.fail.swap(false, Ordering::SeqCst) {
        json!({"ok":false,"error":"ratelimited"})
    } else {
        json!({"ok":true})
    })
}
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn slack_outbox_retries_keep_identity_and_unlink_cancels() {
    let mut f = Fixture::new().await;
    let t = now();
    f.slack().await;
    let state = Arc::new(SlackMock::default());
    state.fail.store(true, Ordering::SeqCst);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = axum::Router::new()
        .route("/{method}", axum::routing::post(mock_slack))
        .with_state(state.clone());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Arc::get_mut(f.control.automations.as_mut().unwrap())
        .unwrap()
        .slack_origin = format!("http://{address}/").parse().unwrap();
    let reg = f
        .register(
            1,
            vec![AutomationTrigger::Manual {}],
            vec![AutomationNotification {
                channel: NotificationChannel::Slack,
                destination: "T123/C123".into(),
            }],
            t,
        )
        .await;
    assert_eq!(reg["integrations"]["slackTeams"], json!([{"id":"T123"}]));
    f.control
        .automation_notifications(
            "ws-bob",
            "fixture-credential",
            "triage",
            "run-1",
            "done",
            AutomationRunStatus::Completed,
            t,
        )
        .await
        .unwrap();
    f.control.automation_once(t).await.unwrap();
    let pending: String = sqlx::query_scalar("SELECT state FROM zuse_rust_automation_outbox")
        .fetch_one(&f.control.pool)
        .await
        .unwrap();
    assert_eq!(pending, "pending");
    f.control.automation_once(t + 3000).await.unwrap();
    let sent = state.sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0]["client_msg_id"], sent[1]["client_msg_id"]);
    assert_eq!(sent[0]["channel"], "C123");
    f.control
        .automation_notifications(
            "ws-bob",
            "fixture-credential",
            "triage",
            "run-2",
            "done",
            AutomationRunStatus::Completed,
            t,
        )
        .await
        .unwrap();
    sqlx::query("INSERT INTO api_slack_members VALUES('T123','generation-1','U123',NULL,'not-opened-because-unlinked')").execute(&f.control.pool).await.unwrap();
    f.control.automation_once(t + 4000).await.unwrap();
    let cancelled: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM zuse_rust_automation_outbox WHERE state='cancelled'",
    )
    .fetch_one(&f.control.pool)
    .await
    .unwrap();
    assert_eq!(cancelled, 1);
    assert_eq!(state.sent.lock().unwrap().len(), 2);
    server.abort();
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn schedule_coalesces_downtime_and_preserves_cursor_across_registration() {
    let f = Fixture::new().await;
    let t = now();
    let trigger = AutomationTrigger::Schedule {
        cron: "* * * * *".into(),
        timezone: "UTC".into(),
        once_at: None,
    };
    f.register(1, vec![trigger.clone()], vec![], t).await;
    let due: i64 = sqlx::query_scalar("SELECT next_run_at FROM zuse_rust_automation_registrations")
        .fetch_one(&f.control.pool)
        .await
        .unwrap();
    assert_eq!(
        f.control
            .advance_automation_schedule("ws-bob", "triage", due + 300_000)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        f.control
            .advance_automation_schedule("ws-bob", "triage", due + 300_000)
            .await
            .unwrap(),
        0
    );
    let next: i64 =
        sqlx::query_scalar("SELECT next_run_at FROM zuse_rust_automation_registrations")
            .fetch_one(&f.control.pool)
            .await
            .unwrap();
    assert!(next > due + 300_000);
    f.register(2, vec![trigger], vec![], due + 300_001).await;
    let preserved: i64 =
        sqlx::query_scalar("SELECT next_run_at FROM zuse_rust_automation_registrations")
            .fetch_one(&f.control.pool)
            .await
            .unwrap();
    assert_eq!(preserved, next);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM zuse_rust_automation_events")
        .fetch_one(&f.control.pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
    f.close().await;
}

fn signature(secret: &str, bytes: &[u8]) -> String {
    use hmac::{Hmac, Mac};
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(bytes);
    mac.finalize()
        .into_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn signed_slack_admission_is_durable_deduplicated_and_generation_scoped() {
    let f = Fixture::new().await;
    f.slack().await;
    let t = now();
    let timestamp = (t / 1000).to_string();
    let raw=serde_json::to_vec(&json!({"type":"event_callback","team_id":"T123","event_id":"Ev123","event":{"type":"message","channel":"C123","ts":"123.456","text":"an actionable error"}})).unwrap();
    let mut signed = format!("v0:{timestamp}:").into_bytes();
    signed.extend_from_slice(&raw);
    let sig = format!("v0={}", signature("fixture-slack-secret", &signed));
    assert_eq!(
        f.control
            .automation_slack_ingress(&timestamp, "v0=bad", &raw, t)
            .await
            .unwrap_err()
            .code,
        "invalid_slack_signature"
    );
    for _ in 0..2 {
        f.control
            .automation_slack_ingress(&timestamp, &sig, &raw, t)
            .await
            .unwrap();
    }
    assert!(
        f.control
            .automation_slack_ingress(&timestamp, &sig, &raw, t + 301_000)
            .await
            .is_err()
    );
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT id,sealed FROM zuse_rust_automation_ingress")
            .fetch_all(&f.control.pool)
            .await
            .unwrap();
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].1.contains("actionable error"));
    let payload: Value = serde_json::from_slice(
        &f.control
            .master
            .open_api(
                &format!("rust-automation-ingress:user-bob:{}", rows[0].0),
                &rows[0].1,
            )
            .unwrap(),
    )
    .unwrap();
    // Reinstallation revokes previously accepted source envelopes before any provider read.
    sqlx::query("UPDATE api_slack_installations SET generation='generation-2',account_id=NULL")
        .execute(&f.control.pool)
        .await
        .unwrap();
    assert!(
        f.control
            .normalize_ingress("user-bob", "slack", payload)
            .await
            .unwrap()
            .is_none()
    );
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn github_admission_and_pending_delivery_follow_current_repository_grants() {
    let f = Fixture::new().await;
    let t = now();
    f.register(
        1,
        vec![AutomationTrigger::Github {
            events: vec!["issues".into()],
            repositories: vec!["Acme/Repo".into()],
            actions: vec!["opened".into()],
        }],
        vec![],
        t,
    )
    .await;
    sqlx::query(
        "INSERT INTO api_cloud_github_installations VALUES('user-bob',17,false,'[\"acme/repo\"]')",
    )
    .execute(&f.control.pool)
    .await
    .unwrap();
    let raw=serde_json::to_vec(&json!({"installation":{"id":17},"repository":{"full_name":"Acme/Repo"},"action":"opened","issue":{"title":"private issue"}})).unwrap();
    let sig = format!("sha256={}", signature("fixture-github-secret", &raw));
    assert!(
        f.control
            .automation_github_ingress("issues", "delivery-1", "sha256=bad", &raw, t)
            .await
            .is_err()
    );
    assert_eq!(
        f.control
            .automation_github_ingress("issues", "delivery-1", &sig, &raw, t)
            .await
            .unwrap()["accepted"],
        1
    );
    let row: Value = sqlx::query_scalar("SELECT to_jsonb(i) FROM zuse_rust_automation_ingress i")
        .fetch_one(&f.control.pool)
        .await
        .unwrap();
    let id = row["id"].as_str().unwrap();
    let payload: Value = serde_json::from_slice(
        &f.control
            .master
            .open_api(
                &format!("rust-automation-ingress:user-bob:{id}"),
                row["sealed"].as_str().unwrap(),
            )
            .unwrap(),
    )
    .unwrap();
    let event = f
        .control
        .normalize_ingress("user-bob", "github", payload)
        .await
        .unwrap()
        .unwrap();
    assert!(
        f.control
            .automation_origin_current("user-bob", &event)
            .await
            .unwrap()
    );
    assert_eq!(
        f.control
            .dispatch_owner_event("user-bob", event, t)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        f.control
            .automation_events("ws-bob", "fixture-credential", t)
            .await
            .unwrap()
            .len(),
        1
    );
    sqlx::query("UPDATE api_cloud_github_installations SET suspended=true")
        .execute(&f.control.pool)
        .await
        .unwrap();
    assert!(
        f.control
            .automation_events("ws-bob", "fixture-credential", t)
            .await
            .unwrap()
            .is_empty()
    );
    let rejected: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM zuse_rust_automation_events WHERE state='rejected'",
    )
    .fetch_one(&f.control.pool)
    .await
    .unwrap();
    assert_eq!(rejected, 1);
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn admission_backpressure_preserves_schedule_and_reserves_completion_capacity() {
    let f = Fixture::new().await;
    let t = now();
    f.register(
        1,
        vec![AutomationTrigger::Schedule {
            cron: "* * * * *".into(),
            timezone: "UTC".into(),
            once_at: None,
        }],
        vec![AutomationNotification {
            channel: NotificationChannel::Email,
            destination: "fixture@example.test".into(),
        }],
        t,
    )
    .await;
    let due: i64 = sqlx::query_scalar("SELECT next_run_at FROM zuse_rust_automation_registrations")
        .fetch_one(&f.control.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO zuse_rust_automation_ingress(id,account_id,source,event_key,sealed,next_attempt_at,created_at,expires_at) SELECT 'fixture-'||n,'user-bob','slack','key-'||n,'sealed-fixture',$1,$1,$2 FROM generate_series(1,1500) n").bind(t).bind(t+RETENTION).execute(&f.control.pool).await.unwrap();
    assert_eq!(
        f.control
            .advance_automation_schedule("ws-bob", "triage", due)
            .await
            .unwrap_err()
            .code,
        "automation_backpressure"
    );
    let unchanged: i64 =
        sqlx::query_scalar("SELECT next_run_at FROM zuse_rust_automation_registrations")
            .fetch_one(&f.control.pool)
            .await
            .unwrap();
    assert_eq!(unchanged, due);
    // Completion receipts can still be admitted when new source events are blocked.
    f.control
        .automation_notifications(
            "ws-bob",
            "fixture-credential",
            "triage",
            "run-finished",
            "done",
            AutomationRunStatus::Completed,
            due,
        )
        .await
        .unwrap();
    sqlx::query("DELETE FROM zuse_rust_automation_ingress WHERE id IN ('fixture-1','fixture-2')")
        .execute(&f.control.pool)
        .await
        .unwrap();
    assert_eq!(
        f.control
            .advance_automation_schedule("ws-bob", "triage", due)
            .await
            .unwrap(),
        1
    );
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn cancelling_an_uncertain_launch_retains_an_idempotent_tombstone() {
    let f = Fixture::new().await;
    let t = now();
    let access = crate::access::Access {
        actor: crate::auth::Principal {
            account_id: "user-bob".into(),
        },
        scope: crate::access::Scope::Personal,
        owner_id: "user-bob".into(),
        membership: None,
    };
    for _ in 0..2 {
        assert_eq!(
            f.control
                .automation_cancel_launch(&access, "run-launch-1", t)
                .await
                .unwrap()["done"],
            true
        );
    }
    // An old wall-clock horizon cannot reopen a cancelled launch on recovery.
    sqlx::query("UPDATE zuse_rust_automation_launch_cancellations SET expires_at=$1")
        .bind(t - RETENTION)
        .execute(&f.control.pool)
        .await
        .unwrap();
    let mut tx = f.control.pool.begin().await.unwrap();
    assert_eq!(
        f.control
            .automation_launch_fence(&mut tx, "user-bob", "automation:run-launch-1")
            .await
            .unwrap_err()
            .code,
        "automation_launch_cancelled"
    );
    f.control
        .automation_launch_fence(&mut tx, "user-alice", "automation:run-launch-1")
        .await
        .unwrap();
    f.control
        .automation_launch_fence(&mut tx, "user-bob", "automation:another-run")
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    f.control.automation_once(t + RETENTION).await.unwrap();
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT account_id,launch_key,state FROM zuse_rust_automation_launch_cancellations",
    )
    .fetch_all(&f.control.pool)
    .await
    .unwrap();
    assert_eq!(
        rows,
        vec![(
            "user-bob".into(),
            "automation:run-launch-1".into(),
            "completed".into()
        )]
    );
    f.close().await;
}

#[derive(Default)]
struct EmailMock {
    fail: AtomicBool,
    sent: Mutex<Vec<(String, Value)>>,
}
async fn mock_email(
    axum::extract::State(state): axum::extract::State<Arc<EmailMock>>,
    headers: axum::http::HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> (axum::http::StatusCode, axum::Json<Value>) {
    state
        .sent
        .lock()
        .unwrap()
        .push((headers["idempotency-key"].to_str().unwrap().into(), body));
    (
        if state.fail.swap(false, Ordering::SeqCst) {
            axum::http::StatusCode::SERVICE_UNAVAILABLE
        } else {
            axum::http::StatusCode::OK
        },
        axum::Json(json!({"id":"fixture-email"})),
    )
}
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn email_outbox_retries_with_stable_provider_idempotency_key() {
    let mut f = Fixture::new().await;
    let t = now();
    let state = Arc::new(EmailMock::default());
    state.fail.store(true, Ordering::SeqCst);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = axum::Router::new()
        .route("/emails", axum::routing::post(mock_email))
        .with_state(state.clone());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Arc::get_mut(f.control.automations.as_mut().unwrap())
        .unwrap()
        .email_url = format!("http://{address}/emails").parse().unwrap();
    f.register(
        1,
        vec![AutomationTrigger::Manual {}],
        vec![AutomationNotification {
            channel: NotificationChannel::Email,
            destination: "recipient@example.test".into(),
        }],
        t,
    )
    .await;
    f.control
        .automation_notifications(
            "ws-bob",
            "fixture-credential",
            "triage",
            "run-email",
            "verified result",
            AutomationRunStatus::Completed,
            t,
        )
        .await
        .unwrap();
    f.control.automation_once(t).await.unwrap();
    f.control.automation_once(t + 3000).await.unwrap();
    let sent = state.sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0].0, sent[1].0);
    assert_eq!(sent[1].1["to"], json!(["recipient@example.test"]));
    assert!(
        sent[1].1["text"]
            .as_str()
            .unwrap()
            .contains("verified result")
    );
    let delivered: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM zuse_rust_automation_outbox WHERE state='delivered'",
    )
    .fetch_one(&f.control.pool)
    .await
    .unwrap();
    assert_eq!(delivered, 1);
    server.abort();
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn sleeping_schedule_queues_normal_lifecycle_resume_without_losing_event() {
    let f = Fixture::new().await;
    let t = now();
    sqlx::raw_sql(crate::runtime::lifecycle::MIGRATION)
        .execute(&f.control.pool)
        .await
        .unwrap();
    sqlx::raw_sql("CREATE TABLE api_cloud_billing_periods(period_id text PRIMARY KEY,account_id text,period_start bigint,period_end bigint,currency text,status text,included_provider_cost_micros bigint,markup_basis_points bigint,overage_cap_micros bigint); CREATE TABLE api_cloud_billing_ledger(period_id text,kind text,amount_micros bigint); CREATE TABLE api_cloud_billing_reservations(period_id text,expires_at bigint,provider_cost_micros bigint)").execute(&f.control.pool).await.unwrap();
    sqlx::query("INSERT INTO api_cloud_billing_periods VALUES('period-fixture','user-bob',$1,$2,'USD','active',1000000000,0,1000000000)").bind(t-1000).bind(t+RETENTION).execute(&f.control.pool).await.unwrap();
    f.register(
        1,
        vec![AutomationTrigger::Schedule {
            cron: "* * * * *".into(),
            timezone: "UTC".into(),
            once_at: None,
        }],
        vec![],
        t,
    )
    .await;
    let due: i64 = sqlx::query_scalar("SELECT next_run_at FROM zuse_rust_automation_registrations")
        .fetch_one(&f.control.pool)
        .await
        .unwrap();
    let mut config: Value = sqlx::query_scalar(
        "SELECT request_config FROM api_cloud_workspaces WHERE workspace_id='ws-bob'",
    )
    .fetch_one(&f.control.pool)
    .await
    .unwrap();
    config["runtimeCredentialKeyThumbprint"] = json!("fixture-credential-key");
    config["runtimeSigningKeyThumbprint"] = json!("fixture-signing-key");
    config["rustRuntimeStorage"] = json!({"storageIncarnationId":"fixture-storage"});
    config["rustStorageEnrollment"] = json!({"phase":"committed","generation":1,"sourceSandboxId":"machine-bob","storageIncarnationId":"fixture-storage","credentialKeyThumbprint":"fixture-credential-key","signingKeyThumbprint":"fixture-signing-key","capabilities":[zuse_protocol::cloud_lifecycle::CAPABILITY]});
    config["rustLifecycleOperation"] =
        json!({"id":"fixture-paused","action":"pause","phase":"paused"});
    sqlx::query("UPDATE api_cloud_workspaces SET state='paused',desired_state='paused',runtime_state='offline',request_config=$1 WHERE workspace_id='ws-bob'").bind(config).execute(&f.control.pool).await.unwrap();
    sqlx::query("INSERT INTO zuse_rust_lifecycle_operations VALUES('fixture-paused','ws-bob','fixture-pause',1,'machine-bob','fixture-storage','pause','paused',$1,$1)").bind(t).execute(&f.control.pool).await.unwrap();
    assert_eq!(
        f.control.automation_once(due).await.unwrap()["scheduled"],
        1
    );
    let workspace: Value = sqlx::query_scalar(
        "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id='ws-bob'",
    )
    .fetch_one(&f.control.pool)
    .await
    .unwrap();
    assert_eq!(workspace["state"], "provisioning");
    assert_eq!(workspace["desired_state"], "ready");
    let resumes: Vec<(String, String)> = sqlx::query_as(
        "SELECT operation_id,phase FROM zuse_rust_lifecycle_operations WHERE action='resume'",
    )
    .fetch_all(&f.control.pool)
    .await
    .unwrap();
    assert_eq!(resumes.len(), 1);
    assert_eq!(resumes[0].1, "waking");
    let jobs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM zuse_rust_jobs WHERE kind='workspace-lifecycle' AND state='pending'",
    )
    .fetch_one(&f.control.pool)
    .await
    .unwrap();
    assert_eq!(jobs, 1);
    let first = f
        .control
        .automation_events("ws-bob", "fixture-credential", due)
        .await
        .unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].event.source, "schedule");
    f.control.automation_once(due + 3000).await.unwrap();
    let second = f
        .control
        .automation_events("ws-bob", "fixture-credential", due + 3000)
        .await
        .unwrap();
    assert_eq!(second.len(), 1);
    assert_eq!(first[0].id, second[0].id);
    let resumed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM zuse_rust_lifecycle_operations WHERE action='resume'",
    )
    .fetch_one(&f.control.pool)
    .await
    .unwrap();
    assert_eq!(resumed, 1);
    let jobs: i64 =
        sqlx::query_scalar("SELECT count(*) FROM zuse_rust_jobs WHERE kind='workspace-lifecycle'")
            .fetch_one(&f.control.pool)
            .await
            .unwrap();
    assert_eq!(jobs, 1);
    f.close().await;
}
