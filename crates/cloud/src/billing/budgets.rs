//! Monthly money budgets for a workspace and its members
//! (`zuse_protocol::budget`, migration 0120), checked when a member starts a
//! turn on a cloud computer.
//!
//! Spend is worked out from what is already recorded in the UTC month: machine
//! time and Zuse-billed models from the billing ledger, other agents' tokens at
//! their published prices from agent usage, and what members' own computers
//! reported. The same request can appear as model usage and as agent usage, so
//! each computer counts the larger of the two.
use crate::{error::ApiError, store::Store};
use sqlx::{PgConnection, Postgres, Transaction};
use std::collections::BTreeMap;
use zuse_protocol::budget::{
    AtLimit, Budget, BudgetRow, BudgetScope, BudgetStatus, BudgetsUpdate, LocalSpend, MAX_MICROS,
    MEMBER_REACHED, MemberBudget, WORKSPACE_REACHED, month,
};

/// Computers one member can report from in a month.
const MAX_DEVICES: i64 = 64;

async fn table(db: &mut PgConnection, name: &str) -> Result<bool, ApiError> {
    Ok(sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
        .bind(name)
        .fetch_one(db)
        .await?)
}

fn at_limit(text: &str) -> AtLimit {
    if text == "pause" {
        AtLimit::Pause
    } else {
        AtLimit::Notify
    }
}
fn at_limit_text(at: AtLimit) -> &'static str {
    match at {
        AtLimit::Pause => "pause",
        AtLimit::Notify => "notify",
    }
}

#[derive(Default)]
struct Policy {
    revision: i64,
    workspace: Option<Budget>,
    members: Vec<MemberBudget>,
}
impl Policy {
    fn any(&self) -> bool {
        self.workspace.is_some() || !self.members.is_empty()
    }
}
async fn policy(db: &mut PgConnection, account: &str) -> Result<Policy, ApiError> {
    let head: Option<(i64, Option<i64>, String)> = sqlx::query_as(
        "SELECT revision,limit_micros,at_limit FROM api_cloud_budgets WHERE account_id=$1",
    )
    .bind(account)
    .fetch_optional(&mut *db)
    .await?;
    let Some((revision, limit, at)) = head else {
        return Ok(Policy::default());
    };
    let rows: Vec<(String, i64, String)> = sqlx::query_as("SELECT membership_id,limit_micros,at_limit FROM api_cloud_member_budgets WHERE account_id=$1 ORDER BY membership_id")
        .bind(account)
        .fetch_all(db)
        .await?;
    Ok(Policy {
        revision,
        workspace: limit.map(|limit_micros| Budget {
            limit_micros,
            at_limit: at_limit(&at),
        }),
        members: rows
            .into_iter()
            .map(|(membership_id, limit_micros, at)| MemberBudget {
                membership_id,
                limit_micros,
                at_limit: at_limit(&at),
            })
            .collect(),
    })
}

#[derive(Default)]
struct Spend {
    total: i64,
    members: BTreeMap<String, i64>,
    /// Some use has no known price.
    partial: bool,
}
impl Spend {
    fn add(&mut self, member: Option<&str>, micros: i64) {
        self.total = self.total.saturating_add(micros);
        if let Some(member) = member {
            let sum = self.members.entry(member.into()).or_default();
            *sum = sum.saturating_add(micros);
        }
    }
}

/// Everything the workspace spent in `now`'s month.
async fn spend(
    db: &mut PgConnection,
    account: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<Spend, ApiError> {
    let (name, start, end) = month(now);
    let mut spend = Spend::default();
    let machine: Vec<(i64, serde_json::Value)> = sqlx::query_as("SELECT amount_micros,metadata FROM api_cloud_billing_ledger WHERE period_id IN (SELECT period_id FROM api_cloud_billing_periods WHERE account_id=$1 AND period_end>$2 AND period_start<$3) AND kind='machine-time' AND occurred_at>=$2 AND occurred_at<$3")
        .bind(account)
        .bind(start)
        .bind(end)
        .fetch_all(&mut *db)
        .await?;
    for (amount, metadata) in machine {
        // A credit lowers the amount but not the recorded shares.
        let shares: Vec<(&str, i64)> = match metadata["memberMicros"].as_object() {
            Some(shares) => shares
                .iter()
                .filter_map(|(member, micros)| Some((member.as_str(), micros.as_i64()?)))
                .collect(),
            None => metadata["membershipId"]
                .as_str()
                .map(|member| vec![(member, amount)])
                .unwrap_or_default(),
        };
        let shared: i64 = shares.iter().map(|(_, micros)| *micros).sum();
        let mut given = 0;
        for (member, micros) in shares {
            let micros = if shared > amount && shared > 0 {
                (i128::from(micros) * i128::from(amount) / i128::from(shared)) as i64
            } else {
                micros
            };
            given += micros;
            spend.add(Some(member), micros);
        }
        spend.add(None, (amount - given).max(0));
    }

    // Zuse-billed models per computer, then the rest of what its agents used.
    let mut models: BTreeMap<String, BTreeMap<Option<String>, i64>> = BTreeMap::new();
    if table(&mut *db, "api_cloud_model_usage").await? {
        let rows: Vec<(String, Option<String>, i64)> = sqlx::query_as("SELECT chat_id,membership_id,COALESCE(SUM(CASE WHEN state='settled' THEN charge_micros ELSE held_micros END),0)::bigint FROM api_cloud_model_usage WHERE account_id=$1 AND (state='settled' OR (state='held' AND expires_at>$4)) AND COALESCE(finished_at,created_at)>=$2 AND COALESCE(finished_at,created_at)<$3 GROUP BY 1,2")
            .bind(account)
            .bind(start)
            .bind(end)
            .bind(now.timestamp_millis())
            .fetch_all(&mut *db)
            .await?;
        for (computer, member, micros) in rows {
            spend.add(member.as_deref(), micros);
            *models
                .entry(computer)
                .or_default()
                .entry(member)
                .or_default() += micros;
        }
    }
    if table(&mut *db, "zuse_cloud_agent_usage_records").await? {
        // Charged to who admission checks: the sender of the turn it ran in,
        // or the computer's creator when no turn is recorded.
        let sender = if super::turn_attribution::installed(&mut *db).await? {
            "(SELECT e.usage_membership_id FROM zuse_rust_task_command_execution e WHERE e.workspace_id=r.workspace_id AND e.usage_membership_id IS NOT NULL AND e.usage_started_at<=r.started_at ORDER BY e.usage_started_at DESC,e.command_id DESC LIMIT 1)"
        } else {
            "NULL"
        };
        let rows: Vec<(String, Option<String>, i64, bool)> = sqlx::query_as(&format!("SELECT w.workspace_id,COALESCE({sender},w.request_config#>>'{{sharingPolicy,creatorMembershipId}}'),LEAST(round(COALESCE(SUM((r.record->>'costUsd')::numeric),0)*1000000),$4)::bigint,bool_or(r.record->>'costUsd' IS NULL) FROM zuse_cloud_agent_usage_records r JOIN api_cloud_workspaces w USING(workspace_id) WHERE w.account_id=$1 AND r.started_at>=$2 AND r.started_at<$3 GROUP BY 1,2"))
            .bind(account)
            .bind(start)
            .bind(end)
            .bind(MAX_MICROS)
            .fetch_all(&mut *db)
            .await?;
        let mut agents: BTreeMap<String, Vec<(Option<String>, i64)>> = BTreeMap::new();
        for (computer, member, micros, unpriced) in rows {
            agents.entry(computer).or_default().push((member, micros));
            spend.partial |= unpriced;
        }
        for (computer, used) in agents {
            let billed = models.remove(&computer).unwrap_or_default();
            let total = |sum: i64, micros: i64| sum.saturating_add(micros);
            let mut left = (used.iter().map(|(_, micros)| *micros).fold(0, total)
                - billed.values().copied().fold(0, total))
            .max(0);
            for (member, micros) in used {
                let own = micros - billed.get(&member).copied().unwrap_or(0);
                let own = own.clamp(0, left);
                left -= own;
                spend.add(member.as_deref(), own);
            }
        }
    }
    let local: Vec<(String, i64)> = sqlx::query_as("SELECT membership_id,LEAST(SUM(spent_micros),$3)::bigint FROM api_cloud_local_spend WHERE account_id=$1 AND month=$2 GROUP BY 1")
        .bind(account)
        .bind(&name)
        .bind(MAX_MICROS)
        .fetch_all(db)
        .await?;
    for (member, micros) in local {
        spend.add(Some(&member), micros);
    }
    Ok(spend)
}

/// The budgets as `membership` sees them: everyone's rows only for someone
/// who may change them.
async fn status(
    db: &mut PgConnection,
    account: &str,
    membership: Option<&str>,
    can_edit: bool,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<BudgetStatus, ApiError> {
    let mut status = BudgetStatus::empty(now);
    status.local = false;
    status.can_edit = can_edit;
    status.membership_id = membership.map(str::to_owned);
    if !table(&mut *db, "api_cloud_budgets").await? {
        status.can_edit = false;
        return Ok(status);
    }
    let policy = policy(&mut *db, account).await?;
    status.revision = policy.revision;
    // Nobody's spend is worked out before someone sets a budget.
    if !policy.any() {
        return Ok(status);
    }
    let mut spend = spend(db, account, now).await?;
    status.partial = spend.partial;
    status.workspace = BudgetRow::new(BudgetScope::Workspace, None, spend.total, policy.workspace);
    for member in &policy.members {
        spend
            .members
            .entry(member.membership_id.clone())
            .or_default();
    }
    if let Some(me) = membership {
        spend.members.entry(me.into()).or_default();
    }
    status.members = spend
        .members
        .into_iter()
        .filter(|(id, _)| can_edit || membership == Some(id))
        .map(|(id, spent)| {
            let budget = policy
                .members
                .iter()
                .find(|member| member.membership_id == id)
                .map(|member| Budget {
                    limit_micros: member.limit_micros,
                    at_limit: member.at_limit,
                });
            BudgetRow::new(BudgetScope::Member, Some(id), spent, budget)
        })
        .collect();
    status.settle(&[]);
    Ok(status)
}

/// Refuse a new turn while the workspace or this member is over a budget that
/// pauses work. A turn already running is never stopped by one.
pub(crate) async fn require(
    tx: &mut Transaction<'_, Postgres>,
    account: &str,
    membership: Option<&str>,
    now: i64,
) -> Result<(), ApiError> {
    if !account.starts_with("organization:") {
        return Ok(());
    }
    let now = chrono::DateTime::from_timestamp_millis(now).unwrap_or_else(chrono::Utc::now);
    match status(&mut **tx, account, membership, false, now)
        .await?
        .blocking()
        .map(|row| row.scope)
    {
        None => Ok(()),
        Some(BudgetScope::Workspace) => Err(ApiError::forbidden(WORKSPACE_REACHED)),
        Some(_) => Err(ApiError::forbidden(MEMBER_REACHED)),
    }
}

impl Store {
    /// Replace a workspace's budgets. Route access already requires an owner,
    /// admin or billing member of that workspace.
    pub async fn set_budgets(
        &self,
        owner: &str,
        actor: &str,
        request: &BudgetsUpdate,
    ) -> Result<(), ApiError> {
        if !owner.starts_with("organization:") {
            return Err(ApiError::bad_request("workspace_scope_required"));
        }
        if !request.valid() {
            return Err(ApiError::bad_request("invalid_budgets"));
        }
        let mut tx = self.pool.begin().await?;
        if !table(&mut tx, "api_cloud_budgets").await? {
            return Err(ApiError::unavailable("budgets_unavailable"));
        }
        // One change at a time, also for the first one.
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,68131))")
            .bind(owner)
            .execute(&mut *tx)
            .await?;
        let revision = policy(&mut tx, owner).await?.revision;
        if revision != request.expected_revision {
            return Err(ApiError::conflict("budgets_changed"));
        }
        sqlx::query("INSERT INTO api_cloud_budgets(account_id,revision,limit_micros,at_limit,updated_by,updated_at) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(account_id) DO UPDATE SET revision=EXCLUDED.revision,limit_micros=EXCLUDED.limit_micros,at_limit=EXCLUDED.at_limit,updated_by=EXCLUDED.updated_by,updated_at=EXCLUDED.updated_at")
            .bind(owner)
            .bind(revision + 1)
            .bind(request.workspace.map(|budget| budget.limit_micros))
            .bind(at_limit_text(request.workspace.map(|b| b.at_limit).unwrap_or_default()))
            .bind(actor)
            .bind(chrono::Utc::now().timestamp_millis())
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM api_cloud_member_budgets WHERE account_id=$1")
            .bind(owner)
            .execute(&mut *tx)
            .await?;
        for member in &request.members {
            sqlx::query("INSERT INTO api_cloud_member_budgets(account_id,membership_id,limit_micros,at_limit) VALUES($1,$2,$3,$4)")
                .bind(owner)
                .bind(&member.membership_id)
                .bind(member.limit_micros)
                .bind(at_limit_text(member.at_limit))
                .execute(&mut *tx)
                .await?;
        }
        // AUDIT LOG CALL SITE: every budget change passes here once, inside
        // its transaction. Record `actor`, `owner` and `request` here.
        tx.commit().await?;
        Ok(())
    }

    pub async fn budgets(
        &self,
        owner: &str,
        membership: Option<&str>,
        can_edit: bool,
    ) -> Result<BudgetStatus, ApiError> {
        if !owner.starts_with("organization:") {
            return Err(ApiError::bad_request("workspace_scope_required"));
        }
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *tx)
            .await?;
        let status = status(&mut tx, owner, membership, can_edit, chrono::Utc::now()).await?;
        tx.commit().await?;
        Ok(status)
    }
    /// Take a computer's own estimate for this month, only while a budget
    /// uses it. It can rise but never fall, so it can't be taken back.
    pub async fn report_local_spend(
        &self,
        owner: &str,
        membership: &str,
        report: &LocalSpend,
    ) -> Result<(), ApiError> {
        if !(1..=256).contains(&report.device_id.len())
            || !(0..=MAX_MICROS).contains(&report.spent_micros)
        {
            return Err(ApiError::bad_request("invalid_budgets"));
        }
        let now = chrono::Utc::now();
        // A report that crossed midnight belongs to a month already closed.
        if month(now).0 != report.month {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        if !table(&mut tx, "api_cloud_budgets").await? || !policy(&mut tx, owner).await?.any() {
            return Ok(());
        }
        let known: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM api_cloud_local_spend WHERE account_id=$1 AND month=$2 AND membership_id=$3 AND device_id<>$4")
            .bind(owner)
            .bind(&report.month)
            .bind(membership)
            .bind(&report.device_id)
            .fetch_one(&mut *tx)
            .await?;
        if known >= MAX_DEVICES {
            return Err(ApiError::bad_request("invalid_budgets"));
        }
        sqlx::query("INSERT INTO api_cloud_local_spend(account_id,membership_id,month,device_id,spent_micros,updated_at) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(account_id,month,membership_id,device_id) DO UPDATE SET spent_micros=GREATEST(api_cloud_local_spend.spent_micros,EXCLUDED.spent_micros),updated_at=EXCLUDED.updated_at")
            .bind(owner)
            .bind(membership)
            .bind(&report.month)
            .bind(&report.device_id)
            .bind(report.spent_micros)
            .bind(now.timestamp_millis())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
}

#[cfg(test)]
mod pg_tests;
