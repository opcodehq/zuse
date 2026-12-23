//! Workspace-row serialized delivery. Lease expiry never authorizes tool replay.
use super::*;
use crate::access::Access;
use sqlx::Row;
use zuse_protocol::cloud_commands::{
    self as wire, CommandActor, CommandEnvelope, LeasePage, LeaseRequest, RuntimeAcknowledgment,
    RuntimeLease,
};

pub const MIGRATION: &str = include_str!("../../migrations/0003_command_mailbox.sql");
mod maintenance;

/// Rejection category, and refusal code, for a sender who lost access.
pub(crate) const SENDER_REVOKED: &str = "organization-access-revoked";
const TERMINAL: &str = "('applied','rejected','expired','cancelled','outcome-unknown')";

impl RuntimeControl {
    pub async fn command_enqueue(
        &self,
        id: &str,
        access: &Access,
        command: CommandEnvelope,
        now: i64,
    ) -> Result<Value, ApiError> {
        self.enqueue_command(id, access, command, now, false).await
    }
    pub(crate) async fn command_enqueue_slack(
        &self,
        id: &str,
        access: &Access,
        command: CommandEnvelope,
        now: i64,
    ) -> Result<Value, ApiError> {
        self.enqueue_command(id, access, command, now, true).await
    }
    async fn enqueue_command(
        &self,
        id: &str,
        access: &Access,
        mut command: CommandEnvelope,
        now: i64,
        slack: bool,
    ) -> Result<Value, ApiError> {
        if !matches!(
            command.kind.as_str(),
            "zuse.session.interrupt" | "zuse.session.stop-background-task"
        ) {
            self.require_workspace_plan(&access.owner_id, now).await?;
        }
        // Intern calls are sealed by the server only, after its access check.
        if command.workspace_id != id
            || !command.eligible()
            || command.kind == zuse_protocol::intern_relay::KIND
        {
            return Err(ApiError::bad_request("cloud_command_not_eligible"));
        }
        self.scope_access(id, Some(&access.actor.account_id), true)
            .await?;
        let mut tx = self.pool.begin().await?;
        let (row, generation, _) = locked_workspace(&mut tx, id).await?;
        authorize(&row, access, true)?;
        if super::task_commands::command_mode(&row) {
            return Err(ApiError::conflict("server_command_admission_required"));
        }
        if blocked(&row)
            || row["desired_state"] == "archived"
            || row["request_config"]["cloudMailboxLifecyclePending"]["action"] == "archive"
        {
            return Err(ApiError::conflict("cloud_workspace_unavailable"));
        }
        if row["request_config"]["runtimeRpcProtocol"] != zuse_protocol::cloud_gateway::RUST_RPC
            || row["request_config"]["rustCommandMailboxEnabled"] != true
        {
            return Err(ApiError::conflict("cloud_command_runtime_update_required"));
        }
        if wire::is_session_command_kind(&command.kind) && !native_commands_accepted(&row) {
            return Err(ApiError::conflict("cloud_command_runtime_update_required"));
        }
        if command.destruction_fence != destruction_fence(&row) {
            return Err(ApiError::conflict("cloud_command_fence_stale"));
        }
        // Derive identity from fresh authorization; ingress markers are server owned.
        let member = access.command_principal();
        command.actor = if slack {
            Some(CommandActor::Slack { member })
        } else {
            member.map(CommandActor::Member)
        }
        .map(|actor| actor.to_value());
        mailbox(&mut tx, id).await?;
        if let Some(existing) = sqlx::query("SELECT command_id,fingerprint,state,workspace_sequence,revision,accepted_at FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND command_id=$2")
            .bind(id).bind(&command.command_id).fetch_optional(&mut *tx).await? {
            if existing.get::<String,_>("fingerprint") != command.fingerprint {
                return Err(ApiError::conflict("command-fingerprint-mismatch"));
            }
            if matches!(existing.get::<String,_>("state").as_str(), "accepted"|"waiting-for-runtime") {
                enqueue_wake(&mut tx,id,generation,&command.command_id,now).await?;
            }
            let result = acceptance(&existing);
            tx.commit().await?;
            return Ok(result);
        }
        let (count,bytes):(i64,i64)=sqlx::query_as(&format!("SELECT COUNT(*),COALESCE(SUM(envelope_bytes),0)::bigint FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND state NOT IN {TERMINAL}"))
            .bind(id).fetch_one(&mut *tx).await?;
        let envelope = serde_json::to_value(&command)
            .map_err(|_| ApiError::bad_request("cloud_command_not_eligible"))?;
        let size = serde_json::to_vec(&envelope)
            .map_err(|_| ApiError::bad_request("cloud_command_not_eligible"))?
            .len() as i64;
        if count >= wire::MAX_NONTERMINAL || bytes + size > wire::MAX_MAILBOX_BYTES {
            return Err(ApiError::conflict("cloud_mailbox_full"));
        }
        let (sequence,revision):(i64,i64)=sqlx::query_as("UPDATE zuse_rust_mailboxes SET sequence=sequence+1,revision=revision+1 WHERE workspace_id=$1 RETURNING sequence,revision")
            .bind(id).fetch_one(&mut *tx).await?;
        sqlx::query("INSERT INTO zuse_rust_mailbox_commands (workspace_id,command_id,workspace_sequence,revision,lane,fingerprint,envelope,envelope_bytes,state,accepted_at,updated_at) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,'accepted',$9,$9)")
            .bind(id).bind(&command.command_id).bind(sequence).bind(revision).bind(format!("session:{}",command.session_id)).bind(&command.fingerprint).bind(envelope).bind(size).bind(now).execute(&mut *tx).await?;
        enqueue_wake(&mut tx, id, generation, &command.command_id, now).await?;
        tx.commit().await?;
        let _ = self.mailbox_changes.send(Arc::from(id));
        Ok(
            json!({"commandId":command.command_id,"workspaceSequence":sequence,"revision":revision,"acceptedAt":now,"state":"accepted"}),
        )
    }
    /// Reads and cancellation never contact the provider or resume compute.
    pub async fn command_status(
        &self,
        id: &str,
        access: &Access,
        command: &str,
        cancel: bool,
        now: i64,
    ) -> Result<Value, ApiError> {
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace(&mut tx, id).await?;
        authorize(&row, access, cancel)?;
        mailbox(&mut tx, id).await?;
        let existing = status_row(&mut tx, id, command).await?;
        if cancel
            && !existing["everLeased"].as_bool().unwrap_or(true)
            && matches!(
                existing["state"].as_str(),
                Some("accepted" | "waiting-for-runtime" | "blocked")
            )
        {
            change(
                &mut tx,
                id,
                command,
                "state='cancelled',category='client-cancelled'",
                now,
            )
            .await?;
        }
        let status = status_row(&mut tx, id, command).await?;
        tx.commit().await?;
        if cancel {
            let _ = self.mailbox_changes.send(Arc::from(id));
        }
        Ok(status)
    }
    pub async fn command_watch(
        &self,
        id: &str,
        access: &Access,
        after: i64,
    ) -> Result<Value, ApiError> {
        if !(0..=9_007_199_254_740_991).contains(&after) {
            return Err(ApiError::bad_request("invalid_mailbox_revision"));
        }
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace(&mut tx, id).await?;
        authorize(&row, access, false)?;
        mailbox(&mut tx, id).await?;
        let revision: i64 =
            sqlx::query_scalar("SELECT revision FROM zuse_rust_mailboxes WHERE workspace_id=$1")
                .bind(id)
                .fetch_one(&mut *tx)
                .await?;
        let rows=sqlx::query("SELECT command_id,revision FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND revision>$2 ORDER BY revision LIMIT 100")
            .bind(id).bind(after).fetch_all(&mut *tx).await?;
        let mut changes = Vec::new();
        let mut next = after;
        for row in rows {
            next = row.get("revision");
            changes.push(status_row(&mut tx, id, &row.get::<String, _>("command_id")).await?);
        }
        tx.commit().await?;
        Ok(
            json!({"changes":changes,"nextRevision":if next==after{revision}else{next},"resetRequired":after>revision}),
        )
    }
    pub async fn command_data_key(&self, id: &str, access: &Access) -> Result<Value, ApiError> {
        let mut tx = self.pool.begin().await?;
        let (mut row, _, _) = locked_workspace(&mut tx, id).await?;
        authorize(&row, access, true)?;
        if row["desired_state"] == "deleted"
            || matches!(row["state"].as_str(), Some("deleting" | "deleted"))
            || row["request_config"]["cloudMailboxLifecyclePending"]["action"] == "delete"
            || row["request_config"]["cloudMailboxLifecycleDelivered"]["action"] == "delete"
        {
            return Err(ApiError::conflict("cloud_workspace_unavailable"));
        }
        // Install before the first guest exists. The workspace lock prevents key rotation on retry.
        if row["wrapped_transcript_key"].is_null() {
            let (_, wrapped) = self
                .master
                .create_transcript_key(&access.owner_id, id)
                .map_err(ApiError::unavailable_because(
                    "cloud_transcript_key_unavailable",
                ))?;
            sqlx::query("UPDATE api_cloud_workspaces SET wrapped_transcript_key=$2,revision=revision+1,updated_at=GREATEST(updated_at+1,$3) WHERE workspace_id=$1")
                .bind(id).bind(&wrapped).bind(chrono::Utc::now().timestamp_millis()).execute(&mut *tx).await?;
            row["wrapped_transcript_key"] = json!(wrapped);
        }
        let wrapped = row["wrapped_transcript_key"]
            .as_str()
            .ok_or_else(|| ApiError::unavailable("cloud_transcript_key_unavailable"))?;
        let key = self
            .master
            .open_transcript_key(&access.owner_id, id, wrapped)
            .map_err(ApiError::unavailable_because(
                "cloud_transcript_key_unavailable",
            ))?;
        let enabled = !blocked(&row)
            && row["desired_state"] != "archived"
            && row["request_config"]["runtimeRpcProtocol"]
                == zuse_protocol::cloud_gateway::RUST_RPC
            && row["request_config"]["rustCommandMailboxEnabled"] == true;
        tx.commit().await?;
        Ok(
            json!({"workspaceId":id,"encodedKey":key.as_str(),"keyVersion":1,"destructionFence":destruction_fence(&row),"mailboxEnabled":enabled,"sessionCommandVersion":if native_commands_accepted(&row){Some(1)}else{None}}),
        )
    }
    /// Every mailbox change bumps this. The gateway compares it to tell the
    /// attached runtime "you have a command" without reading any command.
    pub(crate) async fn mailbox_revision(&self, id: &str) -> Result<i64, ApiError> {
        let revision: Option<i64> =
            sqlx::query_scalar("SELECT revision FROM zuse_rust_mailboxes WHERE workspace_id=$1")
                .bind(id)
                .fetch_optional(&self.pool)
                .await?;
        Ok(revision.unwrap_or(0))
    }
    /// Whether `sender` may still send commands to an organization computer
    /// owned by `owner` (and, given its row, to that chat). The one sender
    /// check: Slack runs it before it creates or messages a computer, and the
    /// lease runs it again before the computer receives the command, so the
    /// two can't disagree. `Forbidden` means the sender lost access.
    pub(crate) async fn admit_command_sender(
        &self,
        owner: &str,
        chat: Option<&Value>,
        sender: &wire::CommandPrincipal,
    ) -> Result<(), ApiError> {
        let access = self.scope_actor(owner, &sender.subject).await?;
        let current = access.command_principal();
        if current.is_none_or(|current| {
            current.membership_id != sender.membership_id
                || current.organization_id != sender.organization_id
        }) || !access
            .workspace_role()
            .is_some_and(zuse_protocol::workspace_account::WorkspaceRole::can_run)
        {
            return Err(ApiError::forbidden(SENDER_REVOKED));
        }
        if let Some(row) = chat {
            crate::access::WorkspaceChat::from_row(row)?
                .authorize_at(&access, crate::access::ChatOperation::Write, None)?
                .ok_or_else(|| ApiError::forbidden(SENDER_REVOKED))?;
        }
        Ok(())
    }
    /// Everything delivery checks about a Slack sender before Slack creates
    /// a computer or queues a message on one: the workspace plan the
    /// computer needs to take work, and [`Self::admit_command_sender`].
    /// `workspace` is the thread's existing computer, if any.
    pub(crate) async fn admit_slack_sender(
        &self,
        access: &Access,
        workspace: Option<&str>,
        now: i64,
    ) -> Result<(), ApiError> {
        self.require_workspace_plan(&access.owner_id, now).await?;
        let Some(sender) = access.command_principal() else {
            return Ok(());
        };
        let chat: Option<Value> = match workspace {
            Some(id) => {
                sqlx::query_scalar(
                    "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1",
                )
                .bind(id)
                .fetch_optional(&self.pool)
                .await?
            }
            None => None,
        };
        self.admit_command_sender(&access.owner_id, chat.as_ref(), &sender)
            .await
    }
    /// Release a computer whose only work so far, a Slack request, was just
    /// refused: nothing ever reached it, so nothing on it would ever run. It
    /// sleeps through the ordinary lifecycle like the idle backstop, instead
    /// of staying up, billed, until that fires an hour later. Returns whether
    /// it did; a computer that ever took a command is left alone.
    async fn release_refused_launch_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        generation: i64,
        now: i64,
    ) -> Result<bool, ApiError> {
        let id = required(row, "workspace_id")?;
        let used: bool = sqlx::query_scalar(&format!("SELECT EXISTS(SELECT 1 FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND (ever_leased OR state NOT IN {TERMINAL}))"))
            .bind(id)
            .fetch_one(&mut **tx)
            .await?;
        if used || row["desired_state"] != "ready" {
            return Ok(false);
        }
        let released = super::lifecycle::backstop::force_sleep_tx(
            tx,
            row,
            generation,
            now,
            "rustRefusedLaunch",
        )
        .await?
        .is_some();
        if released {
            tracing::warn!(workspace = %id, "Cloud computer released: its first Slack request was refused");
        }
        Ok(released)
    }
    #[tracing::instrument(name="cloud_runtime_request", skip_all, fields(workspace=%id, operation="command_lease"))]
    pub async fn command_lease(
        &self,
        id: &str,
        credential: &str,
        request: &LeaseRequest,
        now: i64,
    ) -> Result<LeasePage, ApiError> {
        if request.settings_after.is_some_and(|v| v < 0)
            || request.storage_incarnation_id.is_empty()
            || request.storage_incarnation_id.len() > 512
            || request.wait_ms.is_some_and(|v| v > wire::WATCH_MAX_WAIT_MS)
            || request.max_items.is_some_and(|v| v == 0 || v > 16)
            || request
                .after_revision
                .is_some_and(|v| !(0..=9_007_199_254_740_991).contains(&v))
        {
            return Err(ApiError::bad_request("cloud_mailbox_revision_invalid"));
        }
        // Authenticate the runtime before any external membership lookup.
        let early: Value = sqlx::query_scalar(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("cloud_workspace_not_found"))?;
        runtime_auth(&early, credential, now)?;
        let organization = self.scope_access(id, None, true).await?.is_some();
        let mut revoked_commands = Vec::new();
        if organization {
            let queued:Vec<(String,Value)>=sqlx::query_as("SELECT command_id,envelope FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND state IN ('accepted','waiting-for-runtime') ORDER BY workspace_sequence LIMIT 64").bind(id).fetch_all(&self.pool).await?;
            let owner = required(&early, "account_id")?;
            for (command, envelope) in queued {
                // Every actor kind (an app member, or Slack acting for one)
                // resolves to the member whose access is re-checked here.
                let Some(sender) = wire::command_principal(envelope.get("actor")) else {
                    revoked_commands.push((command, envelope));
                    continue;
                };
                match self
                    .admit_command_sender(owner, Some(&early), &sender)
                    .await
                {
                    Ok(()) => {}
                    Err(error) if error.status == axum::http::StatusCode::FORBIDDEN => {
                        revoked_commands.push((command, envelope))
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        let mut tx = self.pool.begin().await?;
        let (row, generation, _) = locked_workspace(&mut tx, id).await?;
        runtime_auth(&row, credential, now)?;
        if row["request_config"]["rustCommandMailboxEnabled"] != true {
            return Err(ApiError::conflict("cloud_command_mailbox_disabled"));
        }
        if blocked(&row)
            || super::repair::leases_blocked(&row)
            || super::lifecycle::valid_memory_recovery(&row)
            || super::recreation::leases_blocked(&row)
            || row["desired_state"] != "ready"
            || (row["state"] != "ready" && !Self::early_agent_ready(&row))
            || row["runtime_state"] != "online"
            || !storage_enrolled(&row)
            || row["request_config"]["cloudMailboxLifecyclePending"]["action"] == "archive"
        {
            return Err(ApiError::conflict("cloud_workspace_runtime_not_ready"));
        }
        if row["request_config"]["rustRuntimeStorage"]["storageIncarnationId"]
            != request.storage_incarnation_id
        {
            return Err(ApiError::conflict("runtime-storage-replaced"));
        }
        if task_commands::command_mode(&row) {
            let (policy, _) = self.task_policy_tx(&mut tx, &row).await?;
            if policy.catalog.id == zuse_protocol::HarnessId::Zuse
                && !super::capabilities::RuntimeCapabilities::recorded(&row)
                    .has(zuse_protocol::cloud_catalog::NATIVE_MODELS_CAPABILITY)
            {
                let waiting = self
                    .demand_runtime_update(
                        &mut tx,
                        &row,
                        zuse_protocol::cloud_catalog::NATIVE_MODELS_CAPABILITY,
                        now,
                    )
                    .await;
                tx.commit().await?;
                return Err(waiting);
            }
        }
        let sandbox = required(&row, "provider_sandbox_id")?;
        if row["request_config"]["rustStorageEnrollment"]["storageIncarnationId"]
            .as_str()
            .is_some_and(|v| v != request.storage_incarnation_id)
        {
            return Err(ApiError::conflict("runtime-storage-replaced"));
        }
        mailbox(&mut tx, id).await?;
        let mut refused_slack = false;
        for (command, envelope) in &revoked_commands {
            let pending:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND command_id=$2 AND state IN ('accepted','waiting-for-runtime') AND NOT ever_leased)").bind(id).bind(command).fetch_one(&mut *tx).await?;
            if pending {
                change(
                    &mut tx,
                    id,
                    command,
                    &format!("state='rejected',category='{SENDER_REVOKED}'"),
                    now,
                )
                .await?;
                refused_slack |= CommandActor::parse(envelope.get("actor"))
                    .is_some_and(|actor| actor.is_slack());
            }
        }
        // A computer Slack started for a request that was then refused must
        // not stay up with nothing to do: release it now.
        if refused_slack
            && self
                .release_refused_launch_tx(&mut tx, &row, generation, now)
                .await?
        {
            tx.commit().await?;
            super::lifecycle::wakeup::send();
            let _ = self.mailbox_changes.send(Arc::from(id));
            return Err(ApiError::conflict("cloud_workspace_runtime_not_ready"));
        }

        let fence_required = maintenance::run(
            &mut tx,
            id,
            destruction_fence(&row),
            generation,
            &request.storage_incarnation_id,
            now,
        )
        .await?;
        let canonical = super::task_commands::command_mode(&row);
        if canonical {
            self.task_fence_previous_executions_tx(
                &mut tx,
                &row,
                generation,
                &request.storage_incarnation_id,
                now,
            )
            .await?;
        }
        let execution_guard = if canonical {
            super::task_commands::dispatch::EXECUTION_GUARD
        } else {
            ""
        };
        let fifo_guard = if canonical {
            format!(
                " AND (c.lane LIKE 'task-execution:%' OR NOT EXISTS (SELECT 1 FROM zuse_rust_mailbox_commands prior WHERE prior.workspace_id=c.workspace_id AND prior.lane=c.lane AND prior.workspace_sequence<c.workspace_sequence AND prior.state NOT IN {TERMINAL}))"
            )
        } else {
            format!(
                " AND NOT EXISTS (SELECT 1 FROM zuse_rust_mailbox_commands prior WHERE prior.workspace_id=c.workspace_id AND prior.lane=c.lane AND prior.workspace_sequence<c.workspace_sequence AND prior.state NOT IN {TERMINAL})"
            )
        };
        // A new chat's first turn waits for files still uploading.
        let asset_guard = if canonical && self.asset_release_ready(&mut *tx).await? {
            super::assets::pending_asset_guard(
                now - zuse_protocol::cloud_assets::PENDING_ASSET_WAIT_MS,
            )
        } else {
            String::new()
        };
        let billing_required = crate::billing::workspace_plan::billing_required(
            &mut *tx,
            required(&row, "account_id")?,
            now,
        )
        .await?;
        let control_filter = if request.control_only || billing_required {
            " AND c.envelope->>'kind' IN ('zuse.session.interrupt','zuse.session.respond-input','zuse.session.stop-background-task')"
        } else {
            ""
        };
        let swap_schema = *self
            .update_swap_schema_ready
            .get_or_try_init(|| async {
                sqlx::query_scalar::<_, bool>(
                    "SELECT to_regclass('zuse_rust_update_swaps') IS NOT NULL",
                )
                .fetch_one(&mut *tx)
                .await
            })
            .await?;
        let swap_guard = if swap_schema {
            " AND NOT EXISTS(SELECT 1 FROM zuse_rust_update_swaps s WHERE s.workspace_id=c.workspace_id AND s.expires_at>$3)"
        } else {
            " AND $3::bigint IS NOT NULL"
        };
        // A page of deferred initial turns must not starve runnable work in
        // other chats. Preserve per-chat FIFO, but revisit known refusals last.
        let deferred_order = if canonical {
            "EXISTS(SELECT 1 FROM zuse_rust_task_command_execution e WHERE e.workspace_id=c.workspace_id AND e.command_id=c.command_id AND e.error_code IS NOT NULL),"
        } else {
            ""
        };
        let completed_swap = if swap_schema {
            if let Some(token) = &request.complete_swap_token {
                sqlx::query("DELETE FROM zuse_rust_update_swaps WHERE workspace_id=$1 AND token=$2")
                    .bind(id)
                    .bind(token)
                    .execute(&mut *tx)
                    .await?
                    .rows_affected()
                    > 0
            } else {
                false
            }
        } else {
            false
        };
        if completed_swap {
            Self::hint_update_mailbox_tx(&mut tx, id).await?;
        }
        let swap_until: Option<i64> = if swap_schema {
            sqlx::query_scalar("SELECT expires_at FROM zuse_rust_update_swaps WHERE workspace_id=$1 AND expires_at>$2").bind(id).bind(now).fetch_optional(&mut *tx).await?
        } else {
            None
        };
        let page_limit = request.max_items.unwrap_or(16);
        let mut leases = Vec::new();
        if !fence_required {
            let candidates=sqlx::query(&format!("SELECT command_id,envelope,workspace_sequence FROM zuse_rust_mailbox_commands c WHERE workspace_id=$1 AND state IN ('accepted','waiting-for-runtime') AND ($2 OR envelope->>'kind' NOT IN ('zuse.session.run','zuse.session.steer','zuse.session.interrupt','zuse.session.respond-input','zuse.session.stop-background-task')){fifo_guard}{execution_guard}{asset_guard}{control_filter}{swap_guard} ORDER BY {deferred_order}workspace_sequence LIMIT {page_limit}"))
                .bind(id).bind(native_commands_supported(&row)).bind(now).fetch_all(&mut *tx).await?;
            for candidate in candidates {
                let command_id: String = candidate.get("command_id");
                let token = uuid::Uuid::new_v4().to_string();
                let deadline = now + wire::LEASE_TTL_MS;
                // An Intern call is not a turn: it has no execution to bind.
                let intern_call = candidate.get::<Value, _>("envelope")["kind"]
                    == zuse_protocol::intern_relay::KIND;
                if canonical && !intern_call {
                    if !self
                        .task_cli_ready_tx(&mut tx, &row, candidate.get("envelope"), now)
                        .await?
                    {
                        continue;
                    }
                    self.task_lease_dispatch_tx(
                        &mut tx,
                        id,
                        &command_id,
                        &token,
                        deadline,
                        generation,
                        sandbox,
                        &request.storage_incarnation_id,
                        now,
                    )
                    .await?;
                } else {
                    let revision = next_revision(&mut tx, id).await?;
                    sqlx::query("UPDATE zuse_rust_mailbox_commands SET state='leased',ever_leased=true,lease_token=$3,lease_deadline=$4,runtime_generation=$5,provider_sandbox_id=$6,storage_incarnation_id=$7,revision=$8,updated_at=$9 WHERE workspace_id=$1 AND command_id=$2")
                        .bind(id).bind(&command_id).bind(&token).bind(deadline).bind(generation).bind(sandbox).bind(&request.storage_incarnation_id).bind(revision).bind(now).execute(&mut *tx).await?;
                }
                leases.push(RuntimeLease {
                    command: serde_json::from_value(candidate.get("envelope")).map_err(
                        ApiError::unavailable_because("cloud_mailbox_envelope_invalid"),
                    )?,
                    workspace_sequence: candidate.get("workspace_sequence"),
                    lease_token: token,
                    lease_deadline: deadline,
                    runtime_generation: generation,
                    provider_sandbox_id: sandbox.into(),
                    storage_incarnation_id: request.storage_incarnation_id.clone(),
                });
            }
        }
        // A fenced mailbox names this computer's unanswered expired leases so
        // the runtime can answer them; otherwise one lease granted to a poll
        // whose process was gone (an in-place update swap) fences every later
        // command until the computer is relaunched (ZUSE-303).
        let mut expired = Vec::new();
        if fence_required {
            let rows=sqlx::query("SELECT envelope,workspace_sequence,lease_token,lease_deadline FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND state='lease-expired-awaiting-fence' AND lease_token IS NOT NULL AND runtime_generation=$2 AND provider_sandbox_id=$3 AND storage_incarnation_id=$4 ORDER BY workspace_sequence LIMIT 16")
                .bind(id).bind(generation).bind(sandbox).bind(&request.storage_incarnation_id).fetch_all(&mut *tx).await?;
            for row in rows {
                expired.push(RuntimeLease {
                    command: serde_json::from_value(row.get("envelope")).map_err(
                        ApiError::unavailable_because("cloud_mailbox_envelope_invalid"),
                    )?,
                    workspace_sequence: row.get("workspace_sequence"),
                    lease_token: row.get("lease_token"),
                    lease_deadline: row.get::<Option<i64>, _>("lease_deadline").unwrap_or(now),
                    runtime_generation: generation,
                    provider_sandbox_id: sandbox.into(),
                    storage_incarnation_id: request.storage_incarnation_id.clone(),
                });
            }
        }
        let (count, revision):(i64,i64)=sqlx::query_as(&format!("SELECT (SELECT COUNT(*) FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND state NOT IN {TERMINAL}),revision FROM zuse_rust_mailboxes WHERE workspace_id=$1"))
            .bind(id).fetch_one(&mut *tx).await?;
        let settings = self
            .settings_since_tx(&mut tx, &row, request.settings_after)
            .await?;
        tx.commit().await?;
        if !leases.is_empty() || completed_swap {
            let _ = self.mailbox_changes.send(Arc::from(id));
        }
        Ok(LeasePage {
            swap_retry_after_ms: swap_until.map(|until| ((until - now) as u64).min(1000)),
            leases,
            nonterminal_count: count,
            mailbox_revision: revision,
            fence_required,
            expired,
            settings,
        })
    }
    #[tracing::instrument(name="cloud_runtime_request", skip_all, fields(workspace=%id, operation="command_ack"))]
    pub async fn command_ack(
        &self,
        id: &str,
        credential: &str,
        ack: &RuntimeAcknowledgment,
        now: i64,
    ) -> Result<Value, ApiError> {
        if ack.result_iv.as_ref().map_or(0, |v| v.len())
            + ack.result_ciphertext.as_ref().map_or(0, |v| v.len())
            > wire::MAX_ENVELOPE_BYTES
            || ack.category.as_ref().is_some_and(|v| v.len() > 256)
        {
            return Err(ApiError::bad_request("command-result-too-large"));
        }
        let mut tx = self.pool.begin().await?;
        let (row, generation, _) = locked_workspace(&mut tx, id).await?;
        runtime_auth(&row, credential, now)?;
        mailbox(&mut tx, id).await?;
        let current = status_row(&mut tx, id, &ack.command_id).await?;
        if current["fingerprint"] != ack.fingerprint {
            return Err(ApiError::conflict("command-fingerprint-mismatch"));
        }
        if terminal(current["state"].as_str().unwrap_or("")) {
            tx.commit().await?;
            return Ok(current);
        }
        let lease=sqlx::query("SELECT lease_token,runtime_generation,provider_sandbox_id,storage_incarnation_id FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND command_id=$2")
            .bind(id).bind(&ack.command_id).fetch_one(&mut *tx).await?;
        if !matches!(
            current["state"].as_str(),
            Some("leased" | "lease-expired-awaiting-fence")
        ) || lease.get::<Option<String>, _>("lease_token").as_deref() != Some(&ack.lease_token)
            || lease.get::<Option<i64>, _>("runtime_generation") != Some(generation)
            || row["request_config"]["rustRuntimeStorage"]["storageIncarnationId"]
                != serde_json::to_value(lease.get::<Option<String>, _>("storage_incarnation_id"))
                    .unwrap_or(Value::Null)
            || row["provider_sandbox_id"]
                != serde_json::to_value(lease.get::<Option<String>, _>("provider_sandbox_id"))
                    .unwrap_or(Value::Null)
        {
            return Err(ApiError::conflict("stale-runtime-lease"));
        }
        let revision = next_revision(&mut tx, id).await?;
        let state = serde_json::to_value(ack.state).expect("state");
        sqlx::query("UPDATE zuse_rust_mailbox_commands SET state=$3,category=$4,result_iv=$5,result_ciphertext=$6,lease_token=NULL,lease_deadline=NULL,revision=$7,updated_at=$8 WHERE workspace_id=$1 AND command_id=$2")
            .bind(id).bind(&ack.command_id).bind(state.as_str().expect("state string")).bind(&ack.category).bind(&ack.result_iv).bind(&ack.result_ciphertext).bind(revision).bind(now).execute(&mut *tx).await?;
        if super::task_commands::command_mode(&row) {
            self.task_delivery_fact_tx(&mut tx, id, ack, now).await?;
        }
        if ack.state == zuse_protocol::cloud_commands::AcknowledgmentState::Applied {
            super::stamp_initial_command_timing(
                &mut tx,
                id,
                &ack.command_id,
                "messageAcceptedAt",
                now,
            )
            .await?;
        }
        let result = status_row(&mut tx, id, &ack.command_id).await?;
        tx.commit().await?;
        if super::task_commands::command_mode(&row) {
            self.notify_task_drain();
        } else {
            let _ = self.mailbox_changes.send(Arc::from(id));
        }
        Ok(result)
    }
}
fn authorize(row: &Value, access: &Access, edit: bool) -> Result<(), ApiError> {
    if row["account_id"] != access.owner_id {
        return Err(ApiError::not_found("cloud_workspace_not_found"));
    }
    let permission = access.workspace_permission(&access.owner_id, &row["request_config"])?;
    if edit && permission != crate::access::Permission::Edit {
        return Err(ApiError::forbidden("workspace_access_denied"));
    }
    Ok(())
}
pub(super) fn runtime_auth(row: &Value, credential: &str, now: i64) -> Result<(), ApiError> {
    if !enrollment_matches(row)
        || row["runtime_credential_hash"]
            .as_str()
            .is_none_or(|v| !equal(v, &hash(credential)))
        || row["request_config"]["runtimeCredentialExpiresAtMs"]
            .as_i64()
            .unwrap_or(0)
            <= now
        || row["request_config"]["runtimeRpcProtocol"] != zuse_protocol::cloud_gateway::RUST_RPC
        || row["desired_state"] == "deleted"
        || matches!(row["state"].as_str(), Some("deleted" | "deleting"))
        || row["request_config"]["cloudMailboxLifecyclePending"]["action"] == "delete"
        || row["request_config"]["cloudMailboxLifecycleDelivered"]["action"] == "delete"
    {
        super::log_fence(
            "runtime_auth",
            row["workspace_id"].as_str().unwrap_or(""),
            row,
            credential,
            now,
        );
        return Err(ApiError::unauthorized("workspace_runtime_fenced"));
    }
    Ok(())
}
pub(super) fn destruction_fence(row: &Value) -> i64 {
    let config = &row["request_config"];
    [
        config["destructionFence"].as_i64(),
        config["cloudMailboxLifecyclePending"]["destructionFence"].as_i64(),
        config["cloudMailboxLifecycleDelivered"]["destructionFence"].as_i64(),
    ]
    .into_iter()
    .flatten()
    .filter(|v| *v >= 0)
    .max()
    .unwrap_or(0)
}
fn terminal(state: &str) -> bool {
    matches!(
        state,
        "applied" | "rejected" | "expired" | "cancelled" | "outcome-unknown"
    )
}
fn acceptance(row: &sqlx::postgres::PgRow) -> Value {
    let state: String = row.get("state");
    json!({"commandId":row.get::<String,_>("command_id"),"workspaceSequence":row.get::<i64,_>("workspace_sequence"),"revision":row.get::<i64,_>("revision"),"acceptedAt":row.get::<i64,_>("accepted_at"),"state":if matches!(state.as_str(),"waiting-for-runtime"|"blocked"){state.as_str()}else{"accepted"}})
}
async fn enqueue_wake(
    tx: &mut Transaction<'_, Postgres>,
    id: &str,
    generation: i64,
    command: &str,
    now: i64,
) -> Result<(), ApiError> {
    let key = format!(
        "mailbox-wake:{}",
        hash(&json!([id, generation, command]).to_string())
    );
    crate::jobs::enqueue(
        tx,
        &key,
        "mailbox-wake",
        id,
        generation,
        &json!({"workspaceId":id,"commandId":command}),
        now,
    )
    .await?;
    Ok(())
}
async fn mailbox(tx: &mut Transaction<'_, Postgres>, id: &str) -> Result<(), ApiError> {
    sqlx::query("INSERT INTO zuse_rust_mailboxes(workspace_id) VALUES ($1) ON CONFLICT DO NOTHING")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}
/// The next number in the one order of changes on this computer, for a change
/// of a conversation's settings. It also ends the computer's waiting poll.
pub(super) async fn settings_revision(
    tx: &mut Transaction<'_, Postgres>,
    id: &str,
) -> Result<i64, ApiError> {
    mailbox(tx, id).await?;
    next_revision(tx, id).await
}
/// A turn of this conversation ended. A run sealed while it was going could
/// not be leased; the change ends the computer's waiting poll so it asks now,
/// not at its next minute.
pub(super) async fn lane_freed_tx(
    tx: &mut Transaction<'_, Postgres>,
    id: &str,
    session: &str,
) -> Result<(), ApiError> {
    sqlx::query("UPDATE zuse_rust_mailboxes SET revision=revision+1 WHERE workspace_id=$1 AND EXISTS(SELECT 1 FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND lane='task-execution:'||$2 AND state IN ('accepted','waiting-for-runtime'))")
        .bind(id).bind(session).execute(&mut **tx).await?;
    Ok(())
}
async fn next_revision(tx: &mut Transaction<'_, Postgres>, id: &str) -> Result<i64, ApiError> {
    Ok(sqlx::query_scalar("UPDATE zuse_rust_mailboxes SET revision=revision+1 WHERE workspace_id=$1 RETURNING revision").bind(id).fetch_one(&mut **tx).await?)
}
pub(super) async fn change(
    tx: &mut Transaction<'_, Postgres>,
    id: &str,
    command: &str,
    assignment: &str,
    now: i64,
) -> Result<(), ApiError> {
    let revision = next_revision(tx, id).await?;
    sqlx::query(&format!("UPDATE zuse_rust_mailbox_commands SET {assignment},revision=$3,updated_at=$4 WHERE workspace_id=$1 AND command_id=$2"))
        .bind(id).bind(command).bind(revision).bind(now).execute(&mut **tx).await?;
    Ok(())
}
async fn status_row(
    tx: &mut Transaction<'_, Postgres>,
    id: &str,
    command: &str,
) -> Result<Value, ApiError> {
    let row=sqlx::query("SELECT command_id,workspace_sequence,revision,fingerprint,state,ever_leased,updated_at,accepted_at,category,result_iv,result_ciphertext FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND command_id=$2")
        .bind(id).bind(command).fetch_optional(&mut **tx).await?.ok_or_else(||ApiError::not_found("command-not-found"))?;
    let mut value = json!({"commandId":row.get::<String,_>("command_id"),"workspaceSequence":row.get::<i64,_>("workspace_sequence"),"revision":row.get::<i64,_>("revision"),"fingerprint":row.get::<String,_>("fingerprint"),"state":row.get::<String,_>("state"),"everLeased":row.get::<bool,_>("ever_leased"),"updatedAt":row.get::<i64,_>("updated_at"),"acceptedAt":row.get::<i64,_>("accepted_at")});
    for (column, key) in [
        ("category", "category"),
        ("result_iv", "resultIv"),
        ("result_ciphertext", "resultCiphertext"),
    ] {
        if let Some(v) = row.get::<Option<String>, _>(column) {
            value[key] = json!(v);
        }
    }
    Ok(value)
}
