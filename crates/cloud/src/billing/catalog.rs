//! Ledger-backed administration; reads never create periods, reconcile usage or emit charges.
use super::{invalid, number};
use crate::{error::ApiError, store::Store};
use serde_json::Value;
use sqlx::{PgPool, Postgres, Row, Transaction};
use std::sync::Arc;
use zuse_protocol::cloud_billing::*;
const MAX_SAFE: i64 = 9_007_199_254_740_991;

/// Dedicated writer connection; the catalog pool stays read-only.
#[derive(Clone)]
pub struct BillingControl {
    pub(super) pool: PgPool,
    pub(super) effects_pool: PgPool,
    pub(super) meter_exports: Option<Arc<super::MeterExportConfig>>,
    pub(super) accounts: crate::access_policy::Accounts,
    pub(super) payments: Option<Arc<super::PaymentProviders>>,
    pub(super) native: Option<Arc<super::native::NativeBilling>>,
    pub(super) follow_ups: Option<Arc<super::native::FollowUps>>,
    pub(super) cutover_master: Option<Arc<crate::crypto::MasterKey>>,
    pub(super) cutover_github: Option<(
        Arc<crate::github::native::NativeGithub>,
        crate::access::Access,
    )>,
    /// Credit per provider-cost micro of credit-model usage, in basis points;
    /// `None` when its setting is invalid, which refuses model requests.
    pub(super) model_usage_rate: Option<i64>,
}
impl BillingControl {
    pub fn from_pool(pool: PgPool, accounts: impl Into<crate::access_policy::Accounts>) -> Self {
        Self {
            effects_pool: pool.clone(),
            meter_exports: None,
            pool,
            payments: None,
            native: None,
            cutover_master: None,
            cutover_github: None,
            follow_ups: None,
            accounts: accounts.into(),
            model_usage_rate: super::model_usage::rate_from_lookup(|name| std::env::var(name).ok()),
        }
    }
    /// Price credit-model usage at `basis_points` of provider cost.
    pub fn with_model_usage_rate(mut self, basis_points: i64) -> Self {
        self.model_usage_rate = Some(basis_points);
        self
    }
    /// Billing on separate control and receipt pools. Receipts must commit
    /// while the control transaction keeps its ownership fence, so a separate
    /// receipt pool keeps waiters on that fence from taking every connection.
    pub fn from_pools(
        pool: PgPool,
        effects_pool: PgPool,
        accounts: impl Into<crate::access_policy::Accounts>,
    ) -> Self {
        let mut control = Self::from_pool(pool, accounts);
        control.effects_pool = effects_pool;
        control
    }
    pub(super) async fn owned_transaction(
        &self,
        owner: &str,
    ) -> Result<Transaction<'_, Postgres>, ApiError> {
        if !self.accounts.contains(owner) {
            return Err(ApiError::forbidden("cloud_billing_writes_disabled"));
        }
        let mut tx = self.pool.begin().await?;
        crate::access_policy::claim_rust_owner(
            &mut tx,
            &self.accounts,
            owner,
            &["billing", "billing-export"],
            chrono::Utc::now().timestamp_millis(),
        )
        .await?;
        // Independent from workspace lifecycle ownership. Handoff must take this row's exclusive lock.
        let backend:Option<String>=sqlx::query_scalar("SELECT backend FROM zuse_rust_control_owners WHERE resource_kind='billing' AND resource_id=$1 FOR SHARE").bind(owner).fetch_optional(&mut *tx).await?;
        if backend.as_deref() != Some("rust") {
            return Err(ApiError::conflict("cloud_billing_owner_not_rust"));
        }
        Ok(tx)
    }
    async fn set_cap(
        &self,
        owner: &str,
        request: BillingCapRequest,
        now: i64,
    ) -> Result<(), ApiError> {
        if !(0..=MAX_SAFE).contains(&request.overage_cap_micros)
            || request.idempotency_key.is_empty()
            || request.idempotency_key.len() > 1024
        {
            return Err(ApiError::bad_request("invalid_billing_cap"));
        }
        // Embedded billing has no metered pay as you go: its periods stop at
        // the allowance, so there is no cap to raise.
        if self.has_native_enrollment(owner).await? {
            return Err(ApiError::conflict("billing_cap_unavailable"));
        }
        let mut tx = self.owned_transaction(owner).await?;
        // Serialize cap edits with subscription renewal, which carries this cap forward.
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,68130))")
            .bind(owner)
            .execute(&mut *tx)
            .await?;
        let p = period(&mut tx, owner, now, true).await?;
        let id = p["period_id"].as_str().ok_or_else(invalid)?;
        let prior:Option<i64>=sqlx::query_scalar("SELECT overage_cap_micros FROM api_cloud_billing_cap_commands WHERE period_id=$1 AND idempotency_key=$2").bind(id).bind(&request.idempotency_key).fetch_optional(&mut *tx).await?;
        if let Some(prior) = prior {
            if prior != request.overage_cap_micros {
                return Err(ApiError::conflict("billing_cap_idempotency_conflict"));
            }
        } else {
            let incurred:i64=sqlx::query_scalar("SELECT COALESCE(SUM(amount_micros),0)::bigint FROM api_cloud_billing_ledger WHERE period_id=$1 AND kind='overage-charge'").bind(id).fetch_one(&mut *tx).await?;
            if request.overage_cap_micros < incurred {
                return Err(ApiError::conflict("billing_cap_below_incurred"));
            }
            sqlx::query("INSERT INTO api_cloud_billing_cap_commands(period_id,idempotency_key,overage_cap_micros,created_at) VALUES($1,$2,$3,$4)").bind(id).bind(&request.idempotency_key).bind(request.overage_cap_micros).bind(now).execute(&mut *tx).await?;
            sqlx::query("UPDATE api_cloud_billing_periods SET overage_cap_micros=$2,updated_at=$3 WHERE period_id=$1").bind(id).bind(request.overage_cap_micros).bind(now).execute(&mut *tx).await?;
        }
        // Raising the cap clears a cap hold; lowering it below usage sets one.
        super::plans::refresh_hold(&mut tx, id).await?;
        tx.commit().await?;
        Ok(())
    }
}
async fn period(
    tx: &mut Transaction<'_, Postgres>,
    owner: &str,
    now: i64,
    lock: bool,
) -> Result<Value, ApiError> {
    let sql = if lock {
        "SELECT to_jsonb(p) FROM api_cloud_billing_periods p WHERE account_id=$1 AND period_start<=$2 AND period_end>$2 ORDER BY period_start DESC LIMIT 1 FOR UPDATE"
    } else {
        "SELECT to_jsonb(p) FROM api_cloud_billing_periods p WHERE account_id=$1 AND period_start<=$2 AND period_end>$2 ORDER BY period_start DESC LIMIT 1"
    };
    sqlx::query_scalar(sql)
        .bind(owner)
        .bind(now)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or_else(|| ApiError::conflict("cloud_billing_subscription_required"))
}
fn safe(value: i128) -> Result<i64, ApiError> {
    if value.abs() > i128::from(MAX_SAFE) {
        Err(invalid())
    } else {
        Ok(value as i64)
    }
}
impl Store {
    pub fn with_billing_control(mut self, control: BillingControl) -> Self {
        self.billing = Some(Arc::new(control));
        self
    }
    pub fn billing_writes_enabled(&self) -> bool {
        self.billing.is_some()
    }
    pub async fn billing_set_cap(
        &self,
        owner: &str,
        request: BillingCapRequest,
        now: i64,
    ) -> Result<BillingSummary, ApiError> {
        self.billing
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("cloud_billing_writes_disabled"))?
            .set_cap(owner, request, now)
            .await?;
        self.billing_summary(owner, now).await
    }
    pub async fn billing_summary(&self, owner: &str, now: i64) -> Result<BillingSummary, ApiError> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *tx)
            .await?;
        let p = period(&mut tx, owner, now, false).await?;
        let id = p["period_id"].as_str().ok_or_else(invalid)?;
        let row=sqlx::query("SELECT (SELECT COALESCE(SUM(amount_micros),0)::bigint FROM api_cloud_billing_ledger WHERE period_id=$1 AND kind='provider-cost') AS confirmed,(SELECT COALESCE(SUM(amount_micros),0)::bigint FROM api_cloud_billing_ledger WHERE period_id=$1 AND kind='overage-charge') AS charged,(SELECT COALESCE(SUM(provider_cost_micros),0)::bigint FROM api_cloud_billing_reservations WHERE period_id=$1 AND expires_at>$2) AS reserved,(SELECT COALESCE(SUM(provider_cost_micros),0)::bigint FROM api_cloud_billing_usage WHERE period_id=$1 AND resource_kind='snapshot') AS storage, EXISTS(SELECT 1 FROM api_cloud_billing_usage WHERE period_id=$1 AND status='provisional') OR EXISTS(SELECT 1 FROM api_cloud_billing_reservations WHERE period_id=$1 AND expires_at>$2) AS provisional,(SELECT MAX(created_at) FROM api_cloud_billing_usage WHERE period_id=$1 AND status IN ('confirmed','corrected')) AS provider_at,(SELECT MAX(created_at) FROM api_cloud_billing_meter_reconciliations WHERE period_id=$1 AND provider=$3) AS billing_at").bind(id).bind(now).bind(p["billing_provider"].as_str().unwrap_or("polar")).fetch_one(&mut *tx).await?;
        let totals = (
            row.try_get::<i64, _>("confirmed")?,
            row.try_get::<i64, _>("charged")?,
            row.try_get::<i64, _>("reserved")?,
        );
        let mut result = summary(&p, totals)?;
        result.storage_cost_micros = safe(i128::from(row.try_get::<i64, _>("storage")?))?;
        if super::plans::period_plan(&p).is_some() {
            let (used, charged) = super::plans::usage_totals(&mut *tx, id).await?;
            plan_summary(&mut result, &p, used, charged)?;
            let models: i64 = sqlx::query_scalar("SELECT COALESCE(SUM(amount_micros),0)::bigint FROM api_cloud_billing_ledger WHERE period_id=$1 AND kind=$2")
                .bind(id)
                .bind(super::model_usage::MODEL_USAGE)
                .fetch_one(&mut *tx)
                .await?;
            if let Some(plan) = result.plan.as_mut() {
                plan.model_usage_micros = models.max(0);
                plan.machine_usage_micros = (used - models).max(0);
            }
        }
        // Billing settles whole days; until a day settles, its time is estimated.
        let unsettled = super::unsettled::unsettled(&mut tx, &p, None, now).await?;
        result.usage_provisional = row.try_get("provisional")?;
        result.last_provider_reconciled_at = row.try_get("provider_at")?;
        result.last_billing_reconciled_at = row.try_get("billing_at")?;
        if p["billing_provider"].as_str().unwrap_or("polar") == "polar" {
            result.last_polar_reconciled_at = result.last_billing_reconciled_at;
        }
        tx.commit().await?;
        // A negotiated agreement names the plan; its minutes are on the period.
        if let Some(control) = self.billing.as_ref() {
            if let Some(terms) = control.workspace_agreement(owner, now).await? {
                if let Some(plan) = result
                    .plan
                    .as_mut()
                    .filter(|plan| plan.plan_id == plans::PlanId::Agreement)
                {
                    plan.plan_name = terms.name.clone();
                }
                result.agreement = Some(terms);
            }
        }
        if let (Some(plan), Some(unsettled)) = (result.plan.as_mut(), unsettled) {
            plan.estimated_machine_minutes = unsettled.minutes();
            plan.settled_through = unsettled.settled_through;
        }
        Ok(result)
    }
    pub async fn billing_usage(
        &self,
        owner: &str,
        cursor: Option<&str>,
        limit: usize,
        now: i64,
    ) -> Result<BillingUsagePage, ApiError> {
        if cursor.is_some_and(|v| v.is_empty() || v.len() > 4096) {
            return Err(ApiError::bad_request("invalid_billing_cursor"));
        }
        let limit = limit.clamp(1, 100);
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *tx)
            .await?;
        let p = period(&mut tx, owner, now, false).await?;
        let rows:Vec<Value>=sqlx::query_scalar("SELECT to_jsonb(items)||jsonb_build_object('creator_user_id',w.request_config#>>'{sharingPolicy,creatorSubject}','creator_membership_id',w.request_config#>>'{sharingPolicy,creatorMembershipId}') FROM (SELECT u.entry_id,u.resource_kind,u.resource_id,u.provider,u.provider_execution_id,u.started_at,u.ended_at,u.vcpu_count,u.memory_mib,u.provider_cost_micros,u.status,(SELECT to_jsonb(l) FROM api_cloud_billing_ledger l WHERE l.entry_id='ledger:machine-time:'||u.entry_id) AS machine_time FROM api_cloud_billing_usage u WHERE u.period_id=$1 UNION ALL SELECT 'reservation:'||resource_kind||':'||resource_id,resource_kind,resource_id,provider,NULL,started_at,updated_at,vcpu_count,memory_mib,provider_cost_micros,'provisional',NULL FROM api_cloud_billing_reservations WHERE period_id=$1 AND expires_at>$3) items LEFT JOIN api_cloud_workspaces w ON items.resource_kind='workspace' AND w.workspace_id=items.resource_id AND w.account_id=$5 WHERE ($2::text IS NULL OR entry_id<$2) ORDER BY entry_id DESC LIMIT $4").bind(&p["period_id"].as_str().ok_or_else(invalid)?).bind(cursor).bind(now).bind((limit+1) as i64).bind(owner).fetch_all(&mut *tx).await?;
        let has_next = rows.len() > limit;
        let mut items = Vec::new();
        for row in rows.into_iter().take(limit) {
            let text = |key: &str| row[key].as_str().map(str::to_owned).ok_or_else(invalid);
            let kind = text("resource_kind")?;
            // Machine-image builds settle under their own kind; they are
            // shown with the other image builds.
            let kind = if kind == super::settlement::MACHINE_IMAGE {
                "build".to_owned()
            } else {
                kind
            };
            if !matches!(kind.as_str(), "workspace" | "build" | "other" | "snapshot") {
                return Err(invalid());
            }
            let status = text("status")?;
            if !matches!(status.as_str(), "provisional" | "confirmed" | "corrected") {
                return Err(invalid());
            }
            items.push(BillingUsageItem {
                workspace_id: owner.strip_prefix("organization:").map(str::to_owned),
                creator_user_id: row["creator_user_id"].as_str().map(str::to_owned),
                creator_membership_id: row["creator_membership_id"].as_str().map(str::to_owned),
                entry_id: text("entry_id")?,
                resource_kind: if kind == "snapshot" {
                    "other".into()
                } else {
                    kind.clone()
                },
                usage_kind: (kind == "snapshot").then(|| "snapshot-storage".into()),
                resource_id: text("resource_id")?,
                // Where a computer runs is not shown to people.
                provider: {
                    text("provider")?;
                    "cloud".into()
                },
                provider_execution_id: row["provider_execution_id"].as_str().map(str::to_owned),
                started_at: number(&row, "started_at")?,
                ended_at: number(&row, "ended_at")?,
                vcpu_count: number(&row, "vcpu_count")?,
                memory_mib: number(&row, "memory_mib")?,
                provider_cost_micros: safe(i128::from(
                    row["provider_cost_micros"].as_i64().ok_or_else(invalid)?,
                ))?,
                status,
                awake_ms: row["machine_time"]["metadata"]["awakeMs"].as_i64(),
                machine_rate: row["machine_time"]["metadata"]["machineRate"]
                    .as_u64()
                    .and_then(|r| u32::try_from(r).ok())
                    .filter(|r| *r > 0),
                machine_minutes: row["machine_time"]["amount_micros"]
                    .as_i64()
                    .map(|amount| super::plans::period_rate(&p).credit_machine_minutes(amount)),
            });
        }
        let next_cursor = has_next.then(|| items.last().unwrap().entry_id.clone());
        tx.commit().await?;
        Ok(BillingUsagePage { items, next_cursor })
    }
}
/// Machine-minute periods report credit at the list rate in the dollar
/// fields too, so older clients stay consistent, and never provider cost.
fn plan_summary(
    result: &mut BillingSummary,
    p: &Value,
    used: i64,
    charged: i64,
) -> Result<(), ApiError> {
    let included = number(p, "included_provider_cost_micros")?;
    let used = used.max(0);
    result.provider_cost_micros = used;
    result.included_provider_cost_micros = included;
    result.included_used_micros = used.min(included);
    result.included_remaining_micros = (included - used).max(0);
    result.overage_provider_cost_micros = (used - included).max(0);
    result.overage_charge_micros = charged.max(0);
    result.markup_basis_points = 0;
    result.current_invoice_estimate_micros =
        safe(i128::from(result.base_price_micros) + i128::from(charged.max(0)))?;
    result.storage_cost_micros = 0;
    if p["usage_hold"] == true && result.status == BillingStatus::Active {
        result.status = BillingStatus::BillingHold;
    } else if p["usage_hold"] != true
        && result.status == BillingStatus::BillingHold
        && matches!(p["status"].as_str(), Some("active" | "pending"))
    {
        result.status = BillingStatus::Active;
    }
    result.plan = super::plans::plan_usage(p, used, charged);
    Ok(())
}
fn summary(
    p: &Value,
    (confirmed, charged, reserved): (i64, i64, i64),
) -> Result<BillingSummary, ApiError> {
    if p["currency"] != "USD" {
        return Err(invalid());
    }
    let included = number(p, "included_provider_cost_micros")?;
    let markup = number(p, "markup_basis_points")?;
    let cap = number(p, "overage_cap_micros")?;
    let base = number(p, "base_price_micros")?;
    let confirmed = i128::from(confirmed);
    let total = (confirmed + i128::from(reserved)).max(0);
    let overage = (total - i128::from(included)).max(0);
    let charge =
        |cost: i128| (cost - i128::from(included)).max(0) * (10_000 + i128::from(markup)) / 10_000;
    let actual = (i128::from(charged) + (charge(total) - charge(confirmed.max(0))).max(0))
        .min(i128::from(cap));
    let status = match p["status"].as_str() {
        Some("manual") => BillingStatus::Manual,
        Some("ended") => BillingStatus::Ended,
        Some("grace" | "billing-hold") => BillingStatus::BillingHold,
        Some("active" | "pending") => {
            if overage > 0 && actual >= i128::from(cap) {
                BillingStatus::BillingHold
            } else {
                BillingStatus::Active
            }
        }
        _ => return Err(invalid()),
    };
    let used = total.min(i128::from(included));
    Ok(BillingSummary {
        currency: "USD".into(),
        status,
        period_start: number(p, "period_start")?,
        period_end: number(p, "period_end")?,
        base_price_micros: base,
        included_provider_cost_micros: included,
        provider_cost_micros: safe(total)?,
        storage_cost_micros: 0,
        included_used_micros: safe(used)?,
        included_remaining_micros: safe(i128::from(included) - used)?,
        overage_provider_cost_micros: safe(overage)?,
        overage_charge_micros: safe(actual)?,
        overage_cap_micros: cap,
        markup_basis_points: markup,
        current_invoice_estimate_micros: safe(i128::from(base) + actual)?,
        last_provider_reconciled_at: None,
        last_billing_reconciled_at: None,
        last_polar_reconciled_at: None,
        usage_provisional: false,
        plan: None,
        agreement: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn summary_keeps_settled_charge_after_provider_corrections() {
        let p = json!({"currency":"USD","status":"active","period_start":0,"period_end":3600000,"base_price_micros":40000000,"included_provider_cost_micros":35000000,"markup_basis_points":500,"overage_cap_micros":25000000});
        let value = summary(&p, (70_000_000, 10_000_000, 0)).unwrap();
        assert_eq!(value.overage_charge_micros, 10_000_000);
        assert_eq!(value.current_invoice_estimate_micros, 50_000_000);
        // Reservations add only their incremental charge; old confirmed cost is not charged twice.
        let value = summary(&p, (70_000_000, 10_000_000, 1_000_000)).unwrap();
        assert_eq!(value.overage_charge_micros, 11_050_000);
        assert!(summary(&p, (i64::MAX, 0, 0)).is_err());
    }
}
