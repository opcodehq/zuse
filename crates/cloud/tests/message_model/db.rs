//! Real PostgreSQL: a private schema with the production migration list, and
//! one computer with one conversation in it.
//!
//! The schema is built once per test process and emptied between seeds, so a
//! seed that runs alone replays exactly what it did among the other seeds.
use super::*;
use base64::Engine as _;

/// The write after which a server dies next, if any.
pub(super) type Armed = Arc<std::sync::Mutex<Option<&'static str>>>;

/// Where every run's clock starts. Fixed: the wall clock never enters a run.
pub(super) const T0: i64 = 1_900_000_000_000;

/// The names of one run's computer, owner and conversation.
#[derive(Clone)]
pub(super) struct Ids {
    pub workspace: String,
    pub owner: String,
    pub session: String,
    pub disk: String,
    pub machine: String,
    /// The runtime's credential, as the computer presents it.
    pub credential: String,
}

impl Ids {
    fn of(tag: &str) -> Self {
        Self {
            workspace: format!("mm-{tag}"),
            owner: format!("user-mm-{tag}"),
            session: format!("session-mm-{tag}"),
            disk: format!("disk:mm-{tag}"),
            machine: format!("machine-mm-{tag}"),
            credential: "runtime-model".into(),
        }
    }
    pub(super) fn access(&self) -> crate::access::Access {
        crate::access::Access {
            actor: crate::auth::Principal {
                account_id: self.owner.clone(),
            },
            scope: crate::access::Scope::Personal,
            owner_id: self.owner.clone(),
            membership: None,
        }
    }
    /// The computer's first message, which its creation wrote.
    pub(super) fn launch_message(&self) -> String {
        format!("turn:{}", self.workspace)
    }
    pub(super) fn launch_command(&self) -> String {
        format!("launch:{}", self.workspace)
    }
}

pub(super) struct Db {
    pub pool: PgPool,
    admin: PgPool,
    schema: String,
    /// Tables the migrations themselves filled: reference data, kept.
    seeded: Vec<String>,
    pub ids: Ids,
}

fn url() -> String {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").expect("isolated PostgreSQL required");
    let parsed = reqwest::Url::parse(&url).unwrap();
    assert!(
        matches!(parsed.host_str(), Some("127.0.0.1" | "localhost" | "::1")),
        "the model runs on a local database only"
    );
    url
}

/// The migrations production applies, in its order: the `FILES` tuple of
/// `infra/cloud/database.py`. Read at run time so a migration the server
/// branch adds is in the model's schema without an edit here.
fn migrations() -> Vec<(String, String)> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = std::fs::read_to_string(root.join("../../infra/cloud/database.py")).unwrap();
    let start = manifest.find("FILES = (").expect("migration list");
    let list = &manifest[start..];
    let end = list.find("OPTIONAL_FILES").expect("end of migration list");
    let mut files = vec![];
    for part in list[..end].split('"').skip(1).step_by(2) {
        if part.ends_with(".sql") {
            let sql = std::fs::read_to_string(root.join("migrations").join(part))
                .unwrap_or_else(|_| panic!("migration {part} is listed and missing"));
            files.push((part.to_owned(), sql));
        }
    }
    assert!(files.len() > 80, "the migration list was not read");
    files
}

/// Dropping a schema locks every table in it at once. Tests that start
/// together take turns, or the database runs out of lock space.
const SCHEMA_LOCK: i64 = 7_305_519_001;

impl Db {
    /// A fresh schema named after `tag`. Each test function has its own tag,
    /// so parallel test processes never share a schema, a computer or an
    /// account (locks on those are database-wide).
    pub(super) async fn open(tag: &str) -> Self {
        let url = url();
        let admin = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect(&url)
            .await
            .unwrap();
        // A name is cut at 63 characters: long tags get a digest so two
        // tests never share a schema.
        let digest = Sha256::digest(tag.as_bytes());
        let short: String = tag.chars().take(36).collect();
        let schema = format!(
            "message_model_{short}_{:02x}{:02x}{:02x}",
            digest[0], digest[1], digest[2]
        );
        sqlx::raw_sql(&format!(
            "SELECT pg_advisory_lock({SCHEMA_LOCK}); DROP SCHEMA IF EXISTS {schema} CASCADE; CREATE SCHEMA {schema}; SELECT pg_advisory_unlock({SCHEMA_LOCK});"
        ))
        .execute(&admin)
        .await
        .unwrap();
        let scope = schema.clone();
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(4)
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
        for (name, sql) in migrations() {
            sqlx::raw_sql(&sql)
                .execute(&pool)
                .await
                .unwrap_or_else(|error| panic!("migration {name}: {error}"));
        }
        let tables: Vec<String> =
            sqlx::query_scalar("SELECT tablename::text FROM pg_tables WHERE schemaname=$1")
                .bind(&schema)
                .fetch_all(&pool)
                .await
                .unwrap();
        let mut seeded = vec![];
        for table in tables {
            let filled: bool = sqlx::query_scalar(&format!("SELECT EXISTS(SELECT 1 FROM {table})"))
                .fetch_one(&pool)
                .await
                .unwrap();
            if filled {
                seeded.push(table);
            }
        }
        Self {
            pool,
            admin,
            schema,
            seeded,
            ids: Ids::of(tag),
        }
    }

    /// Empty every table a run can write, and restart every counter.
    pub(super) async fn reset(&self) {
        // Only tables a run wrote are emptied: emptying all of them, every
        // seed, costs the database a new file per table and index.
        let tables: Vec<String> = sqlx::query_scalar(
            "SELECT tablename::text FROM pg_tables WHERE schemaname=$1 AND NOT tablename=ANY($2) ORDER BY 1",
        )
        .bind(&self.schema)
        .bind(&self.seeded)
        .fetch_all(&self.pool)
        .await
        .unwrap();
        let probe = tables
            .iter()
            .map(|table| format!("SELECT '{table}' WHERE EXISTS (SELECT 1 FROM {table})"))
            .collect::<Vec<_>>()
            .join(" UNION ALL ");
        let written: Vec<String> = sqlx::query_scalar(&probe)
            .fetch_all(&self.pool)
            .await
            .unwrap();
        if written.is_empty() {
            return;
        }
        sqlx::raw_sql(&format!(
            "TRUNCATE {} RESTART IDENTITY CASCADE",
            written.join(",")
        ))
        .execute(&self.pool)
        .await
        .unwrap();
    }

    pub(super) async fn close(self) {
        self.pool.close().await;
        sqlx::raw_sql(&format!(
            "SELECT pg_advisory_lock({SCHEMA_LOCK}); DROP SCHEMA {} CASCADE; SELECT pg_advisory_unlock({SCHEMA_LOCK});",
            self.schema
        ))
            .execute(&self.admin)
            .await
            .unwrap();
        self.admin.close().await;
    }

    /// A server process over this database. Two of them share nothing but it.
    ///
    /// `fault` names the durable write after which the next call dies
    /// unanswered (the server's own test hook); it is taken when it fires.
    pub(super) fn server(&self, objects: Arc<objects::Store>, fault: Armed) -> Arc<RuntimeControl> {
        let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let signing = ed25519_dalek::SigningKey::from_bytes(&[49; 32]);
        let jwk = json!({"kty":"OKP","crv":"Ed25519","d":b64.encode([49u8;32]),"x":b64.encode(signing.verifying_key().as_bytes())});
        Arc::new(
            RuntimeControl::from_pool(
                self.pool.clone(),
                crate::crypto::MasterKey::parse(&b64.encode([48u8; 32])).unwrap(),
                crate::tickets::TicketSigner::from_jwk(
                    &jwk.to_string(),
                    "https://api.example.test",
                )
                .unwrap(),
            )
            .with_transcript_objects(objects)
            // The workers that act on computers by themselves (the forced
            // sleep) only touch accounts they are told to.
            .with_creation_accounts(vec![self.ids.owner.clone()])
            .with_fault(Arc::new(move |write| {
                let mut armed = fault.lock().unwrap();
                let fires = *armed == Some(write);
                if fires {
                    *armed = None;
                }
                fires
            })),
        )
    }

    /// The plan and credits a wake checks. `present=false` is plan loss.
    pub(super) async fn plan(&self, present: bool) {
        let owner = &self.ids.owner;
        sqlx::query("DELETE FROM api_entitlements WHERE account_id=$1")
            .bind(owner)
            .execute(&self.pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM api_cloud_billing_periods WHERE account_id=$1")
            .bind(owner)
            .execute(&self.pool)
            .await
            .unwrap();
        if !present {
            return;
        }
        // Far beyond any run: the clock only moves forward from T0.
        let end = T0 + 400 * 86_400_000;
        sqlx::query("INSERT INTO api_entitlements(entitlement_id,account_id,kind,provider,status,paid_through,created_at,updated_at) VALUES('model-plan',$1,'cloud-workspace','polar','active',$2,$3,$3)")
            .bind(owner).bind(end).bind(T0).execute(&self.pool).await.unwrap();
        sqlx::query("INSERT INTO api_cloud_billing_periods(period_id,account_id,status,period_start,period_end,base_price_micros,included_provider_cost_micros,markup_basis_points,price_catalog_version,overage_cap_micros,created_at,updated_at) VALUES('model-period',$1,'manual',$2,$3,0,5000000,0,'fixture',0,$2,$2)")
            .bind(owner).bind(T0 - 1000).bind(end).execute(&self.pool).await.unwrap();
    }

    /// One computer, created the way the server creates one, with its first
    /// message (the launch) accepted and its runtime enrolled and online.
    pub(super) async fn computer(&self, control: &RuntimeControl, old_runtime: bool) {
        let ids = &self.ids;
        let (owner, ws, now) = (ids.owner.as_str(), ids.workspace.as_str(), T0);
        self.plan(true).await;
        sqlx::query("INSERT INTO api_cloud_projects(project_id,account_id,repository_identity,repository_url,display_name,default_branch,visibility,git_connection_kind,configuration_digest,state,idempotency_key,created_at,updated_at) VALUES('project',$2,'github.com/example/repo','https://github.com/example/repo.git','repo','main','public','github-app','fixture','connected','project-key',$1,$1)")
            .bind(now).bind(owner).execute(&self.pool).await.unwrap();
        sqlx::query("INSERT INTO api_cloud_project_builds(build_id,project_id,account_id,provider,template_version,configuration_digest,state,snapshot_id,settings,idempotency_key,next_action_at,created_at,updated_at) VALUES('legacy-image','project',$2,'boxd','fixture','fixture','ready','fixture-snapshot','{}','legacy-key',0,$1,$1)")
            .bind(now).bind(owner).execute(&self.pool).await.unwrap();
        let (_, wrapped) = control.master.create_transcript_key(owner, ws).unwrap();
        let config = json!({
            "runtimeGeneration":1,"gatewayEpoch":1,
            "commandDeliveryMode":wire::MODE,"rustCommandAdmissionVersion":2,
            "runtimeRpcProtocol":zuse_protocol::cloud_gateway::RUST_RPC,
            "rustCommandMailboxEnabled":true,"agent":"codex",
            "agentConnectionId":"connection","agentConnectionOwnerId":owner,
            "rustAllocationOperationId":"allocate:model",
            "rustRuntimeStorage":{"storageIncarnationId":ids.disk},
        });
        let row = json!({"workspace_id":ws,"account_id":owner,"chat_id":"chat-model","initial_session_id":ids.session,"wrapped_transcript_key":wrapped,"state":"provisioning","desired_state":"ready","request_config":config});
        let intent = json!({"workspaceId":ws,"chatId":"chat-model","sessionId":ids.session,"commandId":ids.launch_command(),"turnId":ids.launch_message(),"runtimeMode":"approval-required","model":"fixture","reasoning":null,"modelOptions":{},"firstMessage":LAUNCH_TEXT,"title":"Model","attachments":[]});
        let release = json!({"harnesses":[{"agent":"codex","catalog":{"id":"codex","name":"Codex","defaultModel":"fixture","models":[{"id":"fixture","label":"Fixture"}]}}]});
        let initial = control
            .prepare_initial_task_command(&row, &ids.access(), &intent, &release)
            .unwrap_or_else(|error| panic!("launch message: {}", error.code));
        let plan = crate::runtime::admission_batch::FreshAdmissionWrite {
            workspace_id: ws.into(),
            owner_id: owner.into(),
            project_id: "project".into(),
            build_id: Some("legacy-image".into()),
            managed_release_id: None,
            provider: "boxd".into(),
            chat_id: "chat-model".into(),
            session_id: ids.session.clone(),
            branch: "task/model".into(),
            base_ref: "main".into(),
            wrapped_transcript_key: wrapped,
            idempotency_key: "key:model".into(),
            request_config: config,
            command_id: ids.launch_command(),
            turn_id: ids.launch_message(),
            launch_ciphertext: "fixture-ciphertext".into(),
            initial_task_command: Some(initial),
            admission_ciphertext: control
                .master
                .seal_api(&format!("task-admission:{owner}:{ws}"), &intent.to_string())
                .unwrap(),
            launch_expires_at: now + 60_000,
            operation_id: "allocate:model".into(),
            snapshot_id: "fixture-snapshot".into(),
            machine_name: ids.machine.clone(),
            storage_incarnation_id: ids.disk.clone(),
            sealed_boot_token: "fixture-ciphertext".into(),
            boot_token_hash: "fixture-hash".into(),
            boot_expires_at: now + 60_000,
            job_id: "job:model".into(),
            now,
        };
        let mut tx = self.pool.begin().await.unwrap();
        let created = control
            .write_fresh_admission_batch_tx(&mut tx, &plan)
            .await
            .unwrap_or_else(|error| panic!("create the computer: {}", error.code));
        // The first message is accepted with its computer, as creation does.
        control
            .accept_launch_tx(
                &mut tx,
                &created,
                &ids.access(),
                &intent,
                messages::Origin::Launch,
                None,
                now,
            )
            .await
            .unwrap_or_else(|error| panic!("accept the launch message: {}", error.code));
        tx.commit().await.unwrap();
        let enrollment = json!({
            "runtimeCredentialExpiresAtMs":now+CREDENTIAL_MS,
            "runtimeCredentialKeyThumbprint":"key","runtimeSigningKeyThumbprint":"sign",
            "rustStorageEnrollment":{"phase":"committed","generation":1,"sourceSandboxId":ids.machine,"storageIncarnationId":ids.disk,"credentialKeyThumbprint":"key","signingKeyThumbprint":"sign","capabilities":["rust-session-commands-v1",wire::CAPABILITY,zuse_protocol::cloud_lifecycle::CAPABILITY]},
        });
        sqlx::query("UPDATE api_cloud_workspaces SET state='ready',desired_state='ready',runtime_state='online',provider_sandbox_id=$4,runtime_credential_hash=$2,request_config=request_config||$3 WHERE workspace_id=$1")
            .bind(ws).bind(hash(&ids.credential)).bind(enrollment).bind(&ids.machine).execute(&self.pool).await.unwrap();
        lifecycle::bootstrap(self, 1, old_runtime).await;
    }

    pub(super) async fn workspace(&self) -> Value {
        sqlx::query_scalar("SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1")
            .bind(&self.ids.workspace)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

/// What the launch message says.
pub(super) const LAUNCH_TEXT: &str = "The launch message";
/// How long a runtime credential lasts; a live runtime renews it.
pub(super) const CREDENTIAL_MS: i64 = 900_000;
