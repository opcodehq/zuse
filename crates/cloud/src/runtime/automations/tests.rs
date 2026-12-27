//! These tests use a private schema and a loopback HTTP server; no provider is contacted.
use super::*;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ed25519_dalek::SigningKey;
use sqlx::postgres::PgPoolOptions;

struct Fixture {
    admin: PgPool,
    control: RuntimeControl,
    schema: String,
}
impl Fixture {
    async fn new() -> Self {
        Self::build(None).await
    }
    async fn build(objects: Option<Arc<dyn crate::objects::Objects>>) -> Self {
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
        let control = match objects {
            Some(objects) => control.with_transcript_objects(objects),
            None => control,
        };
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

/// `ws-bob`, owned by `owner`, sleeps with an every-minute schedule. Returns
/// when the schedule is next due.
async fn asleep_with_a_schedule(f: &Fixture, owner: &str, t: i64) -> i64 {
    sqlx::raw_sql(crate::runtime::lifecycle::MIGRATION)
        .execute(&f.control.pool)
        .await
        .unwrap();
    sqlx::raw_sql("CREATE TABLE api_cloud_billing_periods(period_id text PRIMARY KEY,account_id text,period_start bigint,period_end bigint,currency text,status text,included_provider_cost_micros bigint,markup_basis_points bigint,overage_cap_micros bigint); CREATE TABLE api_cloud_billing_ledger(period_id text,kind text,amount_micros bigint); CREATE TABLE api_cloud_billing_reservations(period_id text,expires_at bigint,provider_cost_micros bigint)").execute(&f.control.pool).await.unwrap();
    sqlx::query("INSERT INTO api_cloud_billing_periods VALUES('period-fixture',$3,$1,$2,'USD','active',1000000000,0,1000000000)").bind(t-1000).bind(t+RETENTION).bind(owner).execute(&f.control.pool).await.unwrap();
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
    due
}

/// Make `ws-bob` a workspace's computer, created for its member `bob`.
async fn give_to_team(f: &Fixture) {
    let team = json!({"rustActorId":"bob","sharingPolicy":{"audience":"private","permission":"view","creatorSubject":"bob","creatorMembershipId":"member-bob","grants":[],"revision":1}});
    sqlx::query("UPDATE api_cloud_workspaces SET account_id='organization:team',request_config=request_config || $1 WHERE workspace_id='ws-bob'").bind(team).execute(&f.control.pool).await.unwrap();
}

/// The same, for a workspace with a plan.
async fn give_to_paying_team(f: &Fixture) {
    give_to_team(f).await;
    sqlx::raw_sql("UPDATE api_entitlements SET account_id='organization:team' WHERE account_id='user-bob'; CREATE TABLE zuse_personal_workspace_migrations(organization_id text,state text); INSERT INTO zuse_personal_workspace_migrations VALUES('team','migrated')").execute(&f.control.pool).await.unwrap();
}

/// The machine of `ws-bob`, asleep with a schedule, was removed after its
/// backup, which is at `phase`.
async fn machine_removed_after_backup(f: &Fixture, owner: &str, phase: &str, t: i64) {
    for sql in [
        crate::gateway::MIGRATION,
        crate::runtime::recovery::MIGRATION,
        crate::runtime::restore::MIGRATION,
        include_str!("../../../migrations/0013_recovery_receipts.sql"),
        include_str!("../../../migrations/0014_restore_receipts.sql"),
    ] {
        sqlx::raw_sql(sql).execute(&f.control.pool).await.unwrap();
    }
    let digest = "a".repeat(64);
    let manifest = json!({"version":1,"operationId":"backup","workspaceId":"ws-bob","chatId":"chat-bob","sessionId":"session-bob","chunks":[digest],"archiveSha256":digest});
    let archive = json!({"recoveryArchive":{"version":1,"id":"backup","sourceSandboxId":"machine-bob","archivedAtMs":t,"expiresAtMs":t+RETENTION,"phase":phase,"verifiedChunks":1,"manifest":manifest}});
    let binding = json!({"workspaceId":"ws-bob","chatId":"chat-bob","sessionId":"session-bob","rustStorage":{"accountId":owner}});
    sqlx::query("INSERT INTO zuse_rust_recovery_operations(operation_id,workspace_id,generation,source_machine_id,storage_incarnation_id,binding,phase,manifest,expires_at,verified_at,verified_archive_sha256,created_at,updated_at) VALUES('backup','ws-bob',1,'machine-bob','fixture-storage',$1,$2,$3,$4,$5,$6,$5,$5)")
        .bind(binding).bind(phase).bind(manifest).bind(t + RETENTION).bind(t).bind(&digest).execute(&f.control.pool).await.unwrap();
    sqlx::query("UPDATE api_cloud_workspaces SET provider_sandbox_id=NULL,request_config=request_config || $1 WHERE workspace_id='ws-bob'").bind(archive).execute(&f.control.pool).await.unwrap();
}

/// The restore jobs of `ws-bob`: state, attempts used, last error.
async fn restores_of(f: &Fixture) -> Vec<(String, i64, Option<String>)> {
    sqlx::query_as("SELECT state,attempts::bigint,last_error_code FROM zuse_rust_jobs WHERE kind='workspace-restore' AND resource_id='ws-bob'")
        .fetch_all(&f.control.pool)
        .await
        .unwrap()
}

/// `ws-bob`'s state, its resumes, and the waiting event's state and code.
async fn wake_of(f: &Fixture) -> (String, i64, String, Option<String>) {
    sqlx::query_as("SELECT w.state,(SELECT count(*) FROM zuse_rust_lifecycle_operations WHERE action='resume'),e.state,e.error_code FROM api_cloud_workspaces w JOIN zuse_rust_automation_events e USING(workspace_id) WHERE w.workspace_id='ws-bob'")
        .fetch_one(&f.control.pool)
        .await
        .unwrap()
}

/// Found 2026-12-27: Interns in a workspace only checked in once somebody
/// opened them. The worker woke computers as a person whose id was the
/// workspace's, who is no member of it. As on the hosts, this worker has no
/// way to look members up.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_workspaces_sleeping_computer_wakes_for_its_schedule() {
    let f = Fixture::new().await;
    let t = now();
    give_to_paying_team(&f).await;
    let due = asleep_with_a_schedule(&f, "organization:team", t).await;
    assert!(!f.control.scope_authority_configured());
    f.control.automation_once(due).await.unwrap();
    assert_eq!(
        wake_of(&f).await,
        ("provisioning".into(), 1, "pending".into(), None)
    );
    // The computer that comes up finds the event waiting for it.
    let events = f
        .control
        .automation_events("ws-bob", "fixture-credential", due)
        .await
        .unwrap();
    assert_eq!(events.len(), 1);
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_workspace_without_a_plan_keeps_its_scheduled_event_and_its_computer_asleep() {
    let f = Fixture::new().await;
    let t = now();
    give_to_team(&f).await;
    // Without billing tables there is no paid plan to find.
    let due = asleep_with_a_schedule(&f, "organization:team", t).await;
    sqlx::raw_sql("DROP TABLE api_cloud_billing_periods CASCADE")
        .execute(&f.control.pool)
        .await
        .unwrap();
    f.control.automation_once(due).await.unwrap();
    assert_eq!(
        wake_of(&f).await,
        (
            "paused".into(),
            0,
            "pending".into(),
            Some(zuse_protocol::workspace_account::WORKSPACE_PLAN_REQUIRED.into())
        )
    );
    f.close().await;
}

/// A restore that stopped leaves its computer "provisioning", which reads like
/// one on its way up. The schedule starts the restore again, as Resume does.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_schedule_starts_a_failed_restore_again() {
    for owner in ["user-bob", "organization:team"] {
        let f = Fixture::new().await;
        let t = now();
        if owner != "user-bob" {
            give_to_paying_team(&f).await;
        }
        let due = asleep_with_a_schedule(&f, owner, t).await;
        machine_removed_after_backup(&f, owner, "restoring", t).await;
        sqlx::raw_sql("UPDATE api_cloud_workspaces SET state='provisioning',desired_state='ready',request_config=request_config || '{\"rustRestoreOperationId\":\"restore\"}' WHERE workspace_id='ws-bob'").execute(&f.control.pool).await.unwrap();
        let mut tx = f.control.pool.begin().await.unwrap();
        crate::jobs::enqueue(
            &mut tx,
            "restore:restore",
            crate::runtime::restore::JOB_KIND,
            "ws-bob",
            1,
            &json!({"operationId":"restore"}),
            t,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        sqlx::query("UPDATE zuse_rust_jobs SET state='failed',attempts=9,last_error_code=$1 WHERE kind='workspace-restore'").bind(crate::runtime::restore::LAUNCH_TIMED_OUT).execute(&f.control.pool).await.unwrap();

        f.control.automation_once(due).await.unwrap();
        assert_eq!(
            restores_of(&f).await,
            [("pending".into(), 0, None)],
            "{owner}"
        );
        // It wakes no machine beside the one being restored.
        assert_eq!(
            wake_of(&f).await,
            ("provisioning".into(), 0, "pending".into(), None),
            "{owner}"
        );

        // One that is at work is left alone.
        sqlx::raw_sql("UPDATE zuse_rust_jobs SET state='running',attempts=1")
            .execute(&f.control.pool)
            .await
            .unwrap();
        f.control.automation_once(due + 3000).await.unwrap();
        assert_eq!(
            restores_of(&f).await,
            [("running".into(), 1, None)],
            "{owner}"
        );
        f.close().await;
    }
}

/// An unarchived computer sleeps without a machine once its backup replaced
/// it. There is nothing to wake: the schedule restores it, as Resume does.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_schedule_restores_a_sleeping_computer_whose_machine_was_removed() {
    for owner in ["user-bob", "organization:team"] {
        let f = Fixture::new().await;
        let t = now();
        if owner != "user-bob" {
            give_to_paying_team(&f).await;
        }
        let due = asleep_with_a_schedule(&f, owner, t).await;
        machine_removed_after_backup(&f, owner, "retired", t).await;
        sqlx::raw_sql("CREATE TABLE api_cloud_project_builds(account_id text,project_id text,provider text,state text,snapshot_id text,settings jsonb,updated_at bigint); CREATE TABLE api_cloud_snapshots(account_id text,provider text,snapshot_id text,state text)").execute(&f.control.pool).await.unwrap();
        sqlx::query("INSERT INTO api_cloud_project_builds VALUES($1,'project','boxd','ready','snapshot','{\"runtimeRpcProtocol\":\"zuse-rpc-v1\",\"rustRuntimeStorageFormat\":\"zuse-rust-engine-v1\"}',1)").bind(owner).execute(&f.control.pool).await.unwrap();

        f.control.automation_once(due).await.unwrap();
        assert_eq!(
            wake_of(&f).await,
            ("provisioning".into(), 0, "pending".into(), None),
            "{owner}"
        );
        assert_eq!(
            restores_of(&f).await,
            [("pending".into(), 0, None)],
            "{owner}"
        );
        // Asking again while it is restored queues nothing more.
        f.control.automation_once(due + 3000).await.unwrap();
        assert_eq!(restores_of(&f).await.len(), 1, "{owner}");
        f.close().await;
    }
}

/// A schedule that comes due while the computer falls asleep is not lost to
/// a lifecycle conflict: the computer comes back once the sleep completed.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_schedule_due_while_the_computer_falls_asleep_wakes_it_afterwards() {
    let f = Fixture::new().await;
    let t = now();
    let due = asleep_with_a_schedule(&f, "user-bob", t).await;
    sqlx::query("UPDATE api_cloud_workspaces SET state='pausing',request_config=jsonb_set(request_config,'{rustLifecycleOperation,phase}','\"quiescing\"') WHERE workspace_id='ws-bob'").execute(&f.control.pool).await.unwrap();
    f.control.automation_once(due).await.unwrap();
    assert_eq!(
        wake_of(&f).await,
        ("pausing".into(), 0, "pending".into(), None)
    );
    let after: Value = sqlx::query_scalar("SELECT request_config->'rustWakeAfterPause' FROM api_cloud_workspaces WHERE workspace_id='ws-bob'")
        .fetch_one(&f.control.pool)
        .await
        .unwrap();
    assert_eq!(after["pauseOperationId"], "fixture-paused");
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn sleeping_schedule_queues_normal_lifecycle_resume_without_losing_event() {
    let f = Fixture::new().await;
    let due = asleep_with_a_schedule(&f, "user-bob", now()).await;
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

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn computer_started_turns_keep_it_awake_and_register_their_conversations() {
    let f = Fixture::new().await;
    let t = now();
    // Activity needs the runtime's own credential, and moves the idle deadline.
    assert!(
        f.control
            .runtime_activity("ws-bob", "wrong", t)
            .await
            .is_err()
    );
    f.control
        .runtime_activity("ws-bob", "fixture-credential", t)
        .await
        .unwrap();
    let last: Option<i64> = sqlx::query_scalar(
        "SELECT last_activity_at FROM api_cloud_workspaces WHERE workspace_id='ws-bob'",
    )
    .fetch_one(&f.control.pool)
    .await
    .unwrap();
    assert_eq!(last, Some(t));

    // Only the tables this path touches, as their migrations define them.
    sqlx::raw_sql("CREATE TABLE zuse_rust_task_command_policies(workspace_id text PRIMARY KEY REFERENCES api_cloud_workspaces(workspace_id) ON DELETE CASCADE, owner_id text NOT NULL, policy_revision bigint NOT NULL, ciphertext text NOT NULL, created_at bigint NOT NULL, updated_at bigint NOT NULL); CREATE TABLE zuse_rust_task_command_sessions(workspace_id text NOT NULL REFERENCES zuse_rust_task_command_policies(workspace_id) ON DELETE CASCADE, session_id text NOT NULL CHECK(length(session_id) BETWEEN 1 AND 512), thread_id text NOT NULL, state text NOT NULL CHECK(state IN ('active','archived')), queue_paused boolean NOT NULL DEFAULT false, metadata_ciphertext text, created_at bigint NOT NULL, PRIMARY KEY(workspace_id,session_id)); CREATE TABLE zuse_rust_account_event_outbox(outbox_id bigserial PRIMARY KEY, owner_id text NOT NULL, kind text NOT NULL, resource_id text NOT NULL, workspace_id text, payload jsonb NOT NULL DEFAULT '{}', created_at bigint NOT NULL)")
        .execute(&f.control.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO zuse_rust_task_command_policies VALUES('ws-bob','user-bob',1,'sealed',$1,$1)",
    )
    .bind(t)
    .execute(&f.control.pool)
    .await
    .unwrap();
    let ids: Vec<(String, Option<i64>)> = vec![
        ("zapper-release-0".to_owned(), Some(t - 5_000)),
        ("zapper-worker-a".to_owned(), None),
    ];
    assert!(
        f.control
            .runtime_register_sessions("ws-bob", "wrong", &ids, t)
            .await
            .is_err()
    );
    assert!(
        f.control
            .runtime_register_sessions(
                "ws-bob",
                "fixture-credential",
                &[("bad\nid".into(), None)],
                t
            )
            .await
            .is_err()
    );
    let first = f
        .control
        .runtime_register_sessions("ws-bob", "fixture-credential", &ids, t)
        .await
        .unwrap();
    assert_eq!(first["registered"], 2);
    let again = f
        .control
        .runtime_register_sessions("ws-bob", "fixture-credential", &ids, t)
        .await
        .unwrap();
    assert_eq!(again["registered"], 0);
    let threads: Vec<String> = sqlx::query_scalar("SELECT thread_id FROM zuse_rust_task_command_sessions WHERE workspace_id='ws-bob' ORDER BY session_id")
        .fetch_all(&f.control.pool)
        .await
        .unwrap();
    assert_eq!(threads, ["chat-bob", "chat-bob"]);
    // A conversation keeps the start the computer gave it; one without
    // takes the server's time.
    let started: Vec<i64> = sqlx::query_scalar("SELECT created_at FROM zuse_rust_task_command_sessions WHERE workspace_id='ws-bob' ORDER BY session_id")
        .fetch_all(&f.control.pool)
        .await
        .unwrap();
    assert_eq!(started, [t - 5_000, t]);
    assert!(
        f.control
            .runtime_register_sessions(
                "ws-bob",
                "fixture-credential",
                &[("from-the-future".into(), Some(t + 3_600_000))],
                t
            )
            .await
            .is_err()
    );
    let events: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM zuse_rust_account_event_outbox WHERE workspace_id='ws-bob' AND payload->>'sessionsChanged'='true'")
        .fetch_one(&f.control.pool)
        .await
        .unwrap();
    assert_eq!(events, 1);
    // At capacity, known IDs and duplicate entries consume no new slots.
    sqlx::query("INSERT INTO zuse_rust_task_command_sessions(workspace_id,session_id,thread_id,state,created_at) SELECT 'ws-bob','filler-' || n,'chat-bob','active',$1 FROM generate_series(1,253) n")
        .bind(t).execute(&f.control.pool).await.unwrap();
    let mixed = vec![
        ("last-session".into(), None),
        ids[0].clone(),
        ("last-session".into(), None),
    ];
    let result = f
        .control
        .runtime_register_sessions("ws-bob", "fixture-credential", &mixed, t)
        .await
        .unwrap();
    assert_eq!(result["registered"], 1);
    let retry = f
        .control
        .runtime_register_sessions("ws-bob", "fixture-credential", &mixed, t)
        .await
        .unwrap();
    assert_eq!(retry["registered"], 0);
    sqlx::query("DELETE FROM zuse_rust_task_command_sessions WHERE session_id='last-session'")
        .execute(&f.control.pool)
        .await
        .unwrap();
    assert!(
        f.control
            .runtime_register_sessions(
                "ws-bob",
                "fixture-credential",
                &[("new-a".into(), None), ("new-b".into(), None)],
                t
            )
            .await
            .is_err()
    );
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM zuse_rust_task_command_sessions WHERE workspace_id='ws-bob'",
    )
    .fetch_one(&f.control.pool)
    .await
    .unwrap();
    assert_eq!(count, 255);
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn computer_publishes_intern_copies_that_people_read_while_it_sleeps() {
    use zuse_protocol::interns::{Intern, InternFile, InternSnapshot};
    let f = Fixture::new().await;
    sqlx::raw_sql(include_str!(
        "../../../migrations/0092_zapper_snapshots.sql"
    ))
    .execute(&f.control.pool)
    .await
    .unwrap();
    let t = now();
    // The coordinator registration path's tables, as their migrations define them.
    sqlx::raw_sql("CREATE TABLE zuse_rust_task_command_policies(workspace_id text PRIMARY KEY REFERENCES api_cloud_workspaces(workspace_id) ON DELETE CASCADE, owner_id text NOT NULL, policy_revision bigint NOT NULL, ciphertext text NOT NULL, created_at bigint NOT NULL, updated_at bigint NOT NULL); CREATE TABLE zuse_rust_task_command_sessions(workspace_id text NOT NULL REFERENCES zuse_rust_task_command_policies(workspace_id) ON DELETE CASCADE, session_id text NOT NULL CHECK(length(session_id) BETWEEN 1 AND 512), thread_id text NOT NULL, state text NOT NULL CHECK(state IN ('active','archived')), queue_paused boolean NOT NULL DEFAULT false, metadata_ciphertext text, created_at bigint NOT NULL, PRIMARY KEY(workspace_id,session_id)); CREATE TABLE zuse_rust_account_event_outbox(outbox_id bigserial PRIMARY KEY, owner_id text NOT NULL, kind text NOT NULL, resource_id text NOT NULL, workspace_id text, payload jsonb NOT NULL DEFAULT '{}', created_at bigint NOT NULL)")
        .execute(&f.control.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO zuse_rust_task_command_policies VALUES('ws-bob','user-bob',1,'sealed',$1,$1)",
    )
    .bind(t)
    .execute(&f.control.pool)
    .await
    .unwrap();
    let intern: Intern = serde_json::from_value(json!({"id":"release","revision":3,"activityRevision":1,"config":{"name":"Release","purpose":"Ship","homeDeviceId":"computer","repositories":[],"coordinatorModel":{"harness":"mock","model":null},"workerDeviceId":"computer","maxConcurrentWorkers":2,"maxFollowups":3},"status":"active","coordinatorChatId":"zapper-release-0","previousCoordinatorChats":[],"workers":[],"decisions":[],"issues":[],"folders":[]})).unwrap();
    let mut intern = intern;
    intern.id = "z".repeat(160);
    let snapshot = |intern: Intern, notes: &str| InternSnapshot {
        threads: Default::default(),
        intern,
        files: vec![InternFile {
            item_id: None,
            path: "NOTES.md".into(),
            version: 2,
            content: notes.into(),
            deleted: false,
        }],
        events: vec![],
    };
    let bob = |account: &str| crate::access::Access {
        actor: crate::auth::Principal {
            account_id: account.into(),
        },
        scope: crate::access::Scope::Personal,
        owner_id: account.into(),
        membership: None,
    };
    assert!(
        f.control
            .runtime_publish_interns("ws-bob", "wrong", vec![], t)
            .await
            .is_err()
    );
    f.control
        .runtime_publish_interns(
            "ws-bob",
            "fixture-credential",
            vec![snapshot(intern.clone(), "plan")],
            t,
        )
        .await
        .unwrap();
    // Publishing registers the Intern's conversation, so the first answer
    // or message to it is admitted (never cloud_task_session_not_registered).
    let coordinator: Option<String> = sqlx::query_scalar(
        "SELECT thread_id FROM zuse_rust_task_command_sessions WHERE workspace_id='ws-bob' AND session_id='zapper-release-0' AND state='active'",
    )
    .fetch_optional(&f.control.pool)
    .await
    .unwrap();
    assert!(coordinator.is_some(), "the coordinator is registered");
    let read = f
        .control
        .workspace_interns("ws-bob", &bob("user-bob"))
        .await
        .unwrap();
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].intern.revision, 3);
    assert_eq!(read[0].files[0].content, "plan");
    // Stored sealed, and other accounts can't read it.
    let sealed: String = sqlx::query_scalar("SELECT sealed FROM zuse_rust_zapper_snapshots")
        .fetch_one(&f.control.pool)
        .await
        .unwrap();
    assert!(!sealed.contains("plan"));
    assert!(
        f.control
            .workspace_interns("ws-bob", &bob("user-eve"))
            .await
            .is_err()
    );
    // Oversized files are refused; a newer copy replaces the old one; a
    // Intern missing from the list was deleted.
    let huge = "x".repeat(zuse_protocol::interns::SNAPSHOT_FILE_BYTES + 1);
    assert!(
        f.control
            .runtime_publish_interns(
                "ws-bob",
                "fixture-credential",
                vec![snapshot(intern.clone(), &huge)],
                t
            )
            .await
            .is_err()
    );
    let mut newer = intern.clone();
    newer.revision = 4;
    f.control
        .runtime_publish_interns(
            "ws-bob",
            "fixture-credential",
            vec![snapshot(newer, "done")],
            t + 1,
        )
        .await
        .unwrap();
    let read = f
        .control
        .workspace_interns("ws-bob", &bob("user-bob"))
        .await
        .unwrap();
    assert_eq!(
        (read[0].intern.revision, read[0].files[0].content.as_str()),
        (4, "done")
    );
    // Accepted large sets retain coordinator metadata while file previews
    // stay within both sealed-row and client response limits.
    let large: Vec<_> = (0..4)
        .map(|n| {
            let mut item = snapshot(intern.clone(), "unused");
            item.intern.id = format!("large-{n}");
            item.files = (0..40)
                .map(|file| InternFile {
                    item_id: None,
                    path: format!("file-{file}.md"),
                    version: 1,
                    content: "x".repeat(zuse_protocol::interns::SNAPSHOT_FILE_BYTES),
                    deleted: false,
                })
                .collect();
            item
        })
        .collect();
    f.control
        .runtime_publish_interns("ws-bob", "fixture-credential", large, t + 2)
        .await
        .unwrap();
    let bounded = f
        .control
        .workspace_interns("ws-bob", &bob("user-bob"))
        .await
        .unwrap();
    assert_eq!(bounded.len(), 4);
    assert!(bounded.iter().map(|s| s.files.len()).sum::<usize>() < 160);
    assert!(serde_json::to_vec(&bounded).unwrap().len() <= 6 * 1024 * 1024);
    // Empty previews still consume metadata bytes. Trimming a collection
    // must not repeatedly serialize it or get stuck on an exhausted row.
    let empty_files: Vec<_> = (0..5)
        .map(|n| {
            let mut item = snapshot(intern.clone(), "unused");
            item.intern.id = format!("empty-{n}");
            item.files = (0..5000)
                .map(|file| InternFile {
                    item_id: None,
                    path: format!("{}-{file}.md", "f".repeat(230)),
                    version: 1,
                    content: String::new(),
                    deleted: false,
                })
                .collect();
            item
        })
        .collect();
    f.control
        .runtime_publish_interns("ws-bob", "fixture-credential", empty_files, t + 3)
        .await
        .unwrap();
    let bounded = f
        .control
        .workspace_interns("ws-bob", &bob("user-bob"))
        .await
        .unwrap();
    assert_eq!(bounded.len(), 5);
    assert!(bounded.iter().map(|s| s.files.len()).sum::<usize>() < 25_000);
    assert!(serde_json::to_vec(&bounded).unwrap().len() <= 6 * 1024 * 1024);
    f.control
        .runtime_publish_interns("ws-bob", "fixture-credential", vec![], t + 2)
        .await
        .unwrap();
    assert!(
        f.control
            .workspace_interns("ws-bob", &bob("user-bob"))
            .await
            .unwrap()
            .is_empty()
    );
    sqlx::query("UPDATE api_cloud_workspaces SET state='deleted' WHERE workspace_id='ws-bob'")
        .execute(&f.control.pool)
        .await
        .unwrap();
    assert!(
        f.control
            .workspace_interns("ws-bob", &bob("user-bob"))
            .await
            .is_err()
    );
    f.close().await;
}

/// Object storage standing in for R2.
#[derive(Default)]
struct MemoryObjects(std::sync::Mutex<std::collections::BTreeMap<String, Vec<u8>>>);
#[async_trait::async_trait]
impl crate::objects::Objects for MemoryObjects {
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, ApiError> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }
    async fn put(&self, key: &str, bytes: &[u8]) -> Result<(), ApiError> {
        self.0.lock().unwrap().insert(key.into(), bytes.to_vec());
        Ok(())
    }
    fn presign(
        &self,
        _request: crate::objects::Presign,
        key: &str,
        _now: i64,
    ) -> Result<String, ApiError> {
        Ok(format!("https://objects.test/{key}"))
    }
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn intern_files_live_on_drive_and_retries_apply_once() {
    use crate::runtime::intern_files::Request;
    let objects = Arc::new(MemoryObjects::default());
    let f = Fixture::build(Some(objects.clone())).await;
    for migration in [
        include_str!("../../../migrations/0091_drive.sql"),
        include_str!("../../../migrations/0093_zapper_drive.sql"),
        include_str!("../../../migrations/0098_drive_cleanup_and_thread_delivery.sql"),
        include_str!("../../../migrations/0099_personal_drive_deletion_fence.sql"),
    ] {
        sqlx::raw_sql(migration)
            .execute(&f.control.pool)
            .await
            .unwrap();
    }
    let t = now();
    let call = |intern: &'static str, request: Request| {
        let control = &f.control;
        async move {
            control
                .runtime_intern_files("ws-bob", "fixture-credential", intern, request, t)
                .await
        }
    };
    let write = |command: &str, path: &str, content: &str, expected: u64| Request::Write {
        expected_item_id: None,
        command_id: command.into(),
        path: path.into(),
        content: content.into(),
        expected_version: expected,
    };
    assert!(
        f.control
            .runtime_intern_files("ws-bob", "wrong", "release", Request::List, t)
            .await
            .is_err()
    );
    // A receipt failure models a process loss between mutation and recording.
    // Each mutation must roll back, and retrying the same command must succeed.
    sqlx::raw_sql("CREATE FUNCTION reject_drive_receipt() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'receipt unavailable'; END $$")
        .execute(&f.control.pool).await.unwrap();
    for op in ["write", "move", "delete"] {
        sqlx::raw_sql("CREATE TRIGGER reject_drive_receipt BEFORE INSERT ON zuse_rust_zapper_drive_writes FOR EACH ROW EXECUTE FUNCTION reject_drive_receipt()")
            .execute(&f.control.pool).await.unwrap();
        let request = || match op {
            "write" => write("atomic-write", "atomic.md", "original", 0),
            "move" => Request::Move {
                expected_item_id: None,
                command_id: "atomic-move".into(),
                path: "atomic.md".into(),
                to: "moved.md".into(),
                expected_version: Some(1),
            },
            _ => Request::Delete {
                expected_item_id: None,
                command_id: "atomic-delete".into(),
                path: "moved.md".into(),
                expected_version: Some(1),
            },
        };
        let before = call("atomic", Request::List).await.unwrap();
        assert!(call("atomic", request()).await.is_err());
        let listing = call("atomic", Request::List).await.unwrap();
        assert_eq!(listing, before, "{op} must roll back with its receipt");
        sqlx::raw_sql("DROP TRIGGER reject_drive_receipt ON zuse_rust_zapper_drive_writes")
            .execute(&f.control.pool)
            .await
            .unwrap();
        let result = call("atomic", request()).await.unwrap();
        assert_eq!(call("atomic", request()).await.unwrap(), result);
    }
    sqlx::raw_sql("CREATE TRIGGER reject_drive_receipt BEFORE INSERT ON zuse_rust_zapper_drive_writes FOR EACH ROW EXECUTE FUNCTION reject_drive_receipt()")
        .execute(&f.control.pool).await.unwrap();
    let attempt = |id| write(id, "staging.md", "preserved", 0);
    assert!(call("atomic", attempt("expired")).await.is_err());
    sqlx::raw_sql("DROP TRIGGER reject_drive_receipt ON zuse_rust_zapper_drive_writes")
        .execute(&f.control.pool)
        .await
        .unwrap();
    let abandoned: String = sqlx::query_scalar("UPDATE zuse_drive_uploads SET expires_at=1 WHERE name='staging.md' AND committed_version IS NULL RETURNING object_id")
        .fetch_one(&f.control.pool).await.unwrap();
    assert_eq!(
        call("atomic", attempt("expired")).await.unwrap_err().code,
        "drive_upload_expired"
    );
    let retry = call("atomic", attempt("fresh")).await.unwrap();
    assert_eq!(call("atomic", attempt("fresh")).await.unwrap(), retry);
    let committed: String = sqlx::query_scalar(
        "SELECT object_id FROM zuse_drive_uploads WHERE name='staging.md' AND committed_version=1",
    )
    .fetch_one(&f.control.pool)
    .await
    .unwrap();
    assert_ne!(committed, abandoned);
    assert!(sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM zuse_drive_uploads WHERE object_id=$1 AND committed_version IS NULL)")
        .bind(abandoned).fetch_one(&f.control.pool).await.unwrap());
    // IDs accepted by the engine must also fit the remote folder mapping.
    let longest = "z".repeat(160);
    f.control
        .runtime_intern_files(
            "ws-bob",
            "fixture-credential",
            &longest,
            write("long-zapper-id", "NOTES.md", "supported", 0),
            t,
        )
        .await
        .unwrap();
    // A new Intern's empty files, then a real edit.
    call("release", write("c1", "NOTES.md", "", 0))
        .await
        .unwrap();
    let edited = call("release", write("c2", "NOTES.md", "ship friday", 1))
        .await
        .unwrap();
    assert_eq!(edited["version"], 2);
    // A retry returns the first result; a stale version conflicts.
    assert_eq!(
        call("release", write("c2", "NOTES.md", "ship friday", 1))
            .await
            .unwrap(),
        edited
    );
    assert_eq!(
        call("release", write("c3", "NOTES.md", "stale", 1))
            .await
            .unwrap_err()
            .code,
        "zapper_file_version_conflict"
    );
    let read = call(
        "release",
        Request::Read {
            path: "NOTES.md".into(),
            version: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(read["content"], "ship friday");
    let first = call(
        "release",
        Request::Read {
            path: "NOTES.md".into(),
            version: Some(1),
        },
    )
    .await
    .unwrap();
    assert_eq!(first["content"], "");
    // Folders appear as needed; files move and delete.
    let report_file = call("release", write("c4", "reports/day-1.md", "all green", 0))
        .await
        .unwrap();
    call(
        "release",
        Request::Move {
            expected_item_id: None,
            command_id: "c5".into(),
            path: "reports/day-1.md".into(),
            to: "handoffs/day-1.md".into(),
            expected_version: Some(1),
        },
    )
    .await
    .unwrap();
    call(
        "release",
        Request::Delete {
            expected_item_id: None,
            command_id: "c6".into(),
            path: "NOTES.md".into(),
            expected_version: Some(2),
        },
    )
    .await
    .unwrap();
    let listed = call("release", Request::List).await.unwrap();
    assert_eq!(
        listed["files"],
        json!([{"path":"handoffs/day-1.md","version":1,"sizeBytes":9,"itemId":report_file["itemId"]}])
    );
    assert_eq!(listed["folders"], json!(["handoffs", "reports"]));
    // History lists every version; a stale delete conflicts; a folder
    // deletes with everything in it.
    let history = call(
        "release",
        Request::History {
            path: "handoffs/day-1.md".into(),
        },
    )
    .await
    .unwrap();
    assert_eq!(history["versions"][0]["version"], 1);
    call("release", write("c9", "handoffs/day-2.md", "x", 0))
        .await
        .unwrap();
    assert!(
        call(
            "release",
            Request::Delete {
                expected_item_id: None,
                command_id: "c10".into(),
                path: "handoffs/day-2.md".into(),
                expected_version: Some(5)
            }
        )
        .await
        .is_err()
    );
    call(
        "release",
        Request::Delete {
            expected_item_id: None,
            command_id: "c11".into(),
            path: "handoffs".into(),
            expected_version: None,
        },
    )
    .await
    .unwrap();
    let listed = call("release", Request::List).await.unwrap();
    assert_eq!(listed["files"], json!([]));
    assert_eq!(listed["folders"], json!(["reports"]));
    assert_eq!(
        call(
            "release",
            Request::Move {
                expected_item_id: None,
                command_id: "missing-move".into(),
                path: "absent".into(),
                to: "absent/child".into(),
                expected_version: None,
            }
        )
        .await
        .unwrap_err()
        .code,
        "zapper_file_not_found"
    );
    // Each Intern has its own folder; paths can't climb out of it.
    assert_eq!(
        call("other", Request::List).await.unwrap()["files"],
        json!([])
    );
    assert!(
        call("release", write("c7", "../escape.md", "x", 0))
            .await
            .is_err()
    );
    assert!(
        call("release", write("c8", "a//b.md", "x", 0))
            .await
            .is_err()
    );
    // Folder actions compare the complete confirmed file snapshot.
    let first_file = call("release", write("snapshot-a1", "batch/a.md", "one", 0))
        .await
        .unwrap();
    let first_id = first_file["itemId"].as_str().unwrap().to_owned();
    call("release", write("snapshot-a2", "batch/a.md", "two", 1))
        .await
        .unwrap();
    let folder_entry = |listing: &Value, path: &str| zuse_protocol::interns::InternFileVersion {
        path: path.into(),
        version: 0,
        item_id: Some(listing["folderIds"][path].as_str().unwrap().into()),
    };
    let batch = folder_entry(&call("release", Request::List).await.unwrap(), "batch");
    let old = vec![
        batch.clone(),
        zuse_protocol::interns::InternFileVersion {
            item_id: Some(first_id.clone()),
            path: "batch/a.md".into(),
            version: 1,
        },
    ];
    assert!(
        call(
            "release",
            Request::DeleteFolder {
                expected_item_id: None,
                command_id: "stale-delete".into(),
                path: "batch".into(),
                files: old.clone()
            }
        )
        .await
        .is_err()
    );
    assert!(
        call(
            "release",
            Request::MoveFolder {
                command_id: "stale-move".into(),
                path: "batch".into(),
                to: "new-parent/renamed".into(),
                files: old
            }
        )
        .await
        .is_err()
    );
    let listing = call("release", Request::List).await.unwrap();
    assert!(listing["folderIds"]["new-parent"].is_null());
    let reviewed = vec![
        batch.clone(),
        zuse_protocol::interns::InternFileVersion {
            item_id: Some(first_id.clone()),
            path: "batch/a.md".into(),
            version: 2,
        },
    ];
    let mut replaced = reviewed.clone();
    replaced[0].item_id = Some("different-folder".into());
    assert!(
        call(
            "release",
            Request::MoveFolder {
                command_id: "wrong-folder".into(),
                path: "batch".into(),
                to: "renamed".into(),
                files: replaced,
            }
        )
        .await
        .is_err()
    );
    call(
        "release",
        Request::CreateFolder {
            command_id: "add-empty".into(),
            path: "batch/empty".into(),
            must_be_new: true,
        },
    )
    .await
    .unwrap();
    assert!(
        call(
            "release",
            Request::DeleteFolder {
                expected_item_id: batch.item_id.clone(),
                command_id: "migration-unseen-folder".into(),
                path: "batch".into(),
                files: reviewed[1..].to_vec(),
            }
        )
        .await
        .is_err()
    );
    let mut confirmed = reviewed;
    confirmed.push(folder_entry(
        &call("release", Request::List).await.unwrap(),
        "batch/empty",
    ));
    call(
        "release",
        Request::DeleteFolder {
            expected_item_id: None,
            command_id: "fresh-delete".into(),
            path: "batch".into(),
            files: confirmed,
        },
    )
    .await
    .unwrap();
    call("release", write("rules", "AGENTS.md", "rules", 0))
        .await
        .unwrap();
    assert!(
        call(
            "release",
            Request::DeleteFolder {
                expected_item_id: None,
                command_id: "reserved-delete".into(),
                path: "AGENTS.md".into(),
                files: vec![]
            }
        )
        .await
        .is_err()
    );
    call("release", write("snapshot-notes", "NOTES.md", "notes", 0))
        .await
        .unwrap();
    call("release", write("snapshot-other", "extra.md", "extra", 0))
        .await
        .unwrap();
    let snapshot = call("release", Request::Snapshot).await.unwrap();
    assert_eq!(snapshot["otherFileCount"], 1);
    let notes = snapshot["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == "NOTES.md")
        .unwrap();
    assert_eq!(notes["version"], 1);
    assert!(notes["content"].is_null());
    let body = call(
        "release",
        Request::ReadItem {
            item_id: notes["itemId"].as_str().unwrap().into(),
            version: 1,
        },
    )
    .await
    .unwrap();
    assert_eq!(body["content"], "notes");
    // Replacing an item can reset its Drive version to 1; the stable identity
    // must still invalidate a previously confirmed folder snapshot.
    let prior = call(
        "release",
        write("replace-first", "replace/a.md", "first", 0),
    )
    .await
    .unwrap();
    let prior_id = prior["itemId"].as_str().unwrap().to_owned();
    call(
        "release",
        Request::Delete {
            command_id: "replace-delete".into(),
            path: "replace/a.md".into(),
            expected_version: Some(1),
            expected_item_id: Some(prior_id.clone()),
        },
    )
    .await
    .unwrap();
    let replacement = call(
        "release",
        write("replace-second", "replace/a.md", "second", 0),
    )
    .await
    .unwrap();
    assert_ne!(prior["itemId"], replacement["itemId"]);
    assert!(
        call(
            "release",
            Request::DeleteFolder {
                command_id: "stale-replacement-folder".into(),
                path: "replace".into(),
                expected_item_id: None,
                files: vec![
                    folder_entry(&call("release", Request::List).await.unwrap(), "replace"),
                    zuse_protocol::interns::InternFileVersion {
                        path: "replace/a.md".into(),
                        version: 1,
                        item_id: Some(prior_id)
                    }
                ]
            }
        )
        .await
        .is_err()
    );
    // Object storage holds only sealed bytes.
    assert!(
        objects
            .0
            .lock()
            .unwrap()
            .values()
            .all(|bytes| !String::from_utf8_lossy(bytes).contains("all green"))
    );
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn intern_threads_link_to_their_coordinator_and_queue_one_report_per_turn() {
    use zuse_protocol::cloud_orchestration::InternThread;
    let f = Fixture::new().await;
    let t = now();
    sqlx::query("INSERT INTO zuse_rust_control_owners SELECT 'workspace',workspace_id,'rust',(request_config->>'runtimeGeneration')::bigint,0 FROM api_cloud_workspaces WHERE workspace_id='ws-alice' ON CONFLICT DO NOTHING").execute(&f.control.pool).await.unwrap();
    let queue = |command: &'static str| {
        let control = &f.control;
        async move {
            let mut tx = control.pool.begin().await.unwrap();
            control
                .queue_intern_reports_tx(&mut tx, "ws-alice", &[command.to_owned()], t)
                .await
                .unwrap();
            tx.commit().await.unwrap();
        }
    };
    let reach = |command: &'static str, state: &'static str| {
        let (control, queue) = (&f.control, queue(command));
        async move {
            sqlx::query("UPDATE zuse_rust_task_command_execution SET state=$2 WHERE command_id=$1")
                .bind(command)
                .bind(state)
                .execute(&control.pool)
                .await
                .unwrap();
            queue.await;
        }
    };
    // Before the migration, progress keeps working and queues nothing.
    queue("early").await;
    sqlx::raw_sql("CREATE TABLE zuse_rust_task_command_sessions(workspace_id text NOT NULL, session_id text NOT NULL, thread_id text NOT NULL, state text NOT NULL, queue_paused boolean NOT NULL DEFAULT false, metadata_ciphertext text, created_at bigint NOT NULL, PRIMARY KEY(workspace_id,session_id)); INSERT INTO zuse_rust_task_command_sessions VALUES('ws-bob','zapper-release-0','chat-bob','active',false,NULL,0)")
        .execute(&f.control.pool)
        .await
        .unwrap();
    sqlx::raw_sql(include_str!("../../../migrations/0094_zapper_threads.sql"))
        .execute(&f.control.pool)
        .await
        .unwrap();
    sqlx::raw_sql(include_str!(
        "../../../migrations/0098_drive_cleanup_and_thread_delivery.sql"
    ))
    .execute(&f.control.pool)
    .await
    .unwrap();
    let link = |coordinator: &str| InternThread {
        intern_id: "release".into(),
        coordinator_chat_id: coordinator.into(),
        worker_chat_id: "zapper-worker-1".into(),
        name: "Fix login".into(),
    };
    assert!(
        f.control
            .link_intern_thread("ws-bob", "ws-alice", &link("unknown-chat"), "delegate-1", t)
            .await
            .is_err()
    );
    // A fast worker can finish before the request handler saves its link.
    // Turns run on their conversation's execution lane; an answer to the
    // thread's question rides the control lane.
    sqlx::raw_sql("CREATE TABLE zuse_rust_task_command_execution(workspace_id text,command_id text,session_id text,state text,error_code text,updated_at bigint,message_id text,fingerprint text); CREATE TABLE zuse_rust_mailbox_commands(workspace_id text,command_id text,lane text); CREATE TABLE zuse_rust_task_command_queue(workspace_id text,session_id text,claimed_command_id text,origin text); INSERT INTO zuse_rust_task_command_execution VALUES('ws-alice','fast-turn','worker','completed',NULL,1),('ws-alice','fast-answer','worker','completed',NULL,1),('ws-alice','turn-1','worker','running',NULL,1),('ws-alice','answer-1','worker','running',NULL,1); INSERT INTO zuse_rust_mailbox_commands VALUES('ws-alice','fast-turn','task-execution:worker'),('ws-alice','fast-answer','task-control:worker'),('ws-alice','turn-1','task-execution:worker'),('ws-alice','answer-1','task-control:worker')")
        .execute(&f.control.pool).await.unwrap();
    f.control
        .link_intern_thread(
            "ws-bob",
            "ws-alice",
            &link("zapper-release-0"),
            "delegate-1",
            t,
        )
        .await
        .unwrap();
    // The one resolver: the thread's computer and its coordinator. Only
    // the Intern's own computer may wake this thread.
    let resolved = f
        .control
        .intern_thread_of("ws-bob", "ws-alice")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resolved.coordinator_chat, "zapper-release-0");
    assert_eq!(resolved.worker_chat, "zapper-worker-1");
    assert_eq!(resolved.initial_delivery, "delegate-1");
    assert!(
        f.control
            .intern_thread_of("ws-alice", "ws-bob")
            .await
            .unwrap()
            .is_none()
    );
    // Running turns report nothing; a turn that waits for input and then
    // ends reports both; a repeat reports once.
    reach("turn-1", "running").await;
    reach("turn-1", "waiting-input").await;
    reach("turn-1", "completed").await;
    reach("turn-1", "completed").await;
    // The owner answering the thread's question finishes no turn.
    reach("answer-1", "completed").await;
    reach("answer-1", "outcome-unknown").await;
    let reports: Vec<String> = sqlx::query_scalar(
        "SELECT command_id FROM zuse_rust_zapper_thread_reports ORDER BY command_id",
    )
    .fetch_all(&f.control.pool)
    .await
    .unwrap();
    assert_eq!(
        reports,
        [
            "fast-turn:completed",
            "turn-1:completed",
            "turn-1:waiting-input"
        ]
    );
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn intern_drive_containers_are_member_private_and_removed_members_lose_runtime_access() {
    use crate::auth::{Identity, Membership, MembershipRole, Principal};
    use crate::runtime::intern_files::Request;
    use std::sync::atomic::{AtomicBool, Ordering};
    struct Members(AtomicBool);
    #[async_trait::async_trait]
    impl Identity for Members {
        async fn verify(&self, _: &str) -> Result<Principal, ApiError> {
            unreachable!()
        }
        async fn membership(
            &self,
            actor: &str,
            organization: &str,
        ) -> Result<Membership, ApiError> {
            if self.0.load(Ordering::SeqCst) {
                return Err(ApiError::forbidden("organization_access_denied"));
            }
            Ok(Membership {
                id: format!("member-{actor}"),
                user_id: actor.into(),
                organization_id: organization.into(),
                status: "active".into(),
                role: MembershipRole {
                    slug: "member".into(),
                },
            })
        }
    }
    let f = Fixture::build(Some(Arc::new(MemoryObjects::default()))).await;
    for migration in [
        include_str!("../../../migrations/0091_drive.sql"),
        include_str!("../../../migrations/0093_zapper_drive.sql"),
        include_str!("../../../migrations/0098_drive_cleanup_and_thread_delivery.sql"),
        include_str!("../../../migrations/0099_personal_drive_deletion_fence.sql"),
    ] {
        sqlx::raw_sql(migration)
            .execute(&f.control.pool)
            .await
            .unwrap();
    }
    sqlx::raw_sql("CREATE TABLE api_github_enrollments(organization_id text,account_id text,installation_id bigint,data jsonb); CREATE TABLE api_github_join_policies(organization_id text,installation_id bigint,data jsonb)").execute(&f.control.pool).await.unwrap();
    let members = Arc::new(Members(AtomicBool::new(false)));
    f.control
        .configure_scope_authority(members.clone(), None, true)
        .unwrap();
    let t = now();
    for actor in ["alice", "bob"] {
        let extra = json!({"rustActorId":actor,"sharingPolicy":{"audience":"private","permission":"view","creatorSubject":actor,"creatorMembershipId":format!("member-{actor}"),"grants":[]}});
        sqlx::query("UPDATE api_cloud_workspaces SET account_id='organization:team',request_config=request_config || $1 WHERE workspace_id='ws-bob'").bind(extra).execute(&f.control.pool).await.unwrap();
        f.control
            .runtime_intern_files(
                "ws-bob",
                "fixture-credential",
                actor,
                Request::Write {
                    expected_item_id: None,
                    command_id: format!("write-{actor}"),
                    path: "NOTES.md".into(),
                    content: actor.into(),
                    expected_version: 0,
                },
                t,
            )
            .await
            .unwrap();
    }
    // Both members initialize independently without sharing their private roots.
    let roots: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM zuse_drive_items WHERE owner_id='organization:team' AND parent_id IS NULL").fetch_one(&f.control.pool).await.unwrap();
    assert_eq!(roots, 2);
    // Old organization rows identify their creator through the sharing policy.
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=request_config-'rustActorId' WHERE workspace_id='ws-bob'").execute(&f.control.pool).await.unwrap();
    f.control
        .runtime_intern_files("ws-bob", "fixture-credential", "bob", Request::List, t)
        .await
        .unwrap();
    members.0.store(true, Ordering::SeqCst);
    f.control
        .invalidate_organization_access("team", "bob")
        .await;
    for state in ["paused", "ready"] {
        sqlx::query("UPDATE api_cloud_workspaces SET state=$1 WHERE workspace_id='ws-bob'")
            .bind(state)
            .execute(&f.control.pool)
            .await
            .unwrap();
        assert!(
            f.control
                .runtime_intern_files("ws-bob", "fixture-credential", "bob", Request::List, t)
                .await
                .is_err()
        );
    }
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn intern_snapshot_reuses_the_three_available_connections_and_returns_version_refs() {
    use crate::runtime::intern_files::Request;
    let f = Fixture::build(Some(Arc::new(MemoryObjects::default()))).await;
    for migration in [
        include_str!("../../../migrations/0091_drive.sql"),
        include_str!("../../../migrations/0093_zapper_drive.sql"),
        include_str!("../../../migrations/0098_drive_cleanup_and_thread_delivery.sql"),
        include_str!("../../../migrations/0099_personal_drive_deletion_fence.sql"),
    ] {
        sqlx::raw_sql(migration)
            .execute(&f.control.pool)
            .await
            .unwrap();
    }
    let text = "\u{1}".repeat(768 * 1024);
    for (command, path) in [("notes", "NOTES.md"), ("rules", "AGENTS.md")] {
        f.control
            .runtime_intern_files(
                "ws-bob",
                "fixture-credential",
                "release",
                Request::Write {
                    command_id: command.into(),
                    path: path.into(),
                    content: text.clone(),
                    expected_version: 0,
                    expected_item_id: None,
                },
                now(),
            )
            .await
            .unwrap();
    }
    // Fixture capacity is eight; reserve five to match Serve's three-connection pool.
    let mut held = Vec::new();
    for _ in 0..5 {
        held.push(f.control.pool.acquire().await.unwrap());
    }
    let read = || {
        f.control.runtime_intern_files(
            "ws-bob",
            "fixture-credential",
            "release",
            Request::Snapshot,
            now(),
        )
    };
    let (a, b, c) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(read(), read(), read())
    })
    .await
    .expect(
        "snapshot must not acquire a second connection while its transaction owns the tree lock",
    );
    for result in [a, b, c] {
        let response = result.unwrap();
        assert!(serde_json::to_vec(&response).unwrap().len() < 4096);
        let files = response["files"].as_array().unwrap();
        assert_eq!(files.len(), 2);
        assert!(files.iter().all(|file| file["itemId"].is_string()
            && file["version"] == 1
            && file.get("content").is_none()));
    }
    drop(held);
    f.close().await;
}
