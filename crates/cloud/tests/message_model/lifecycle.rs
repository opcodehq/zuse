//! Legacy lifecycle stub. The real lifecycle worker talks to a provider; this
//! writes what that worker writes when a pause or a resume ends, and nothing
//! about messages. The decisions under test (does a message wake the
//! computer, does a forced sleep lose a turn, what runs again) stay in the
//! server's own code: `task_command_wake_tx`, `force_sleep_tx`, the
//! pause-completed hook.
//!
//! Its writes follow the helpers of
//! `runtime/admission_batch/tests/message_record.rs` (`sleep`, `awake`,
//! `restarted`) and `lifecycle/worker.rs` (pause completed). A resume that
//! failed is settled by the server's own code (`server::resume_failed`).
use super::*;

/// What the computer is doing, read from its row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Machine {
    /// Running, runtime online.
    Up,
    /// A pause is in flight.
    Pausing,
    Asleep,
    /// A resume is in flight.
    Waking,
    Other,
}

pub(super) fn machine(row: &Value) -> Machine {
    match (row["state"].as_str(), row["desired_state"].as_str()) {
        (Some("ready"), Some("ready")) => Machine::Up,
        (Some("pausing"), Some("paused")) => Machine::Pausing,
        (Some("paused"), Some("paused")) => Machine::Asleep,
        (Some("provisioning"), Some("ready")) => Machine::Waking,
        _ => Machine::Other,
    }
}

fn operation(row: &Value) -> (String, String) {
    let op = &row["request_config"]["rustLifecycleOperation"];
    (
        op["id"].as_str().unwrap_or_default().to_owned(),
        op["action"].as_str().unwrap_or_default().to_owned(),
    )
}

/// A runtime process starts on the computer: the server learns its
/// generation and what it can do. A new runtime keeps its messages across a
/// restart and is told so; an old one says nothing of the kind.
pub(super) async fn bootstrap(db: &db::Db, generation: i64, old_runtime: bool) {
    let ws = &db.ids.workspace;
    sqlx::query("UPDATE zuse_rust_control_owners SET generation=$2 WHERE resource_kind='workspace' AND resource_id=$1")
        .bind(ws).bind(generation).execute(&db.pool).await.unwrap();
    let capabilities = if old_runtime {
        json!([])
    } else {
        json!([
            wire::MESSAGE_LIFECYCLE_CAPABILITY,
            wire::MESSAGE_ACCESS_MODE_CAPABILITY
        ])
    };
    let mut told = json!({
        "runtimeGeneration":generation,"gatewayEpoch":generation,
        "runtimeBootstrapReceipt":{"workspaceId":ws,"generation":generation,"gatewayEpoch":generation,"capabilities":capabilities},
    });
    if !old_runtime {
        told["messageRedeliveryGeneration"] = json!(generation);
    }
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config||$2,'{rustStorageEnrollment,generation}',$3) WHERE workspace_id=$1")
        .bind(ws).bind(told).bind(json!(generation)).execute(&db.pool).await.unwrap();
}

/// A live runtime renews its credential before it ends.
pub(super) async fn renew(db: &db::Db, now: i64) {
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{runtimeCredentialExpiresAtMs}',to_jsonb($2::bigint)) WHERE workspace_id=$1")
        .bind(&db.ids.workspace).bind(now + db::CREDENTIAL_MS).execute(&db.pool).await.unwrap();
}

/// The ordinary idle sleep, already completed: the computer had nothing
/// running. `op` is the pause's id.
pub(super) async fn sleep(db: &db::Db, op: &str, now: i64) {
    let ids = &db.ids;
    let row = db.workspace().await;
    let generation: i64 = row["request_config"]["runtimeGeneration"]
        .as_i64()
        .unwrap_or(1);
    // The disk it has now: a restored computer has another.
    let disk = row["request_config"]["rustRuntimeStorage"]["storageIncarnationId"]
        .as_str()
        .unwrap_or(&ids.disk)
        .to_owned();
    sqlx::query("INSERT INTO zuse_rust_lifecycle_operations(operation_id,workspace_id,command_id,generation,source_machine_id,storage_incarnation_id,action,phase,created_at,updated_at) VALUES($1,$2,$1,$5,$6,$3,'pause','paused',$4,$4)")
        .bind(op).bind(&ids.workspace).bind(&disk).bind(now).bind(generation).bind(&ids.machine).execute(&db.pool).await.unwrap();
    sqlx::query("UPDATE api_cloud_workspaces SET state='paused',desired_state='paused',runtime_state='offline',status_code='paused',request_config=request_config||$2,revision=revision+1 WHERE workspace_id=$1")
        .bind(&ids.workspace).bind(json!({"rustLifecycleOperation":{"id":op,"action":"pause","phase":"paused"}}))
        .execute(&db.pool).await.unwrap();
}

/// A pause in flight (a forced sleep) reaches its end. Returns the pause's
/// id; the caller then runs the server's pause-completed hook.
pub(super) async fn pause_done(db: &db::Db, now: i64) -> Option<String> {
    let row = db.workspace().await;
    let (op, action) = operation(&row);
    if machine(&row) != Machine::Pausing || action != "pause" {
        return None;
    }
    sqlx::query("UPDATE zuse_rust_lifecycle_operations SET phase='paused',updated_at=$2 WHERE operation_id=$1")
        .bind(&op).bind(now).execute(&db.pool).await.unwrap();
    sqlx::query("UPDATE zuse_rust_jobs SET state='completed',lease_token=NULL,lease_expires_at=NULL,updated_at=$3 WHERE kind='workspace-lifecycle' AND resource_id=$1 AND payload->>'operationId'=$2 AND state IN ('pending','running')")
        .bind(&db.ids.workspace).bind(&op).bind(now).execute(&db.pool).await.unwrap();
    // The pause of a failed resume keeps the failure as the status.
    sqlx::query(&format!("UPDATE api_cloud_workspaces SET state='paused',runtime_state='offline',status_code={},request_config=jsonb_set(request_config,'{{rustLifecycleOperation,phase}}','\"paused\"'),revision=revision+1 WHERE workspace_id=$1", server::PAUSED_STATUS))
        .bind(&db.ids.workspace).execute(&db.pool).await.unwrap();
    Some(op)
}

/// The code of a resume whose provider could not start the computer.
pub(super) const RESUME_FAILED: &str = "cloud_retained_provider_failed";

/// The resume in flight, if one is.
pub(super) async fn waking(db: &db::Db) -> Option<String> {
    let row = db.workspace().await;
    let (op, action) = operation(&row);
    (machine(&row) == Machine::Waking && action == "resume").then_some(op)
}

/// A resume in flight ends: the computer is up with a new runtime
/// generation, or the provider could not start it and it is asleep again.
/// Returns the new generation when it is up.
pub(super) async fn wake_done(
    db: &db::Db,
    ok: bool,
    disk: Option<&str>,
    old_runtime: bool,
    now: i64,
) -> Option<i64> {
    let row = db.workspace().await;
    let (op, action) = operation(&row);
    if machine(&row) != Machine::Waking || action != "resume" {
        return None;
    }
    let ws = &db.ids.workspace;
    if !ok {
        // The worker fails the resume's job; the server then settles the
        // computer to sleep (`server::resume_failed`).
        sqlx::query("UPDATE zuse_rust_jobs SET state='failed',last_error_code=$4,lease_token=NULL,lease_expires_at=NULL,updated_at=$3 WHERE kind='workspace-lifecycle' AND resource_id=$1 AND payload->>'operationId'=$2")
            .bind(ws).bind(&op).bind(now).bind(RESUME_FAILED).execute(&db.pool).await.unwrap();
        return None;
    }
    let generation = row["request_config"]["runtimeGeneration"]
        .as_i64()
        .unwrap_or(1)
        + 1;
    sqlx::query("UPDATE zuse_rust_lifecycle_operations SET phase='ready',generation=$3,updated_at=$2 WHERE operation_id=$1")
        .bind(&op).bind(now).bind(generation).execute(&db.pool).await.unwrap();
    sqlx::query("UPDATE zuse_rust_jobs SET state='completed',lease_token=NULL,lease_expires_at=NULL,updated_at=$3 WHERE kind='workspace-lifecycle' AND resource_id=$1 AND payload->>'operationId'=$2 AND state IN ('pending','running')")
        .bind(ws).bind(&op).bind(now).execute(&db.pool).await.unwrap();
    sqlx::query("UPDATE api_cloud_workspaces SET state='ready',desired_state='ready',runtime_state='online',status_code='ready',request_config=jsonb_set(request_config,'{rustLifecycleOperation,phase}','\"ready\"'),revision=revision+1 WHERE workspace_id=$1")
        .bind(ws).execute(&db.pool).await.unwrap();
    if let Some(disk) = disk {
        // It had been archived: the resume restored it onto a new disk.
        sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(jsonb_set(request_config,'{rustRuntimeStorage,storageIncarnationId}',to_jsonb($2::text)),'{rustStorageEnrollment,storageIncarnationId}',to_jsonb($2::text)),revision=revision+1 WHERE workspace_id=$1")
            .bind(ws).bind(disk).execute(&db.pool).await.unwrap();
    }
    bootstrap(db, generation, old_runtime).await;
    renew(db, now).await;
    Some(generation)
}

/// Resumes the server has started so far: each one is a computer started.
pub(super) async fn wakes(db: &db::Db) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM zuse_rust_lifecycle_operations WHERE workspace_id=$1 AND action='resume'")
        .bind(&db.ids.workspace).fetch_one(&db.pool).await.unwrap()
}

/// The computer was archived while it slept and is restored: it is up on a
/// new disk, as a new runtime generation. Returns that generation.
pub(super) async fn replace(db: &db::Db, disk: &str, old_runtime: bool, now: i64) -> i64 {
    let row = db.workspace().await;
    let generation = row["request_config"]["runtimeGeneration"]
        .as_i64()
        .unwrap_or(1)
        + 1;
    sqlx::query("UPDATE api_cloud_workspaces SET state='ready',desired_state='ready',runtime_state='online',status_code='ready',request_config=jsonb_set(jsonb_set(request_config,'{rustRuntimeStorage,storageIncarnationId}',to_jsonb($2::text)),'{rustStorageEnrollment,storageIncarnationId}',to_jsonb($2::text)),revision=revision+1 WHERE workspace_id=$1")
        .bind(&db.ids.workspace).bind(disk).execute(&db.pool).await.unwrap();
    bootstrap(db, generation, old_runtime).await;
    renew(db, now).await;
    generation
}
