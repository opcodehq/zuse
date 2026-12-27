//! REGRESSION GUARD for "Preparing cloud computer… forever".
//!
//! Invariant: a first start (allocation without a provider machine) always
//! reaches one of
//!   * a machine: created, or adopted by its exact name;
//!   * a new create under the same name, once an uncertain create has stayed
//!     invisible by name for `UNRESOLVED_CREATE_WINDOW_MS`;
//!   * a visible failure (`allocationRecovery`, status
//!     `cloud_provider_rejected`) with a working Retry: immediately for a
//!     definite provider refusal, otherwise once
//!     `ALLOCATION_START_DEADLINE_MS` has passed since the start (or its last
//!     Retry);
//! and a refusal, for good or for now, is never journaled as `unknown`: one
//! for now is asked again within seconds, after the same lookup by name. Archive of a first
//! start that never finished cancels it through deletion instead of "busy".
//!
//! Every row below is a stuck combination seen in production or in the code.
//! Changing the create journal, dispatch or stop rules must keep this green;
//! add a row for any new condition that can hold a first start.
use super::*;
use crate::{access::Scope, auth::Principal, crypto::MasterKey, tickets::TicketSigner};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use rejection::Retry;
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Create {
    Ok,
    Rejected,
    /// gRPC NOT_FOUND: the snapshot is not visible on this endpoint.
    NotFound,
    /// No room, or too many requests: nothing was created, for now.
    RateLimited,
    /// Lost response; the machine exists anyway.
    LostButCreated,
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Find {
    /// Name lookup works; answers with whatever machine exists.
    Works,
    /// The provider is unreachable for lookups.
    Fails,
}
struct Fake {
    create: Mutex<Create>,
    find: Mutex<Find>,
    creates: AtomicUsize,
    finds: AtomicUsize,
    launches: AtomicUsize,
    removes: AtomicUsize,
    /// The provider cannot be asked to remove a computer right now.
    remove_fails: std::sync::atomic::AtomicBool,
    machine: Mutex<Option<Machine>>,
}
impl Fake {
    fn new(create: Create, find: Find) -> Self {
        Self {
            create: Mutex::new(create),
            find: Mutex::new(find),
            creates: AtomicUsize::new(0),
            finds: AtomicUsize::new(0),
            launches: AtomicUsize::new(0),
            removes: AtomicUsize::new(0),
            remove_fails: Default::default(),
            machine: Mutex::new(None),
        }
    }
    fn creates(&self) -> usize {
        self.creates.load(Ordering::SeqCst)
    }
}
#[async_trait]
impl AllocationProvider for Fake {
    fn provider_id(&self) -> &'static str {
        "boxd"
    }
    async fn find(&self, name: &str) -> Result<Option<Machine>, ProviderError> {
        self.finds.fetch_add(1, Ordering::SeqCst);
        if *self.find.lock().unwrap() == Find::Fails {
            return Err(ProviderError::Unavailable);
        }
        Ok(self
            .machine
            .lock()
            .unwrap()
            .clone()
            .filter(|m| m.name == name))
    }
    async fn inspect_id(&self, id: &str) -> Result<Option<Machine>, ProviderError> {
        Ok(self.machine.lock().unwrap().clone().filter(|m| m.id == id))
    }
    async fn create(&self, _: &str, _: &str) -> Result<Machine, ProviderError> {
        panic!("explicit original operation required")
    }
    async fn create_operation(
        &self,
        _snapshot: &str,
        name: &str,
        _operation: &str,
    ) -> Result<Machine, ProviderError> {
        self.creates.fetch_add(1, Ordering::SeqCst);
        let machine = Machine {
            id: format!("machine-{}", self.removes.load(Ordering::SeqCst) + 1),
            name: name.into(),
            state: MachineState::Starting,
            vcpu: None,
            memory_bytes: None,
        };
        match *self.create.lock().unwrap() {
            Create::Rejected => Err(ProviderError::Rejected),
            Create::NotFound => Err(ProviderError::NotFound),
            Create::RateLimited => Err(ProviderError::RateLimited),
            Create::LostButCreated => {
                *self.machine.lock().unwrap() = Some(machine);
                Err(ProviderError::OutcomeUnknown)
            }
            Create::Ok => {
                *self.machine.lock().unwrap() = Some(machine.clone());
                Ok(machine)
            }
        }
    }
    async fn remove(&self, id: &str) -> Result<(), ProviderError> {
        if self.remove_fails.load(Ordering::SeqCst) {
            return Err(ProviderError::Unavailable);
        }
        let mut machine = self.machine.lock().unwrap();
        assert_eq!(machine.as_ref().map(|m| m.id.as_str()), Some(id));
        *machine = None;
        self.removes.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    async fn launch(&self, _: &str, _: &RuntimeLaunch) -> Result<(), ProviderError> {
        self.launches.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}
/// Records every prefix purged, so a test can see what Delete or Archive
/// removed from the object store.
#[derive(Default)]
struct PurgeableObjects {
    purged: Mutex<Vec<String>>,
}
#[async_trait]
impl crate::objects::Objects for PurgeableObjects {
    async fn get(&self, _: &str) -> Result<Option<Vec<u8>>, ApiError> {
        Ok(None)
    }
    async fn put(&self, _: &str, _: &[u8]) -> Result<(), ApiError> {
        Ok(())
    }
    fn supports_purge(&self) -> bool {
        true
    }
    async fn purge_prefix(&self, prefix: &str) -> Result<bool, ApiError> {
        self.purged.lock().unwrap().push(prefix.to_owned());
        Ok(true)
    }
}
fn actor() -> crate::access::Access {
    crate::access::Access {
        actor: Principal {
            account_id: "user-bob".into(),
        },
        scope: Scope::Personal,
        owner_id: "user-bob".into(),
        membership: None,
    }
}

struct Fixture {
    admin: PgPool,
    schema: String,
    pool: PgPool,
    control: RuntimeControl,
    objects: std::sync::Arc<PurgeableObjects>,
    id: String,
    op: String,
}
impl Fixture {
    async fn new(batched: bool) -> Self {
        let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
        assert!(matches!(
            reqwest::Url::parse(&url).unwrap().host_str(),
            Some("localhost" | "127.0.0.1" | "::1")
        ));
        let admin = PgPool::connect(&url).await.unwrap();
        let schema = format!("start_deadline_{}", uuid::Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let namespace = schema.clone();
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(4)
            .after_connect(move |c, _| {
                let namespace = namespace.clone();
                Box::pin(async move {
                    sqlx::query(&format!("SET search_path={namespace}"))
                        .execute(c)
                        .await?;
                    Ok(())
                })
            })
            .connect(&url)
            .await
            .unwrap();
        for migration in [
            include_str!("../../../tests/fixtures/legacy-catalog.sql"),
            jobs::MIGRATION,
            MIGRATION,
            super::super::deletion::MIGRATION,
            crate::gateway::MIGRATION,
            super::super::lifecycle::MIGRATION,
        ] {
            sqlx::raw_sql(migration).execute(&pool).await.unwrap();
        }
        if batched {
            crate::runtime::statement_batch::fixture_schema(&pool).await;
        }
        let id = format!("ws-{}", uuid::Uuid::new_v4().simple());
        let now = clock_ms();
        sqlx::query("UPDATE api_cloud_workspaces SET workspace_id=$1,provider='boxd',provider_sandbox_id=NULL,runtime_credential_hash=NULL,runtime_boot_token_hash=NULL,state='queued',desired_state='ready',runtime_state='offline',request_config=$2 WHERE workspace_id='ws-bob'").bind(&id).bind(json!({"runtimeGeneration":1,"gatewayEpoch":1})).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO zuse_rust_control_owners VALUES('workspace',$1,'rust',1,$2)")
            .bind(&id)
            .bind(now)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO api_cloud_workspace_launch_intents VALUES($1,'user-bob','chat','session','turn','original-cid','original-sealed-intent',$2,$3)").bind(&id).bind(now+3_600_000).bind(now).execute(&pool).await.unwrap();
        let key = ed25519_dalek::SigningKey::from_bytes(&[61; 32]);
        let jwk = json!({"kty":"OKP","crv":"Ed25519","d":B64.encode([61;32]),"x":B64.encode(key.verifying_key().as_bytes())});
        let objects = std::sync::Arc::new(PurgeableObjects::default());
        let control = RuntimeControl::from_pool(
            pool.clone(),
            MasterKey::parse(&B64.encode([62; 32])).unwrap(),
            TicketSigner::from_jwk(&jwk.to_string(), "https://api.example.test").unwrap(),
        )
        .with_fast_start_accounts(if batched {
            vec!["user-bob".into()]
        } else {
            vec![]
        })
        .with_transcript_objects(objects.clone());
        assert_eq!(control.statement_batch_available().await.unwrap(), batched);
        let op = control
            .queue_allocation(&id, "original-base", now)
            .await
            .unwrap();
        Self {
            admin,
            schema,
            pool,
            control,
            objects,
            id,
            op,
        }
    }
    /// `$1` workspace, `$2` operation.
    async fn exec(&self, sql: &str) {
        let query = sqlx::query(sql).bind(&self.id);
        let query = if sql.contains("$2") {
            query.bind(&self.op)
        } else {
            query
        };
        query.execute(&self.pool).await.unwrap();
    }
    /// One worker attempt as soon as the job may run.
    async fn attempt(&self, provider: &Fake) -> Result<bool, ApiError> {
        self.exec("UPDATE zuse_rust_jobs SET due_at=0 WHERE resource_id=$1 AND state='pending'")
            .await;
        self.control.allocate_once(provider, clock_ms() + 1).await
    }
    async fn journal(&self) -> Option<(String, Option<String>)> {
        sqlx::query_as(
            "SELECT outcome,machine_id FROM zuse_rust_provider_creates WHERE operation_id=$1",
        )
        .bind(&self.op)
        .fetch_optional(&self.pool)
        .await
        .unwrap()
    }
    async fn job_state(&self) -> String {
        sqlx::query_scalar("SELECT state FROM zuse_rust_jobs WHERE resource_id=$1 AND kind=$2")
            .bind(&self.id)
            .bind(JOB_KIND)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
    async fn due_at(&self) -> i64 {
        sqlx::query_scalar("SELECT due_at FROM zuse_rust_jobs WHERE resource_id=$1 AND kind=$2")
            .bind(&self.id)
            .bind(JOB_KIND)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
    async fn row(&self) -> Value {
        sqlx::query_scalar("SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1")
            .bind(&self.id)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
    async fn machine(&self) -> Option<String> {
        sqlx::query_scalar("SELECT machine_id FROM zuse_rust_allocations WHERE operation_id=$1")
            .bind(&self.op)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
    /// The state an earlier attempt left: allocation creating, this journal.
    async fn seed(&self, outcome: &str, age_ms: i64) {
        self.exec("UPDATE zuse_rust_allocations SET phase='creating' WHERE workspace_id=$1 AND operation_id=$2")
            .await;
        sqlx::query("INSERT INTO zuse_rust_provider_creates(operation_id,workspace_id,machine_name,outcome,updated_at) SELECT operation_id,workspace_id,machine_name,$2,$3 FROM zuse_rust_allocations WHERE operation_id=$1")
            .bind(&self.op).bind(outcome).bind(clock_ms() - age_ms).execute(&self.pool).await.unwrap();
    }
    async fn age_start(&self, age_ms: i64) {
        sqlx::query("UPDATE zuse_rust_allocations SET created_at=$2 WHERE operation_id=$1")
            .bind(&self.op)
            .bind(clock_ms() - age_ms)
            .execute(&self.pool)
            .await
            .unwrap();
    }
    /// How long the current computer has been there.
    async fn age_machine(&self, age_ms: i64) {
        sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{startupTimings,allocatedAt}',to_jsonb($2::bigint)) WHERE workspace_id=$1")
            .bind(&self.id)
            .bind(clock_ms() - age_ms)
            .execute(&self.pool)
            .await
            .unwrap();
    }
    async fn machine_name(&self) -> String {
        sqlx::query_scalar("SELECT machine_name FROM zuse_rust_allocations WHERE operation_id=$1")
            .bind(&self.op)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
    async fn retry(&self) -> Result<Value, ApiError> {
        self.control
            .retry_allocation(
                &self.id,
                &self.op,
                &actor(),
                Retry {
                    command_id: uuid::Uuid::new_v4().to_string(),
                },
                clock_ms(),
            )
            .await
    }
    async fn close(self) {
        drop(self.control);
        self.pool.close().await;
        sqlx::query(&format!("DROP SCHEMA {} CASCADE", self.schema))
            .execute(&self.admin)
            .await
            .unwrap();
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Expect {
    /// The machine is created or adopted on this attempt; no extra create.
    Ready { creates: usize },
    /// Still resolving within its window: no create, job retries later.
    Waits,
    /// Visible failure with Retry; Retry then reaches a machine.
    Visible {
        reason: &'static str,
        creates: usize,
    },
}
use Expect::*;
const MIN: i64 = 60_000;
struct Case {
    name: &'static str,
    create: Create,
    find: Find,
    /// Journal an earlier attempt left: (outcome, age).
    seeded: Option<(&'static str, i64)>,
    /// How long ago the start began.
    start_age: i64,
    expect: Expect,
}
fn case(name: &'static str, create: Create, expect: Expect) -> Case {
    Case {
        name,
        create,
        find: Find::Works,
        seeded: None,
        start_age: 0,
        expect,
    }
}
fn matrix() -> Vec<Case> {
    vec![
        case("create succeeds", Create::Ok, Ready { creates: 1 }),
        case(
            "create NOT_FOUND: base snapshot missing on this endpoint",
            Create::NotFound,
            Visible {
                reason: "rejected",
                creates: 1,
            },
        ),
        case(
            "create refused",
            Create::Rejected,
            Visible {
                reason: "rejected",
                creates: 1,
            },
        ),
        case(
            "create response lost but the machine exists",
            Create::LostButCreated,
            Waits,
        ),
        Case {
            seeded: Some(("unknown", MIN)),
            ..case(
                "uncertain create inside the resolution window",
                Create::Ok,
                Waits,
            )
        },
        Case {
            seeded: Some(("unknown", 4 * MIN)),
            start_age: 4 * MIN,
            ..case(
                "uncertain create invisible by name after the window",
                Create::Ok,
                Ready { creates: 1 },
            )
        },
        Case {
            seeded: Some(("pending", 4 * MIN)),
            start_age: 4 * MIN,
            ..case(
                "worker died after the dispatch claim",
                Create::Ok,
                Ready { creates: 1 },
            )
        },
        Case {
            seeded: Some(("rejected", 4 * MIN)),
            start_age: 4 * MIN,
            ..case(
                "rejected journal of a start that still runs",
                Create::Ok,
                Ready { creates: 1 },
            )
        },
        Case {
            seeded: Some(("unknown", 4 * MIN)),
            start_age: 4 * MIN,
            find: Find::Fails,
            ..case("provider unreachable for name lookups", Create::Ok, Waits)
        },
        Case {
            seeded: Some(("unknown", 11 * MIN)),
            start_age: 11 * MIN,
            find: Find::Fails,
            ..case(
                "provider unreachable past the start deadline",
                Create::Ok,
                Visible {
                    reason: "deadline",
                    creates: 0,
                },
            )
        },
        Case {
            seeded: Some(("unknown", MIN)),
            start_age: 11 * MIN,
            ..case(
                "uncertain create inside its window past the start deadline",
                Create::Ok,
                Visible {
                    reason: "deadline",
                    creates: 0,
                },
            )
        },
        Case {
            find: Find::Fails,
            start_age: 11 * MIN,
            ..case(
                "never dispatched, lookups failing past the deadline",
                Create::Ok,
                Visible {
                    reason: "deadline",
                    creates: 0,
                },
            )
        },
    ]
}

async fn run(case: &Case, batched: bool) {
    let label = format!("{} (batched={batched})", case.name);
    let f = Fixture::new(batched).await;
    let fake = Fake::new(case.create, case.find);
    if let Some((outcome, age)) = case.seeded {
        f.seed(outcome, age).await;
    }
    f.age_start(case.start_age).await;
    let first = f.attempt(&fake).await;
    // Invariant (a): a definite refusal is never journaled as unknown.
    if matches!(case.create, Create::NotFound | Create::Rejected) && case.seeded.is_none() {
        assert_eq!(
            f.journal().await,
            Some(("rejected".into(), None)),
            "{label}: definite refusal"
        );
    }
    match case.expect {
        Ready { creates } => {
            first.unwrap_or_else(|e| panic!("{label}: {}", e.code));
            assert_eq!(f.machine().await.as_deref(), Some("machine-1"), "{label}");
            assert_eq!(fake.creates(), creates, "{label}");
        }
        Waits => {
            assert!(first.is_err(), "{label}: expected a retryable error");
            assert_eq!(f.job_state().await, "pending", "{label}");
            assert!(
                f.row().await["request_config"]["rustAllocationRejection"].is_null(),
                "{label}: not failed yet"
            );
            let created = fake.creates();
            // Bounded: past the deadline the same state stops visibly,
            // unless it resolved to a machine first.
            f.age_start(11 * MIN).await;
            let _ = f.attempt(&fake).await;
            if f.machine().await.is_none() {
                assert_eq!(f.job_state().await, "failed", "{label}: deadline");
                assert_eq!(
                    crate::runtime::allocation::rejection::metadata(&f.row().await)["reason"],
                    "deadline",
                    "{label}"
                );
            } else {
                assert!(fake.creates() <= created.max(1), "{label}: one machine");
            }
        }
        Visible { reason, creates } => {
            assert!(first.is_err(), "{label}");
            assert_eq!(fake.creates(), creates, "{label}");
            assert_eq!(f.job_state().await, "failed", "{label}");
            let row = f.row().await;
            assert_eq!(row["status_code"], "cloud_provider_rejected", "{label}");
            let recovery = crate::runtime::allocation::rejection::metadata(&row);
            assert_eq!(recovery["retryAvailable"], true, "{label}");
            assert_eq!(recovery["errorCode"], "cloud_provider_rejected", "{label}");
            assert_eq!(recovery["reason"], reason, "{label}");
            // Stopped means stopped: no further attempt is claimed.
            assert!(
                !f.attempt(&fake).await.unwrap(),
                "{label}: job stays failed"
            );
            // Retry works from the visible failure and reaches a machine.
            *fake.create.lock().unwrap() = Create::Ok;
            *fake.find.lock().unwrap() = Find::Works;
            f.retry()
                .await
                .unwrap_or_else(|e| panic!("{label}: retry {}", e.code));
            assert_eq!(f.job_state().await, "pending", "{label}");
            // A Retry never overrides the resolution window of an uncertain
            // create that may still be in flight.
            let young: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_provider_creates WHERE operation_id=$1 AND outcome IN ('unknown','pending') AND updated_at>$2)")
                .bind(&f.op).bind(clock_ms() - effects::UNRESOLVED_CREATE_WINDOW_MS).fetch_one(&f.pool).await.unwrap();
            if young {
                assert!(f.attempt(&fake).await.is_err(), "{label}: in window");
                assert_eq!(fake.creates(), creates, "{label}: no create in window");
                assert_eq!(
                    f.job_state().await,
                    "pending",
                    "{label}: retry restarts the deadline"
                );
                f.exec("UPDATE zuse_rust_provider_creates SET updated_at=updated_at-240000 WHERE workspace_id=$1 AND operation_id=$2")
                    .await;
            }
            f.attempt(&fake)
                .await
                .unwrap_or_else(|e| panic!("{label}: after retry {}", e.code));
            assert_eq!(f.machine().await.as_deref(), Some("machine-1"), "{label}");
            assert_eq!(fake.creates(), creates + 1, "{label}: one new create");
        }
    }
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn first_start_never_hangs_in_any_stuck_state() {
    for batched in [false, true] {
        for case in matrix() {
            run(&case, batched).await;
        }
    }
}

/// REGRESSION: a new computer that runs but stops answering was asked again for
/// ten minutes, and the chat's first message never arrived (staging,
/// workspace_d0231f1c, 2026-12-27). The start now goes on with another one.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_new_computer_that_never_connects_is_replaced_once() {
    for batched in [false, true] {
        let f = Fixture::new(batched).await;
        let fake = Fake::new(Create::Ok, Find::Works);
        let removes = || fake.removes.load(Ordering::SeqCst);
        f.attempt(&fake).await.unwrap();
        assert_eq!(f.machine().await.as_deref(), Some("machine-1"));
        fake.machine.lock().unwrap().as_mut().unwrap().state = MachineState::Running;
        // Still within its time: launched and waited for, never replaced.
        f.age_machine(replacement::REPLACE_AFTER_MS - 10_000).await;
        f.attempt(&fake).await.unwrap();
        assert_eq!((fake.creates(), removes()), (1, 0));
        assert_eq!(fake.launches.load(Ordering::SeqCst), 1);
        let (name, grant) = (
            f.machine_name().await,
            f.row().await["runtime_boot_token_hash"].clone(),
        );

        f.age_machine(replacement::REPLACE_AFTER_MS).await;
        f.attempt(&fake).await.unwrap();
        let row = f.row().await;
        assert_eq!(removes(), 1);
        assert_eq!(f.machine().await, None);
        assert!(row["provider_sandbox_id"].is_null());
        assert_ne!(
            row["runtime_boot_token_hash"], grant,
            "the old computer can no longer connect"
        );
        assert_ne!(f.machine_name().await, name);
        assert_eq!(f.journal().await, Some(("rejected".into(), None)));
        assert_eq!(f.job_state().await, "pending");

        f.attempt(&fake).await.unwrap();
        assert_eq!(f.machine().await.as_deref(), Some("machine-2"));
        fake.machine.lock().unwrap().as_mut().unwrap().state = MachineState::Running;
        f.attempt(&fake).await.unwrap();
        assert_eq!(
            fake.launches.load(Ordering::SeqCst),
            2,
            "the new computer is launched at once"
        );

        // One start replaces once; then the deadline stops it visibly.
        f.age_machine(5 * MIN).await;
        f.attempt(&fake).await.unwrap();
        assert_eq!((fake.creates(), removes()), (2, 1));
        f.age_start(11 * MIN).await;
        f.attempt(&fake).await.unwrap();
        assert_eq!(f.job_state().await, "failed");

        // A person's Retry is a new start, and does not ask the same one again.
        f.retry().await.unwrap();
        f.attempt(&fake).await.unwrap();
        assert_eq!(removes(), 2);
        f.attempt(&fake).await.unwrap();
        assert_eq!(f.machine().await.as_deref(), Some("machine-3"));
        f.close().await;
    }
}

/// A removal the provider did not confirm never leaves two computers, and one
/// that was begun is finished by a later attempt.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_replacement_waits_until_the_old_computer_is_gone() {
    let f = Fixture::new(true).await;
    let fake = Fake::new(Create::Ok, Find::Works);
    f.attempt(&fake).await.unwrap();
    f.age_machine(replacement::REPLACE_AFTER_MS).await;
    fake.remove_fails.store(true, Ordering::SeqCst);
    for _ in 0..2 {
        assert!(f.attempt(&fake).await.is_err());
        assert_eq!(f.job_state().await, "pending");
        assert_eq!(f.machine().await.as_deref(), Some("machine-1"));
        assert_eq!(fake.creates(), 1);
        assert_eq!(fake.launches.load(Ordering::SeqCst), 0);
    }
    fake.remove_fails.store(false, Ordering::SeqCst);
    f.attempt(&fake).await.unwrap();
    f.attempt(&fake).await.unwrap();
    assert_eq!(f.machine().await.as_deref(), Some("machine-2"));
    assert_eq!(fake.creates(), 2);
    f.close().await;
}

/// A computer whose runtime connected is never replaced, however old it is.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_computer_that_connected_is_never_replaced() {
    for sql in [
        "UPDATE api_cloud_workspaces SET runtime_credential_hash='live' WHERE workspace_id=$1",
        "UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{runtimeBootstrapReceipt}','{\"generation\":1}') WHERE workspace_id=$1",
        "UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{rustStorageEnrollment}','{\"phase\":\"pending\"}') WHERE workspace_id=$1",
    ] {
        let f = Fixture::new(false).await;
        let fake = Fake::new(Create::Ok, Find::Works);
        f.attempt(&fake).await.unwrap();
        f.age_machine(5 * MIN).await;
        f.exec(sql).await;
        let _ = f.attempt(&fake).await;
        assert_eq!(fake.removes.load(Ordering::SeqCst), 0, "{sql}");
        assert_eq!(f.machine().await.as_deref(), Some("machine-1"), "{sql}");
        f.close().await;
    }
}

/// The provider has no room, or is asked too often: nothing was created, so
/// it is asked again within seconds, each time after a lookup by name.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_create_refused_for_now_is_asked_again_in_seconds_and_makes_one_machine() {
    for batched in [false, true] {
        let f = Fixture::new(batched).await;
        let fake = Fake::new(Create::RateLimited, Find::Works);
        let mut waits = vec![];
        for tries in 1..=2 {
            let before = clock_ms();
            assert!(f.attempt(&fake).await.is_err());
            assert_eq!(fake.creates(), tries, "batched={batched}");
            assert_eq!(f.journal().await, Some(("rejected".into(), None)));
            assert_eq!(f.job_state().await, "pending");
            assert!(
                f.row().await["request_config"]["rustAllocationRejection"].is_null(),
                "it is still being tried"
            );
            waits.push(f.due_at().await - before);
        }
        assert!(waits[0] < waits[1] && waits[1] < 10_000, "{waits:?}");
        *fake.create.lock().unwrap() = Create::Ok;
        f.attempt(&fake).await.unwrap();
        assert_eq!(f.machine().await.as_deref(), Some("machine-1"));
        assert_eq!(fake.creates(), 3, "two refused, one machine");
        assert!(
            fake.finds.load(Ordering::SeqCst) >= 2,
            "looked up by name before each new try"
        );
        f.close().await;
    }
}

/// Should a machine be there after all, the lookup finds it: never a second.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_machine_that_is_there_after_a_refusal_is_adopted() {
    let f = Fixture::new(false).await;
    let fake = Fake::new(Create::RateLimited, Find::Works);
    assert!(f.attempt(&fake).await.is_err());
    let name: String =
        sqlx::query_scalar("SELECT machine_name FROM zuse_rust_allocations WHERE operation_id=$1")
            .bind(&f.op)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    *fake.machine.lock().unwrap() = Some(Machine {
        id: "machine-1".into(),
        name,
        state: MachineState::Starting,
        vcpu: None,
        memory_bytes: None,
    });
    *fake.create.lock().unwrap() = Create::Ok;
    f.attempt(&fake).await.unwrap();
    assert_eq!(f.machine().await.as_deref(), Some("machine-1"));
    assert_eq!(fake.creates(), 1);
    f.close().await;
}

/// Refused the whole time: the waits stay under a minute, and the start ends
/// at its deadline with a reason a person can read, and a Retry that works.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_create_refused_throughout_ends_with_a_reason_to_read() {
    for batched in [false, true] {
        let f = Fixture::new(batched).await;
        let fake = Fake::new(Create::RateLimited, Find::Works);
        for tries in 1..=9 {
            let before = clock_ms();
            assert!(f.attempt(&fake).await.is_err());
            assert_eq!(fake.creates(), tries);
            assert!(f.due_at().await - before < 60_000, "try {tries}");
        }
        f.age_start(11 * MIN).await;
        assert!(f.attempt(&fake).await.is_err());
        assert_eq!(f.job_state().await, "failed");
        let recovery = crate::runtime::allocation::rejection::metadata(&f.row().await);
        assert_eq!(recovery["reason"], "no-computer");
        assert_eq!(
            recovery["message"],
            "No computer is available right now. Try again in a few minutes."
        );
        // What released apps read to offer Retry.
        assert_eq!(recovery["errorCode"], "cloud_provider_rejected");
        assert_eq!(recovery["retryAvailable"], true);
        assert!(
            !f.attempt(&fake).await.unwrap(),
            "stopped: nobody asks again"
        );
        let refused = fake.creates();
        f.retry().await.unwrap();
        // Refused once more after the Retry, then there is room.
        assert!(f.attempt(&fake).await.is_err());
        assert_eq!(f.job_state().await, "pending", "its deadline began again");
        *fake.create.lock().unwrap() = Create::Ok;
        f.attempt(&fake).await.unwrap();
        assert_eq!(f.machine().await.as_deref(), Some("machine-1"));
        assert_eq!(fake.creates(), refused + 2);
        f.close().await;
    }
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_late_original_create_is_adopted_not_duplicated() {
    // The lost create materialises before the window ends: the next attempt
    // adopts it by name and never creates again.
    let f = Fixture::new(false).await;
    let fake = Fake::new(Create::LostButCreated, Find::Works);
    assert!(f.attempt(&fake).await.is_err());
    assert_eq!(f.journal().await, Some(("unknown".into(), None)));
    f.attempt(&fake).await.unwrap();
    assert_eq!(f.machine().await.as_deref(), Some("machine-1"));
    assert_eq!(fake.creates(), 1);
    assert_eq!(
        f.journal().await,
        Some(("confirmed".into(), Some("machine-1".into())))
    );
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn archive_or_delete_cancels_a_stuck_first_start() {
    for action in ["archive", "delete"] {
        for stopped in [false, true] {
            let f = Fixture::new(false).await;
            let fake = Fake::new(Create::Ok, Find::Works);
            f.seed("unknown", MIN).await;
            if stopped {
                f.age_start(11 * MIN).await;
            }
            assert!(f.attempt(&fake).await.is_err());
            assert_eq!(
                f.job_state().await,
                if stopped { "failed" } else { "pending" }
            );
            let command = uuid::Uuid::new_v4().to_string();
            let body = if action == "archive" {
                f.control
                    .lifecycle_action(
                        &f.id,
                        &actor(),
                        zuse_protocol::cloud_lifecycle::Action::Archive,
                        Some(&command),
                        clock_ms(),
                    )
                    .await
            } else {
                f.control
                    .delete_workspace(&f.id, &actor(), Some(&command), clock_ms())
                    .await
            }
            .unwrap_or_else(|e| panic!("{action} stopped={stopped}: {}", e.code));
            // Archive keeps the chat (archived); Delete removes it. Either way
            // the start's machine is removed by the deletion job.
            let retiring = if action == "archive" {
                "archiving"
            } else {
                "deleting"
            };
            assert_eq!(body["state"], retiring, "{action}");
            // The allocation is cancelled: nothing claims it again.
            assert_eq!(f.job_state().await, "completed", "{action}");
            assert!(!f.attempt(&fake).await.unwrap());
            assert_eq!(fake.creates(), 0);
            // The uncertain create is a deletion target by its exact name.
            let deletion: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM zuse_rust_jobs WHERE resource_id=$1 AND kind=$2 AND state='pending'",
            )
            .bind(&f.id)
            .bind(super::super::deletion::JOB_KIND)
            .fetch_one(&f.pool)
            .await
            .unwrap();
            assert_eq!(deletion, 1, "{action}");
            // A replay of the same request returns the same deletion.
            if action == "archive" {
                let replay = f
                    .control
                    .lifecycle_action(
                        &f.id,
                        &actor(),
                        zuse_protocol::cloud_lifecycle::Action::Archive,
                        Some(&command),
                        clock_ms(),
                    )
                    .await
                    .unwrap();
                assert_eq!(replay["state"], "archiving");
            }
            f.close().await;
        }
    }
}

/// REGRESSION GUARD for workspace_5a72faaa (2026-12-07): the runtime enrolled
/// (setup, `runtime-authenticating`, startup binding prepared), its first
/// gateway upgrade failed and it exited. Nothing relaunches an enrolled
/// runtime, so the allocation re-inspected the running machine every two
/// seconds, past attempt 400, with nothing on it.
///
/// Invariant: a first start whose runtime enrolled but is not online stops at
/// `ALLOCATION_START_DEADLINE_MS`: the job fails and, in the same transaction,
/// the computer sleeps (a quiesced pause of its machine). Before the deadline
/// it keeps waiting without relaunching. An online runtime is never stopped.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn an_enrolled_runtime_that_never_comes_online_stops_its_machine_at_the_deadline() {
    struct Shape {
        name: &'static str,
        state: &'static str,
        runtime_state: &'static str,
        storage_phase: &'static str,
        stops: bool,
    }
    let shapes = [
        Shape {
            name: "binding prepared, gateway never attached (the incident)",
            state: "setup",
            runtime_state: "connecting",
            storage_phase: "prepared",
            stops: true,
        },
        Shape {
            name: "enrolled while the row still read provisioning",
            state: "provisioning",
            runtime_state: "connecting",
            storage_phase: "prepared",
            stops: true,
        },
        Shape {
            name: "storage committed, gateway dropped, no preparation hold",
            state: "setup",
            runtime_state: "offline",
            storage_phase: "committed",
            stops: true,
        },
        Shape {
            name: "runtime online and still setting up",
            state: "setup",
            runtime_state: "online",
            storage_phase: "committed",
            stops: false,
        },
    ];
    for shape in shapes {
        let label = shape.name;
        let f = Fixture::new(false).await;
        sqlx::raw_sql("CREATE TABLE zuse_rust_task_command_execution(workspace_id text NOT NULL,command_id text NOT NULL,state text NOT NULL,updated_at bigint NOT NULL,runtime_generation bigint,session_id text NOT NULL DEFAULT 'session-bob',error_code text,unknown_reviewed boolean NOT NULL DEFAULT false,notice_open boolean NOT NULL DEFAULT false,finished_at bigint,PRIMARY KEY(workspace_id,command_id)); CREATE TABLE zuse_rust_account_event_outbox(owner_id text NOT NULL,kind text NOT NULL,resource_id text NOT NULL,workspace_id text,payload jsonb NOT NULL,created_at bigint NOT NULL)")
            .execute(&f.pool).await.unwrap();
        let fake = Fake::new(Create::Ok, Find::Works);
        let name: String = sqlx::query_scalar(
            "SELECT machine_name FROM zuse_rust_allocations WHERE operation_id=$1",
        )
        .bind(&f.op)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        *fake.machine.lock().unwrap() = Some(Machine {
            id: "machine-1".into(),
            name,
            state: MachineState::Running,
            vcpu: None,
            memory_bytes: None,
        });
        let disk: String = sqlx::query_scalar("UPDATE zuse_rust_allocations SET phase='launching',machine_id='machine-1' WHERE operation_id=$1 RETURNING storage_incarnation_id")
            .bind(&f.op).fetch_one(&f.pool).await.unwrap();
        let enrolled = json!({
            "runtimeRpcProtocol":zuse_protocol::cloud_gateway::RUST_RPC,
            "rustFastStartVersion":1,"startupBindingVersion":2,
            "runtimeCredentialKeyThumbprint":"credential-key","runtimeSigningKeyThumbprint":"signing-key",
            "runtimeCredentialExpiresAtMs":clock_ms()+15*MIN,
            "runtimeBootstrapReceipt":{"workspaceId":f.id,"generation":1,"gatewayEpoch":1},
            "rustStorageEnrollment":{"enrollmentId":"enrollment","phase":shape.storage_phase,"generation":1,
                "sourceSandboxId":"machine-1","storageIncarnationId":disk,
                "credentialKeyThumbprint":"credential-key","signingKeyThumbprint":"signing-key",
                "capabilities":[zuse_protocol::cloud_lifecycle::CAPABILITY]}
        });
        sqlx::query("UPDATE api_cloud_workspaces SET state=$2,runtime_state=$3,status_code='runtime-authenticating',provider_sandbox_id='machine-1',runtime_credential_hash='live',request_config=request_config||$4 WHERE workspace_id=$1")
            .bind(&f.id).bind(shape.state).bind(shape.runtime_state).bind(enrolled).execute(&f.pool).await.unwrap();
        // The launch succeeded (attempt 2 in production) long enough ago that
        // the relaunch delay has passed, while the start is still inside its
        // deadline: only the runtime's enrollment keeps it from relaunching.
        let launched = clock_ms() - 5 * super::RELAUNCH_AFTER_MS;
        f.exec(&format!("UPDATE zuse_rust_jobs SET payload=jsonb_set(payload,'{{launchedAt}}',to_jsonb({launched}::bigint)) WHERE resource_id=$1 AND kind='{JOB_KIND}'")).await;
        let started = 6 * MIN;
        assert!(started < super::super::effects::ALLOCATION_START_DEADLINE_MS);
        assert!(clock_ms() - launched > super::RELAUNCH_AFTER_MS);
        f.age_start(started).await;
        let launches = || fake.launches.load(Ordering::SeqCst);
        // Before the deadline: waits, re-inspecting, without relaunching.
        for pass in 0..20 {
            assert!(f.attempt(&fake).await.unwrap(), "{label}: pass {pass}");
            assert_eq!(f.job_state().await, "pending", "{label}: pass {pass}");
        }
        assert_eq!(launches(), 0, "{label}: an enrolled runtime was relaunched");
        f.age_start(11 * MIN).await;
        assert!(f.attempt(&fake).await.unwrap(), "{label}");
        let row = f.row().await;
        let sleeps: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM zuse_rust_lifecycle_operations WHERE workspace_id=$1 AND action='pause' AND phase='quiesced' AND source_machine_id='machine-1'",
        )
        .bind(&f.id)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        if !shape.stops {
            assert_eq!(f.job_state().await, "pending", "{label}");
            assert_eq!(row["state"], shape.state, "{label}");
            assert_eq!(sleeps, 0, "{label}");
            f.close().await;
            continue;
        }
        // At the deadline: the start fails and the machine is slept.
        let (job_state, code): (String, Option<String>) = sqlx::query_as(
            "SELECT state,last_error_code FROM zuse_rust_jobs WHERE resource_id=$1 AND kind=$2",
        )
        .bind(&f.id)
        .bind(JOB_KIND)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        assert_eq!(job_state, "failed", "{label}");
        assert_eq!(code.as_deref(), Some(rejection::START_OVERDUE), "{label}");
        assert_eq!(row["state"], "pausing", "{label}");
        assert_eq!(row["desired_state"], "paused", "{label}");
        assert_eq!(row["runtime_state"], "offline", "{label}");
        assert_eq!(sleeps, 1, "{label}");
        let config = &row["request_config"];
        assert_eq!(
            config["rustLifecycleOperation"]["action"], "pause",
            "{label}"
        );
        assert_eq!(
            config["rustLifecycleOperation"]["phase"], "quiesced",
            "{label}"
        );
        assert_eq!(
            config[rejection::START_OVERDUE_MARKER]["statusCode"],
            "runtime-authenticating",
            "{label}"
        );
        let lifecycle: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM zuse_rust_jobs WHERE resource_id=$1 AND kind=$2 AND state='pending'",
        )
        .bind(&f.id)
        .bind(super::super::lifecycle::JOB_KIND)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        assert_eq!(lifecycle, 1, "{label}: the pause is queued");
        // Settled: nothing claims the start again, creates or launches.
        assert!(!f.attempt(&fake).await.unwrap(), "{label}");
        assert_eq!((fake.creates(), launches()), (0, 0), "{label}");
        f.close().await;
    }
}

/// A machine that is deleted for real, so a test can see it is gone.
struct Deletable {
    machine: Mutex<Option<Machine>>,
    destroyed: AtomicUsize,
}
#[async_trait]
impl crate::runtime::deletion::DeletionProvider for Deletable {
    fn provider_id(&self) -> &'static str {
        "boxd"
    }
    async fn find(&self, id: &str) -> Result<Option<Machine>, ProviderError> {
        Ok(self
            .machine
            .lock()
            .unwrap()
            .clone()
            .filter(|m| m.id == id || m.name == id))
    }
    async fn destroy(&self, id: &str) -> Result<(), ProviderError> {
        let mut machine = self.machine.lock().unwrap();
        if machine.as_ref().is_some_and(|m| m.id == id) {
            *machine = None;
            self.destroyed.fetch_add(1, Ordering::SeqCst);
        }
        Ok(())
    }
}

/// workspace_5a72faaa (2026-12-07): storage enrollment still "prepared"
/// (the runtime enrolled, never connected), the computer paused by the
/// backstop. Archive was refused with `cloud_lifecycle_runtime_update_required`
/// ("This computer needs an update"). There is nothing to capture, so Archive
/// must succeed: the machine is deleted exactly like Delete does, and the chat
/// with its messages stays, archived.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_computer_whose_storage_never_committed_archives_and_its_machine_is_deleted() {
    for (state, desired, status) in [
        ("paused", "paused", "paused"),
        ("setup", "ready", "runtime-authenticating"),
    ] {
        let label = state;
        let f = Fixture::new(false).await;
        sqlx::raw_sql("CREATE TABLE zuse_rust_task_command_execution(workspace_id text NOT NULL,command_id text NOT NULL,state text NOT NULL,updated_at bigint NOT NULL,runtime_generation bigint,session_id text NOT NULL DEFAULT 'session-bob',error_code text,unknown_reviewed boolean NOT NULL DEFAULT false,notice_open boolean NOT NULL DEFAULT false,finished_at bigint,PRIMARY KEY(workspace_id,command_id)); CREATE TABLE zuse_rust_account_event_outbox(owner_id text NOT NULL,kind text NOT NULL,resource_id text NOT NULL,workspace_id text,payload jsonb NOT NULL,created_at bigint NOT NULL)")
            .execute(&f.pool).await.unwrap();
        // Deletion also looks for machines a restore or recovery recorded.
        for migration in [
            super::super::recovery::MIGRATION,
            super::super::restore::MIGRATION,
            include_str!("../../../migrations/0012_provider_receipts.sql"),
        ] {
            sqlx::raw_sql(migration).execute(&f.pool).await.unwrap();
        }
        let name: String = sqlx::query_scalar("UPDATE zuse_rust_allocations SET phase='launching',machine_id='machine-1' WHERE operation_id=$1 RETURNING machine_name")
            .bind(&f.op).fetch_one(&f.pool).await.unwrap();
        let disk: String = sqlx::query_scalar(
            "SELECT storage_incarnation_id FROM zuse_rust_allocations WHERE operation_id=$1",
        )
        .bind(&f.op)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        let provider = Deletable {
            machine: Mutex::new(Some(Machine {
                id: "machine-1".into(),
                name,
                state: MachineState::Stopped,
                vcpu: None,
                memory_bytes: None,
            })),
            destroyed: AtomicUsize::new(0),
        };
        let prepared = json!({
            "runtimeRpcProtocol":zuse_protocol::cloud_gateway::RUST_RPC,
            "rustFastStartVersion":1,"startupBindingVersion":2,
            "runtimeCredentialKeyThumbprint":"credential-key","runtimeSigningKeyThumbprint":"signing-key",
            "runtimeBootstrapReceipt":{"workspaceId":f.id,"generation":1,"gatewayEpoch":1},
            "rustStorageEnrollment":{"enrollmentId":"enrollment","phase":"prepared","generation":1,
                "sourceSandboxId":"machine-1","storageIncarnationId":disk,
                "credentialKeyThumbprint":"credential-key","signingKeyThumbprint":"signing-key"}
        });
        sqlx::query("UPDATE api_cloud_workspaces SET state=$2,desired_state=$3,status_code=$4,runtime_state='offline',provider_sandbox_id='machine-1',runtime_credential_hash='live',request_config=request_config||$5 WHERE workspace_id=$1")
            .bind(&f.id).bind(state).bind(desired).bind(status).bind(prepared).execute(&f.pool).await.unwrap();
        // The chat's first message, still queued: it must survive the archive.
        sqlx::query("INSERT INTO zuse_rust_task_command_execution(workspace_id,command_id,state,updated_at) VALUES($1,'launch','queued',1)")
            .bind(&f.id).execute(&f.pool).await.unwrap();
        // A message the API stored for the chat (the table Delete purges),
        // with the production schema.
        sqlx::raw_sql(r#"CREATE TABLE "api_cloud_workspace_api_messages" ("message_id" text PRIMARY KEY NOT NULL,"workspace_id" text NOT NULL,"account_id" text NOT NULL,"seq" bigint NOT NULL,"role" text NOT NULL,"sealed_content" text NOT NULL,"command_id" text,"turn_id" text,"outcome" text,"status" text NOT NULL,"created_at" bigint NOT NULL,"delivery_attempted_at" bigint,"delivered_at" bigint,"expires_at" bigint)"#)
            .execute(&f.pool).await.unwrap();
        sqlx::query("INSERT INTO api_cloud_workspace_api_messages(message_id,workspace_id,account_id,seq,role,sealed_content,command_id,status,created_at) VALUES('message-first',$1,'user-bob',1,'user','sealed-first-message','launch','pending',1)")
            .bind(&f.id).execute(&f.pool).await.unwrap();
        let access = actor();
        let archive = |command: &'static str| {
            f.control.lifecycle_action(
                &f.id,
                &access,
                zuse_protocol::cloud_lifecycle::Action::Archive,
                Some(command),
                clock_ms(),
            )
        };
        let body = archive("archive-uncaptured")
            .await
            .unwrap_or_else(|e| panic!("{label}: archive refused: {}", e.code));
        assert_eq!(body["state"], "archiving", "{label}");
        assert_eq!(
            f.job_state().await,
            "completed",
            "{label}: the start is cancelled"
        );
        // The deletion job removes the machine, then the archive completes.
        for _ in 0..10 {
            if !f.control.delete_once(&provider, clock_ms()).await.unwrap() {
                break;
            }
            f.exec("UPDATE zuse_rust_jobs SET due_at=0 WHERE resource_id=$1 AND state='pending'")
                .await;
        }
        assert_eq!(provider.destroyed.load(Ordering::SeqCst), 1, "{label}");
        let row = f.row().await;
        assert_eq!(row["state"], "archived", "{label}");
        assert_eq!(row["desired_state"], "archived", "{label}");
        assert!(row["provider_sandbox_id"].is_null(), "{label}");
        assert!(row["archive_delete_at"].is_number(), "{label}");
        let status = crate::archive::status(&row);
        assert!(status.archived && !status.machine_retained, "{label}");
        // The chat and its messages are kept, not purged as Delete would.
        let kept: i64 = sqlx::query_scalar("SELECT (SELECT count(*) FROM zuse_rust_task_command_execution WHERE workspace_id=$1)+(SELECT count(*) FROM api_cloud_workspace_launch_intents WHERE workspace_id=$1)")
            .bind(&f.id).fetch_one(&f.pool).await.unwrap();
        assert_eq!(kept, 2, "{label}");
        let message: (String, String, String) = sqlx::query_as("SELECT message_id,role,sealed_content FROM api_cloud_workspace_api_messages WHERE workspace_id=$1")
            .bind(&f.id).fetch_one(&f.pool).await.unwrap();
        assert_eq!(
            message,
            (
                "message-first".into(),
                "user".into(),
                "sealed-first-message".into()
            ),
            "{label}: the chat's message survives the archive"
        );
        assert_eq!(
            *f.objects.purged.lock().unwrap(),
            Vec::<String>::new(),
            "{label}: Archive purged stored objects"
        );
        let deletions: i64 =
            sqlx::query_scalar("SELECT count(*) FROM zuse_rust_deletions WHERE workspace_id=$1")
                .bind(&f.id)
                .fetch_one(&f.pool)
                .await
                .unwrap();
        assert_eq!(deletions, 0, "{label}");
        // Archiving again is a no-op; Unarchive says why there is nothing to
        // bring back (never "needs an update"); Delete still works.
        assert_eq!(
            archive("archive-again").await.unwrap()["state"],
            "archived",
            "{label}"
        );
        let refused = f
            .control
            .lifecycle_action(
                &f.id,
                &actor(),
                zuse_protocol::cloud_lifecycle::Action::Unarchive,
                Some("unarchive-uncaptured"),
                clock_ms(),
            )
            .await
            .err()
            .unwrap();
        assert_eq!(refused.code, "cloud_archive_without_computer", "{label}");
        let deleted = f
            .control
            .delete_workspace(&f.id, &actor(), Some("delete-archived"), clock_ms())
            .await
            .unwrap_or_else(|e| panic!("{label}: delete refused: {}", e.code));
        assert_eq!(deleted["state"], "deleting", "{label}");
        // Delete, unlike Archive, purges the objects and the message.
        for _ in 0..10 {
            if !f.control.delete_once(&provider, clock_ms()).await.unwrap() {
                break;
            }
            f.exec("UPDATE zuse_rust_jobs SET due_at=0 WHERE resource_id=$1 AND state='pending'")
                .await;
        }
        assert!(
            !f.objects.purged.lock().unwrap().is_empty(),
            "{label}: Delete purges"
        );
        let left: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM api_cloud_workspace_api_messages WHERE workspace_id=$1",
        )
        .bind(&f.id)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        assert_eq!(left, 0, "{label}: Delete removes the message");
        f.close().await;
    }
}

/// The storage of a computer can commit after Archive found nothing to
/// capture and released its lock, but before the retirement takes its own.
/// The retirement re-checks under its lock and refuses, so the machine with
/// fresh state is never deleted; the same Archive request then takes the
/// normal capture path.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn archive_never_retires_a_computer_whose_storage_committed_after_the_check() {
    let f = Fixture::new(false).await;
    sqlx::raw_sql("CREATE TABLE zuse_rust_task_command_execution(workspace_id text NOT NULL,command_id text NOT NULL,state text NOT NULL,updated_at bigint NOT NULL,runtime_generation bigint,session_id text NOT NULL DEFAULT 'session-bob',error_code text,unknown_reviewed boolean NOT NULL DEFAULT false,notice_open boolean NOT NULL DEFAULT false,finished_at bigint,PRIMARY KEY(workspace_id,command_id)); CREATE TABLE zuse_rust_account_event_outbox(owner_id text NOT NULL,kind text NOT NULL,resource_id text NOT NULL,workspace_id text,payload jsonb NOT NULL,created_at bigint NOT NULL)")
        .execute(&f.pool).await.unwrap();
    f.exec("UPDATE zuse_rust_allocations SET phase='launching',machine_id='machine-1' WHERE workspace_id=$1 AND operation_id=$2").await;
    let disk: String = sqlx::query_scalar(
        "SELECT storage_incarnation_id FROM zuse_rust_allocations WHERE operation_id=$1",
    )
    .bind(&f.op)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    let prepared = json!({
        "runtimeRpcProtocol":zuse_protocol::cloud_gateway::RUST_RPC,
        "rustFastStartVersion":1,"startupBindingVersion":2,
        "runtimeCredentialKeyThumbprint":"credential-key","runtimeSigningKeyThumbprint":"signing-key",
        "runtimeBootstrapReceipt":{"workspaceId":f.id,"generation":1,"gatewayEpoch":1},
        "rustStorageEnrollment":{"enrollmentId":"enrollment","phase":"prepared","generation":1,
            "sourceSandboxId":"machine-1","storageIncarnationId":disk,
            "credentialKeyThumbprint":"credential-key","signingKeyThumbprint":"signing-key",
            "capabilities":[zuse_protocol::cloud_lifecycle::CAPABILITY]}
    });
    sqlx::query("UPDATE api_cloud_workspaces SET state='paused',desired_state='paused',status_code='paused',runtime_state='offline',provider_sandbox_id='machine-1',runtime_credential_hash='live',request_config=request_config||$2 WHERE workspace_id=$1")
        .bind(&f.id).bind(prepared).execute(&f.pool).await.unwrap();
    // Archive's check under its lock: nothing to capture yet.
    assert!(super::super::lifecycle::nothing_to_capture(&f.row().await));
    // In the gap after that lock is released, the runtime's first gateway
    // upgrade commits its storage (as the commit writer does).
    f.exec(&format!("UPDATE api_cloud_workspaces SET request_config=jsonb_set(jsonb_set(request_config,'{{rustStorageEnrollment,phase}}','\"committed\"'),'{{rustStorageEnrollment,committedAt}}',to_jsonb({}::bigint)) WHERE workspace_id=$1", clock_ms())).await;
    let before = f.row().await;
    // The retirement then takes its lock, re-checks and refuses.
    let refused = f
        .control
        .retire_workspace(
            &f.id,
            &actor(),
            Some("archive-raced"),
            clock_ms(),
            super::super::deletion::Retire::Archive,
            false,
        )
        .await
        .err()
        .expect("a computer with committed storage was retired");
    assert_eq!(refused.code, super::super::deletion::ARCHIVE_STATE_CHANGED);
    let after = f.row().await;
    assert_eq!(after["state"], before["state"]);
    assert_eq!(after["provider_sandbox_id"], "machine-1");
    assert!(after["request_config"]["rustDeleteOperation"].is_null());
    let deletions: i64 =
        sqlx::query_scalar("SELECT count(*) FROM zuse_rust_deletions WHERE workspace_id=$1")
            .bind(&f.id)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(deletions, 0, "no deletion job was queued");
    // The Archive request itself now takes the normal capture path rather
    // than retiring the machine (the internal retry after the refusal
    // re-enters here).
    let archived = f
        .control
        .lifecycle_action(
            &f.id,
            &actor(),
            zuse_protocol::cloud_lifecycle::Action::Archive,
            Some("archive-after-commit"),
            clock_ms(),
        )
        .await;
    // That path captures a paused computer from the pause that left it
    // paused; this fixture recorded none, so it stops there, but it never
    // retires the machine.
    assert_eq!(
        archived.err().map(|e| e.code),
        Some("cloud_lifecycle_operation_missing")
    );
    let row = f.row().await;
    assert!(row["request_config"]["rustDeleteOperation"].is_null());
    assert_eq!(row["provider_sandbox_id"], "machine-1");
    let deletions: i64 =
        sqlx::query_scalar("SELECT count(*) FROM zuse_rust_deletions WHERE workspace_id=$1")
            .bind(&f.id)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(deletions, 0, "Archive retired a computer with state");
    f.close().await;
}

/// A computer whose storage committed once is never retired by Archive as
/// "nothing to capture", and Pause of a never-set-up computer names the real
/// reason instead of asking for an update.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn lifecycle_refusals_say_what_is_actually_wrong() {
    let f = Fixture::new(false).await;
    f.exec("UPDATE zuse_rust_allocations SET phase='launching',machine_id='machine-1' WHERE workspace_id=$1 AND operation_id=$2").await;
    sqlx::query("UPDATE api_cloud_workspaces SET state='setup',status_code='runtime-authenticating',provider_sandbox_id='machine-1',request_config=request_config||jsonb_build_object('runtimeRpcProtocol',$2::text,'rustStorageEnrollment',jsonb_build_object('phase','prepared')) WHERE workspace_id=$1")
        .bind(&f.id).bind(zuse_protocol::cloud_gateway::RUST_RPC).execute(&f.pool).await.unwrap();
    let pause = f
        .control
        .lifecycle_action(
            &f.id,
            &actor(),
            zuse_protocol::cloud_lifecycle::Action::Pause,
            Some("pause-never-set-up"),
            clock_ms(),
        )
        .await
        .err()
        .unwrap();
    assert_eq!(pause.code, "cloud_computer_setup_incomplete");
    // Once committed (a later generation not yet re-enrolled), the disk may
    // hold work: Archive must not take the nothing-to-capture path.
    f.exec("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{rustStorageEnrollment}','{\"phase\":\"committed\",\"committedAt\":1,\"generation\":0}'::jsonb) WHERE workspace_id=$1").await;
    let _ = f
        .control
        .lifecycle_action(
            &f.id,
            &actor(),
            zuse_protocol::cloud_lifecycle::Action::Archive,
            Some("archive-committed-once"),
            clock_ms(),
        )
        .await;
    let deletions: i64 =
        sqlx::query_scalar("SELECT count(*) FROM zuse_rust_deletions WHERE workspace_id=$1")
            .bind(&f.id)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(
        deletions, 0,
        "a computer that committed storage was retired without capture"
    );
    f.close().await;
}
