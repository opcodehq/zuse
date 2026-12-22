use super::*;
use zuse_cloud_runtime::mailbox::CommandKey;
use zuse_protocol::{
    cloud_commands::{CloudSessionCommand, CommandEnvelope},
    cloud_runtime_updates as updates,
    session_commands::SessionCommandPayload,
};

fn human_message(action: &wire::Action) -> bool {
    matches!(
        action,
        wire::Action::Submit {
            payload: SessionCommandPayload::Run { .. }
                | SessionCommandPayload::Steer { .. }
                | SessionCommandPayload::ChatCommand { .. },
            ..
        } | wire::Action::Queue { .. }
    )
}
/// How a client's message is admitted.
#[derive(Clone, Copy, Debug, Default)]
pub struct Submit {
    /// The client shows server-queued messages: a run that has to wait for
    /// its computer (runtime update, Update computer) is queued, not refused.
    /// See [`updates::QUEUE_WHILE_WAITING`].
    pub queue_while_waiting: bool,
    /// The server took this message in through Slack: its input may carry
    /// the Slack label. Clients may never set one.
    pub slack: bool,
    /// Another agent sent this. Its message waits for the computer's next
    /// wake; a person's queued message wakes the computer.
    pub agent: bool,
}
/// The savepoint a send returns to when its computer can't be woken now, so
/// the message is kept as a queue row instead of a sealed command.
const BEFORE_SEND: &str = "zuse_before_send";
/// Not enough plan, credits or access to run a computer. The sender is told;
/// every other reason a wake can't start only makes the message wait.
fn refuses_send(error: &ApiError) -> bool {
    error.status == axum::http::StatusCode::FORBIDDEN
}
/// A queued message answered as waiting for its computer.
fn still_queued(queue: &str) -> Value {
    json!({"id":queue,"state":"queued","waitingFor":wire::QUEUE_COMPUTER_ASLEEP})
}
impl RuntimeControl {
    pub(super) async fn initialize_task_command_policy_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        intent: &Value,
        now: i64,
    ) -> Result<(), ApiError> {
        if !command_mode(row) {
            return Err(error("server_command_admission_update_required"));
        }
        let id = required(row, "workspace_id")?;
        let owner = required(row, "account_id")?;
        let session = required(row, "initial_session_id")?;
        // Creation holds the managed-base admission fence and has already
        // validated this exact release/candidate. Snapshot its real installed
        // catalogue; installed harness authority stays fixed while model ids evolve.
        let release_id = required(&row["request_config"], "managedReleaseId")?;
        let record:Value=sqlx::query_scalar("SELECT CASE WHEN $3 THEN candidate_manifest ELSE runtime_manifest END FROM cloud_managed_bases WHERE provider=$1 AND release_id=$2").bind(required(row,"provider")?).bind(release_id).bind(row["request_config"]["managedCandidateSha256"].is_string()).fetch_optional(&mut **tx).await?.ok_or_else(||error("cloud_task_managed_policy_required"))?;
        let agent = required(&row["request_config"], "agent")?;
        let canonical = if agent == "claude-code" {
            "claude"
        } else {
            agent
        };
        let (catalog, catalogs) =
            agents::policy_catalogs(&row["request_config"], &record, canonical)?;
        let mut policy = Policy {
            agent: required(&row["request_config"], "agent")?.into(),
            connection_id: agents::policy_connection(
                &row["request_config"],
                agent,
                "agentConnectionId",
            )?,
            connection_owner_id: agents::policy_connection(
                &row["request_config"],
                agent,
                "agentConnectionOwnerId",
            )?,
            runtime_mode: serde_json::from_value(intent["runtimeMode"].clone())
                .map_err(|_| error("cloud_task_policy_invalid"))?,
            initial_model: required(intent, "model")?.into(),
            reasoning: serde_json::from_value(intent["reasoning"].clone())
                .map_err(|_| error("cloud_task_policy_invalid"))?,
            model_options: {
                let mut options = intent["modelOptions"]
                    .as_object()
                    .cloned()
                    .unwrap_or_default();
                super::drop_device_model_options(&mut options);
                options
            },
            catalog,
            catalogs,
        };
        agents::native_launch_catalogs(
            &mut policy.catalog,
            &mut policy.catalogs,
            &policy.agent,
            &policy.initial_model,
        )?;
        policy.seal_initial_model()?;

        let ciphertext = self
            .master
            .seal_api(
                &context(owner, id, "", "policy", "1"),
                &serde_json::to_string(&policy).map_err(|_| error("cloud_task_policy_invalid"))?,
            )
            .map_err(ApiError::unavailable_because(
                "cloud_task_command_encryption_failed",
            ))?;
        sqlx::query("INSERT INTO zuse_rust_task_command_policies(workspace_id,owner_id,policy_revision,ciphertext,created_at,updated_at) VALUES($1,$2,1,$3,$4,$4)").bind(id).bind(owner).bind(ciphertext).bind(now).execute(&mut **tx).await?;
        sqlx::query("INSERT INTO zuse_rust_task_command_sessions(workspace_id,session_id,thread_id,state,created_at) VALUES($1,$2,$3,'active',$4)").bind(id).bind(session).bind(required(row,"chat_id")?).bind(now).execute(&mut **tx).await?;
        Ok(())
    }
    pub(in crate::runtime) async fn task_policy_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
    ) -> Result<(Policy, i64), ApiError> {
        let id = required(row, "workspace_id")?;
        let owner = required(row, "account_id")?;
        let (revision,cipher):(i64,String)=sqlx::query_as("SELECT policy_revision,ciphertext FROM zuse_rust_task_command_policies WHERE workspace_id=$1 AND owner_id=$2").bind(id).bind(owner).fetch_optional(&mut **tx).await?.ok_or_else(||error("cloud_task_policy_missing"))?;
        let text = self
            .master
            .open_api(
                &context(owner, id, "", "policy", &revision.to_string()),
                &cipher,
            )
            .map_err(ApiError::unavailable_because(
                "cloud_task_policy_unavailable",
            ))?;
        let mut policy: Policy = serde_json::from_slice(&text).map_err(
            ApiError::unavailable_because("cloud_task_policy_unavailable"),
        )?;
        if row["request_config"]["agentConnectionId"].as_str() != policy.connection_id.as_deref()
            || row["request_config"]["agentConnectionOwnerId"].as_str()
                != policy.connection_owner_id.as_deref()
            || row["request_config"]["agent"] != policy.agent
        {
            return Err(error("cloud_task_policy_changed"));
        }
        // Policies sealed while a subscription launch dropped the computer's
        // credit models get them back once, under a new revision so a
        // running computer receives the catalog with its next command. A
        // concurrent reader that repaired it first wins; this read still
        // sees the credits.
        if policy.keep_sealed_credits(&row["request_config"]) {
            let next = revision
                .checked_add(1)
                .filter(|r| *r <= 9_007_199_254_740_991)
                .ok_or_else(|| error("cloud_task_policy_invalid"))?;
            return match self
                .save_task_policy_tx(
                    tx,
                    row,
                    &policy,
                    revision,
                    next,
                    chrono::Utc::now().timestamp_millis(),
                )
                .await
            {
                Ok(()) => Ok((policy, next)),
                Err(e) if e.code == "cloud_task_policy_changed" => Ok((policy, revision)),
                Err(e) => Err(e),
            };
        }
        Ok((policy, revision))
    }
    /// Re-seal under the selected revision, serialized by the workspace command lock.
    pub(super) async fn save_task_policy_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        policy: &Policy,
        previous: i64,
        revision: i64,
        now: i64,
    ) -> Result<(), ApiError> {
        let id = required(row, "workspace_id")?;
        let owner = required(row, "account_id")?;
        let ciphertext = self
            .master
            .seal_api(
                &context(owner, id, "", "policy", &revision.to_string()),
                &serde_json::to_string(policy).map_err(|_| error("cloud_task_policy_invalid"))?,
            )
            .map_err(ApiError::unavailable_because(
                "cloud_task_command_encryption_failed",
            ))?;
        let changed = sqlx::query("UPDATE zuse_rust_task_command_policies SET ciphertext=$3,updated_at=$4,policy_revision=$6 WHERE workspace_id=$1 AND owner_id=$2 AND policy_revision=$5")
            .bind(id).bind(owner).bind(ciphertext).bind(now).bind(previous).bind(revision)
            .execute(&mut **tx).await?;
        if changed.rows_affected() != 1 {
            return Err(error("cloud_task_policy_changed"));
        }
        Ok(())
    }
    pub async fn task_command_submit(
        &self,
        id: &str,
        access: &Access,
        request: wire::Request,
        now: i64,
    ) -> Result<Value, ApiError> {
        self.task_command_submit_with(id, access, request, Submit::default(), now)
            .await
    }
    pub async fn task_command_submit_with(
        &self,
        id: &str,
        access: &Access,
        request: wire::Request,
        options: Submit,
        now: i64,
    ) -> Result<Value, ApiError> {
        if !self.task_command_delivery_available().await? {
            return Err(ApiError::unavailable("cloud_task_command_schema_not_ready"));
        }
        validation::request(&request)?;
        if !matches!(
            &request.action,
            wire::Action::Submit {
                payload: zuse_protocol::session_commands::SessionCommandPayload::Interrupt { .. }
                    | zuse_protocol::session_commands::SessionCommandPayload::StopBackgroundTask { .. },
                ..
            } | wire::Action::Delete { .. }
                | wire::Action::CancelEdit { .. }
                | wire::Action::PauseQueue { paused: true }
        ) {
            self.require_workspace_plan(&access.owner_id, now).await?;
        }
        if request.wake == wire::WakePolicy::ExplicitResume {
            self.restore_archived_computer_for_task(id, access, &request.command_id, now)
                .await?;
        }
        // External membership lookup is complete before the workspace lock.
        let fresh = self
            .scope_chat_actor(id, access, crate::access::ChatOperation::Write)
            .await?;
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace_with(&mut tx, id, WorkspaceLock::Command).await?;
        if let Some((_, sharing_policy)) = &fresh
            && !sharing_policy.matches(&row)
        {
            return Err(ApiError::conflict("workspace_sharing_changed"));
        }
        let authorized = fresh.as_ref().map_or(access, |(access, _)| access);
        self.authorize_task_command_row(&row, authorized, true)?;
        let result = self
            .task_command_submit_tx(&mut tx, &row, authorized, &request, options, now)
            .await?;
        tx.commit().await?;
        self.notify_task_drain();
        if request.wake == wire::WakePolicy::ExplicitResume {
            super::super::lifecycle::wakeup::send();
        }
        Ok(result)
    }
    /// A message to an unarchived chat whose computer was deleted after its
    /// archive retention brings a computer back first: the ordinary Resume
    /// path restores a fresh computer from the verified backup (it takes the
    /// ownership lock a restore needs, which command admission does not). The
    /// message is then admitted as usual and waits for that computer.
    pub(in crate::runtime) async fn restore_archived_computer_for_task(
        &self,
        id: &str,
        access: &Access,
        command: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        let row: Option<Value> = sqlx::query_scalar(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else { return Ok(()) };
        if !needs_archive_restore(&row) {
            return Ok(());
        }
        // A replayed command returns its stored acceptance (or its conflict)
        // from admission; only a new message may start a restore.
        let replay: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_actions WHERE workspace_id=$1 AND command_id=$2)")
            .bind(id)
            .bind(command)
            .fetch_one(&self.pool)
            .await?;
        if replay {
            return Ok(());
        }
        let resume = format!("task-restore:{}", hash(command));
        self.lifecycle_action(
            id,
            access,
            zuse_protocol::cloud_lifecycle::Action::Resume,
            Some(&resume),
            now,
        )
        .await?;
        Ok(())
    }
    pub(in crate::runtime) fn authorize_task_command_row(
        &self,
        row: &Value,
        access: &Access,
        edit: bool,
    ) -> Result<(), ApiError> {
        if row["account_id"] != access.owner_id {
            return Err(ApiError::not_found("cloud_workspace_not_found"));
        }
        use crate::access::{ChatOperation, WorkspaceChat};
        WorkspaceChat::from_row(row)?.authorize(
            access,
            if edit {
                ChatOperation::Write
            } else {
                ChatOperation::Read
            },
        )?;
        if !command_mode(row) {
            return Err(error("server_command_admission_update_required"));
        }
        if blocked(row)
            || matches!(row["desired_state"].as_str(), Some("deleted" | "archived"))
            || row["request_config"]["cloudMailboxLifecyclePending"]["action"] == "archive"
        {
            return Err(error("cloud_workspace_unavailable"));
        }
        Ok(())
    }
    pub(in crate::runtime) async fn task_command_submit_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        access: &Access,
        request: &wire::Request,
        options: Submit,
        now: i64,
    ) -> Result<Value, ApiError> {
        validation::request(request)?;
        if !options.slack && validation::carries_source(request) {
            return Err(ApiError::bad_request(
                "cloud_task_message_source_not_allowed",
            ));
        }
        self.authorize_task_command_row(row, access, true)?;
        let id = required(row, "workspace_id")?;
        let owner = &access.owner_id;
        let session_ok:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_sessions WHERE workspace_id=$1 AND session_id=$2 AND state='active')").bind(id).bind(&request.session_id).fetch_one(&mut **tx).await?;
        let run = matches!(
            &request.action,
            wire::Action::Submit {
                payload: SessionCommandPayload::Run { .. },
                ..
            }
        );
        if !session_ok && !matches!(request.action, wire::Action::CreateSession { .. }) {
            // A new Intern's conversation is known from its launch, before
            // its computer registers it: a message to it is kept until then.
            let message = run || matches!(request.action, wire::Action::Queue { .. });
            if !message
                || !self
                    .expect_coordinator_tx(tx, row, &request.session_id, now)
                    .await?
            {
                return Err(error("cloud_task_session_not_registered"));
            }
        }
        let awaiting_computer = self
            .session_awaits_computer_tx(tx, row, &request.session_id)
            .await?;
        let serialized = zeroize::Zeroizing::new(
            serde_json::to_string(request)
                .map_err(|_| ApiError::bad_request("cloud_task_command_invalid"))?,
        );
        let digest = self.master.digest_api(
            &context(
                owner,
                id,
                &request.session_id,
                "action",
                &request.command_id,
            ),
            &serialized,
        );
        if let Some(existing)=sqlx::query("SELECT actor_id,request_digest,acceptance FROM zuse_rust_task_command_actions WHERE workspace_id=$1 AND command_id=$2").bind(id).bind(&request.command_id).fetch_optional(&mut **tx).await? {
            if existing.get::<String,_>("actor_id")!=access.actor.account_id||existing.get::<String,_>("request_digest")!=digest {return Err(error("cloud_task_command_idempotency_conflict"));}
            let mut acceptance: Value = existing.get("acceptance");
            if let Some(fields) = acceptance.as_object_mut() {
                fields.remove("senderMembershipId");
                fields.remove("viewerWake");
            }
            return Ok(acceptance);
        }
        // New user actions reset inactivity in the admission transaction. The
        // idempotent early return above never extends it from a replay.
        self.record_activity_tx(tx, row, now, true).await?;
        if let wire::Action::CreateSession { title } = &request.action {
            if session_ok {
                return Err(error("cloud_task_session_identity_conflict"));
            }
            let metadata = self
                .master
                .seal_api(
                    &context(owner, id, &request.session_id, "session", "metadata"),
                    &json!({"title":title}).to_string(),
                )
                .map_err(ApiError::unavailable_because(
                    "cloud_task_command_encryption_failed",
                ))?;
            sqlx::query("INSERT INTO zuse_rust_task_command_sessions(workspace_id,session_id,thread_id,state,metadata_ciphertext,created_at) VALUES($1,$2,$3,'active',$4,$5)").bind(id).bind(&request.session_id).bind(required(row,"chat_id")?).bind(metadata).bind(now).execute(&mut **tx).await?;
            sqlx::query("INSERT INTO zuse_rust_account_event_outbox(owner_id,kind,resource_id,workspace_id,payload,created_at) VALUES($1,'task-command-progress',$2,$3,'{\"commandAdmissionVersion\":2,\"sessionsChanged\":true}'::jsonb,$4)").bind(owner).bind(&request.session_id).bind(id).bind(now).execute(&mut **tx).await?;
            let acceptance = json!({"commandId":request.command_id,"durablyAdmitted":true,"sessionId":request.session_id,"threadId":row["chat_id"],"createdAt":now});
            self.enqueue_task_drain_tx(tx, row, &request.session_id, now)
                .await?;
            self.save_task_action_tx(tx, id, access, request, &digest, &acceptance, now)
                .await?;
            return Ok(acceptance);
        }
        // A run that only has to wait for its computer is queued instead of
        // refused when the client shows server-queued messages.
        if human_message(&request.action) {
            crate::billing::require_member_capacity(
                tx,
                owner,
                crate::billing::turn_member(row, access.membership.as_ref().map(|m| m.id.as_str())),
                now,
            )
            .await?;
        }
        if let wire::Action::Queue {
            input, message_id, ..
        } = &request.action
            && crate::access::WorkspaceChat::from_row(row)?
                .revision()?
                .is_some_and(|policy| policy.has_other_editors())
            && let SessionCommandPayload::Run {
                request: queued, ..
            } = self
                .queued_run_tx(tx, row, &request.session_id, message_id, input)
                .await?
        {
            // A missing connection is a refusal to this sender. Avoid
            // admitting a queue item that will advertise a shared failure.
            let missing =
                || ApiError::conflict("workspace_model_connection_required_for_shared_edit");
            let agent = queued
                .harness
                .as_ref()
                .and_then(agents::agent)
                .ok_or_else(missing)?;
            if agent == "zuse" {
                self.require_managed_inference_tx(tx, owner, now).await?;
            } else {
                self.bind_task_agent_tx(tx, row, agent)
                    .await?
                    .ok_or_else(missing)?;
            }
        }
        // Codex deferrals are durable even for a sender without the generic
        // runtime-wait flag. The desktop must never poll Current and resend.
        let cli_wait = if !options.queue_while_waiting {
            if let wire::Action::Submit {
                payload: SessionCommandPayload::Run { request: run, .. },
                ..
            } = &request.action
            {
                if let (Some(harness), Some(model)) = (run.harness, run.model.as_deref()) {
                    matches!(catalogs::cli::require_run(tx,id,harness,model).await,Err(error) if error.code==zuse_protocol::cloud_runtime_updates::CODEX_UPDATING)
                } else {
                    false
                }
            } else {
                false
            }
        } else {
            false
        };
        let waiting_run = (options.queue_while_waiting || cli_wait)
            && matches!(
                &request.action,
                wire::Action::Submit {
                    payload: SessionCommandPayload::Run { .. },
                    ..
                }
            );
        let recreating = super::super::recreation::leases_blocked(row);
        if recreating && !waiting_run {
            return Err(error(updates::RECREATING));
        }
        if !recreating && super::super::lifecycle::valid_memory_recovery(row) {
            return Err(error("codex_memory_transport_recovery_required"));
        }
        // A restart (Restart, or setup Retry, including one a send started)
        // brings the runtime back by itself: the message waits for it.
        let restarting = !recreating && waiting_run && super::super::repair::restarting(row);
        if !recreating && !restarting && super::super::repair::leases_blocked(row) {
            return Err(error("runtime_repair_attention_required"));
        }
        // Every referenced asset is committed under this exact owner/workspace;
        // verification reads encrypted manifest rows, never R2/network under lock.
        match &request.action {
            wire::Action::Submit { attachments, .. } => {
                self.verify_launch_assets(tx, owner, id, attachments)
                    .await?
            }
            wire::Action::Queue { input, .. } | wire::Action::Edit { input, .. } => {
                self.verify_launch_assets(tx, owner, id, &input.attachments)
                    .await?
            }
            _ => {}
        }
        let asleep = !recreating && row["desired_state"] != "ready";
        let explicit = request.wake == wire::WakePolicy::ExplicitResume;
        let undo =
            asleep && explicit && (run || matches!(request.action, wire::Action::SendNow { .. }));
        if undo {
            sqlx::query(&format!("SAVEPOINT {BEFORE_SEND}"))
                .execute(&mut **tx)
                .await?;
        }
        let mut acceptance = if recreating {
            self.queue_waiting_run_tx(tx, row, access, request, updates::RECREATING, now)
                .await?
        } else if restarting {
            self.queue_waiting_run_tx(tx, row, access, request, updates::RESTARTING, now)
                .await?
        } else if awaiting_computer && run {
            self.queue_waiting_run_tx(tx, row, access, request, wire::QUEUE_COMPUTER_ASLEEP, now)
                .await?
        } else if awaiting_computer
            && let wire::Action::SendNow { queue_id, .. } | wire::Action::SteerNow { queue_id, .. } =
                &request.action
        {
            // Nothing runs there yet: it goes first once the computer has
            // registered the conversation.
            still_queued(queue_id)
        } else if let Some(value) = self
            .task_queue_action_tx(tx, row, access, request, now)
            .await?
        {
            value
        } else {
            match &request.action {
                wire::Action::Submit {
                    message_id,
                    payload,
                    attachments,
                    based_on,
                } if waiting_run => {
                    // A savepoint, so a refusal for the computer's runtime
                    // leaves nothing behind but the queued message.
                    let mut attempt = sqlx::Acquire::begin(&mut **tx).await?;
                    match self
                        .task_seal_submit_tx(
                            &mut attempt,
                            row,
                            access,
                            &request.command_id,
                            &request.session_id,
                            message_id,
                            payload,
                            attachments,
                            based_on.clone(),
                            now,
                        )
                        .await
                    {
                        Ok(value) => {
                            attempt.commit().await?;
                            value
                        }
                        Err(refused)
                            if refused.code == updates::CODEX_UPDATING
                                || refused.code == updates::RUNTIME_UPDATING
                                || refused.code == updates::RUNTIME_UPDATE_UNAVAILABLE =>
                        {
                            attempt.rollback().await?;
                            self.queue_waiting_run_tx(tx, row, access, request, refused.code, now)
                                .await?
                        }
                        Err(refused) => return Err(refused),
                    }
                }
                wire::Action::Submit {
                    message_id,
                    payload,
                    attachments,
                    based_on,
                } => {
                    self.task_seal_submit_tx(
                        tx,
                        row,
                        access,
                        &request.command_id,
                        &request.session_id,
                        message_id,
                        payload,
                        attachments,
                        based_on.clone(),
                        now,
                    )
                    .await?
                }
                wire::Action::ReviewUnknown {
                    interrupted_command_id,
                } => {
                    let affected=sqlx::query("UPDATE zuse_rust_task_command_execution SET unknown_reviewed=true,updated_at=$4 WHERE workspace_id=$1 AND session_id=$2 AND command_id=$3 AND state='outcome-unknown'").bind(id).bind(&request.session_id).bind(interrupted_command_id).bind(now).execute(&mut **tx).await?;
                    if affected.rows_affected() != 1 {
                        return Err(error("cloud_task_unknown_outcome_not_found"));
                    }
                    json!({"reviewed":true,"interruptedCommandId":interrupted_command_id})
                }
                _ => return Err(error("cloud_task_queue_delivery_update_required")),
            }
        };
        // The message is recorded first; the wake follows in a savepoint. A
        // wake that can't start now leaves the message queued with the reason
        // and the drain starts it later, once per message. Only a missing
        // plan, credits or access refuses the send. A recreation brings the
        // computer back up itself.
        let wakes = !recreating
            && (explicit
                || (asleep
                    && !options.agent
                    && matches!(request.action, wire::Action::Queue { .. })
                    && self.queue_can_run_tx(tx, id, &request.session_id).await?));
        if wakes {
            let mut attempt = sqlx::Acquire::begin(&mut **tx).await?;
            match self
                .task_command_wake_tx(
                    &mut attempt,
                    row,
                    &access.actor.account_id,
                    &request.command_id,
                    now,
                )
                .await
            {
                Ok(wake) => {
                    attempt.commit().await?;
                    acceptance["wake"] = wake;
                }
                Err(refused) if explicit && refuses_send(&refused) => return Err(refused),
                Err(held) => {
                    attempt.rollback().await?;
                    tracing::warn!(workspace = %id, code = held.code, "Message kept; its computer can't wake yet");
                    if undo {
                        sqlx::query(&format!("ROLLBACK TO SAVEPOINT {BEFORE_SEND}"))
                            .execute(&mut **tx)
                            .await?;
                        acceptance = match &request.action {
                            wire::Action::SendNow { queue_id, .. } => still_queued(queue_id),
                            _ => {
                                self.queue_waiting_run_tx(
                                    tx,
                                    row,
                                    access,
                                    request,
                                    wire::QUEUE_COMPUTER_ASLEEP,
                                    now,
                                )
                                .await?
                            }
                        };
                    }
                    acceptance["wake"] = json!({"state":"held","reason":held.code});
                }
            }
        } else if !recreating
            && matches!(request.action, wire::Action::ReviewUnknown { .. })
            && sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND session_id=$2 AND state='queued') OR EXISTS(SELECT 1 FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND session_id=$2 AND state='queued')")
                .bind(id).bind(&request.session_id).fetch_one(&mut **tx).await?
        {
            // Reviewing the message that held them lets the user's queued
            // messages run: their computer wakes for them as it did when they
            // were sent. A computer that can't wake now keeps them queued for
            // the next wake; the review itself still stands (a savepoint, so a
            // failed wake leaves the transaction usable).
            let mut attempt = sqlx::Acquire::begin(&mut **tx).await?;
            match self
                .task_command_wake_tx(&mut attempt, row, &access.actor.account_id, &request.command_id, now)
                .await
            {
                Ok(wake) => {
                    attempt.commit().await?;
                    acceptance["wake"] = wake;
                }
                Err(error) => {
                    attempt.rollback().await?;
                    tracing::info!(workspace = %id, code = error.code, "Reviewed message's queue waits for the next wake")
                }
            }
        }
        acceptance["commandId"] = json!(request.command_id);
        acceptance["durablyAdmitted"] = json!(true);
        if thaws_queue(&request.action) {
            // Stop pauses the queue so it cannot run on by itself. A new
            // message from the user is the deliberate action that resumes it,
            // as in a chat on this device; no app offers another way to
            // resume, so without this a queue stays held after any Stop.
            let changed=sqlx::query("UPDATE zuse_rust_task_command_sessions SET queue_paused=false WHERE workspace_id=$1 AND session_id=$2 AND queue_paused").bind(id).bind(&request.session_id).execute(&mut **tx).await?;
            if changed.rows_affected() > 0 {
                sqlx::query("INSERT INTO zuse_rust_account_event_outbox(owner_id,kind,resource_id,workspace_id,payload,created_at) VALUES($1,'task-command-queue',$2,$3,'{\"commandAdmissionVersion\":2,\"paused\":false}'::jsonb,$4)").bind(owner).bind(&request.session_id).bind(id).bind(now).execute(&mut **tx).await?;
            }
        }
        self.enqueue_task_drain_tx(tx, row, &request.session_id, now)
            .await?;
        if let Some(reason) = acceptance["waitingFor"].as_str() {
            // Every device sees why it waits before the first drain attempt.
            sqlx::query("UPDATE zuse_rust_task_command_drains SET last_error=$3 WHERE workspace_id=$1 AND session_id=$2")
                .bind(id).bind(&request.session_id).bind(reason).execute(&mut **tx).await?;
        }
        self.save_task_action_tx(tx, id, access, request, &digest, &acceptance, now)
            .await?;
        Ok(acceptance)
    }
    /// Whether a message queued now would run once the computer is up: its
    /// queue is not paused and no earlier message waits for a review.
    async fn queue_can_run_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        id: &str,
        session: &str,
    ) -> Result<bool, ApiError> {
        Ok(sqlx::query_scalar("SELECT NOT EXISTS(SELECT 1 FROM zuse_rust_task_command_sessions WHERE workspace_id=$1 AND session_id=$2 AND queue_paused) AND NOT EXISTS(SELECT 1 FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND session_id=$2 AND state='outcome-unknown' AND NOT unknown_reviewed)")
            .bind(id).bind(session).fetch_one(&mut **tx).await?)
    }
    /// Save a run that has to wait for its computer as a queued message with
    /// the same text, files and agent settings. Its files stay where they
    /// are (on the computer, or held in object storage until it is sent);
    /// the drain sends it once the computer can take it.
    async fn queue_waiting_run_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        access: &Access,
        request: &wire::Request,
        reason: &'static str,
        now: i64,
    ) -> Result<Value, ApiError> {
        let wire::Action::Submit {
            message_id,
            payload: SessionCommandPayload::Run { request: run, .. },
            attachments,
            ..
        } = &request.action
        else {
            return Err(error(reason));
        };
        let input = wire::Input {
            run_selection: Some(wire::RunSelection {
                harness: run
                    .harness
                    .ok_or_else(|| error("cloud_task_agent_required"))?,
                model: run
                    .model
                    .clone()
                    .ok_or_else(|| error("cloud_task_model_required"))?,
                reasoning: run.reasoning,
                model_options: run.model_options.clone(),
                sandbox: run.sandbox,
                payer: None,
            }),
            text: run.prompt.clone(),
            attachments: attachments.clone(),
            computer_files: run.attachments.clone(),
            file_refs: vec![],
            skill_refs: vec![],
            annotations: vec![],
            as_goal: false,
            source: None,
        };
        validation::input(&input)?;
        let queued = wire::Request {
            command_id: request.command_id.clone(),
            session_id: request.session_id.clone(),
            // The queue id is the message id, so the sent message's bubble
            // becomes its queued row.
            action: wire::Action::Queue {
                queue_id: message_id.clone(),
                message_id: message_id.clone(),
                input,
                hold_for_turn_end: true,
            },
            wake: request.wake,
        };
        let mut acceptance = self
            .task_queue_action_tx(tx, row, access, &queued, now)
            .await?
            .ok_or_else(|| error(reason))?;
        acceptance["waitingFor"] = json!(reason);
        acceptance["queuedItemId"] = json!(message_id);
        Ok(acceptance)
    }
    async fn save_task_action_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        id: &str,
        access: &Access,
        request: &wire::Request,
        digest: &str,
        acceptance: &Value,
        now: i64,
    ) -> Result<(), ApiError> {
        let mut receipt = acceptance.clone();
        if let Some(member) = &access.membership {
            receipt["senderMembershipId"] = json!(member.id);
            if human_message(&request.action) {
                receipt["viewerWake"] = json!(true);
                sqlx::query("INSERT INTO zuse_rust_account_event_outbox(owner_id,kind,resource_id,workspace_id,payload,created_at)
                             VALUES($1,'workspace',$2,$2,'{}'::jsonb,$3)")
                    .bind(&access.owner_id).bind(id).bind(now).execute(&mut **tx).await?;
            }
        }
        sqlx::query("INSERT INTO zuse_rust_task_command_actions(workspace_id,command_id,session_id,actor_id,request_digest,action_kind,acceptance,created_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8)").bind(id).bind(&request.command_id).bind(&request.session_id).bind(&access.actor.account_id).bind(digest).bind(serde_json::to_value(&request.action).ok().and_then(|v|v["type"].as_str().map(str::to_owned)).unwrap_or_default()).bind(&receipt).bind(now).execute(&mut **tx).await?;
        Ok(())
    }
    pub(super) async fn task_seal_submit_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        access: &Access,
        command: &str,
        session: &str,
        message: &str,
        payload: &SessionCommandPayload,
        assets: &[zuse_protocol::cloud_assets::Asset],
        based_on: Option<zuse_protocol::session_commands::CommandBasedOn>,
        now: i64,
    ) -> Result<Value, ApiError> {
        self.task_seal_submit_inner_tx(
            tx, row, access, command, session, message, payload, assets, based_on, now, true, None,
        )
        .await
    }
    pub(super) async fn task_seal_interrupt_dependency_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        access: &Access,
        command: &str,
        session: &str,
        message: &str,
        now: i64,
    ) -> Result<Value, ApiError> {
        self.task_seal_submit_inner_tx(
            tx,
            row,
            access,
            command,
            session,
            message,
            &SessionCommandPayload::Interrupt {},
            &[],
            None,
            now,
            false,
            None,
        )
        .await
    }
    /// [`Self::task_seal_submit_tx`] for a queued message, which keeps the
    /// Slack label the server gave it at intake. A computer that reads Slack
    /// session commands gets the Slack ingress actor and that label; an older
    /// one gets the member, as any other message
    /// ([`wire::SLACK_SESSION_SOURCE_CAPABILITY`]).
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn task_seal_queued_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        access: &Access,
        command: &str,
        session: &str,
        message: &str,
        payload: &SessionCommandPayload,
        assets: &[zuse_protocol::cloud_assets::Asset],
        based_on: Option<zuse_protocol::session_commands::CommandBasedOn>,
        source: Option<&zuse_protocol::slack::MessageSource>,
        now: i64,
    ) -> Result<Value, ApiError> {
        self.task_seal_submit_inner_tx(
            tx, row, access, command, session, message, payload, assets, based_on, now, true,
            source,
        )
        .await
    }
    pub(super) async fn task_seal_submit_inner_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        access: &Access,
        command: &str,
        session: &str,
        message: &str,
        payload: &SessionCommandPayload,
        assets: &[zuse_protocol::cloud_assets::Asset],
        based_on: Option<zuse_protocol::session_commands::CommandBasedOn>,
        now: i64,
        pause_queue_on_interrupt: bool,
        slack: Option<&zuse_protocol::slack::MessageSource>,
    ) -> Result<Value, ApiError> {
        // The stored presentation identity and actual guest user entry must
        // agree, including when a caller omitted an optional steer MID.
        let canonical_payload = match payload {
            SessionCommandPayload::Run { message_id, .. } if message_id != message => {
                return Err(error("cloud_task_message_identity_conflict"));
            }
            SessionCommandPayload::Steer { prompt, message_id } => {
                if message_id.as_deref().is_some_and(|id| id != message) {
                    return Err(error("cloud_task_message_identity_conflict"));
                }
                SessionCommandPayload::Steer {
                    prompt: prompt.clone(),
                    message_id: Some(message.into()),
                }
            }
            SessionCommandPayload::Run { .. } => {
                let mut run = payload.clone();
                if let SessionCommandPayload::Run { request, .. } = &mut run {
                    super::drop_device_model_options(&mut request.model_options);
                }
                run
            }
            _ => payload.clone(),
        };
        let payload = &canonical_payload;
        let id = required(row, "workspace_id")?;
        let owner = &access.owner_id;
        // A chat being handed off, or already moved to a device, takes no new
        // work here; interrupting its turn is part of the handoff.
        if !matches!(
            payload,
            SessionCommandPayload::Interrupt {} | SessionCommandPayload::StopBackgroundTask { .. }
        ) && let Some(code) = crate::runtime::handoff::fence_tx(tx, id, session, now).await?
        {
            return Err(ApiError::conflict(code));
        }
        let shared_edit = crate::access::WorkspaceChat::from_row(row)?
            .revision()
            .ok()
            .flatten()
            .is_some_and(|revision| revision.has_other_editors());
        let (policy, revision) = self.task_policy_tx(tx, row).await?;
        let run = matches!(payload, SessionCommandPayload::Run { .. });
        if let SessionCommandPayload::Run { request, .. } = payload {
            let harness = request
                .harness
                .as_ref()
                .ok_or_else(|| error("cloud_task_agent_required"))?;
            // A message sent before the computer's runtime has started runs
            // on its base's runtime, which is the one judged here.
            let runtime =
                crate::runtime::capabilities::RuntimeCapabilities::of(&mut **tx, row).await?;
            if *harness == zuse_protocol::HarnessId::Zuse
                && !runtime.has(zuse_protocol::cloud_catalog::NATIVE_MODELS_CAPABILITY)
            {
                return Err(self
                    .demand_runtime_update(
                        tx,
                        row,
                        zuse_protocol::cloud_catalog::NATIVE_MODELS_CAPABILITY,
                        now,
                    )
                    .await);
            }
            let catalog = policy.catalog_for(harness)?;
            let selected = request
                .model
                .as_deref()
                .ok_or_else(|| error("cloud_task_model_required"))?;
            catalogs::cli::require_run(tx, id, *harness, selected).await?;
            let model = catalog
                .resolve_model(selected)
                .ok_or_else(|| error("cloud_task_model_not_installed"))?;
            if request
                .reasoning
                .is_some_and(|r| !model.reasoning_levels.contains(&r))
            {
                return Err(error("cloud_task_model_reasoning_invalid"));
            }
            if let Some(name) = super::invalid_model_option(model, &request.model_options) {
                tracing::warn!(
                    agent = ?harness,
                    model = %model.id,
                    option = %name,
                    "Run refused a model option the cloud catalog does not offer"
                );
                return Err(error("cloud_task_model_option_invalid"));
            }
            // A turn whose launch path changed in a newer runtime waits for
            // that runtime instead of failing on the computer's older code
            // (typically the first message, on a runtime baked into an older
            // base). Without a release to update to, it runs as before.
            if let Some(capability) = zuse_protocol::cloud_launch::Billing::of(*harness, &model.id)
                .and_then(zuse_protocol::cloud_launch::Billing::turn_capability)
                && !runtime.has(capability)
            {
                let waiting = self.demand_runtime_update(tx, row, capability, now).await;
                if waiting.code != updates::RUNTIME_UPDATE_UNAVAILABLE {
                    return Err(waiting);
                }
            }
            // An older guest runtime fails on a run carrying computer file
            // paths, leaving the command's outcome unknown and the chat
            // locked; refuse it here, before anything is enqueued, and
            // update the runtime in place when a release can. Checked after
            // the model, so a message that can never run is refused outright
            // rather than left waiting for an update.
            if !request.attachments.is_empty() && !runtime.has(wire::DIRECT_UPLOADS_CAPABILITY) {
                return Err(self
                    .demand_runtime_update(tx, row, wire::DIRECT_UPLOADS_CAPABILITY, now)
                    .await);
            }
            // Older runtimes refuse more than eight files, or more than
            // 20 MB of server-held files together, only after delivery
            // (after every upload finished). Hold such a message for an
            // update instead, before anything is enqueued.
            if wire::needs_message_attachments_capability(
                request.attachments.len() + assets.len(),
                validation::held_bytes(assets),
            ) && !runtime.has(wire::MESSAGE_ATTACHMENTS_CAPABILITY)
            {
                return Err(self
                    .demand_runtime_update(tx, row, wire::MESSAGE_ATTACHMENTS_CAPABILITY, now)
                    .await);
            }
            // A directly uploaded file reaches only a computer that reads
            // object storage itself. An older one leased the run, failed to
            // fetch the file and left its outcome unknown, shown as a lost
            // turn on every Retry (2026-12-05). Hold it for an update instead.
            if !assets.is_empty()
                && !runtime.has(wire::ASSET_LINKS_CAPABILITY)
                && self.direct_uploads_among_tx(tx, id, assets).await?
            {
                return Err(self
                    .demand_runtime_update(tx, row, wire::ASSET_LINKS_CAPABILITY, now)
                    .await);
            }
            let (sandbox, auto) = match policy.runtime_mode {
                zuse_protocol::cloud::CloudRuntimeMode::FullAccess => {
                    (zuse_protocol::SandboxLevel::DangerFullAccess, true)
                }
                zuse_protocol::cloud::CloudRuntimeMode::Auto => {
                    (zuse_protocol::SandboxLevel::Auto, false)
                }
                _ => (zuse_protocol::SandboxLevel::WorkspaceWrite, false),
            };
            if request.sandbox != sandbox || request.auto_approve != auto {
                // Access is chosen per message: a different, valid mode
                // becomes the task's policy from this message on.
                let mode = requested_runtime_mode(request.sandbox, request.auto_approve)
                    .ok_or_else(|| error("cloud_task_permission_policy_invalid"))?;
                // An unchanged mode is admitted as before, so plain messages
                // keep working on computers that predate per-message access.
                if !runtime.has(wire::MESSAGE_ACCESS_MODE_CAPABILITY) {
                    return Err(self
                        .demand_runtime_update(tx, row, wire::MESSAGE_ACCESS_MODE_CAPABILITY, now)
                        .await);
                }
                let mut updated = policy.clone();
                updated.runtime_mode = mode;
                self.save_task_policy_tx(tx, row, &updated, revision, revision, now)
                    .await?;
            }
            let billing = zuse_protocol::cloud_launch::Billing::of(
                *harness,
                request.model.as_deref().unwrap_or(""),
            )
            .ok_or_else(|| error("cloud_task_agent_not_installed"))?;
            let requested = agents::payer_agent(billing)
                .ok_or_else(|| error("cloud_task_agent_not_installed"))?;
            let initial = if policy.agent == "claude-code" {
                "claude"
            } else {
                &policy.agent
            };
            if requested == "zuse" {
                self.require_managed_inference_tx(tx, owner, now).await?;
            } else if billing.harness() == zuse_protocol::HarnessId::Zuse {
                let binding = self
                    .bind_task_agent_tx(tx, row, requested)
                    .await?
                    .ok_or_else(|| error("agent_connection_required"))?;
                agents::require_native_model_policy(
                    tx,
                    required(row, "account_id")?,
                    &binding.owner_id,
                    &binding.connection_id,
                    request.model.as_deref().unwrap_or(""),
                )
                .await?;
            }
            let member_only = zuse_protocol::cloud_computers::AgentId::member_only_id(requested);
            if requested != "zuse" && (requested != initial || shared_edit || member_only) {
                let binding = self.bind_task_agent_tx(tx, row, requested).await?;
                if shared_edit && binding.is_none() {
                    return Err(ApiError::forbidden(
                        "workspace_model_connection_required_for_shared_edit",
                    ));
                }
                // A member-only login (Antigravity) runs only its member's
                // own turns, even in a chat shared with edit access.
                if member_only {
                    let Some(binding) = binding.as_ref() else {
                        return Err(ApiError::forbidden("agent_connection_personal_only"));
                    };
                    let member = crate::connections::connection_member(
                        &mut **tx,
                        &binding.owner_id,
                        &binding.connection_id,
                    )
                    .await?;
                    if crate::connections::holding(
                        &binding.owner_id,
                        member.as_deref(),
                        required(row, "account_id")?,
                        &access.actor.account_id,
                    ) != crate::connections::Holding::Own
                    {
                        return Err(ApiError::forbidden("agent_connection_personal_only"));
                    }
                }
            }
        } else if !assets.is_empty() {
            return Err(ApiError::bad_request(
                "cloud_task_control_attachments_invalid",
            ));
        }
        if run {
            let requires_review:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND session_id=$2 AND state='outcome-unknown' AND NOT unknown_reviewed)").bind(id).bind(session).fetch_one(&mut **tx).await?;
            if requires_review {
                return Err(error("cloud_task_unknown_outcome_review_required"));
            }
        }
        if let SessionCommandPayload::Run { request, .. } = payload {
            let config = json!({"harness":request.harness,"model":request.model,"reasoning":request.reasoning,"modelOptions":request.model_options,"sandbox":request.sandbox,"plan":request.plan});
            let previous: Option<String> = sqlx::query_scalar("SELECT metadata_ciphertext FROM zuse_rust_task_command_sessions WHERE workspace_id=$1 AND session_id=$2")
                .bind(id).bind(session).fetch_one(&mut **tx).await?;
            let metadata_context = context(owner, id, session, "session", "metadata");
            let mut updated = if let Some(previous) = previous {
                let text = self.master.open_api(&metadata_context, &previous).map_err(
                    ApiError::unavailable_because("cloud_task_session_unavailable"),
                )?;
                serde_json::from_slice::<Value>(&text).map_err(ApiError::unavailable_because(
                    "cloud_task_session_unavailable",
                ))?
            } else {
                json!({})
            };
            if !updated.is_object() {
                return Err(ApiError::unavailable("cloud_task_session_unavailable"));
            }
            updated["config"] = config;
            let metadata = self
                .master
                .seal_api(&metadata_context, &updated.to_string())
                .map_err(ApiError::unavailable_because(
                    "cloud_task_command_encryption_failed",
                ))?;
            sqlx::query("UPDATE zuse_rust_task_command_sessions SET metadata_ciphertext=$3 WHERE workspace_id=$1 AND session_id=$2").bind(id).bind(session).bind(metadata).execute(&mut **tx).await?;
        }
        let interrupt = if matches!(payload, SessionCommandPayload::Interrupt {}) {
            self.bind_task_interrupt_tx(tx, row, session, based_on.as_ref(), now)
                .await?
        } else {
            None
        };
        if matches!(payload, SessionCommandPayload::Interrupt {}) && pause_queue_on_interrupt {
            let changed=sqlx::query("UPDATE zuse_rust_task_command_sessions SET queue_paused=true WHERE workspace_id=$1 AND session_id=$2 AND NOT queue_paused").bind(id).bind(session).execute(&mut **tx).await?;
            if changed.rows_affected() > 0 {
                sqlx::query("INSERT INTO zuse_rust_account_event_outbox(owner_id,kind,resource_id,workspace_id,payload,created_at) VALUES($1,'task-command-queue',$2,$3,'{\"commandAdmissionVersion\":2,\"paused\":true}'::jsonb,$4)").bind(owner).bind(session).bind(id).bind(now).execute(&mut **tx).await?;
            }
        }
        // The runtime that reads this command: the started one, or the one
        // a computer that has not started yet boots from its base.
        let live_catalog = revision > 1
            && crate::runtime::capabilities::RuntimeCapabilities::of(&mut **tx, row)
                .await?
                .has(zuse_protocol::cloud_catalog::LIVE_CATALOG_CAPABILITY);
        // A Slack request keeps its Slack label only on a computer that reads
        // it; an older one would refuse the Slack actor on a run.
        let slack = match (slack, payload) {
            (
                Some(source),
                SessionCommandPayload::Run { .. } | SessionCommandPayload::Steer { .. },
            ) if crate::runtime::capabilities::RuntimeCapabilities::of(&mut **tx, row)
                .await?
                .has(wire::SLACK_SESSION_SOURCE_CAPABILITY) =>
            {
                Some(source)
            }
            _ => None,
        };
        let native = CloudSessionCommand {
            command_id: command.into(),
            session_id: session.into(),
            payload: payload.clone(),
            based_on,
            expires_at: None,
            author: None,
            source: slack.cloned(),
            runtime_binding: Some(wire::RuntimeBinding {
                version: wire::VERSION,
                policy_revision: revision,
                model_catalog: live_catalog.then(|| Self::catalog_update(&policy, revision)),
                interrupt_command_id: interrupt.as_ref().map(|target| target.command_id.clone()),
                interrupt_message_id: interrupt.as_ref().map(|target| target.message_id.clone()),
                cwd_relative: match payload {
                    SessionCommandPayload::Run { request, .. } => request.cwd.clone(),
                    _ => ".".into(),
                },
                attachments: assets.to_vec(),
                session: if !run || session == row["initial_session_id"] {
                    None
                } else {
                    let registration=sqlx::query("SELECT thread_id,metadata_ciphertext,created_at FROM zuse_rust_task_command_sessions WHERE workspace_id=$1 AND session_id=$2 AND state='active'")
                        .bind(id).bind(session).fetch_optional(&mut **tx).await?.ok_or_else(||ApiError::not_found("cloud_task_session_not_registered"))?;
                    let thread: String = registration.get("thread_id");
                    if row["chat_id"] != thread {
                        return Err(error("cloud_task_session_scope_changed"));
                    }
                    let title = if let Some(cipher) =
                        registration.get::<Option<String>, _>("metadata_ciphertext")
                    {
                        let text = self
                            .master
                            .open_api(&context(owner, id, session, "session", "metadata"), &cipher)
                            .map_err(ApiError::unavailable_because(
                                "cloud_task_session_unavailable",
                            ))?;
                        let value: Value = serde_json::from_slice(&text).map_err(
                            ApiError::unavailable_because("cloud_task_session_unavailable"),
                        )?;
                        value["title"].as_str().map(str::to_owned)
                    } else {
                        None
                    };
                    Some(wire::RuntimeSession {
                        session_id: session.into(),
                        thread_id: thread,
                        title,
                        created_at: registration.get("created_at"),
                    })
                },
            }),
        };
        let bytes = zeroize::Zeroizing::new(
            serde_json::to_vec(&native)
                .map_err(|_| ApiError::bad_request("cloud_task_command_invalid"))?,
        );
        if bytes.len() > 131_072 {
            return Err(ApiError::bad_request("cloud_task_command_too_large"));
        }
        let actor = match slack {
            Some(_) => Some(
                zuse_protocol::cloud_commands::CommandActor::Slack {
                    member: access.command_principal(),
                }
                .to_value(),
            ),
            None => authorized_actor(access),
        };
        let envelope = self.seal_command_as(
            row,
            access,
            actor,
            session,
            command,
            zuse_protocol::cloud_commands::session_command_kind(payload.kind()),
            &bytes,
            now,
        )?;
        let lane = format!(
            "task-{}:{session}",
            if run { "execution" } else { "control" }
        );
        let mut acceptance = self
            .insert_task_envelope_tx(tx, row, &envelope, &lane, now)
            .await?;
        if matches!(payload, SessionCommandPayload::Interrupt {}) {
            acceptance["interruptCommandId"] =
                json!(interrupt.as_ref().map(|v| v.command_id.as_str()));
            acceptance["interruptMessageId"] =
                json!(interrupt.as_ref().map(|v| v.message_id.as_str()));
            acceptance["cancelledBeforeDispatch"] = json!(
                interrupt
                    .as_ref()
                    .is_some_and(|v| v.cancelled_before_dispatch)
            );
            acceptance["noCurrentRun"] = json!(interrupt.is_none());
            if pause_queue_on_interrupt {
                acceptance["queuePaused"] = json!(true);
            }
        }
        let presentation = match payload {
            SessionCommandPayload::Run { request, .. } => {
                json!({"messageId":message,"text":request.prompt,"attachments":assets,"runCatalog":request.harness.as_ref().and_then(|h| policy.catalog_for(h).ok())})
            }
            SessionCommandPayload::Steer { prompt, .. } => {
                let evidence = match self.active_task_turn_evidence_tx(tx, row, session).await {
                    Ok(evidence) => evidence,
                    Err(e)
                        if e.code == "cloud_task_active_selection_unavailable" && !shared_edit =>
                    {
                        None
                    }
                    Err(e) => return Err(e),
                };
                let catalog = evidence.as_ref().and_then(|(_, selection, catalog)| {
                    catalog
                        .as_ref()
                        .or_else(|| policy.catalog_for(&selection.harness).ok())
                });
                let selected = evidence.as_ref().map(|(_, selection, _)| selection);
                let billing = selected.as_ref().and_then(|selection| {
                    zuse_protocol::cloud_launch::Billing::of(selection.harness, &selection.model)
                });
                if shared_edit && !billing.is_some_and(|billing| billing.is_credits()) {
                    let missing = || {
                        ApiError::forbidden("workspace_model_connection_required_for_shared_edit")
                    };
                    let agent = billing
                        .and_then(|billing| billing.agent())
                        .and_then(|agent| agents::agent(&agent))
                        .ok_or_else(missing)?;
                    let binding = super::super::grants::agents::selected(
                        &row["request_config"],
                        agent,
                        owner,
                    )?
                    .ok_or_else(missing)?;
                    self.require_shared_model_tx(tx, row, &binding).await?;
                }
                json!({"messageId":message,"text":prompt,"runSelection":selected,"runCatalog":catalog})
            }
            _ => json!({}),
        };
        let cipher = self
            .master
            .seal_api(
                &context(owner, id, session, "presentation", command),
                &presentation.to_string(),
            )
            .map_err(ApiError::unavailable_because(
                "cloud_command_encryption_failed",
            ))?;
        sqlx::query("INSERT INTO zuse_rust_task_command_execution(workspace_id,command_id,session_id,message_id,fingerprint,state,presentation_ciphertext,created_at,updated_at) VALUES($1,$2,$3,$4,$5,'queued',$6,$7,$7)").bind(id).bind(command).bind(session).bind(if run||matches!(payload,SessionCommandPayload::Steer{..}){Some(message)}else{None}).bind(&envelope.fingerprint).bind(cipher).bind(now).execute(&mut **tx).await?;
        // Server-held files stay in object storage until this command (or
        // another that binds them) reports the computer has them.
        self.hold_assets_tx(
            tx,
            id,
            super::super::assets::Holder::Command { session, command },
            assets,
            now,
        )
        .await?;
        Ok(acceptance)
    }
    /// Seal `bytes` for the computer as one mailbox command, attributed to
    /// the member `access` authorized.
    pub(in crate::runtime) fn seal_command(
        &self,
        row: &Value,
        access: &Access,
        session: &str,
        command: &str,
        kind: &str,
        bytes: &[u8],
        now: i64,
    ) -> Result<CommandEnvelope, ApiError> {
        self.seal_command_as(
            row,
            access,
            authorized_actor(access),
            session,
            command,
            kind,
            bytes,
            now,
        )
    }
    /// [`Self::seal_command`] with the server-attached `actor` given.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::runtime) fn seal_command_as(
        &self,
        row: &Value,
        access: &Access,
        actor: Option<Value>,
        session: &str,
        command: &str,
        kind: &str,
        bytes: &[u8],
        now: i64,
    ) -> Result<CommandEnvelope, ApiError> {
        let id = required(row, "workspace_id")?;
        let key = self
            .master
            .open_transcript_key(
                &access.owner_id,
                id,
                required(row, "wrapped_transcript_key")?,
            )
            .map_err(ApiError::unavailable_because(
                "cloud_command_key_unavailable",
            ))?;
        let key = CommandKey::parse(&key).map_err(ApiError::unavailable_because(
            "cloud_command_key_unavailable",
        ))?;
        let mut envelope = CommandEnvelope {
            protocol_version: zuse_protocol::cloud_commands::PROTOCOL_VERSION,
            workspace_id: id.into(),
            session_id: session.into(),
            command_id: command.into(),
            kind: kind.into(),
            fingerprint: key.fingerprint(bytes),
            schema_version: 1,
            key_version: 1,
            destruction_fence: super::super::mailbox::destruction_fence(row),
            created_at: now,
            iv: String::new(),
            ciphertext: String::new(),
            dependencies: vec![],
            actor,
            author: None,
        };
        let (iv, ciphertext) =
            key.encrypt(&envelope, bytes)
                .map_err(ApiError::unavailable_because(
                    "cloud_command_encryption_failed",
                ))?;
        envelope.iv = iv;
        envelope.ciphertext = ciphertext;
        Ok(envelope)
    }
    pub(in crate::runtime) async fn insert_task_envelope_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        envelope: &CommandEnvelope,
        lane: &str,
        now: i64,
    ) -> Result<Value, ApiError> {
        let id = required(row, "workspace_id")?;
        if !envelope.eligible() {
            return Err(ApiError::bad_request("cloud_command_not_eligible"));
        }
        sqlx::query(
            "INSERT INTO zuse_rust_mailboxes(workspace_id) VALUES($1) ON CONFLICT DO NOTHING",
        )
        .bind(id)
        .execute(&mut **tx)
        .await?;
        let (count,bytes):(i64,i64)=sqlx::query_as("SELECT COUNT(*),COALESCE(SUM(envelope_bytes),0)::bigint FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND state NOT IN ('applied','rejected','expired','cancelled','outcome-unknown')").bind(id).fetch_one(&mut **tx).await?;
        let value = serde_json::to_value(envelope)
            .map_err(|_| ApiError::bad_request("cloud_command_not_eligible"))?;
        let size = serde_json::to_vec(&value)
            .map_err(|_| ApiError::bad_request("cloud_command_not_eligible"))?
            .len() as i64;
        if count >= zuse_protocol::cloud_commands::MAX_NONTERMINAL
            || bytes + size > zuse_protocol::cloud_commands::MAX_MAILBOX_BYTES
        {
            return Err(error("cloud_mailbox_full"));
        }
        let (sequence,revision):(i64,i64)=sqlx::query_as("UPDATE zuse_rust_mailboxes SET sequence=sequence+1,revision=revision+1 WHERE workspace_id=$1 RETURNING sequence,revision").bind(id).fetch_one(&mut **tx).await?;
        let waiting = row["state"] != "ready"
            || row["runtime_state"] != "online"
            || row["desired_state"] != "ready";
        let state = if waiting {
            "waiting-for-runtime"
        } else {
            "accepted"
        };
        sqlx::query("INSERT INTO zuse_rust_mailbox_commands(workspace_id,command_id,workspace_sequence,revision,lane,fingerprint,envelope,envelope_bytes,state,accepted_at,updated_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$10)").bind(id).bind(&envelope.command_id).bind(sequence).bind(revision).bind(lane).bind(&envelope.fingerprint).bind(value).bind(size).bind(state).bind(now).execute(&mut **tx).await?;
        Ok(
            json!({"commandId":envelope.command_id,"workspaceSequence":sequence,"revision":revision,"acceptedAt":now,"state":state,"deliveryState":state,"executionState":"queued"}),
        )
    }
}

/// The task access mode a run request asks for; only the pairings the app
/// sends are valid (full access always auto-approves, the others never do).
/// A message the user just sent or steered in resumes a paused queue. Queueing
/// a new message resumes it inside the chat queue module; edits, moves and
/// Send now of an existing row don't.
fn thaws_queue(action: &wire::Action) -> bool {
    matches!(
        action,
        wire::Action::Submit {
            payload: SessionCommandPayload::Run { .. } | SessionCommandPayload::Steer { .. },
            ..
        }
    )
}

fn requested_runtime_mode(
    sandbox: zuse_protocol::SandboxLevel,
    auto_approve: bool,
) -> Option<zuse_protocol::cloud::CloudRuntimeMode> {
    use zuse_protocol::{SandboxLevel as S, cloud::CloudRuntimeMode as M};
    match (sandbox, auto_approve) {
        (S::DangerFullAccess, true) => Some(M::FullAccess),
        (S::Auto, false) => Some(M::Auto),
        (S::WorkspaceWrite, false) => Some(M::ApprovalRequired),
        _ => None,
    }
}

/// Sleeping (not archived) chat whose computer was retired after archive
/// retention, or is being retired or restored right now.
pub(super) fn needs_archive_restore(row: &Value) -> bool {
    row["state"] == "paused"
        && row["desired_state"] == "paused"
        && matches!(
            row["request_config"]["recoveryArchive"]["phase"].as_str(),
            Some("retiring" | "retired" | "restoring")
        )
}
