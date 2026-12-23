//! Server-held attachments leave object storage once the computer has them,
//! and expire when never delivered. Real PG under the restricted role.
use super::*;
use base64::Engine as _;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use zuse_protocol::cloud_task_commands as w;

#[derive(Default)]
pub(super) struct Memory(Mutex<BTreeMap<String, Vec<u8>>>);
impl Memory {
    pub(super) fn keys(&self, asset: &str) -> usize {
        self.0
            .lock()
            .unwrap()
            .keys()
            .filter(|k| k.contains(asset))
            .count()
    }
}
#[async_trait::async_trait]
impl crate::objects::Objects for Memory {
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, crate::error::ApiError> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }
    async fn put(&self, key: &str, bytes: &[u8]) -> Result<(), crate::error::ApiError> {
        let mut state = self.0.lock().unwrap();
        if state.get(key).is_some_and(|prior| prior != bytes) {
            return Err(crate::error::ApiError::conflict("fixture_immutable"));
        }
        state.insert(key.into(), bytes.to_vec());
        Ok(())
    }
    fn supports_purge(&self) -> bool {
        true
    }
    async fn purge_prefix(&self, prefix: &str) -> Result<bool, crate::error::ApiError> {
        self.0
            .lock()
            .unwrap()
            .retain(|key, _| !key.starts_with(prefix));
        Ok(true)
    }
    async fn delete_object(&self, key: &str) -> Result<(), crate::error::ApiError> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
    fn presign(
        &self,
        request: crate::objects::Presign,
        key: &str,
        _now_ms: i64,
    ) -> Result<String, crate::error::ApiError> {
        Ok(match request {
            crate::objects::Presign::Get => format!("https://objects.test/{key}?get"),
            crate::objects::Presign::Put { length } => {
                format!("https://objects.test/{key}?put={length}")
            }
        })
    }
}
impl Memory {
    /// What an app does with a signed PUT link: store the sealed part.
    pub(super) fn put_link(&self, url: &str, bytes: &[u8]) {
        let (key, query) = url
            .strip_prefix("https://objects.test/")
            .unwrap()
            .split_once('?')
            .unwrap();
        assert_eq!(query, format!("put={}", bytes.len()), "signed length");
        self.0.lock().unwrap().insert(key.into(), bytes.to_vec());
    }
    /// What a computer does with a signed GET link.
    pub(super) fn get_link(&self, url: &str) -> Vec<u8> {
        let key = url
            .strip_prefix("https://objects.test/")
            .unwrap()
            .strip_suffix("?get")
            .unwrap();
        self.0.lock().unwrap().get(key).cloned().unwrap()
    }
}

pub(super) const WS: &str = "release-task";
pub(super) const SESSION: &str = "session-release-task";
pub(super) const DISK: &str = "disk:release-task";

pub(super) fn access() -> crate::access::Access {
    crate::access::Access {
        actor: crate::auth::Principal {
            account_id: "user-test".into(),
        },
        scope: crate::access::Scope::Personal,
        owner_id: "user-test".into(),
        membership: None,
    }
}

pub(super) async fn upload(control: &RuntimeControl, name: &str, now: i64) -> Value {
    let bytes = format!("private bytes of {name}").into_bytes();
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    control
        .workspace_asset_chunk(
            WS,
            &access(),
            zuse_protocol::cloud_assets::Chunk {
                idempotency_key: format!("workspace:{WS}"),
                upload_id: name.into(),
                seq: 0,
                bytes: b64.encode(&bytes),
            },
            now,
        )
        .await
        .unwrap();
    let committed = control
        .workspace_asset_commit(
            WS,
            &access(),
            zuse_protocol::cloud_assets::Commit {
                idempotency_key: format!("workspace:{WS}"),
                upload_id: name.into(),
                mime_type: "text/plain".into(),
                original_name: format!("{name}.txt"),
                size_bytes: bytes.len(),
                sha256: b64.encode(sha2::Sha256::digest(&bytes)),
            },
            now,
        )
        .await
        .unwrap();
    committed["asset"].clone()
}

pub(super) fn run(cid: &str, assets: &[&Value]) -> w::Request {
    serde_json::from_value(json!({"commandId":cid,"sessionId":SESSION,"action":{"type":"submit","messageId":format!("m:{cid}"),"attachments":assets,"payload":{"kind":"run","messageId":format!("m:{cid}"),"request":{"prompt":"read the file","harness":"codex","model":"fixture","cwd":".","sandbox":"workspace-write"}}}})).unwrap()
}

/// Lease the next command, acknowledge delivery, and report these states.
pub(super) async fn execute(
    control: &RuntimeControl,
    expected: &str,
    states: &[w::ExecutionState],
    now: i64,
) {
    let request = zuse_protocol::cloud_commands::LeaseRequest {
        complete_swap_token: None,
        control_only: false,
        max_items: None,
        storage_incarnation_id: DISK.into(),
        wait_ms: Some(0),
        after_revision: None,
        settings_after: None,
    };
    let lease = control
        .command_lease(WS, "runtime-fixture", &request, now)
        .await
        .unwrap();
    assert_eq!(lease.leases.len(), 1, "expected {expected} to be leased");
    let lease = &lease.leases[0];
    assert_eq!(lease.command.command_id, expected);
    control
        .command_ack(
            WS,
            "runtime-fixture",
            &zuse_protocol::cloud_commands::RuntimeAcknowledgment {
                command_id: lease.command.command_id.clone(),
                lease_token: lease.lease_token.clone(),
                fingerprint: lease.command.fingerprint.clone(),
                state: zuse_protocol::cloud_commands::AcknowledgmentState::Applied,
                category: None,
                result_iv: None,
                result_ciphertext: None,
            },
            now,
        )
        .await
        .unwrap();
    for (index, state) in states.iter().enumerate() {
        report(
            control,
            expected,
            &lease.command.fingerprint,
            index as i64 + 1,
            *state,
            now,
        )
        .await;
    }
}

async fn report(
    control: &RuntimeControl,
    command: &str,
    fingerprint: &str,
    revision: i64,
    state: w::ExecutionState,
    now: i64,
) {
    control
        .task_command_progress(
            WS,
            "runtime-fixture",
            &w::Progress {
                command_id: command.into(),
                fingerprint: fingerprint.into(),
                storage_incarnation_id: DISK.into(),
                revision,
                state,
                turn_id: None,
                error_code: None,
                acted: None,
            },
            now,
        )
        .await
        .unwrap();
}

async fn state(pool: &PgPool, asset: &Value) -> (String, Option<String>) {
    sqlx::query_as("SELECT state,release_reason FROM zuse_rust_launch_assets WHERE workspace_id=$1 AND asset_id=$2").bind(WS).bind(asset["assetId"].as_str().unwrap()).fetch_one(pool).await.unwrap()
}

pub(super) struct Fixture {
    pub(super) control: Arc<RuntimeControl>,
    pub(super) application: PgPool,
    pub(super) pool: PgPool,
    admin: PgPool,
    schema: String,
    pub(super) objects: Arc<Memory>,
    pub(super) now: i64,
    pending: Vec<zuse_protocol::cloud_assets::Asset>,
    _staging: tokio::sync::MutexGuard<'static, ()>,
}
impl Fixture {
    pub(super) async fn close(self) {
        let Fixture {
            application,
            pool,
            admin,
            schema,
            ..
        } = self;

        application.close().await;
        pool.close().await;
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
        sqlx::query("DROP OWNED BY zuse_cloud_staging")
            .execute(&admin)
            .await
            .unwrap();
        sqlx::query("DROP ROLE zuse_cloud_staging")
            .execute(&admin)
            .await
            .unwrap();
    }
}

/// One online server-admitted computer whose launch command holds `pending`
/// first-message files (declared, not yet uploaded), under the restricted role.
pub(super) async fn fixture(pending: &[&str]) -> Fixture {
    fixture_as(pending, &access(), json!({}), "").await
}

/// [`fixture`] owned by `access`, with `config` added to its settings.
/// `setup` runs as the schema owner before the computer exists.
pub(super) async fn fixture_as(
    pending: &[&str],
    access: &crate::access::Access,
    extra: Value,
    setup: &str,
) -> Fixture {
    let owner = access.owner_id.as_str();
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").expect("isolated PostgreSQL required");
    let parsed = reqwest::Url::parse(&url).unwrap();
    assert!(matches!(
        parsed.host_str(),
        Some("127.0.0.1" | "localhost" | "::1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    let schema = "zuse_staging".to_owned();
    let _staging = crate::STAGING_SCHEMA_LOCK.lock().await;
    crate::reset_staging_test_schema(&admin).await;
    let scope = schema.clone();
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(5)
        .after_connect(move |connection, _| {
            let scope = scope.clone();
            Box::pin(async move {
                sqlx::query(&format!("SET search_path={scope}"))
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect(&url)
        .await
        .unwrap();
    for migration in [
        include_str!("../../../../migrations/0000_application.sql"),
        include_str!("../../../../migrations/0001_control_plane.sql"),
        include_str!("../../../../migrations/0002_gateway_leases.sql"),
        include_str!("../../../../migrations/0003_command_mailbox.sql"),
        include_str!("../../../../migrations/0004_allocations.sql"),
        include_str!("../../../../migrations/0005_lifecycle.sql"),
        include_str!("../../../../migrations/0006_recovery.sql"),
        include_str!("../../../../migrations/0007_images.sql"),
        include_str!("../../../../migrations/0007_restore.sql"),
        include_str!("../../../../migrations/0008_delete.sql"),
        include_str!("../../../../migrations/0008_launch_assets.sql"),
        include_str!("../../../../migrations/0009_computers.sql"),
        include_str!("../../../../migrations/0089_member_agent_connections.sql"),
        include_str!("../../../../migrations/0010_managed_bases.sql"),
        include_str!("../../../../migrations/0011_transcript_heads.sql"),
        include_str!("../../../../migrations/0012_provider_receipts.sql"),
        include_str!("../../../../migrations/0013_recovery_receipts.sql"),
        include_str!("../../../../migrations/0014_restore_receipts.sql"),
        include_str!("../../../../migrations/0015_github.sql"),
        include_str!("../../../../migrations/0016_task_history.sql"),
        include_str!("../../../../migrations/0017_account_events.sql"),
        include_str!("../../../../migrations/0019_workload_secrets.sql"),
        include_str!("../../../../migrations/0020_staging_managed_base_candidates.sql"),
        include_str!("../../../../migrations/0023_managed_base_admission_lock.sql"),
        include_str!("../../../../migrations/0025_admission_read_batch.sql"),
        include_str!("../../../../migrations/0026_task_command_admission.sql"),
        crate::runtime::messages::MIGRATION,
        include_str!("../../../../migrations/0034_runtime_releases.sql"),
        crate::runtime::assets::RELEASE_MIGRATION,
        include_str!("../../../../migrations/0063_direct_attachment_uploads.sql"),
        // Re-running is harmless (the bootstrap applies every file each time).
        crate::runtime::assets::RELEASE_MIGRATION,
    ] {
        sqlx::raw_sql(migration).execute(&pool).await.unwrap();
    }
    let database: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(&admin)
        .await
        .unwrap();
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../infra/cloud/single-host/provision.py");
    let output=std::process::Command::new("python3").args(["-c","import importlib.util,sys;s=importlib.util.spec_from_file_location('provision',sys.argv[1]);m=importlib.util.module_from_spec(s);s.loader.exec_module(m);print(m.role_sql('staging',sys.argv[2],'synthetic-locked-role-password',True))"]).arg(script).arg(&database).output().unwrap();
    assert!(output.status.success());
    sqlx::raw_sql(std::str::from_utf8(&output.stdout).unwrap())
        .execute(&admin)
        .await
        .unwrap();
    let mut restricted_url = reqwest::Url::parse(&url).unwrap();
    restricted_url.set_username("zuse_cloud_staging").unwrap();
    restricted_url
        .set_password(Some("synthetic-locked-role-password"))
        .unwrap();
    let application = PgPool::connect(restricted_url.as_str()).await.unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    if !setup.is_empty() {
        sqlx::raw_sql(setup).execute(&pool).await.unwrap();
    }
    sqlx::query("INSERT INTO api_cloud_projects(project_id,account_id,repository_identity,repository_url,display_name,default_branch,visibility,git_connection_kind,configuration_digest,state,idempotency_key,created_at,updated_at) VALUES('project',$2,'github.com/example/repo','https://github.com/example/repo.git','repo','main','public','github-app','fixture','connected','project-key',$1,$1)").bind(now).bind(owner).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO api_cloud_project_builds(build_id,project_id,account_id,provider,template_version,configuration_digest,state,snapshot_id,settings,idempotency_key,next_action_at,created_at,updated_at) VALUES('legacy-image','project',$2,'boxd','fixture','fixture','ready','fixture-snapshot','{}','legacy-key',0,$1,$1)").bind(now).bind(owner).execute(&pool).await.unwrap();
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let master = crate::crypto::MasterKey::parse(&b64.encode([48u8; 32])).unwrap();
    let signing = ed25519_dalek::SigningKey::from_bytes(&[49; 32]);
    let jwk = json!({"kty":"OKP","crv":"Ed25519","d":b64.encode([49u8;32]),"x":b64.encode(signing.verifying_key().as_bytes())});
    let objects = Arc::new(Memory::default());
    let control = Arc::new(
        RuntimeControl::from_pool(
            application.clone(),
            crate::crypto::MasterKey::parse(&b64.encode([48u8; 32])).unwrap(),
            crate::tickets::TicketSigner::from_jwk(&jwk.to_string(), "https://api.example.test")
                .unwrap(),
        )
        .with_transcript_objects(objects.clone()),
    );
    let (_, wrapped) = master.create_transcript_key(owner, WS).unwrap();
    let mut config = json!({"runtimeGeneration":1,"gatewayEpoch":1,"commandDeliveryMode":"server-admitted-v2","rustCommandAdmissionVersion":2,"runtimeRpcProtocol":zuse_protocol::cloud_gateway::RUST_RPC,"rustCommandMailboxEnabled":true,"agent":"codex","agentConnectionId":"connection","agentConnectionOwnerId":owner,"rustRuntimeStorage":{"storageIncarnationId":DISK}});
    let mut extra = extra;
    // What the launch itself says, apart from the computer's settings.
    let launch = extra
        .as_object_mut()
        .and_then(|extra| extra.remove("launchIntent"));
    for (key, value) in extra.as_object().into_iter().flatten() {
        config[key] = value.clone();
    }
    let row = json!({"workspace_id":WS,"account_id":owner,"chat_id":"chat-release","initial_session_id":SESSION,"wrapped_transcript_key":wrapped,"state":"provisioning","desired_state":"ready","request_config":config});
    let intent = json!({"workspaceId":WS,"chatId":"chat-release","sessionId":SESSION,"commandId":format!("launch:{WS}"),"turnId":format!("turn:{WS}"),"runtimeMode":"approval-required","model":"fixture","reasoning":null,"modelOptions":{},"firstMessage":"Initial durable task","title":"Fixture","attachments":[]});
    // First-message files declared before their bytes arrive: held by the
    // launch command until they are committed.
    let pending: Vec<zuse_protocol::cloud_assets::Asset> = pending
        .iter()
        .map(|name| {
            let bytes = format!("private bytes of {name}").into_bytes();
            zuse_protocol::cloud_assets::Asset {
                asset_id: control.asset_id(owner, WS, name).unwrap(),
                mime_type: "text/plain".into(),
                original_name: format!("{name}.txt"),
                size_bytes: bytes.len(),
                sha256: b64.encode(sha2::Sha256::digest(&bytes)),
            }
        })
        .collect();
    let mut intent = intent;
    intent["attachments"] = json!(pending);
    for (key, value) in launch.iter().filter_map(Value::as_object).flatten() {
        intent[key] = value.clone();
    }
    let release = json!({"harnesses":[{"agent":"codex","catalog":{"id":"codex","name":"Codex","defaultModel":"fixture","models":[{"id":"fixture","label":"Fixture"}]}}]});
    let plan = json!({
        "workspaceId":WS,"ownerId":owner,"projectId":"project","buildId":"legacy-image","provider":"boxd","chatId":"chat-release","sessionId":SESSION,"branch":"task/release","baseRef":"main","wrappedTranscriptKey":wrapped,"idempotencyKey":"key:release","requestConfig":config,"bootTokenHash":"fixture-hash","bootExpiresAt":now+60000,"commandId":format!("launch:{WS}"),"turnId":format!("turn:{WS}"),"launchCiphertext":"fixture-ciphertext","launchExpiresAt":now+60000,"admissionCiphertext":master.seal_api(&format!("task-admission:{owner}:{WS}"),&intent.to_string()).unwrap(),"operationId":"allocate:release","snapshotId":"fixture-snapshot","machineName":"machine-release","storageIncarnationId":DISK,"sealedBootToken":"fixture-ciphertext","jobId":"job:release","now":now,
        "initialTaskCommand":control.prepare_initial_task_command(&row, access, &intent, &release).unwrap(),
    });
    // As creation does: the computer, then its declared files, then its first
    // message, whose command holds them.
    let mut tx = application.begin().await.unwrap();
    let created: Value = sqlx::query_scalar(WRITE_V2.as_str())
        .bind(plan)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    control
        .reserve_pending_assets_tx(&mut tx, owner, WS, &pending, now)
        .await
        .unwrap();
    control
        .accept_launch_tx(
            &mut tx,
            &created,
            access,
            &intent,
            // A chat app's worker says so when it starts a computer.
            if intent["origin"] == "chat" {
                crate::runtime::messages::Origin::Chat
            } else {
                crate::runtime::messages::Origin::Launch
            },
            None,
            now,
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let enrollment = json!({"runtimeBootstrapReceipt":{"workspaceId":WS,"generation":1,"gatewayEpoch":1},"runtimeCredentialExpiresAtMs":now+3600000,"runtimeCredentialKeyThumbprint":"key","runtimeSigningKeyThumbprint":"sign","rustStorageEnrollment":{"phase":"committed","generation":1,"sourceSandboxId":"release-machine","storageIncarnationId":DISK,"credentialKeyThumbprint":"key","signingKeyThumbprint":"sign","capabilities":["rust-session-commands-v1",w::CAPABILITY]}});
    sqlx::query("UPDATE api_cloud_workspaces SET state='ready',desired_state='ready',runtime_state='online',provider_sandbox_id='release-machine',runtime_credential_hash=$2,request_config=request_config||$3 WHERE workspace_id=$1").bind(WS).bind(hash("runtime-fixture")).bind(enrollment).execute(&application).await.unwrap();
    Fixture {
        control,
        application,
        pool,
        admin,
        schema,
        objects,
        now,
        pending,
        _staging,
    }
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn delivered_attachments_leave_object_storage_and_undelivered_ones_expire() {
    use w::ExecutionState::{Completed, Failed, Running, Starting};
    let fixture = fixture(&[]).await;
    let (control, application, pool, objects, now) = (
        fixture.control.clone(),
        fixture.application.clone(),
        fixture.pool.clone(),
        fixture.objects.clone(),
        fixture.now,
    );
    execute(
        &control,
        &format!("launch:{WS}"),
        &[Starting, Completed],
        now,
    )
    .await;
    // The runtime's own reports date the first message's acceptance and the
    // agent taking it.
    let timings: Value = sqlx::query_scalar(
        "SELECT request_config->'startupTimings' FROM api_cloud_workspaces WHERE workspace_id=$1",
    )
    .bind(WS)
    .fetch_one(&application)
    .await
    .unwrap();
    assert_eq!(timings["messageAcceptedAt"], now);
    assert_eq!(timings["firstTurnStartedAt"], now);

    // Shared: bound by two commands. The first delivery must not delete it
    // while the second, not yet started, still has to fetch it.
    let shared = upload(&control, "shared", now).await;
    let shared_id = shared["assetId"].as_str().unwrap();
    assert_eq!(objects.keys(shared_id), 2, "one chunk plus its manifest");
    // Chunks from older apps go straight to object storage: none of their
    // bytes are staged in PostgreSQL.
    let staged: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM zuse_rust_task_asset_chunks WHERE ciphertext IS NOT NULL",
    )
    .fetch_one(&application)
    .await
    .unwrap();
    assert_eq!(staged, 0);
    for cid in ["run:a", "run:b"] {
        let request = run(cid, &[&shared]);
        let accepted = control
            .task_command_submit(WS, &access(), request.clone(), now)
            .await
            .unwrap();
        // A retried submit is the same logical command and one binding.
        assert_eq!(
            control
                .task_command_submit(WS, &access(), request, now)
                .await
                .unwrap(),
            accepted
        );
    }
    let holds: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM zuse_rust_launch_asset_holds WHERE asset_id=$1 AND kind='command'",
    )
    .bind(shared_id)
    .fetch_one(&application)
    .await
    .unwrap();
    assert_eq!(holds, 2);
    execute(&control, "run:a", &[Starting, Running], now).await;
    assert_eq!(state(&application, &shared).await.0, "ready");
    assert_eq!(
        objects.keys(shared_id),
        2,
        "deleted while run:b still needs it"
    );
    let fingerprint: String = sqlx::query_scalar("SELECT fingerprint FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND command_id='run:a'").bind(WS).fetch_one(&application).await.unwrap();
    report(&control, "run:a", &fingerprint, 3, Completed, now).await;
    // Still held by run:b, which has not fetched it yet.
    assert!(!control.sweep_asset_releases_once(now).await.unwrap());
    assert_eq!(objects.keys(shared_id), 2);
    execute(&control, "run:b", &[Starting, Running], now).await;
    assert_eq!(objects.keys(shared_id), 2, "run:b may have to run again");
    let fingerprint: String = sqlx::query_scalar("SELECT fingerprint FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND command_id='run:b'").bind(WS).fetch_one(&application).await.unwrap();
    report(&control, "run:b", &fingerprint, 3, Completed, now).await;
    assert_eq!(
        state(&application, &shared).await,
        ("released".into(), Some("delivered".into()))
    );
    assert_eq!(
        objects.keys(shared_id),
        0,
        "delivered attachment left in object storage"
    );
    // Metadata only: no chunk rows or ciphertext remain for it.
    let chunks: i64 =
        sqlx::query_scalar("SELECT count(*) FROM zuse_rust_task_asset_chunks WHERE asset_id=$1")
            .bind(shared_id)
            .fetch_one(&application)
            .await
            .unwrap();
    assert_eq!(chunks, 0);
    // A released file cannot be bound again; the client uploads it anew.
    let error = control
        .task_command_submit(WS, &access(), run("run:again", &[&shared]), now)
        .await
        .unwrap_err();
    assert_eq!(error.code, "launch_asset_released");

    // Refused before fetching: the command fails while starting. The file is
    // kept (it may be sent again) and only expiry removes it.
    let refused = upload(&control, "refused", now).await;
    let refused_id = refused["assetId"].as_str().unwrap();
    control
        .task_command_submit(WS, &access(), run("run:c", &[&refused]), now)
        .await
        .unwrap();
    execute(&control, "run:c", &[Starting, Failed], now).await;
    assert_eq!(state(&application, &refused).await.0, "ready");
    assert_eq!(objects.keys(refused_id), 2);

    // Queued but never sent: a delivered command does not release a file a
    // queued message still references; removing that message does.
    let queued = upload(&control, "queued", now).await;
    let queued_id = queued["assetId"].as_str().unwrap();
    let input: w::Input =
        serde_json::from_value(json!({"text":"later","attachments":[queued]})).unwrap();
    control
        .task_command_submit(
            WS,
            &access(),
            w::Request {
                command_id: "queue-later".into(),
                session_id: SESSION.into(),
                action: w::Action::Queue {
                    queue_id: "q-later".into(),
                    message_id: "m:q-later".into(),
                    input,
                    hold_for_turn_end: true,
                    join_turn: false,
                },
                wake: w::WakePolicy::PreserveSleep,
            },
            now,
        )
        .await
        .unwrap();
    control
        .task_command_submit(WS, &access(), run("run:d", &[&queued]), now)
        .await
        .unwrap();
    execute(&control, "run:d", &[Starting, Running, Completed], now).await;
    assert_eq!(state(&application, &queued).await.0, "ready");
    assert_eq!(objects.keys(queued_id), 2);
    sqlx::query("UPDATE zuse_rust_task_command_queue SET state='deleted' WHERE workspace_id=$1 AND queue_id='q-later'").bind(WS).execute(&application).await.unwrap();
    assert!(control.sweep_asset_releases_once(now).await.unwrap());
    assert_eq!(
        state(&application, &queued).await,
        ("released".into(), Some("delivered".into()))
    );
    assert_eq!(objects.keys(queued_id), 0);

    // Waiting for the computer: a message this runtime can't take yet (full
    // access) is queued with its server-held file, which stays in object
    // storage while it waits and leaves once the updated computer has it.
    let waiting = upload(&control, "waiting", now).await;
    let waiting_id = waiting["assetId"].as_str().unwrap();
    let request: w::Request = serde_json::from_value(json!({"commandId":"run:wait","sessionId":SESSION,"action":{"type":"submit","messageId":"m:run:wait","attachments":[waiting],"payload":{"kind":"run","messageId":"m:run:wait","request":{"prompt":"read the file","harness":"codex","model":"fixture","cwd":".","sandbox":"danger-full-access","autoApprove":true}}}})).unwrap();
    let accepted = control
        .task_command_submit_with(
            WS,
            &access(),
            request,
            crate::runtime::messages::Origin::App,
            now,
        )
        .await
        .unwrap();
    assert_eq!(
        accepted["waitingFor"],
        zuse_protocol::cloud_runtime_updates::RUNTIME_UPDATE_UNAVAILABLE
    );
    let held: Vec<(String, String)> =
        sqlx::query_as("SELECT kind,holder FROM zuse_rust_launch_asset_holds WHERE asset_id=$1")
            .bind(waiting_id)
            .fetch_all(&application)
            .await
            .unwrap();
    assert_eq!(held, [("queue".to_owned(), "m:run:wait".to_owned())]);
    assert!(control.work_task_drain_for(WS, now).await.unwrap());
    assert!(!control.sweep_asset_releases_once(now).await.unwrap());
    assert_eq!(objects.keys(waiting_id), 2, "kept while it waits");
    // Update computer finished on a runtime that takes per-message access.
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{runtimeBootstrapReceipt,capabilities}',$2) WHERE workspace_id=$1").bind(WS).bind(json!([w::MESSAGE_ACCESS_MODE_CAPABILITY])).execute(&pool).await.unwrap();
    let mut tx = application.begin().await.unwrap();
    let (row, _, _) = locked_workspace_with(&mut tx, WS, WorkspaceLock::Command)
        .await
        .unwrap();
    RuntimeControl::resume_waiting_queues_tx(&mut tx, &row, now)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(control.work_task_drain_for(WS, now).await.unwrap());
    let claimed: String = sqlx::query_scalar("SELECT claimed_command_id FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND queue_id='m:run:wait'").bind(WS).fetch_one(&application).await.unwrap();
    execute(&control, &claimed, &[Starting, Running], now).await;
    assert_eq!(objects.keys(waiting_id), 2, "it may have to run again");
    let fingerprint: String = sqlx::query_scalar("SELECT fingerprint FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND command_id=$2").bind(WS).bind(&claimed).fetch_one(&application).await.unwrap();
    report(&control, &claimed, &fingerprint, 3, Completed, now).await;
    assert_eq!(
        state(&application, &waiting).await,
        ("released".into(), Some("delivered".into()))
    );
    assert_eq!(
        objects.keys(waiting_id),
        0,
        "left object storage once delivered"
    );

    // Abandoned chunk ciphertext does not linger in PostgreSQL.
    sqlx::query("INSERT INTO zuse_rust_launch_assets(workspace_id,asset_id,state,created_at,updated_at) VALUES($1,'asset_abandoned_upload_fixture','uploading',$2,$2)").bind(WS).bind(now).execute(&application).await.unwrap();
    sqlx::query("INSERT INTO zuse_rust_task_asset_chunks(workspace_id,asset_id,chunk_sequence,size_bytes,sha256,ciphertext,ready,updated_at) VALUES($1,'asset_abandoned_upload_fixture',0,1,'x','sealed',false,$2)").bind(WS).bind(now).execute(&application).await.unwrap();
    control
        .sweep_asset_releases_once(now + crate::runtime::assets::STALE_CHUNK_CIPHERTEXT_MS - 1)
        .await
        .unwrap();
    let lingering = || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM zuse_rust_task_asset_chunks WHERE ciphertext IS NOT NULL",
        )
        .fetch_one(&application)
        .await
        .unwrap()
    };
    assert_eq!(
        lingering().await,
        1,
        "an upload in progress keeps its chunk"
    );
    control
        .sweep_asset_releases_once(now + crate::runtime::assets::STALE_CHUNK_CIPHERTEXT_MS)
        .await
        .unwrap();
    assert_eq!(lingering().await, 0);

    // Never delivered: expires after the TTL, not a moment before.
    let ttl = crate::runtime::assets::UNDELIVERED_ASSET_TTL_MS;
    control
        .sweep_asset_releases_once(now + ttl - 1)
        .await
        .unwrap();
    assert_eq!(state(&application, &refused).await.0, "ready");
    assert!(control.sweep_asset_releases_once(now + ttl).await.unwrap());
    assert_eq!(
        state(&application, &refused).await,
        ("released".into(), Some("expired".into()))
    );
    assert_eq!(objects.keys(refused_id), 0);
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT state FROM zuse_rust_launch_assets WHERE asset_id='asset_abandoned_upload_fixture'").fetch_one(&application).await.unwrap(),
        "released"
    );

    // Workspace deletion still removes every row, holds included.
    let mut purge = application.begin().await.unwrap();
    super::super::super::deletion::purge_metadata(&mut purge, WS)
        .await
        .unwrap();
    purge.commit().await.unwrap();
    let remaining: i64 = sqlx::query_scalar("SELECT (SELECT count(*) FROM zuse_rust_launch_asset_holds)+(SELECT count(*) FROM zuse_rust_launch_assets)").fetch_one(&application).await.unwrap();
    assert_eq!(remaining, 0);

    fixture.close().await;
}

async fn leased(control: &RuntimeControl, now: i64) -> Vec<String> {
    let request = zuse_protocol::cloud_commands::LeaseRequest {
        complete_swap_token: None,
        control_only: false,
        max_items: None,
        storage_incarnation_id: DISK.into(),
        wait_ms: Some(0),
        after_revision: None,
        settings_after: None,
    };
    control
        .command_lease(WS, "runtime-fixture", &request, now)
        .await
        .unwrap()
        .leases
        .into_iter()
        .map(|lease| lease.command.command_id)
        .collect()
}

/// A new chat's computer starts before its first-message file has uploaded:
/// the first turn waits on the server and goes out once the file lands.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_first_turn_waits_for_files_still_uploading() {
    let fixture = fixture(&["shot", "notes"]).await;
    let (control, now) = (fixture.control.clone(), fixture.now);
    let launch = format!("launch:{WS}");
    assert!(
        leased(&control, now).await.is_empty(),
        "files still uploading"
    );
    let wait = zuse_protocol::cloud_assets::PENDING_ASSET_WAIT_MS;
    assert!(leased(&control, now + wait - 1).await.is_empty());
    // The commit records exactly what the first turn declared.
    let first = upload(&control, "shot", now + 1).await;
    assert_eq!(first, json!(fixture.pending[0]));
    assert!(
        leased(&control, now + 2).await.is_empty(),
        "still waiting for the last file"
    );
    let last = upload(&control, "notes", now + 3).await;
    assert_eq!(last, json!(fixture.pending[1]));
    assert_eq!(leased(&control, now + 4).await, vec![launch]);
    fixture.close().await;
}

/// Upload `bytes` the way an app does when the server hands out links: start,
/// seal each part under the file's key, PUT it to object storage, commit.
/// `skip` leaves that part out.
async fn upload_direct(
    control: &RuntimeControl,
    objects: &Memory,
    name: &str,
    bytes: &[u8],
    skip: Option<usize>,
    now: i64,
) -> Result<Value, crate::error::ApiError> {
    use zuse_protocol::cloud_assets as wire;
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let start = control
        .workspace_asset_direct_start(
            WS,
            &access(),
            wire::DirectStart {
                idempotency_key: format!("workspace:{WS}"),
                upload_id: name.into(),
                size_bytes: bytes.len(),
            },
            now,
        )
        .await?;
    assert_eq!(start.parts.len(), wire::part_count(bytes.len()));
    let key = wire::cipher::key(&start.key).unwrap();
    for (link, plain) in start.parts.iter().zip(bytes.chunks(wire::PART_BYTES)) {
        if Some(link.seq) != skip {
            let sealed = wire::cipher::seal(&key, &start.asset_id, link.seq, bytes.len(), plain);
            objects.put_link(&link.url, &sealed);
        }
    }
    control
        .workspace_asset_direct_commit(
            WS,
            &access(),
            wire::Commit {
                idempotency_key: format!("workspace:{WS}"),
                upload_id: name.into(),
                mime_type: "text/plain".into(),
                original_name: format!("{name}.txt"),
                size_bytes: bytes.len(),
                sha256: b64.encode(sha2::Sha256::digest(bytes)),
            },
            now,
        )
        .await
}

/// What a computer does: ask for links, fetch and open every part.
async fn fetch_direct(
    control: &RuntimeControl,
    objects: &Memory,
    asset: &str,
    now: i64,
) -> Vec<u8> {
    use zuse_protocol::cloud_assets as wire;
    let download = control
        .runtime_asset_with(WS, "runtime-fixture", asset, now, true)
        .await
        .unwrap();
    assert!(download.bytes.is_empty(), "no bytes through the server");
    let links = download.links.unwrap();
    let key = wire::cipher::key(&links.key).unwrap();
    let mut bytes = Vec::new();
    for link in &links.parts {
        let sealed = objects.get_link(&link.url);
        bytes.extend(
            wire::cipher::open(&key, asset, link.seq, download.asset.size_bytes, &sealed).unwrap(),
        );
    }
    bytes
}

/// Direct uploads: the app puts sealed parts straight into object storage,
/// the computer fetches them straight from there, and neither the bytes nor
/// anything readable of them ever reaches PostgreSQL.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn direct_uploads_never_pass_file_bytes_through_the_server() {
    use w::ExecutionState::{Completed, Running, Starting};
    let fixture = fixture(&["shot"]).await;
    let (control, application, objects, now) = (
        fixture.control.clone(),
        fixture.application.clone(),
        fixture.objects.clone(),
        fixture.now,
    );
    let launch = format!("launch:{WS}");
    let shot = b"private bytes of shot".to_vec();

    // A part that never arrived: the commit refuses, the first turn waits.
    let error = upload_direct(&control, &objects, "shot", &shot, Some(0), now)
        .await
        .unwrap_err();
    assert_eq!(error.code, "launch_asset_incomplete");
    assert!(leased(&control, now + 1).await.is_empty());
    // Sent again under the same id: same key, and the commit records exactly
    // what the first turn declared.
    let committed = upload_direct(&control, &objects, "shot", &shot, None, now + 2)
        .await
        .unwrap();
    assert_eq!(committed["asset"], json!(fixture.pending[0]));
    // A retried commit is the same file.
    assert_eq!(
        upload_direct(&control, &objects, "shot", &shot, None, now + 3)
            .await
            .unwrap(),
        committed
    );
    let shot_id = fixture.pending[0].asset_id.clone();

    // A computer on an older runtime can't take it inline: this server
    // never relays the bytes.
    let error = control
        .runtime_asset_with(WS, "runtime-fixture", &shot_id, now, false)
        .await
        .err()
        .unwrap();
    assert_eq!(error.code, "cloud_runtime_update_required");
    assert_eq!(fetch_direct(&control, &objects, &shot_id, now).await, shot);

    // A multi-part file of an existing chat.
    let big: Vec<u8> = (0..zuse_protocol::cloud_assets::PART_BYTES * 2 + 77)
        .map(|i| (i * 31 % 251) as u8)
        .collect();
    let stored = upload_direct(&control, &objects, "big", &big, None, now)
        .await
        .unwrap();
    let big_id = stored["asset"]["assetId"].as_str().unwrap().to_owned();
    assert_eq!(objects.keys(&big_id), 3, "three sealed parts, nothing else");
    assert_eq!(fetch_direct(&control, &objects, &big_id, now).await, big);
    // An app reading it back gets links too.
    let read = control
        .workspace_asset_read(WS, &access(), &big_id, 0)
        .await
        .unwrap();
    assert!(
        read["links"]["parts"]
            .as_array()
            .is_some_and(|p| p.len() == 3)
    );
    assert!(read.get("data").is_none());
    // A part stored at the wrong size never commits.
    let start = control
        .workspace_asset_direct_start(
            WS,
            &access(),
            zuse_protocol::cloud_assets::DirectStart {
                idempotency_key: format!("workspace:{WS}"),
                upload_id: "short".into(),
                size_bytes: 40,
            },
            now,
        )
        .await
        .unwrap();
    objects.0.lock().unwrap().insert(
        format!("workspaces/{WS}/api-assets/{}/0.part", start.asset_id),
        vec![0; 10],
    );
    let error = control
        .workspace_asset_direct_commit(
            WS,
            &access(),
            zuse_protocol::cloud_assets::Commit {
                idempotency_key: format!("workspace:{WS}"),
                upload_id: "short".into(),
                mime_type: "text/plain".into(),
                original_name: "short.txt".into(),
                size_bytes: 40,
                sha256: base64::engine::general_purpose::URL_SAFE_NO_PAD
                    .encode(sha2::Sha256::digest([0u8; 40])),
            },
            now,
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, "launch_asset_incomplete");

    // Nothing of the files is in PostgreSQL: no chunk rows, and every stored
    // value is sealed.
    let chunks: i64 = sqlx::query_scalar("SELECT count(*) FROM zuse_rust_task_asset_chunks")
        .fetch_one(&application)
        .await
        .unwrap();
    assert_eq!(chunks, 0);
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT to_jsonb(a)::text FROM zuse_rust_launch_assets a WHERE workspace_id=$1",
    )
    .bind(WS)
    .fetch_all(&application)
    .await
    .unwrap();
    assert!(!rows.is_empty());
    for row in rows {
        assert!(
            !row.contains("private bytes"),
            "readable bytes in PostgreSQL"
        );
        assert!(!row.contains("shot.txt"), "readable metadata in PostgreSQL");
    }

    // Done with: its parts leave object storage.
    execute(&control, &launch, &[Starting, Running, Completed], now + 4).await;
    assert_eq!(
        state(&application, &committed["asset"]).await,
        ("released".into(), Some("delivered".into()))
    );
    assert_eq!(objects.keys(&shot_id), 0);
    fixture.close().await;
}

/// A file uploaded as soon as it was attached and then removed from the draft
/// before Send leaves object storage at once; a file a message holds never
/// does, and a discarded id can't be resumed.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_removed_attachment_leaves_object_storage_but_a_held_one_stays() {
    use zuse_protocol::cloud_assets as wire;
    let fixture = fixture(&["held"]).await;
    let (control, application, objects, now) = (
        fixture.control.clone(),
        fixture.application.clone(),
        fixture.objects.clone(),
        fixture.now,
    );
    let owner = access();
    let discard = |upload: &str| {
        control.workspace_asset_direct_discard(
            WS,
            &owner,
            wire::DirectDiscard {
                idempotency_key: format!("workspace:{WS}"),
                upload_id: upload.into(),
            },
            now + 1,
        )
    };
    // Committed, then its chip removed.
    let bytes: Vec<u8> = (0..wire::PART_BYTES + 9).map(|i| i as u8).collect();
    let removed = upload_direct(&control, &objects, "removed", &bytes, None, now)
        .await
        .unwrap();
    let removed_id = removed["asset"]["assetId"].as_str().unwrap().to_owned();
    assert_eq!(objects.keys(&removed_id), 2);
    assert_eq!(discard("removed").await.unwrap()["discarded"], true);
    assert_eq!(
        state(&application, &removed["asset"]).await,
        ("released".into(), Some("expired".into()))
    );
    assert_eq!(objects.keys(&removed_id), 0, "its parts are gone");
    // Dropping it again is a no-op, and the id can't be resumed.
    assert_eq!(discard("removed").await.unwrap()["discarded"], false);
    let error = upload_direct(&control, &objects, "removed", &bytes, None, now + 2)
        .await
        .unwrap_err();
    assert_eq!(error.code, "launch_asset_released");
    // Removed mid-upload (one part landed, never committed).
    let partial = upload_direct(&control, &objects, "partial", &bytes, Some(1), now)
        .await
        .unwrap_err();
    assert_eq!(partial.code, "launch_asset_incomplete");
    assert_eq!(discard("partial").await.unwrap()["discarded"], true);
    let partial_id = control.asset_id("user-test", WS, "partial").unwrap();
    assert_eq!(objects.keys(&partial_id), 0, "the landed part is gone");
    // Never started: nothing to drop.
    assert_eq!(discard("never").await.unwrap()["discarded"], false);
    // The first turn holds this one: it stays until delivered.
    let held = upload_direct(
        &control,
        &objects,
        "held",
        b"private bytes of held",
        None,
        now,
    )
    .await
    .unwrap();
    assert_eq!(discard("held").await.unwrap()["discarded"], false);
    assert_eq!(
        state(&application, &held["asset"]).await,
        ("ready".into(), None)
    );
    assert_eq!(objects.keys(&fixture.pending[0].asset_id), 1);
    fixture.close().await;
}

/// REGRESSION (2026-12-05): a 0.27.16 app's directly uploaded images went to
/// a computer on runtime 0.27.15, which fetches files only inline. It leased
/// the run, couldn't fetch them and left the outcome unknown, shown as
/// "Computer lost this turn" on every Retry. Such a run now waits for a
/// runtime that reads object storage, before anything reaches the mailbox;
/// server-held files of older apps still go to that computer.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn directly_uploaded_files_wait_for_a_runtime_that_reads_them() {
    use w::ExecutionState::{Completed, Starting};
    let fixture = fixture(&[]).await;
    let (control, application, pool, objects, now) = (
        fixture.control.clone(),
        fixture.application.clone(),
        fixture.pool.clone(),
        fixture.objects.clone(),
        fixture.now,
    );
    execute(
        &control,
        &format!("launch:{WS}"),
        &[Starting, Completed],
        now,
    )
    .await;
    let mailbox = || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM zuse_rust_mailbox_commands WHERE workspace_id=$1",
        )
        .bind(WS)
        .fetch_one(&application)
        .await
        .unwrap()
    };
    let actions = |cid: &'static str| {
        let application = application.clone();
        async move {
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM zuse_rust_task_command_actions WHERE workspace_id=$1 AND command_id=$2")
                .bind(WS)
                .bind(cid)
                .fetch_one(&application)
                .await
                .unwrap()
        }
    };

    // A file stored through the server (older apps) still runs here.
    let legacy = upload(&control, "legacy", now).await;
    control
        .task_command_submit(WS, &access(), run("run:legacy", &[&legacy]), now)
        .await
        .unwrap();
    execute(&control, "run:legacy", &[Starting, Completed], now).await;
    let before = mailbox().await;

    // A directly uploaded one waits, holding its file, and says why. This
    // computer can't update in place, so the app offers Update computer.
    let shot = b"private bytes of shot".to_vec();
    let direct = upload_direct(&control, &objects, "shot", &shot, None, now)
        .await
        .unwrap()["asset"]
        .clone();
    let accepted = control
        .task_command_submit_with(
            WS,
            &access(),
            run("run:direct-waiting", &[&direct]),
            crate::runtime::messages::Origin::App,
            now + 2,
        )
        .await
        .unwrap();
    assert_eq!(
        accepted["waitingFor"],
        zuse_protocol::cloud_runtime_updates::RUNTIME_UPDATE_UNAVAILABLE
    );
    assert!(control.work_task_drain_for(WS, now + 2).await.unwrap());
    assert_eq!(mailbox().await, before, "nothing for the computer to lease");
    assert_eq!(actions("run:direct-waiting").await, 1, "one admission");

    // Update computer finished on a runtime that reads object storage: the
    // waiting message goes out.
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{runtimeBootstrapReceipt,capabilities}',$2) WHERE workspace_id=$1").bind(WS).bind(json!([w::ASSET_LINKS_CAPABILITY])).execute(&pool).await.unwrap();
    let mut tx = application.begin().await.unwrap();
    let (row, _, _) = locked_workspace_with(&mut tx, WS, WorkspaceLock::Command)
        .await
        .unwrap();
    RuntimeControl::resume_waiting_queues_tx(&mut tx, &row, now + 3)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(control.work_task_drain_for(WS, now + 3).await.unwrap());
    let claimed: Option<String> = sqlx::query_scalar("SELECT claimed_command_id FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND queue_id='m:run:direct-waiting'").bind(WS).fetch_one(&application).await.unwrap();
    assert!(claimed.is_some(), "sent once the computer can read it");
    assert_eq!(mailbox().await, before + 1);
    fixture.close().await;
}

/// A message of the message routes that names `files`.
fn with_files(id: &str, intent: &str, files: &[&Value]) -> zuse_protocol::messages::Submit {
    serde_json::from_value(json!({"messageId":id,"content":{"text":"Read the file","attachments":files},"intent":intent,
        "settings":{"harness":"codex","model":"fixture","reasoning":null,"modelOptions":{},"sandbox":"workspace-write"}}))
    .unwrap()
}
async fn cancel(f: &Fixture, id: &str, now: i64) -> zuse_protocol::messages::Receipt {
    let cancel = serde_json::from_value(json!({"verb":"cancel"})).unwrap();
    f.control
        .message_act(WS, &access(), SESSION, id, &cancel, now)
        .await
        .unwrap()
}
/// The computer's runtime fetches files straight from object storage.
async fn reads_links(f: &Fixture) {
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{runtimeBootstrapReceipt,capabilities}',COALESCE(request_config#>'{runtimeBootstrapReceipt,capabilities}','[]'::jsonb)||$2) WHERE workspace_id=$1")
        .bind(WS)
        .bind(json!([w::ASSET_LINKS_CAPABILITY]))
        .execute(&f.pool)
        .await
        .unwrap();
}
/// The command a message was sealed as.
async fn sealed_as(f: &Fixture, id: &str) -> String {
    super::message_record::stored(f, id).await["claimed_command_id"]
        .as_str()
        .expect("sealed for its computer")
        .to_owned()
}

/// The contract's file rule (`sender-suite/README.md`, "Files of a cancelled
/// or refused message"): a cancel lets go of no file, the cancelled record
/// keeps what it was sent with, and a new message that names the same file
/// gets it and holds it until it is over. The bytes are in object storage
/// only: nothing of them is in PostgreSQL, and the server relays none.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_cancelled_messages_files_stay_for_the_next_message_that_names_them() {
    use w::ExecutionState::{Completed, Running, Starting};
    use zuse_protocol::messages::MessageState as S;
    let f = super::message_record::idle().await;
    reads_links(&f).await;
    let now = f.now;
    let bytes = b"private bytes of kept".to_vec();
    let file = upload_direct(&f.control, &f.objects, "kept", &bytes, None, now)
        .await
        .unwrap()["asset"]
        .clone();
    let id = file["assetId"].as_str().unwrap();
    let parts = f.objects.keys(id);
    assert!(parts > 0);

    // Cancelled while it waits, and cancelled once sealed for its computer.
    for (round, (message, intent)) in [("waited", "queue"), ("sealed", "run")]
        .into_iter()
        .enumerate()
    {
        let at = now + 10 * (round as i64 + 1);
        let sent = f
            .control
            .message_submit(
                WS,
                &access(),
                SESSION,
                with_files(message, intent, &[&file]),
                at,
            )
            .await
            .unwrap();
        assert_eq!(
            (sent.state, sent.held_reason.as_deref()),
            (S::Accepted, None),
            "{message}"
        );
        assert_eq!(cancel(&f, message, at + 1).await.state, S::Cancelled);
        f.control.sweep_asset_releases_once(at + 2).await.unwrap();
        assert_eq!(state(&f.application, &file).await.0, "ready", "{message}");
        assert_eq!(f.objects.keys(id), parts, "{message}");
        // Any device rebuilds the draft from the record.
        let query = serde_json::from_value(json!({"ids":message})).unwrap();
        let read = f
            .control
            .message_records(WS, &access(), SESSION, &query)
            .await
            .unwrap();
        assert_eq!(read.records.len(), 1, "{message}");
        assert_eq!(read.records[0].state, S::Cancelled, "{message}");
        assert_eq!(read.records[0].input.text, "Read the file");
        assert_eq!(json!(read.records[0].input.attachments), json!([file]));
    }

    // The draft sent again is a new message: the file follows it.
    let next = f
        .control
        .message_submit(
            WS,
            &access(),
            SESSION,
            with_files("next", "run", &[&file]),
            now + 40,
        )
        .await
        .unwrap();
    assert_eq!(
        (next.state, next.held_reason.as_deref()),
        (S::Accepted, None)
    );
    let command = sealed_as(&f, "next").await;
    execute(&f.control, &command, &[Starting, Running], now + 41).await;
    f.control.sweep_asset_releases_once(now + 42).await.unwrap();
    assert_eq!(state(&f.application, &file).await.0, "ready");
    assert_eq!(
        fetch_direct(&f.control, &f.objects, id, now + 42).await,
        bytes
    );
    super::message_record::progress(&f, &command, 3, Completed, None, now + 43)
        .await
        .unwrap();
    assert_eq!(
        state(&f.application, &file).await,
        ("released".into(), Some("delivered".into()))
    );
    assert_eq!(f.objects.keys(id), 0);

    // No table holds anything readable of the file, as text or as bytes.
    let tables: Vec<String> = sqlx::query_scalar("SELECT table_name::text FROM information_schema.tables WHERE table_schema=current_schema() AND table_type='BASE TABLE'")
        .fetch_all(&f.pool)
        .await
        .unwrap();
    assert!(tables.len() > 20, "found only {} tables", tables.len());
    for table in tables {
        let found: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM \"{table}\" t WHERE to_jsonb(t)::text LIKE '%private bytes%' OR to_jsonb(t)::text LIKE '%'||encode('private bytes'::bytea,'hex')||'%'"))
            .fetch_one(&f.pool)
            .await
            .unwrap();
        assert_eq!(found, 0, "{table} holds file bytes");
    }
    f.close().await;
}

/// A file no live message names goes seven days after its upload, and a
/// draft sent with it after that is refused with `file-missing` and stays a
/// draft. One a message still needs is kept past that (I7), until that
/// message is over.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_file_goes_seven_days_after_its_upload_unless_a_message_still_needs_it() {
    use w::ExecutionState::{Completed, Running, Starting};
    use zuse_protocol::messages::{MessageState as S, RefusalReason};
    let f = super::message_record::idle().await;
    reads_links(&f).await;
    let now = f.now;
    let mut files = Vec::new();
    for name in ["unsent", "dropped", "wanted"] {
        let bytes = format!("private bytes of {name}").into_bytes();
        let file = upload_direct(&f.control, &f.objects, name, &bytes, None, now)
            .await
            .unwrap()["asset"]
            .clone();
        files.push(file);
    }
    let (unsent, dropped, wanted) = (&files[0], &files[1], &files[2]);
    let key = |file: &Value| file["assetId"].as_str().unwrap().to_owned();
    // One was sent and cancelled; one is named by a message that waits behind
    // a turn.
    f.control
        .message_submit(
            WS,
            &access(),
            SESSION,
            with_files("draft", "queue", &[dropped]),
            now + 1,
        )
        .await
        .unwrap();
    assert_eq!(cancel(&f, "draft", now + 2).await.state, S::Cancelled);
    let running = f
        .control
        .message_submit(
            WS,
            &access(),
            SESSION,
            with_files("turn", "run", &[]),
            now + 3,
        )
        .await
        .unwrap();
    assert_eq!(
        (running.state, running.held_reason.as_deref()),
        (S::Accepted, None)
    );
    let turn = sealed_as(&f, "turn").await;
    execute(&f.control, &turn, &[Starting, Running], now + 4).await;
    let behind = f
        .control
        .message_submit(
            WS,
            &access(),
            SESSION,
            with_files("behind", "queue", &[wanted]),
            now + 5,
        )
        .await
        .unwrap();
    assert_eq!(behind.state, S::Held);

    // Seven days after the uploads.
    sqlx::query(
        "UPDATE zuse_rust_launch_assets SET created_at=created_at-$2-1 WHERE workspace_id=$1",
    )
    .bind(WS)
    .bind(crate::runtime::assets::UNDELIVERED_ASSET_TTL_MS)
    .execute(&f.pool)
    .await
    .unwrap();
    assert!(f.control.sweep_asset_releases_once(now + 6).await.unwrap());
    for gone in [unsent, dropped] {
        assert_eq!(
            state(&f.application, gone).await,
            ("released".into(), Some("expired".into()))
        );
        assert_eq!(f.objects.keys(&key(gone)), 0);
    }
    assert_eq!(state(&f.application, wanted).await.0, "ready");
    assert!(f.objects.keys(&key(wanted)) > 0);

    // The draft sent again after its file is gone: a refusal, and no record.
    for (message, file) in [("late", unsent), ("again", dropped)] {
        let refused = f
            .control
            .message_submit(
                WS,
                &access(),
                SESSION,
                with_files(message, "run", &[file]),
                now + 7,
            )
            .await
            .unwrap_err();
        let refusal = crate::runtime::messages::refusal::refusal_of(&refused, Some(message))
            .unwrap_or_else(|| panic!("{} is not a refusal", refused.code));
        assert_eq!(
            refusal.reason,
            RefusalReason::FileMissing,
            "{}",
            refused.code
        );
        let query = serde_json::from_value(json!({"ids":message})).unwrap();
        let read = f
            .control
            .message_records(WS, &access(), SESSION, &query)
            .await
            .unwrap();
        assert!(read.records.is_empty(), "{message} stays a draft");
    }

    // The message that waited runs with its file, and lets it go when over.
    super::message_record::progress(&f, &turn, 3, Completed, None, now + 8)
        .await
        .unwrap();
    super::message_record::drain(&f, now + 9).await;
    let command = sealed_as(&f, "behind").await;
    execute(&f.control, &command, &[Starting, Running], now + 10).await;
    assert_eq!(
        fetch_direct(&f.control, &f.objects, &key(wanted), now + 10).await,
        b"private bytes of wanted"
    );
    super::message_record::progress(&f, &command, 3, Completed, None, now + 11)
        .await
        .unwrap();
    assert_eq!(
        state(&f.application, wanted).await,
        ("released".into(), Some("delivered".into()))
    );
    assert_eq!(f.objects.keys(&key(wanted)), 0);
    f.close().await;
}
