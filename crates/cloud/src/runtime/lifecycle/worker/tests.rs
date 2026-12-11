use super::*;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

pub(super) struct Remote {
    pub(super) pool: PgPool,
    pub(super) workspace: String,
    pub(super) machine: Mutex<MachineState>,
    pub(super) calls: AtomicUsize,
    pub(super) observations: Mutex<Vec<Option<String>>>,
    pub(super) complete: AtomicBool,
    pub(super) deleted: AtomicBool,
    pub(super) expire: bool,
    pub(super) uncertain: bool,
}
impl Remote {
    pub(super) async fn assert_unlocked(&self) {
        tokio::time::timeout(
            Duration::from_secs(2),
            sqlx::query(
                "UPDATE api_cloud_workspaces SET revision=revision+1 WHERE workspace_id=$1",
            )
            .bind(&self.workspace)
            .execute(&self.pool),
        )
        .await
        .expect("Provider I/O must not hold the workspace row lock")
        .unwrap();
    }
}
#[async_trait]
impl RetainedProvider for Remote {
    fn provider_id(&self) -> &'static str {
        "boat"
    }
    async fn inspect_retained(&self, id: &str) -> Result<Option<Machine>, ProviderError> {
        self.assert_unlocked().await;
        if self.deleted.load(Ordering::SeqCst) {
            return Ok(None);
        }
        Ok(Some(Machine {
            id: id.into(),
            name: "fixture".into(),
            state: self.machine.lock().unwrap().clone(),
            vcpu: None,
            memory_bytes: None,
        }))
    }
    async fn pause_retained(&self, _: &str) -> Result<(), ProviderError> {
        panic!("The receipt-bearing path is required")
    }
    async fn wake_retained(&self, _: &str, _: &MachineState) -> Result<(), ProviderError> {
        panic!("Sleep test")
    }
    async fn launch_retained(&self, _: &Directive, _: &str, _: &str) -> Result<(), ProviderError> {
        panic!("Sleep test")
    }
    async fn sleep_receipt(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        self.assert_unlocked().await;
        self.calls.fetch_add(1, Ordering::SeqCst);
        *self.machine.lock().unwrap() = MachineState::Stopped;
        if self.expire {
            sqlx::query("UPDATE zuse_rust_jobs SET lease_expires_at=0 WHERE resource_id=$1 AND state='running'").bind(&self.workspace).execute(&self.pool).await.unwrap();
        }
        if self.uncertain {
            return Err(ProviderError::OutcomeUnknown);
        }
        Ok(ProviderOperation {
            resource_id: id.into(),
            operation_id: Some("original-stop-id".into()),
            desired: DesiredState::Sleeping,
        })
    }
    async fn receipt_state(&self, r: &ProviderOperation) -> Result<OperationState, ProviderError> {
        self.assert_unlocked().await;
        self.observations
            .lock()
            .unwrap()
            .push(r.operation_id.clone());
        if r.operation_id.as_deref() != Some("original-stop-id") {
            return Err(ProviderError::InvalidResponse);
        }
        Ok(if self.complete.load(Ordering::SeqCst) {
            OperationState::Completed
        } else {
            OperationState::Retrying
        })
    }
}
#[async_trait]
impl crate::runtime::deletion::DeletionProvider for Remote {
    fn provider_id(&self) -> &'static str {
        "boat"
    }
    async fn find(&self, id: &str) -> Result<Option<Machine>, ProviderError> {
        self.inspect_retained(id).await
    }
    async fn destroy(&self, _: &str) -> Result<(), ProviderError> {
        self.assert_unlocked().await;
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.deleted.store(true, Ordering::SeqCst);
        if self.expire {
            sqlx::query("UPDATE zuse_rust_jobs SET lease_expires_at=0 WHERE resource_id=$1 AND kind='workspace-delete'").bind(&self.workspace).execute(&self.pool).await.unwrap();
        }
        if self.uncertain {
            Err(ProviderError::OutcomeUnknown)
        } else {
            Ok(())
        }
    }
}
struct DeleteObjects(Arc<Remote>);
#[async_trait]
impl crate::objects::Objects for DeleteObjects {
    fn supports_purge(&self) -> bool {
        true
    }
    async fn get(&self, _: &str) -> Result<Option<Vec<u8>>, ApiError> {
        panic!("Deletion must not read chat history")
    }
    async fn put(&self, _: &str, _: &[u8]) -> Result<(), ApiError> {
        panic!("Deletion must not upload data")
    }
    async fn purge_prefix(&self, _: &str) -> Result<bool, ApiError> {
        self.0.assert_unlocked().await;
        assert!(
            self.0.deleted.load(Ordering::SeqCst),
            "Object deletion must wait for resource absence"
        );
        Ok(true)
    }
}
pub(super) fn control(pool: PgPool) -> RuntimeControl {
    let signing = ed25519_dalek::SigningKey::from_bytes(&[71; 32]);
    let jwk = json!({"kty":"OKP","crv":"Ed25519","d":URL_SAFE_NO_PAD.encode([71;32]),"x":URL_SAFE_NO_PAD.encode(signing.verifying_key().as_bytes())});
    RuntimeControl::from_pool(
        pool,
        MasterKey::parse(&URL_SAFE_NO_PAD.encode([72; 32])).unwrap(),
        TicketSigner::from_jwk(&jwk.to_string(), "https://api.example.test").unwrap(),
    )
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn original_stop_receipt_survives_worker_replacement_lease_loss_and_pending_archival() {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").expect("isolated PostgreSQL required");
    let url_check = reqwest::Url::parse(&url).unwrap();
    assert!(matches!(
        url_check.host_str(),
        Some("localhost" | "127.0.0.1" | "::1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    for (expire, uncertain, already_stopped) in [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        let expected_calls = usize::from(!already_stopped);
        let unique = uuid::Uuid::new_v4().simple().to_string();
        let schema = format!("lifecycle_{unique}");
        sqlx::query(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let scope = schema.clone();
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(4)
            .after_connect(move |c, _| {
                let scope = scope.clone();
                Box::pin(async move {
                    sqlx::query(&format!("SET search_path={scope}"))
                        .execute(c)
                        .await?;
                    Ok(())
                })
            })
            .connect(&url)
            .await
            .unwrap();
        for sql in [
            include_str!("../../../../tests/fixtures/legacy-catalog.sql"),
            jobs::MIGRATION,
            MIGRATION,
            include_str!("../../../../migrations/0012_provider_receipts.sql"),
            include_str!("../../../../migrations/0008_delete.sql"),
        ] {
            sqlx::raw_sql(sql).execute(&pool).await.unwrap();
        }
        let workspace = format!("ws-{unique}");
        let operation = format!("op-{unique}");
        let config = json!({"runtimeGeneration":2,"gatewayEpoch":2,"runtimeRpcProtocol":zuse_protocol::cloud_gateway::RUST_RPC,"rustRuntimeStorage":{"storageIncarnationId":"original-disk"},"rustLifecycleOperation":{"id":operation,"action":"pause","phase":"quiesced"}});
        sqlx::query("UPDATE api_cloud_workspaces SET workspace_id=$1,provider='boat',provider_sandbox_id='machine-original',state='pausing',desired_state='paused',request_config=$2 WHERE workspace_id='ws-bob'").bind(&workspace).bind(config).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO zuse_rust_control_owners VALUES('workspace',$1,'rust',2,0)")
            .bind(&workspace)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO zuse_rust_lifecycle_operations(operation_id,workspace_id,command_id,generation,source_machine_id,storage_incarnation_id,action,phase,created_at,updated_at) VALUES($1,$2,'command',2,'machine-original','original-disk','pause','quiesced',$3,$3)").bind(&operation).bind(&workspace).bind(clock_ms()).execute(&pool).await.unwrap();
        let mut tx = pool.begin().await.unwrap();
        jobs::enqueue(
            &mut tx,
            &operation,
            JOB_KIND,
            &workspace,
            2,
            &json!({"operationId":operation}),
            clock_ms(),
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let remote = Arc::new(Remote {
            pool: pool.clone(),
            workspace: workspace.clone(),
            machine: Mutex::new(if already_stopped {
                MachineState::Stopped
            } else {
                MachineState::Running
            }),
            calls: AtomicUsize::new(0),
            observations: Mutex::new(vec![]),
            complete: AtomicBool::new(false),
            deleted: AtomicBool::new(false),
            expire,
            uncertain,
        });
        let first = control(pool.clone())
            .lifecycle_once(remote.as_ref(), clock_ms())
            .await;
        assert_eq!(first.is_err(), expire || uncertain || already_stopped);
        assert_eq!(remote.calls.load(Ordering::SeqCst), expected_calls);
        let stored: Value =
            sqlx::query_scalar("SELECT provider_effects FROM zuse_rust_lifecycle_operations")
                .fetch_one(&pool)
                .await
                .unwrap();
        if already_stopped {
            assert!(stored["sleep"].is_null());
        } else {
            assert_eq!(
                stored["sleep"]["state"],
                if uncertain { "uncertain" } else { "accepted" }
            );
        }
        if !uncertain && !already_stopped {
            assert_eq!(
                stored["sleep"]["receipt"]["operationId"],
                "original-stop-id"
            );
        }
        // New controller instance has no in-process knowledge of the submission.
        let restarted = control(pool.clone());
        for _ in 0..3 {
            sqlx::query("UPDATE zuse_rust_jobs SET due_at=0 WHERE resource_id=$1")
                .bind(&workspace)
                .execute(&pool)
                .await
                .unwrap();
            let observed = restarted.lifecycle_once(remote.as_ref(), clock_ms()).await;
            assert_eq!(observed.is_err(), uncertain || already_stopped);
            assert_eq!(
                remote.calls.load(Ordering::SeqCst),
                expected_calls,
                "A stopped-looking resource is not permission to submit another Stop"
            );
            let phase: String =
                sqlx::query_scalar("SELECT phase FROM zuse_rust_lifecycle_operations")
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            assert_ne!(
                phase, "paused",
                "An archived machine does not settle a pending or unknown Stop"
            );
        }
        if !uncertain && !already_stopped {
            assert!(
                remote
                    .observations
                    .lock()
                    .unwrap()
                    .iter()
                    .all(|id| id.as_deref() == Some("original-stop-id"))
            );
            remote.complete.store(true, Ordering::SeqCst);
            sqlx::query("UPDATE zuse_rust_jobs SET due_at=0 WHERE resource_id=$1")
                .bind(&workspace)
                .execute(&pool)
                .await
                .unwrap();
            restarted
                .lifecycle_once(remote.as_ref(), clock_ms())
                .await
                .unwrap();
            let state: String =
                sqlx::query_scalar("SELECT state FROM api_cloud_workspaces WHERE workspace_id=$1")
                    .bind(&workspace)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            assert_eq!(state, "paused");
            assert_eq!(remote.calls.load(Ordering::SeqCst), 1);
        }
        // Deletion uses the same short-transaction policy and original target
        // receipt, including an accepted delete whose response/lease was lost.
        remote.calls.store(0, Ordering::SeqCst);
        let delete_id = format!("delete-{unique}");
        sqlx::query("UPDATE api_cloud_workspaces SET state='deleting',desired_state='deleted' WHERE workspace_id=$1").bind(&workspace).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO zuse_rust_deletions(workspace_id,account_id,operation_id,command_digest,generation,phase,targets,requested_at) VALUES($1,'user-bob',$2,'fixture',2,'providers',$3,$4)")
            .bind(&workspace).bind(&delete_id).bind(json!([{"id":"machine-original","name":null,"uncertain":false,"done":false}])).bind(clock_ms()).execute(&pool).await.unwrap();
        let mut tx = pool.begin().await.unwrap();
        jobs::enqueue(
            &mut tx,
            &delete_id,
            "workspace-delete",
            &workspace,
            2,
            &json!({"operationId":delete_id}),
            clock_ms(),
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let cleanup =
            control(pool.clone()).with_transcript_objects(Arc::new(DeleteObjects(remote.clone())));
        for _ in 0..8 {
            sqlx::query("UPDATE zuse_rust_jobs SET due_at=0 WHERE resource_id=$1 AND kind='workspace-delete'").bind(&workspace).execute(&pool).await.unwrap();
            let _ = cleanup.delete_once(remote.as_ref(), clock_ms()).await;
            let state: String =
                sqlx::query_scalar("SELECT state FROM api_cloud_workspaces WHERE workspace_id=$1")
                    .bind(&workspace)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            if state == "deleted" {
                break;
            }
        }
        let state: String =
            sqlx::query_scalar("SELECT state FROM api_cloud_workspaces WHERE workspace_id=$1")
                .bind(&workspace)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(state, "deleted");
        assert_eq!(
            remote.calls.load(Ordering::SeqCst),
            1,
            "Lost delete responses must not dispatch another deletion"
        );
        drop(cleanup);
        drop(remote);
        drop(restarted);
        pool.close().await;
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
    }
}

/// A guest that never answers the quiescence directive (gone, fenced or
/// wedged) must not keep its machine awake: after the bound the pause
/// proceeds without the receipt. A recreation's full shutdown keeps failing
/// into its own attention state instead.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn unanswered_quiescence_still_sleeps_the_machine() {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").expect("isolated PostgreSQL required");
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("localhost" | "127.0.0.1" | "::1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    for full_shutdown in [false, true] {
        let unique = uuid::Uuid::new_v4().simple().to_string();
        let schema = format!("quiesce_{unique}");
        sqlx::query(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let scope = schema.clone();
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(4)
            .after_connect(move |c, _| {
                let scope = scope.clone();
                Box::pin(async move {
                    sqlx::query(&format!("SET search_path={scope}"))
                        .execute(c)
                        .await?;
                    Ok(())
                })
            })
            .connect(&url)
            .await
            .unwrap();
        for sql in [
            include_str!("../../../../tests/fixtures/legacy-catalog.sql"),
            jobs::MIGRATION,
            MIGRATION,
            include_str!("../../../../migrations/0012_provider_receipts.sql"),
        ] {
            sqlx::raw_sql(sql).execute(&pool).await.unwrap();
        }
        let workspace = "ws-bob";
        let operation = format!("op-{unique}");
        let config = json!({"runtimeGeneration":2,"gatewayEpoch":2,"runtimeRpcProtocol":zuse_protocol::cloud_gateway::RUST_RPC,"rustRuntimeStorage":{"storageIncarnationId":"original-disk"},"rustLifecycleOperation":{"id":operation,"action":"pause","phase":"quiescing"}});
        sqlx::query("UPDATE api_cloud_workspaces SET provider='boat',provider_sandbox_id='machine-original',state='pausing',desired_state='paused',runtime_state='online',request_config=$1 WHERE workspace_id=$2").bind(config).bind(workspace).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO zuse_rust_control_owners VALUES('workspace',$1,'rust',2,0)")
            .bind(workspace)
            .execute(&pool)
            .await
            .unwrap();
        let started = clock_ms() - QUIESCE_TIMEOUT_MS - 1_000;
        sqlx::query("INSERT INTO zuse_rust_lifecycle_operations(operation_id,workspace_id,command_id,generation,source_machine_id,storage_incarnation_id,action,phase,provider_effects,created_at,updated_at) VALUES($1,$2,'command',2,'machine-original','original-disk','pause','quiescing',$3,$4,$4)")
            .bind(&operation).bind(workspace).bind(json!({"recreationFullShutdown":full_shutdown})).bind(started).execute(&pool).await.unwrap();
        let mut tx = pool.begin().await.unwrap();
        jobs::enqueue(
            &mut tx,
            &operation,
            JOB_KIND,
            workspace,
            2,
            &json!({"operationId":operation}),
            started,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let remote = Remote {
            pool: pool.clone(),
            workspace: workspace.into(),
            machine: Mutex::new(MachineState::Running),
            calls: AtomicUsize::new(0),
            observations: Mutex::new(vec![]),
            complete: AtomicBool::new(true),
            deleted: AtomicBool::new(false),
            expire: false,
            uncertain: false,
        };
        let control = control(pool.clone());
        let first = control.lifecycle_once(&remote, clock_ms()).await;
        let (phase, status, runtime): (String, String, String) = sqlx::query_as("SELECT o.phase,w.status_code,w.runtime_state FROM zuse_rust_lifecycle_operations o JOIN api_cloud_workspaces w USING(workspace_id)").fetch_one(&pool).await.unwrap();
        if full_shutdown {
            assert_eq!(
                first.unwrap_err().code,
                "cloud_runtime_quiesce_failed",
                "recreation keeps its own failure path"
            );
            assert_eq!(phase, "quiescing");
            assert_eq!(remote.calls.load(Ordering::SeqCst), 0);
        } else {
            first.unwrap();
            assert_eq!(phase, "quiesced");
            assert_eq!(status, "runtime-quiesce-timed-out");
            assert_eq!(runtime, "offline");
            for _ in 0..4 {
                sqlx::query("UPDATE zuse_rust_jobs SET due_at=0,lease_expires_at=NULL WHERE resource_id=$1 AND state<>'completed'")
                    .bind(workspace)
                    .execute(&pool)
                    .await
                    .unwrap();
                let _ = control.lifecycle_once(&remote, clock_ms()).await;
            }
            assert_eq!(
                remote.calls.load(Ordering::SeqCst),
                1,
                "the provider sleep ran"
            );
            let state: String =
                sqlx::query_scalar("SELECT state FROM api_cloud_workspaces WHERE workspace_id=$1")
                    .bind(workspace)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            assert_eq!(state, "paused");
        }
        pool.close().await;
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
    }
    admin.close().await;
}

/// An adapter whose sleep (like Boxd's in hibernate mode) is not finished by
/// standby. It hibernates on every sleep it is sent.
struct Hibernating {
    machine: Mutex<MachineState>,
    hibernate_mode: bool,
    sleeps: AtomicUsize,
}
#[async_trait]
impl RetainedProvider for Hibernating {
    fn provider_id(&self) -> &'static str {
        "boxd"
    }
    fn completes_sleep(&self, state: &MachineState, _: bool) -> bool {
        match state {
            MachineState::Standby => !self.hibernate_mode,
            state => crate::providers::contract::asleep_state(state),
        }
    }
    async fn inspect_retained(&self, id: &str) -> Result<Option<Machine>, ProviderError> {
        Ok(Some(Machine {
            id: id.into(),
            name: "fixture".into(),
            state: self.machine.lock().unwrap().clone(),
            vcpu: None,
            memory_bytes: None,
        }))
    }
    async fn pause_retained(&self, _: &str) -> Result<(), ProviderError> {
        self.sleeps.fetch_add(1, Ordering::SeqCst);
        *self.machine.lock().unwrap() = MachineState::Paused;
        Ok(())
    }
    async fn wake_retained(&self, _: &str, _: &MachineState) -> Result<(), ProviderError> {
        panic!("Sleep test")
    }
    async fn launch_retained(&self, _: &Directive, _: &str, _: &str) -> Result<(), ProviderError> {
        panic!("Sleep test")
    }
}

/// Invariant: an adapter whose sleep standby does not finish (Boxd in
/// hibernate mode) never has a pause settle on a standby machine. The pause
/// worker sends it a fresh sleep and settles only once it is hibernated. An
/// adapter that counts standby as asleep keeps today's no-op.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_pause_never_settles_on_standby_when_standby_does_not_finish_the_sleep() {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").expect("isolated PostgreSQL required");
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("localhost" | "127.0.0.1" | "::1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    for hibernate_mode in [true, false] {
        let unique = uuid::Uuid::new_v4().simple().to_string();
        let schema = format!("lifecycle_{unique}");
        sqlx::query(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let scope = schema.clone();
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(4)
            .after_connect(move |c, _| {
                let scope = scope.clone();
                Box::pin(async move {
                    sqlx::query(&format!("SET search_path={scope}"))
                        .execute(c)
                        .await?;
                    Ok(())
                })
            })
            .connect(&url)
            .await
            .unwrap();
        for sql in [
            include_str!("../../../../tests/fixtures/legacy-catalog.sql"),
            jobs::MIGRATION,
            MIGRATION,
            include_str!("../../../../migrations/0012_provider_receipts.sql"),
            include_str!("../../../../migrations/0008_delete.sql"),
        ] {
            sqlx::raw_sql(sql).execute(&pool).await.unwrap();
        }
        let workspace = format!("ws-{unique}");
        let operation = format!("op-{unique}");
        let config = json!({"runtimeGeneration":2,"gatewayEpoch":2,"runtimeRpcProtocol":zuse_protocol::cloud_gateway::RUST_RPC,"rustRuntimeStorage":{"storageIncarnationId":"original-disk"},"rustLifecycleOperation":{"id":operation,"action":"pause","phase":"quiesced"}});
        sqlx::query("UPDATE api_cloud_workspaces SET workspace_id=$1,provider='boxd',provider_sandbox_id='machine-original',state='pausing',desired_state='paused',request_config=$2 WHERE workspace_id='ws-bob'").bind(&workspace).bind(config).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO zuse_rust_control_owners VALUES('workspace',$1,'rust',2,0)")
            .bind(&workspace)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO zuse_rust_lifecycle_operations(operation_id,workspace_id,command_id,generation,source_machine_id,storage_incarnation_id,action,phase,created_at,updated_at) VALUES($1,$2,'command',2,'machine-original','original-disk','pause','quiesced',$3,$3)").bind(&operation).bind(&workspace).bind(clock_ms()).execute(&pool).await.unwrap();
        let mut tx = pool.begin().await.unwrap();
        jobs::enqueue(
            &mut tx,
            &operation,
            JOB_KIND,
            &workspace,
            2,
            &json!({"operationId":operation}),
            clock_ms(),
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let provider = Hibernating {
            machine: Mutex::new(MachineState::Standby),
            hibernate_mode,
            sleeps: AtomicUsize::new(0),
        };
        let control = control(pool.clone());
        let mut phase = String::new();
        for _ in 0..4 {
            sqlx::query("UPDATE zuse_rust_jobs SET due_at=0 WHERE resource_id=$1")
                .bind(&workspace)
                .execute(&pool)
                .await
                .unwrap();
            let _ = control.lifecycle_once(&provider, clock_ms()).await;
            phase = sqlx::query_scalar("SELECT phase FROM zuse_rust_lifecycle_operations")
                .fetch_one(&pool)
                .await
                .unwrap();
            if phase == "paused" {
                // Whenever a pause settles, the machine is in a state that
                // finishes this adapter's sleep: never billed standby in
                // hibernate mode.
                let state = provider.machine.lock().unwrap().clone();
                assert!(provider.completes_sleep(&state, false), "{state:?}");
                break;
            }
        }
        assert_eq!(phase, "paused");
        let state: String =
            sqlx::query_scalar("SELECT state FROM api_cloud_workspaces WHERE workspace_id=$1")
                .bind(&workspace)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(state, "paused");
        if hibernate_mode {
            assert_eq!(provider.sleeps.load(Ordering::SeqCst), 1);
            assert_eq!(*provider.machine.lock().unwrap(), MachineState::Paused);
        } else {
            assert_eq!(provider.sleeps.load(Ordering::SeqCst), 0);
            assert_eq!(*provider.machine.lock().unwrap(), MachineState::Standby);
        }
        drop(control);
        pool.close().await;
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
    }
}
