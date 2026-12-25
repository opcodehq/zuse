//! The one way a message gets in. Desktop, web, phones, chat apps, pull
//! request activity, threads and a new computer's first message all end in [`RuntimeControl::accept_tx`]: it
//! answers the sender's own mistakes at once, and keeps everything else, sent
//! now or held with a reason. A computer that cannot take the message, or
//! cannot be woken, is never a refusal.
//!
//! One exception, checked by [`super::accept_lint`]: a turn a computer
//! started itself is not accepted, it is recorded when the computer tells of
//! it ([`super::self_started`]).
use super::*;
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
    /// An agent on another computer that is not this conversation's Intern.
    Thread,
    /// An Intern to one of its own worker threads.
    OwnThread,
    /// A worker thread's report to the Intern that asked for the work.
    Report,
    PullRequest,
    /// The first message of a new computer.
    Launch,
    /// An automation a person set up.
    Automation,
    /// A turn its computer started itself, for an automation of its project.
    /// Never accepted here: the computer tells of it
    /// ([`super::self_started`]). The server neither runs it again nor wakes
    /// a computer for it.
    SelfStarted,
}
impl Origin {
    /// The stored word: the one a record shows
    /// (`zuse_protocol::messages::origin`).
    pub(in crate::runtime) fn as_str(self) -> &'static str {
        use zuse_protocol::messages::origin;
        match self {
            Self::App => origin::APP,
            Self::Chat => origin::CHAT,
            Self::Thread => origin::THREAD,
            Self::OwnThread => origin::OWN_THREAD,
            Self::Report => origin::REPORT,
            Self::PullRequest => origin::PULL_REQUEST,
            Self::Launch => origin::LAUNCH,
            Self::Automation => origin::AUTOMATION,
            Self::SelfStarted => origin::SELF_STARTED,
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

/// Whether the settings a message names are judged when it is accepted
/// ([`RuntimeControl::offered_tx`]). Only the released apps' adapter
/// (`legacy.rs`) says they are not, and is what `AsSent` stands for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::runtime) enum Named {
    Judged,
    /// Taken as sent, and judged when the message is sent.
    AsSent,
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
    /// Accept a message from anywhere on the server. Whether it wakes the
    /// computer is its origin's (`wake.rs`).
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
            wake: Default::default(),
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
    #[allow(clippy::too_many_arguments)]
    pub(in crate::runtime) async fn accept_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        sender: &crate::access::Access,
        request: &wire::Request,
        origin: Origin,
        named: Named,
        now: i64,
    ) -> Result<Accepted, ApiError> {
        self.accept_labelled_tx(tx, row, sender, request, origin, named, None, now)
            .await
    }

    /// [`Self::accept_tx`] for the message a chat app started a computer
    /// with. Sealed at once, it keeps that app's label (`source`) where its
    /// computer reads one, as a waiting chat message does.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::runtime) async fn accept_labelled_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        sender: &crate::access::Access,
        request: &wire::Request,
        origin: Origin,
        named: Named,
        source: Option<&zuse_protocol::slack::MessageSource>,
        now: i64,
    ) -> Result<Accepted, ApiError> {
        if source.is_some() && origin != Origin::Chat {
            return Err(ApiError::bad_request(
                "cloud_task_message_source_not_allowed",
            ));
        }
        if let Some(existing) = self.accepted_before_tx(tx, row, request).await? {
            return Ok(existing);
        }
        // The message a person sends after a Stop is what they want now: it
        // resumes the queue and goes before what waited there.
        let typed = matches!(origin, Origin::App | Origin::Launch);
        let first = (typed || matches!(request.action, wire::Action::Submit { .. }))
            && self
                .resume_queue_tx(tx, row, &request.session_id, now)
                .await?
            && typed;
        let mut held = self.not_now_tx(tx, row, &request.session_id).await?;
        if named == Named::Judged
            && let Err(refused) = self.offered_tx(tx, row, request).await
        {
            // A running turn keeps what it runs with: a message that joins
            // it needs none of the settings it names.
            let joined = match held {
                None => {
                    self.join_keeping_settings_tx(
                        tx, row, sender, request, origin, &refused, first, now,
                    )
                    .await?
                }
                Some(_) => None,
            };
            return joined.ok_or(refused);
        }
        let mut asleep = false;
        if held.is_none()
            && let wire::Action::Submit {
                message_id,
                payload,
                ..
            } = &request.action
            && (first
                || !self
                    .behind_tx(tx, row, &request.session_id, message_id)
                    .await?)
            && !(matches!(payload, Payload::Run { .. })
                && self.joining_tx(tx, row, &request.session_id).await?)
            && !(matches!(payload, Payload::Steer { .. })
                && self
                    .turn_stops_tx(tx, required(row, "workspace_id")?, &request.session_id)
                    .await?)
        {
            // A savepoint: a computer that can't take it, or can't wake,
            // leaves nothing behind but the waiting message below.
            let mut attempt = sqlx::Acquire::begin(&mut **tx).await?;
            match self
                .send_at_once_tx(&mut attempt, row, sender, request, origin, source, now)
                .await
            {
                Ok(Some(acceptance)) => {
                    attempt.commit().await?;
                    return Ok(Accepted {
                        acceptance,
                        held: None,
                    });
                }
                // Its computer stays asleep: the wake below is the one that
                // counts, for the message that waits.
                Ok(None) => {
                    attempt.rollback().await?;
                    asleep = true;
                }
                Err(refused) if held::holds_a_new_message(refused.code) => {
                    attempt.rollback().await?;
                    held = Some(refused.code);
                }
                Err(refused) => return Err(refused),
            }
        }
        let waiting = legacy::waiting_form(request)?;
        let mut acceptance = self
            .task_queue_action_tx(tx, row, sender, &waiting, origin, now)
            .await?
            .ok_or_else(|| error("cloud_task_queue_delivery_update_required"))?;
        if let wire::Action::Queue { input, .. } = &waiting.action
            && let Some(selection) = &input.run_selection
        {
            self.record_settings_tx(tx, row, sender, &request.session_id, selection, now)
                .await?;
        }
        if first && let wire::Action::Queue { queue_id, .. } = &waiting.action {
            self.first_in_queue_tx(tx, row, sender, &request.session_id, queue_id, now)
                .await?;
        }
        if held.is_none()
            && (first || !self.waits_behind_tx(tx, row, request).await?)
            && let Some(acceptance) = self
                .join_turn_tx(
                    tx,
                    row,
                    sender,
                    request,
                    origin,
                    acceptance["revision"].as_i64().unwrap_or(1),
                    now,
                )
                .await?
        {
            return Ok(Accepted {
                acceptance,
                held: None,
            });
        }
        // The message waits: the wake rule decides whether its computer
        // starts for it, and says why when it does not.
        let wake = self.evaluate_tx(tx, row, now).await?;
        if let Some(reply) = wake.reply() {
            acceptance["wake"] = reply;
        }
        if let Some(code) = wake.held() {
            held = Some(code);
        } else if asleep && held.is_none() {
            // It waits where the rule does not look (a queue a person
            // paused), and it was not sent because its computer sleeps.
            held = Some(wire::QUEUE_COMPUTER_ASLEEP);
        }
        if let wire::Action::Submit { message_id, .. } = &request.action {
            // Asked for a turn, got a waiting message: say so. A sender that
            // queued it already expects it to wait.
            acceptance["queuedItemId"] = json!(message_id);
        }
        let mut accepted = Accepted { acceptance, held };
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
        if matches!(request.action, wire::Action::Submit { .. }) {
            accepted.acceptance["waitingFor"] = json!(held::queue_error(code));
        }
        Ok(accepted)
    }

    /// A message that names an agent or model this computer does not offer is
    /// refused, whether it would be sent at once, wait or join the turn:
    /// nothing it could wait for brings the model. Asked before anything of
    /// the message is kept. One that names none runs on the conversation's.
    async fn offered_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        request: &wire::Request,
    ) -> Result<(), ApiError> {
        let (harness, model, reasoning, options) = match &request.action {
            wire::Action::Submit {
                payload: Payload::Run { request, .. },
                ..
            } => (
                request.harness,
                request.model.as_deref(),
                request.reasoning,
                &request.model_options,
            ),
            wire::Action::Queue {
                input:
                    Input {
                        run_selection: Some(named),
                        ..
                    },
                ..
            } => (
                Some(named.harness),
                Some(named.model.as_str()),
                named.reasoning,
                &named.model_options,
            ),
            _ => return Ok(()),
        };
        let (policy, _) = self.task_policy_tx(tx, row).await?;
        super::super::task_commands::require_offered(&policy, harness, model, reasoning, options)
            .map(drop)
    }

    /// Whether the message `queue_id`, new or waiting, comes after a typed
    /// one ([`promote::TYPED`]) that still waits. Then it waits too, whatever
    /// its app asked for: the order of a conversation is decided here, under
    /// the workspace lock, and by nobody else.
    async fn behind_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        session: &str,
        queue_id: &str,
    ) -> Result<bool, ApiError> {
        Ok(sqlx::query_scalar(&format!("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_queue q WHERE q.workspace_id=$1 AND q.session_id=$2 AND q.state='queued' AND q.queue_id<>$3 AND {} AND NOT EXISTS(SELECT 1 FROM zuse_rust_task_command_queue mine WHERE mine.workspace_id=$1 AND mine.session_id=$2 AND mine.queue_id=$3 AND mine.state='queued' AND (mine.position,mine.queue_id)<(q.position,q.queue_id)))", promote::TYPED))
            .bind(required(row, "workspace_id")?)
            .bind(session)
            .bind(queue_id)
            .fetch_one(&mut **tx)
            .await?)
    }

    /// [`Self::behind_tx`] for a message that was just added to those that
    /// wait and is to join the turn; false for any other.
    async fn waits_behind_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        request: &wire::Request,
    ) -> Result<bool, ApiError> {
        match &request.action {
            wire::Action::Queue {
                queue_id,
                join_turn: true,
                ..
            } => self.behind_tx(tx, row, &request.session_id, queue_id).await,
            _ => Ok(false),
        }
    }

    /// Whether a message was sent into a turn and its computer has not taken
    /// it yet. The turn may be over when it arrives: then it is the next one,
    /// so a run sent now would be beside it, not after it.
    async fn joining_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        session: &str,
    ) -> Result<bool, ApiError> {
        Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_execution e JOIN zuse_rust_mailbox_commands c USING(workspace_id,command_id) WHERE e.workspace_id=$1 AND e.session_id=$2 AND e.state='queued' AND e.message_id IS NOT NULL AND c.lane='task-control:'||e.session_id AND c.envelope->>'kind'='zuse.session.steer')")
            .bind(required(row, "workspace_id")?)
            .bind(session)
            .fetch_one(&mut **tx)
            .await?)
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

    /// Send now, or join the running turn with, a message that already waits.
    /// When the computer is what stops it, the message goes on waiting.
    pub(in crate::runtime) async fn send_waiting_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        sender: &crate::access::Access,
        request: &wire::Request,
        origin: Origin,
        named: Named,
        now: i64,
    ) -> Result<Accepted, ApiError> {
        let mut held = self.not_now_tx(tx, row, &request.session_id).await?;
        if held.is_none() && named == Named::AsSent {
            self.steer_with_files_tx(tx, row, request).await?;
        }
        // Only a person's own Send now passes the messages before it. The
        // released apps also ask this by themselves for a message they just
        // queued, and then do not call it explicit.
        let in_its_place = match &request.action {
            wire::Action::SteerNow {
                explicit: false,
                queue_id,
                ..
            } => Some(queue_id),
            _ => None,
        };
        let behind = match in_its_place {
            Some(queue_id) => {
                self.behind_tx(tx, row, &request.session_id, queue_id)
                    .await?
            }
            None => false,
        };
        let mut cannot_join = behind;
        if held.is_none() && !behind {
            let mut attempt = sqlx::Acquire::begin(&mut **tx).await?;
            match self
                .send_waiting_now_tx(&mut attempt, row, sender, request, origin, now)
                .await
            {
                Ok(Some(acceptance)) => {
                    attempt.commit().await?;
                    return Ok(Accepted {
                        acceptance,
                        held: None,
                    });
                }
                Ok(None) => attempt.rollback().await?,
                // The turn can't take it, or can't yet.
                Err(refused) if refused.code.starts_with("cloud_task_steer_") => {
                    attempt.rollback().await?;
                    cannot_join = true;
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
        if cannot_join {
            let id = required(row, "workspace_id")?;
            match in_its_place {
                Some(queue_id) => {
                    transitions::joins_tx(&mut **tx, id, &request.session_id, queue_id).await?;
                }
                None => {
                    self.send_next_tx(tx, row, sender, &request.session_id, queue_id, now)
                        .await?;
                }
            }
        }
        // It goes on waiting: the wake rule is asked for it like for any
        // message that waits.
        let wake = self.evaluate_tx(tx, row, now).await?;
        if let Some(code) = wake.held() {
            held = Some(code);
        }
        transitions::hold_first_tx(
            &mut **tx,
            required(row, "workspace_id")?,
            &request.session_id,
            held,
            now,
        )
        .await?;
        let mut acceptance = json!({"id":queue_id,"messageId":message,"revision":revision,"state":"queued","waitingFor":held.map(held::queue_error),"queuedItemId":queue_id});
        if let Some(reply) = wake.reply() {
            acceptance["wake"] = reply;
        }
        Ok(Accepted { acceptance, held })
    }

    /// A message for the running turn that names settings this computer does
    /// not offer (`refused` says which way) joins it without them: the
    /// conversation keeps its own, and the message says so (`settings_kept`).
    /// `None`, with nothing left behind, when it does not join: it would run
    /// with those settings, so the refusal stands.
    #[allow(clippy::too_many_arguments)]
    async fn join_keeping_settings_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        sender: &crate::access::Access,
        request: &wire::Request,
        origin: Origin,
        refused: &ApiError,
        first: bool,
        now: i64,
    ) -> Result<Option<Accepted>, ApiError> {
        let wire::Action::Queue {
            queue_id,
            message_id,
            input,
            hold_for_turn_end,
            join_turn: true,
        } = &request.action
        else {
            return Ok(None);
        };
        let Some(reason) = refusal::reason_word(refused) else {
            return Ok(None);
        };
        // It is new here: whoever waits is before it.
        if !first
            && self
                .behind_tx(tx, row, &request.session_id, queue_id)
                .await?
        {
            return Ok(None);
        }
        let unnamed = wire::Request {
            command_id: request.command_id.clone(),
            session_id: request.session_id.clone(),
            wake: Default::default(),
            action: wire::Action::Queue {
                queue_id: queue_id.clone(),
                message_id: message_id.clone(),
                input: Input {
                    run_selection: None,
                    ..input.clone()
                },
                hold_for_turn_end: *hold_for_turn_end,
                join_turn: true,
            },
        };
        let mut attempt = sqlx::Acquire::begin(&mut **tx).await?;
        let waiting = self
            .task_queue_action_tx(&mut attempt, row, sender, &unnamed, origin, now)
            .await?
            .ok_or_else(|| error("cloud_task_queue_delivery_update_required"))?;
        let revision = waiting["revision"].as_i64().unwrap_or(1);
        let Some(acceptance) = self
            .join_turn_tx(&mut attempt, row, sender, &unnamed, origin, revision, now)
            .await?
        else {
            attempt.rollback().await?;
            return Ok(None);
        };
        // With no turn to join it was sealed as the next run, which would run
        // with the settings it names.
        let joined: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_queue q JOIN zuse_rust_mailbox_commands c ON c.workspace_id=q.workspace_id AND c.command_id=q.claimed_command_id WHERE q.workspace_id=$1 AND q.session_id=$2 AND q.message_id=$3 AND c.envelope->>'kind'='zuse.session.steer')")
            .bind(required(row, "workspace_id")?)
            .bind(&request.session_id)
            .bind(message_id)
            .fetch_one(&mut *attempt)
            .await?;
        if !joined {
            attempt.rollback().await?;
            return Ok(None);
        }
        sqlx::query("UPDATE zuse_rust_task_command_queue SET settings_kept=$4 WHERE workspace_id=$1 AND session_id=$2 AND message_id=$3")
            .bind(required(row, "workspace_id")?)
            .bind(&request.session_id)
            .bind(message_id)
            .bind(reason)
            .execute(&mut *attempt)
            .await?;
        attempt.commit().await?;
        Ok(Some(Accepted {
            acceptance,
            held: None,
        }))
    }

    /// A message meant for the running turn, just accepted as a waiting one,
    /// joins it, whatever settings it carries. `None` when no turn has named
    /// itself yet, it brings files, or the computer can't take it now: it
    /// stays the next turn.
    #[allow(clippy::too_many_arguments)]
    async fn join_turn_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        sender: &crate::access::Access,
        request: &wire::Request,
        origin: Origin,
        revision: i64,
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
            wake: Default::default(),
            action: wire::Action::SteerNow {
                explicit: true,
                queue_id: queue_id.clone(),
                revision,
                based_on: None,
            },
        };
        let mut attempt = sqlx::Acquire::begin(&mut **tx).await?;
        match self
            .send_waiting_now_tx(&mut attempt, row, sender, &join, origin, now)
            .await
        {
            Ok(Some(acceptance)) => {
                attempt.commit().await?;
                Ok(Some(acceptance))
            }
            Ok(None) => {
                attempt.rollback().await?;
                Ok(None)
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

    /// Seal a waiting message for its computer, which the wake rule starts
    /// when it sleeps. Both or neither: a message sealed for a computer that
    /// stays asleep would have nobody to ask for its wake again, while a
    /// waiting one has the drain. `None` when the computer stays asleep; the
    /// caller's savepoint undoes the seal.
    async fn send_waiting_now_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        sender: &crate::access::Access,
        request: &wire::Request,
        origin: Origin,
        now: i64,
    ) -> Result<Option<Value>, ApiError> {
        let acceptance = self
            .task_queue_action_tx(tx, row, sender, request, origin, now)
            .await?
            .ok_or_else(|| error("cloud_task_queue_delivery_update_required"))?;
        self.woken_tx(tx, row, acceptance, now).await
    }

    /// Ask the wake rule for a message just sealed, and add what it says to
    /// the acceptance. `None` when its computer stays asleep.
    async fn woken_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        mut acceptance: Value,
        now: i64,
    ) -> Result<Option<Value>, ApiError> {
        let wake = self.evaluate_tx(tx, row, now).await?;
        if wake.kept_asleep() {
            return Ok(None);
        }
        if let Some(reply) = wake.reply() {
            acceptance["wake"] = reply;
        }
        Ok(Some(acceptance))
    }

    /// The message this conversation already has under the request's message
    /// id. Sending an id again is the same message, whatever the bytes of the
    /// repeat and whoever sends it: where it is now is the answer. One that
    /// was cancelled stays cancelled, also when the cancel came first. `None`
    /// when the id is new here.
    pub(in crate::runtime) async fn accepted_before_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        request: &wire::Request,
    ) -> Result<Option<Accepted>, ApiError> {
        let (message_id, queue_id) = match &request.action {
            wire::Action::Queue {
                message_id,
                queue_id,
                ..
            } => (message_id, queue_id),
            wire::Action::Submit { message_id, .. } => (message_id, message_id),
            _ => return Ok(None),
        };
        let id = required(row, "workspace_id")?;
        // One that left with its conversation is not in the way.
        let stored: Option<Value> = sqlx::query_scalar("SELECT to_jsonb(q) FROM zuse_rust_task_command_queue q WHERE workspace_id=$1 AND session_id=$2 AND (message_id=$3 OR queue_id=$4) AND (state<>'deleted' OR cancelled_at IS NOT NULL) ORDER BY (message_id=$3) DESC LIMIT 1 FOR UPDATE")
            .bind(id).bind(&request.session_id).bind(message_id).bind(queue_id).fetch_optional(&mut **tx).await?;
        if let Some(stored) = stored {
            if stored["message_id"] != message_id.as_str() {
                return Err(error(ID_TAKEN));
            }
            return Ok(Some(Accepted {
                acceptance: legacy::repeat(&stored),
                held: None,
            }));
        }
        // Sent at once by a server that kept no row for it.
        let sent: Option<String> = sqlx::query_scalar("SELECT e.command_id FROM zuse_rust_task_command_execution e WHERE e.workspace_id=$1 AND e.session_id=$2 AND e.message_id=$3 AND NOT EXISTS(SELECT 1 FROM zuse_rust_task_command_queue q WHERE q.workspace_id=e.workspace_id AND q.session_id=e.session_id AND q.message_id=e.message_id) ORDER BY e.created_at DESC LIMIT 1")
            .bind(id).bind(&request.session_id).bind(message_id).fetch_optional(&mut **tx).await?;
        Ok(sent.map(|command| Accepted {
            acceptance: json!({
                "id":message_id,"messageId":message_id,"revision":1,
                "state":"accepted","executionCommandId":command,
            }),
            held: None,
        }))
    }

    /// Seal the message for its computer and keep its record; the wake rule
    /// starts a computer that sleeps. `None` when the computer stays asleep;
    /// the caller's savepoint leaves nothing of this behind.
    #[allow(clippy::too_many_arguments)]
    async fn send_at_once_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        sender: &crate::access::Access,
        request: &wire::Request,
        origin: Origin,
        source: Option<&zuse_protocol::slack::MessageSource>,
        now: i64,
    ) -> Result<Option<Value>, ApiError> {
        let wire::Action::Submit {
            message_id,
            payload,
            attachments,
            based_on,
        } = &request.action
        else {
            return Err(error("cloud_task_queue_delivery_update_required"));
        };
        let acceptance = self
            .task_seal_queued_tx(
                tx,
                row,
                sender,
                &request.command_id,
                &request.session_id,
                message_id,
                payload,
                attachments,
                based_on.clone(),
                source,
                false,
                now,
            )
            .await?;
        let input = legacy::input_of(&request.action)?;
        if let Some(selection) = &input.run_selection {
            self.record_settings_tx(tx, row, sender, &request.session_id, selection, now)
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
            joins_turn: false,
            ciphertext,
            origin: Some(origin.as_str()),
            now,
        };
        if !transitions::sent_at_once_tx(&mut **tx, &message, &request.command_id).await? {
            return Err(error(ID_TAKEN));
        }
        self.woken_tx(tx, row, acceptance, now).await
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
}
