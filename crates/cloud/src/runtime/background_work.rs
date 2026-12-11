//! Background work holds a computer awake.
//!
//! A turn's command row is what kept a computer awake (idle_candidates.sql);
//! once the turn ended, idle sleep followed one idle window later, even with
//! the agent's background subagents, tasks and shells still running (they
//! froze with the machine, 2026-12-10). A computer now reports its agent's
//! live background work about once a minute ([`BackgroundWork`]), and once
//! more when it ends. The report is stored as `rustBackgroundWork`:
//!
//! - `tasks`: how many pieces of background work are live;
//! - `since`: when this stretch of live work began (reset by a wake);
//! - `progressAt`: when the agent last showed progress (an agent event or a
//!   change in its background tasks), from the computer's own quiet time;
//! - `reportedAt`: the last report.
//!
//! Live work holds the computer only while it shows progress within
//! [`Bounds::stall_ms`] and for at most [`Bounds::max_ms`] in total. Past
//! either bound it no longer counts, and idle sleep records why
//! ([`STALLED_REASON`], [`LIMIT_REASON`]) so the app shows it. Its end
//! records activity: a full idle window follows, as after a turn. The
//! max-quiet-awake backstop also counts the last progress, capped by the
//! maximum, as activity, so it still bounds a computer the idle path missed.
use super::*;
use std::sync::OnceLock;
use zuse_protocol::cloud_task_commands::BackgroundWork;

/// Default stall bound: background work with no progress for this long no
/// longer holds the computer. Thirty missed heartbeats; background agents
/// stream events far more often, and a quiet background shell (a dev
/// server, a watcher) is exactly what must not keep a machine up.
pub const STALL_DEFAULT_MS: i64 = 30 * 60 * 1000;
/// Default maximum: one stretch of background work holds the computer for at
/// most this long, however much progress it shows.
pub const MAX_DEFAULT_MS: i64 = 8 * 60 * 60 * 1000;
/// Shortest accepted stall bound: two missed heartbeats.
const STALL_MIN_MS: i64 = 2 * zuse_protocol::cloud_task_commands::TURN_HEARTBEAT_MS;
/// Sleep reason: background work stopped showing progress.
pub const STALLED_REASON: &str = "background-work-stalled";
/// Sleep reason: background work ran past the maximum.
pub const LIMIT_REASON: &str = "background-work-limit";
/// More tasks than any runtime holds; a larger count is not a real report.
const MAX_TASKS: u32 = 10_000;

/// How long background work may hold a computer awake.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub stall_ms: i64,
    pub max_ms: i64,
}

impl Bounds {
    /// `ZUSE_CLOUD_BACKGROUND_STALL_MS` and `ZUSE_CLOUD_BACKGROUND_MAX_MS`
    /// override the defaults; 0 for either turns the hold off entirely.
    pub fn current() -> Self {
        static BOUNDS: OnceLock<Bounds> = OnceLock::new();
        *BOUNDS.get_or_init(|| {
            Self::parse(
                std::env::var("ZUSE_CLOUD_BACKGROUND_STALL_MS").ok(),
                std::env::var("ZUSE_CLOUD_BACKGROUND_MAX_MS").ok(),
            )
        })
    }
    fn parse(stall: Option<String>, max: Option<String>) -> Self {
        let read = |value: Option<String>| value.and_then(|v| v.trim().parse::<i64>().ok());
        let (stall, max) = (read(stall), read(max));
        if stall == Some(0) || max == Some(0) {
            return Self {
                stall_ms: 0,
                max_ms: 0,
            };
        }
        let stall_ms = stall.unwrap_or(STALL_DEFAULT_MS).max(STALL_MIN_MS);
        Self {
            stall_ms,
            max_ms: max.unwrap_or(MAX_DEFAULT_MS).max(stall_ms),
        }
    }
}

/// What a computer's recorded background work means for idle sleep now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    /// No live background work recorded.
    None,
    /// Live work with recent progress, inside the maximum: stay awake until
    /// `until` at least (the next report usually moves it).
    Live { until: i64 },
    /// Live work that showed no progress within the stall bound.
    Stalled,
    /// Live work past the maximum.
    OverLimit,
}

impl Hold {
    /// The reason idle sleep records for a computer it sleeps with this hold.
    pub fn sleep_reason(self) -> &'static str {
        match self {
            Hold::Stalled => STALLED_REASON,
            Hold::OverLimit => LIMIT_REASON,
            Hold::None | Hold::Live { .. } => "idle-timeout",
        }
    }
}

/// The hold a workspace's `request_config` records at `now`. Mirrors the
/// predicates in idle_candidates.sql and idle_deadline.sql.
pub fn hold(config: &Value, now: i64, bounds: Bounds) -> Hold {
    let work = &config["rustBackgroundWork"];
    if bounds.stall_ms <= 0 || work["tasks"].as_i64().unwrap_or(0) <= 0 {
        return Hold::None;
    }
    let since = work["since"].as_i64().unwrap_or(0);
    let progress = work["progressAt"].as_i64().unwrap_or(0);
    let limit = since.saturating_add(bounds.max_ms);
    let stall = progress.saturating_add(bounds.stall_ms);
    if limit <= now {
        Hold::OverLimit
    } else if stall <= now {
        Hold::Stalled
    } else {
        Hold::Live {
            until: limit.min(stall),
        }
    }
}

/// The new `rustBackgroundWork` after `report` at `now`, or `None` when the
/// work has ended. A stretch of live work keeps its start and never moves
/// its progress back; a wake clears the record (lifecycle.rs), so work
/// still live after one starts a new stretch.
pub fn next(prior: &Value, report: &BackgroundWork, now: i64) -> Option<Value> {
    if report.tasks == 0 {
        return None;
    }
    let live = prior["tasks"].as_i64().unwrap_or(0) > 0;
    let since = live
        .then(|| prior["since"].as_i64())
        .flatten()
        .unwrap_or(now);
    let reported = now.saturating_sub(report.quiet_ms.max(0));
    let progress = live
        .then(|| prior["progressAt"].as_i64())
        .flatten()
        .map_or(reported, |at| at.max(reported))
        .min(now);
    Some(json!({"tasks":report.tasks,"since":since,"progressAt":progress,"reportedAt":now}))
}

impl RuntimeControl {
    /// Record a computer's background work report. Answers whether the work
    /// holds the computer awake now.
    pub async fn background_work_report(
        &self,
        id: &str,
        credential: &str,
        report: &BackgroundWork,
        now: i64,
    ) -> Result<Value, ApiError> {
        if report.storage_incarnation_id.is_empty()
            || report.storage_incarnation_id.len() > 512
            || report.tasks > MAX_TASKS
            || report.quiet_ms < 0
        {
            return Err(ApiError::bad_request("cloud_background_work_invalid"));
        }
        let early: Value = sqlx::query_scalar(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("cloud_workspace_not_found"))?;
        super::mailbox::runtime_auth(&early, credential, now)?;
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace(&mut tx, id).await?;
        super::mailbox::runtime_auth(&row, credential, now)?;
        if row["request_config"]["rustRuntimeStorage"]["storageIncarnationId"]
            != report.storage_incarnation_id
        {
            return Err(ApiError::conflict("cloud_background_work_runtime_fenced"));
        }
        // A computer on its way to sleep (or anywhere but awake) keeps what
        // it recorded: the reason it slept reads from it.
        if row["state"] != "ready" || row["desired_state"] != "ready" {
            tx.commit().await?;
            return Ok(json!({"held":false}));
        }
        let prior = &row["request_config"]["rustBackgroundWork"];
        let was_live = prior["tasks"].as_i64().unwrap_or(0) > 0;
        let next = next(prior, report, now);
        sqlx::query("UPDATE api_cloud_workspaces SET request_config=CASE WHEN $2::jsonb IS NULL THEN request_config-'rustBackgroundWork' ELSE jsonb_set(request_config,'{rustBackgroundWork}',$2::jsonb) END WHERE workspace_id=$1")
            .bind(id).bind(&next).execute(&mut *tx).await?;
        if next.is_none() && was_live {
            // The work just ended: a full idle window from here, as after a
            // turn, so the agent may still answer what it finished.
            self.record_activity_tx(&mut tx, &row, now, true).await?;
        }
        tx.commit().await?;
        let config = json!({"rustBackgroundWork": next});
        let held = matches!(hold(&config, now, Bounds::current()), Hold::Live { .. });
        Ok(json!({"held":held}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOUNDS: Bounds = Bounds {
        stall_ms: STALL_DEFAULT_MS,
        max_ms: MAX_DEFAULT_MS,
    };
    fn report(tasks: u32, quiet_ms: i64) -> BackgroundWork {
        BackgroundWork {
            storage_incarnation_id: "disk".into(),
            tasks,
            quiet_ms,
        }
    }
    fn config(work: Option<Value>) -> Value {
        json!({"rustBackgroundWork": work})
    }

    #[test]
    fn live_background_work_holds_the_computer_with_no_turn() {
        let start = 1_000_000;
        let work = next(&Value::Null, &report(6, 0), start).unwrap();
        assert_eq!(work["since"], start);
        assert_eq!(
            hold(&config(Some(work.clone())), start + 60_000, BOUNDS),
            Hold::Live {
                until: start + STALL_DEFAULT_MS
            }
        );
        // Progress every few minutes keeps it held hours later; the stretch
        // keeps its start.
        let mut work = work;
        let mut now = start;
        while now < start + 4 * 60 * 60 * 1000 {
            now += 60_000;
            work = next(&work, &report(6, 120_000), now).unwrap();
            assert!(
                matches!(
                    hold(&config(Some(work.clone())), now, BOUNDS),
                    Hold::Live { .. }
                ),
                "held at {now}"
            );
        }
        assert_eq!(work["since"], start);
        assert_eq!(work["progressAt"], now - 120_000);
    }

    #[test]
    fn ended_background_work_no_longer_holds_the_computer() {
        let work = next(&Value::Null, &report(2, 0), 1_000).unwrap();
        assert!(next(&work, &report(0, 0), 61_000).is_none());
        assert_eq!(hold(&config(None), 61_000, BOUNDS), Hold::None);
        assert_eq!(Hold::None.sleep_reason(), "idle-timeout");
    }

    #[test]
    fn stuck_background_work_stops_holding_with_a_visible_reason() {
        let start = 1_000_000;
        // Reports keep coming, but the agent shows no progress.
        let mut work = next(&Value::Null, &report(1, 0), start).unwrap();
        let mut now = start;
        for _ in 0..40 {
            now += 60_000;
            work = next(&work, &report(1, now - start), now).unwrap();
        }
        assert_eq!(work["progressAt"], start, "quiet time never moves progress");
        let stalled = hold(&config(Some(work)), now, BOUNDS);
        assert_eq!(stalled, Hold::Stalled);
        assert_eq!(stalled.sleep_reason(), STALLED_REASON);
        // Work that keeps showing progress still ends at the maximum.
        let mut work = next(&Value::Null, &report(3, 0), start).unwrap();
        let mut now = start;
        while now <= start + MAX_DEFAULT_MS {
            now += 60_000;
            work = next(&work, &report(3, 0), now).unwrap();
        }
        let limited = hold(&config(Some(work)), now, BOUNDS);
        assert_eq!(limited, Hold::OverLimit);
        assert_eq!(limited.sleep_reason(), LIMIT_REASON);
    }

    #[test]
    fn bounds_parse_with_floors_and_an_off_switch() {
        assert_eq!(Bounds::parse(None, None), BOUNDS);
        assert_eq!(
            Bounds::parse(Some("1".into()), Some("1".into())),
            Bounds {
                stall_ms: STALL_MIN_MS,
                max_ms: STALL_MIN_MS
            }
        );
        let off = Bounds::parse(Some("0".into()), None);
        assert_eq!(
            hold(&config(next(&Value::Null, &report(1, 0), 5)), 10, off),
            Hold::None
        );
    }
}
