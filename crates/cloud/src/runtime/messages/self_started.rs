//! The one message that does not enter through [`super::accept`]: a turn its
//! computer started itself, for an automation of the project it holds. The
//! computer picks the conversation, the model and the prompt; the server
//! hears of the turn from the computer and keeps its record from then on:
//! read with its conversation, moved on by the computer's reports like any
//! attempt, counted while it runs.
//!
//! What the server never does for it: seal or send anything (the computer
//! already runs it), run it again ([`super::retry::due`]), or wake a
//! computer ([`super::wake`]). [`super::accept_lint`] names this file as the
//! only way in beside `accept_tx`.
use super::*;
use zuse_protocol::cloud_task_commands::{Input, MAX_TEXT_BYTES};

/// What a computer says of a turn it started itself, before its first report
/// about it (`POST …/runtime/commands/self-started`).
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelfStarted {
    pub command_id: String,
    pub session_id: String,
    pub message_id: String,
    pub automation_id: String,
    pub text: String,
    pub fingerprint: String,
    pub storage_incarnation_id: String,
}

impl RuntimeControl {
    /// Keep the record of a turn this computer started itself: the message,
    /// with what was asked, and its attempt, delivered and not yet running.
    /// The computer's reports about `command_id` follow. Told again, it is the
    /// same turn and nothing is written.
    pub async fn self_started_turn(
        &self,
        id: &str,
        credential: &str,
        turn: &SelfStarted,
        now: i64,
    ) -> Result<Value, ApiError> {
        use super::super::task_commands::{command_mode, validation};
        let invalid = || ApiError::bad_request("cloud_task_self_started_invalid");
        if ![
            &turn.command_id,
            &turn.session_id,
            &turn.message_id,
            &turn.automation_id,
            &turn.fingerprint,
            &turn.storage_incarnation_id,
        ]
        .into_iter()
        .all(|value| validation::id(value))
            || turn.text.len() > MAX_TEXT_BYTES
        {
            return Err(invalid());
        }
        // Its conversation is one the computer made: known here from now on.
        // One conversation too many is this turn's refusal, not a fence.
        self.runtime_register_sessions(id, credential, &[(turn.session_id.clone(), None)], now)
            .await
            .map_err(|refused| match refused.code {
                "cloud_task_session_limit" => invalid(),
                _ => refused,
            })?;
        let mut tx = self.pool.begin().await?;
        let (row, generation, _) = locked_workspace(&mut tx, id).await?;
        super::super::mailbox::runtime_auth(&row, credential, now)?;
        if !command_mode(&row)
            || row["request_config"]["rustRuntimeStorage"]["storageIncarnationId"]
                != turn.storage_incarnation_id
            || !storage_enrolled(&row)
        {
            return Err(error("cloud_task_progress_runtime_fenced"));
        }
        let owner = required(&row, "account_id")?;
        let seal = |kind: &str, key: &str, value: String| {
            self.master
                .seal_api(&context(owner, id, &turn.session_id, kind, key), &value)
                .map_err(ApiError::unavailable_because(
                    "cloud_task_command_encryption_failed",
                ))
        };
        let input =
            serde_json::to_string(&Input::text(turn.text.clone())).map_err(|_| invalid())?;
        let presentation =
            json!({"messageId":turn.message_id,"text":turn.text,"attachments":[]}).to_string();
        let actor = format!("automation:{}", turn.automation_id);
        let recorded = transitions::self_started_tx(
            &mut *tx,
            &transitions::Row {
                workspace: id,
                session: &turn.session_id,
                queue_id: &turn.message_id,
                message_id: &turn.message_id,
                actor_id: &actor,
                actor: None,
                hold_for_turn_end: false,
                joins_turn: false,
                ciphertext: seal("queue", &turn.message_id, input)?,
                origin: Some(Origin::SelfStarted.as_str()),
                now,
            },
            &transitions::Sealed {
                workspace: id,
                command: &turn.command_id,
                session: &turn.session_id,
                message: Some(&turn.message_id),
                fingerprint: &turn.fingerprint,
                presentation: seal("presentation", &turn.command_id, presentation)?,
                now,
            },
            generation,
            &turn.storage_incarnation_id,
        )
        .await?;
        tx.commit().await?;
        if recorded {
            tracing::info!(workspace = %id, message = %turn.message_id, "Turn the computer started itself is recorded");
        }
        Ok(json!({"commandId":turn.command_id,"messageId":turn.message_id,"recorded":recorded}))
    }
}
