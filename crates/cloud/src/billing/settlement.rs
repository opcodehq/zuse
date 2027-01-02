//! Completed provider reports settle original executions once, under the billing writer fence.
use super::{BillingControl, invalid, number};
use crate::{error::ApiError, providers::boxd::Boxd};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::{Postgres, Transaction};
const DAY: i64 = 86_400_000;
const MAX: i64 = 9_007_199_254_740_991;
/// Settled resource kind for account machine image builder/verifier machines.
pub(crate) const MACHINE_IMAGE: &str = "machine-image";

#[derive(Clone, Copy)]
pub struct BoxdSettlementConfig {
    pub cutover_at_ms: i64,
}
impl BoxdSettlementConfig {
    pub fn from_env() -> anyhow::Result<Option<Self>> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }
    pub fn from_lookup(env: impl Fn(&str) -> Option<String>) -> anyhow::Result<Option<Self>> {
        if env("BOXD_BILLING_ENABLED").as_deref() != Some("true") {
            return Ok(None);
        }
        let raw = env("BOXD_BILLING_CUTOVER_AT")
            .ok_or_else(|| anyhow::anyhow!("BOXD_BILLING_CUTOVER_AT is not set"))?;
        let cutover_at_ms = chrono::DateTime::parse_from_rfc3339(&raw)?.timestamp_millis();
        anyhow::ensure!(
            cutover_at_ms > 0 && cutover_at_ms % 1000 == 0,
            "Boxd billing cutover must be a positive whole second"
        );
        if env("BOXD_ADAPTER_ENABLED").as_deref() != Some("true") {
            return Ok(None);
        }
        Ok(Some(Self { cutover_at_ms }))
    }
}
#[derive(Default, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettlementReport {
    pub windows: usize,
    pub settled: usize,
    pub skipped: usize,
    pub deferred: usize,
    pub errors: Vec<String>,
    /// The newest closed day still has an unavailable or incomplete provider
    /// report, or a machine that could not be settled yet; the worker retries
    /// it soon. A machine no billing period covers does not count.
    #[serde(skip)]
    pub latest_pending: bool,
}
/// How long a closed day waits for a billing period to cover a machine that ran
/// in it (a renewal can be paid weeks late) or for the provider to finish its
/// report. After that nothing is left to wait for and the day is closed.
const GIVE_UP_MS: i64 = 30 * DAY;
fn pending() -> ApiError {
    ApiError::conflict("provider_cost_settlement_pending")
}
/// No billing period covers the time a machine ran, so there is nobody to
/// charge. Asking again soon does not change that.
const NO_PERIOD: &str = "provider_cost_without_period";
fn no_period() -> ApiError {
    ApiError::conflict(NO_PERIOD)
}
/// Every closed UTC day since the cutover, oldest first.
pub(super) fn windows(cutover: i64, now: i64) -> Result<Vec<(i64, i64)>, ApiError> {
    if cutover <= 0 || cutover % 1000 != 0 || now > MAX {
        return Err(invalid());
    }
    let end = super::schedule::closed_until(now);
    let mut all = Vec::new();
    let mut start = cutover;
    while start < end {
        let next = ((start / DAY + 1) * DAY).min(end);
        all.push((start, next));
        start = next;
    }
    Ok(all)
}
/// The marker a day gets once nothing in it is left to settle. It sits next to
/// the markers of the machines' own reports.
fn day_event(start: i64, end: i64) -> String {
    format!("day:{start}:{end}")
}
impl BillingControl {
    /// One settlement pass over the closed days that still need one (EGRESS-12).
    ///
    /// A day is visited when it closes, again soon while its report is not
    /// complete (`newest_only`), and once more when the next day closes. If
    /// nothing is left by then it is marked, and no pass looks at it again.
    pub async fn settle_boxd_once(
        &self,
        provider: &Boxd,
        config: BoxdSettlementConfig,
        now: i64,
        newest_only: bool,
    ) -> Result<SettlementReport, ApiError> {
        let mut report = SettlementReport::default();
        // Machines on the provider account that are not this database's.
        let mut unknown = std::collections::HashSet::new();
        let days = windows(config.cutover_at_ms, now)?;
        let latest = days.last().copied();
        let selected: Vec<_> = if newest_only {
            latest.into_iter().collect()
        } else {
            let markers: Vec<String> = days.iter().map(|&(a, b)| day_event(a, b)).collect();
            let open = unsettled(&self.pool, &markers).await?;
            days.into_iter()
                .filter(|&(a, b)| open.contains(&day_event(a, b)))
                .collect()
        };
        for (start, end) in selected {
            report.windows += 1;
            let is_latest = Some((start, end)) == latest;
            let waits = now - end < GIVE_UP_MS;
            let mut finished = !is_latest;
            let machines = match provider.organization_usage(start, end).await {
                Ok(machines) => machines,
                Err(_) => {
                    report.latest_pending |= is_latest;
                    report.deferred += 1;
                    report
                        .errors
                        .push(format!("window:{start}:{end}:provider_usage_unavailable"));
                    continue;
                }
            };
            let event = |machine: &str| format!("usage:{machine}:{start}:{end}");
            let events: Vec<String> = machines.iter().map(|m| event(&m.machine_id)).collect();
            let open = unsettled(&self.pool, &events).await?;
            for machine in machines {
                if !machine.complete {
                    report.latest_pending |= is_latest;
                    finished &= !waits;
                    report.skipped += 1;
                    continue;
                }
                let event = event(&machine.machine_id);
                if !open.contains(&event) || unknown.contains(&machine.machine_id) {
                    report.skipped += 1;
                    continue;
                }
                let Some(resource) = resource(&self.pool, &machine.machine_id).await? else {
                    unknown.insert(machine.machine_id);
                    report.skipped += 1;
                    continue;
                };
                let owner = resource["accountId"].as_str().ok_or_else(invalid)?;
                if !self.accounts.contains(owner)
                    || crate::runtime::resolver::connection_id(&resource["config"]).is_some()
                {
                    report.skipped += 1;
                    continue;
                }
                match self
                    .settle_boxd_execution(
                        provider,
                        &resource,
                        &machine.machine_id,
                        &event,
                        start,
                        end,
                        config.cutover_at_ms,
                        now,
                    )
                    .await
                {
                    Ok(true) => report.settled += 1,
                    Ok(false) => report.skipped += 1,
                    Err(error) => {
                        let uncovered = error.code == NO_PERIOD;
                        report.latest_pending |= is_latest && !uncovered;
                        finished &= uncovered && !waits;
                        report.deferred += 1;
                        report.errors.push(format!("{event}:{}", error.code));
                    }
                }
            }
            if finished {
                self.close_day(start, end, now).await?;
            }
        }
        Ok(report)
    }
    async fn close_day(&self, start: i64, end: i64, now: i64) -> Result<(), ApiError> {
        sqlx::query("INSERT INTO api_provider_event_finalizations(provider,event_id,provider_execution_id,finalized_at,expires_at) VALUES('boxd',$1,$1,$2,$3) ON CONFLICT DO NOTHING")
            .bind(day_event(start, end))
            .bind(now)
            .bind(now + 7 * 365 * DAY)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    async fn settle_boxd_execution(
        &self,
        provider: &Boxd,
        resource: &Value,
        machine: &str,
        event: &str,
        window_start: i64,
        end: i64,
        cutover: i64,
        now: i64,
    ) -> Result<bool, ApiError> {
        let owner = resource["accountId"].as_str().ok_or_else(invalid)?;
        let created = number(resource, "createdAt")?;
        let start = window_start.max(created).max(cutover);
        if start >= end {
            return Ok(false);
        }
        // Retain the original window event even if period coverage/provider cost is not ready.
        let mut tx = self.owned_transaction(owner).await?;
        sqlx::query("INSERT INTO api_provider_usage_events(provider,event_id,type,provider_resource_id,payload,received_at,expires_at) VALUES('boxd',$1,'boxd.usage.window',$2,$3,$4,$5) ON CONFLICT DO NOTHING")
            .bind(event).bind(machine).bind(json!({"id":event,"machineId":machine,"startedAtMs":window_start,"endedAtMs":end})).bind(now).bind(now+90*DAY).execute(&mut *tx).await?;
        tx.commit().await?;
        let periods = periods(&self.pool, owner, start, end).await?;
        let segments = segments(&periods, start, end)?;
        let mut costs = Vec::new();
        for (a, b) in &segments {
            let request_start = if *a == created {
                created / 900_000 * 900_000
            } else {
                *a
            };
            costs.push(
                provider
                    .machine_usage(machine, request_start, *b)
                    .await
                    .map_err(|_| pending())?,
            );
        }
        let mut tx = self.owned_transaction(owner).await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,68130))")
            .bind(owner)
            .execute(&mut *tx)
            .await?;
        // Resource identity/config and period terms cannot change between report reads and settlement.
        let (table, account_column, id_column, config_column) = match resource["kind"].as_str() {
            Some("workspace") => (
                "api_cloud_workspaces",
                "account_id",
                "workspace_id",
                "request_config",
            ),
            Some("build") => (
                "api_cloud_project_builds",
                "account_id",
                "build_id",
                "settings",
            ),
            Some(MACHINE_IMAGE) => ("cloud_machine_images", "owner_id", "image_id", "plan"),
            _ => return Err(invalid()),
        };
        let current:Option<(String,i64,String)>=sqlx::query_as(&format!("SELECT {account_column},created_at,md5({config_column}::text) FROM {table} WHERE {id_column}=$1 FOR SHARE"))
            .bind(resource["id"].as_str().ok_or_else(invalid)?).fetch_optional(&mut *tx).await?;
        let terms = resource["terms"].as_str().ok_or_else(invalid)?;
        if current != Some((owner.to_owned(), created, terms.to_owned())) {
            return Err(pending());
        }
        let locked:Vec<Value>=sqlx::query_scalar("SELECT to_jsonb(p) FROM api_cloud_billing_periods p WHERE account_id=$1 AND period_start<$3 AND period_end>$2 ORDER BY period_start,period_id FOR UPDATE")
            .bind(owner).bind(start).bind(end).fetch_all(&mut *tx).await?;
        if locked != periods {
            return Err(pending());
        }
        let _:String=sqlx::query_scalar("SELECT event_id FROM api_provider_usage_events WHERE provider='boxd' AND event_id=$1 FOR UPDATE").bind(event).fetch_one(&mut *tx).await?;
        if finalized(&mut *tx, event).await? {
            tx.commit().await?;
            return Ok(false);
        }
        for ((period, (a, b)), cost) in periods.iter().zip(segments).zip(costs) {
            let period_id = period["period_id"].as_str().ok_or_else(invalid)?;
            let entry = format!("boxd:{event}:{period_id}");
            let segment_event = format!("{event}:{period_id}");
            let awake_ms = i64::try_from(cost.running_seconds).unwrap_or(i64::MAX / 1000) * 1000;
            // A computer our lifecycle had asleep all segment long ran only
            // because of us (an archive backup that woke it, a sleep that
            // failed); that time is not the account's.
            let excluded = if resource["kind"] == "workspace"
                && awake_ms > 0
                && asleep_throughout(&mut tx, resource, a, b).await?
            {
                Some(Excluded {
                    awake_ms,
                    reason: ASLEEP_IN_LIFECYCLE,
                })
            } else {
                None
            };
            settle_segment(
                &mut tx,
                resource,
                UsageIdentity {
                    provider: "boxd",
                    entry: &entry,
                    event: &segment_event,
                    execution: event,
                    machine: Some(machine),
                    awake_ms: Some(awake_ms),
                    excluded,
                },
                period,
                a,
                b,
                cost.cost_micros,
                cost.vcpu,
                cost.memory_bytes,
                now,
            )
            .await?;
        }
        sqlx::query("INSERT INTO api_provider_event_finalizations(provider,event_id,provider_execution_id,finalized_at,expires_at) VALUES('boxd',$1,$1,$2,$3)")
            .bind(event).bind(now).bind(now+7*365*DAY).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(true)
    }
}
/// Those of `events` no pass has settled yet. A day has about a hundred, almost
/// all settled long ago, so they are asked about together (EGRESS-10).
async fn unsettled(
    pool: &sqlx::PgPool,
    events: &[String],
) -> Result<std::collections::HashSet<String>, ApiError> {
    Ok(sqlx::query_scalar("SELECT u.event FROM unnest($1::text[]) u(event) WHERE NOT EXISTS(SELECT 1 FROM api_provider_event_finalizations f WHERE f.provider='boxd' AND (f.event_id=u.event OR f.provider_execution_id=u.event))")
        .bind(events)
        .fetch_all(pool)
        .await?
        .into_iter()
        .collect())
}
async fn finalized<'e, E: sqlx::Executor<'e, Database = Postgres>>(
    db: E,
    event: &str,
) -> Result<bool, ApiError> {
    Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM api_provider_event_finalizations WHERE provider='boxd' AND (event_id=$1 OR provider_execution_id=$1))").bind(event).fetch_one(db).await?)
}
async fn periods(
    pool: &sqlx::PgPool,
    owner: &str,
    start: i64,
    end: i64,
) -> Result<Vec<Value>, ApiError> {
    Ok(sqlx::query_scalar("SELECT to_jsonb(p) FROM api_cloud_billing_periods p WHERE account_id=$1 AND period_start<$3 AND period_end>$2 ORDER BY period_start,period_id").bind(owner).bind(start).bind(end).fetch_all(pool).await?)
}
fn segments(periods: &[Value], start: i64, end: i64) -> Result<Vec<(i64, i64)>, ApiError> {
    let mut cursor = start;
    let mut result = Vec::new();
    for p in periods {
        let a = number(p, "period_start")?.max(start);
        let b = number(p, "period_end")?.min(end);
        if a != cursor || b <= a || p["currency"] != "USD" {
            return Err(no_period());
        }
        result.push((a, b));
        cursor = b;
    }
    if cursor != end {
        return Err(no_period());
    }
    Ok(result)
}
/// Whose machine this is. Asked for every machine of every pass, so its
/// settings come as a fingerprint (`terms`), never whole (EGRESS-2).
async fn resource(pool: &sqlx::PgPool, machine: &str) -> Result<Option<Value>, ApiError> {
    // A chat deleted before its day settled no longer names its machine; the
    // machine ledger still does, and the chat's tombstone names its account.
    let direct: Option<Value> = sqlx::query_scalar("SELECT COALESCE(
  (SELECT jsonb_build_object('accountId',w.account_id,'kind','workspace','id',w.workspace_id,'createdAt',w.created_at,'config',jsonb_build_object('providerConnectionId',w.request_config->'providerConnectionId'),'terms',md5(w.request_config::text)) FROM api_cloud_workspaces w WHERE w.provider='boxd' AND w.provider_sandbox_id=$1 LIMIT 1),
  (SELECT jsonb_build_object('accountId',b.account_id,'kind','build','id',b.build_id,'createdAt',b.created_at,'config',jsonb_build_object('providerConnectionId',b.settings->'providerConnectionId'),'terms',md5(b.settings::text)) FROM api_cloud_project_builds b WHERE b.provider='boxd' AND b.provider_sandbox_id=$1 LIMIT 1),
  (SELECT jsonb_build_object('accountId',w.account_id,'kind','workspace','id',w.workspace_id,'createdAt',w.created_at,'config',jsonb_build_object('providerConnectionId',w.request_config->'providerConnectionId','asleepSince',w.request_config->'asleepSince'),'terms',md5(w.request_config::text)) FROM zuse_rust_machine_ledger l JOIN api_cloud_workspaces w ON w.workspace_id=l.workspace_id WHERE l.machine_key='id:'||$1 AND w.provider='boxd'))")
        .bind(machine)
        .fetch_one(pool)
        .await?;
    if direct.is_some() {
        return Ok(direct);
    }
    // Account machine image builder and verifier machines are billed to the
    // image's owner like any other machine the account caused.
    let image:Option<Value>=sqlx::query_scalar("SELECT jsonb_build_object('accountId',owner_id,'kind',$2::text,'id',image_id,'createdAt',created_at,'config',jsonb_build_object('providerConnectionId',plan->'providerConnectionId'),'terms',md5(plan::text)) FROM cloud_machine_images WHERE provider='boxd' AND plan IS NOT NULL AND (resources->'provider'->>'builderId'=$1 OR resources->'provider'->>'verifierId'=$1) LIMIT 1")
        .bind(machine).bind(MACHINE_IMAGE).fetch_optional(pool).await.or_else(|e| match &e {
            // Deployments that predate account machine images have no table.
            sqlx::Error::Database(d) if d.code().as_deref() == Some("42P01") => Ok(None),
            _ => Err(e),
        })?;
    if image.is_some() {
        return Ok(image);
    }
    // Old retired machine IDs remain attributed through their durable observation.
    let observation:Option<Value>=sqlx::query_scalar("SELECT observation FROM api_cloud_runtime_observations WHERE provider='boxd' AND provider_sandbox_id=$1").bind(machine).fetch_optional(pool).await?;
    let Some(o) = observation else {
        return Ok(None);
    };
    let (table, id, config) = match o["resourceKind"].as_str() {
        Some("workspace") => ("api_cloud_workspaces", "workspace_id", "request_config"),
        Some("build") => ("api_cloud_project_builds", "build_id", "settings"),
        _ => return Ok(None),
    };
    let result:Option<Value>=sqlx::query_scalar(&format!("SELECT jsonb_build_object('accountId',account_id,'kind',$2::text,'id',{id},'createdAt',created_at,'config',jsonb_build_object('providerConnectionId',{config}->'providerConnectionId'),'terms',md5({config}::text)) FROM {table} WHERE {id}=$1 AND provider='boxd'"))
        .bind(o["resourceId"].as_str()).bind(o["resourceKind"].as_str()).fetch_optional(pool).await?;
    Ok(result.filter(|r| r["accountId"] == o["accountId"]))
}
pub(super) fn deltas(
    p: &Value,
    before: i64,
    charged: i64,
    cost: i64,
) -> Result<Vec<(&'static str, i64)>, ApiError> {
    let included = number(p, "included_provider_cost_micros")? as i128;
    let markup = number(p, "markup_basis_points")? as i128;
    let cap = number(p, "overage_cap_micros")? as i128;
    if [
        included,
        markup,
        cap,
        before as i128,
        charged as i128,
        cost as i128,
    ]
    .iter()
    .any(|v| *v < 0 || *v > MAX as i128)
    {
        return Err(invalid());
    }
    let b = before as i128;
    let a = b + cost as i128;
    let bo = (b - included).max(0);
    let ao = (a - included).max(0);
    let br = bo * (10000 + markup) / 10000;
    let ar = ao * (10000 + markup) / 10000;
    let bc = charged as i128;
    let policy = super::cost_policy(
        p["status"].as_str().ok_or_else(invalid)?,
        included as i64,
        markup as i64,
        cap as i64,
    )?;
    let ac = bc
        + i128::from(
            policy
                .settlement(before, charged, cost)
                .map_err(|_| invalid())?,
        );
    [
        ("included-allowance", a.min(included) - b.min(included)),
        ("overage-provider-cost", ao - bo),
        ("overage-charge", ac - bc),
        ("markup", (ac - ao).max(0) - (bc - bo).max(0)),
        (
            if p["status"] == "manual" {
                "manual-entitlement-credit"
            } else {
                "overshoot-absorbed"
            },
            (ar - ac) - (br - bc),
        ),
    ]
    .into_iter()
    .map(|(k, v)| {
        if v.abs() > MAX as i128 {
            Err(invalid())
        } else {
            Ok((k, v as i64))
        }
    })
    .collect()
}
pub(super) struct UsageIdentity<'a> {
    pub provider: &'a str,
    pub entry: &'a str,
    pub event: &'a str,
    pub execution: &'a str,
    pub machine: Option<&'a str>,
    /// Time the machine was running in this segment. Machine-minute periods
    /// count it times the machine rate; storage and other usage pass `None`
    /// and use no allowance there.
    pub awake_ms: Option<i64>,
    /// Part of `awake_ms` our faults caused: recorded, never billed.
    pub excluded: Option<Excluded<'a>>,
}
/// Awake time in a segment that is not the account's, and why.
#[derive(Clone, Copy, Debug)]
pub(super) struct Excluded<'a> {
    pub awake_ms: i64,
    pub reason: &'a str,
}
/// Exclusion reason: our lifecycle had the computer asleep (paused or
/// archived) for the whole segment, yet it ran.
pub(super) const ASLEEP_IN_LIFECYCLE: &str = "asleep-in-lifecycle";

/// Whether the lifecycle record had workspace `resource` asleep for all of
/// `[start, end)`: created before it, stopped by a completed pause or archive
/// before it, and not resumed until after it. Wakes the record does not show
/// (an archive backup, a sleep that never took) are ours, not the account's.
/// Read the same way as the unsettled estimate, so both agree. A deleted chat
/// has only the sleep it never woke from.
pub(super) async fn asleep_throughout(
    tx: &mut Transaction<'_, Postgres>,
    resource: &Value,
    start: i64,
    end: i64,
) -> Result<bool, ApiError> {
    let created = number(resource, "createdAt")?;
    if created >= start {
        return Ok(false);
    }
    if let Some(at) = resource["config"]["asleepSince"].as_i64() {
        return Ok(at <= start);
    }
    if !crate::db::schema::present_in(
        &mut **tx,
        "SELECT to_regclass('zuse_rust_lifecycle_operations') IS NOT NULL",
    )
    .await?
    {
        return Ok(false);
    }
    let rows: Value = sqlx::query_scalar("SELECT COALESCE(jsonb_agg(jsonb_build_array(x.action,x.phase,x.created_at,x.updated_at,x.provider_effects#>'{timings,paused}')),'[]'::jsonb) FROM (
  (SELECT action,phase,created_at,updated_at,provider_effects FROM zuse_rust_lifecycle_operations WHERE workspace_id=$1 AND updated_at>=$2 AND created_at<$3)
  UNION ALL
  (SELECT action,phase,created_at,updated_at,provider_effects FROM zuse_rust_lifecycle_operations WHERE workspace_id=$1 AND updated_at<$2 ORDER BY updated_at DESC LIMIT 1)
) x")
        .bind(resource["id"].as_str().ok_or_else(invalid)?)
        .bind(start)
        .bind(end)
        .fetch_one(&mut **tx)
        .await?;
    let steps = super::unsettled::steps(&rows);
    Ok(!steps.is_empty() && super::unsettled::awake_ms(created, &steps, start, end) == 0)
}
pub(super) async fn settle_segment(
    tx: &mut Transaction<'_, Postgres>,
    resource: &Value,
    identity: UsageIdentity<'_>,
    p: &Value,
    start: i64,
    end: i64,
    cost: i64,
    vcpu: u32,
    memory: u64,
    now: i64,
) -> Result<(), ApiError> {
    let owner = resource["accountId"].as_str().ok_or_else(invalid)?;
    let kind = resource["kind"].as_str().ok_or_else(invalid)?;
    let id = resource["id"].as_str().ok_or_else(invalid)?;
    let period = p["period_id"].as_str().ok_or_else(invalid)?;
    let payer = super::payer(p)?;
    let entry = identity.entry;
    // Machine-minute periods count the allowance, pay as you go and the cap
    // in credit at the list rate (awake time × machine rate). Periods on
    // original terms count provider cost with markup.
    let plan = super::plans::period_plan(p);
    let rate = zuse_protocol::cloud_billing::plans::machine_rate(
        u32::try_from(memory / 1_048_576).unwrap_or(u32::MAX),
    );
    let excluded = identity
        .excluded
        .zip(identity.awake_ms)
        .map(|(e, ms)| (e, e.awake_ms.clamp(0, ms.max(0))))
        .filter(|(_, ms)| *ms > 0);
    let billed_ms = identity
        .awake_ms
        .map(|ms| ms - excluded.map_or(0, |(_, x)| x));
    let (before, charged, metered) = if plan.is_some() {
        let (used, charged) = super::plans::usage_totals(&mut **tx, period).await?;
        let metered = billed_ms.map_or(0, |ms| {
            super::plans::period_rate(p).machine_time_micros(ms, rate)
        });
        (used, charged, metered)
    } else {
        let (before,charged):(i64,i64)=sqlx::query_as("SELECT COALESCE(SUM(amount_micros) FILTER(WHERE kind='provider-cost'),0)::bigint,COALESCE(SUM(amount_micros) FILTER(WHERE kind='overage-charge'),0)::bigint FROM api_cloud_billing_ledger WHERE period_id=$1").bind(period).fetch_one(&mut **tx).await?;
        (before, charged, cost)
    };
    let deltas = deltas(p, before, charged, metered)?;
    let inserted=sqlx::query("INSERT INTO api_cloud_billing_usage(entry_id,period_id,account_id,resource_kind,resource_id,provider,provider_event_id,provider_execution_id,started_at,ended_at,vcpu_count,memory_mib,provider_cost_micros,status,created_at) VALUES($1,$2,$3,$4,$5,$14,$6,$7,$8,$9,$10,$11,$12,$15,$13) ON CONFLICT DO NOTHING")
        .bind(&entry).bind(period).bind(owner).bind(kind).bind(id).bind(identity.event).bind(identity.execution).bind(start).bind(end).bind(i64::from(vcpu)).bind(i64::try_from(memory/1_048_576).map_err(|_|invalid())?).bind(cost).bind(now).bind(identity.provider).bind(if excluded.is_some() {"corrected"} else {"confirmed"}).execute(&mut **tx).await?.rows_affected();
    if inserted == 0 {
        return Ok(());
    }
    let allocation = if plan.is_some()
        && metered > 0
        && owner.starts_with("organization:")
        && super::member_limits::installed(&mut **tx).await?
    {
        super::turn_attribution::allocate(tx, resource, start, end, billed_ms.unwrap_or(0), metered)
            .await?
    } else {
        Default::default()
    };
    if let Some(machine) = identity.machine {
        let receipt = format!("{}:cost:{start}:{end}:{cost}", identity.execution);
        sqlx::query("INSERT INTO api_provider_usage_events(provider,event_id,type,provider_resource_id,payload,received_at,expires_at) VALUES('boxd',$1,'boxd.usage.cost',$2,$3,$4,$5) ON CONFLICT DO NOTHING")
            .bind(receipt).bind(machine).bind(json!({"machineId":machine,"startedAtMs":start,"endedAtMs":end,"costMicro":cost,"currency":"usd","complete":true})).bind(now).bind(now+90*DAY).execute(&mut **tx).await?;
    }
    sqlx::query("DELETE FROM api_cloud_billing_reservations WHERE period_id=$1 AND resource_kind=$2 AND resource_id=$3").bind(period).bind(kind).bind(id).execute(&mut **tx).await?;
    // Provider cost is always recorded, for margin reporting.
    let machine_time = plan.map(|_| (super::plans::MACHINE_TIME, metered));
    for (k, amount) in std::iter::once(("provider-cost", cost))
        .chain(machine_time)
        .chain(deltas)
    {
        if amount == 0 && k != "provider-cost" && k != super::plans::MACHINE_TIME {
            continue;
        }
        let ledger = if k == "provider-cost" {
            format!("ledger:{entry}")
        } else {
            format!("ledger:{k}:{entry}")
        };
        let metadata = if k == "provider-cost" {
            json!({"provider":identity.provider,"resourceKind":kind,"resourceId":id})
        } else if k == super::plans::MACHINE_TIME {
            let mut metadata = json!({"resourceKind":kind,"resourceId":id,"awakeMs":billed_ms.unwrap_or(0),"machineRate":if identity.awake_ms.is_some() {rate} else {0}});
            if !allocation.is_empty() {
                metadata["memberMicros"] = json!(allocation);
            }
            if let Some((e, ms)) = excluded {
                let original = identity.awake_ms.unwrap_or(0);
                let full = super::plans::period_rate(p).machine_time_micros(original, rate);
                metadata["correction"] = super::corrections::correction_metadata(
                    "settlement",
                    e.reason,
                    original,
                    full,
                    ms,
                    full - metered,
                    now,
                );
            }
            metadata
        } else {
            json!({})
        };
        sqlx::query("INSERT INTO api_cloud_billing_ledger(entry_id,period_id,account_id,kind,amount_micros,source_id,metadata,occurred_at,created_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)")
            .bind(ledger).bind(period).bind(owner).bind(k).bind(amount).bind(&entry).bind(metadata).bind(end).bind(now).execute(&mut **tx).await?;
    }
    export_overage(tx, p, owner, end, now).await?;
    if let Some(payer) = payer {
        let iso = |ms| {
            chrono::DateTime::from_timestamp_millis(ms)
                .map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
                .ok_or_else(invalid)
        };
        let telemetry_id = format!("provider-cost:{entry}");
        let mut metadata = json!({"provider":identity.provider,"resource_kind":kind,"resource_id":id,"billing_period_id":period,"started_at":iso(start)?,"ended_at":iso(end)?,"currency":"USD","measurement":if identity.provider=="boxd" {"completed-provider-estimate"} else {"confirmed"},"billable":"false"});
        if identity.provider == "boxd" {
            metadata["cost_source"] = json!("provider-current-rates");
            metadata["provider_machine_id"] = json!(identity.machine.unwrap_or(""));
        }
        if kind == "snapshot" {
            metadata["cost_source"] = json!("approved-storage-schedule");
            metadata["provider_snapshot_id"] = json!(id);
        }
        let payload = json!({"eventId":telemetry_id,"accountId":owner,"eventName":"zuse_cloud_provider_cost_micros","units":cost,"occurredAtMs":end,"billingProvider":payer,"metadata":metadata});
        sqlx::query("INSERT INTO api_cloud_usage_outbox(event_id,payload,created_at,next_attempt_at) VALUES($1,$2,$3,$3) ON CONFLICT DO NOTHING").bind(telemetry_id).bind(payload).bind(now).execute(&mut **tx).await?;
    }
    if plan.is_some() {
        for (member, micros) in allocation {
            super::member_limits::record(
                tx,
                period,
                super::plans::period_rate(p),
                owner,
                &member,
                micros,
                now,
            )
            .await?;
        }
        super::plans::refresh_hold(tx, period).await?;
    }
    Ok(())
}
/// Queue the period's pay-as-you-go charge not yet sent to the payment
/// provider, if it has one.
pub(super) async fn export_overage(
    tx: &mut Transaction<'_, Postgres>,
    p: &Value,
    owner: &str,
    end: i64,
    now: i64,
) -> Result<(), ApiError> {
    let Some(provider) = super::payer(p)? else {
        return Ok(());
    };
    let period = p["period_id"].as_str().ok_or_else(invalid)?;
    let charged:i64=sqlx::query_scalar("SELECT COALESCE(SUM(amount_micros),0)::bigint FROM api_cloud_billing_ledger WHERE period_id=$1 AND kind='overage-charge'").bind(period).fetch_one(&mut **tx).await?;
    let (exported,count):(i64,i64)=sqlx::query_as("SELECT COALESCE(SUM(amount_cents),0)::bigint,COUNT(*) FROM api_cloud_billing_outbox WHERE period_id=$1").bind(period).fetch_one(&mut **tx).await?;
    let delta = (charged.max(0) + 5000) / 10000 - exported;
    if delta != 0 {
        let key = format!("{period}:{}", count + 1);
        let period_start = number(p, "period_start")?;
        let occurred = (if provider == "stripe" {
            (period_start + 59999) / 60000 * 60000
        } else {
            period_start
        })
        .max(end.min(number(p, "period_end")? - 1000));
        sqlx::query("INSERT INTO api_cloud_billing_outbox(outbox_id,period_id,account_id,provider,amount_cents,idempotency_key,attempt_count,next_attempt_at,created_at,occurred_at) VALUES($1,$2,$3,$4,$5,$6,0,$7,$7,$8)")
            .bind(format!("outbox:{key}")).bind(period).bind(owner).bind(provider).bind(delta).bind(key).bind(now).bind(occurred).execute(&mut **tx).await?;
    }
    Ok(())
}
#[cfg(test)]
mod tests;
