//! Turn liveness deadline. A computer that advertises
//! [`LIVENESS_CAPABILITY`] reports a heartbeat for each live turn about once a
//! minute while the turn shows progress (agent output, or a tool call still
//! running). A starting or running turn whose last report is older than the
//! liveness window has stopped making progress: its run is gone or wedged
//! (2026-12: turns stayed "running" for 4.9 h and 17.8 h, and the only thing
//! that ended them was the idle backstop, which first held the computer awake
//! for them). It fails with the class `stalled`, its files are released, the
//! conversation's queue drains, and idle sleep can follow. A turn waiting for
//! the user's answer is not progressing by design and is left alone, as is
//! every turn on an older computer that sends no heartbeat.
use super::*;
use std::sync::OnceLock;
use zuse_protocol::cloud_task_commands::LIVENESS_CAPABILITY;

/// Default liveness window: twenty missed heartbeats. Long builds keep
/// heartbeating, so only a turn with no progress at all reaches it.
pub const TURN_LIVENESS_DEFAULT_MS: i64 = 20 * 60 * 1000;
/// Shortest accepted window: two missed heartbeats.
const TURN_LIVENESS_MIN_MS: i64 = 2 * zuse_protocol::cloud_task_commands::TURN_HEARTBEAT_MS;
/// Error code (and failure class) of a turn ended here.
pub const STALLED: &str = "stalled";
/// Turns ended per worker round; the next round takes the rest.
const BATCH: i64 = 16;

/// The liveness window. `ZUSE_CLOUD_TURN_LIVENESS_MS` overrides the default;
/// 0 turns the deadline off.
pub fn turn_liveness_ms() -> Option<i64> {
    static WINDOW: OnceLock<Option<i64>> = OnceLock::new();
    *WINDOW.get_or_init(|| parse_window(std::env::var("ZUSE_CLOUD_TURN_LIVENESS_MS").ok()))
}

fn parse_window(value: Option<String>) -> Option<i64> {
    match value.and_then(|v| v.trim().parse::<i64>().ok()) {
        Some(0) => None,
        Some(ms) => Some(ms.max(TURN_LIVENESS_MIN_MS)),
        None => Some(TURN_LIVENESS_DEFAULT_MS),
    }
}

/// Live turns of the current runtime on awake, heartbeating computers, with
/// when each last proved progress: its last report, or the computer's latest
/// lifecycle operation (a wake) if later, so a turn never stalls before its
/// woken runtime had a chance to heartbeat. `$1` is the capability.
const LIVE: &str = "SELECT e.workspace_id,e.command_id,GREATEST(e.updated_at,COALESCE((SELECT max(l.created_at) FROM zuse_rust_lifecycle_operations l WHERE l.workspace_id=e.workspace_id),0))::bigint AS since FROM zuse_rust_task_command_execution e JOIN api_cloud_workspaces w ON w.workspace_id=e.workspace_id WHERE e.state IN ('starting','running') AND w.state IN ('ready','setup') AND w.runtime_state<>'offline' AND e.runtime_generation=COALESCE((w.request_config->>'runtimeGeneration')::bigint,1) AND w.request_config->'runtimeBootstrapReceipt'->'capabilities' ? $1";

impl RuntimeControl {
    /// When the oldest live turn on a heartbeating computer would stall.
    pub(in crate::runtime) async fn turn_liveness_due(&self) -> Result<Option<i64>, ApiError> {
        let Some(window) = turn_liveness_ms() else {
            return Ok(None);
        };
        let oldest: Option<i64> =
            sqlx::query_scalar(&format!("SELECT min(since)::bigint FROM ({LIVE}) s"))
                .bind(LIVENESS_CAPABILITY)
                .fetch_one(&self.pool)
                .await?;
        Ok(oldest.map(|at| at.saturating_add(window)))
    }

    /// End every turn past the liveness window (up to one batch). Returns how
    /// many were ended.
    pub async fn stall_silent_turns_once(&self, now: i64) -> Result<usize, ApiError> {
        let Some(window) = turn_liveness_ms() else {
            return Ok(0);
        };
        self.stall_silent_turns(now, window).await
    }

    pub(in crate::runtime) async fn stall_silent_turns(
        &self,
        now: i64,
        window: i64,
    ) -> Result<usize, ApiError> {
        let cutoff = now.saturating_sub(window);
        let stale: Vec<(String, String, i64)> = sqlx::query_as(&format!(
            "SELECT * FROM ({LIVE}) s WHERE since<=$2 ORDER BY since,command_id LIMIT {BATCH}"
        ))
        .bind(LIVENESS_CAPABILITY)
        .bind(cutoff)
        .fetch_all(&self.pool)
        .await?;
        let mut ended = 0;
        for (id, command, _) in stale {
            match self.stall_turn(&id, &command, cutoff, now).await {
                Ok(true) => ended += 1,
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(workspace = %id, code = error.code, "Stalled turn not ended yet")
                }
            }
        }
        Ok(ended)
    }

    async fn stall_turn(
        &self,
        id: &str,
        command: &str,
        cutoff: i64,
        now: i64,
    ) -> Result<bool, ApiError> {
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locking::workspace(&mut tx, id, false).await?;
        // Recheck under the workspace lock: a heartbeat, a terminal report or
        // a lifecycle change since the scan keeps the turn.
        let ended: Option<String> = sqlx::query_scalar(&format!("UPDATE zuse_rust_task_command_execution SET state='failed',error_code=$5,updated_at=$6 WHERE workspace_id=$3 AND command_id=$4 AND EXISTS(SELECT 1 FROM ({LIVE}) s WHERE s.workspace_id=$3 AND s.command_id=$4 AND s.since<=$2) RETURNING session_id"))
            .bind(LIVENESS_CAPABILITY).bind(cutoff).bind(id).bind(command).bind(STALLED).bind(now)
            .fetch_optional(&mut *tx).await?;
        let Some(session) = ended else {
            return Ok(false);
        };
        if let Some(owner) = row["account_id"].as_str() {
            sqlx::query("INSERT INTO zuse_rust_account_event_outbox(owner_id,kind,resource_id,workspace_id,payload,created_at) VALUES($1,'task-command-progress',$2,$3,'{\"commandAdmissionVersion\":2}'::jsonb,$4)")
                .bind(owner).bind(&session).bind(id).bind(now).execute(&mut *tx).await?;
        }
        let release = self
            .settle_command_assets_tx(&mut tx, id, command, false, now)
            .await?;
        self.enqueue_task_drain_tx(&mut tx, &row, &session, now)
            .await?;
        tx.commit().await?;
        tracing::warn!(
            workspace = %id,
            command = %command,
            quiet_ms = now.saturating_sub(cutoff),
            "Cloud turn ended as stalled: no progress from its computer within the liveness window"
        );
        self.notify_task_drain();
        if !release.is_empty()
            && let Err(error) = self.release_assets(id, &release, now).await
        {
            tracing::warn!(code = error.code, "Attachment object release deferred");
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_window_defaults_to_twenty_minutes_and_can_be_turned_off() {
        assert_eq!(parse_window(None), Some(TURN_LIVENESS_DEFAULT_MS));
        assert_eq!(parse_window(Some("0".into())), None);
        assert_eq!(parse_window(Some("1800000".into())), Some(1_800_000));
        // Never shorter than two heartbeats.
        assert_eq!(
            parse_window(Some("1000".into())),
            Some(TURN_LIVENESS_MIN_MS)
        );
        assert_eq!(
            parse_window(Some("soon".into())),
            Some(TURN_LIVENESS_DEFAULT_MS)
        );
    }
}
