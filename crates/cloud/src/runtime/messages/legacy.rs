//! The only adapter for apps from before the message routes: released desktop
//! 0.29.4 and web tabs that are still open. They send
//! `POST …/task-commands` and read `commandAdmissions` and the queue list.
//! Deleted with them (SIMPLE-PLAN.md, cutover day 7).
//!
//! | Old request                           | Is                                     |
//! |---------------------------------------|----------------------------------------|
//! | `Queue{queueId,messageId,input,…}`    | a submit, `queue` or `run`; `queueId` stays the row's alias |
//! | `Submit{Run}` / `Submit{Steer}`       | a submit, `run` / `join-turn` ([`input_of`]) |
//! | `Delete` `Edit` `Move` `SendNow` `SteerNow` | the acts `cancel` `edit` `move` `send-now` `join-turn`, by queue id and the row's own edit revision. Here `SendNow` still stops the running turn, and `SteerNow` is refused for a message with files |
//! | `ReviewUnknown`                       | accepted; closes the notice ([`RuntimeControl::review_unknown_tx`]) |
//! | its own Retry (a new message id)      | a new message                          |
//!
//! All of them enter the same code as the routes: `task_command_submit_tx`,
//! then `accept_tx` or the queue. Replies keep the acceptance JSON those apps
//! read ([`repeat`] for a message sent again); pinned by
//! `crates/protocol/fixtures/messages/legacy-0.29.4.json`.
//!
//! One rule here is about computers instead: [`another_joined`].
use super::*;
use crate::db::message_rows::{List, columns};
use std::borrow::Cow;
use zuse_protocol::cloud_task_commands::Input;
use zuse_protocol::failure_class::FailureClass;
use zuse_protocol::session_commands::SessionCommandPayload as Payload;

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
/// message meant for the running turn joins it once it can, or is the next
/// turn.
pub(super) fn waiting_form(request: &wire::Request) -> Result<Cow<'_, wire::Request>, ApiError> {
    let wire::Action::Submit {
        message_id,
        payload,
        ..
    } = &request.action
    else {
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
            join_turn: matches!(payload, Payload::Steer { .. }),
        },
        wake: Default::default(),
    }))
}

/// The acceptance of a message this conversation already has, as those apps
/// read one: where it is now.
pub(super) fn repeat(stored: &Value) -> Value {
    let mut acceptance = json!({
        "id":stored["queue_id"],"messageId":stored["message_id"],"revision":stored["revision"],
    });
    if let Some(command) = stored["claimed_command_id"].as_str() {
        acceptance["state"] = json!("accepted");
        acceptance["executionCommandId"] = json!(command);
    } else if stored["state"] == "deleted" {
        acceptance["state"] = json!("deleted");
        acceptance["removed"] = json!(true);
    } else {
        acceptance["state"] = json!("queued");
        acceptance["queuedItemId"] = stored["queue_id"].clone();
        if let Some(code) = stored["held_reason"].as_str() {
            acceptance["waitingFor"] = json!(held::queue_error(code));
        }
    }
    acceptance
}

impl RuntimeControl {
    /// The request released apps send (`POST …/task-commands`). They queue a
    /// message and then steer it by themselves, with whatever their composer
    /// shows, so the settings it names are taken as sent: judged when the
    /// message is sent, never when it is queued.
    pub async fn released_app_submit(
        &self,
        id: &str,
        access: &crate::access::Access,
        request: wire::Request,
        now: i64,
    ) -> Result<Value, ApiError> {
        self.task_command_submit_named(id, access, request, Origin::App, Named::AsSent, now)
            .await
    }

    /// Those apps are refused the steer of a waiting message with files,
    /// whether or not a turn runs: they then offer to send it now.
    pub(super) async fn steer_with_files_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        request: &wire::Request,
    ) -> Result<(), ApiError> {
        let wire::Action::SteerNow {
            queue_id, revision, ..
        } = &request.action
        else {
            return Ok(());
        };
        let waiting: Option<Value> = sqlx::query_scalar("SELECT to_jsonb(q) FROM zuse_rust_task_command_queue q WHERE workspace_id=$1 AND session_id=$2 AND queue_id=$3 AND state='queued' AND revision=$4")
            .bind(required(row, "workspace_id")?).bind(&request.session_id).bind(queue_id).bind(revision).fetch_optional(&mut **tx).await?;
        if let Some(waiting) = waiting {
            let input = self.open_queue_input(row, &request.session_id, &waiting)?;
            if !input.attachments.is_empty() || !input.computer_files.is_empty() {
                return Err(error(super::super::task_commands::STEER_WITH_FILES));
            }
        }
        Ok(())
    }

    /// Those apps review a lost message before they send past it: the notice
    /// closes, as a dismissal does.
    pub(in crate::runtime) async fn review_unknown_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        id: &str,
        session: &str,
        command: &str,
        now: i64,
    ) -> Result<Value, ApiError> {
        if !transitions::dismiss_tx(&mut **tx, id, session, command, now).await? {
            return Err(error("cloud_task_unknown_outcome_not_found"));
        }
        // Its files stay for the message those apps send next with them,
        // until they expire (`assets/release.rs`).
        self.settle_command_assets_tx(tx, id, command, now).await?;
        Ok(json!({"reviewed":true,"interruptedCommandId":command}))
    }

    /// The text of a message that has only its attempt: one a server from
    /// before message records sent at once.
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

    /// `commandAdmissions` of the history read: the newest attempts and every
    /// lost one that still shows its notice. An attempt whose message runs
    /// again has let go of the message, so it is not here: those apps show no
    /// Retry beside a message the server retries.
    pub(in crate::runtime) async fn task_command_admissions_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        session: &str,
    ) -> Result<Vec<Value>, ApiError> {
        if !super::super::task_commands::command_mode(row) {
            return Ok(vec![]);
        }
        let id = required(row, "workspace_id")?;
        let owner = required(row, "account_id")?;
        let mut list = List::of(id, session);
        let rows: Vec<(Option<String>, Option<String>)> = sqlx::query_as(concat!("WITH shown AS ((SELECT command_id FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND session_id=$2 AND message_id IS NOT NULL ORDER BY created_at DESC,command_id DESC LIMIT 64) UNION (SELECT command_id FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND session_id=$2 AND state='outcome-unknown' AND (notice_open OR NOT unknown_reviewed) ORDER BY created_at,command_id LIMIT 128)) SELECT ", columns!("e", "$3"), " FROM zuse_rust_task_command_execution e WHERE e.workspace_id=$1 AND e.command_id IN (SELECT command_id FROM shown) ORDER BY e.created_at,e.command_id"))
            .bind(id).bind(session).bind(list.versions()).fetch_all(&mut **tx).await?;
        let mut result = Vec::with_capacity(rows.len());
        for (version, item) in rows {
            let Some(item) = list.row(version, item)? else {
                continue;
            };
            let cid = required(&item, "command_id")?;
            let text = self
                .master
                .open_api(
                    &context(owner, id, session, "presentation", cid),
                    required(&item, "presentation_ciphertext")?,
                )
                .map_err(ApiError::unavailable_because(
                    "cloud_task_admission_unavailable",
                ))?;
            let mut value: Value = serde_json::from_slice(&text).map_err(
                ApiError::unavailable_because("cloud_task_admission_unavailable"),
            )?;
            value["commandId"] = json!(cid);
            value["messageId"] = item["message_id"].clone();
            value["createdAt"] = item["created_at"].clone();
            value["executionState"] = item["state"].clone();
            value["sessionId"] = json!(session);
            // Released apps offer Retry for an interrupted message only while
            // it reads as not reviewed.
            value["unknownReviewed"] =
                json!(item["unknown_reviewed"] == true && item["notice_open"] != true);
            value["errorCode"] = item["error_code"].clone();
            // Why a failed or unknown turn ended, from the fixed vocabulary
            // only: apps explain it without the provider's text, which never
            // leaves the computer.
            if matches!(item["state"].as_str(), Some("failed" | "outcome-unknown")) {
                value["failureClass"] =
                    json!(FailureClass::from_error_code(item["error_code"].as_str()));
            }
            result.push(value);
        }
        list.keep();
        // Those apps read an attempt its computer has not taken yet, behind
        // an interrupted message that shows its notice, as held until a
        // person reviews that message. Nothing is held for that: it reads as
        // starting.
        let notice = result
            .iter()
            .filter(|row| row["executionState"] == "outcome-unknown")
            .filter(|row| row["unknownReviewed"] == false)
            .filter_map(|row| row["createdAt"].as_i64())
            .min();
        if let Some(notice) = notice {
            for row in &mut result {
                if row["executionState"] == "queued" && row["createdAt"].as_i64() >= Some(notice) {
                    row["executionState"] = json!("starting");
                }
            }
        }
        Ok(result)
    }
}

/// Told in a chat app when a computer on a runtime up to 0.29.4 reported the request
/// interrupted although only another message joined it.
pub(crate) const JOINED: &str = "Another message joined this request while the agent was working on it. Open the chat in Zuse to see the answer.";

/// A message another one joined ([`another_joined`]).
pub(crate) struct Joined {
    /// The one that joined, whose turn it is now.
    pub command: String,
    /// False: its computer has it and has not said yet that its turn is that
    /// one's. It says so in the next report after the end, so it still may.
    pub started: bool,
}

/// The message that joined the turn of `command`, which went on when
/// `command` ended. Runtimes up to 0.29.4 report the message that was joined
/// interrupted; that is no restart and no stop, and must not read as one.
/// `None` once every message that might still join has ended unstarted.
pub(crate) async fn another_joined(
    pool: &sqlx::PgPool,
    workspace: &str,
    command: &str,
) -> Result<Option<Joined>, ApiError> {
    let joined: Option<(String, bool)> = sqlx::query_as("SELECT j.command_id,j.started_at IS NOT NULL FROM zuse_rust_task_command_execution e JOIN zuse_rust_task_command_execution j ON j.workspace_id=e.workspace_id AND j.session_id=e.session_id JOIN zuse_rust_mailbox_commands c ON c.workspace_id=j.workspace_id AND c.command_id=j.command_id WHERE e.workspace_id=$1 AND e.command_id=$2 AND j.command_id<>e.command_id AND e.state='cancelled' AND c.envelope->>'kind'='zuse.session.steer' AND c.accepted_at<=e.finished_at AND (j.started_at>=e.finished_at OR (j.started_at IS NULL AND j.finished_at IS NULL AND j.runtime_generation IS NOT NULL)) ORDER BY j.started_at NULLS LAST,c.accepted_at LIMIT 1")
        .bind(workspace).bind(command).fetch_optional(pool).await?;
    Ok(joined.map(|(command, started)| Joined { command, started }))
}
