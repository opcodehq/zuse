//! A message that failed or was interrupted runs again: by itself when its
//! computer was lost under it, or when a person asks.
use super::*;
use crate::runtime::capabilities::RuntimeCapabilities;
use zuse_protocol::failure_class::FailureClass;

/// Times an interrupted message runs again without anyone asking. After that
/// only a person retries it.
const AUTOMATIC: i64 = 3;
/// How an attempt reads whose computer was lost under it. Every other end is
/// the agent's or a person's: repeating it by itself would repeat the failure,
/// or what a person stopped.
const LOST: [&str; 3] = [
    "runtime-process-lost",
    "runtime-execution-replaced",
    "runtime_lost",
];

/// Whether an attempt that ended with this code may have done part of its work.
fn cut_off(cause: Option<&str>) -> bool {
    use FailureClass::*;
    !matches!(
        FailureClass::from_error_code(cause),
        Some(NotStarted | ModelCapacity | CliModelUnsupported | AuthFailed | UnsupportedInput)
            | None
    )
}

/// How a waiting message's next attempt is sent.
pub(in crate::runtime) struct SentAs {
    /// The message id its computer sees.
    pub message_id: String,
    pub cut_off: bool,
}

impl RuntimeControl {
    fn retries_messages(&self, workspace: &Value) -> bool {
        RuntimeCapabilities::recorded(workspace).has(wire::MESSAGE_LIFECYCLE_CAPABILITY)
    }
    /// Its computer settles after a restart what it already had.
    pub(in crate::runtime) fn keeps_unstarted(&self, workspace: &Value) -> bool {
        self.message_parts.on(Part::Redelivery) && self.retries_messages(workspace)
    }

    /// A computer without the message lifecycle refuses a message id it has
    /// seen, so there a retry goes out under a new one, as apps send it.
    pub(in crate::runtime) fn sent_as(
        &self,
        workspace: &Value,
        message: &Value,
    ) -> Result<SentAs, ApiError> {
        let id = required(message, "message_id")?;
        let attempt = message["attempt"].as_i64().unwrap_or(1);
        let known = attempt <= 1 || self.retries_messages(workspace);
        Ok(SentAs {
            message_id: if known {
                id.to_owned()
            } else {
                promote::attempt_id(id, attempt)
            },
            // Only sent to a computer that reads the field.
            cut_off: attempt > 1
                && self.retries_messages(workspace)
                && cut_off(message["retry_cause"].as_str()),
        })
    }

    /// Send again, as their next attempt, the messages whose computer was lost
    /// under these commands. Not one that ran out of retries, that a person
    /// stopped, or that a chat app sent: the chat app asks again itself.
    /// Returns the commands that were retried.
    pub(in crate::runtime) async fn retry_lost_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        workspace: &Value,
        commands: &[String],
        now: i64,
    ) -> Result<Vec<String>, ApiError> {
        if commands.is_empty()
            || !self.message_parts.on(Part::Retries)
            || !self.retries_messages(workspace)
        {
            return Ok(vec![]);
        }
        let id = required(workspace, "workspace_id")?;
        let lost: Vec<Value> = sqlx::query_scalar("SELECT to_jsonb(q) FROM zuse_rust_task_command_queue q JOIN zuse_rust_task_command_execution e ON e.workspace_id=q.workspace_id AND e.command_id=q.claimed_command_id JOIN zuse_rust_task_command_sessions s ON s.workspace_id=q.workspace_id AND s.session_id=q.session_id WHERE q.workspace_id=$1 AND q.claimed_command_id=ANY($2) AND q.state='claimed' AND q.attempt<=$3 AND q.origin IS DISTINCT FROM 'chat' AND s.state='active' AND NOT s.queue_paused AND e.state IN ('failed','outcome-unknown') AND e.error_code=ANY($4) ORDER BY q.position,q.queue_id FOR UPDATE OF q")
            .bind(id).bind(commands).bind(AUTOMATIC).bind(&LOST[..]).fetch_all(&mut **tx).await?;
        let mut retried = vec![];
        for message in &lost {
            let session = required(message, "session_id")?;
            if !self.can_run_again(workspace, session, message)
                || !transitions::retry_tx(
                    &mut **tx,
                    id,
                    session,
                    required(message, "message_id")?,
                    now,
                )
                .await?
            {
                continue;
            }
            tracing::info!(workspace = %id, attempt = message["attempt"].as_i64().unwrap_or(1) + 1, "Interrupted message runs again");
            retried.push(required(message, "claimed_command_id")?.to_owned());
            self.enqueue_task_drain_tx(tx, workspace, session, now)
                .await?;
            self.message_changed_tx(tx, workspace, session, now).await?;
        }
        Ok(retried)
    }

    /// A queued message can't be a goal, so a goal is not sent again.
    pub(super) fn can_run_again(&self, workspace: &Value, session: &str, message: &Value) -> bool {
        self.open_queue_input(workspace, session, message)
            .is_ok_and(|input| !input.as_goal)
    }

    /// Every open app reads the conversation again.
    async fn message_changed_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        workspace: &Value,
        session: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        sqlx::query("INSERT INTO zuse_rust_account_event_outbox(owner_id,kind,resource_id,workspace_id,payload,created_at) VALUES($1,'task-command-progress',$2,$3,'{\"commandAdmissionVersion\":2}'::jsonb,$4)")
            .bind(required(workspace, "account_id")?).bind(session).bind(required(workspace, "workspace_id")?).bind(now).execute(&mut **tx).await?;
        Ok(())
    }

    /// Someone asks for a failed or interrupted message again. It waits like
    /// any other message and wakes its computer. Asking twice is asking once.
    pub(in crate::runtime) async fn retry_message_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        workspace: &Value,
        sender: &crate::access::Access,
        request: &wire::Request,
        origin: Origin,
        now: i64,
    ) -> Result<Accepted, ApiError> {
        let wire::Action::Retry { message_id } = &request.action else {
            return Err(error("cloud_task_message_not_retryable"));
        };
        if !self.message_parts.on(Part::Retries) {
            return Err(error("cloud_task_message_not_retryable"));
        }
        let (id, session) = (required(workspace, "workspace_id")?, &request.session_id);
        let message: Option<Value> = sqlx::query_scalar("SELECT to_jsonb(q) FROM zuse_rust_task_command_queue q WHERE workspace_id=$1 AND session_id=$2 AND message_id=$3 AND state<>'deleted' FOR UPDATE")
            .bind(id).bind(session).bind(message_id).fetch_optional(&mut **tx).await?;
        let message = message.ok_or_else(|| ApiError::not_found("cloud_task_queue_not_found"))?;
        let waits = message["state"] == "queued";
        if !waits
            && (!self.can_run_again(workspace, session, &message)
                || !transitions::retry_tx(&mut **tx, id, session, message_id, now).await?)
        {
            return Err(error("cloud_task_message_not_retryable"));
        }
        let mut acceptance = json!({"id":message["queue_id"],"messageId":message_id,"state":"queued","queuedItemId":message["queue_id"]});
        let mut held = self.not_now_tx(tx, workspace, session).await?;
        match self
            .wake_for_message_tx(tx, workspace, sender, request, origin, now)
            .await
        {
            Ok(Some(wake)) => acceptance["wake"] = wake,
            Ok(None) => {}
            Err(refused) => {
                transitions::wake_owed_tx(&mut **tx, id, session, message_id).await?;
                acceptance["wake"] = json!({"state":"held","reason":refused.code});
                held = Some(refused.code);
            }
        }
        if held.is_some() {
            transitions::hold_first_tx(&mut **tx, id, session, held, now).await?;
        }
        self.message_changed_tx(tx, workspace, session, now).await?;
        Ok(Accepted { acceptance, held })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_attempt_that_may_have_worked_was_cut_off() {
        for cause in [
            "runtime-process-lost",
            "stalled",
            "harness_crash",
            "unknown",
        ] {
            assert!(cut_off(Some(cause)), "{cause}");
        }
        for cause in [
            Some("not_started"),
            Some("auth_failed"),
            Some("model_capacity"),
            None,
        ] {
            assert!(!cut_off(cause), "{cause:?}");
        }
        assert!(LOST.iter().all(|code| {
            FailureClass::from_error_code(Some(code)) == Some(FailureClass::RuntimeLost)
        }));
    }
}
