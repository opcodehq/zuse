//! A conversation's messages as every app will show them.
use super::*;
use state::{Attempt, Facts, state_of};
use zuse_protocol::cloud_task_commands::{Input, MessageRecord, MessageState};
use zuse_protocol::failure_class::FailureClass;
use zuse_protocol::messages::Receipt;

/// Messages one read returns, besides everything still waiting.
const RECENT: i64 = 64;

/// [`state_of`] the stored rows.
fn shown(
    message: Option<&Value>,
    attempt: Option<&Value>,
    behind: bool,
    turn_running: bool,
) -> state::Shown {
    state_of(&Facts {
        row: message.and_then(|message| message["state"].as_str()),
        held: message.and_then(|message| message["held_reason"].as_str()),
        editing: message.is_some_and(|message| message["edit_lease_hash"].is_string()),
        behind,
        turn_running,
        attempt: attempt.map(|attempt| Attempt {
            state: attempt["state"].as_str().unwrap_or_default(),
            delivered: attempt["delivered_at"].is_i64(),
            code: attempt["error_code"].as_str(),
        }),
    })
}

impl RuntimeControl {
    /// The conversation's newest messages and all its waiting ones, in the
    /// order they were sent. A message from before every message had a row
    /// is read from its attempt.
    pub(in crate::runtime) async fn message_records_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        session: &str,
    ) -> Result<Vec<MessageRecord>, ApiError> {
        if !super::super::task_commands::command_mode(row) {
            return Ok(vec![]);
        }
        let id = required(row, "workspace_id")?;
        let owner = required(row, "account_id")?;
        let stored: Vec<(Option<Value>, Option<Value>)> = sqlx::query_as("WITH kept AS (SELECT * FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND session_id=$2 AND (state<>'deleted' OR cancelled_at IS NOT NULL) ORDER BY state IN ('queued','carried') DESC,created_at DESC,queue_id DESC LIMIT $3+(SELECT count(*) FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND session_id=$2 AND state IN ('queued','carried'))),
             earlier AS (SELECT * FROM zuse_rust_task_command_execution e WHERE workspace_id=$1 AND session_id=$2 AND message_id IS NOT NULL AND NOT EXISTS(SELECT 1 FROM zuse_rust_task_command_queue q WHERE q.workspace_id=e.workspace_id AND q.session_id=e.session_id AND (q.message_id=e.message_id OR q.claimed_command_id=e.command_id)) ORDER BY created_at DESC,command_id DESC LIMIT $3)
             SELECT to_jsonb(k),to_jsonb(e) FROM kept k LEFT JOIN zuse_rust_task_command_execution e ON e.workspace_id=k.workspace_id AND e.command_id=k.claimed_command_id
             UNION ALL SELECT NULL,to_jsonb(earlier) FROM earlier")
            .bind(id).bind(session).bind(RECENT).fetch_all(&mut **tx).await?;
        let first = stored
            .iter()
            .filter_map(|(message, _)| message.as_ref())
            .filter(|message| message["state"] == "queued")
            .map(|message| (message["position"].as_i64(), message["queue_id"].as_str()))
            .min();
        let turn_running = stored.iter().any(|(_, attempt)| {
            attempt.as_ref().is_some_and(|attempt| {
                matches!(
                    attempt["state"].as_str(),
                    Some("queued" | "starting" | "running" | "waiting-input")
                )
            })
        });
        let mut records = Vec::with_capacity(stored.len());
        for (message, attempt) in &stored {
            let (message, attempt) = (message.as_ref(), attempt.as_ref());
            let Some(source) = message.or(attempt) else {
                continue;
            };
            let opened = match message {
                Some(message) => self.open_queue_input(row, session, message),
                None => self.open_presentation(owner, id, session, source),
            };
            // One record nobody can open must not take the history with it.
            let input = match opened {
                Ok(input) => input,
                Err(error) => {
                    tracing::warn!(workspace = %id, message = %source["message_id"], code = error.code, "Message record left out: it can't be opened");
                    continue;
                }
            };
            let at = |row: Option<&Value>, key: &str| row.and_then(|row| row[key].as_i64());
            let waiting = message.filter(|message| message["state"] == "queued");
            let place = |message: &Value| -> (Option<i64>, Option<String>) {
                (
                    message["position"].as_i64(),
                    message["queue_id"].as_str().map(str::to_owned),
                )
            };
            let code = attempt.and_then(|attempt| attempt["error_code"].as_str());
            let shown = shown(
                message,
                attempt,
                waiting.is_some_and(|message| {
                    let (position, queue) = place(message);
                    first != Some((position, queue.as_deref()))
                }),
                turn_running,
            );
            records.push(MessageRecord {
                message_id: required(source, "message_id")?.to_owned(),
                session_id: session.to_owned(),
                state: shown.state,
                held_reason: shown.held.map(str::to_owned),
                outcome_code: matches!(
                    shown.state,
                    MessageState::Failed | MessageState::Interrupted
                )
                .then(|| FailureClass::from_error_code(code))
                .flatten()
                .map(|class| class.as_str().to_owned()),
                waiting_for_person: shown.waiting_for_person,
                attempt: at(message, "attempt")
                    .and_then(|attempt| u32::try_from(attempt).ok())
                    .unwrap_or(1),
                retry_cause: message
                    .and_then(|message| message["retry_cause"].as_str())
                    .map(str::to_owned),
                notice_open: attempt.is_some_and(|attempt| attempt["notice_open"] == true),
                can_retry: message.is_some()
                    && self.message_parts.on(Part::Retries)
                    && !input.as_goal
                    && matches!(
                        shown.state,
                        MessageState::Failed | MessageState::Interrupted
                    ),
                revision: at(message, "revision").unwrap_or(1),
                position: at(waiting, "position"),
                queue_id: waiting.and_then(|message| place(message).1),
                turn_id: attempt
                    .and_then(|attempt| attempt["turn_id"].as_str())
                    .map(str::to_owned),
                accepted_at: at(Some(source), "created_at").unwrap_or_default(),
                delivered_at: at(attempt, "delivered_at"),
                started_at: at(attempt, "started_at"),
                finished_at: at(attempt, "finished_at").or(at(message, "cancelled_at")),
                input,
            });
        }
        // Nobody can run a message again whose files are gone.
        let files: Vec<&str> = records
            .iter()
            .filter(|record| record.can_retry)
            .flat_map(|record| &record.input.attachments)
            .map(|file| file.asset_id.as_str())
            .collect();
        if !files.is_empty() {
            let kept: Vec<String> = sqlx::query_scalar("SELECT asset_id FROM zuse_rust_launch_assets WHERE workspace_id=$1 AND asset_id=ANY($2) AND state='ready'")
                .bind(id).bind(&files).fetch_all(&mut **tx).await?;
            for record in &mut records {
                let files = &record.input.attachments;
                record.can_retry &= files.iter().all(|file| kept.contains(&file.asset_id));
            }
        }
        records.sort_by_key(|record| {
            // What waits comes last, in the order it will be sent.
            (
                record.position.is_some(),
                record.position,
                record.accepted_at,
            )
        });
        let sent = records.iter().filter(|r| r.position.is_none()).count();
        records.drain(..sent.saturating_sub(RECENT as usize));
        Ok(records)
    }

    /// What a request answers about the message it named by its message or
    /// queue id.
    pub(in crate::runtime) async fn message_receipt_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        workspace: &str,
        session: &str,
        key: &str,
    ) -> Result<Option<Receipt>, ApiError> {
        let found: Option<(Value, Option<Value>, bool, bool)> = sqlx::query_as("SELECT to_jsonb(q),to_jsonb(e),
              EXISTS(SELECT 1 FROM zuse_rust_task_command_queue b WHERE b.workspace_id=q.workspace_id AND b.session_id=q.session_id AND b.state='queued' AND (b.position,b.queue_id)<(q.position,q.queue_id)),
              EXISTS(SELECT 1 FROM zuse_rust_task_command_execution r WHERE r.workspace_id=q.workspace_id AND r.session_id=q.session_id AND r.message_id IS NOT NULL AND r.state IN ('queued','starting','running','waiting-input'))
             FROM zuse_rust_task_command_queue q LEFT JOIN zuse_rust_task_command_execution e ON e.workspace_id=q.workspace_id AND e.command_id=q.claimed_command_id
             WHERE q.workspace_id=$1 AND q.session_id=$2 AND (q.message_id=$3 OR q.queue_id=$3) ORDER BY q.message_id=$3 DESC LIMIT 1")
            .bind(workspace).bind(session).bind(key).fetch_optional(&mut **tx).await?;
        let Some((message, attempt, behind, turn_running)) = found else {
            return Ok(None);
        };
        let shown = shown(Some(&message), attempt.as_ref(), behind, turn_running);
        Ok(Some(Receipt {
            message_id: required(&message, "message_id")?.to_owned(),
            state: shown.state,
            held_reason: shown.held.map(str::to_owned),
            attempt: message["attempt"]
                .as_i64()
                .and_then(|attempt| u32::try_from(attempt).ok())
                .unwrap_or(1),
            revision: message["revision"].as_i64().unwrap_or(1),
            reference: None,
        }))
    }

    /// The text of a message that has only its attempt.
    pub(super) fn open_presentation(
        &self,
        owner: &str,
        id: &str,
        session: &str,
        attempt: &Value,
    ) -> Result<Input, ApiError> {
        let command = required(attempt, "command_id")?;
        let text = self
            .master
            .open_api(
                &context(owner, id, session, "presentation", command),
                required(attempt, "presentation_ciphertext")?,
            )
            .map_err(ApiError::unavailable_because(
                "cloud_task_admission_unavailable",
            ))?;
        let shown: Value = serde_json::from_slice(&text).map_err(ApiError::unavailable_because(
            "cloud_task_admission_unavailable",
        ))?;
        Ok(Input {
            attachments: serde_json::from_value(shown["attachments"].clone()).unwrap_or_default(),
            run_selection: serde_json::from_value(shown["runSelection"].clone())
                .unwrap_or_default(),
            ..Input::text(shown["text"].as_str().unwrap_or_default().to_owned())
        })
    }
}
