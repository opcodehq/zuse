//! A computer in controller mode, against PostgreSQL and a machine that can
//! lose answers: who acts on it, and what the machine is asked for.
use super::*;
mod operations;
mod recording;
use crate::{
    computer::{MARKER, Mode, Scope, Switch},
    providers::{
        ExecResult, Machine, ProviderError,
        contract::{Allocation, OperationState, Provider, ProviderOperation},
    },
};
use serde_json::json;
use sqlx::PgPool;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering::SeqCst},
};
use zuse_protocol::cloud_computers::ProviderId;

struct Box1 {
    state: Mutex<MachineState>,
    sleeps: AtomicUsize,
    wakes: AtomicUsize,
    launches: AtomicUsize,
    deletes: AtomicUsize,
    /// The next wake happens, and its answer is lost.
    lose_wake: AtomicBool,
    launch_exit: AtomicI32,
    /// What its supervisor says when it is asked.
    facts: Mutex<Option<Value>>,
}
use crate::providers::MachineState;
#[async_trait::async_trait]
impl Provider for Box1 {
    fn id(&self) -> ProviderId {
        ProviderId::Boxd
    }
    async fn inspect(&self, id: &str) -> Result<Option<Machine>, ProviderError> {
        if self.deletes.load(SeqCst) > 0 {
            return Ok(None);
        }
        Ok(Some(Machine {
            id: id.into(),
            name: id.into(),
            state: self.state.lock().unwrap().clone(),
            vcpu: None,
            memory_bytes: None,
        }))
    }
    async fn find_allocation(&self, _: &str) -> Result<Option<Machine>, ProviderError> {
        unreachable!()
    }
    async fn allocate(&self, _: &Allocation<'_>) -> Result<Machine, ProviderError> {
        unreachable!()
    }
    async fn sleep(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        self.sleeps.fetch_add(1, SeqCst);
        *self.state.lock().unwrap() = MachineState::Stopped;
        Ok(done(id, DesiredState::Sleeping))
    }
    async fn resume(&self, id: &str, _: u32) -> Result<ProviderOperation, ProviderError> {
        self.wakes.fetch_add(1, SeqCst);
        *self.state.lock().unwrap() = MachineState::Running;
        if self.lose_wake.swap(false, SeqCst) {
            return Err(ProviderError::OutcomeUnknown);
        }
        Ok(done(id, DesiredState::Running))
    }
    async fn delete(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        self.deletes.fetch_add(1, SeqCst);
        Ok(done(id, DesiredState::Deleted))
    }
    async fn operation(&self, o: &ProviderOperation) -> Result<OperationState, ProviderError> {
        // Without its id it cannot say what became of an operation.
        if o.operation_id.is_none() {
            return Err(ProviderError::InvalidResponse);
        }
        Ok(OperationState::Completed)
    }
    async fn execute(&self, _: &str, command: &str) -> Result<ExecResult, ProviderError> {
        if command.contains("\"facts\"") {
            let facts = self.facts.lock().unwrap().clone();
            return Ok(ExecResult {
                stdout: facts.map_or(vec![], |facts| facts.to_string().into_bytes()),
                stderr: vec![],
                exit_code: 0,
            });
        }
        self.launches.fetch_add(1, SeqCst);
        Ok(ExecResult {
            stdout: vec![],
            stderr: vec![],
            exit_code: self.launch_exit.load(SeqCst),
        })
    }
    async fn upload(&self, _: &str, _: &str, _: &[u8]) -> Result<(), ProviderError> {
        // A backup begins, and gets no further here.
        Err(ProviderError::Unavailable)
    }
}
use crate::providers::contract::DesiredState;
fn done(id: &str, desired: DesiredState) -> ProviderOperation {
    ProviderOperation {
        resource_id: id.into(),
        operation_id: Some("asked".into()),
        desired,
    }
}
#[async_trait::async_trait]
impl Adapters for Arc<Box1> {
    async fn adapter(
        &self,
        _: &RuntimeControl,
        _: &jobs::Job,
    ) -> Result<provider::RuntimeProvider, ApiError> {
        Ok(provider::RuntimeProvider::new(
            self.clone(),
            "default".into(),
        ))
    }
    async fn guest(
        &self,
        _: &RuntimeControl,
        _: &str,
    ) -> Result<provider::RuntimeProvider, ApiError> {
        Ok(provider::RuntimeProvider::new(
            self.clone(),
            "default".into(),
        ))
    }
}

struct World {
    admin: PgPool,
    pool: PgPool,
    schema: String,
    runtime: RuntimeControl,
    controller: Controller,
    machine: Arc<Box1>,
}
const TABLES: &str = "CREATE TABLE zuse_rust_task_command_execution(workspace_id text NOT NULL,command_id text NOT NULL,session_id text NOT NULL DEFAULT 's',state text NOT NULL,updated_at bigint NOT NULL,runtime_generation bigint,created_at bigint NOT NULL DEFAULT 0,usage_started_at bigint,error_code text,unknown_reviewed boolean NOT NULL DEFAULT false,PRIMARY KEY(workspace_id,command_id)); CREATE TABLE zuse_rust_runtime_updates(workspace_id text PRIMARY KEY,target_sha256 text NOT NULL,update_id text NOT NULL DEFAULT 'update-1'); CREATE TABLE zuse_rust_update_swaps(workspace_id text PRIMARY KEY,token text NOT NULL,expires_at bigint NOT NULL)";
impl World {
    /// A computer that works on a base whose supervisor speaks the contract,
    /// and whose last message was `quiet` ago.
    async fn new(quiet: i64) -> Self {
        let (admin, pool, schema, runtime, now, mut config) = recreation::tests::fixture().await;
        for sql in [TABLES, crate::computer::MIGRATION] {
            sqlx::raw_sql(sql).execute(&pool).await.unwrap();
        }
        sqlx::query("INSERT INTO api_cloud_billing_periods VALUES('period','user-bob','polar',NULL,'manual','USD',$1,$2,1000,1000,500,500,$1)").bind(now-1000).bind(now+86400000).execute(&pool).await.unwrap();
        config["rustStorageEnrollment"]["capabilities"]
            .as_array_mut()
            .unwrap()
            .push(json!(zuse_protocol::computer_control::CAPABILITY));
        config["runtimeCredentialExpiresAtMs"] = json!(now + 600_000);
        sqlx::query("DELETE FROM api_cloud_workspace_launch_intents")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE api_cloud_workspaces SET state='ready',desired_state='ready',status_code='ready',runtime_state='online',provider='boxd',provider_sandbox_id='machine-bob',request_config=$1,last_activity_at=$2,next_action_at=0 WHERE workspace_id='ws-bob'")
            .bind(&config).bind(now-quiet).execute(&pool).await.unwrap();
        sqlx::query("DELETE FROM api_cloud_workspaces WHERE workspace_id<>'ws-bob'")
            .execute(&pool)
            .await
            .unwrap();
        let controller = runtime.computer_controller();
        controller.set_switch(Switch::On, now).await.unwrap();
        Self {
            admin,
            pool,
            schema,
            runtime,
            controller,
            machine: Arc::new(Box1 {
                state: Mutex::new(MachineState::Running),
                sleeps: AtomicUsize::new(0),
                wakes: AtomicUsize::new(0),
                launches: AtomicUsize::new(0),
                deletes: AtomicUsize::new(0),
                lose_wake: AtomicBool::new(false),
                launch_exit: AtomicI32::new(0),
                facts: Mutex::new(None),
            }),
        }
    }
    async fn mode(&self, mode: Mode) {
        let one = Scope::Workspace("ws-bob".into());
        self.controller
            .set_mode(&one, Some(mode), clock())
            .await
            .unwrap();
        self.controller.apply_rollout(clock()).await.unwrap();
    }
    async fn run(&self, sql: &str) {
        sqlx::raw_sql(sql).execute(&self.pool).await.unwrap();
    }
    /// Takes turns, each at once, until two in a row change nothing: one may
    /// only have looked after a rebuild before the job behind it.
    async fn turns(&self) {
        let mut quiet = 0;
        for _ in 0..16 {
            let before = self.rows().await;
            self.run("UPDATE zuse_rust_computers SET due_at=0,lease_token=NULL,lease_expires_at=NULL; UPDATE zuse_rust_jobs SET due_at=0 WHERE state='pending'").await;
            assert!(
                self.runtime
                    .controller_once(&self.controller, &self.machine, clock)
                    .await
                    .unwrap()
            );
            quiet = if self.rows().await == before {
                quiet + 1
            } else {
                0
            };
            if quiet == 2 {
                return;
            }
        }
    }
    /// What the older workers would do in one round of the worker's loop.
    async fn older_round(&self) {
        self.run("UPDATE zuse_rust_jobs SET due_at=0 WHERE state='pending'")
            .await;
        let adapter = provider::RuntimeProvider::new(self.machine.clone(), "default".into());
        let r = &self.runtime;
        let _ = r.idle_sleep_once(clock()).await.unwrap();
        r.settle_stale_lifecycle(clock()).await.unwrap();
        r.recreation_once(clock()).await.unwrap();
        r.runtime_repair_once(&adapter, clock()).await.unwrap();
        // A backup that starts gets no further with this machine.
        let _ = r.recovery_once(&adapter, clock()).await;
        let _ = r.lifecycle_once(&adapter, clock()).await.unwrap();
        let _ = r.delete_once(&adapter, clock()).await.unwrap();
    }
    async fn row(&self) -> Value {
        sqlx::query_scalar("SELECT to_jsonb(w) FROM api_cloud_workspaces w")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
    /// Everything that says what is being done, without the times.
    async fn rows(&self) -> Value {
        sqlx::query_scalar("SELECT jsonb_build_array((SELECT jsonb_agg(jsonb_build_array(state,desired_state,status_code,request_config)) FROM api_cloud_workspaces),(SELECT jsonb_agg(jsonb_build_array(operation_id,phase,provider_effects) ORDER BY operation_id) FROM zuse_rust_lifecycle_operations),(SELECT jsonb_agg(jsonb_build_array(job_id,state) ORDER BY job_id) FROM zuse_rust_jobs))")
            .fetch_one(&self.pool).await.unwrap()
    }
    /// What stands in the way, for the message of a failed test.
    async fn why(&self) -> Value {
        let jobs: Value = sqlx::query_scalar("SELECT jsonb_agg(jsonb_build_array(kind,state,attempts,due_at,last_error_code)) FROM zuse_rust_jobs")
            .fetch_one(&self.pool).await.unwrap();
        let computer: Value = sqlx::query_scalar("SELECT to_jsonb(c) FROM zuse_rust_computers c")
            .fetch_one(&self.pool)
            .await
            .unwrap();
        let rebuilds: Option<Value> = sqlx::query_scalar(
            "SELECT jsonb_agg(jsonb_build_array(phase,error_code,due_at)) FROM zuse_rust_computer_recreations",
        )
        .fetch_one(&self.pool)
        .await
        .unwrap();
        json!([
            jobs,
            rebuilds,
            self.row().await["state"],
            self.row().await["status_code"],
            computer
        ])
    }
    /// The guest answers the operation in progress.
    async fn guest(&self, phase: &str) {
        let (state, runtime) = if phase == "ready" {
            ("ready", "online")
        } else {
            ("pausing", "offline")
        };
        sqlx::query("UPDATE zuse_rust_lifecycle_operations o SET phase=$1,updated_at=$2 FROM api_cloud_workspaces w WHERE o.operation_id=w.request_config#>>'{rustLifecycleOperation,id}'")
            .bind(phase).bind(clock()).execute(&self.pool).await.unwrap();
        sqlx::query("UPDATE api_cloud_workspaces SET state=$2,runtime_state=$3,status_code=$2,revision=revision+1,request_config=jsonb_set(request_config,'{rustLifecycleOperation,phase}',to_jsonb($1::text))")
            .bind(phase).bind(state).bind(runtime).execute(&self.pool).await.unwrap();
    }
    /// A message for the paused computer, as the API admits it.
    async fn message(&self, key: &str) {
        let mut tx = self.pool.begin().await.unwrap();
        let (row, _, _) = locked_workspace(&mut tx, "ws-bob").await.unwrap();
        self.runtime
            .start_task_wake_tx(&mut tx, &row, key, clock())
            .await
            .unwrap();
        sqlx::query("INSERT INTO zuse_rust_task_command_execution(workspace_id,command_id,state,created_at,updated_at) VALUES('ws-bob',$1,'queued',$2,$2)")
            .bind(key).bind(clock()).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
    }
    fn asked(&self) -> (usize, usize) {
        (
            self.machine.sleeps.load(SeqCst),
            self.machine.wakes.load(SeqCst),
        )
    }
    async fn asleep(&self) {
        self.turns().await;
        self.guest("quiesced").await;
        self.turns().await;
        assert_eq!(self.row().await["state"], "paused");
    }
    async fn close(self) {
        self.pool.close().await;
        sqlx::query(&format!("DROP SCHEMA {} CASCADE", self.schema))
            .execute(&self.admin)
            .await
            .unwrap();
    }
}
fn clock() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
const HOUR: i64 = 60 * 60_000;

#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn a_computer_is_slept_and_woken_by_the_controller_alone() {
    let w = World::new(2 * HOUR).await;
    w.mode(Mode::Controller).await;
    assert_eq!(w.row().await["request_config"][MARKER], true);
    let before = w.rows().await;
    w.older_round().await;
    assert_eq!(w.rows().await, before, "the older code acted on it");
    // It is idle: its runtime is asked first, then the machine, once each.
    w.turns().await;
    let row = w.row().await;
    assert_eq!((&row["state"], w.asked()), (&json!("pausing"), (0, 0)));
    w.older_round().await;
    assert_eq!(w.asked(), (0, 0));
    w.guest("quiesced").await;
    w.older_round().await;
    assert_eq!(
        w.asked(),
        (0, 0),
        "the older worker carried on its operation"
    );
    w.turns().await;
    assert_eq!(
        (&w.row().await["state"], w.asked()),
        (&json!("paused"), (1, 0))
    );

    w.message("first").await;
    w.older_round().await;
    assert_eq!(w.asked(), (1, 0));
    w.turns().await;
    assert_eq!(w.asked(), (1, 1));
    assert!(w.machine.launches.load(SeqCst) >= 1);
    w.guest("ready").await;
    w.run("UPDATE zuse_rust_task_command_execution SET state='completed'")
        .await;
    w.turns().await;
    let row = w.row().await;
    assert_eq!((&row["state"], w.asked()), (&json!("ready"), (1, 1)));
    w.close().await;
}

#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn a_computer_moves_back_in_the_middle_of_a_wake() {
    let w = World::new(2 * HOUR).await;
    w.mode(Mode::Controller).await;
    w.asleep().await;
    w.message("one").await;
    // The kill switch, while the wake waits for its machine.
    w.controller
        .throw_switch(Switch::Off, clock, std::time::Duration::ZERO)
        .await
        .unwrap();
    assert!(w.row().await["request_config"][MARKER].is_null());
    w.run("UPDATE zuse_rust_computers SET due_at=0").await;
    assert!(
        !w.runtime
            .controller_once(&w.controller, &w.machine, clock)
            .await
            .unwrap()
    );
    w.older_round().await;
    w.older_round().await;
    assert_eq!(w.asked(), (1, 1), "the older code finishes the same wake");
    w.guest("ready").await;
    w.older_round().await;
    assert_eq!(w.row().await["state"], "ready");
    w.close().await;
}

#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn a_turn_that_lost_its_computer_changes_nothing() {
    let w = World::new(2 * HOUR).await;
    w.mode(Mode::Controller).await;
    w.run("UPDATE zuse_rust_computers SET due_at=0").await;
    let turn = w.controller.take(clock()).await.unwrap().unwrap();
    assert!(matches!(turn.hand, Hand::Sleep(None)));
    let before = w.rows().await;
    // Another worker took it over: a later epoch.
    w.run("UPDATE zuse_rust_computers SET epoch=epoch+1,lease_token='theirs'")
        .await;
    assert_eq!(
        w.runtime
            .change_operation(&w.controller, &turn, clock())
            .await
            .unwrap(),
        Outcome::Void
    );
    assert_eq!(w.rows().await, before);
    assert!(
        !w.controller
            .finish(turn, Outcome::Moved, clock())
            .await
            .unwrap()
    );

    // The same when a message arrives between the decision and the act.
    w.run("UPDATE zuse_rust_computers SET due_at=0,lease_token=NULL,lease_expires_at=NULL")
        .await;
    let turn = w.controller.take(clock()).await.unwrap().unwrap();
    sqlx::query("UPDATE api_cloud_workspaces SET last_activity_at=$1")
        .bind(clock())
        .execute(&w.pool)
        .await
        .unwrap();
    assert_eq!(
        w.runtime
            .change_operation(&w.controller, &turn, clock())
            .await
            .unwrap(),
        Outcome::Void
    );
    assert_eq!(w.row().await["state"], "ready");
    w.close().await;
}

#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn a_wake_whose_answer_was_lost_is_not_asked_for_again_until_it_was_looked_at() {
    let w = World::new(2 * HOUR).await;
    w.mode(Mode::Controller).await;
    w.asleep().await;
    w.machine.lose_wake.store(true, SeqCst);
    w.message("one").await;
    w.turns().await;
    w.turns().await;
    assert_eq!(w.asked(), (1, 1));
    // The call has had its time to land. The machine turns out to run.
    w.run("UPDATE zuse_rust_computers SET step=jsonb_set(step,'{startedAt}',to_jsonb((step->>'startedAt')::bigint-100000))").await;
    w.turns().await;
    w.run("UPDATE zuse_rust_computers SET failure=jsonb_set(failure,'{at}','0')")
        .await;
    w.turns().await;
    assert_eq!(w.asked(), (1, 1), "woken twice");
    assert!(w.machine.launches.load(SeqCst) >= 1);
    w.close().await;
}

#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn a_computer_that_does_not_come_up_is_put_to_sleep_and_tried_for_the_next_message() {
    let w = World::new(2 * HOUR).await;
    w.mode(Mode::Controller).await;
    w.asleep().await;
    w.machine.launch_exit.store(3, SeqCst);
    w.message("one").await;
    w.turns().await;
    let launches = w.machine.launches.load(SeqCst);
    assert!(launches >= 1);
    // Eleven minutes of it.
    w.run("UPDATE zuse_rust_computers SET observed=jsonb_set(observed,'{unmetSince}',to_jsonb((observed->>'unmetSince')::bigint-660000)); UPDATE zuse_rust_task_command_execution SET state='failed'").await;
    w.turns().await;
    // How often the wake failed does not delay the sleep.
    let row = w.row().await;
    assert_eq!(
        (&row["state"], &row["status_code"]),
        (&json!("paused"), &json!("cloud_retained_provider_failed"))
    );
    assert_eq!(w.asked(), (2, 1));
    // It stays down by itself.
    w.turns().await;
    assert_eq!(w.asked(), (2, 1));
    w.machine.launch_exit.store(0, SeqCst);
    w.message("two").await;
    w.turns().await;
    assert_eq!(w.asked(), (2, 2));
    w.close().await;
}

#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn an_older_supervisor_leaves_its_computer_with_the_older_code() {
    let w = World::new(2 * HOUR).await;
    w.run("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{rustStorageEnrollment,capabilities}',(request_config#>'{rustStorageEnrollment,capabilities}')-'rust-computer-controller-v1')").await;
    w.mode(Mode::Controller).await;
    assert!(w.row().await["request_config"][MARKER].is_null());
    let report = w.controller.report(0).await.unwrap();
    assert_eq!(report.modes, [("shadow".to_owned(), 1)]);
    assert_eq!(report.waiting_for_new_base, 1);
    assert!(
        !w.runtime
            .controller_once(&w.controller, &w.machine, clock)
            .await
            .unwrap()
    );
    w.close().await;
}

struct Bucket;
#[async_trait::async_trait]
impl crate::objects::Objects for Bucket {
    async fn get(&self, _: &str) -> Result<Option<Vec<u8>>, ApiError> {
        Ok(None)
    }
    async fn put(&self, _: &str, _: &[u8]) -> Result<(), ApiError> {
        Ok(())
    }
    fn supports_purge(&self) -> bool {
        true
    }
    async fn purge_prefix(&self, _: &str) -> Result<bool, ApiError> {
        Ok(true)
    }
}
fn bob() -> crate::access::Access {
    crate::access::Access {
        actor: crate::auth::Principal {
            account_id: "user-bob".into(),
        },
        scope: crate::access::Scope::Personal,
        owner_id: "user-bob".into(),
        membership: None,
    }
}

/// Delete, from the owner's click to the tombstone, without the older worker.
#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn a_delete_is_carried_out_by_the_controller_alone() {
    let mut w = World::new(0).await;
    w.run(deletion::MIGRATION).await;
    w.run(allocation::MIGRATION).await;
    w.run("CREATE TABLE IF NOT EXISTS api_machines(machine_id text,state text)")
        .await;
    w.runtime.transcript_objects = Some(Arc::new(Bucket));
    w.mode(Mode::Controller).await;
    w.runtime
        .delete_workspace("ws-bob", &bob(), None, clock())
        .await
        .unwrap();
    let before = w.rows().await;
    w.older_round().await;
    assert_eq!(w.rows().await, before);
    assert_eq!(
        w.machine.deletes.load(SeqCst),
        0,
        "deleted by the older code"
    );
    w.turns().await;
    assert_eq!(w.row().await["state"], "deleted", "{:#}", w.why().await);
    assert_eq!((w.machine.deletes.load(SeqCst), w.asked()), (1, (0, 0)));
    // And stays so.
    w.turns().await;
    assert_eq!(w.machine.deletes.load(SeqCst), 1);
    w.close().await;
}

/// An archived computer keeps its machine asleep until its retention ends;
/// then its backup begins, once.
#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn an_archived_computer_is_backed_up_when_its_retention_ends() {
    let w = World::new(2 * HOUR).await;
    w.run("ALTER TABLE api_cloud_workspaces ADD COLUMN IF NOT EXISTS machine_delete_due_at bigint")
        .await;
    w.mode(Mode::Controller).await;
    w.asleep().await;
    let backups = async || -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM zuse_rust_recovery_operations")
            .fetch_one(&w.pool)
            .await
            .unwrap()
    };
    let archived = async |due: i64| {
        sqlx::query("UPDATE api_cloud_workspaces SET state='archived',desired_state='archived',archive_requested_at=$1-1000,archive_delete_at=$1,machine_delete_due_at=$1,revision=revision+1")
            .bind(due).execute(&w.pool).await.unwrap();
    };
    // Even when it could not be woken before: that wish is over.
    w.run("UPDATE zuse_rust_computers SET desired_presence='asleep',failure=jsonb_build_object('cause','provider-unavailable','count',9,'firstAt',1,'at',(extract(epoch FROM clock_timestamp())*1000)::bigint,'repaired',false,'givenUp',true)")
        .await;
    archived(clock() + HOUR).await;
    w.turns().await;
    assert_eq!((backups().await, w.asked()), (0, (1, 0)));
    archived(clock() - 1_000).await;
    w.older_round().await;
    assert_eq!(backups().await, 0, "backed up by the older code");
    w.turns().await;
    assert_eq!(backups().await, 1);
    assert_eq!(
        w.machine.deletes.load(SeqCst),
        0,
        "removed before its backup"
    );
    w.close().await;
}

/// A rebuild and a repair run their own phases. Only the controller moves
/// them on, and a computer goes back to the older code in the middle of one.
#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn a_rebuild_goes_on_under_whoever_runs_the_computer() {
    let w = World::new(0).await;
    w.mode(Mode::Controller).await;
    let phase = async || -> String {
        sqlx::query_scalar("SELECT phase FROM zuse_rust_computer_recreations")
            .fetch_one(&w.pool)
            .await
            .unwrap()
    };
    let key = uuid::Uuid::new_v4().to_string();
    w.runtime
        .recreate_computer("ws-bob", &bob(), &key, None, clock())
        .await
        .unwrap();
    w.turns().await;
    assert_eq!((phase().await.as_str(), w.asked()), ("quiescing", (0, 0)));
    w.guest("quiesced").await;
    let before = w.rows().await;
    w.run("UPDATE zuse_rust_computer_recreations SET due_at=0")
        .await;
    w.older_round().await;
    assert_eq!(w.rows().await, before);
    for _ in 0..4 {
        w.run("UPDATE zuse_rust_computer_recreations SET due_at=0")
            .await;
        w.turns().await;
    }
    assert_eq!(
        w.asked().0,
        1,
        "asleep before its backup: {:#}",
        w.why().await
    );
    assert_eq!(phase().await, "capturing");
    w.controller
        .throw_switch(Switch::Off, clock, std::time::Duration::ZERO)
        .await
        .unwrap();
    // The backup's job is tried again, now by the older worker.
    let tried = async || -> i64 {
        sqlx::query_scalar(
            "SELECT sum(attempts)::bigint FROM zuse_rust_jobs WHERE kind='workspace-recovery'",
        )
        .fetch_one(&w.pool)
        .await
        .unwrap()
    };
    let before = tried().await;
    w.older_round().await;
    assert!(
        tried().await > before,
        "nobody goes on with it: {:#}",
        w.why().await
    );
    w.close().await;
}

#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn a_repair_goes_on_under_whoever_runs_the_computer() {
    let w = World::new(0).await;
    w.run(include_str!("../../../migrations/0021_runtime_repairs.sql"))
        .await;
    w.run("UPDATE api_cloud_workspaces SET request_config=request_config||'{\"rustRuntimeRepairVersion\":1,\"rustRuntimeSupervisorVersion\":1}'").await;
    w.mode(Mode::Controller).await;
    let mut tx = w.pool.begin().await.unwrap();
    let (row, generation, _) = locked_workspace(&mut tx, "ws-bob").await.unwrap();
    w.runtime
        .start_runtime_repair_tx(&mut tx, &row, generation, "user-bob", "again", clock())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    // Waiting for the guest gives the job back, with a new time.
    let taken = async || -> bool {
        let due: i64 = sqlx::query_scalar(
            "SELECT due_at FROM zuse_rust_jobs WHERE kind='workspace-runtime-repair'",
        )
        .fetch_one(&w.pool)
        .await
        .unwrap();
        w.run("UPDATE zuse_rust_jobs SET due_at=0 WHERE state='pending'")
            .await;
        due > 0
    };
    taken().await;
    w.older_round().await;
    assert!(!taken().await, "taken by the older worker");
    w.run("UPDATE zuse_rust_computers SET due_at=0").await;
    assert!(
        w.runtime
            .controller_once(&w.controller, &w.machine, clock)
            .await
            .unwrap()
    );
    assert!(taken().await, "{:#}", w.why().await);
    // It was neither idled nor woken around the repair.
    assert_eq!(w.asked(), (0, 0));
    w.controller
        .throw_switch(Switch::Off, clock, std::time::Duration::ZERO)
        .await
        .unwrap();
    let _ = w
        .runtime
        .runtime_repair_once(
            &provider::RuntimeProvider::new(w.machine.clone(), "default".into()),
            clock(),
        )
        .await;
    assert!(taken().await, "nobody goes on with it");
    w.close().await;
}

/// The swap lease carries the server's decision about a failed start, only for
/// a computer the controller runs and only when both versions are known.
#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn an_update_carries_its_standing_order_only_where_the_controller_runs() {
    use zuse_protocol::computer_control::{Command, RestoreTrigger};
    let w = World::new(0).await;
    let (old, new) = ("a".repeat(64), "b".repeat(64));
    w.run(&format!("INSERT INTO zuse_rust_runtime_updates VALUES('ws-bob','{new}','update-1'); UPDATE api_cloud_workspaces SET request_config=request_config||jsonb_build_object('runtimeRelease',jsonb_build_object('sha256','{old}'))")).await;
    let order = async || {
        let row = w.row().await;
        let mut tx = w.pool.begin().await.unwrap();
        RuntimeControl::standing_order(&mut tx, "ws-bob", &row)
            .await
            .unwrap()
    };
    assert!(order().await.is_none());
    w.mode(Mode::Controller).await;
    let frame = order().await.unwrap();
    assert_eq!(
        (frame.step_id.as_str(), frame.epoch >= 1),
        ("update-1", true)
    );
    let Command::Swap {
        to,
        order: standing,
    } = &frame.command
    else {
        panic!("not a swap: {frame:?}")
    };
    assert_eq!((to, &standing.previous), (&new, &old));
    assert_eq!(standing.restore_on.len(), 4);
    assert!(standing.restore_on.contains(&RestoreTrigger::CannotExec));
    // Nothing to go back to, or already there: the runtime's own rollback.
    w.run("UPDATE zuse_rust_runtime_updates SET target_sha256=repeat('a',64)")
        .await;
    assert!(order().await.is_none());
    w.run("UPDATE zuse_rust_runtime_updates SET target_sha256=repeat('b',64); UPDATE api_cloud_workspaces SET request_config=request_config-'runtimeRelease'-'initialRuntimeBootstrap'").await;
    assert!(order().await.is_none());
    w.mode(Mode::Legacy).await;
    assert!(order().await.is_none());
    w.close().await;
}

/// The same rows the older code's own guard uses: nothing may keep a
/// computer awake for ever, and nothing may stop a working one.
#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn no_stuck_computer_stays_awake_in_controller_mode() {
    use lifecycle::backstop::tests::{Expect, control, matrix, reset, slept};
    const T0: i64 = 1_000_000;
    fn late() -> i64 {
        T0 + 3 * HOUR
    }
    let w = World::new(0).await;
    w.run("DELETE FROM zuse_rust_control_owners; INSERT INTO zuse_rust_control_owners VALUES('workspace','ws-bob','rust',2,0); DELETE FROM api_cloud_workspace_launch_intents").await;
    let runtime = control(w.pool.clone());
    let controller = runtime.computer_controller();
    let mut wrong = vec![];
    for case in matrix() {
        reset(&w.pool, &case).await;
        w.run(&format!("UPDATE api_cloud_workspaces SET request_config=request_config||'{{\"{MARKER}\":true}}'; DELETE FROM zuse_rust_computers; INSERT INTO zuse_rust_computers(workspace_id,generation,mode,desired_presence,desired_reason,due_at,created_at,updated_at) VALUES('ws-bob',2,'controller','asleep','rollout',0,0,0)")).await;
        for _ in 0..6 {
            // Time passes between looks, and every limit with it.
            w.run("UPDATE zuse_rust_computers SET due_at=0,failure=CASE WHEN failure IS NULL THEN NULL ELSE failure||'{\"at\":0,\"firstAt\":0}' END,observed=CASE WHEN observed ? 'unmetSince' AND observed->>'unmetSince' IS NOT NULL THEN jsonb_set(observed,'{unmetSince}','0') ELSE observed END,step=CASE WHEN step IS NULL THEN NULL ELSE step||'{\"startedAt\":0,\"deadlineAt\":1}' END; UPDATE zuse_rust_jobs SET due_at=0 WHERE state='pending'").await;
            runtime
                .controller_once(&controller, &w.machine, late)
                .await
                .unwrap();
            if slept(&w.pool).await.is_some() {
                break;
            }
        }
        let asleep = slept(&w.pool).await.is_some();
        // A turn that reported nothing for three hours is not working.
        let held = matches!(case.expect, Expect::Held(_));
        if asleep == held {
            wrong.push(format!("{}: asleep={asleep}, {:?}", case.name, case.expect));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    w.close().await;
}

/// The heartbeats of a turn rewrite its row; the limits count from its start.
#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn work_is_counted_from_when_it_began() {
    let w = World::new(0).await;
    w.mode(Mode::Controller).await;
    let now = clock();
    for (state, field, minutes) in [("running", "turn", 9 * 60), ("queued", "message", 61)] {
        w.run("DELETE FROM zuse_rust_task_command_execution").await;
        sqlx::query("INSERT INTO zuse_rust_task_command_execution(workspace_id,command_id,state,created_at,updated_at) VALUES('ws-bob','one',$1,$2,$3)")
            .bind(state).bind(now - minutes * 60_000).bind(now).execute(&w.pool).await.unwrap();
        sqlx::query("UPDATE api_cloud_workspaces SET last_activity_at=$1")
            .bind(if state == "running" { now } else { 0 })
            .execute(&w.pool)
            .await
            .unwrap();
        w.run("UPDATE zuse_rust_computers SET due_at=0").await;
        let turn = w.controller.take(now).await.unwrap().unwrap();
        assert_eq!(turn.hand, Hand::Sleep(None), "{field}");
        w.controller
            .finish(turn, Outcome::Void, now - 1_000)
            .await
            .unwrap();
    }
    w.close().await;
}

/// The alarm for a computer nobody decides on, whatever keeps them from it.
#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn a_computer_that_cannot_be_read_or_decided_on_is_overdue() {
    let w = World::new(0).await;
    w.mode(Mode::Controller).await;
    let start = clock();
    let late = 5 * 60_000;
    // Its record cannot be read: every try takes the lease anew.
    w.run("UPDATE zuse_rust_computers SET observed='{\"machine\":7}'")
        .await;
    let mut tries = 0;
    for minute in 0..8 {
        tries += i32::from(w.controller.take(start + minute * 61_000).await.is_err());
    }
    assert_eq!(tries, 8);
    assert_eq!(
        w.controller
            .overdue(late, start + 8 * 61_000)
            .await
            .unwrap(),
        1
    );

    // Every decision is void, because its row lost the marker.
    w.run("UPDATE zuse_rust_computers SET observed='{}',lease_token=NULL,lease_expires_at=NULL; UPDATE api_cloud_workspaces SET request_config=request_config-'rustComputerController',revision=revision+1").await;
    let mut decided = 0;
    for tick in 0..200 {
        // Ten times a second.
        let now = start + 10 * 60_000 + tick * 100;
        if let Some(turn) = w.controller.take(now).await.unwrap() {
            assert!(!turn.marked);
            decided += 1;
            w.controller.finish(turn, Outcome::Void, now).await.unwrap();
        }
    }
    assert!((15..=21).contains(&decided), "{decided} times in 20 s");
    assert_eq!(
        w.controller
            .overdue(late, start + 16 * 60_000)
            .await
            .unwrap(),
        1
    );

    // One long call of a worker that is alive is no alarm.
    let now = start + 20 * 60_000;
    w.run("UPDATE zuse_rust_computers SET due_at=0,lease_token=NULL,lease_expires_at=NULL")
        .await;
    let turn = w.controller.take(now).await.unwrap().unwrap();
    for minute in 1..=20 {
        assert!(
            w.controller
                .renew(&turn, now + minute * 30_000)
                .await
                .unwrap()
        );
    }
    assert_eq!(
        w.controller.overdue(late, now + 10 * 60_000).await.unwrap(),
        0
    );
    w.close().await;
}

/// The supervisor has stopped starting a runtime that runs out of memory. The
/// server asks why, stops too, and the computer says so; any other end is
/// repaired.
#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn a_computer_that_keeps_running_out_of_memory_stops_and_says_why() {
    for (memory, answers) in [(true, true), (false, true), (true, false)] {
        let w = World::new(0).await;
        w.run(include_str!("../../../migrations/0021_runtime_repairs.sql"))
            .await;
        w.run("UPDATE api_cloud_workspaces SET request_config=request_config||'{\"rustRuntimeRepairVersion\":1,\"rustRuntimeSupervisorVersion\":1,\"runtimeCredentialExpiresAtMs\":1}'").await;
        w.mode(Mode::Controller).await;
        let now = clock();
        sqlx::query("INSERT INTO zuse_rust_task_command_execution(workspace_id,command_id,state,created_at,updated_at) VALUES('ws-bob','one','running',$1,$1)")
            .bind(now).execute(&w.pool).await.unwrap();
        let generation = w.row().await["request_config"]["runtimeGeneration"].clone();
        *w.machine.facts.lock().unwrap() = answers.then(|| {
            json!({"version":1,"bootNonce":"n","generation":generation,"epoch":0,
                "runtime":{"state":"exited","startsThisBoot":4,"exit":{"signal":9,"outOfMemory":memory}}})
        });
        // First seen to be silent, then for long enough.
        w.run("UPDATE zuse_rust_computers SET due_at=0").await;
        assert!(
            w.runtime
                .controller_once(&w.controller, &w.machine, clock)
                .await
                .unwrap()
        );
        assert_eq!(w.row().await["state"], "ready");
        w.run("UPDATE zuse_rust_computers SET observed=jsonb_set(observed,'{silentSince}',to_jsonb((observed->>'silentSince')::bigint-200000))").await;
        w.turns().await;
        // The wait after a failure, and the sleep.
        w.run("UPDATE zuse_rust_computers SET failure=jsonb_set(failure,'{at}','0') WHERE failure IS NOT NULL").await;
        w.turns().await;
        let row = w.row().await;
        if memory && answers {
            assert_eq!(
                (&row["state"], &row["status_code"], w.asked()),
                (
                    &json!("paused"),
                    &json!("cloud_computer_out_of_memory"),
                    (1, 0)
                ),
                "{:#}",
                w.why().await
            );
            let turn: String =
                sqlx::query_scalar("SELECT state FROM zuse_rust_task_command_execution")
                    .fetch_one(&w.pool)
                    .await
                    .unwrap();
            assert_eq!(turn, "outcome-unknown");
            w.turns().await;
            assert_eq!(w.asked(), (1, 0), "it tried again by itself");
        } else {
            assert!(
                row["request_config"]["rustRuntimeRepair"].is_object(),
                "{:#}",
                w.why().await
            );
        }
        w.close().await;
    }
}

/// A panic ends a task, not the controller; stopping it stops the task too.
#[tokio::test(start_paused = true)]
async fn a_controller_task_that_panics_is_started_again() {
    static STARTS: AtomicUsize = AtomicUsize::new(0);
    let task = tokio::spawn(supervised("test", || async {
        if STARTS.fetch_add(1, SeqCst) < 3 {
            panic!("over one computer");
        }
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            STARTS.fetch_add(100, SeqCst);
        }
    }));
    tokio::time::sleep(Duration::from_secs(20)).await;
    let starts = STARTS.load(SeqCst);
    assert!(starts % 100 == 4 && starts > 100, "{starts}");
    task.abort();
    let _ = task.await;
    let stopped = STARTS.load(SeqCst);
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert_eq!(STARTS.load(SeqCst), stopped);
}

/// A rebuild that waits for a person may leave its machine running.
#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn a_held_computer_whose_machine_runs_is_reported() {
    let w = World::new(3 * HOUR).await;
    w.run("CREATE TABLE IF NOT EXISTS zuse_rust_operator_alerts(kind text,subject text,summary text,details jsonb,first_seen_at bigint,last_seen_at bigint,occurrences int DEFAULT 1,resolved_at bigint,PRIMARY KEY(kind,subject)); UPDATE api_cloud_workspaces SET request_config=request_config||'{\"rustRecreation\":{\"operationId\":\"r\",\"phase\":\"attention-required\"}}'").await;
    w.mode(Mode::Controller).await;
    w.turns().await;
    assert_eq!(w.asked(), (0, 0));
    let open = async |now: i64| -> Vec<String> {
        w.runtime
            .watch_controlled(&w.controller, now)
            .await
            .unwrap();
        sqlx::query_scalar(
            "SELECT kind FROM zuse_rust_operator_alerts WHERE resolved_at IS NULL ORDER BY kind",
        )
        .fetch_all(&w.pool)
        .await
        .unwrap()
    };
    let now = clock();
    assert_eq!(open(now).await, Vec::<String>::new());
    w.run("UPDATE zuse_rust_computers SET due_at=0").await;
    assert_eq!(
        open(now + HOUR + 60_000).await,
        [
            "computer-controller:left-running",
            "computer-controller:overdue"
        ]
    );
    w.run("DELETE FROM zuse_rust_computers").await;
    assert_eq!(open(now + HOUR + 60_000).await, Vec::<String>::new());
    w.close().await;
}

/// Whoever starts an operation on a computer has to leave a controlled one
/// alone, or only carry out a wish or a step of the controller. A new file
/// that starts one fails here until somebody has looked at that.
#[test]
fn every_place_that_starts_an_operation_knows_about_the_controller() {
    const KNOWN: &[(&str, &str)] = &[
        ("lifecycle.rs", "a person's pause or resume; next phases"),
        ("lifecycle/admission_intent.rs", "a message"),
        ("lifecycle/backstop.rs", "skips it in awake.sql"),
        ("lifecycle/idle.rs", "skips it in idle_candidates.sql"),
        ("lifecycle/reconciliation_pause.rs", "asks `controlled`"),
        (
            "lifecycle/task_wake.rs",
            "a message, or the controller's wake",
        ),
        ("recovery.rs", "a person's archive"),
        ("recreation.rs", "a person's rebuild"),
        ("repair.rs", "a person's repair"),
        ("repair/worker.rs", "a job, claimed by whoever runs it"),
        ("restore.rs", "a job, claimed by whoever runs it"),
    ];
    fn walk(at: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(at).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, found);
            } else {
                found.push(path);
            }
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![];
    walk(&root, &mut files);
    let mut starts: Vec<String> = files
        .into_iter()
        .filter(|file| !file.to_str().unwrap().contains("tests"))
        .filter(|file| {
            std::fs::read_to_string(file).is_ok_and(|text| {
                let code = text.split("#[cfg(test)]\nmod tests {").next().unwrap();
                code.contains(concat!("INSERT INTO ", "zuse_rust_lifecycle_operations"))
            })
        })
        .map(|file| {
            let file = file.strip_prefix(&root).unwrap().to_str().unwrap();
            file.trim_start_matches("runtime/").to_owned()
        })
        .collect();
    starts.sort();
    let mut known: Vec<_> = KNOWN.iter().map(|(file, _)| file.to_string()).collect();
    known.sort();
    assert_eq!(starts, known);
}
