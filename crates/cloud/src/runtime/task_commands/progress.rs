//! Delivery ACKs do not advance this state. Only a generation/disk/fingerprint-
//! bound runtime execution report may do so, and terminal facts are immutable,
//! but for a message this server took for dropped by a Stop (`stopped.rs`).
use super::*;
fn transition(before: &str, after: wire::ExecutionState) -> bool {
    use wire::ExecutionState::*;
    match before {
        "queued" => matches!(after, Starting | Cancelled | Failed | OutcomeUnknown),
        "starting" => matches!(
            after,
            Starting | Running | WaitingInput | Completed | Cancelled | Failed | OutcomeUnknown
        ),
        "running" => matches!(
            after,
            Running | WaitingInput | Completed | Cancelled | Failed | OutcomeUnknown
        ),
        "waiting-input" => matches!(
            after,
            Running | WaitingInput | Completed | Cancelled | Failed | OutcomeUnknown
        ),
        _ => false,
    }
}
/// The report only repeats that a turn waits for the user's answer.
fn still_waiting(before: Option<&str>, after: wire::ExecutionState) -> bool {
    before == Some("waiting-input") && after == wire::ExecutionState::WaitingInput
}
/// How a reported end is recorded. A computer's first message (its
/// `launch:` command) that ended with an unknown outcome before any turn
/// started is a failed first message: nothing holds the conversation for
/// review, and the app offers Retry with the class's wording. Runtimes
/// before the engine's not-started rule report every start failure that way
/// (a turn whose model could not be resolved on a computer seconds old,
/// 2026-12-17). Every other report is recorded as given.
pub(in crate::runtime) fn settled_end(
    command: &str,
    workspace: &str,
    turn_started: bool,
    state: wire::ExecutionState,
    code: Option<&str>,
) -> (wire::ExecutionState, Option<String>) {
    use zuse_protocol::failure_class::FailureClass;
    if state != wire::ExecutionState::OutcomeUnknown
        || turn_started
        || command != super::super::launch_command_id(workspace)
    {
        return (state, code.map(str::to_owned));
    }
    let class = match FailureClass::from_error_code(code) {
        Some(FailureClass::Unknown) | None => FailureClass::NotStarted,
        Some(class) => class,
    };
    (
        wire::ExecutionState::Failed,
        Some(class.as_str().to_owned()),
    )
}
impl RuntimeControl {
    pub async fn task_command_progress(
        &self,
        id: &str,
        credential: &str,
        report: &wire::Progress,
        now: i64,
    ) -> Result<Value, ApiError> {
        if !validation::id(&report.command_id)
            || report.revision < 1
            || !validation::id(&report.storage_incarnation_id)
            || report.turn_id.as_ref().is_some_and(|v| !validation::id(v))
            || report.error_code.as_ref().is_some_and(|v| {
                v.len() > 128
                    || !v
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            })
        {
            return Err(ApiError::bad_request("cloud_task_progress_invalid"));
        }
        let early: Value = sqlx::query_scalar(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("cloud_workspace_not_found"))?;
        super::super::mailbox::runtime_auth(&early, credential, now)?;
        self.scope_access(id, None, true).await?;
        let mut tx = self.pool.begin().await?;
        let (row, generation, _) = locked_workspace(&mut tx, id).await?;
        super::super::mailbox::runtime_auth(&row, credential, now)?;
        if !command_mode(&row)
            || !native_commands_supported(&row)
            || row["request_config"]["rustRuntimeStorage"]["storageIncarnationId"]
                != report.storage_incarnation_id
            || !storage_enrolled(&row)
        {
            return Err(error("cloud_task_progress_runtime_fenced"));
        }
        if self.keeps_unstarted(&row) {
            // A restarted computer may report before it asks for more work:
            // what it kept and what ended with its last start is settled
            // here as it is at its lease.
            self.task_fence_previous_executions_tx(
                &mut tx,
                &row,
                generation,
                &report.storage_incarnation_id,
                now,
            )
            .await?;
        }
        let existing:Value=sqlx::query_scalar("SELECT to_jsonb(e) FROM zuse_rust_task_command_execution e WHERE workspace_id=$1 AND command_id=$2 FOR UPDATE").bind(id).bind(&report.command_id).fetch_optional(&mut *tx).await?.ok_or_else(||ApiError::not_found("cloud_task_command_not_found"))?;
        let ended = matches!(
            existing["state"].as_str(),
            Some("completed" | "cancelled" | "failed" | "outcome-unknown")
        );
        if ended
            && existing["fingerprint"] == report.fingerprint
            && existing["runtime_generation"]
                .as_i64()
                .is_some_and(|leased| leased < generation)
            && self.keeps_unstarted(&row)
        {
            // It ended here while its computer was away: that stands, and the
            // computer must not run it.
            tx.commit().await?;
            return Ok(
                json!({"commandId":report.command_id,"revision":existing["runtime_revision"].as_i64().unwrap_or(0),"state":existing["state"],"terminal":true,"superseded":true}),
            );
        }
        if existing["fingerprint"] != report.fingerprint
            || existing["runtime_generation"] != generation
            || existing["storage_incarnation_id"] != report.storage_incarnation_id
        {
            return Err(error("cloud_task_progress_runtime_fenced"));
        }
        let owner = required(&row, "account_id")?;
        let body = serde_json::to_string(report)
            .map_err(|_| ApiError::bad_request("cloud_task_progress_invalid"))?;
        let digest = self.master.digest_api(
            &format!(
                "task-progress:{owner}:{id}:{}:{generation}",
                report.command_id
            ),
            &body,
        );
        let revision = existing["runtime_revision"].as_i64().unwrap_or(0);
        if report.revision < revision
            && matches!(
                existing["state"].as_str(),
                Some("completed" | "cancelled" | "failed" | "outcome-unknown")
            )
        {
            tx.commit().await?;
            return Ok(
                json!({"commandId":report.command_id,"revision":revision,"state":existing["state"],"terminal":true,"superseded":true}),
            );
        }
        if report.revision <= revision {
            // The digest of a report from before the computer restarted named
            // its old generation; the same revision is the same report.
            if report.revision != revision
                || !(existing["runtime_report_digest"] == digest
                    || existing["runtime_report_digest"].is_null())
            {
                return Err(error("cloud_task_progress_revision_conflict"));
            }
            tx.commit().await?;
            return Ok(
                json!({"commandId":report.command_id,"revision":revision,"state":existing["state"]}),
            );
        }
        if stopped::ended_here(&existing)
            && existing["message_id"].is_null()
            && report.state == wire::ExecutionState::Starting
        {
            // It only has the message, which a person asked for again since.
            // Should it start it all the same, it says so next, and must not
            // hold that back.
            tx.commit().await?;
            return Ok(
                json!({"commandId":report.command_id,"revision":report.revision,"state":existing["state"]}),
            );
        }
        let after_all = stopped::ended_here(&existing)
            && self
                .counts_after_all_tx(&mut tx, &row, &existing, report.state, now)
                .await?;
        // A negative durable delivery receipt or an interruption fence may
        // terminalize the command before its in-flight progress reports land.
        // Return that authority unchanged; never reopen or infer completion.
        if ended && !after_all {
            tx.commit().await?;
            return Ok(
                json!({"commandId":report.command_id,"revision":revision,"state":existing["state"],"terminal":true,"superseded":true}),
            );
        }
        let before = if after_all {
            Some("starting")
        } else {
            existing["state"].as_str()
        };
        let (reported, error_code) = settled_end(
            &report.command_id,
            id,
            report.turn_id.is_some()
                || existing["turn_id"].is_string()
                || matches!(before, Some("running" | "waiting-input")),
            report.state,
            report.error_code.as_deref(),
        );
        let (reported, error_code) = self
            .settled_tx(&mut tx, &existing, reported, error_code)
            .await?;
        if !transition(before.unwrap_or(""), reported) {
            return Err(error("cloud_task_progress_terminal_or_invalid_transition"));
        }
        // A turn still waiting for the user's answer does no work: repeating
        // that (older computers heartbeat it every minute) is no command
        // write and no activity, so idle sleep is not held off by it.
        let still_waiting = still_waiting(before, reported);
        let state = transitions::report_tx(
            &mut *tx,
            id,
            transitions::Reported {
                command: &report.command_id,
                state: reported,
                revision: report.revision,
                digest,
                turn: report.turn_id.as_deref(),
                code: error_code.as_deref(),
                unchanged: still_waiting,
                acted: report.acted,
            },
            now,
        )
        .await?;
        if matches!(
            reported,
            wire::ExecutionState::Running | wire::ExecutionState::WaitingInput
        ) {
            crate::billing::turn_attribution::start(&mut tx, &row, &report.command_id, now).await?;
        }
        if existing["state"] != state {
            // Every open app reads the conversation again: a turn that
            // started, ended or needs review shows without a manual refresh.
            sqlx::query("INSERT INTO zuse_rust_account_event_outbox(owner_id,kind,resource_id,workspace_id,payload,created_at) VALUES($1,'task-command-progress',$2,$3,'{\"commandAdmissionVersion\":2}'::jsonb,$4)")
                .bind(owner).bind(required(&existing, "session_id")?).bind(id).bind(now).execute(&mut *tx).await?;
        }
        // Only accepted new runtime revisions count; duplicate/stale reports
        // returned above. Terminal completion always starts a full idle window.
        if !still_waiting {
            self.record_activity_tx(&mut tx, &row, now, reported.terminal())
                .await?;
        }
        if matches!(
            reported,
            wire::ExecutionState::Running
                | wire::ExecutionState::WaitingInput
                | wire::ExecutionState::Completed
        ) {
            // The agent took the task's first prompt.
            super::super::stamp_initial_command_timing(
                &mut tx,
                id,
                &report.command_id,
                "firstTurnStartedAt",
                now,
            )
            .await?;
        }
        let live = |state: Option<&str>| matches!(state, Some("running" | "waiting-input"));
        if live(Some(state))
            && (report.turn_id.is_some() || existing["turn_id"].is_string())
            && !(live(existing["state"].as_str()) && existing["turn_id"].is_string())
        {
            // The turn can be joined from now on: what waits for that is
            // released at once (`messages/promote.rs`).
            self.enqueue_task_drain_tx(&mut tx, &row, required(&existing, "session_id")?, now)
                .await?;
        }
        // A message that is over lets go of its files (`assets/release.rs`).
        let mut release = if reported.terminal() {
            self.settle_command_assets_tx(&mut tx, id, &report.command_id, now)
                .await?
        } else {
            vec![]
        };
        let command = std::slice::from_ref(&report.command_id);
        if reported.terminal() {
            self.ended_tx(&mut tx, &row, command, now).await?;
        } else if reported == wire::ExecutionState::WaitingInput {
            self.queue_intern_reports_tx(&mut tx, id, command, now)
                .await?;
        }
        if reported.terminal() {
            let session = required(&existing, "session_id")?;
            super::super::mailbox::lane_freed_tx(&mut tx, id, session).await?;
            self.enqueue_task_drain_tx(&mut tx, &row, session, now)
                .await?;
        }
        if reported.terminal() || after_all {
            // A Stop is done, or the turn it was for is over.
            release.extend(
                self.settle_stopped_tx(&mut tx, &row, required(&existing, "session_id")?, now)
                    .await?
                    .1,
            );
        }
        tx.commit().await?;
        self.wrote("report")?;
        self.notify_task_drain();
        // Object deletes run after commit; the sweep retries a failure.
        if !release.is_empty()
            && let Err(error) = self.release_assets(id, &release, now).await
        {
            tracing::warn!(code = error.code, "Attachment object release deferred");
        }
        Ok(json!({"commandId":report.command_id,"revision":report.revision,"state":state}))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    /// ROLL-11: a computer's first message whose start failed on an older
    /// runtime (reported as an unknown outcome, no turn) is a failed first
    /// message with a class the app offers Retry for; it never holds the
    /// conversation for review. Every other report is kept as given.
    #[test]
    fn a_first_message_that_never_started_ends_failed_and_retryable() {
        use wire::ExecutionState::*;
        use zuse_protocol::failure_class::FailureClass;
        let launch = "launch:workspace_a";
        let (state, code) = settled_end(
            launch,
            "workspace_a",
            false,
            OutcomeUnknown,
            Some("unknown"),
        );
        assert!(state == Failed);
        let class = FailureClass::from_error_code(code.as_deref()).unwrap();
        assert_eq!(class, FailureClass::NotStarted);
        assert!(
            class.wording().is_some(),
            "the app offers Retry only for a worded class"
        );
        // A known reason keeps its own wording.
        let (state, code) = settled_end(
            launch,
            "workspace_a",
            false,
            OutcomeUnknown,
            Some("auth_failed"),
        );
        assert!(state == Failed);
        assert_eq!(code.as_deref(), Some("auth_failed"));
        // A turn that started may have acted: it stays unknown for review.
        let (state, code) =
            settled_end(launch, "workspace_a", true, OutcomeUnknown, Some("unknown"));
        assert!(state == OutcomeUnknown);
        assert_eq!(code.as_deref(), Some("unknown"));
        // Later messages, and another computer's launch id, are untouched.
        for (command, workspace) in [("queue:abc", "workspace_a"), (launch, "workspace_b")] {
            let (state, _) =
                settled_end(command, workspace, false, OutcomeUnknown, Some("unknown"));
            assert!(state == OutcomeUnknown, "{command}");
        }
        // Other ends are never rewritten.
        for end in [Completed, Cancelled, Failed, Running] {
            let (state, code) = settled_end(launch, "workspace_a", false, end, Some("network"));
            assert!(state == end);
            assert_eq!(code.as_deref(), Some("network"));
        }
    }
    #[test]
    fn delivery_admission_cannot_complete_a_turn_or_reopen_a_terminal_outcome() {
        assert!(!transition("queued", wire::ExecutionState::Completed));
        assert!(transition("starting", wire::ExecutionState::Completed));
        assert!(!transition("completed", wire::ExecutionState::Running));
        assert!(!transition(
            "outcome-unknown",
            wire::ExecutionState::Completed
        ));
        assert!(!transition("running", wire::ExecutionState::Starting));
    }
    /// A question that keeps waiting is no activity; asking it, answering it
    /// and ending the turn are.
    #[test]
    fn only_a_repeated_waiting_report_is_not_activity() {
        use wire::ExecutionState::*;
        assert!(still_waiting(Some("waiting-input"), WaitingInput));
        assert!(!still_waiting(Some("running"), WaitingInput));
        assert!(!still_waiting(Some("waiting-input"), Running));
        assert!(!still_waiting(Some("waiting-input"), Completed));
        assert!(!still_waiting(Some("running"), Running));
    }
}
