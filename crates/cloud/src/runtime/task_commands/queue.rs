//! Workspace-row-serialized mutable queue. No queued payload is sent to a guest
//! before its final revision is claimed; edits can never race old-text replay.
//! The queue's rules are `zuse_protocol::chat_queue`'s; this is their
//! Postgres store and the mapping of their outcomes to API replies.
use super::*;
use zuse_protocol::chat_queue::{
    self, BeginEditOutcome, Finish, FinishEditOutcome, QueueDeliveryGate, QueueError, QueueStore,
    RenewEditOutcome, Row,
};
// Live message-bearing Steer inference uses the control transport lane;
// its lifetime, rather than its delivery ACK, governs conversation controls.
/// The running turn can't take a message's files.
pub(in crate::runtime) const STEER_WITH_FILES: &str = "cloud_task_steer_attachments_unsupported";
fn conflict() -> ApiError {
    error("cloud_task_queue_changed")
}
fn lease_hash(
    c: &RuntimeControl,
    owner: &str,
    workspace: &str,
    session: &str,
    queue: &str,
    token: &str,
) -> String {
    c.master.digest_api(
        &context(owner, workspace, session, "edit-lease", queue),
        token,
    )
}

/// A new queued row.
pub(super) struct NewRow {
    queue_id: String,
    message_id: String,
    input: wire::Input,
    hold_for_turn_end: bool,
    joins_turn: bool,
    origin: Origin,
}

/// One session's queue rows, inside the admission transaction. Rows are
/// versioned by revision. A lease is kept as its editor's account and a keyed
/// hash of its token; an expired lease stays on the row as its review gate.
pub(super) struct PgQueue<'a, 't> {
    control: &'a RuntimeControl,
    tx: &'a mut Transaction<'t, Postgres>,
    workspace: &'a Value,
    access: &'a Access,
    session: &'a str,
    now: i64,
    /// The last row read had already been claimed or deleted.
    claimed: bool,
    /// What a message just added has as its revision.
    added: i64,
}

impl<'a, 't> PgQueue<'a, 't> {
    pub(super) fn new(
        control: &'a RuntimeControl,
        tx: &'a mut Transaction<'t, Postgres>,
        workspace: &'a Value,
        access: &'a Access,
        session: &'a str,
        now: i64,
    ) -> Self {
        Self {
            control,
            tx,
            workspace,
            access,
            session,
            now,
            claimed: false,
            added: 1,
        }
    }
    fn id(&self) -> Result<&'a str, ApiError> {
        required(self.workspace, "workspace_id")
    }
    /// Why a verb found no row.
    fn gone(&self) -> ApiError {
        if self.claimed {
            error("cloud_task_queue_already_claimed")
        } else {
            ApiError::not_found("cloud_task_queue_not_found")
        }
    }
    fn refused(&self, refusal: QueueError<ApiError>) -> ApiError {
        match refusal {
            QueueError::Store(error) => error,
            QueueError::Changed => conflict(),
            QueueError::Blocked => error("cloud_task_queue_review_required"),
            QueueError::AttachmentsCannotSteer => error(STEER_WITH_FILES),
        }
    }
    fn view(&self, item: Value) -> Result<Row<Value>, ApiError> {
        let input = self
            .control
            .open_queue_input(self.workspace, self.session, &item)?;
        let revision = item["revision"].as_i64().unwrap_or(0).to_string();
        let gate = item["edit_lease_hash"]
            .as_str()
            .map(|hash| QueueDeliveryGate::Editing {
                lease_id: format!("{}\n{hash}", item["edit_actor_id"].as_str().unwrap_or("")),
                owner_device_id: item["edit_device_id"].as_str().unwrap_or("").into(),
                owner_instance_id: item["edit_instance_id"].as_str().unwrap_or("").into(),
                acquired_at_ms: 0,
                expires_at_ms: item["edit_expires_at"].as_i64().unwrap_or(0),
                // Edits commit against the revision the caller names.
                base_text_hash: revision.clone(),
            });
        let mut attachments: Vec<String> = input
            .attachments
            .iter()
            .map(|a| a.asset_id.clone())
            .collect();
        attachments.extend(input.computer_files.iter().cloned());
        Ok(Row {
            id: required(&item, "queue_id")?.into(),
            text: input.text,
            attachments,
            version: revision,
            gate,
            stored: item,
        })
    }
    async fn select(&mut self, id: &str) -> Result<Option<Value>, ApiError> {
        let workspace = self.id()?;
        Ok(sqlx::query_scalar("SELECT to_jsonb(q) FROM zuse_rust_task_command_queue q WHERE workspace_id=$1 AND session_id=$2 AND queue_id=$3 FOR UPDATE")
            .bind(workspace).bind(self.session).bind(id).fetch_optional(&mut **self.tx).await?)
    }
    fn seal(&self, id: &str, input: &wire::Input) -> Result<String, ApiError> {
        self.control
            .seal_message(self.access, self.id()?, self.session, id, input)
    }
}

impl QueueStore for PgQueue<'_, '_> {
    type Stored = Value;
    type Edit = wire::Input;
    type NewRow = NewRow;
    type Error = ApiError;
    const LEASE_MS: i64 = wire::EDIT_LEASE_MS;

    async fn row(&mut self, id: &str) -> Result<Option<Row<Value>>, ApiError> {
        let Some(item) = self.select(id).await? else {
            self.claimed = false;
            return Ok(None);
        };
        self.claimed = item["state"] != "queued";
        if self.claimed {
            return Ok(None);
        }
        self.view(item).map(Some)
    }

    async fn head(&mut self) -> Result<Option<Row<Value>>, ApiError> {
        let workspace = self.id()?;
        let item: Option<Value> = sqlx::query_scalar("SELECT to_jsonb(q) FROM zuse_rust_task_command_queue q WHERE workspace_id=$1 AND session_id=$2 AND state='queued' ORDER BY position,queue_id LIMIT 1 FOR UPDATE")
            .bind(workspace).bind(self.session).fetch_optional(&mut **self.tx).await?;
        item.map(|item| self.view(item)).transpose()
    }

    fn lease_key(&self, id: &str, token: &str) -> String {
        let hash = lease_hash(
            self.control,
            &self.access.owner_id,
            self.id().unwrap_or_default(),
            self.session,
            id,
            token,
        );
        format!("{}\n{hash}", self.access.actor.account_id)
    }

    async fn set_gate(
        &mut self,
        id: &str,
        gate: Option<&QueueDeliveryGate>,
    ) -> Result<bool, ApiError> {
        let workspace = self.id()?;
        let written = match gate {
            None => sqlx::query("UPDATE zuse_rust_task_command_queue SET edit_lease_hash=NULL,edit_actor_id=NULL,edit_device_id=NULL,edit_instance_id=NULL,edit_expires_at=NULL,updated_at=$4 WHERE workspace_id=$1 AND session_id=$2 AND queue_id=$3 AND state='queued'")
                .bind(workspace).bind(self.session).bind(id).bind(self.now).execute(&mut **self.tx).await?,
            Some(QueueDeliveryGate::Editing { lease_id, owner_device_id, owner_instance_id, expires_at_ms, .. }) => {
                let (actor, hash) = lease_id.rsplit_once('\n').ok_or_else(|| error("cloud_task_queue_edit_locked"))?;
                sqlx::query("UPDATE zuse_rust_task_command_queue SET edit_lease_hash=$4,edit_actor_id=$5,edit_device_id=$6,edit_instance_id=$7,edit_expires_at=$8,updated_at=$9 WHERE workspace_id=$1 AND session_id=$2 AND queue_id=$3 AND state='queued'")
                    .bind(workspace).bind(self.session).bind(id).bind(hash).bind(actor).bind(owner_device_id).bind(owner_instance_id).bind(expires_at_ms).bind(self.now).execute(&mut **self.tx).await?
            }
            // An expired lease already is the review gate here.
            Some(QueueDeliveryGate::ReviewRequired { .. }) => {
                return Ok(self.select(id).await?.is_some_and(|item| item["state"] == "queued"));
            }
        };
        Ok(written.rows_affected() == 1)
    }

    /// The editor becomes the row's author. A row without its own agent
    /// choice keeps the one it was queued with.
    async fn replace(
        &mut self,
        id: &str,
        mut input: wire::Input,
        release: bool,
    ) -> Result<bool, ApiError> {
        let Some(item) = self.select(id).await? else {
            return Ok(false);
        };
        if input.run_selection.is_none() {
            input.run_selection = self
                .control
                .open_queue_input(self.workspace, self.session, &item)?
                .run_selection;
        }
        let ciphertext = self.seal(id, &input)?;
        let workspace = self.id()?;
        let written = sqlx::query("UPDATE zuse_rust_task_command_queue SET ciphertext=$4,revision=revision+1,actor_id=$5,actor=$6,edit_lease_hash=CASE WHEN $8 THEN NULL ELSE edit_lease_hash END,edit_actor_id=CASE WHEN $8 THEN NULL ELSE edit_actor_id END,edit_device_id=CASE WHEN $8 THEN NULL ELSE edit_device_id END,edit_instance_id=CASE WHEN $8 THEN NULL ELSE edit_instance_id END,edit_expires_at=CASE WHEN $8 THEN NULL ELSE edit_expires_at END,updated_at=$7 WHERE workspace_id=$1 AND session_id=$2 AND queue_id=$3 AND state='queued'")
            .bind(workspace).bind(self.session).bind(id).bind(ciphertext).bind(&self.access.actor.account_id).bind(authorized_actor(self.access)).bind(self.now).bind(release).execute(&mut **self.tx).await?;
        if written.rows_affected() != 1 {
            return Ok(false);
        }
        self.control
            .hold_assets_tx(
                self.tx,
                workspace,
                super::super::assets::Holder::Queue {
                    session: self.session,
                    queue: id,
                },
                &input.attachments,
                self.now,
            )
            .await?;
        Ok(true)
    }

    async fn remove(&mut self, id: &str) -> Result<bool, ApiError> {
        let workspace = self.id()?;
        let removed =
            transitions::remove_tx(&mut **self.tx, workspace, self.session, id, self.now).await?;
        if removed {
            let (removed, code) = ([id.to_owned()], intern_threads::REMOVED);
            intern_threads::never_begun_tx(self.tx, workspace, &removed, code, self.now).await?;
        }
        Ok(removed)
    }

    async fn move_to(&mut self, id: &str, index: usize) -> Result<bool, ApiError> {
        let workspace = self.id()?;
        let mut ids:Vec<String>=sqlx::query_scalar("SELECT queue_id FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND session_id=$2 AND state='queued' ORDER BY position,queue_id LIMIT 129 FOR UPDATE")
            .bind(workspace).bind(self.session).fetch_all(&mut **self.tx).await?;
        if ids.len() > wire::MAX_QUEUE_ROWS as usize {
            return Err(error("cloud_task_queue_full"));
        }
        let Some(from) = ids.iter().position(|v| v == id) else {
            return Ok(false);
        };
        let to = index.min(ids.len() - 1);
        if from == to {
            return Ok(false);
        }
        let item = ids.remove(from);
        ids.insert(to, item);
        // A move changes no row's content, so no revision.
        for (position, item_id) in ids.into_iter().enumerate() {
            sqlx::query("UPDATE zuse_rust_task_command_queue SET position=$4,updated_at=$5 WHERE workspace_id=$1 AND session_id=$2 AND queue_id=$3")
                .bind(workspace).bind(self.session).bind(item_id).bind(position as i64).bind(self.now).execute(&mut **self.tx).await?;
        }
        Ok(true)
    }

    async fn append(&mut self, row: NewRow) -> Result<(), ApiError> {
        let workspace = self.id()?;
        let count:i64=sqlx::query_scalar("SELECT COUNT(*) FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND session_id=$2 AND state='queued'").bind(workspace).bind(self.session).fetch_one(&mut **self.tx).await?;
        if count >= wire::MAX_QUEUE_ROWS {
            return Err(error("cloud_task_queue_full"));
        }
        let ciphertext = self.seal(&row.queue_id, &row.input)?;
        let added = transitions::waiting_tx(
            &mut **self.tx,
            &transitions::Row {
                workspace,
                session: self.session,
                queue_id: &row.queue_id,
                message_id: &row.message_id,
                actor_id: &self.access.actor.account_id,
                actor: authorized_actor(self.access),
                hold_for_turn_end: row.hold_for_turn_end,
                joins_turn: row.joins_turn,
                ciphertext,
                origin: Some(row.origin.as_str()),
                now: self.now,
            },
        )
        .await?;
        self.added = added.ok_or_else(|| error(crate::runtime::messages::ID_TAKEN))?;
        if !row.input.attachments.is_empty() {
            // Held until this message is sent or removed.
            self.control
                .hold_assets_tx(
                    self.tx,
                    workspace,
                    super::super::assets::Holder::Queue {
                        session: self.session,
                        queue: &row.queue_id,
                    },
                    &row.input.attachments,
                    self.now,
                )
                .await?;
        }
        Ok(())
    }

    async fn paused(&mut self) -> Result<bool, ApiError> {
        let workspace = self.id()?;
        let paused: Option<bool> = sqlx::query_scalar("SELECT queue_paused FROM zuse_rust_task_command_sessions WHERE workspace_id=$1 AND session_id=$2")
            .bind(workspace).bind(self.session).fetch_optional(&mut **self.tx).await?;
        Ok(paused.unwrap_or(false))
    }

    async fn set_paused(&mut self, paused: bool) -> Result<(), ApiError> {
        let workspace = self.id()?;
        let changed = sqlx::query("UPDATE zuse_rust_task_command_sessions SET queue_paused=$3 WHERE workspace_id=$1 AND session_id=$2 AND queue_paused<>$3")
            .bind(workspace).bind(self.session).bind(paused).execute(&mut **self.tx).await?;
        if changed.rows_affected() > 0 {
            sqlx::query("INSERT INTO zuse_rust_account_event_outbox(owner_id,kind,resource_id,workspace_id,payload,created_at) VALUES($1,'task-command-queue',$2,$3,jsonb_build_object('commandAdmissionVersion',2,'paused',$5::boolean),$4)")
                .bind(&self.access.owner_id).bind(self.session).bind(workspace).bind(self.now).bind(paused).execute(&mut **self.tx).await?;
        }
        Ok(())
    }
}

impl RuntimeControl {
    /// A person sent a waiting message now and the running turn can't take
    /// it, or can't yet: it is the first of those that wait, and joins as
    /// soon as the turn can be joined. The turn is left alone. Sending is
    /// what resumes a paused queue, or the message would not run after the
    /// turn.
    pub(in crate::runtime) async fn send_next_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        workspace: &Value,
        access: &Access,
        session: &str,
        queue_id: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        self.first_in_queue_tx(tx, workspace, access, session, queue_id, now)
            .await?;
        self.resume_queue_tx(tx, workspace, session, now).await?;
        let id = required(workspace, "workspace_id")?;
        transitions::joins_tx(&mut **tx, id, session, queue_id).await
    }
    /// Put a waiting message before all others that wait.
    pub(in crate::runtime) async fn first_in_queue_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        workspace: &Value,
        access: &Access,
        session: &str,
        queue_id: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        PgQueue::new(self, tx, workspace, access, session, now)
            .move_to(queue_id, 0)
            .await?;
        Ok(())
    }
    /// Stop pauses the queue so it cannot run on by itself. A new message is
    /// the deliberate action that resumes it, as in a chat on this device; no
    /// app offers another way to resume. True when this resumed it.
    pub(in crate::runtime) async fn resume_queue_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        workspace: &Value,
        session: &str,
        now: i64,
    ) -> Result<bool, ApiError> {
        let id = required(workspace, "workspace_id")?;
        let resumed = sqlx::query("UPDATE zuse_rust_task_command_sessions SET queue_paused=false WHERE workspace_id=$1 AND session_id=$2 AND queue_paused")
            .bind(id).bind(session).execute(&mut **tx).await?;
        if resumed.rows_affected() == 0 {
            return Ok(false);
        }
        sqlx::query("INSERT INTO zuse_rust_account_event_outbox(owner_id,kind,resource_id,workspace_id,payload,created_at) VALUES($1,'task-command-queue',$2,$3,'{\"commandAdmissionVersion\":2,\"paused\":false}'::jsonb,$4)")
            .bind(required(workspace, "account_id")?).bind(session).bind(id).bind(now).execute(&mut **tx).await?;
        Ok(true)
    }
    pub(in crate::runtime) async fn task_queue_action_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        workspace: &Value,
        access: &Access,
        request: &wire::Request,
        origin: Origin,
        now: i64,
    ) -> Result<Option<Value>, ApiError> {
        let id = required(workspace, "workspace_id")?;
        let owner = &access.owner_id;
        let session = &request.session_id;
        // A chat being handed off took its queue along, or has moved: a new
        // message here would be left behind.
        if matches!(request.action, wire::Action::Queue { .. })
            && let Some(code) = crate::runtime::handoff::fence_tx(tx, id, session, now).await?
        {
            return Err(ApiError::conflict(code));
        }
        let mut queue = PgQueue::new(self, tx, workspace, access, session, now);
        let queue = &mut queue;
        let version = |revision: &i64| revision.to_string();
        match &request.action {
            wire::Action::Queue {
                queue_id,
                message_id,
                input,
                hold_for_turn_end,
                join_turn,
            } => {
                let row = NewRow {
                    queue_id: queue_id.clone(),
                    message_id: message_id.clone(),
                    input: input.clone(),
                    hold_for_turn_end: *hold_for_turn_end,
                    joins_turn: *join_turn,
                    origin,
                };
                chat_queue::queue(queue, row)
                    .await
                    .map_err(|e| queue.refused(e))?;
                Ok(Some(
                    json!({"id":queue_id,"messageId":message_id,"revision":queue.added,"state":"queued","durablyAdmitted":true}),
                ))
            }
            wire::Action::Edit {
                queue_id,
                revision,
                input,
                lease_id: None,
            } => {
                let changed =
                    chat_queue::update(queue, queue_id, Some(&version(revision)), input.clone())
                        .await
                        .map_err(|e| queue.refused(e))?;
                if !changed {
                    return Err(queue.gone());
                }
                Ok(Some(
                    json!({"changed":true,"id":queue_id,"revision":revision+1}),
                ))
            }
            wire::Action::Edit {
                queue_id,
                revision,
                input,
                lease_id: Some(token),
            } => {
                let finish = Finish::Commit {
                    expected_version: version(revision),
                    content: input.clone(),
                };
                match chat_queue::finish_edit(queue, queue_id, token, finish)
                    .await
                    .map_err(|e| queue.refused(e))?
                {
                    FinishEditOutcome::Committed => Ok(Some(
                        json!({"changed":true,"id":queue_id,"revision":revision+1}),
                    )),
                    FinishEditOutcome::Conflict { .. } => Err(conflict()),
                    FinishEditOutcome::Missing => Err(queue.gone()),
                    _ => Err(error("cloud_task_queue_edit_locked")),
                }
            }
            wire::Action::Delete {
                queue_id,
                revision,
                lease_id,
            } => {
                let removed = match lease_id {
                    None => chat_queue::remove(queue, queue_id, Some(&version(revision)))
                        .await
                        .map_err(|e| queue.refused(e))?,
                    Some(token) => {
                        match chat_queue::finish_edit(queue, queue_id, token, Finish::Discard)
                            .await
                            .map_err(|e| queue.refused(e))?
                        {
                            FinishEditOutcome::Discarded => true,
                            FinishEditOutcome::Missing => false,
                            _ => return Err(error("cloud_task_queue_edit_locked")),
                        }
                    }
                };
                if !removed {
                    return Err(queue.gone());
                }
                Ok(Some(
                    json!({"removed":true,"id":queue_id,"revision":revision+1}),
                ))
            }
            wire::Action::Move {
                queue_id,
                revision,
                to_index,
            } => {
                let changed =
                    chat_queue::move_to(queue, queue_id, Some(&version(revision)), *to_index)
                        .await
                        .map_err(|e| queue.refused(e))?;
                if !changed && queue.claimed {
                    return Err(queue.gone());
                }
                Ok(Some(
                    json!({"changed":changed,"id":queue_id,"revision":revision}),
                ))
            }
            wire::Action::BeginEdit {
                queue_id,
                revision,
                editor_device_id,
                editor_instance_id,
            } => {
                match chat_queue::begin_edit(
                    queue,
                    queue_id,
                    Some(&version(revision)),
                    editor_device_id,
                    editor_instance_id,
                    now,
                )
                .await
                .map_err(|e| queue.refused(e))?
                {
                    BeginEditOutcome::Acquired {
                        lease_id,
                        expires_at_ms,
                        ..
                    } => Ok(Some(
                        json!({"id":queue_id,"leaseId":lease_id,"revision":revision,"expiresAt":expires_at_ms}),
                    )),
                    BeginEditOutcome::Locked { .. } => Err(error("cloud_task_queue_edit_locked")),
                    BeginEditOutcome::Missing => Err(queue.gone()),
                }
            }
            wire::Action::RenewEdit { queue_id, lease_id } => {
                match chat_queue::renew_edit(queue, queue_id, lease_id, now)
                    .await
                    .map_err(|e| queue.refused(e))?
                {
                    RenewEditOutcome::Renewed { expires_at_ms } => Ok(Some(
                        json!({"id":queue_id,"leaseId":lease_id,"expiresAt":expires_at_ms}),
                    )),
                    RenewEditOutcome::Lost => Err(error("cloud_task_queue_edit_expired")),
                    RenewEditOutcome::Missing => Err(queue.gone()),
                }
            }
            wire::Action::CancelEdit { queue_id, lease_id } => {
                match chat_queue::finish_edit(queue, queue_id, lease_id, Finish::Cancel)
                    .await
                    .map_err(|e| queue.refused(e))?
                {
                    FinishEditOutcome::Cancelled => {
                        Ok(Some(json!({"cancelled":true,"id":queue_id})))
                    }
                    FinishEditOutcome::Missing => Err(queue.gone()),
                    _ => Err(error("cloud_task_queue_edit_locked")),
                }
            }
            wire::Action::SendNow { queue_id, revision }
            | wire::Action::SteerNow {
                queue_id, revision, ..
            } => {
                // Whether a file is in the way depends on the turn it would
                // join, below: with nothing running it is the next run.
                let Some(Row { stored: item, .. }) =
                    chat_queue::claimable(queue, queue_id, Some(&version(revision)), false)
                        .await
                        .map_err(|e| queue.refused(e))?
                else {
                    // The drain sent this message before the click arrived:
                    // what the person asked for has happened.
                    if queue.claimed
                        && let Some(sent) = queue.select(queue_id).await?
                        && sent["state"] == "claimed"
                    {
                        return Ok(Some(
                            json!({"id":queue_id,"messageId":sent["message_id"],"revision":sent["revision"],"state":"claimed"}),
                        ));
                    }
                    return Err(queue.gone());
                };
                let tx = &mut *queue.tx;
                // An explicit edit can transfer authorship, but merely pressing
                // Send must not borrow another member's prior authorization.
                if item["actor_id"] != access.actor.account_id
                    || item["actor"]
                        != serde_json::to_value(authorized_actor(access)).map_err(|_| conflict())?
                {
                    return Err(error("cloud_task_queue_author_review_required"));
                }
                let input = self.open_queue_input(workspace, session, &item)?;
                self.verify_launch_assets(tx, owner, id, &input.attachments)
                    .await?;
                let sent_as = self.sent_as(workspace, &item)?;
                let message = sent_as.message_id.as_str();
                let run = self
                    .queued_run_tx(tx, workspace, session, message, &input)
                    .await?;
                let result = if let wire::Action::SteerNow { based_on, .. } = &request.action {
                    let current:Option<String>=sqlx::query_scalar("SELECT e.turn_id FROM zuse_rust_task_command_execution e JOIN zuse_rust_mailbox_commands c USING(workspace_id,command_id) WHERE e.workspace_id=$1 AND e.session_id=$2 AND (c.lane=$3 OR (c.lane='task-control:'||e.session_id AND c.envelope->>'kind'='zuse.session.steer' AND e.message_id IS NOT NULL AND e.state IN ('starting','running','waiting-input'))) AND e.state IN ('running','waiting-input') AND e.turn_id IS NOT NULL ORDER BY c.workspace_sequence LIMIT 1").bind(id).bind(session).bind(format!("task-execution:{session}")).fetch_optional(&mut **tx).await?;
                    if current.is_none() {
                        let pending: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_execution e JOIN zuse_rust_mailbox_commands c USING(workspace_id,command_id) WHERE e.workspace_id=$1 AND e.session_id=$2 AND (c.lane=$3 OR (c.lane='task-control:'||e.session_id AND c.envelope->>'kind'='zuse.session.steer' AND e.message_id IS NOT NULL)) AND e.state IN ('queued','starting','running','waiting-input'))")
                            .bind(id).bind(session).bind(format!("task-execution:{session}")).fetch_one(&mut **tx).await?;
                        if pending {
                            return Err(error("cloud_task_steer_turn_required"));
                        }
                    }
                    if current.is_some() && self.turn_stops_tx(tx, id, session).await? {
                        // Whatever joins a turn that is being stopped is lost
                        // with it: this one is the next turn.
                        return Err(error("cloud_task_steer_turn_changed"));
                    }
                    if let Some(turn) = current {
                        // A steer is only its text.
                        if !input.attachments.is_empty() || !input.computer_files.is_empty() {
                            return Err(error(STEER_WITH_FILES));
                        }
                        if based_on
                            .as_ref()
                            .and_then(|v| v.turn_id.as_ref())
                            .is_some_and(|v| v != &turn)
                        {
                            return Err(error("cloud_task_steer_turn_changed"));
                        }
                        // It joins the turn whatever settings it carries: the
                        // steer is only its text, so the turn keeps its own.
                        // The message's are the conversation's from here on.
                        if let Some(selection) = &input.run_selection {
                            self.record_settings_tx(tx, workspace, access, session, selection, now)
                                .await?;
                        }
                        let mut based_on = based_on.clone().unwrap_or_default();
                        based_on.turn_id = Some(turn);
                        let zuse_protocol::session_commands::SessionCommandPayload::Run {
                            request: run,
                            ..
                        } = run
                        else {
                            return Err(conflict());
                        };
                        let payload =
                            zuse_protocol::session_commands::SessionCommandPayload::Steer {
                                prompt: run.prompt,
                                message_id: Some(message.into()),
                            };
                        self.task_seal_queued_tx(
                            tx,
                            workspace,
                            access,
                            &request.command_id,
                            session,
                            message,
                            &payload,
                            &[],
                            Some(based_on),
                            input.source.as_ref(),
                            sent_as.cut_off,
                            now,
                        )
                        .await?
                    } else {
                        // The turn ended before the click arrived: send the row as
                        // the next run immediately, without an interrupt dependency.
                        self.task_seal_queued_tx(
                            tx,
                            workspace,
                            access,
                            &request.command_id,
                            session,
                            message,
                            &run,
                            &input.attachments,
                            None,
                            input.source.as_ref(),
                            sent_as.cut_off,
                            now,
                        )
                        .await?
                    }
                } else {
                    let control = format!(
                        "interrupt:{}",
                        self.master.digest_api(
                            &context(owner, id, session, "send-now", queue_id),
                            &request.command_id
                        )
                    );
                    self.task_seal_interrupt_dependency_tx(
                        tx, workspace, access, &control, session, message, now,
                    )
                    .await?;
                    let accepted = self
                        .task_seal_queued_tx(
                            tx,
                            workspace,
                            access,
                            &request.command_id,
                            session,
                            message,
                            &run,
                            &input.attachments,
                            None,
                            input.source.as_ref(),
                            sent_as.cut_off,
                            now,
                        )
                        .await?;
                    sqlx::query("UPDATE zuse_rust_task_command_execution SET priority=1,wait_for_control_id=$3 WHERE workspace_id=$1 AND command_id=$2").bind(id).bind(&request.command_id).bind(&control).execute(&mut **tx).await?;
                    accepted
                };
                if !transitions::sent_tx(&mut **tx, id, session, queue_id, &request.command_id, now)
                    .await?
                {
                    return Err(queue.gone());
                }
                let mut result = result;
                result["id"] = json!(queue_id);
                result["messageId"] = item["message_id"].clone();
                result["revision"] = json!(revision);
                result["state"] = json!("claimed");
                Ok(Some(result))
            }
            wire::Action::PauseQueue { paused } => {
                queue.set_paused(*paused).await?;
                Ok(Some(json!({"paused":paused})))
            }
            _ => Ok(None),
        }
    }
}

#[cfg(test)]
impl chat_queue::scenarios::Fixture for PgQueue<'_, '_> {
    fn new_row(&mut self, text: &str, attachments: &[&str]) -> (String, NewRow) {
        let id = uuid::Uuid::new_v4().to_string();
        let row = NewRow {
            queue_id: id.clone(),
            message_id: id.clone(),
            input: Self::edit(text, attachments),
            hold_for_turn_end: false,
            joins_turn: false,
            origin: Origin::App,
        };
        (id, row)
    }
    fn edit(text: &str, attachments: &[&str]) -> wire::Input {
        wire::Input {
            run_selection: None,
            text: text.into(),
            attachments: vec![],
            computer_files: attachments.iter().map(|path| (*path).into()).collect(),
            file_refs: vec![],
            skill_refs: vec![],
            annotations: vec![],
            as_goal: false,
            source: None,
        }
    }
    async fn claim(&mut self, id: &str) {
        let workspace = self.id().unwrap();
        let sent = transitions::sent_tx(
            &mut **self.tx,
            workspace,
            self.session,
            id,
            "scenario-claim",
            self.now,
        )
        .await
        .unwrap();
        assert!(sent, "the drain claims an open row");
    }
    async fn order(&mut self) -> Vec<String> {
        let workspace = self.id().unwrap();
        sqlx::query_scalar("SELECT queue_id FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND session_id=$2 AND state='queued' ORDER BY position,queue_id")
            .bind(workspace).bind(self.session).fetch_all(&mut **self.tx).await.unwrap()
    }
}

#[cfg(test)]
impl RuntimeControl {
    /// The chat queue's scenario suite against the Postgres store. Each
    /// scenario gets a fresh session beside `template` and is rolled back.
    pub(in crate::runtime) async fn run_queue_scenarios(
        &self,
        pool: &PgPool,
        workspace_id: &str,
        template: &str,
        access: &Access,
        now: i64,
    ) {
        for scenario in chat_queue::scenarios::ALL {
            let mut tx = pool.begin().await.unwrap();
            let session = format!("scenario:{scenario:?}");
            sqlx::query("INSERT INTO zuse_rust_task_command_sessions(workspace_id,session_id,thread_id,state,created_at) SELECT workspace_id,$3,thread_id,'active',created_at FROM zuse_rust_task_command_sessions WHERE workspace_id=$1 AND session_id=$2")
                .bind(workspace_id).bind(template).bind(&session).execute(&mut *tx).await.unwrap();
            let workspace: Value = sqlx::query_scalar(
                "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1",
            )
            .bind(workspace_id)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
            let mut store = PgQueue::new(self, &mut tx, &workspace, access, &session, now);
            scenario.run(&mut store).await;
            tx.rollback().await.unwrap();
        }
    }
}
