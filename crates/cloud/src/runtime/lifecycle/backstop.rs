//! Forced sleep: puts a computer to sleep that nothing else will bring
//! further, whatever its operation says, and settles the turns it lost.
use super::*;

/// Status a superseded or force-slept computer shows until it is resumed.
pub const BACKSTOP_REASON: &str = "idle-backstop";

/// The runtime renewed its credential within the credential lifetime and the
/// row still says it is online: it can answer a quiescence directive.
fn runtime_alive(row: &Value, now: i64) -> bool {
    row["state"] == "ready"
        && row["runtime_state"] == "online"
        && row["request_config"]["runtimeCredentialExpiresAtMs"]
            .as_i64()
            .is_some_and(|at| at > now)
}

/// Sleep a computer that nothing else will bring further, through the ordinary
/// retained lifecycle: a pause that starts `quiescing` when its runtime is
/// alive to answer, and `quiesced` otherwise (its recorded turns are then
/// settled as lost). Every job of a superseded lifecycle operation is retired.
///
/// The caller holds the workspace lock (from `row`) and has decided the
/// computer must stop; `marker` names the config key recording why. Returns
/// whether the runtime was alive and the superseded operation, or `None` when
/// there is no retained machine and disk to pause.
pub(in crate::runtime) async fn force_sleep_tx(
    tx: &mut Transaction<'_, Postgres>,
    row: &Value,
    generation: i64,
    now: i64,
    marker: &str,
) -> Result<Option<(bool, Value)>, ApiError> {
    let id = required(row, "workspace_id")?;
    let config = &row["request_config"];
    let (Some(machine), Some(disk)) = (
        row["provider_sandbox_id"].as_str(),
        config["rustRuntimeStorage"]["storageIncarnationId"].as_str(),
    ) else {
        return Ok(None);
    };
    // A live runtime gets the ordinary quiescence directive (bounded by
    // the worker); with no runtime to answer, quiescence is already true.
    let alive = runtime_alive(row, now);
    if !alive {
        // No runtime is left to run or finish a turn it recorded: the
        // turn is lost. Its message waits for the user's review (never
        // re-run on its own) instead of reading as running forever.
        settle_lost_turns_tx(tx, row, now).await?;
    }
    let phase = if alive { "quiescing" } else { "quiesced" };
    let superseded = config["rustLifecycleOperation"].clone();
    let operation = uuid::Uuid::new_v4().to_string();
    let mut config = config.clone();
    progress(&mut config, &operation, Action::Pause, phase);
    config[marker] = json!({
        "operationId": operation,
        "at": now,
        "state": row["state"],
        "statusCode": row["status_code"],
        "runtimeState": row["runtime_state"],
        "superseded": superseded,
    });
    // Retire every job of the superseded operation; its worker is fenced
    // by the new current operation either way.
    sqlx::query("UPDATE zuse_rust_jobs SET state='failed',last_error_code='superseded-by-idle-backstop',lease_token=NULL,lease_expires_at=NULL,updated_at=$3 WHERE kind=$2 AND resource_id=$1 AND state IN ('pending','running')")
        .bind(id).bind(JOB_KIND).bind(now).execute(&mut **tx).await?;
    sqlx::query("INSERT INTO zuse_rust_lifecycle_operations(operation_id,workspace_id,command_id,generation,source_machine_id,storage_incarnation_id,action,phase,created_at,updated_at) VALUES($1,$2,$3,$4,$5,$6,'pause',$7,$8,$8)")
        .bind(&operation).bind(id).bind(format!("backstop:{generation}:{now}")).bind(generation).bind(machine)
        .bind(disk).bind(phase).bind(now).execute(&mut **tx).await?;
    sqlx::query("UPDATE api_cloud_workspaces SET state='pausing',desired_state='paused',status_code=$4,runtime_state=CASE WHEN $5 THEN runtime_state ELSE 'offline' END,request_config=$2,revision=revision+1,updated_at=GREATEST(updated_at+1,$3),next_action_at=$3 WHERE workspace_id=$1")
        .bind(id).bind(&config).bind(now).bind(if alive {"pause-quiescing"} else {"runtime-quiesced"}).bind(alive)
        .execute(&mut **tx).await?;
    let job = jobs::enqueue(
        tx,
        &format!("lifecycle:{operation}"),
        JOB_KIND,
        id,
        generation,
        &json!({"operationId":operation}),
        now,
    )
    .await?;
    sqlx::query("UPDATE zuse_rust_jobs SET max_attempts=120 WHERE job_id=$1")
        .bind(job)
        .execute(&mut **tx)
        .await?;
    Ok(Some((alive, superseded)))
}

/// Mark every turn still recorded as starting, running or waiting for input
/// on this computer as lost (`outcome-unknown`, `runtime-process-lost`), as
/// the next runtime would on its cold start, and tell open apps so each shows
/// the message for review.
pub(in crate::runtime) async fn settle_lost_turns_tx(
    tx: &mut Transaction<'_, Postgres>,
    row: &Value,
    now: i64,
) -> Result<(), ApiError> {
    let id = row["workspace_id"].as_str().unwrap_or_default();
    let mut sessions: Vec<String> = sqlx::query_scalar("UPDATE zuse_rust_task_command_execution SET state='outcome-unknown',error_code='runtime-process-lost',unknown_reviewed=false,updated_at=$2 WHERE workspace_id=$1 AND state IN('starting','running','waiting-input') RETURNING session_id")
        .bind(id).bind(now).fetch_all(&mut **tx).await?;
    sessions.sort();
    sessions.dedup();
    if let Some(owner) = row["account_id"].as_str() {
        for session in &sessions {
            sqlx::query("INSERT INTO zuse_rust_account_event_outbox(owner_id,kind,resource_id,workspace_id,payload,created_at) VALUES($1,'task-command-progress',$2,$3,'{\"commandAdmissionVersion\":2}'::jsonb,$4)")
                .bind(owner).bind(session).bind(id).bind(now).execute(&mut **tx).await?;
        }
    }
    if !sessions.is_empty() {
        tracing::warn!(workspace = %id, conversations = sessions.len(), "Cloud turn lost with its runtime; waiting for review");
    }
    Ok(())
}

#[cfg(test)]
pub(in crate::runtime) mod tests;
