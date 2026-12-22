//! A computer in controller mode, against PostgreSQL and a machine that can
//! lose answers: who acts on it, and what the machine is asked for.
use super::*;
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
    /// The next wake happens, and its answer is lost.
    lose_wake: AtomicBool,
    launch_exit: AtomicI32,
}
use crate::providers::MachineState;
#[async_trait::async_trait]
impl Provider for Box1 {
    fn id(&self) -> ProviderId {
        ProviderId::Boxd
    }
    async fn inspect(&self, id: &str) -> Result<Option<Machine>, ProviderError> {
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
    async fn delete(&self, _: &str) -> Result<ProviderOperation, ProviderError> {
        unreachable!()
    }
    async fn operation(&self, o: &ProviderOperation) -> Result<OperationState, ProviderError> {
        // Without its id it cannot say what became of an operation.
        if o.operation_id.is_none() {
            return Err(ProviderError::InvalidResponse);
        }
        Ok(OperationState::Completed)
    }
    async fn execute(&self, _: &str, _: &str) -> Result<ExecResult, ProviderError> {
        self.launches.fetch_add(1, SeqCst);
        Ok(ExecResult {
            stdout: vec![],
            stderr: vec![],
            exit_code: self.launch_exit.load(SeqCst),
        })
    }
    async fn upload(&self, _: &str, _: &str, _: &[u8]) -> Result<(), ProviderError> {
        unreachable!()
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
}

struct World {
    admin: PgPool,
    pool: PgPool,
    schema: String,
    runtime: RuntimeControl,
    controller: Controller,
    machine: Arc<Box1>,
}
const TABLES: &str = "CREATE TABLE zuse_rust_task_command_execution(workspace_id text NOT NULL,command_id text NOT NULL,session_id text NOT NULL DEFAULT 's',state text NOT NULL,updated_at bigint NOT NULL,runtime_generation bigint,error_code text,unknown_reviewed boolean NOT NULL DEFAULT false,PRIMARY KEY(workspace_id,command_id)); CREATE TABLE zuse_rust_runtime_updates(workspace_id text PRIMARY KEY,target_sha256 text NOT NULL,update_id text NOT NULL DEFAULT 'update-1'); CREATE TABLE zuse_rust_update_swaps(workspace_id text PRIMARY KEY,token text NOT NULL,expires_at bigint NOT NULL)";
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
                lose_wake: AtomicBool::new(false),
                launch_exit: AtomicI32::new(0),
            }),
        }
    }
    async fn mode(&self, mode: Mode) {
        let one = Scope::Workspace("ws-bob".into());
        self.controller
            .set_mode(&one, Some(mode), clock())
            .await
            .unwrap();
        self.controller
            .apply_rollout(Switch::On, clock())
            .await
            .unwrap();
    }
    async fn run(&self, sql: &str) {
        sqlx::raw_sql(sql).execute(&self.pool).await.unwrap();
    }
    /// Takes turns, each at once, until none changes anything.
    async fn turns(&self) {
        for _ in 0..12 {
            let before = self.rows().await;
            self.run("UPDATE zuse_rust_computers SET due_at=0; UPDATE zuse_rust_jobs SET due_at=0 WHERE state='pending'").await;
            assert!(
                self.runtime
                    .controller_once(&self.controller, &self.machine, clock)
                    .await
                    .unwrap()
            );
            if self.rows().await == before {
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
        r.recovery_once(&adapter, clock()).await.unwrap();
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
        sqlx::query("INSERT INTO zuse_rust_task_command_execution(workspace_id,command_id,state,updated_at) VALUES('ws-bob',$1,'queued',$2)")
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
        .apply_rollout(Switch::Off, clock())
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
    assert_eq!(w.row().await["state"], "pausing");
    // How often the wake failed does not delay the sleep.
    w.run("UPDATE zuse_rust_computers SET failure=jsonb_set(failure,'{at}',to_jsonb((failure->>'at')::bigint-2000))").await;
    w.turns().await;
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
