//! Daily compute-cost anomaly check over each provider's own usage report.
//!
//! Runs once per closed UTC day (two hours after it ends, so the report is
//! complete) on the same schedule table as the machine pass. It reads the
//! provider report directly rather than `api_cloud_billing_usage`, so it works
//! whether or not billing settlement is enabled in an environment. Only
//! machines this environment owns (see the module docs) are considered.
//!
//! Besides running time it flags provider standby (memory resident and
//! billed, which settlement never bills anyone for) and, where our own meter
//! exists (Boxd billing settlement), drift between the provider's running
//! time and the machine time we metered for the same day. Alerts only: it
//! never acts on a machine.
use super::*;
use std::collections::BTreeMap;

const DAY: i64 = 86_400_000;
/// A closed day's report is read this long after the day ends.
const REPORT_DELAY_MS: i64 = 2 * 60 * 60_000;
/// Running at least this long in one day is flagged even with activity.
const ALL_DAY_SECONDS: u64 = 22 * 60 * 60;
const TRAILING_DAYS: i64 = 7;

/// The closed UTC day `[start, end)` whose report is read at `now`.
pub(super) fn report_day(now: i64) -> (i64, i64) {
    let end = now.saturating_sub(REPORT_DELAY_MS).div_euclid(DAY) * DAY;
    (end - DAY, end)
}
/// When the next day's report is due.
pub(super) fn next_report_at(now: i64) -> i64 {
    report_day(now).1 + DAY + REPORT_DELAY_MS
}

/// One owned machine's usage for the day, with its attribution.
#[derive(Clone, Debug)]
pub struct MachineDay {
    pub machine_id: String,
    pub running_seconds: u64,
    pub standby_seconds: u64,
    pub cost_micros: i64,
    pub account: Option<String>,
    /// The latest recorded user activity on its workspace, if any.
    pub last_activity_at: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Finding {
    /// Awake for hours in a day with no activity since before it began.
    AwakeWithoutActivity {
        machine_id: String,
        running_seconds: u64,
    },
    /// Awake nearly the whole day, activity or not.
    AwakeAllDay {
        machine_id: String,
        running_seconds: u64,
    },
    /// Kept in provider standby (memory resident and billed) for hours.
    Standby {
        machine_id: String,
        standby_seconds: u64,
    },
    /// The provider's running time and our metered machine time for the same
    /// day disagree on one machine (`metered_seconds` 0: never metered).
    MeterDrift {
        machine_id: String,
        provider_seconds: u64,
        metered_seconds: u64,
    },
    /// ... or over all owned machines together.
    MeterDriftTotal {
        machines: usize,
        provider_seconds: u64,
        metered_seconds: u64,
    },
    /// An account's day cost far above its trailing daily average.
    Spike {
        account: String,
        cost_micros: i64,
        trailing_average_micros: i64,
    },
}

/// Pure evaluation of one day. `trailing` is each account's total cost over
/// the previous seven days.
pub fn evaluate(
    day_start: i64,
    today: &[MachineDay],
    trailing: &BTreeMap<String, i64>,
    config: &Config,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    let awake_seconds = u64::try_from(config.awake_alert_ms / 1000).unwrap_or(u64::MAX);
    let standby_seconds = u64::try_from(config.standby_alert_ms / 1000).unwrap_or(u64::MAX);
    let mut accounts: BTreeMap<&str, i64> = BTreeMap::new();
    for machine in today {
        if machine.standby_seconds >= standby_seconds {
            findings.push(Finding::Standby {
                machine_id: machine.machine_id.clone(),
                standby_seconds: machine.standby_seconds,
            });
        }
        if machine.running_seconds >= ALL_DAY_SECONDS {
            findings.push(Finding::AwakeAllDay {
                machine_id: machine.machine_id.clone(),
                running_seconds: machine.running_seconds,
            });
        } else if machine.running_seconds >= awake_seconds
            && machine.last_activity_at.is_none_or(|at| at < day_start)
        {
            findings.push(Finding::AwakeWithoutActivity {
                machine_id: machine.machine_id.clone(),
                running_seconds: machine.running_seconds,
            });
        }
        if let Some(account) = &machine.account {
            *accounts.entry(account).or_default() += machine.cost_micros;
        }
    }
    for (account, cost) in accounts {
        let average = trailing.get(account).copied().unwrap_or(0) / TRAILING_DAYS;
        if cost >= config.spike_floor_micros && cost > average.saturating_mul(config.spike_factor) {
            findings.push(Finding::Spike {
                account: account.to_owned(),
                cost_micros: cost,
                trailing_average_micros: average,
            });
        }
    }
    findings
}

/// What our meter recorded for one machine over a day: `Some(seconds)` of
/// metered machine time, or `None` when it settled the machine on terms that
/// carry no machine time (provider cost only), which cannot be compared.
pub type Metered = Option<u64>;

/// Pure comparison of one day's provider running time per owned machine with
/// our meter for the same day. A machine missing from `meter` was never
/// metered (0 s); one metered but missing from `provider` ran 0 s there.
pub fn drift(
    provider: &[(String, u64)],
    meter: &BTreeMap<String, Metered>,
    config: &Config,
) -> Vec<Finding> {
    let tolerance = u64::try_from(config.drift_alert_ms / 1000).unwrap_or(u64::MAX);
    let total_tolerance = u64::try_from(config.drift_total_alert_ms / 1000).unwrap_or(u64::MAX);
    let mut ran: BTreeMap<&str, u64> = BTreeMap::new();
    for (machine, seconds) in provider {
        *ran.entry(machine).or_default() += seconds;
    }
    for machine in meter.keys() {
        ran.entry(machine).or_default();
    }
    let mut findings = Vec::new();
    let (mut machines, mut provider_total, mut metered_total) = (0usize, 0u64, 0u64);
    for (machine, provider_seconds) in ran {
        let metered_seconds = match meter.get(machine) {
            None => 0,
            Some(Some(seconds)) => *seconds,
            Some(None) => continue,
        };
        machines += 1;
        provider_total += provider_seconds;
        metered_total += metered_seconds;
        if provider_seconds.abs_diff(metered_seconds) > tolerance {
            findings.push(Finding::MeterDrift {
                machine_id: machine.to_owned(),
                provider_seconds,
                metered_seconds,
            });
        }
    }
    if provider_total.abs_diff(metered_total) > total_tolerance {
        findings.push(Finding::MeterDriftTotal {
            machines,
            provider_seconds: provider_total,
            metered_seconds: metered_total,
        });
    }
    findings
}

/// Machine time our meter settled per machine over `[$2, $3)` for provider
/// `$1`: every settled usage segment of the window, its machine from the
/// settlement window event, and the awake time its `machine-time` ledger row
/// metered before any correction (a credit is our own decision, not a gap in
/// the meter). A segment without a `machine-time` row (original-terms period)
/// makes the machine incomparable.
const METER: &str = "SELECT e.provider_resource_id, bool_and(l.entry_id IS NOT NULL), COALESCE(SUM(COALESCE((l.metadata#>>'{correction,originalAwakeMs}')::bigint,(l.metadata->>'awakeMs')::bigint,0)),0)::bigint FROM api_cloud_billing_usage u JOIN api_provider_usage_events e ON e.provider=u.provider AND e.event_id=u.provider_execution_id LEFT JOIN api_cloud_billing_ledger l ON l.entry_id='ledger:machine-time:'||u.entry_id AND l.kind='machine-time' WHERE u.provider=$1 AND u.started_at>=$2 AND u.ended_at<=$3 AND e.provider_resource_id IS NOT NULL GROUP BY e.provider_resource_id";

/// One cost check's outcome, saved on the schedule row.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CostReport {
    pub day_start: i64,
    pub machines: usize,
    pub findings: usize,
    pub errors: Vec<String>,
}

impl Facts {
    /// Whether this environment owns the machine (never true for foreign ones).
    pub(super) fn owned(&self) -> bool {
        self.workspace.is_some()
            || self.infrastructure.is_some()
            || self.in_flight.is_some()
            || self.builder.is_some()
            || self.owner.is_some()
    }
}

impl RuntimeControl {
    /// The daily cost check when due. `Ok(None)`: disabled, not installed,
    /// not due or held by another worker.
    pub async fn cost_anomalies_once(
        &self,
        registry: &Registry,
        config: &Config,
        now: i64,
    ) -> Result<Option<CostReport>, ApiError> {
        if config.mode == Mode::Off
            || !crate::db::schema::present(&self.pool, SCHEDULE_PRESENT).await?
        {
            return Ok(None);
        }
        let Some(token) = self.claim_reconciliation(COST_TASK, now).await? else {
            return Ok(None);
        };
        match self.check_costs(registry, config, now).await {
            Ok(report) => {
                self.finish_reconciliation(
                    COST_TASK,
                    &token,
                    next_report_at(now),
                    serde_json::to_value(&report).ok(),
                    clock(),
                )
                .await?;
                Ok(Some(report))
            }
            Err(error) => {
                let retry = clock().max(now).saturating_add(60 * 60_000);
                self.finish_reconciliation(COST_TASK, &token, retry, None, clock())
                    .await?;
                Err(error)
            }
        }
    }

    async fn check_costs(
        &self,
        registry: &Registry,
        config: &Config,
        now: i64,
    ) -> Result<CostReport, ApiError> {
        let (start, end) = report_day(now);
        let mut report = CostReport {
            day_start: start,
            ..CostReport::default()
        };
        for swept in self.resolver(registry).sweep() {
            let (id, provider) = (swept.provider, swept.adapter);
            let usage = |from, to| {
                let provider = provider.clone();
                async move { tokio::time::timeout(LIST_TIMEOUT, provider.usage_report(from, to)).await }
            };
            let today = match usage(start, end).await {
                Ok(Ok(Some(rows))) => rows,
                Ok(Ok(None)) => continue,
                _ => {
                    tracing::warn!(provider = id.as_str(), "Provider usage report deferred");
                    report.errors.push(format!("{}:usage", id.as_str()));
                    continue;
                }
            };
            let trailing = match usage(start - TRAILING_DAYS * DAY, start).await {
                Ok(Ok(Some(rows))) => rows,
                _ => {
                    report
                        .errors
                        .push(format!("{}:trailing-usage", id.as_str()));
                    Vec::new()
                }
            };
            // Our meter only exists for Boxd. It compares the day before the
            // report day: settlement retries a closed day for a while, so
            // the report day may not be settled yet two hours after it ends.
            let meter_day = (start - DAY, start);
            let metered = if id == ProviderId::Boxd
                && config
                    .meter_since_ms
                    .is_some_and(|since| since <= meter_day.0)
            {
                match usage(meter_day.0, meter_day.1).await {
                    Ok(Ok(Some(rows))) => Some(rows),
                    Ok(Ok(None)) => None,
                    _ => {
                        report.errors.push(format!("{}:meter-usage", id.as_str()));
                        None
                    }
                }
            } else {
                None
            };
            let mut ids: Vec<String> = today
                .iter()
                .chain(&trailing)
                .chain(metered.iter().flatten())
                .map(|row| row.machine_id.clone())
                .collect();
            ids.sort();
            ids.dedup();
            let pairs: Vec<(String, String)> =
                ids.iter().map(|id| (id.clone(), String::new())).collect();
            let facts: HashMap<String, Facts> = ids
                .iter()
                .cloned()
                .zip(self.machine_facts(id, &pairs, config, now).await?)
                .collect();
            let owned = |machine: &str| facts.get(machine).filter(|f| f.owned());
            let days: Vec<MachineDay> = today
                .iter()
                .filter_map(|row| {
                    let facts = owned(&row.machine_id)?;
                    let attribution = facts.attribution();
                    Some(MachineDay {
                        machine_id: row.machine_id.clone(),
                        running_seconds: row.running_seconds,
                        standby_seconds: row.standby_seconds,
                        cost_micros: row.cost_micros,
                        account: attribution.as_ref().and_then(|a| a.1.clone()),
                        last_activity_at: attribution.and_then(|a| a.2),
                    })
                })
                .collect();
            let mut previous: BTreeMap<String, i64> = BTreeMap::new();
            for row in &trailing {
                if let Some(account) = owned(&row.machine_id)
                    .and_then(Facts::attribution)
                    .and_then(|a| a.1)
                {
                    *previous.entry(account).or_default() += row.cost_micros;
                }
            }
            report.machines += days.len();
            let day = chrono::DateTime::from_timestamp_millis(start)
                .map(|at| at.format("%Y-%m-%d").to_string())
                .unwrap_or_default();
            let mut findings: Vec<(String, Finding)> = evaluate(start, &days, &previous, config)
                .into_iter()
                .map(|finding| (day.clone(), finding))
                .collect();
            if let Some(rows) = metered {
                let ran: Vec<(String, u64)> = rows
                    .into_iter()
                    .filter(|row| owned(&row.machine_id).is_some())
                    .map(|row| (row.machine_id, row.running_seconds))
                    .collect();
                let meter = self.meter(id, meter_day.0, meter_day.1).await?;
                let label = chrono::DateTime::from_timestamp_millis(meter_day.0)
                    .map(|at| at.format("%Y-%m-%d").to_string())
                    .unwrap_or_default();
                findings.extend(
                    drift(&ran, &meter, config)
                        .into_iter()
                        .map(|finding| (label.clone(), finding)),
                );
            }
            for (day, finding) in findings {
                report.findings += 1;
                let (kind, subject, summary, details) = match &finding {
                    Finding::AwakeWithoutActivity {
                        machine_id,
                        running_seconds,
                    } => (
                        "cost:awake-without-activity",
                        format!("{}:{machine_id}:{day}", id.as_str()),
                        format!(
                            "{} machine {machine_id} ran {:.1} h on {day} with no activity",
                            id.as_str(),
                            *running_seconds as f64 / 3600.0
                        ),
                        json!({"runningSeconds":running_seconds,"day":day}),
                    ),
                    Finding::AwakeAllDay {
                        machine_id,
                        running_seconds,
                    } => (
                        "cost:awake-all-day",
                        format!("{}:{machine_id}:{day}", id.as_str()),
                        format!(
                            "{} machine {machine_id} ran {:.1} h on {day}",
                            id.as_str(),
                            *running_seconds as f64 / 3600.0
                        ),
                        json!({"runningSeconds":running_seconds,"day":day}),
                    ),
                    Finding::Standby {
                        machine_id,
                        standby_seconds,
                    } => (
                        "cost:standby",
                        format!("{}:{machine_id}:{day}", id.as_str()),
                        format!(
                            "{} machine {machine_id} sat {:.1} h in standby (memory billed) on {day}",
                            id.as_str(),
                            *standby_seconds as f64 / 3600.0
                        ),
                        json!({"standbySeconds":standby_seconds,"day":day}),
                    ),
                    Finding::MeterDrift {
                        machine_id,
                        provider_seconds,
                        metered_seconds,
                    } => (
                        "cost:meter-drift",
                        format!("{}:{machine_id}:{day}", id.as_str()),
                        format!(
                            "{} machine {machine_id} ran {:.1} h on {day} but we metered {:.1} h",
                            id.as_str(),
                            *provider_seconds as f64 / 3600.0,
                            *metered_seconds as f64 / 3600.0
                        ),
                        json!({"providerSeconds":provider_seconds,"meteredSeconds":metered_seconds,"day":day}),
                    ),
                    Finding::MeterDriftTotal {
                        machines,
                        provider_seconds,
                        metered_seconds,
                    } => (
                        "cost:meter-drift-total",
                        format!("{}:{day}", id.as_str()),
                        format!(
                            "{} machines ran {:.1} h on {day} but we metered {:.1} h ({machines} machines)",
                            id.as_str(),
                            *provider_seconds as f64 / 3600.0,
                            *metered_seconds as f64 / 3600.0
                        ),
                        json!({"providerSeconds":provider_seconds,"meteredSeconds":metered_seconds,"machines":machines,"day":day}),
                    ),
                    Finding::Spike {
                        account,
                        cost_micros,
                        trailing_average_micros,
                    } => (
                        "cost:account-spike",
                        format!("{}:{account}:{day}", id.as_str()),
                        format!(
                            "Account {account} spent ${:.2} on {} compute on {day} (7-day daily average ${:.2})",
                            *cost_micros as f64 / 1e6,
                            id.as_str(),
                            *trailing_average_micros as f64 / 1e6
                        ),
                        json!({"costMicros":cost_micros,"trailingAverageMicros":trailing_average_micros,"day":day}),
                    ),
                };
                self.record_alert(kind, &subject, &summary, details, now)
                    .await?;
            }
        }
        self.check_customers_without_a_chat(now).await?;
        tracing::info!(
            day_start = report.day_start,
            machines = report.machines,
            findings = report.findings,
            "Compute cost check finished"
        );
        Ok(report)
    }

    /// Flags accounts that have had a plan for a day and never started a chat:
    /// something stopped them, and nothing else would say so.
    async fn check_customers_without_a_chat(&self, now: i64) -> Result<(), ApiError> {
        const KIND: &str = "customer:no-chat";
        let waiting: Vec<(String, i64)> = sqlx::query_as("SELECT p.account_id,min(p.period_start) FROM api_cloud_billing_periods p WHERE p.account_id IN (SELECT account_id FROM api_cloud_billing_periods WHERE status='active' AND period_end>$1) AND NOT EXISTS(SELECT 1 FROM api_cloud_workspaces w WHERE w.account_id=p.account_id) GROUP BY p.account_id HAVING min(p.period_start)<=$1-$2")
            .bind(now).bind(DAY).fetch_all(&self.pool).await?;
        for (account, since) in &waiting {
            // Enough to find it, not the whole id.
            let ending = account
                .get(account.len().saturating_sub(8)..)
                .unwrap_or(account);
            let days = (now - since) / DAY;
            self.record_alert(
                KIND,
                account,
                &format!("account ending {ending} has had a plan for {days} days and never started a cloud chat"),
                json!({"since":since}),
                now,
            )
            .await?;
        }
        let accounts: Vec<&str> = waiting
            .iter()
            .map(|(account, _)| account.as_str())
            .collect();
        sqlx::query("UPDATE zuse_rust_operator_alerts SET resolved_at=$3 WHERE kind=$1 AND resolved_at IS NULL AND NOT (subject = ANY($2))")
            .bind(KIND).bind(&accounts).bind(now).execute(&self.pool).await?;
        Ok(())
    }

    /// Our meter for one provider and window, per machine (see [`METER`]).
    async fn meter(
        &self,
        provider: ProviderId,
        start: i64,
        end: i64,
    ) -> Result<BTreeMap<String, Metered>, ApiError> {
        let rows: Vec<(String, bool, i64)> = sqlx::query_as(METER)
            .bind(provider.as_str())
            .bind(start)
            .bind(end)
            .fetch_all(&self.pool)
            .await?;
        Ok(rows
            .into_iter()
            .map(|(machine, comparable, ms)| {
                let seconds = u64::try_from(ms.max(0) + 500).unwrap_or(0) / 1000;
                (machine, comparable.then_some(seconds))
            })
            .collect())
    }
}
