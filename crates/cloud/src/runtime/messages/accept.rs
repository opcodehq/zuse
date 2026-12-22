//! The one way a message gets in. Desktop, web, phones, chat apps, pull
//! request activity and threads all end in [`RuntimeControl::accept_tx`]: it
//! answers the sender's own mistakes at once, and keeps everything else, sent
//! now or held with a reason. A computer that cannot take the message, or
//! cannot be woken, is never a refusal.
use super::*;
use std::borrow::Cow;
use zuse_protocol::cloud_task_commands::Input;
use zuse_protocol::session_commands::SessionCommandPayload as Payload;

/// Who a message came from, decided by the server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Origin {
    /// A person's app: desktop, web or phone.
    #[default]
    App,
    /// A chat app the server reads. The only origin whose message may carry
    /// that app's label; clients may never set one.
    Chat,
    /// Another conversation: a worker thread's report, or an agent on another
    /// computer.
    Thread,
    PullRequest,
}
impl Origin {
    pub(in crate::runtime) fn as_str(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::Chat => "chat",
            Self::Thread => "thread",
            Self::PullRequest => "pull-request",
        }
    }
}

/// A message the server itself sends for someone.
pub struct NewMessage {
    pub session: String,
    /// The sender's own identity for this send. Sending it again is the same
    /// message.
    pub command: String,
    pub id: String,
    pub input: Input,
    pub origin: Origin,
}

/// What a sender gets back, and why the message waits when it does.
pub(in crate::runtime) struct Accepted {
    pub acceptance: Value,
    pub held: Option<&'static str>,
}
impl Accepted {
    /// The hold as apps read it.
    pub(in crate::runtime) fn queue_error(&self) -> Option<&'static str> {
        self.held.map(held::queue_error)
    }
}

/// Whether `action` is a message this module accepts.
pub(in crate::runtime) fn is_message(action: &wire::Action) -> bool {
    matches!(
        action,
        wire::Action::Queue { .. }
            | wire::Action::Submit {
                payload: Payload::Run { .. } | Payload::Steer { .. },
                ..
            }
    )
}

/// The message or queue id a request is about.
pub(in crate::runtime) fn named(action: &wire::Action) -> Option<&str> {
    use wire::Action::*;
    match action {
        Queue { message_id, .. } | Retry { message_id } | Dismiss { message_id } => {
            Some(message_id)
        }
        Submit { message_id, .. } if is_message(action) => Some(message_id),
        Edit { queue_id, .. }
        | Delete { queue_id, .. }
        | Move { queue_id, .. }
        | SendNow { queue_id, .. }
        | SteerNow { queue_id, .. } => Some(queue_id),
        _ => None,
    }
}

impl RuntimeControl {
    /// Accept a message from anywhere on the server. It wakes the computer.
    pub async fn accept_message(
        &self,
        workspace: &str,
        sender: &crate::access::Access,
        message: NewMessage,
        now: i64,
    ) -> Result<Value, ApiError> {
        let request = wire::Request {
            command_id: message.command.clone(),
            session_id: message.session,
            wake: wire::WakePolicy::ExplicitResume,
            action: wire::Action::Queue {
                queue_id: message.command,
                message_id: message.id,
                input: message.input,
                hold_for_turn_end: false,
                join_turn: false,
            },
        };
        self.task_command_submit_with(workspace, sender, request, message.origin, now)
            .await
    }

    /// Accept one message under the workspace lock, after the sender, its
    /// plan and its files were checked. A message is sealed for the computer
    /// at once when it can be; otherwise it waits, saying why.
    pub(in crate::runtime) async fn accept_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        sender: &crate::access::Access,
        request: &wire::Request,
        origin: Origin,
        now: i64,
    ) -> Result<Accepted, ApiError> {
        if let Some(existing) = self.accepted_before_tx(tx, row, sender, request).await? {
            return Ok(existing);
        }
        let mut held = self.not_now_tx(tx, row, &request.session_id).await?;
        if held.is_none() && matches!(request.action, wire::Action::Submit { .. }) {
            // A savepoint: a computer that can't take it, or can't wake,
            // leaves nothing behind but the waiting message below.
            let mut attempt = sqlx::Acquire::begin(&mut **tx).await?;
            match self
                .send_at_once_tx(&mut attempt, row, sender, request, origin, now)
                .await
            {
                Ok(acceptance) => {
                    attempt.commit().await?;
                    return Ok(Accepted {
                        acceptance,
                        held: None,
                    });
                }
                Err(refused) if held::holds_a_new_message(refused.code) => {
                    attempt.rollback().await?;
                    held = Some(refused.code);
                }
                Err(refused) => return Err(refused),
            }
        }
        if let Some(code) = held {
            self.may_hold(request, code)?;
        }
        let waiting = waiting_form(request)?;
        let mut acceptance = self
            .task_queue_action_tx(tx, row, sender, &waiting, origin, now)
            .await?
            .ok_or_else(|| error("cloud_task_queue_delivery_update_required"))?;
        if let wire::Action::Queue { input, .. } = &waiting.action
            && let Some(selection) = &input.run_selection
        {
            self.record_settings_tx(
                tx,
                row,
                sender,
                &request.session_id,
                Settings::of(selection),
            )
            .await?;
        }
        if held.is_none()
            && let Some(acceptance) = self
                .join_turn_tx(tx, row, sender, request, origin, now)
                .await?
        {
            return Ok(Accepted {
                acceptance,
                held: None,
            });
        }
        if !matches!(
            held,
            Some(zuse_protocol::cloud_runtime_updates::RECREATING | held::RECOVERY_REQUIRED)
        ) {
            let explicit = request.wake == wire::WakePolicy::ExplicitResume;
            match self
                .wake_for_message_tx(tx, row, sender, request, origin, now)
                .await
            {
                Ok(Some(wake)) => acceptance["wake"] = wake,
                Ok(None) => {}
                // The person asked for the computer and is there to be told.
                Err(refused) if explicit && !held::holds_a_new_message(refused.code) => {
                    return Err(refused);
                }
                Err(refused) => {
                    self.may_hold(request, refused.code)?;
                    tracing::warn!(workspace = %row["workspace_id"], code = refused.code, "Message waits: its computer could not wake");
                    if let Some(message) = named(&request.action) {
                        transitions::wake_owed_tx(
                            &mut **tx,
                            required(row, "workspace_id")?,
                            &request.session_id,
                            message,
                        )
                        .await?;
                    }
                    acceptance["wake"] = json!({"state":"held","reason":refused.code});
                    held = Some(refused.code);
                }
            }
        }
        let accepted = Accepted { acceptance, held };
        let Some(code) = held else {
            return Ok(accepted);
        };
        transitions::hold_first_tx(
            &mut **tx,
            required(row, "workspace_id")?,
            &request.session_id,
            Some(code),
            now,
        )
        .await?;
        let mut accepted = accepted;
        if let wire::Action::Submit { message_id, .. } = &request.action {
            // Asked for a turn, got a waiting message: say so. A sender that
            // queued it already expects it to wait.
            accepted.acceptance["waitingFor"] = json!(held::queue_error(code));
            accepted.acceptance["queuedItemId"] = json!(message_id);
        }
        Ok(accepted)
    }

    /// What keeps any message to this conversation waiting now.
    pub(super) async fn not_now_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        session: &str,
    ) -> Result<Option<&'static str>, ApiError> {
        if let Some(code) = held::computer(row) {
            return Ok(Some(code));
        }
        Ok(self
            .session_awaits_computer_tx(tx, row, session)
            .await?
            .then_some(held::OPENING))
    }

    /// With holds turned off, only a message meant to run at once waits, for
    /// what it always waited for.
    fn may_hold(&self, request: &wire::Request, code: &'static str) -> Result<(), ApiError> {
        use zuse_protocol::cloud_runtime_updates as updates;
        let waited = matches!(
            &request.action,
            wire::Action::Submit {
                payload: Payload::Run { .. },
                ..
            }
        ) && matches!(
            code,
            updates::RECREATING
                | updates::RESTARTING
                | updates::RUNTIME_UPDATING
                | updates::CODEX_UPDATING
        );
        if waited || self.message_parts.on(Part::Holds) {
            Ok(())
        } else {
            Err(error(code))
        }
    }

    /// Send now, or join the running turn with, a message that already waits.
    /// When the computer is what stops it, the message goes on waiting.
    pub(in crate::runtime) async fn send_waiting_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        sender: &crate::access::Access,
        request: &wire::Request,
        origin: Origin,
        now: i64,
    ) -> Result<Accepted, ApiError> {
        let mut held = self.not_now_tx(tx, row, &request.session_id).await?;
        if held.is_none() {
            let mut attempt = sqlx::Acquire::begin(&mut **tx).await?;
            match self
                .send_waiting_now_tx(&mut attempt, row, sender, request, origin, now)
                .await
            {
                Ok(acceptance) => {
                    attempt.commit().await?;
                    return Ok(Accepted {
                        acceptance,
                        held: None,
                    });
                }
                Err(refused) if held::holds_a_new_message(refused.code) => {
                    attempt.rollback().await?;
                    held = Some(refused.code);
                }
                Err(refused) => return Err(refused),
            }
        }
        let (wire::Action::SendNow { queue_id, revision }
        | wire::Action::SteerNow {
            queue_id, revision, ..
        }) = &request.action
        else {
            return Err(error("cloud_task_queue_delivery_update_required"));
        };
        let waiting: Option<(String, String, i64)> = sqlx::query_as("SELECT state,message_id,revision FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND session_id=$2 AND queue_id=$3")
            .bind(required(row, "workspace_id")?).bind(&request.session_id).bind(queue_id).fetch_optional(&mut **tx).await?;
        let Some((state, message, current)) = waiting else {
            return Err(ApiError::not_found("cloud_task_queue_not_found"));
        };
        if state != "queued" {
            return Err(error("cloud_task_queue_already_claimed"));
        }
        if current != *revision {
            return Err(error("cloud_task_queue_changed"));
        }
        if row["desired_state"] == "paused" {
            transitions::wake_owed_tx(
                &mut **tx,
                required(row, "workspace_id")?,
                &request.session_id,
                &message,
            )
            .await?;
        }
        transitions::hold_first_tx(
            &mut **tx,
            required(row, "workspace_id")?,
            &request.session_id,
            held,
            now,
        )
        .await?;
        Ok(Accepted {
            acceptance: json!({"id":queue_id,"messageId":message,"revision":revision,"state":"queued","waitingFor":held.map(held::queue_error),"queuedItemId":queue_id}),
            held,
        })
    }

    /// A message meant for the running turn, just accepted as a waiting one,
    /// joins it. `None` when it does not fit that turn or the computer can't
    /// take it now: it stays the next turn.
    async fn join_turn_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        sender: &crate::access::Access,
        request: &wire::Request,
        origin: Origin,
        now: i64,
    ) -> Result<Option<Value>, ApiError> {
        let wire::Action::Queue {
            queue_id,
            join_turn: true,
            ..
        } = &request.action
        else {
            return Ok(None);
        };
        let join = wire::Request {
            command_id: request.command_id.clone(),
            session_id: request.session_id.clone(),
            wake: request.wake,
            action: wire::Action::SteerNow {
                explicit: true,
                queue_id: queue_id.clone(),
                revision: 1,
                based_on: None,
            },
        };
        let mut attempt = sqlx::Acquire::begin(&mut **tx).await?;
        match self
            .send_waiting_now_tx(&mut attempt, row, sender, &join, origin, now)
            .await
        {
            Ok(acceptance) => {
                attempt.commit().await?;
                Ok(Some(acceptance))
            }
            Err(refused)
                if refused.code.starts_with("cloud_task_steer_")
                    || held::holds_a_new_message(refused.code) =>
            {
                attempt.rollback().await?;
                Ok(None)
            }
            Err(refused) => Err(refused),
        }
    }

    /// Seal a waiting message for its computer and wake it. Both or neither: a
    /// message sealed for a computer that could not wake would have nobody to
    /// wake it again, while a waiting one has the drain.
    async fn send_waiting_now_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        sender: &crate::access::Access,
        request: &wire::Request,
        origin: Origin,
        now: i64,
    ) -> Result<Value, ApiError> {
        let mut acceptance = self
            .task_queue_action_tx(tx, row, sender, request, origin, now)
            .await?
            .ok_or_else(|| error("cloud_task_queue_delivery_update_required"))?;
        if let Some(wake) = self
            .wake_for_message_tx(tx, row, sender, request, origin, now)
            .await?
        {
            acceptance["wake"] = wake;
        }
        Ok(acceptance)
    }

    /// The message this conversation already has under the request's message
    /// id, when it is the same message sent again (a lost reply, resent under
    /// a new command). The same id with different content is refused. One a
    /// person removed is not in the way: sending it again is a new decision.
    async fn accepted_before_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        sender: &crate::access::Access,
        request: &wire::Request,
    ) -> Result<Option<Accepted>, ApiError> {
        let (wire::Action::Queue { message_id, .. } | wire::Action::Submit { message_id, .. }) =
            &request.action
        else {
            return Ok(None);
        };
        let stored: Option<Value> = sqlx::query_scalar("SELECT to_jsonb(q) FROM zuse_rust_task_command_queue q WHERE workspace_id=$1 AND session_id=$2 AND message_id=$3 AND state<>'deleted' FOR UPDATE")
            .bind(required(row, "workspace_id")?).bind(&request.session_id).bind(message_id).fetch_optional(&mut **tx).await?;
        let Some(stored) = stored else {
            return Ok(None);
        };
        let input = input_of(&request.action)?;
        // Edited since: what it says now is the person's last word.
        let edited = stored["claimed_command_id"].is_null() && stored["revision"] != 1;
        let same = edited || {
            let kept = self.open_queue_input(row, &request.session_id, &stored)?;
            kept.text == input.text
                && json!(kept.attachments) == json!(input.attachments)
                && kept.computer_files == input.computer_files
        };
        if !same || stored["actor_id"] != sender.actor.account_id.as_str() {
            return Err(error("cloud_task_queue_identity_conflict"));
        }
        let mut acceptance = json!({
            "id":stored["queue_id"],"messageId":message_id,"revision":stored["revision"],
        });
        if let Some(command) = stored["claimed_command_id"].as_str() {
            acceptance["state"] = json!("accepted");
            acceptance["executionCommandId"] = json!(command);
        } else {
            acceptance["state"] = json!("queued");
            acceptance["queuedItemId"] = stored["queue_id"].clone();
            if let Some(code) = stored["held_reason"].as_str() {
                acceptance["waitingFor"] = json!(held::queue_error(code));
            }
        }
        Ok(Some(Accepted {
            acceptance,
            held: None,
        }))
    }

    /// Seal the message for its computer, keep its record, and wake the
    /// computer when asked. All of it or nothing.
    async fn send_at_once_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        sender: &crate::access::Access,
        request: &wire::Request,
        origin: Origin,
        now: i64,
    ) -> Result<Value, ApiError> {
        let wire::Action::Submit {
            message_id,
            payload,
            attachments,
            based_on,
        } = &request.action
        else {
            return Err(error("cloud_task_queue_delivery_update_required"));
        };
        let mut acceptance = self
            .task_seal_submit_tx(
                tx,
                row,
                sender,
                &request.command_id,
                &request.session_id,
                message_id,
                payload,
                attachments,
                based_on.clone(),
                now,
            )
            .await?;
        let input = input_of(&request.action)?;
        if let Some(selection) = &input.run_selection {
            self.record_settings_tx(
                tx,
                row,
                sender,
                &request.session_id,
                Settings::of(selection),
            )
            .await?;
        }
        let workspace = required(row, "workspace_id")?;
        let ciphertext =
            self.seal_message(sender, workspace, &request.session_id, message_id, &input)?;
        let message = transitions::Row {
            workspace,
            session: &request.session_id,
            queue_id: message_id,
            message_id,
            actor_id: &sender.actor.account_id,
            actor: authorized_actor(sender),
            hold_for_turn_end: false,
            ciphertext,
            origin: Some(origin.as_str()),
            now,
        };
        if !transitions::sent_at_once_tx(&mut **tx, &message, &request.command_id).await? {
            return Err(error("cloud_task_queue_identity_conflict"));
        }
        if let Some(wake) = self
            .wake_for_message_tx(tx, row, sender, request, origin, now)
            .await?
        {
            acceptance["wake"] = wake;
        }
        Ok(acceptance)
    }

    pub(in crate::runtime) fn seal_message(
        &self,
        sender: &crate::access::Access,
        workspace: &str,
        session: &str,
        queue_id: &str,
        input: &Input,
    ) -> Result<String, ApiError> {
        self.master
            .seal_api(
                &context(&sender.owner_id, workspace, session, "queue", queue_id),
                &serde_json::to_string(input)
                    .map_err(|_| ApiError::bad_request("cloud_task_input_invalid"))?,
            )
            .map_err(ApiError::unavailable_because(
                "cloud_task_command_encryption_failed",
            ))
    }

    /// The one wake a message asks for: always when its sender asked, and for
    /// any message to a sleeping computer. An agent on another computer is the
    /// exception: only an Intern may wake its own threads, and it asks. The
    /// wake checks the plan and credits before it starts anything. An error
    /// leaves nothing behind.
    pub(super) async fn wake_for_message_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        sender: &crate::access::Access,
        request: &wire::Request,
        origin: Origin,
        now: i64,
    ) -> Result<Option<Value>, ApiError> {
        let asleep = row["desired_state"] == "paused"
            && origin != Origin::Thread
            && self.message_parts.on(Part::QueuedWakes);
        if request.wake != wire::WakePolicy::ExplicitResume && !asleep {
            return Ok(None);
        }
        self.wake_tx(tx, row, sender, &request.command_id, now)
            .await
            .map(Some)
    }

    /// One wake, in a savepoint: an error leaves the transaction usable and
    /// nothing of the wake behind.
    pub(super) async fn wake_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        sender: &crate::access::Access,
        key: &str,
        now: i64,
    ) -> Result<Value, ApiError> {
        let mut attempt = sqlx::Acquire::begin(&mut **tx).await?;
        match self
            .task_command_wake_tx(&mut attempt, row, &sender.actor.account_id, key, now)
            .await
        {
            Ok(wake) => {
                transitions::woken_tx(&mut *attempt, required(row, "workspace_id")?).await?;
                attempt.commit().await?;
                Ok(wake)
            }
            Err(refused) => {
                attempt.rollback().await?;
                // Not enough plan, credits or access is an answer. Anything
                // else nobody listed only means the computer can't start now.
                if refused.status == axum::http::StatusCode::FORBIDDEN || held::listed(refused.code)
                {
                    return Err(refused);
                }
                tracing::warn!(workspace = %row["workspace_id"], code = refused.code, "Computer could not wake");
                Err(error("cloud_lifecycle_transition_unavailable"))
            }
        }
    }

    /// The conversation's settings follow the message that was just accepted,
    /// and only then: a message promoted later never brings back what it was
    /// queued with. Settings this computer does not offer are not recorded.
    pub(in crate::runtime) async fn record_settings_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        sender: &crate::access::Access,
        session: &str,
        settings: Settings,
    ) -> Result<(), ApiError> {
        let (policy, _) = self.task_policy_tx(tx, row).await?;
        if !policy
            .catalog_for(&settings.harness)
            .is_ok_and(|catalog| catalog.resolve_model(&settings.model).is_some())
        {
            return Ok(());
        }
        let id = required(row, "workspace_id")?;
        let previous: Option<String> = sqlx::query_scalar("SELECT metadata_ciphertext FROM zuse_rust_task_command_sessions WHERE workspace_id=$1 AND session_id=$2")
            .bind(id).bind(session).fetch_one(&mut **tx).await?;
        let sealed_as = context(&sender.owner_id, id, session, "session", "metadata");
        let mut metadata = match &previous {
            Some(previous) => {
                let text = self.master.open_api(&sealed_as, previous).map_err(
                    ApiError::unavailable_because("cloud_task_session_unavailable"),
                )?;
                serde_json::from_slice::<Value>(&text).map_err(ApiError::unavailable_because(
                    "cloud_task_session_unavailable",
                ))?
            }
            None => json!({}),
        };
        if !metadata.is_object() {
            return Err(ApiError::unavailable("cloud_task_session_unavailable"));
        }
        let config = settings.config();
        if metadata["config"] == config {
            return Ok(());
        }
        metadata["config"] = config;
        let sealed = self
            .master
            .seal_api(&sealed_as, &metadata.to_string())
            .map_err(ApiError::unavailable_because(
                "cloud_task_command_encryption_failed",
            ))?;
        sqlx::query("UPDATE zuse_rust_task_command_sessions SET metadata_ciphertext=$3 WHERE workspace_id=$1 AND session_id=$2")
            .bind(id).bind(session).bind(sealed).execute(&mut **tx).await?;
        Ok(())
    }
}

/// A conversation's agent settings as its record keeps them.
pub(in crate::runtime) struct Settings {
    harness: zuse_protocol::HarnessId,
    model: String,
    rest: Value,
}
impl Settings {
    fn of(selection: &wire::RunSelection) -> Self {
        let mut options = selection.model_options.clone();
        super::super::task_commands::drop_device_model_options(&mut options);
        Self {
            harness: selection.harness,
            model: selection.model.clone(),
            rest: json!({"reasoning":selection.reasoning,"modelOptions":options,"sandbox":selection.sandbox,"plan":selection.plan.unwrap_or(false)}),
        }
    }
    fn config(self) -> Value {
        let mut config = self.rest;
        config["harness"] = json!(self.harness);
        config["model"] = json!(self.model);
        config
    }
}

/// Everything a message was sent with, whichever request carried it.
pub(in crate::runtime) fn input_of(action: &wire::Action) -> Result<Input, ApiError> {
    match action {
        wire::Action::Queue { input, .. } => Ok(input.clone()),
        wire::Action::Submit {
            payload: Payload::Run { request: run, .. },
            attachments,
            ..
        } => Ok(Input {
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
                // A run request names no payer; its harness and model decide
                // it when it is sent.
                payer: None,
                plan: Some(run.plan),
            }),
            attachments: attachments.clone(),
            computer_files: run.attachments.clone(),
            ..Input::text(run.prompt.clone())
        }),
        wire::Action::Submit {
            payload: Payload::Steer { prompt, .. },
            ..
        } => Ok(Input::text(prompt.clone())),
        _ => Err(error("cloud_task_queue_delivery_update_required")),
    }
}

/// The request as a waiting message. One that asked for a turn takes its
/// message id as its queue id, so the sent bubble becomes its queued row. A
/// message meant for the running turn becomes the next turn: the computer
/// that ran it is not there.
fn waiting_form(request: &wire::Request) -> Result<Cow<'_, wire::Request>, ApiError> {
    let wire::Action::Submit { message_id, .. } = &request.action else {
        return Ok(Cow::Borrowed(request));
    };
    let input = input_of(&request.action)?;
    super::super::task_commands::validation::input(&input)?;
    Ok(Cow::Owned(wire::Request {
        command_id: request.command_id.clone(),
        session_id: request.session_id.clone(),
        action: wire::Action::Queue {
            queue_id: message_id.clone(),
            message_id: message_id.clone(),
            input,
            hold_for_turn_end: true,
            join_turn: false,
        },
        wake: request.wake,
    }))
}
