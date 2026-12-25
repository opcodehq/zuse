//! A message that failed or was interrupted runs again: by itself when its
//! computer was lost under it before the turn did anything ([`due`]), or when
//! a person asks.
use super::*;
use crate::runtime::assets::Holder;
use crate::runtime::capabilities::RuntimeCapabilities;
use zuse_protocol::failure_class::FailureClass;

/// Times an interrupted message runs again without anyone asking. After that
/// only a person retries it. A person's Retry is an attempt too.
const AUTOMATIC: i64 = 3;
/// How an attempt reads whose computer was lost under it. Every other end is
/// the agent's or a person's: repeating it by itself would repeat the failure,
/// or what a person stopped.
const LOST: [&str; 3] = [
    "runtime-process-lost",
    "runtime-execution-replaced",
    "runtime_lost",
];

/// The files a message was sent with have left object storage: nobody can run
/// it as it was written.
pub(in crate::runtime) const FILES_GONE: &str = "launch_asset_released";
/// Config key: the runtime generation whose start was told that it keeps the
/// messages it had ([`wire::REDELIVER_FIELD`]).
const KEEPS: &str = "messageRedeliveryGeneration";

/// Whether an attempt that ended with this code may have done part of its work.
fn cut_off(cause: Option<&str>) -> bool {
    use FailureClass::*;
    if cause == Some(transitions::UNSENT) {
        return false;
    }
    !matches!(
        FailureClass::from_error_code(cause),
        Some(
            NotStarted
                | ModelCapacity
                | CliModelUnsupported
                | AuthFailed
                | UnsupportedInput
                | Stopped
        ) | None
    )
}

/// The automatic-retry rule (I4): whether the server runs `message` again by
/// itself after this ended `attempt` of it (both as stored rows). Only when
/// all hold:
/// 1. the computer was lost under it ([`LOST`]): not the agent's failure, not
///    a person's Stop;
/// 2. it provably did nothing: it never reported running, and the runtime that
///    took it vouches that it had not acted (`acted` false). Released runtimes
///    up to 0.29.4 start their agent before the server hears of it, so of what
///    they took nobody knows, whatever software the computer comes back on. A
///    turn that ran is not proof either, whatever it last said of
///    `acted`: the report that says it acted can be lost with the computer,
///    and nothing makes the computer wait for the server's answer before its
///    agent's first tool call. Running again what acted could do it twice;
/// 3. it is not past its third automatic retry;
/// 4. the server accepted it. A turn its computer started itself
///    ([`Origin::SelfStarted`]) is that computer's to start again, and nobody
///    else's: sent from here it would run beside the one the computer starts.
///
/// One exception, to 1 and 2 only: a worker thread's report to its Intern
/// ([`Origin::Report`]) runs again when its computer was lost, also mid-turn,
/// and when it ended without starting, whatever the cause. Every other sender
/// is there to ask: a person sees Retry, an Intern hears how its own message
/// to a thread ended. Nobody is asked about a report, so without this the
/// Intern would never hear that its thread finished. What the cut-off turn
/// already did may be done twice; the next attempt is told that it was cut
/// off and has the conversation up to there. Not a rule for other messages.
///
/// Otherwise it stays interrupted and shows Retry. [`ended_tx`] applies
/// this in the transaction that ends the attempt, so an interrupted message
/// anyone reads is one that is not retried by itself.
///
/// [`ended_tx`]: RuntimeControl::ended_tx
pub(in crate::runtime) fn due(message: &Value, attempt: &Value) -> bool {
    unheard(message, attempt) && message["attempt"].as_i64().unwrap_or(1) <= AUTOMATIC
}
/// [`due`], without its limit.
fn unheard(message: &Value, attempt: &Value) -> bool {
    let ended = matches!(
        attempt["state"].as_str(),
        Some("failed" | "outcome-unknown")
    );
    let lost = attempt["error_code"]
        .as_str()
        .is_some_and(|code| LOST.contains(&code));
    let never_ran = attempt["started_at"].is_null();
    ended
        && !self_started(message)
        && if report(message) {
            lost || (never_ran && attempt["acted"] != true)
        } else {
            lost && never_ran && attempt["acted"] == false
        }
}
/// The stored message is a worker thread's report to its Intern.
fn report(message: &Value) -> bool {
    message["origin"] == Origin::Report.as_str()
}
/// The stored message is a turn its computer started itself.
pub(in crate::runtime) fn self_started(message: &Value) -> bool {
    message["origin"] == Origin::SelfStarted.as_str()
}

/// How a waiting message's next attempt is sent.
pub(in crate::runtime) struct SentAs {
    /// The message id its computer sees.
    pub message_id: String,
    pub cut_off: bool,
}

impl RuntimeControl {
    pub(in crate::runtime) fn retries_messages(&self, workspace: &Value) -> bool {
        RuntimeCapabilities::recorded(workspace).has(wire::MESSAGE_LIFECYCLE_CAPABILITY)
    }
    /// Its computer settles after a restart what it already had. Only when
    /// this start of it was told so ([`KEEPS`]): one that an older server
    /// started has given up what it had, and says nothing more about it.
    pub(in crate::runtime) fn keeps_unstarted(&self, workspace: &Value) -> bool {
        let config = &workspace["request_config"];
        self.retries_messages(workspace)
            && config[KEEPS].is_i64()
            && config[KEEPS] == config["runtimeGeneration"]
    }
    /// The computer that starts now is told that it keeps what it had.
    pub(in crate::runtime) async fn tell_it_keeps_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        id: &str,
        generation: i64,
    ) -> Result<(), ApiError> {
        sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,ARRAY[$2::text],to_jsonb($3::bigint)) WHERE workspace_id=$1 AND request_config->$2 IS DISTINCT FROM to_jsonb($3::bigint)")
            .bind(id).bind(KEEPS).bind(generation).execute(&mut **tx).await?;
        Ok(())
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
        // One a Stop took back no computer has seen: it keeps its id.
        let known = attempt <= 1
            || self.retries_messages(workspace)
            || message["retry_cause"] == transitions::UNSENT;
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

    /// These attempts ended, and this is what comes of it: the message runs
    /// again by itself ([`due`]), or the Intern whose thread it was hears how
    /// it ended. Every end passes here, whoever wrote it, in the transaction
    /// that did (`messages/writers_lint.rs`). A message in a queue a person
    /// paused is left alone, but a report waits there until the queue goes on.
    pub(in crate::runtime) async fn ended_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        workspace: &Value,
        commands: &[String],
        now: i64,
    ) -> Result<(), ApiError> {
        if commands.is_empty() {
            return Ok(());
        }
        let id = required(workspace, "workspace_id")?;
        // In the order they were sent: each takes its place behind the ones
        // sent before it that wait to run again (`transitions::retry_tx`).
        let ended: Vec<(Value, Value)> = sqlx::query_as("SELECT to_jsonb(q),to_jsonb(e) FROM zuse_rust_task_command_queue q JOIN zuse_rust_task_command_execution e ON e.workspace_id=q.workspace_id AND e.command_id=q.claimed_command_id JOIN zuse_rust_task_command_sessions s ON s.workspace_id=q.workspace_id AND s.session_id=q.session_id WHERE q.workspace_id=$1 AND q.claimed_command_id=ANY($2) AND q.state='claimed' AND s.state='active' AND (NOT s.queue_paused OR q.origin=$3) ORDER BY q.created_at,q.position,q.queue_id FOR UPDATE OF q")
            .bind(id).bind(commands).bind(Origin::Report.as_str()).fetch_all(&mut **tx).await?;
        for (message, attempt) in &ended {
            let session = required(message, "session_id")?;
            let again = due(message, attempt)
                && self
                    .again_tx(tx, workspace, session, message, now)
                    .await?
                    .is_ok();
            if again {
                tracing::info!(workspace = %id, attempt = message["attempt"].as_i64().unwrap_or(1) + 1, "Interrupted message runs again");
                self.enqueue_task_drain_tx(tx, workspace, session, now)
                    .await?;
                self.message_changed_tx(tx, workspace, session, now).await?;
                // What was sent after it and has not left the server waits
                // behind it (I5): it is not handed out first. A moving
                // conversation took along what waited.
                let moves = crate::runtime::handoff::fence_tx(tx, id, session, now).await?;
                if moves.is_none() {
                    transitions::taken_back_tx(tx, id, session, now).await?;
                }
            } else if report(message) && unheard(message, attempt) {
                let reference = reference(required(message, "message_id")?);
                tracing::error!(workspace = %id, %reference, "An Intern was not told how its thread ended: the report failed too often");
            }
        }
        self.queue_intern_reports_tx(tx, id, commands, now).await
    }

    /// The message waits once more as its next attempt, holding its files. The
    /// inner error says why it can't: it has not failed, it is a goal (a
    /// queued message can't be one), or its files are gone.
    async fn again_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        workspace: &Value,
        session: &str,
        message: &Value,
        now: i64,
    ) -> Result<Result<(), ApiError>, ApiError> {
        let id = required(workspace, "workspace_id")?;
        let refused = || Ok(Err(error("cloud_task_message_not_retryable")));
        if self_started(message) {
            return refused();
        }
        let Ok(input) = self.open_queue_input(workspace, session, message) else {
            return refused();
        };
        if input.as_goal {
            return refused();
        }
        if !self.assets_kept_tx(tx, id, &input.attachments).await? {
            return Ok(Err(error(FILES_GONE)));
        }
        let message_id = required(message, "message_id")?;
        if !transitions::retry_tx(&mut **tx, id, session, message_id, now).await? {
            return refused();
        }
        let holder = Holder::Queue {
            session,
            queue: required(message, "queue_id")?,
        };
        self.hold_assets_tx(tx, id, holder, &input.attachments, now)
            .await?;
        Ok(Ok(()))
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
        request: &wire::Request,
        now: i64,
    ) -> Result<Accepted, ApiError> {
        let wire::Action::Retry { message_id } = &request.action else {
            return Err(error("cloud_task_message_not_retryable"));
        };
        let (id, session) = (required(workspace, "workspace_id")?, &request.session_id);
        let message: Option<Value> = sqlx::query_scalar("SELECT to_jsonb(q) FROM zuse_rust_task_command_queue q WHERE workspace_id=$1 AND session_id=$2 AND message_id=$3 AND state<>'deleted' FOR UPDATE")
            .bind(id).bind(session).bind(message_id).fetch_optional(&mut **tx).await?;
        let message = message.ok_or_else(|| ApiError::not_found("cloud_task_queue_not_found"))?;
        if message["state"] != "queued" {
            self.again_tx(tx, workspace, session, &message, now)
                .await??;
        }
        // A person asks: it may wake its computer as a new message may.
        transitions::wake_anew_tx(&mut **tx, id, session, message_id).await?;
        let mut acceptance = json!({"id":message["queue_id"],"messageId":message_id,"state":"queued","queuedItemId":message["queue_id"]});
        let mut held = self.not_now_tx(tx, workspace, session).await?;
        let wake = self.evaluate_tx(tx, workspace, now).await?;
        if let Some(reply) = wake.reply() {
            acceptance["wake"] = reply;
        }
        if let Some(code) = wake.held() {
            held = Some(code);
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
            Some(transitions::STOPPED),
            Some(transitions::UNSENT),
            None,
        ] {
            assert!(!cut_off(cause), "{cause:?}");
        }
        assert!(LOST.iter().all(|code| {
            FailureClass::from_error_code(Some(code)) == Some(FailureClass::RuntimeLost)
        }));
    }

    /// I4, every combination: by itself only after a lost attempt that did
    /// nothing, at most three times. A report also after a lost attempt that
    /// worked, and after any that never started.
    #[test]
    fn a_message_runs_again_by_itself_only_when_its_lost_attempt_did_nothing() {
        let states = ["failed", "outcome-unknown", "cancelled", "completed"];
        let codes = [
            Some("runtime-process-lost"),
            Some("runtime-execution-replaced"),
            Some("runtime_lost"),
            Some("stalled"),
            Some("unknown"),
            None,
        ];
        let mut seen = 0;
        for state in states {
            for code in codes {
                for acted in [Some(true), Some(false), None] {
                    for started in [None, Some(7)] {
                        for attempt in 1..=5 {
                            seen += 1;
                            let lost = matches!(state, "failed" | "outcome-unknown")
                                && code.is_some_and(|code| LOST.contains(&code));
                            let never_ran = started.is_none();
                            let attempted = json!({"state":state,"error_code":code,"acted":acted,"started_at":started});
                            assert!(
                                !due(
                                    &json!({"attempt":attempt,"origin":"self-started"}),
                                    &attempted
                                ),
                                "a turn its computer started itself is never run again from here"
                            );
                            assert_eq!(
                                due(
                                    &json!({"attempt":attempt,"origin":"automation"}),
                                    &attempted
                                ),
                                lost && never_ran && acted == Some(false) && attempt < 4,
                                "{state} {code:?} acted={acted:?} started={started:?} attempt {attempt}"
                            );
                            // The one exception: nobody can be asked to send
                            // a worker's report again.
                            let ended = matches!(state, "failed" | "outcome-unknown");
                            assert_eq!(
                                due(&json!({"attempt":attempt,"origin":"report"}), &attempted),
                                ended
                                    && (lost || (never_ran && acted != Some(true)))
                                    && attempt < 4,
                                "report: {state} {code:?} acted={acted:?} started={started:?} attempt {attempt}"
                            );
                        }
                    }
                }
            }
        }
        assert_eq!(seen, 4 * 6 * 3 * 2 * 5);
    }
}
