//! The message routes: a submit and an act, each answered with the message's
//! receipt. Both build the request the rest of the server already takes and
//! enter where every message enters: `task_command_submit_tx`, then
//! [`RuntimeControl::accept_tx`] or the queue.
use super::*;
use crate::access::Access;
use zuse_protocol::messages::{Act, Content, Intent, MessageState, Receipt, Submit, Verb};

/// The command a message is sent as. A repeat names the same one.
fn submit_command(message: &str) -> String {
    let id = format!("send:{message}");
    if id.len() <= 512 {
        id
    } else {
        format!("send:{}", hash(message))
    }
}

/// The command one act is. An act names none: the same person asking the same
/// of the same attempt of a message, seen at the same revision, is the same
/// command, so a repeat is not a second one.
fn act_command(sender: &Access, session: &str, message: &str, attempt: i64, act: &Act) -> String {
    let asked = serde_json::to_string(act).unwrap_or_default();
    let actor = &sender.actor.account_id;
    format!(
        "act:{}",
        hash(&format!(
            "{actor}\n{session}\n{message}\n{attempt}\n{asked}"
        ))
    )
}

/// The request a [`Submit`] is. One to run now, with the settings it was sent
/// with and nothing but text and files, is sealed for its computer at once;
/// any other waits its turn in the conversation and runs on the settings it
/// names or the conversation's own.
fn request_of(session: &str, submit: Submit) -> Result<wire::Request, ApiError> {
    let Submit {
        message_id,
        content,
        settings,
        intent,
    } = submit;
    if content.as_goal {
        return Err(error(refusal::GOAL));
    }
    let plain = content.file_refs.is_empty()
        && content.skill_refs.is_empty()
        && content.annotations.is_empty();
    let action = match settings {
        Some(settings) if plain && intent == Intent::Run => wire::Action::Submit {
            payload: serde_json::from_value(json!({"kind":"run","messageId":message_id,"request":{
                "prompt":content.text,"harness":settings.harness,"model":settings.model,
                "reasoning":settings.reasoning,"modelOptions":settings.model_options,"cwd":".",
                "sandbox":settings.sandbox,
                "autoApprove":settings.sandbox == zuse_protocol::SandboxLevel::DangerFullAccess,
                "plan":settings.plan.unwrap_or(false),"resume":null,"worktree":null,"mcp":null,
                "attachments":content.computer_files,
            }}))
            .map_err(|_| ApiError::bad_request(refusal::MALFORMED))?,
            message_id,
            attachments: content.attachments,
            based_on: None,
        },
        settings => wire::Action::Queue {
            queue_id: message_id.clone(),
            message_id,
            input: content.into_input(settings),
            hold_for_turn_end: intent == Intent::Queue,
            join_turn: intent == Intent::JoinTurn,
        },
    };
    let message = named(&action).unwrap_or_default();
    Ok(wire::Request {
        command_id: submit_command(message),
        session_id: session.to_owned(),
        action,
        // A person sent it: their computer comes back for it.
        wake: wire::WakePolicy::ExplicitResume,
    })
}

impl RuntimeControl {
    /// `POST …/messages`: accept a message, or answer what became of it when
    /// its id was sent before.
    pub async fn message_submit(
        &self,
        id: &str,
        access: &Access,
        session: &str,
        submit: Submit,
        now: i64,
    ) -> Result<Receipt, ApiError> {
        let message = submit.message_id.clone();
        let taken = async {
            let request = request_of(session, submit)?;
            let acceptance = self
                .task_command_submit_with(id, access, request, Origin::App, now)
                .await?;
            serde_json::from_value(acceptance["message"].clone())
                .map_err(|_| ApiError::unavailable("cloud_task_message_receipt_unavailable"))
        }
        .await;
        if let Err(refused) = &taken {
            self.refused(id, session, &message, refused, now).await;
        }
        taken
    }

    /// `POST …/messages/{id}/act`: one act on one message, answered with the
    /// message's receipt as it is after it.
    pub async fn message_act(
        &self,
        id: &str,
        access: &Access,
        session: &str,
        message: &str,
        act: &Act,
        now: i64,
    ) -> Result<Receipt, ApiError> {
        use super::super::task_commands::validation;
        if !self.task_command_delivery_available().await? {
            return Err(ApiError::unavailable("cloud_task_command_schema_not_ready"));
        }
        if !validation::id(session) || !validation::id(message) {
            return Err(ApiError::bad_request("cloud_task_command_identity_invalid"));
        }
        // Letting go of a message needs no plan; anything that runs one does.
        if !matches!(act.verb, Verb::Cancel | Verb::Dismiss) {
            self.require_workspace_plan(&access.owner_id, now).await?;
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
        let sender = fresh.as_ref().map_or(access, |(access, _)| access);
        self.authorize_task_command_row(&row, sender, true)?;
        let receipt = self
            .act_tx(&mut tx, &row, sender, session, message, act, now)
            .await?;
        tx.commit().await?;
        self.wrote("act")?;
        self.notify_task_drain();
        tracing::info!(workspace = %id, session, message_id = message, "ref" = %reference(message), state = ?receipt.state, "Message act answered");
        Ok(receipt)
    }

    /// Under the workspace lock. An act that already applied, or that no
    /// longer applies because the message moved on, changes nothing and
    /// answers the receipt.
    #[allow(clippy::too_many_arguments)]
    async fn act_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        sender: &Access,
        session: &str,
        message: &str,
        act: &Act,
        now: i64,
    ) -> Result<Receipt, ApiError> {
        let id = required(row, "workspace_id")?;
        // By its message id, or for one an older app queued, its queue id.
        let stored: Option<Value> = sqlx::query_scalar("SELECT to_jsonb(q) FROM zuse_rust_task_command_queue q WHERE workspace_id=$1 AND session_id=$2 AND (message_id=$3 OR queue_id=$3) ORDER BY (message_id=$3) DESC LIMIT 1 FOR UPDATE")
            .bind(id).bind(session).bind(message).fetch_optional(&mut **tx).await?;
        let Some(stored) = stored else {
            if act.verb != Verb::Cancel {
                return Err(ApiError::not_found("cloud_task_queue_not_found"));
            }
            let known: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_sessions WHERE workspace_id=$1 AND session_id=$2 AND state='active')")
                .bind(id).bind(session).fetch_one(&mut **tx).await?;
            // A new Intern's conversation is known from its launch.
            if !known && !self.expect_coordinator_tx(tx, row, session, now).await? {
                return Err(error("cloud_task_session_not_registered"));
            }
            // Cancelled before it arrived: the id is kept, so it never runs.
            let actor = &sender.actor.account_id;
            transitions::tombstone_tx(&mut **tx, id, session, message, actor, now).await?;
            return self.receipt_tx(tx, id, session, message).await;
        };
        let message = required(&stored, "message_id")?;
        let before = self.receipt_tx(tx, id, session, message).await?;
        let attempt = stored["attempt"].as_i64().unwrap_or(1);
        let command = act_command(sender, session, message, attempt, act);
        let done: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_actions WHERE workspace_id=$1 AND command_id=$2)")
            .bind(id).bind(&command).fetch_one(&mut **tx).await?;
        if done {
            return Ok(before);
        }
        let waiting = stored["state"] == "queued";
        let ended = matches!(
            before.state,
            MessageState::Failed | MessageState::Interrupted
        );
        let queue_id = required(&stored, "queue_id")?.to_owned();
        // The queue's own count of edits, which its verbs name.
        let revision = stored["revision"].as_i64().unwrap_or(1);
        // What the person saw: the record's revision.
        let seen = act.revision == stored["record_revision"].as_i64();
        let changed = || error("cloud_task_queue_changed");
        let action = match &act.verb {
            Verb::Cancel if waiting => Some(wire::Action::Delete {
                queue_id: queue_id.clone(),
                revision,
                lease_id: None,
            }),
            Verb::Cancel => {
                // Sealed, and no computer has taken it: it never starts. One
                // a computer has is the computer's; its record stands.
                if let Some(sealed) = stored["claimed_command_id"].as_str() {
                    let stopped = transitions::Unsent::Stopped { command: sealed };
                    let ended = transitions::cancel_tx(tx, id, stopped, now).await?;
                    if !ended.is_empty() {
                        self.settle_command_assets_tx(tx, id, sealed, now).await?;
                    }
                    self.ended_tx(tx, row, &ended, now).await?;
                }
                None
            }
            Verb::Retry if ended => Some(wire::Action::Retry {
                message_id: message.to_owned(),
            }),
            Verb::Dismiss if ended => Some(wire::Action::Dismiss {
                message_id: message.to_owned(),
            }),
            Verb::Edit { content } if waiting => {
                // It already says this: the edit took effect before.
                if Content::of(&self.open_queue_input(row, session, &stored)?) == **content {
                    return Ok(before);
                }
                if !seen {
                    return Err(changed());
                }
                Some(wire::Action::Edit {
                    queue_id: queue_id.clone(),
                    revision,
                    // It keeps the settings it was sent with.
                    input: (**content).clone().into_input(None),
                    lease_id: None,
                })
            }
            Verb::Move { .. } if waiting && !seen => return Err(changed()),
            Verb::Move { to_index } if waiting => Some(wire::Action::Move {
                queue_id: queue_id.clone(),
                revision,
                to_index: *to_index,
            }),
            // Neither ever stops the running turn.
            Verb::SendNow | Verb::JoinTurn if waiting => Some(wire::Action::SteerNow {
                explicit: true,
                queue_id: queue_id.clone(),
                revision,
                based_on: None,
            }),
            _ => None,
        };
        if let Some(action) = action {
            let request = wire::Request {
                command_id: command,
                session_id: session.to_owned(),
                action,
                wake: wire::WakePolicy::PreserveSleep,
            };
            if stored["edit_lease_hash"].is_string() {
                // A released app is editing it. The act wins: that app's
                // finish is refused by the lease it no longer has.
                sqlx::query("UPDATE zuse_rust_task_command_queue SET edit_lease_hash=NULL,edit_actor_id=NULL,edit_device_id=NULL,edit_instance_id=NULL,edit_expires_at=NULL WHERE workspace_id=$1 AND session_id=$2 AND message_id=$3")
                    .bind(id).bind(session).bind(message).execute(&mut **tx).await?;
            }
            self.task_command_submit_tx(tx, row, sender, &request, Origin::App, Named::Judged, now)
                .await?;
        }
        self.receipt_tx(tx, id, session, message).await
    }

    /// A Stop pressed for a message that still waits: it is cancelled, as its
    /// own act would. False for any other message.
    pub(in crate::runtime) async fn cancel_waiting_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        sender: &Access,
        session: &str,
        message: &str,
        now: i64,
    ) -> Result<bool, ApiError> {
        let waits: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND session_id=$2 AND message_id=$3 AND state='queued')")
            .bind(required(row, "workspace_id")?).bind(session).bind(message).fetch_one(&mut **tx).await?;
        if waits {
            let cancel = Act {
                verb: Verb::Cancel,
                revision: None,
            };
            // Boxed: an act submits a request of its own.
            Box::pin(self.act_tx(tx, row, sender, session, message, &cancel, now)).await?;
        }
        Ok(waits)
    }

    async fn receipt_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        id: &str,
        session: &str,
        message: &str,
    ) -> Result<Receipt, ApiError> {
        self.message_receipt_tx(tx, id, session, message)
            .await?
            .ok_or_else(|| ApiError::unavailable("cloud_task_message_receipt_unavailable"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn submit(body: Value) -> wire::Request {
        request_of("session-1", serde_json::from_value(body).unwrap()).unwrap()
    }

    /// A repeat is the same command, and each intent is the request apps
    /// sent before these routes.
    #[test]
    fn a_submit_is_the_request_the_server_already_takes() {
        let settings = json!({"harness":"codex","model":"gpt-6.3-astra","reasoning":"high","modelOptions":{},"sandbox":"danger-full-access","plan":true});
        let body = |intent: &str| json!({"messageId":"m1","content":{"text":"Fix it","computerFiles":["/home/zuse/uploads/a.log"]},"settings":settings,"intent":intent});
        let run = submit(body("run"));
        assert_eq!(run.command_id, "send:m1");
        assert_eq!(run.command_id, submit(body("run")).command_id);
        let input = legacy::input_of(&run.action).unwrap();
        assert_eq!(json!(input.run_selection), settings);
        assert_eq!(input.computer_files, ["/home/zuse/uploads/a.log"]);
        let sent = json!(run.action);
        assert_eq!(sent["type"], "submit");
        assert_eq!(sent["payload"]["request"]["autoApprove"], true);
        for (intent, hold, join) in [("queue", true, false), ("join-turn", false, true)] {
            let sent = json!(submit(body(intent)).action);
            assert_eq!(
                (&sent["type"], &sent["queueId"], &sent["messageId"]),
                (&json!("queue"), &json!("m1"), &json!("m1"))
            );
            assert_eq!(sent["holdForTurnEnd"], hold);
            assert_eq!(sent["joinTurn"].as_bool().unwrap_or(false), join);
            assert_eq!(sent["input"]["runSelection"], settings);
        }
        // On the conversation's own settings, or with more than text and
        // files: it waits its turn, which the drain gives it at once.
        for body in [
            json!({"messageId":"m1","content":{"text":"Fix it"}}),
            json!({"messageId":"m1","content":{"text":"Fix it","fileRefs":["src/a.rs"]},"settings":settings}),
        ] {
            let sent = json!(submit(body).action);
            assert_eq!(sent["type"], "queue");
            assert_eq!(sent["holdForTurnEnd"], false);
        }
        let goal =
            serde_json::from_value(json!({"messageId":"m1","content":{"text":"x","asGoal":true}}));
        assert_eq!(
            request_of("session-1", goal.unwrap()).err().unwrap().code,
            refusal::GOAL
        );
        assert_eq!(submit_command(&"m".repeat(512)).len(), 5 + 64);
    }
}
