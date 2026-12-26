//! Admit idle sleep through the same retained lifecycle as an explicit Sleep.
//! Provider effects still require guest quiescence and the durable worker lease.
use super::*;

fn eligible(row: &Value) -> bool {
    let config = &row["request_config"];
    row["state"] == "ready"
        && row["desired_state"] == "ready"
        && row["runtime_state"] == "online"
        && task_commands::command_mode(row)
        && native_commands_supported(row)
        && storage_enrolled(row)
        && config["rustStorageEnrollment"]["capabilities"]
            .as_array()
            .is_some_and(|caps| caps.iter().any(|cap| cap == CAPABILITY))
        && config["runtimeReleaseChangeRequested"] != true
        && !matches!(
            config["runtimeActivation"]["phase"].as_str(),
            Some("preparing" | "launching" | "confirming" | "rolling-back")
        )
        && config["rustLifecycleOperation"]["phase"]
            .as_str()
            .is_none_or(|phase| phase == "ready")
        && !super::super::recreation::leases_blocked(row)
}

/// When the worker should next run idle-sleep admission: the earliest known
/// deadline, but never later than one sweep so a computer that became
/// eligible without a notification is still admitted on time (its deadline is
/// at least a full idle timeout away, and the sweep is at most half of it).
pub fn next_check(now: i64, due: Option<i64>, sweep_ms: i64) -> i64 {
    let sweep = now.saturating_add(sweep_ms);
    match due {
        // Already due but not admitted this round (for example a concurrent
        // command): look again after a short floor instead of spinning.
        Some(at) if at <= now => now.saturating_add(1_000).min(sweep),
        Some(at) => at.saturating_add(5).min(sweep),
        None => sweep,
    }
}

/// Locked recheck of idle_candidates.sql's busy predicate. A working command
/// (queued, starting, running) or any command write inside the idle window
/// keeps the computer awake. A command waiting for the user's answer is not
/// working: the computer sleeps with the question in memory and the answer
/// wakes it (2026-12-16: an unanswered question kept a computer up 15 h).
/// `outcome-unknown` is not live: it is terminal (a runtime report can never
/// move it, see task_commands::progress), so it holds the computer for one
/// idle window from when it was recorded, like a completed turn. Counting it
/// as live kept computers whose turn was cut off awake until someone paused
/// them by hand.
const BUSY: &str = "SELECT EXISTS(SELECT 1 FROM api_cloud_workspace_launch_intents WHERE workspace_id=$1) OR EXISTS(SELECT 1 FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND (state IN('queued','starting','running') OR updated_at>$2))";

const MEMBER_HOLD: &str = "EXISTS(SELECT 1 FROM api_cloud_member_usage m WHERE m.period_id=p.period_id AND m.held AND m.membership_id=w.request_config#>>'{sharingPolicy,creatorMembershipId}')";

/// Longest idle-sleep sweep interval.
pub const MAX_SWEEP_MS: i64 = 300_000;

impl RuntimeControl {
    /// Bound on the idle-sleep sweep: at most half the idle timeout.
    pub fn idle_sweep_ms(&self) -> i64 {
        (self.idle_ms / 2).clamp(500, MAX_SWEEP_MS)
    }
    /// The earliest idle-sleep or billing-hold sleep deadline, in one or two
    /// statements, using the same eligibility as admission.
    pub async fn idle_sleep_due(&self, now: i64) -> Result<Option<i64>, ApiError> {
        if self.creation_accounts.is_empty() || !self.task_command_delivery_available().await? {
            return Ok(None);
        }
        let quiet = self
            .idle_ms
            .saturating_add(crate::runtime::activity::COALESCE_MS);
        let background = crate::runtime::background_work::Bounds::current();
        let idle: Option<i64> = sqlx::query_scalar(include_str!("idle_deadline.sql"))
            .bind(self.creation_accounts.filter())
            .bind(quiet)
            .bind(zuse_protocol::cloud_task_commands::MODE)
            .bind(background.stall_ms)
            .bind(background.max_ms)
            .fetch_one(&self.pool)
            .await?;
        let credit: Option<i64> = if let Some((hold, _)) = self.hold_condition().await? {
            sqlx::query_scalar(&include_str!("credit_deadline.sql").replace("/*HOLD*/", &hold))
                .bind(self.creation_accounts.filter())
                .bind(now)
                .bind(zuse_protocol::cloud_task_commands::MODE)
                .fetch_one(&self.pool)
                .await?
        } else {
            None
        };
        let backstop = self.backstop_due(now).await?;
        let stalled = self.turn_liveness_due().await?;
        Ok(crate::db::wake::earliest([idle, credit, backstop, stalled]))
    }
    /// Admit at most one due computer per worker round. Empty scans are paced
    /// by the worker; an open event subscription is not user activity.
    pub async fn idle_sleep_once(&self, now: i64) -> Result<bool, ApiError> {
        if self.creation_accounts.is_empty() || !self.task_command_delivery_available().await? {
            return Ok(false);
        }
        // What an earlier server left waiting for a week is over, and so is
        // what a Stop left standing. In this order: the second lets its
        // conversation go on. Computers go to sleep all the same when this
        // can't be told.
        for freed in [
            self.end_leftovers_once(now).await,
            self.free_stopped_chats_once(now).await,
        ] {
            match freed {
                Ok(0) => {}
                Ok(_) => return Ok(true),
                Err(error) => {
                    tracing::warn!(code = error.code, "Messages left standing not looked at")
                }
            }
        }
        // A turn that stopped making progress ends first: it releases its
        // conversation's queue and no longer keeps the computer awake.
        if self.stall_silent_turns_once(now).await? > 0 {
            return Ok(true);
        }
        if self.credit_sleep_once(now).await? {
            return Ok(true);
        }
        // Coalesced terminal writes must each receive at least the full idle
        // interval. Older guests already have durable command timestamps, so
        // upgrading the API cannot mistake a recent completed turn for idle.
        let cutoff = now
            .saturating_sub(self.idle_ms)
            .saturating_sub(crate::runtime::activity::COALESCE_MS);
        let background = crate::runtime::background_work::Bounds::current();
        let candidate: Option<String> = sqlx::query_scalar(include_str!("idle_candidates.sql"))
            .bind(self.creation_accounts.filter())
            .bind(cutoff)
            .bind(now)
            .bind(zuse_protocol::cloud_task_commands::MODE)
            .bind(background.stall_ms)
            .bind(background.max_ms)
            .fetch_optional(&self.pool)
            .await?;
        let Some(id) = candidate else {
            // Nothing passed the normal eligibility: let the independent
            // max-quiet-awake backstop look for computers it missed.
            return self.backstop_sleep_once(now).await;
        };
        let mut tx = self.pool.begin().await?;
        let (row, generation, _) = locking::workspace(&mut tx, &id, true).await?;
        if !eligible(&row)
            || !row["account_id"]
                .as_str()
                .is_some_and(|owner| self.creation_accounts.contains(owner))
            || row["last_activity_at"]
                .as_i64()
                .is_none_or(|at| at > cutoff)
            || row["next_action_at"].as_i64().is_none_or(|at| at > now)
        {
            return Ok(false);
        }
        let busy: bool = sqlx::query_scalar(BUSY)
            .bind(&id)
            .bind(cutoff)
            .fetch_one(&mut *tx)
            .await?;
        if busy {
            return Ok(false);
        }
        // Live background work that still shows progress holds it; work past
        // a bound no longer does, and the sleep says which bound.
        let hold = crate::runtime::background_work::hold(&row["request_config"], now, background);
        if matches!(hold, crate::runtime::background_work::Hold::Live { .. }) {
            return Ok(false);
        }
        if hold != crate::runtime::background_work::Hold::None {
            tracing::warn!(
                workspace = %id,
                reason = hold.sleep_reason(),
                tasks = row["request_config"]["rustBackgroundWork"]["tasks"].as_i64().unwrap_or(0),
                "Cloud computer sleeping with background work still reported"
            );
        }
        self.admit_credit_or_idle_sleep(tx, row, generation, now, hold.sleep_reason())
            .await
    }
    /// The billing hold condition over period `p` and computer `w` for this
    /// schema: the plan usage hold (migration 0054), which pauses every
    /// computer of the account, and a member's own monthly limit (migration
    /// 0078), which pauses only that member's computers. `None` when neither
    /// exists.
    async fn hold_condition(&self) -> Result<Option<(String, &'static str)>, ApiError> {
        let usage = crate::db::schema::present(
            &self.pool,
            "SELECT EXISTS(SELECT 1 FROM information_schema.columns WHERE table_schema=current_schema() AND table_name='api_cloud_billing_periods' AND column_name='usage_hold')",
        )
        .await?;
        let members = crate::db::schema::present(
            &self.pool,
            "SELECT to_regclass('api_cloud_member_usage') IS NOT NULL",
        )
        .await?;
        let member = if members { MEMBER_HOLD } else { "FALSE" };
        let condition = match (usage, members) {
            (true, true) => format!("(p.usage_hold OR {member})"),
            (true, false) => "p.usage_hold".into(),
            (false, true) => member.into(),
            (false, false) => return Ok(None),
        };
        Ok(Some((condition, member)))
    }
    async fn credit_sleep_once(&self, now: i64) -> Result<bool, ApiError> {
        let Some((hold, member)) = self.hold_condition().await? else {
            return Ok(false);
        };
        let candidate: Option<String> =
            sqlx::query_scalar(&include_str!("credit_candidates.sql").replace("/*HOLD*/", &hold))
                .bind(self.creation_accounts.filter())
                .bind(now)
                .bind(zuse_protocol::cloud_task_commands::MODE)
                .fetch_optional(&self.pool)
                .await?;
        let Some(id) = candidate else {
            return Ok(false);
        };
        let mut tx = self.pool.begin().await?;
        let (row, generation, _) = locking::workspace(&mut tx, &id, true).await?;
        if !eligible(&row) {
            return Ok(false);
        }
        let held: Option<(bool, bool)> = sqlx::query_as(&format!("SELECT {hold}, {member} FROM api_cloud_billing_periods p CROSS JOIN api_cloud_workspaces w WHERE w.workspace_id=$3 AND p.account_id=$1 AND p.period_start<=$2 AND p.period_end>$2 ORDER BY p.period_start DESC LIMIT 1 FOR SHARE OF p")).bind(required(&row,"account_id")?).bind(now).bind(&id).fetch_optional(&mut *tx).await?;
        let Some((true, member_held)) = held else {
            return Ok(false);
        };
        let reason = if member_held {
            "member-limit"
        } else {
            "credits-exhausted"
        };
        self.admit_credit_or_idle_sleep(tx, row, generation, now, reason)
            .await
    }
    async fn admit_credit_or_idle_sleep(
        &self,
        mut tx: sqlx::Transaction<'_, sqlx::Postgres>,
        row: Value,
        generation: i64,
        now: i64,
        reason: &str,
    ) -> Result<bool, ApiError> {
        let id = required(&row, "workspace_id")?;
        let operation = uuid::Uuid::new_v4().to_string();
        let mut config = row["request_config"].clone();
        progress(&mut config, &operation, Action::Pause, "quiescing");
        config["rustLifecycleOperation"]["reason"] = json!(reason);
        let command = format!(
            "{}:{generation}:{}",
            if matches!(reason, "credits-exhausted" | "member-limit") {
                "credit"
            } else {
                "idle"
            },
            row["next_action_at"].as_i64().unwrap_or(0)
        );
        sqlx::query("INSERT INTO zuse_rust_lifecycle_operations(operation_id,workspace_id,command_id,generation,source_machine_id,storage_incarnation_id,action,phase,created_at,updated_at) VALUES($1,$2,$3,$4,$5,$6,'pause','quiescing',$7,$7)")
            .bind(&operation).bind(&id).bind(command).bind(generation).bind(required(&row,"provider_sandbox_id")?)
            .bind(required(&config["rustRuntimeStorage"],"storageIncarnationId")?).bind(now).execute(&mut *tx).await?;
        sqlx::query("UPDATE api_cloud_workspaces SET state='pausing',desired_state='paused',status_code='pause-quiescing',request_config=$2,revision=revision+1,updated_at=GREATEST(updated_at+1,$3),next_action_at=$3 WHERE workspace_id=$1")
            .bind(&id).bind(config).bind(now).execute(&mut *tx).await?;
        let job = jobs::enqueue(
            &mut tx,
            &format!("lifecycle:{operation}"),
            JOB_KIND,
            &id,
            generation,
            &json!({"operationId":operation}),
            now,
        )
        .await?;
        sqlx::query("UPDATE zuse_rust_jobs SET max_attempts=120 WHERE job_id=$1")
            .bind(job)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        wakeup::send();
        Ok(true)
    }
}

#[cfg(test)]
mod tests;
