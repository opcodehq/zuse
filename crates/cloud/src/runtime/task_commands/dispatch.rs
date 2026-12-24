//! Delivery admission is not a completed model turn. The API retains one
//! execution lane per conversation until factual terminal progress.
use super::*;
/// Appended only for negotiated v2 rows; legacy schemas must never parse a
/// reference to these optional tables merely because a SQL boolean is false.
// Steer stays on the control transport lane so it can join a live Run. Once
// its inference starts it owns the same conversation exclusion as a Run;
// queued/message-less controls must never become inference barriers.
pub(in crate::runtime) const EXECUTION_GUARD: &str = r#" AND (c.lane NOT LIKE 'task-execution:%' OR (
 EXISTS(SELECT 1 FROM zuse_rust_task_command_execution current WHERE current.workspace_id=c.workspace_id AND current.command_id=c.command_id AND current.state IN ('queued','starting','running','waiting-input') AND (current.wait_for_control_id IS NULL OR EXISTS(SELECT 1 FROM zuse_rust_mailbox_commands control WHERE control.workspace_id=c.workspace_id AND control.command_id=current.wait_for_control_id AND control.state='applied')))
 AND NOT EXISTS(SELECT 1 FROM zuse_rust_mailbox_commands prior JOIN zuse_rust_task_command_execution e ON e.workspace_id=prior.workspace_id AND e.command_id=prior.command_id JOIN zuse_rust_task_command_execution current ON current.workspace_id=c.workspace_id AND current.command_id=c.command_id WHERE prior.workspace_id=c.workspace_id AND (prior.lane=c.lane OR (prior.lane='task-control:'||current.session_id AND e.session_id=current.session_id AND prior.envelope->>'kind'='zuse.session.steer' AND e.message_id IS NOT NULL AND e.state IN ('starting','running','waiting-input'))) AND prior.command_id<>c.command_id AND (
 e.state IN ('starting','running','waiting-input') OR
 (e.state='queued' AND (prior.ever_leased OR prior.state IN ('leased','lease-expired-awaiting-fence','applied'))) OR
 (e.state='queued' AND (e.priority>current.priority OR (e.priority=current.priority AND prior.workspace_sequence<c.workspace_sequence)))
 ))))"#;

impl RuntimeControl {
    pub(in crate::runtime) async fn task_fence_previous_executions_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        generation: i64,
        disk: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        let id = required(row, "workspace_id")?;
        if self.keeps_unstarted(row) {
            transitions::restarted_tx(tx, id, generation, disk, now).await?;
        }
        let lost = transitions::lost_tx(
            &mut **tx,
            id,
            transitions::Lost::Replaced { generation, disk },
            now,
        )
        .await?;
        for (command, _) in &lost {
            // Applied still means its original delivery was admitted. Keep
            // that truthful receipt separate from the now-uncertain execution.
            sqlx::query("UPDATE zuse_rust_mailbox_commands SET state='outcome-unknown',category='runtime-execution-replaced',lease_token=NULL,lease_deadline=NULL,updated_at=$3 WHERE workspace_id=$1 AND command_id=$2 AND state NOT IN ('applied','rejected','expired','cancelled','outcome-unknown')").bind(id).bind(command).bind(now).execute(&mut **tx).await?;
        }
        let commands: Vec<String> = lost.into_iter().map(|(command, _)| command).collect();
        self.ended_tx(tx, row, &commands, now).await?;
        if !commands.is_empty() {
            // Nothing waits for the interrupted message: what was queued
            // behind it goes next.
            Self::resume_waiting_queues_tx(tx, row, now).await?;
        }
        Ok(())
    }
    pub(in crate::runtime) async fn task_delivery_fact_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        id: &str,
        ack: &zuse_protocol::cloud_commands::RuntimeAcknowledgment,
        now: i64,
    ) -> Result<(), ApiError> {
        transitions::delivered_tx(&mut **tx, id, ack, now).await?;
        if ack.state == zuse_protocol::cloud_commands::AcknowledgmentState::Applied {
            return Ok(()); // delivery is not completion
        }
        // Only never-dispatched dependent Runs are proven not executed. A
        // failed Interrupt never fabricates a terminal outcome for its target.
        let behind = transitions::Unsent::Behind {
            control: &ack.command_id,
        };
        let mut ended = transitions::cancel_tx(tx, id, behind, now).await?;
        ended.push(ack.command_id.clone());
        let workspace: Value = sqlx::query_scalar(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1",
        )
        .bind(id)
        .fetch_one(&mut **tx)
        .await?;
        self.ended_tx(tx, &workspace, &ended, now).await?;
        let session:Option<String>=sqlx::query_scalar("SELECT session_id FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND command_id=$2").bind(id).bind(&ack.command_id).fetch_optional(&mut **tx).await?;
        if let Some(session) = session {
            super::super::mailbox::lane_freed_tx(tx, id, &session).await?;
            self.enqueue_task_drain_tx(tx, &workspace, &session, now)
                .await?;
        }

        Ok(())
    }
    /// Initial envelopes use the same CLI decision as later submits. Keeping
    /// the existing durable envelope avoids a resend or a second message id.
    pub(in crate::runtime) async fn task_cli_ready_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        envelope: Value,
        now: i64,
    ) -> Result<bool, ApiError> {
        use zuse_protocol::cloud_runtime_updates::{
            CODEX_UPDATE_REQUIRED, CODEX_UPDATING, RUNTIME_UPDATE_UNAVAILABLE,
        };
        if envelope["kind"] != "zuse.session.run" {
            return Ok(true);
        }
        let id = required(row, "workspace_id")?;
        let envelope: zuse_protocol::cloud_commands::CommandEnvelope =
            serde_json::from_value(envelope).map_err(|_| error("cloud_task_command_invalid"))?;
        let key = self
            .master
            .open_transcript_key(
                required(row, "account_id")?,
                id,
                required(row, "wrapped_transcript_key")?,
            )
            .map_err(|_| error("cloud_command_key_unavailable"))?;
        let key = zuse_cloud_runtime::mailbox::CommandKey::parse(&key)
            .map_err(|_| error("cloud_command_key_unavailable"))?;
        let payload: zuse_protocol::cloud_commands::CloudSessionCommand = serde_json::from_slice(
            &key.decrypt(&envelope)
                .map_err(|_| error("cloud_task_command_invalid"))?,
        )
        .map_err(|_| error("cloud_task_command_invalid"))?;
        if let zuse_protocol::session_commands::SessionCommandPayload::Run { request, .. } =
            payload.payload
        {
            if let (Some(harness), Some(model)) = (request.harness, request.model.as_deref()) {
                match catalogs::cli::require_run(tx, id, harness, model).await {
                    Ok(()) => {}
                    Err(refused)
                        if matches!(
                            refused.code,
                            CODEX_UPDATING | CODEX_UPDATE_REQUIRED | RUNTIME_UPDATE_UNAVAILABLE
                        ) =>
                    {
                        sqlx::query("UPDATE zuse_rust_task_command_execution SET error_code=$3,updated_at=$4 WHERE workspace_id=$1 AND command_id=$2 AND state='queued'")
                            .bind(id).bind(&envelope.command_id).bind(refused.code).bind(now).execute(&mut **tx).await?;
                        return Ok(false);
                    }
                    Err(other) => return Err(other),
                }
            }
        }
        sqlx::query("UPDATE zuse_rust_task_command_execution SET error_code=NULL WHERE workspace_id=$1 AND command_id=$2 AND error_code=ANY($3)")
            .bind(id).bind(&envelope.command_id).bind(&[CODEX_UPDATING,CODEX_UPDATE_REQUIRED,RUNTIME_UPDATE_UNAVAILABLE][..]).execute(&mut **tx).await?;
        Ok(true)
    }

    pub(in crate::runtime) async fn task_lease_dispatch_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        id: &str,
        command: &str,
        token: &str,
        deadline: i64,
        generation: i64,
        sandbox: &str,
        disk: &str,
        vouches: bool,
        now: i64,
    ) -> Result<bool, ApiError> {
        // One statement: the attempt is bound, and only then is its command
        // leased under one new revision. An attempt nobody has is bound to
        // this computer. One this computer already holds (same start, same
        // disk) is handed to it once more for its answer, whatever it has
        // reported of it: it started again and kept it, and it runs a command
        // it has once only. Any other attempt is another computer's.
        // `vouches`: the runtime that takes it starts no agent before the
        // server took the start, so until it says otherwise the attempt did
        // nothing (`acted` false). For any other nobody knows (NULL). Written
        // when it is first taken: the computer may come back on other software.
        let leased:i64=sqlx::query_scalar("WITH bound AS (UPDATE zuse_rust_task_command_execution e SET runtime_generation=$5,storage_incarnation_id=$7,acted=CASE WHEN e.runtime_generation IS NULL AND $9 THEN false ELSE e.acted END,updated_at=$8 WHERE e.workspace_id=$1 AND e.command_id=$2 AND ((e.state='queued' AND e.runtime_generation IS NULL AND e.storage_incarnation_id IS NULL) OR (e.state IN ('queued','starting','running','waiting-input') AND e.runtime_generation=$5 AND e.storage_incarnation_id=$7)) RETURNING e.command_id), revision AS (UPDATE zuse_rust_mailboxes SET revision=revision+1 WHERE workspace_id=$1 AND EXISTS(SELECT 1 FROM bound) RETURNING revision), leased AS (UPDATE zuse_rust_mailbox_commands SET state='leased',ever_leased=true,lease_token=$3,lease_deadline=$4,runtime_generation=$5,provider_sandbox_id=$6,storage_incarnation_id=$7,revision=revision.revision,updated_at=$8 FROM revision WHERE workspace_id=$1 AND command_id=$2 RETURNING command_id) SELECT count(*) FROM leased")
            .bind(id).bind(command).bind(token).bind(deadline).bind(generation).bind(sandbox).bind(disk).bind(now).bind(vouches).fetch_one(&mut **tx).await?;
        Ok(leased == 1)
    }
}

#[cfg(test)]
mod tests;
