//! Machine time billing has not settled yet, estimated for display.
//!
//! Settlement books whole UTC days once the provider's report for the day is
//! complete, so a computer's time today only reaches the ledger after the day
//! closes. Until then usage views add this estimate, labelled as such. It is
//! read from our own lifecycle record (when each computer was created,
//! paused and resumed), needs no provider call, and never writes billing.
//!
//! The estimate for a computer starts where its settled time ends (the latest
//! `ended_at` of its settled usage this period), so settled and estimated
//! time never overlap: once a day settles, the estimate moves past it.
use crate::error::ApiError;
use serde_json::Value;
use sqlx::Row;
use zuse_protocol::cloud_billing::plans;

const DAY: i64 = 86_400_000;

/// One lifecycle step that started or stopped a computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Wake(i64),
    Sleep(i64),
}

/// Awake time in `[from, until)` of a computer created (and started) at
/// `created_at`, given its lifecycle steps in any order.
pub(crate) fn awake_ms(created_at: i64, steps: &[Step], from: i64, until: i64) -> i64 {
    let mut steps = steps
        .iter()
        .map(|step| match *step {
            Step::Wake(at) => (at, true),
            Step::Sleep(at) => (at, false),
        })
        .collect::<Vec<_>>();
    steps.sort_by_key(|(at, _)| *at);
    let overlap = |a: i64, b: i64| (b.min(until) - a.max(from)).max(0);
    let mut total = 0i64;
    let mut since = Some(created_at);
    for (at, wake) in steps {
        if at < created_at {
            continue;
        }
        if wake {
            since.get_or_insert(at);
        } else if let Some(start) = since.take() {
            total = total.saturating_add(overlap(start, at));
        }
    }
    if let Some(start) = since {
        total = total.saturating_add(overlap(start, until));
    }
    total
}

/// Lifecycle steps from `[action, phase, created_at, updated_at, paused_at]`
/// rows. A resume starts the computer when it is asked for; a pause stops it
/// only once it reached `paused` (until then the computer is still running).
pub(crate) fn steps(rows: &Value) -> Vec<Step> {
    rows.as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let created = row[2].as_i64()?;
            match row[0].as_str()? {
                "resume" | "unarchive" => Some(Step::Wake(created)),
                "pause" | "archive" if row[1] == "paused" => {
                    Some(Step::Sleep(row[4].as_i64().or_else(|| row[3].as_i64())?))
                }
                _ => None,
            }
        })
        .collect()
}

/// When `workspace` last went to sleep, if it has not woken since. Deletion
/// keeps this (`asleepSince`) of the lifecycle steps it removes: the chat's
/// last day settles, and is estimated, after they are gone.
pub(crate) async fn asleep_since(
    db: &mut sqlx::PgConnection,
    workspace: &str,
) -> Result<Option<i64>, ApiError> {
    if !crate::db::schema::present_in(
        &mut *db,
        "SELECT to_regclass('zuse_rust_lifecycle_operations') IS NOT NULL",
    )
    .await?
    {
        return Ok(None);
    }
    let rows: Value = sqlx::query_scalar("SELECT COALESCE(jsonb_agg(jsonb_build_array(action,phase,created_at,updated_at,provider_effects#>'{timings,paused}')),'[]'::jsonb) FROM zuse_rust_lifecycle_operations WHERE workspace_id=$1")
        .bind(workspace)
        .fetch_one(&mut *db)
        .await?;
    Ok(last_sleep(&steps(&rows)))
}
fn last_sleep(steps: &[Step]) -> Option<i64> {
    let last = steps.iter().max_by_key(|step| match step {
        Step::Wake(at) | Step::Sleep(at) => *at,
    })?;
    match last {
        Step::Sleep(at) => Some(*at),
        Step::Wake(_) => None,
    }
}

/// Machine time not settled yet in a machine-minute period.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Unsettled {
    pricing: plans::MachineRate,
    /// Credit at the list rate (awake time × machine rate), like settled
    /// machine time.
    pub micros: i64,
    /// Newest end of settled time among the computers counted.
    pub settled_through: Option<i64>,
}
impl Unsettled {
    pub fn minutes(&self) -> i64 {
        self.pricing.credit_machine_minutes(self.micros)
    }
}

/// Estimated unsettled machine time of `owner`'s computers in `period`, or of
/// one computer. `None` for periods on original terms, which do not count
/// machine minutes.
pub(crate) async fn unsettled(
    db: &mut sqlx::PgConnection,
    period: &Value,
    workspace: Option<&str>,
    now: i64,
) -> Result<Option<Unsettled>, ApiError> {
    if super::plans::period_plan(period).is_none() {
        return Ok(None);
    }
    let (Some(id), Some(owner), Some(start), Some(end)) = (
        period["period_id"].as_str(),
        period["account_id"].as_str(),
        period["period_start"].as_i64(),
        period["period_end"].as_i64(),
    ) else {
        return Ok(None);
    };
    // Deployments without the lifecycle record have nothing to estimate from.
    if !crate::db::schema::present_in(
        &mut *db,
        "SELECT to_regclass('zuse_rust_lifecycle_operations') IS NOT NULL",
    )
    .await?
    {
        return Ok(None);
    }
    let until = now.min(end);
    if until <= start {
        return Ok(Some(Unsettled::default()));
    }
    // Only Boxd time is settled, and computers on a person's own provider
    // connection are not billed (see settlement). Per computer: where its
    // settled time ends, and the lifecycle steps from the last one before
    // that point on (the last one tells whether it was awake then). A deleted
    // chat counts until the day it was deleted has had a day to settle; time
    // settlement has not found by then was never run.
    let rows = sqlx::query("SELECT w.created_at,w.updated_at,w.deleted_at,w.state,COALESCE(w.request_config->>'computerSizeId','default') AS size,s.through,s.settled,COALESCE(o.steps,jsonb_build_array(jsonb_build_array('pause','paused',w.request_config->'asleepSince',w.request_config->'asleepSince',NULL)),'[]'::jsonb) AS steps FROM api_cloud_workspaces w
CROSS JOIN LATERAL (SELECT MAX(u.ended_at) AS settled,GREATEST($2::bigint,COALESCE(MAX(u.ended_at),$2)) AS through FROM api_cloud_billing_usage u WHERE u.period_id=$1 AND u.resource_kind='workspace' AND u.resource_id=w.workspace_id AND u.status IN ('confirmed','corrected')) s
LEFT JOIN LATERAL (SELECT jsonb_agg(jsonb_build_array(x.action,x.phase,x.created_at,x.updated_at,x.provider_effects#>'{timings,paused}')) AS steps FROM (
  (SELECT action,phase,created_at,updated_at,provider_effects FROM zuse_rust_lifecycle_operations WHERE workspace_id=w.workspace_id AND updated_at>=s.through)
  UNION ALL
  (SELECT action,phase,created_at,updated_at,provider_effects FROM zuse_rust_lifecycle_operations WHERE workspace_id=w.workspace_id AND updated_at<s.through ORDER BY updated_at DESC LIMIT 1)
) x) o ON true
WHERE w.account_id=$3 AND w.provider='boxd' AND ($4::text IS NULL OR w.workspace_id=$4) AND w.created_at<$5 AND (w.deleted_at IS NULL OR w.deleted_at>GREATEST($2,$6)) AND jsonb_typeof(w.request_config->'providerConnectionId') IS DISTINCT FROM 'string'")
        .bind(id).bind(start).bind(owner).bind(workspace).bind(until).bind(now / DAY * DAY - DAY)
        .fetch_all(&mut *db).await?;
    let mut result = Unsettled {
        pricing: super::plans::period_rate(period),
        ..Default::default()
    };
    for row in rows {
        let created: i64 = row.try_get("created_at")?;
        let state: String = row.try_get("state")?;
        let through: i64 = row.try_get("through")?;
        let settled: Option<i64> = row.try_get("settled")?;
        // A computer that is stopped now but whose record lacks the pause
        // step stops no later than its last change.
        let stopped = match state.as_str() {
            "deleted" => row.try_get::<Option<i64>, _>("deleted_at")?,
            "paused" | "archived" | "failed" => Some(row.try_get::<i64, _>("updated_at")?),
            _ => None,
        };
        let size: String = row.try_get("size")?;
        let memory = plans::size_resources(&size)
            .or_else(|| plans::size_resources(plans::DEFAULT_SIZE))
            .map_or(plans::DEFAULT_MEMORY_MIB, |(_, memory)| memory);
        let awake = awake_ms(
            created,
            &steps(&row.try_get::<Value, _>("steps")?),
            through,
            stopped.map_or(until, |at| at.min(until)),
        );
        result.micros = result.micros.saturating_add(
            result
                .pricing
                .machine_time_micros(awake, plans::machine_rate(memory)),
        );
        result.settled_through = result.settled_through.max(settled);
    }
    Ok(Some(result))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: i64 = 3_600_000;

    #[test]
    fn a_deleted_chat_keeps_only_a_sleep_it_did_not_wake_from() {
        assert_eq!(last_sleep(&[]), None);
        assert_eq!(last_sleep(&[Step::Sleep(5), Step::Wake(3)]), Some(5));
        assert_eq!(last_sleep(&[Step::Sleep(5), Step::Wake(8)]), None);
    }

    #[test]
    fn paused_time_is_not_counted() {
        let today = 40 * DAY;
        let steps = [
            Step::Sleep(today + 10 * HOUR),
            Step::Wake(today + 13 * HOUR),
            Step::Sleep(today + 14 * HOUR),
            Step::Wake(today + 16 * HOUR),
        ];
        // Awake 08–10, 13–14 and 16–17.
        assert_eq!(
            awake_ms(today + 8 * HOUR, &steps, today, today + 17 * HOUR),
            4 * HOUR
        );
        // A resume while already awake changes nothing.
        let repeated = [Step::Wake(today + 9 * HOUR), Step::Sleep(today + 10 * HOUR)];
        assert_eq!(
            awake_ms(today + 8 * HOUR, &repeated, today, today + 17 * HOUR),
            2 * HOUR
        );
    }
}
