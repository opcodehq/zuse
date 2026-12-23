//! The record in PostgreSQL: what the pure tests cannot show.
use super::*;
use serde_json::json;
use sqlx::postgres::PgPoolOptions;

const NOW: Millis = 1_766_400_000_000;

pub(super) struct Fixture {
    admin: PgPool,
    pub(super) pool: PgPool,
    schema: String,
}
impl Fixture {
    /// All the migration asks of the workspace table is its key.
    async fn new() -> Self {
        Self::on(&["CREATE TABLE api_cloud_workspaces(workspace_id text PRIMARY KEY)"]).await
    }
    /// With the tables the older code keeps a computer in.
    pub(super) async fn with_older_tables() -> Self {
        Self::on(&[
            include_str!("../../tests/fixtures/legacy-catalog.sql"),
            "DELETE FROM api_cloud_workspaces; ALTER TABLE api_cloud_workspaces ADD COLUMN managed_release_id text",
            crate::jobs::MIGRATION,
            crate::runtime::lifecycle::MIGRATION,
            "CREATE TABLE zuse_rust_task_command_execution(workspace_id text NOT NULL,command_id text NOT NULL,session_id text NOT NULL,state text NOT NULL,created_at bigint NOT NULL DEFAULT 0,updated_at bigint NOT NULL,usage_started_at bigint,PRIMARY KEY(workspace_id,command_id)); CREATE TABLE zuse_rust_runtime_updates(workspace_id text PRIMARY KEY,target_sha256 text NOT NULL); CREATE TABLE zuse_rust_update_swaps(workspace_id text PRIMARY KEY,token text NOT NULL,expires_at bigint NOT NULL)",
        ])
        .await
    }
    /// A computer that works, with a message a minute ago.
    pub(super) async fn workspace(&self, id: &str, account: &str) {
        let config = json!({"runtimeGeneration":3,"runtimeCredentialExpiresAtMs":NOW+600_000,"rustStorageEnrollment":{"capabilities":[]}});
        sqlx::query("INSERT INTO api_cloud_workspaces(workspace_id,account_id,project_id,build_id,provider,provider_sandbox_id,runtime_state,chat_id,initial_session_id,branch,base_ref,state,desired_state,status_code,request_config,revision,created_at,updated_at,last_activity_at) VALUES($1,$2,'project','image','boat','machine-1','online','chat','session','feature','main','ready','ready','ready',$3,1,1,1,$4)")
            .bind(id).bind(account).bind(config).bind(NOW-60_000).execute(&self.pool).await.unwrap();
    }
    /// Every row the older code works from, to show that nothing touched it.
    pub(super) async fn older_rows(&self) -> serde_json::Value {
        sqlx::query_scalar("SELECT jsonb_build_array((SELECT jsonb_agg(to_jsonb(w) ORDER BY workspace_id) FROM api_cloud_workspaces w),(SELECT jsonb_agg(to_jsonb(o) ORDER BY operation_id) FROM zuse_rust_lifecycle_operations o),(SELECT jsonb_agg(to_jsonb(j) ORDER BY job_id) FROM zuse_rust_jobs j))")
            .fetch_one(&self.pool).await.unwrap()
    }
    async fn on(tables: &[&str]) -> Self {
        let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
        let admin = PgPool::connect(&url).await.unwrap();
        let schema = format!("computers_{}", uuid::Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let path = schema.clone();
        let pool = PgPoolOptions::new()
            .max_connections(4)
            .after_connect(move |conn, _| {
                let set = format!("SET search_path TO {path}");
                Box::pin(async move {
                    sqlx::query(&set).execute(conn).await?;
                    Ok(())
                })
            })
            .connect(&url)
            .await
            .unwrap();
        for sql in tables.iter().chain(&[MIGRATION]) {
            sqlx::raw_sql(sql).execute(&pool).await.unwrap();
        }
        Controller::new(pool.clone())
            .set_switch(Switch::On, NOW)
            .await
            .unwrap();
        Self {
            admin,
            pool,
            schema,
        }
    }
    async fn computer(&self, id: &str, mode: &str) -> ComputerId {
        self.run(&format!("INSERT INTO api_cloud_workspaces VALUES('{id}'); INSERT INTO zuse_rust_computers(workspace_id,generation,mode,desired_presence,desired_reason,due_at,created_at,updated_at) VALUES('{id}',1,'{mode}','asleep','idle',{NOW},1,1)")).await.unwrap();
        ComputerId(id.into())
    }
    pub(super) async fn run(&self, sql: &str) -> Result<(), sqlx::Error> {
        sqlx::raw_sql(sql).execute(&self.pool).await.map(|_| ())
    }
    async fn intend(&self, id: &ComputerId, intent: Intent, now: Millis) -> Result<i64, ApiError> {
        let mut tx = self.pool.begin().await?;
        let accepted = intend(&mut tx, id, intent, now).await?;
        tx.commit().await?;
        Ok(accepted.revision)
    }
    async fn observe(&self, id: &ComputerId, generation: i64, seen: Sighting, now: Millis) {
        let mut tx = self.pool.begin().await.unwrap();
        observe(&mut tx, id, Fact { generation, seen }, now)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    async fn view(&self, id: &ComputerId) -> ComputerView {
        let mut conn = self.pool.acquire().await.unwrap();
        view(&mut conn, id).await.unwrap()
    }
    pub(super) async fn close(self) {
        self.pool.close().await;
        sqlx::query(&format!("DROP SCHEMA {} CASCADE", self.schema))
            .execute(&self.admin)
            .await
            .unwrap();
    }
}
const MESSAGE: Intent = Intent::NeedAwake {
    reason: AwakeReason::Message,
};

#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn a_computer_the_older_code_runs_is_never_claimed() {
    let f = Fixture::new().await;
    f.computer("legacy", "legacy").await;
    // Nobody carries out steps yet, so these are left alone as well.
    f.computer("controlled", "controller").await;
    let controller = Controller::new(f.pool.clone());
    assert_eq!(controller.reconcile_once(NOW + 1).await.unwrap(), None);
    // A row made without a mode belongs to the older code.
    let mode: String = sqlx::query_scalar("SELECT column_default FROM information_schema.columns WHERE table_schema=current_schema() AND table_name='zuse_rust_computers' AND column_name='mode'")
        .fetch_one(&f.pool).await.unwrap();
    assert!(mode.starts_with("'legacy'"), "{mode}");
    f.close().await;
}

#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn a_message_and_the_facts_after_it_lead_to_the_next_step() {
    let f = Fixture::new().await;
    let id = f.computer("one", "shadow").await;
    let controller = Controller::new(f.pool.clone());
    assert_eq!(f.intend(&id, MESSAGE, NOW).await.unwrap(), 2);
    // The same wish again changes nothing that is wanted.
    assert_eq!(f.intend(&id, MESSAGE, NOW).await.unwrap(), 2);
    let first = controller.reconcile_once(NOW).await.unwrap().unwrap();
    assert_eq!(first.decision.step, Some(Step::Look(Subject::Machine)));
    f.observe(&id, 1, Sighting::Storage(Storage::Enrolled), NOW + 1)
        .await;
    f.observe(&id, 1, Sighting::Machine(Machine::Asleep), NOW + 1)
        .await;
    let second = controller.reconcile_once(NOW + 1).await.unwrap().unwrap();
    assert_eq!(second.decision.step, Some(Step::Wake));
    assert!(second.epoch > first.epoch);
    // Decided, not done, and not decided again at once.
    assert_eq!(controller.reconcile_once(NOW + 2).await.unwrap(), None);
    assert_eq!(f.view(&id).await.observed.in_progress, None);
    // Columns for queries come from the same JSON.
    let (machine, runtime): (String, String) =
        sqlx::query_as("SELECT machine_state,runtime_state FROM zuse_rust_computers")
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(
        (machine.as_str(), runtime.as_str()),
        ("asleep", "not-started")
    );
    f.close().await;
}

#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn a_whole_record_reads_back_as_it_was_written() {
    let f = Fixture::new().await;
    let id = f.computer("one", "shadow").await;
    let mut record = Record::from(f.view(&id).await);
    let sha = Sha256::new([7; 32]);
    assert!(record.intend(
        &Intent::WantBase {
            release: "base-2".into()
        },
        NOW
    ));
    for seen in [
        Sighting::Base("base-1".into()),
        Sighting::Runtime {
            runtime: Runtime::Exited {
                exit: serde_json::from_value(json!({"signal": 9, "outOfMemory": true})).unwrap(),
                starts: 1,
                local_proof: false,
            },
            version: Some(sha),
        },
    ] {
        record.saw(
            Fact {
                generation: 1,
                seen,
            },
            NOW,
        );
    }
    record.begin(
        "step-1".into(),
        &Step::Start {
            version: Some(sha),
            new_grant: false,
        },
        NOW,
    );
    let mut tx = f.pool.begin().await.unwrap();
    save(&mut tx, &id, &record, NOW).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(Record::from(f.view(&id).await), record);
    f.close().await;
}

#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn a_step_without_a_deadline_and_an_endless_wake_cannot_be_stored() {
    let f = Fixture::new().await;
    f.computer("one", "shadow").await;
    for set in [
        "step='{\"id\":\"s\",\"kind\":\"wake\"}'",
        "step='{\"id\":\"s\",\"kind\":\"wake\",\"deadlineAt\":null}'",
        "desired_presence='awake',awake_until=NULL",
    ] {
        let refused = f
            .run(&format!("UPDATE zuse_rust_computers SET {set}"))
            .await
            .unwrap_err();
        assert_eq!(
            refused.as_database_error().unwrap().code().unwrap(),
            "23514",
            "{set}"
        );
    }
    f.close().await;
}

#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn a_deleted_computer_stays_deleted_and_an_old_life_cannot_speak_for_it() {
    let f = Fixture::new().await;
    let id = f.computer("one", "shadow").await;
    f.observe(&id, 0, Sighting::Machine(Machine::Running), NOW)
        .await;
    assert_eq!(f.view(&id).await.observed.machine, None);
    f.intend(&id, Intent::WantDeleted, NOW).await.unwrap();
    let refused = f.intend(&id, MESSAGE, NOW).await.unwrap_err();
    assert_eq!(refused.code, "computer_deleted");
    assert_eq!(f.view(&id).await.desired.presence, Presence::Deleted);
    f.close().await;
}

#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn two_workers_never_have_one_computer_and_a_lost_one_is_taken_over() {
    let f = Fixture::new().await;
    f.computer("one", "shadow").await;
    let controller = Controller::new(f.pool.clone());
    let (a, b) = tokio::join!(
        controller.claim(Mode::Shadow, NOW),
        controller.claim(Mode::Shadow, NOW)
    );
    let held: Vec<_> = [a.unwrap(), b.unwrap()].into_iter().flatten().collect();
    assert_eq!(held.len(), 1);
    // Its worker is gone: another takes it after the lease, one epoch on.
    assert!(
        controller
            .claim(Mode::Shadow, NOW + deadlines::LEASE - 1)
            .await
            .unwrap()
            .is_none()
    );
    let taken = controller
        .claim(Mode::Shadow, NOW + deadlines::LEASE)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(taken.epoch, held[0].epoch + 1);
    f.close().await;
}

#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn a_message_that_arrives_during_a_decision_is_decided_on_next() {
    let f = Fixture::new().await;
    let id = f.computer("one", "shadow").await;
    f.observe(&id, 1, Sighting::Machine(Machine::Asleep), NOW)
        .await;
    let controller = Controller::new(f.pool.clone());
    let resting = controller.reconcile_once(NOW).await.unwrap().unwrap();
    assert_eq!(resting.decision.because, Because::Met);
    // At rest for a day, until someone wants something.
    assert_eq!(controller.reconcile_once(NOW + 60_000).await.unwrap(), None);
    let later = NOW + deadlines::REST_RECHECK;
    let claimed = controller
        .claim(Mode::Shadow, later)
        .await
        .unwrap()
        .unwrap();
    let decision = step(&claimed.desired, &claimed.observed, later);
    assert_eq!(decision.because, Because::Met);
    // The message commits after that decision was made, before it is saved.
    f.intend(&id, MESSAGE, later).await.unwrap();
    controller.release(claimed, decision, later).await.unwrap();
    let next = controller.reconcile_once(later).await.unwrap().unwrap();
    assert_ne!(next.decision.because, Because::Met);
    f.close().await;
}
