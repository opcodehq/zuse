//! One computer, its whole older code, and a provider and guest that answer:
//! every kind of operation runs from its admission to its end, by the older
//! workers or by the controller.
//!
//! Run by the older code, each change of the rows the controller reads is
//! kept: those recordings are what `computer/replay_tests.rs` replays. Run by
//! the controller, the older workers get a turn after each of its turns and
//! must not change anything.
use super::*;
use crate::providers::MachineState;
use sqlx::Row as _;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::atomic::AtomicI64,
};
use zuse_protocol::cloud_lifecycle::{Action, RuntimeRequest};

/// The replayed time all recordings start at.
const BASE: i64 = 1_766_400_000_000;
const CREDENTIAL: &str = "bob-runtime";
const DAY: i64 = 24 * HOUR;
const SNAPSHOT: &str = include_str!("../../../computer/snapshot.sql");
pub(super) fn version(letter: char) -> String {
    letter.to_string().repeat(64)
}

/// Every machine of the provider account, and what it was asked to do. A
/// guest command is answered by what it says, as the image's helpers do.
#[derive(Default)]
pub(super) struct Hardware {
    machines: Mutex<BTreeMap<String, MachineState>>,
    calls: Mutex<Vec<String>>,
    /// What the next runtime launches end with; after them they succeed.
    launches: Mutex<VecDeque<(i32, &'static str)>>,
    /// Every launch ends like this, once the queue is empty.
    pub broken: Mutex<Option<(i32, &'static str)>>,
    unpacked: AtomicBool,
}
impl Hardware {
    fn called(&self, what: &str) {
        self.calls.lock().unwrap().push(what.into());
    }
    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
    pub fn times(&self, what: &str) -> usize {
        self.calls().iter().filter(|call| *call == what).count()
    }
    pub fn state(&self, id: &str) -> Option<MachineState> {
        self.machines.lock().unwrap().get(id).cloned()
    }
    /// How many machines cost money right now.
    pub fn running(&self) -> usize {
        let machines = self.machines.lock().unwrap();
        machines
            .values()
            .filter(|s| **s == MachineState::Running)
            .count()
    }
    fn set(&self, id: &str, state: MachineState) -> Result<(), ProviderError> {
        match self.machines.lock().unwrap().get_mut(id) {
            Some(machine) => *machine = state,
            None => return Err(ProviderError::NotFound),
        }
        Ok(())
    }
    fn answer(&self, id: &str, command: &str) -> (i32, String, &'static str) {
        let good = |text: String| (0, text, "");
        if command.contains("ZUSE_RUNTIME_RETAINED=true") {
            self.called("launch");
            let next = self.launches.lock().unwrap().pop_front();
            let (code, error) = next.or(*self.broken.lock().unwrap()).unwrap_or((0, ""));
            return (code, String::new(), error);
        }
        if command == launch_repair::repair_command() {
            self.called("roll back");
            let (from, to) = (version('b'), version('a'));
            return good(json!({"outcome":"rolled-back","fromSha256":from,"toSha256":to,"fromVersion":"1.1.0","toVersion":"1.0.0"}).to_string());
        }
        if command.contains("runtime-supervisor.py") && command.ends_with(" rpc") {
            let text = command
                .split('\'')
                .find(|part| part.starts_with('{'))
                .unwrap();
            let mut reply: Value = serde_json::from_str(text).unwrap();
            let action = reply["action"].as_str().unwrap().to_owned();
            self.called(&action);
            match action.as_str() {
                "prepare-recreation" => {
                    reply["status"] = json!("prepared");
                    reply["environmentReapply"] = json!(true);
                }
                "repair-start" => reply["phase"] = json!("ready"),
                _ => reply["phase"] = json!("stopped"),
            }
            reply["graceful"] = json!(true);
            return good(reply.to_string());
        }
        if command.contains("launch-rust-recovery") && command.contains("--cancel") {
            return good(String::new());
        }
        if command.contains("launch-rust-recovery") {
            if id == "machine-bob" {
                self.called("capture");
            } else {
                self.called("unpack");
                self.unpacked.store(true, SeqCst);
            }
            return good(String::new());
        }
        if command.contains("echo running; else echo idle") {
            return good("running\n".into());
        }
        if command.contains("/restored") {
            let done = self.unpacked.load(SeqCst);
            return good(
                if done {
                    "workspace_archive_restored\n"
                } else {
                    ""
                }
                .into(),
            );
        }
        self.called("first launch");
        good(String::new())
    }
}
#[async_trait::async_trait]
impl Provider for Hardware {
    fn id(&self) -> ProviderId {
        ProviderId::Boxd
    }
    async fn inspect(&self, id: &str) -> Result<Option<Machine>, ProviderError> {
        Ok(self.state(id).map(|state| Machine {
            id: id.into(),
            name: id.into(),
            state,
            vcpu: None,
            memory_bytes: None,
        }))
    }
    async fn find_allocation(&self, name: &str) -> Result<Option<Machine>, ProviderError> {
        self.inspect(name).await
    }
    async fn allocate(&self, asked: &Allocation<'_>) -> Result<Machine, ProviderError> {
        self.called("create");
        self.machines
            .lock()
            .unwrap()
            .insert(asked.name.into(), MachineState::Running);
        Ok(self.inspect(asked.name).await?.unwrap())
    }
    async fn sleep(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        self.called("sleep");
        self.set(id, MachineState::Stopped)?;
        Ok(done(id, DesiredState::Sleeping))
    }
    async fn resume(&self, id: &str, _: u32) -> Result<ProviderOperation, ProviderError> {
        self.called("wake");
        self.set(id, MachineState::Running)?;
        Ok(done(id, DesiredState::Running))
    }
    async fn delete(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        self.called("delete");
        self.machines.lock().unwrap().remove(id);
        Ok(done(id, DesiredState::Deleted))
    }
    async fn operation(&self, asked: &ProviderOperation) -> Result<OperationState, ProviderError> {
        let machine = self.inspect(&asked.resource_id).await?;
        Ok(crate::providers::contract::observed(
            asked,
            machine.as_ref(),
        ))
    }
    async fn execute(&self, id: &str, command: &str) -> Result<ExecResult, ProviderError> {
        if self.state(id) != Some(MachineState::Running) {
            return Err(ProviderError::Unavailable);
        }
        let (exit_code, stdout, stderr) = self.answer(id, command);
        Ok(ExecResult {
            stdout: stdout.into_bytes(),
            stderr: stderr.as_bytes().to_vec(),
            exit_code,
        })
    }
    async fn upload(&self, _: &str, _: &str, _: &[u8]) -> Result<(), ProviderError> {
        Ok(())
    }
}
#[async_trait::async_trait]
impl Adapters for Arc<Hardware> {
    async fn adapter(
        &self,
        _: &RuntimeControl,
        _: &jobs::Job,
    ) -> Result<provider::RuntimeProvider, ApiError> {
        Ok(self.runtime())
    }
}
trait AsRuntime {
    fn runtime(&self) -> provider::RuntimeProvider;
}
impl AsRuntime for Arc<Hardware> {
    fn runtime(&self) -> provider::RuntimeProvider {
        provider::RuntimeProvider::new(self.clone(), "default".into())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Who {
    Legacy,
    Controller,
}
pub(super) struct Lab {
    pub w: World,
    pub hw: Arc<Hardware>,
    pub who: Mutex<Who>,
    began: i64,
    /// Time that went by without waiting for it.
    passed: AtomicI64,
    turns: AtomicUsize,
    frames: Mutex<Vec<(i64, Value)>>,
}
/// Numbers that are times are moved; everything else is left alone.
fn times(value: &mut Value, moved: &impl Fn(i64) -> Option<i64>) {
    match value {
        Value::Number(n) => {
            if let Some(at) = n.as_i64().and_then(moved) {
                *value = json!(at);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|v| times(v, moved)),
        Value::Object(fields) => fields.values_mut().for_each(|v| times(v, moved)),
        _ => {}
    }
}
fn near(at: i64) -> impl Fn(i64) -> bool {
    move |value| (at - 60 * DAY..at + 60 * DAY).contains(&value)
}

impl Lab {
    /// A computer that serves, on the base and the runtime of the fixture.
    /// `speaks`: its supervisor announces the controller's contract.
    pub async fn new(who: Who, speaks: bool) -> Self {
        let World {
            admin,
            pool,
            schema,
            mut runtime,
            controller,
            machine,
        } = World::new(0).await;
        runtime.creation_accounts = crate::access_policy::Accounts::listed(["user-bob".to_owned()]);
        runtime.transcript_objects = Some(Arc::new(Bucket));
        let _ = runtime.task_command_schema_ready.set(true);
        let w = World {
            admin,
            pool,
            schema,
            runtime,
            controller,
            machine,
        };
        for sql in [
            "DROP TABLE zuse_rust_runtime_updates; DROP TABLE zuse_rust_update_swaps",
            include_str!("../../../../migrations/0034_runtime_releases.sql"),
            include_str!("../../../../migrations/0036_harness_bundles.sql"),
            include_str!("../../../../migrations/0100_update_attempt_history.sql"),
            include_str!("../../../../migrations/0101_update_swap_leases.sql"),
            include_str!("../../../../migrations/0021_runtime_repairs.sql"),
            "CREATE FUNCTION zuse_cloud_notify_work() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NULL; END $$",
            include_str!("../../../../migrations/0050_archive_machine_deletion.sql"),
            deletion::MIGRATION,
            allocation::MIGRATION,
            "CREATE TABLE IF NOT EXISTS api_machines(machine_id text,state text)",
            // No message waits in a queue here; the workers only look.
            "CREATE TABLE zuse_rust_task_command_queue(workspace_id text,session_id text,queue_id text,message_id text,actor_id text,origin text,state text,position bigint,claimed_command_id text,held_reason text,edit_lease_hash text,wake_attempts integer NOT NULL DEFAULT 0,wake_next_at bigint,attempt integer NOT NULL DEFAULT 1,created_at bigint); CREATE TABLE zuse_rust_task_command_drains(workspace_id text,session_id text,revision bigint,next_attempt_at bigint,PRIMARY KEY(workspace_id,session_id))",
        ] {
            w.run(sql).await;
        }
        let mut config = w.row().await["request_config"].clone();
        for (field, value) in [
            (
                "commandDeliveryMode",
                json!(zuse_protocol::cloud_task_commands::MODE),
            ),
            ("rustCommandAdmissionVersion", json!(2)),
            ("rustCommandMailboxEnabled", json!(true)),
            ("rustRuntimeRepairVersion", json!(1)),
            ("rustRuntimeSupervisorVersion", json!(1)),
            (
                "runtimeRelease",
                json!({"sha256": version('a'), "version": "1.0.0"}),
            ),
        ] {
            config[field] = value;
        }
        let lab = Self {
            w,
            hw: Arc::new(Hardware::default()),
            who: Mutex::new(who),
            began: clock(),
            passed: AtomicI64::new(0),
            turns: AtomicUsize::new(0),
            frames: Mutex::new(vec![]),
        };
        let mut able = lab.capabilities();
        if !speaks {
            able.pop();
        }
        config["rustStorageEnrollment"]["capabilities"] = json!(able);
        sqlx::query("UPDATE api_cloud_workspaces SET request_config=$1,runtime_credential_hash=$2")
            .bind(config)
            .bind(hash(CREDENTIAL))
            .execute(&lab.w.pool)
            .await
            .unwrap();
        lab.hw
            .machines
            .lock()
            .unwrap()
            .insert("machine-bob".into(), MachineState::Running);
        for (letter, name) in [('a', "1.0.0"), ('b', "1.1.0")] {
            sqlx::query("INSERT INTO zuse_rust_runtime_releases(sha256,version,architecture,storage_formats,capabilities,signature,artifact_key,compressed_size_bytes,state,created_at,updated_at) VALUES($1,$2,'x86_64','[]','{}','signed','runtime/'||$2,1,'stable',0,0)")
                .bind(version(letter)).bind(name).execute(&lab.w.pool).await.unwrap();
        }
        if who == Who::Controller {
            lab.w.mode(Mode::Controller).await;
        }
        lab.frame().await;
        lab
    }
    /// The last one is the controller's contract.
    fn capabilities(&self) -> Vec<String> {
        [
            recovery::CAPABILITY,
            zuse_protocol::cloud_lifecycle::CAPABILITY,
            zuse_protocol::cloud_lifecycle::RECREATION_CAPABILITY,
            "rust-session-commands-v1",
            zuse_protocol::cloud_task_commands::CAPABILITY,
            zuse_protocol::computer_control::CAPABILITY,
        ]
        .map(str::to_owned)
        .to_vec()
    }

    /// What the older code left in every table that says what is being done.
    pub async fn everything(&self) -> Value {
        let mut rows: Value = sqlx::query_scalar("SELECT jsonb_build_array((SELECT jsonb_agg(to_jsonb(w)-'updated_at'-'revision'-'next_action_at'-'machine_delete_due_at') FROM api_cloud_workspaces w),(SELECT jsonb_agg(to_jsonb(o)-'updated_at' ORDER BY operation_id) FROM zuse_rust_lifecycle_operations o),(SELECT jsonb_agg(jsonb_build_array(job_id,state,attempts,last_error_code) ORDER BY job_id) FROM zuse_rust_jobs),(SELECT jsonb_agg(to_jsonb(r)-'updated_at'-'due_at' ORDER BY operation_id) FROM zuse_rust_computer_recreations r),(SELECT jsonb_agg(to_jsonb(r)-'updated_at' ORDER BY operation_id) FROM zuse_rust_runtime_repairs r),(SELECT jsonb_agg(to_jsonb(r)-'updated_at' ORDER BY operation_id) FROM zuse_rust_recovery_operations r),(SELECT jsonb_agg(to_jsonb(r)-'updated_at' ORDER BY operation_id) FROM zuse_rust_restores r))")
            .fetch_one(&self.w.pool).await.unwrap();
        rows.as_array_mut().unwrap().push(json!(self.hw.calls()));
        rows
    }
    /// Where every operation stands.
    async fn phases(&self) -> Value {
        sqlx::query_scalar("SELECT jsonb_build_array((SELECT jsonb_agg(jsonb_build_array(state,runtime_state,provider_sandbox_id,request_config#>'{rustLifecycleOperation,phase}',request_config#>'{rustRecreation,phase}',request_config#>'{rustRuntimeRepair,phase}')) FROM api_cloud_workspaces),(SELECT jsonb_agg(jsonb_build_array(phase,helper_stopped,provider_effects) ORDER BY operation_id) FROM zuse_rust_recovery_operations))")
            .fetch_one(&self.w.pool).await.unwrap()
    }
    /// Everything is made due, so that only a fence keeps a worker away.
    async fn due(&self) {
        self.w.run("UPDATE zuse_rust_jobs SET due_at=0 WHERE state='pending'; UPDATE zuse_rust_computer_recreations SET due_at=0; UPDATE zuse_rust_computers SET due_at=0").await;
    }
    /// One round of every older worker there is.
    pub async fn legacy_round(&self) {
        self.due().await;
        let (r, provider) = (&self.w.runtime, self.hw.runtime());
        // A failed step is retried by its job; the rows say what came of it.
        macro_rules! each {
            ($($step:expr),* $(,)?) => {$(let _ = $step.await; self.frame().await;)*};
        }
        each!(
            r.idle_sleep_once(clock()),
            r.settle_stale_lifecycle(clock()),
            r.recreation_once(clock()),
            r.runtime_repair_once(&provider, clock()),
            r.recovery_once(&provider, clock()),
            r.restore_once(&provider, clock()),
            r.lifecycle_once(&provider, clock()),
            r.delete_once(&provider, clock()),
        );
    }
    pub async fn controller_turn(&self) -> bool {
        self.due().await;
        // A rebuild's own look is due a second after its last one; the job of
        // its current phase has its turn between two looks.
        if self.turns.fetch_add(1, SeqCst) % 2 == 1 {
            self.w
                .run("UPDATE zuse_rust_computer_recreations SET due_at=(extract(epoch FROM clock_timestamp())*1000)::bigint+1000")
                .await;
        }
        let (r, w) = (&self.w.runtime, &self.w);
        let acted = r.controller_once(&w.controller, &self.hw, clock).await;
        acted.unwrap()
    }
    /// One round of whoever runs the computer. The other one tries as well,
    /// and nothing may come of that.
    pub async fn work(&self) {
        let who = *self.who.lock().unwrap();
        match who {
            Who::Legacy => {
                self.legacy_round().await;
                let before = self.everything().await;
                assert!(!self.controller_turn().await, "the controller took a turn");
                assert_eq!(self.everything().await, before, "the controller acted");
            }
            Who::Controller => {
                // The rollout is read every few seconds, whatever goes on.
                let moved = self.w.controller.apply_rollout(clock());
                assert_eq!(moved.await.unwrap().moved, 0, "handed back half way");
                assert!(
                    self.controller_turn().await,
                    "no turn: {}",
                    self.w.why().await
                );
                let before = self.everything().await;
                self.legacy_round().await;
                assert_eq!(self.everything().await, before, "the older code acted");
            }
        }
        self.frame().await;
    }
    /// Works until it is so; where nothing happens, time goes by.
    #[track_caller]
    pub fn until<'a>(
        &'a self,
        what: &'a str,
        so: impl Fn(&Value) -> bool + 'a,
    ) -> impl Future<Output = ()> + 'a {
        let place = std::panic::Location::caller();
        async move {
            let mut same = 0;
            for _ in 0..150 {
                if so(&self.w.row().await) {
                    return;
                }
                let before = self.phases().await;
                self.work().await;
                same = if self.phases().await == before {
                    same + 1
                } else {
                    0
                };
                self.pass(if same < 5 { 5_000 } else { 60_000 }).await;
            }
            panic!("{place}: never {what}: {:#}", self.everything().await);
        }
    }
    /// Lets it come to rest, and proves that it stays there.
    pub async fn rest(&self) {
        for _ in 0..6 {
            self.work().await;
        }
        let before = self.everything().await;
        for _ in 0..4 {
            self.work().await;
            self.pass(30_000).await;
        }
        let after = self.everything().await;
        assert_eq!(after[7], before[7], "it does not come to rest");
    }
    /// Time goes by: every stored time is that much longer ago.
    pub async fn pass(&self, ms: i64) {
        let pool = &self.w.pool;
        // From the system tables of this schema alone: information_schema looks
        // at every test's schema in the database, so each step got slower with
        // each test beside this one.
        let columns: Vec<(String, String, String, String)> = sqlx::query_as("SELECT t.relname::text,c.attname::text,format_type(c.atttypid,NULL),k.attname::text FROM pg_class t JOIN pg_index p ON p.indrelid=t.oid AND p.indisprimary JOIN pg_attribute k ON k.attrelid=t.oid AND k.attnum=p.indkey[0] JOIN pg_attribute c ON c.attrelid=t.oid AND c.attnum>0 AND NOT c.attisdropped WHERE t.relnamespace=(SELECT oid FROM pg_namespace WHERE nspname=current_schema()) AND t.relkind='r' AND t.relname NOT LIKE '%billing%' AND t.relname NOT LIKE '%entitlement%' AND (c.atttypid='bigint'::regtype OR c.attname IN ('request_config','provider_effects','observed','step','failure','payload') AND c.atttypid='jsonb'::regtype)")
            .fetch_all(pool).await.unwrap();
        let now = clock();
        let is_time = near(now);
        let (from, to) = (now - 60 * DAY, now + 60 * DAY);
        let plain: Vec<String> = columns
            .iter()
            .filter(|(_, _, kind, _)| kind == "bigint")
            .map(|(table, column, _, _)| {
                format!("UPDATE {table} SET {column}={column}-{ms} WHERE {column} BETWEEN {from} AND {to}")
            })
            .collect();
        self.w.run(&plain.join(";")).await;
        for (table, column, kind, key) in columns {
            if kind == "bigint" {
                continue;
            }
            let rows: Vec<(String, Value)> = sqlx::query_as(&format!(
                "SELECT {key}::text,{column} FROM {table} WHERE {column} IS NOT NULL"
            ))
            .fetch_all(pool)
            .await
            .unwrap();
            for (id, mut value) in rows {
                times(&mut value, &|at| is_time(at).then_some(at - ms));
                sqlx::query(&format!(
                    "UPDATE {table} SET {column}=$2 WHERE {key}::text=$1"
                ))
                .bind(id)
                .bind(value)
                .execute(pool)
                .await
                .unwrap();
            }
        }
        self.passed.fetch_add(ms, SeqCst);
        self.renew().await;
    }
    /// A runtime that is up renews its credential in time.
    async fn renew(&self) {
        sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{runtimeCredentialExpiresAtMs}',to_jsonb($1::bigint)) WHERE runtime_state='online'")
            .bind(clock() + 600_000).execute(&self.w.pool).await.unwrap();
    }

    /// The guest answers the operation it was told about.
    pub async fn guest_says(&self, stopped: bool) {
        let row = self.w.row().await;
        let operation_id = row["request_config"]["rustLifecycleOperation"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{runtimeCredentialExpiresAtMs}',to_jsonb($1::bigint))")
            .bind(clock() + 600_000).execute(&self.w.pool).await.unwrap();
        let said = if stopped {
            RuntimeRequest::Quiesced { operation_id }
        } else {
            RuntimeRequest::Resumed {
                operation_id,
                wake: None,
            }
        };
        self.w
            .runtime
            .lifecycle_runtime("ws-bob", CREDENTIAL, said, clock())
            .await
            .unwrap();
        self.frame().await;
    }
    pub async fn message(&self, key: &str) {
        let pool = &self.w.pool;
        let mut tx = pool.begin().await.unwrap();
        let (row, _, _) = locked_workspace(&mut tx, "ws-bob").await.unwrap();
        self.w
            .runtime
            .task_command_wake_tx(&mut tx, &row, "user-bob", key, clock())
            .await
            .unwrap();
        sqlx::query("INSERT INTO zuse_rust_task_command_execution(workspace_id,command_id,state,created_at,updated_at) VALUES('ws-bob',$1,'queued',$2,$2)")
            .bind(key).bind(clock()).execute(&mut *tx).await.unwrap();
        sqlx::query("UPDATE api_cloud_workspaces SET last_activity_at=$1,revision=revision+1")
            .bind(clock())
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        self.frame().await;
    }
    pub async fn turn(&self, state: &str) {
        sqlx::query("UPDATE zuse_rust_task_command_execution SET state=$1,updated_at=$2 WHERE state IN ('queued','running')")
            .bind(state).bind(clock()).execute(&self.w.pool).await.unwrap();
        self.frame().await;
    }

    /// Keeps the rows as the controller reads them, when they say something
    /// new.
    async fn frame(&self) {
        let now = clock();
        let row = sqlx::query(SNAPSHOT)
            .bind("ws-bob")
            .bind(now)
            .fetch_one(&self.w.pool)
            .await
            .unwrap();
        let get = |name: &str| -> Value {
            row.try_get::<Option<Value>, _>(name)
                .unwrap()
                .unwrap_or(Value::Null)
        };
        let mut rows = json!({
            "workspace": get("workspace"), "operation": get("operation"),
            "jobs": get("jobs"), "commands": get("commands"),
            "launchAt": row.try_get::<Option<i64>, _>("launch_at").unwrap(),
            "swapping": row.try_get::<Option<String>, _>("swapping").unwrap(),
        });
        for secret in [
            "wrapped_transcript_key",
            "runtime_credential_hash",
            "runtime_boot_token_hash",
        ] {
            rows["workspace"].as_object_mut().unwrap().remove(secret);
        }
        let (is_time, passed) = (near(now), self.passed.load(SeqCst));
        times(&mut rows, &|at| {
            is_time(at).then_some(at - self.began + passed + BASE)
        });
        without_nulls(&mut rows);
        let mut frames = self.frames.lock().unwrap();
        if frames
            .last()
            .is_none_or(|(_, last)| said(last) != said(&rows))
        {
            frames.push((now - self.began + passed, rows));
        }
    }
    /// What was recorded: the first rows, then only what changed.
    pub fn recording(&self) -> Value {
        let mut frames = self.frames.lock().unwrap().clone();
        let mut names = BTreeMap::new();
        for (_, rows) in &mut frames {
            named(rows, &mut names);
        }
        let steps: Vec<Value> = frames
            .windows(2)
            .map(|pair| json!({"at": pair[1].0, "change": change(&pair[0].1, &pair[1].1)}))
            .collect();
        json!({"start": BASE, "rows": frames[0].1, "steps": steps})
    }
    pub async fn close(self) {
        self.w.close().await;
    }
}

fn without_nulls(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            fields.retain(|_, v| !v.is_null());
            fields.values_mut().for_each(without_nulls);
        }
        Value::Array(items) => items.iter_mut().for_each(without_nulls),
        _ => {}
    }
}
/// The rows without what only counts or dates.
fn said(rows: &Value) -> Value {
    fn strip(value: &mut Value) {
        const COUNTS: [&str; 7] = [
            "revision",
            "updated_at",
            "updatedAt",
            "attempts",
            "next_action_at",
            "createdAt",
            "runtimeCredentialExpiresAtMs",
        ];
        match value {
            Value::Object(fields) => {
                fields.retain(|key, _| !COUNTS.contains(&key.as_str()));
                fields.values_mut().for_each(strip);
            }
            Value::Array(items) => items.iter_mut().for_each(strip),
            _ => {}
        }
    }
    let mut rows = rows.clone();
    strip(&mut rows);
    rows
}
/// Random names become `id-1`, `id-2`, in the order they appear.
fn named(value: &mut Value, names: &mut BTreeMap<String, String>) {
    match value {
        Value::String(text) => {
            let start = text.len().saturating_sub(36);
            let random = text
                .get(start..)
                .is_some_and(|tail| uuid::Uuid::parse_str(tail).is_ok() && tail.len() == 36);
            let made = text.starts_with("zr-");
            if random || made {
                let start = if made { 0 } else { start };
                let next = format!(
                    "{}-{}",
                    if made { "machine" } else { "id" },
                    names.len() + 1
                );
                let name = names
                    .entry(text[start..].to_owned())
                    .or_insert(next)
                    .clone();
                text.replace_range(start.., &name);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|v| named(v, names)),
        Value::Object(fields) => fields.values_mut().for_each(|v| named(v, names)),
        _ => {}
    }
}
/// A JSON merge patch (RFC 7396) from one to the other.
fn change(from: &Value, to: &Value) -> Value {
    let (Value::Object(from), Value::Object(to)) = (from, to) else {
        return to.clone();
    };
    let mut patch = serde_json::Map::new();
    for key in from.keys().filter(|key| !to.contains_key(*key)) {
        patch.insert(key.clone(), Value::Null);
    }
    for (key, value) in to {
        match from.get(key) {
            Some(old) if old == value => {}
            Some(old) if old.is_object() && value.is_object() => {
                patch.insert(key.clone(), change(old, value));
            }
            _ => {
                patch.insert(key.clone(), value.clone());
            }
        }
    }
    Value::Object(patch)
}

fn state(word: &'static str) -> impl Fn(&Value) -> bool {
    move |row| row["state"] == word
}
fn operation(phase: &'static str) -> impl Fn(&Value) -> bool {
    move |row| row["request_config"]["rustLifecycleOperation"]["phase"] == phase
}
fn rebuild(phase: &'static str) -> impl Fn(&Value) -> bool {
    move |row| row["request_config"]["rustRecreation"]["phase"] == phase
}

/// The operations of a computer, each from what asks for it to its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Story {
    SleepAndWake,
    MessageDuringSleep,
    Update,
    FailedUpdate,
    UnconfirmedStart,
    NeverStarts,
    Repair,
    Rebuild,
    Archive,
    Delete,
}
impl Story {
    pub fn file(self) -> &'static str {
        match self {
            Self::SleepAndWake => "sleep-and-wake",
            Self::MessageDuringSleep => "message-during-sleep",
            Self::Update => "update",
            Self::FailedUpdate => "failed-update",
            Self::UnconfirmedStart => "unconfirmed-start",
            Self::NeverStarts => "never-starts",
            Self::Repair => "repair",
            Self::Rebuild => "rebuild",
            Self::Archive => "archive",
            Self::Delete => "delete",
        }
    }
    /// What the machine was asked for, in order, whoever ran it.
    pub fn calls(self) -> &'static [&'static str] {
        match self {
            Self::SleepAndWake | Self::MessageDuringSleep => &["sleep", "wake", "launch"],
            Self::Update => &[],
            Self::FailedUpdate => &["sleep", "wake", "launch", "roll back", "launch"],
            Self::UnconfirmedStart => &["sleep", "wake", "launch", "launch", "launch"],
            // How often it is tried is each one's own word.
            Self::NeverStarts => &["sleep", "wake", "launch", "sleep"],
            Self::Repair => &["repair-stop", "repair-status", "repair-start"],
            Self::Rebuild => &[
                "sleep",
                "wake",
                "capture",
                "sleep",
                "delete",
                "create",
                "unpack",
                "prepare-recreation",
                "first launch",
            ],
            Self::Archive => &["sleep", "wake", "capture", "sleep", "delete"],
            Self::Delete => &["delete"],
        }
    }
    pub async fn tell(self, lab: &Lab) {
        match self {
            Self::SleepAndWake => {
                lab.message("hello").await;
                lab.turn("running").await;
                lab.pass(HOUR / 60).await;
                lab.turn("completed").await;
                lab.sleep().await;
                lab.message("again").await;
                lab.wake().await;
            }
            Self::MessageDuringSleep => {
                lab.pass(HOUR).await;
                lab.until("falling asleep", operation("quiescing")).await;
                lab.message("wait").await;
                lab.guest_says(true).await;
                lab.wake().await;
            }
            Self::Update => {
                lab.update().await;
                lab.rest().await;
            }
            Self::FailedUpdate => {
                lab.update().await;
                lab.sleep().await;
                // The image cannot run the new version's launcher contract.
                lab.hw
                    .launches
                    .lock()
                    .unwrap()
                    .push_back((126, "Permission denied"));
                lab.message("again").await;
                lab.wake().await;
                assert_eq!(
                    lab.w.row().await["request_config"]["runtimeRelease"]["sha256"],
                    version('a')
                );
            }
            Self::UnconfirmedStart => {
                lab.sleep().await;
                lab.hw
                    .launches
                    .lock()
                    .unwrap()
                    .extend([(1, "runtime_supervisor_resume_unconfirmed"); 2]);
                lab.message("again").await;
                lab.wake().await;
            }
            Self::NeverStarts => {
                lab.sleep().await;
                *lab.hw.broken.lock().unwrap() = Some((1, "runtime_supervisor_resume_unconfirmed"));
                lab.message("again").await;
                lab.until("given up", state("paused")).await;
                lab.turn("failed").await;
                lab.rest().await;
                assert_eq!(lab.hw.running(), 0, "left running");
            }
            Self::Repair => {
                lab.repair().await;
                lab.until("told to stop", operation("quiescing")).await;
                lab.guest_says(true).await;
                lab.until("started", |row| {
                    row["request_config"]["rustRuntimeRepair"]["phase"] == "waiting-for-runtime"
                })
                .await;
                lab.guest_says(false).await;
                lab.until("repaired", |row| {
                    row["request_config"]["rustRuntimeRepair"]["phase"] == "ready"
                })
                .await;
                lab.rest().await;
                assert_eq!(lab.w.row().await["state"], "ready");
            }
            Self::Rebuild => {
                lab.recreate().await;
                lab.finish_rebuild().await;
            }
            Self::Archive => {
                lab.w
                    .runtime
                    .lifecycle_action("ws-bob", &bob(), Action::Archive, None, clock())
                    .await
                    .unwrap();
                lab.frame().await;
                lab.until("told to stop", operation("quiescing")).await;
                lab.guest_says(true).await;
                lab.until("archived", state("archived")).await;
                lab.rest().await;
                assert_eq!(lab.hw.calls(), ["sleep"], "removed too early");
                lab.pass(DAY).await;
                lab.verified().await;
                lab.until("removed", |row| row["provider_sandbox_id"].is_null())
                    .await;
                lab.rest().await;
                let row = lab.w.row().await;
                assert_eq!(
                    (
                        &row["state"],
                        &row["request_config"]["recoveryArchive"]["phase"]
                    ),
                    (&json!("archived"), &json!("retired"))
                );
            }
            Self::Delete => {
                lab.w
                    .runtime
                    .delete_workspace("ws-bob", &bob(), None, clock())
                    .await
                    .unwrap();
                lab.frame().await;
                lab.until("deleted", state("deleted")).await;
            }
        }
    }
}
impl Lab {
    /// Its idle time comes.
    pub async fn sleep(&self) {
        self.pass(HOUR).await;
        self.frame_now().await;
        self.until("falling asleep", operation("quiescing")).await;
        self.guest_says(true).await;
        self.until("asleep", state("paused")).await;
        self.rest().await;
        assert_eq!(self.hw.running(), 0);
        self.pass(HOUR).await;
    }
    /// The rows did not change, but what the time makes of them did.
    async fn frame_now(&self) {
        let last = self.frames.lock().unwrap().last().unwrap().1.clone();
        let at = clock() - self.began + self.passed.load(SeqCst);
        self.frames.lock().unwrap().push((at, last));
    }
    pub async fn wake(&self) {
        self.until("starting", operation("launching")).await;
        self.guest_says(false).await;
        self.turn("completed").await;
        self.rest().await;
        let row = self.w.row().await;
        assert_eq!(
            (&row["state"], &row["runtime_state"]),
            (&json!("ready"), &json!("online"))
        );
    }
    /// The runtime swaps itself: offer, lease, provisional and proven.
    pub async fn update(&self) {
        use zuse_protocol::cloud_runtime_updates::{Outcome, RuntimeAttestation};
        let r = &self.w.runtime;
        sqlx::query("INSERT INTO zuse_rust_runtime_updates(workspace_id,update_id,target_sha256,urgency,state,offered_at,created_at,updated_at) VALUES('ws-bob','update-1',$1,'background','downloading',$2,$2,$2)")
            .bind(version('b')).bind(clock()).execute(&self.w.pool).await.unwrap();
        let lease = r
            .begin_update_swap("ws-bob", CREDENTIAL, "runtime", clock())
            .await
            .unwrap()
            .unwrap();
        self.frame().await;
        self.work().await;
        for outcome in [Outcome::Installed, Outcome::Committed] {
            let said = RuntimeAttestation {
                update_id: Some("update-1".into()),
                outcome,
                sha256: version('b'),
                version: "1.1.0".into(),
                capabilities: self.capabilities(),
                previous_sha256: Some(version('a')),
                error_code: None,
            };
            r.runtime_update_attest("ws-bob", CREDENTIAL, said, clock())
                .await
                .unwrap();
            self.frame().await;
            self.work().await;
        }
        r.end_update_swap("ws-bob", CREDENTIAL, &lease.token, clock())
            .await
            .unwrap();
        self.frame().await;
        assert_eq!(
            self.w.row().await["request_config"]["runtimeRelease"]["sha256"],
            version('b')
        );
    }
    pub async fn repair(&self) {
        let mut tx = self.w.pool.begin().await.unwrap();
        let (row, generation, _) = locked_workspace(&mut tx, "ws-bob").await.unwrap();
        self.w
            .runtime
            .start_runtime_repair_tx(&mut tx, &row, generation, "user-bob", "again", clock())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        self.frame().await;
    }
    pub async fn recreate(&self) {
        let key = uuid::Uuid::new_v4().to_string();
        self.w
            .runtime
            .recreate_computer("ws-bob", &bob(), &key, None, clock())
            .await
            .unwrap();
        self.frame().await;
    }
    pub async fn finish_rebuild(&self) {
        self.until("told to stop", operation("quiescing")).await;
        self.guest_says(true).await;
        self.verified().await;
        self.until("starting on its new machine", |row| {
            row["request_config"]["rustRecreation"]["phase"] == "waiting-for-runtime"
                && operation("launching")(row)
        })
        .await;
        self.enrolled().await;
        self.until("rebuilt", rebuild("ready")).await;
        self.rest().await;
        let row = self.w.row().await;
        assert_eq!(
            (&row["state"], &row["request_config"]["runtimeGeneration"]),
            (&json!("ready"), &json!(2))
        );
        assert_eq!(self.hw.running(), 1);
    }
    /// The helper in the guest uploads the archive, and it is found good.
    /// Reading a real archive back needs real objects, so what the verifier
    /// writes (`recovery.rs`, phase `verifying` to `retiring`) is written here.
    pub async fn verified(&self) {
        self.until("being backed up", |_| self.hw.times("capture") == 1)
            .await;
        let mut archive: Value = self.w.row().await["request_config"]["recoveryArchive"].clone();
        let id = archive["id"].as_str().unwrap().to_owned();
        let manifest = json!({"version":1,"operationId":id,"workspaceId":"ws-bob","chatId":"chat-bob","sessionId":"session-bob","chunks":["c".repeat(64)],"archiveSha256":"d".repeat(64)});
        archive["phase"] = json!("verifying");
        archive["manifest"] = manifest.clone();
        let save = async |archive: &Value| {
            sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{recoveryArchive}',$1),revision=revision+1")
                .bind(archive).execute(&self.w.pool).await.unwrap();
        };
        sqlx::query("UPDATE zuse_rust_recovery_operations SET phase='verifying',manifest=$1")
            .bind(&manifest)
            .execute(&self.w.pool)
            .await
            .unwrap();
        save(&archive).await;
        self.frame().await;
        self.until("parked again", |_| self.hw.running() == 0).await;
        archive["phase"] = json!("retiring");
        archive["verifiedChunks"] = json!(1);
        sqlx::query("UPDATE zuse_rust_recovery_operations SET phase='retiring',verified_at=$1,verified_archive_sha256=$2")
            .bind(clock()).bind("d".repeat(64)).execute(&self.w.pool).await.unwrap();
        save(&archive).await;
        self.frame().await;
    }
    /// The new machine's runtime enrolls: what bootstrap and its first gateway
    /// connection write (`runtime.rs`).
    pub async fn enrolled(&self) {
        let row = self.w.row().await;
        let mut config = row["request_config"].clone();
        config["runtimeBootstrapReceipt"] =
            json!({"workspaceId":"ws-bob","generation":2,"gatewayEpoch":2});
        config["runtimeCredentialKeyThumbprint"] = json!("key-2");
        config["runtimeSigningKeyThumbprint"] = json!("signing-2");
        config["rustStorageEnrollment"] = json!({"phase":"committed","generation":2,"sourceSandboxId":row["provider_sandbox_id"],"storageIncarnationId":"disk","credentialKeyThumbprint":"key-2","signingKeyThumbprint":"signing-2","capabilities":self.capabilities()});
        sqlx::query("UPDATE api_cloud_workspaces SET request_config=$1,runtime_credential_hash=$2,revision=revision+1")
            .bind(config).bind(hash(CREDENTIAL)).execute(&self.w.pool).await.unwrap();
        self.guest_says(false).await;
    }
}

/// The meaning of each recorded step, without times and random names.
fn outline(recording: &Value) -> Vec<String> {
    let mut rows = recording["rows"].clone();
    let mut lines = vec![];
    let mut add = |rows: &Value| {
        let (w, c) = (&rows["workspace"], &rows["workspace"]["request_config"]);
        let jobs: Vec<_> = rows["jobs"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|j| json!([j["kind"], j["error"]]))
            .collect();
        let line = json!([
            w["state"],
            w["desired_state"],
            w["runtime_state"],
            w["provider_sandbox_id"].is_string(),
            rows["operation"]["action"],
            rows["operation"]["phase"],
            c["rustRecreation"]["phase"],
            c["rustRuntimeRepair"]["phase"],
            c["recoveryArchive"]["phase"],
            c["runtimeRelease"]["sha256"],
            rows["swapping"],
            jobs
        ])
        .to_string();
        if lines.last() != Some(&line) {
            lines.push(line);
        }
    };
    add(&rows);
    for step in recording["steps"].as_array().unwrap() {
        crate::computer::merge(&mut rows, &step["change"]);
        add(&rows);
    }
    lines
}

/// Records one story as the older code tells it, and compares it with the
/// recording that is replayed. `ZUSE_RECORD_COMPUTERS=<dir>` writes it anew.
async fn recorded(story: Story) {
    let lab = Lab::new(Who::Legacy, false).await;
    story.tell(&lab).await;
    let mut calls = lab.hw.calls();
    if story == Story::NeverStarts {
        calls.dedup();
    }
    assert_eq!(calls, story.calls());
    let recording = lab.recording();
    lab.close().await;
    let file = format!("{}.json", story.file());
    if let Ok(dir) = std::env::var("ZUSE_RECORD_COMPUTERS") {
        let text = serde_json::to_string_pretty(&recording).unwrap() + "\n";
        std::fs::write(std::path::Path::new(&dir).join(file), text).unwrap();
        return;
    }
    let kept = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/computer/replay");
    let text = std::fs::read_to_string(kept.join(&file)).unwrap();
    let old = outline(&serde_json::from_str(&text).unwrap());
    let new = outline(&recording);
    let differs = (0..old.len().max(new.len())).find(|at| old.get(*at) != new.get(*at));
    if let Some(at) = differs {
        let (old, new) = (old.get(at), new.get(at));
        panic!("record {file} again: step {at}: {old:?} is now {new:?}");
    }
}
macro_rules! recorded {
    ($($name:ident: $story:ident,)*) => {$(
        #[tokio::test]
        #[ignore = "requires isolated localhost PostgreSQL"]
        async fn $name() {
            recorded(Story::$story).await;
        }
    )*};
}
// One test each: together they take longer than a test may.
recorded! {
    the_recorded_sleep_and_wake_is_what_the_older_code_does: SleepAndWake,
    the_recorded_message_during_a_sleep_is_what_the_older_code_does: MessageDuringSleep,
    the_recorded_update_is_what_the_older_code_does: Update,
    the_recorded_failed_update_is_what_the_older_code_does: FailedUpdate,
    the_recorded_unconfirmed_start_is_what_the_older_code_does: UnconfirmedStart,
    the_recorded_start_that_never_succeeds_is_what_the_older_code_does: NeverStarts,
    the_recorded_repair_is_what_the_older_code_does: Repair,
    the_recorded_rebuild_is_what_the_older_code_does: Rebuild,
    the_recorded_archive_is_what_the_older_code_does: Archive,
    the_recorded_delete_is_what_the_older_code_does: Delete,
}
