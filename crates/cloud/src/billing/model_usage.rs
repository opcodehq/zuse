//! Credit-model usage billed to the plan allowance.
//!
//! Model requests share one pool with machine minutes: the period's included
//! credit covers both, and usage past it is pay as you go through the same
//! overage meter, up to the same cap. A request's provider cost becomes credit
//! at a configured rate (`ZUSE_MODEL_USAGE_RATE_BASIS_POINTS`, 10000 = provider
//! list price, no markup) and is written to the period ledger as
//! `model-usage`, beside `machine-time`.
//!
//! A request is held before it is sent upstream: the hold counts against the
//! allowance and cap until it settles, is released, or expires, so concurrent
//! requests cannot together pass the cap. A request that would pass it is
//! refused with `cloud_usage_cap_reached`.
use super::{BillingControl, invalid, number, plans};
use crate::error::ApiError;
use serde_json::{Value, json};
use sqlx::{Postgres, Transaction};

/// Ledger kind of credit-model usage valued at the model usage rate.
pub(crate) const MODEL_USAGE: &str = "model-usage";
/// Refusal when a request would pass the allowance (plans without pay as you
/// go) or the pay-as-you-go cap.
pub(crate) const CAP_REACHED: &str = "cloud_usage_cap_reached";
/// Rate setting: credit charged per provider-cost micro, in basis points.
pub const RATE_ENV: &str = "ZUSE_MODEL_USAGE_RATE_BASIS_POINTS";
/// Provider list price, no markup.
pub const DEFAULT_RATE: i64 = 10_000;
/// Highest accepted rate (10× provider cost), a guard against typos.
const MAX_RATE: i64 = 100_000;
const MAX: i64 = 9_007_199_254_740_991;

/// The configured rate; `None` when the setting is present but invalid, which
/// refuses every request instead of guessing a price.
pub fn rate_from_lookup(env: impl Fn(&str) -> Option<String>) -> Option<i64> {
    match env(RATE_ENV) {
        None => Some(DEFAULT_RATE),
        Some(raw) => raw
            .trim()
            .parse::<i64>()
            .ok()
            .filter(|rate| (1..=MAX_RATE).contains(rate)),
    }
}

/// Credit for `cost` provider micros at `rate` basis points, rounded half up.
pub(crate) fn credit(cost: i64, rate: i64) -> Result<i64, ApiError> {
    if !(0..=MAX).contains(&cost) || !(1..=MAX_RATE).contains(&rate) {
        return Err(ApiError::bad_request("invalid_model_cost"));
    }
    let value = (i128::from(cost) * i128::from(rate) + 5_000) / 10_000;
    i64::try_from(value)
        .ok()
        .filter(|v| *v <= MAX)
        .ok_or_else(|| ApiError::bad_request("invalid_model_cost"))
}

/// Most credit a period may use: the allowance, plus the cap when the plan
/// has pay as you go.
pub(crate) fn limit(
    plan: zuse_protocol::cloud_billing::plans::PlanId,
    included: i64,
    cap: i64,
) -> i64 {
    if plan.plan().pay_as_you_go {
        included.saturating_add(cap)
    } else {
        included
    }
}

/// Whether `request` more credit fits beside `used` settled credit and
/// `held` credit of requests still running.
pub(crate) fn fits(used: i64, held: i64, request: i64, limit: i64) -> bool {
    i128::from(used) + i128::from(held) + i128::from(request) <= i128::from(limit)
}

/// The account's current period, checked for a new model hold.
async fn current_period(
    tx: &mut Transaction<'_, Postgres>,
    owner: &str,
    now: i64,
) -> Result<Value, ApiError> {
    let period: Option<Value> = sqlx::query_scalar("SELECT to_jsonb(p) FROM api_cloud_billing_periods p WHERE account_id=$1 AND period_start<=$2 AND period_end>$2 ORDER BY period_start DESC LIMIT 1 FOR SHARE")
        .bind(owner)
        .bind(now)
        .fetch_optional(&mut **tx)
        .await?;
    let period = period.ok_or_else(|| ApiError::forbidden("cloud_billing_period_missing"))?;
    if period["currency"] != "USD" {
        return Err(invalid());
    }
    plans::period_plan(&period).ok_or_else(|| ApiError::forbidden("cloud_usage_plan_required"))?;
    match period["status"].as_str() {
        Some("active" | "pending" | "manual") => {}
        Some("grace" | "billing-hold" | "ended") => {
            return Err(ApiError::forbidden("cloud_billing_hold"));
        }
        _ => return Err(invalid()),
    }
    provider(&period)?;
    if period["usage_hold"] == true {
        return Err(ApiError::forbidden(CAP_REACHED));
    }
    Ok(period)
}

/// The payment provider that bills the period's pay-as-you-go charge;
/// `None` for comped periods, whose overage is credited, never exported.
fn provider(period: &Value) -> Result<Option<&str>, ApiError> {
    match (
        period["billing_provider"].as_str().unwrap_or("polar"),
        period["status"].as_str(),
    ) {
        (p @ ("stripe" | "polar"), _) => Ok(Some(p)),
        ("manual", Some("manual")) => Ok(None),
        _ => Err(invalid()),
    }
}

/// Credit of requests still running in a period, at their own rates.
async fn held_credit(
    tx: &mut Transaction<'_, Postgres>,
    period: &str,
    now: i64,
    except: Option<&str>,
) -> Result<i64, ApiError> {
    Ok(sqlx::query_scalar("SELECT COALESCE(SUM((held_micros::numeric*rate_basis_points+5000)/10000),0)::bigint FROM api_cloud_model_usage WHERE period_id=$1 AND state='held' AND expires_at>$2 AND ($3::text IS NULL OR request_id<>$3)")
        .bind(period)
        .bind(now)
        .bind(except)
        .fetch_one(&mut **tx)
        .await?)
}

/// Refuse unless `extra` credit fits in the period beside settled usage and
/// other running requests.
async fn require_room(
    tx: &mut Transaction<'_, Postgres>,
    period: &Value,
    extra: i64,
    now: i64,
    except: Option<&str>,
) -> Result<(), ApiError> {
    let id = period["period_id"].as_str().ok_or_else(invalid)?;
    let plan = plans::period_plan(period).ok_or_else(invalid)?;
    let (used, _) = plans::usage_totals(&mut **tx, id).await?;
    let held = held_credit(tx, id, now, except).await?;
    let limit = limit(
        plan,
        number(period, "included_provider_cost_micros")?,
        number(period, "overage_cap_micros")?,
    );
    if fits(used, held, extra, limit) {
        Ok(())
    } else {
        Err(ApiError::forbidden(CAP_REACHED))
    }
}

async fn lock_account(tx: &mut Transaction<'_, Postgres>, owner: &str) -> Result<(), ApiError> {
    // One model hold decision at a time per account, so two requests never
    // both take the last of the allowance.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,68142))")
        .bind(owner)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn request_row(
    tx: &mut Transaction<'_, Postgres>,
    owner: &str,
    request: &str,
) -> Result<Option<Value>, ApiError> {
    Ok(sqlx::query_scalar("SELECT to_jsonb(r) FROM api_cloud_model_usage r WHERE account_id=$1 AND request_id=$2 FOR UPDATE")
        .bind(owner)
        .bind(request)
        .fetch_optional(&mut **tx)
        .await?)
}

impl BillingControl {
    /// Rate for new model holds, or a refusal when its setting is invalid.
    fn model_rate(&self) -> Result<i64, ApiError> {
        self.model_usage_rate
            .ok_or_else(|| ApiError::unavailable("model_usage_rate_invalid"))
    }

    /// Whether `request` is billed to the plan allowance.
    pub(crate) async fn plan_billed_model(
        &self,
        owner: &str,
        request: &str,
    ) -> Result<bool, ApiError> {
        // Before migration 0107 no request can be plan billed.
        if !sqlx::query_scalar::<_, bool>("SELECT to_regclass('api_cloud_model_usage') IS NOT NULL")
            .fetch_one(&self.pool)
            .await?
        {
            return Ok(false);
        }
        Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM api_cloud_model_usage WHERE account_id=$1 AND request_id=$2)")
            .bind(owner)
            .bind(request)
            .fetch_one(&self.pool)
            .await?)
    }

    /// Hold `estimate_micros` of provider cost against the current period, or
    /// refuse when it would pass the allowance or cap. Repeating a request
    /// returns its existing hold.
    pub(crate) async fn reserve_model_usage(
        &self,
        owner: &str,
        request: &super::native::ModelReservation,
        now: i64,
    ) -> Result<String, ApiError> {
        super::native::validate_reservation(request)?;
        let rate = self.model_rate()?;
        self.require_workspace_capability(owner, "hosted-models", now)
            .await?;
        let mut tx = self.owned_transaction(owner).await?;
        lock_account(&mut tx, owner).await?;
        if let Some(row) = request_row(&mut tx, owner, &request.request_id).await? {
            if row["chat_id"] != request.chat_id
                || row["model"] != request.model
                || row["estimate_micros"] != request.estimate_micros
                || (owner.starts_with("organization:")
                    && row["membership_id"].as_str() != request.member.as_deref())
            {
                return Err(ApiError::conflict("billing_idempotency_conflict"));
            }
            if row["state"] != "held" {
                return Err(ApiError::conflict("model_request_finished"));
            }
            if row["expires_at"].as_i64().unwrap_or(0) <= now {
                return Err(ApiError::conflict("model_reservation_expired"));
            }
            tx.commit().await?;
            return Ok(request.request_id.clone());
        }
        let period = current_period(&mut tx, owner, now).await?;
        require_room(
            &mut tx,
            &period,
            credit(request.estimate_micros, rate)?,
            now,
            None,
        )
        .await?;
        // A workspace member at their own monthly limit spends no more of
        // the shared pool, on computers or on credit models.
        super::require_member_capacity(&mut tx, owner, request.member.as_deref(), now).await?;
        let expires = now
            .checked_add(super::native::MODEL_HOLD_MS)
            .ok_or_else(|| ApiError::bad_request("invalid_model_reservation"))?;
        sqlx::query("INSERT INTO api_cloud_model_usage(account_id,request_id,period_id,chat_id,model,estimate_micros,held_micros,rate_basis_points,state,created_at,expires_at,membership_id) VALUES($1,$2,$3,$4,$5,$6,$6,$7,'held',$8,$9,$10)")
            .bind(owner)
            .bind(&request.request_id)
            .bind(period["period_id"].as_str().ok_or_else(invalid)?)
            .bind(&request.chat_id)
            .bind(&request.model)
            .bind(request.estimate_micros)
            .bind(rate)
            .bind(now)
            .bind(expires)
            .bind(request.member.as_deref().filter(|_| owner.starts_with("organization:")))
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(request.request_id.clone())
    }

    /// Raise a running request's hold to `total_micros` of provider cost.
    pub(crate) async fn increase_model_usage(
        &self,
        owner: &str,
        request: &str,
        total_micros: i64,
        now: i64,
    ) -> Result<(), ApiError> {
        if !(0..=MAX).contains(&total_micros) {
            return Err(ApiError::bad_request("invalid_model_cost"));
        }
        let mut tx = self.owned_transaction(owner).await?;
        lock_account(&mut tx, owner).await?;
        let row = request_row(&mut tx, owner, request)
            .await?
            .ok_or_else(|| ApiError::not_found("model_request_not_found"))?;
        if row["state"] != "held" || row["expires_at"].as_i64().unwrap_or(0) <= now {
            return Err(ApiError::conflict("model_request_finished"));
        }
        let held = number(&row, "held_micros")?;
        if total_micros <= held {
            return Ok(());
        }
        let rate = number(&row, "rate_basis_points")?;
        let period = current_period(&mut tx, owner, now).await?;
        if period["period_id"] != row["period_id"] {
            return Err(ApiError::conflict("model_billing_window_closed"));
        }
        require_room(
            &mut tx,
            &period,
            credit(total_micros, rate)?,
            now,
            Some(request),
        )
        .await?;
        sqlx::query(
            "UPDATE api_cloud_model_usage SET held_micros=$3 WHERE account_id=$1 AND request_id=$2",
        )
        .bind(owner)
        .bind(request)
        .bind(total_micros)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Charge a request's verified provider cost to its period. Cost above the
    /// hold is never charged; a hold that expired first is released instead
    /// (`model_billing_window_closed`). Repeating the same settlement is a no-op.
    pub(crate) async fn settle_model_usage(
        &self,
        owner: &str,
        request: &str,
        actual_micros: i64,
        now: i64,
    ) -> Result<(), ApiError> {
        if !(0..=MAX).contains(&actual_micros) {
            return Err(ApiError::bad_request("invalid_model_cost"));
        }
        let mut tx = self.owned_transaction(owner).await?;
        lock_account(&mut tx, owner).await?;
        let row = request_row(&mut tx, owner, request)
            .await?
            .ok_or_else(|| ApiError::not_found("model_request_not_found"))?;
        match row["state"].as_str() {
            Some("settled") if row["actual_micros"] == actual_micros => return Ok(()),
            Some("settled") => return Err(ApiError::conflict("billing_idempotency_conflict")),
            Some("released") => return Err(ApiError::conflict("model_billing_window_closed")),
            Some("held") => {}
            _ => return Err(invalid()),
        }
        if row["expires_at"].as_i64().unwrap_or(0) <= now {
            sqlx::query("UPDATE api_cloud_model_usage SET state='released',finished_at=$3 WHERE account_id=$1 AND request_id=$2")
                .bind(owner)
                .bind(request)
                .bind(now)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            return Err(ApiError::conflict("model_billing_window_closed"));
        }
        let period_id = row["period_id"].as_str().ok_or_else(invalid)?;
        let period: Value = sqlx::query_scalar(
            "SELECT to_jsonb(p) FROM api_cloud_billing_periods p WHERE period_id=$1 FOR UPDATE",
        )
        .bind(period_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(invalid)?;
        let cost = actual_micros.min(number(&row, "held_micros")?);
        let charge = credit(cost, number(&row, "rate_basis_points")?)?;
        charge_period(&mut tx, &period, owner, request, &row, cost, charge, now).await?;
        sqlx::query("UPDATE api_cloud_model_usage SET state='settled',actual_micros=$3,charge_micros=$4,finished_at=$5 WHERE account_id=$1 AND request_id=$2")
            .bind(owner)
            .bind(request)
            .bind(actual_micros)
            .bind(charge)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Return a request's hold without charging it. Releasing twice is a
    /// no-op; a charged request is never released.
    pub(crate) async fn release_model_usage(
        &self,
        owner: &str,
        request: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        let mut tx = self.owned_transaction(owner).await?;
        lock_account(&mut tx, owner).await?;
        let row = request_row(&mut tx, owner, request)
            .await?
            .ok_or_else(|| ApiError::not_found("model_request_not_found"))?;
        match row["state"].as_str() {
            Some("released") => return Ok(()),
            Some("settled") => return Err(ApiError::conflict("model_already_charged")),
            Some("held") => {}
            _ => return Err(invalid()),
        }
        sqlx::query("UPDATE api_cloud_model_usage SET state='released',finished_at=$3 WHERE account_id=$1 AND request_id=$2")
            .bind(owner)
            .bind(request)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// A page of the account's plan-billed model requests, oldest first.
    pub(crate) async fn model_usage_page(
        &self,
        owner: &str,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<Vec<Value>, ApiError> {
        Ok(sqlx::query_scalar("SELECT jsonb_build_object('requestId',m.request_id,'chatId',m.chat_id,'workspaceId',CASE WHEN m.account_id LIKE 'organization:%' THEN substr(m.account_id,14) ELSE NULL END,'creatorUserId',w.request_config#>>'{sharingPolicy,creatorSubject}','creatorMembershipId',w.request_config#>>'{sharingPolicy,creatorMembershipId}','model',m.model,'estimateMicros',m.estimate_micros,'actualMicros',m.actual_micros,'chargeMicros',m.charge_micros,'state',m.state,'createdAt',m.created_at,'expiresAt',m.expires_at) FROM api_cloud_model_usage m LEFT JOIN api_cloud_workspaces w ON w.account_id=m.account_id AND w.workspace_id=m.chat_id WHERE m.account_id=$1 AND ($2::text IS NULL OR m.request_id>$2) ORDER BY m.request_id LIMIT $3")
            .bind(owner)
            .bind(cursor)
            .bind(limit as i64)
            .fetch_all(&self.pool)
            .await?)
    }
}

/// Write a settled request's charge to its period: provider cost for margin
/// reporting, `model-usage` credit against the allowance, the allowance and
/// pay-as-you-go split, then the overage export and the usage hold.
#[allow(clippy::too_many_arguments)]
async fn charge_period(
    tx: &mut Transaction<'_, Postgres>,
    period: &Value,
    owner: &str,
    request: &str,
    row: &Value,
    cost: i64,
    charge: i64,
    now: i64,
) -> Result<(), ApiError> {
    let id = period["period_id"].as_str().ok_or_else(invalid)?;
    if period["account_id"] != owner || plans::period_plan(period).is_none() {
        return Err(invalid());
    }
    let provider = provider(period)?;
    let (before, charged) = plans::usage_totals(&mut **tx, id).await?;
    let deltas = super::settlement::deltas(period, before, charged, charge)?;
    let metadata = json!({"model":row["model"],"chatId":row["chat_id"],"providerCostMicros":cost,"rateBasisPoints":row["rate_basis_points"]});
    let entries = [("provider-cost", cost), (MODEL_USAGE, charge)]
        .into_iter()
        .chain(deltas.into_iter().filter(|(_, amount)| *amount != 0));
    // Request ids come from the computer and are only unique per account, so
    // the account scopes the ledger source (unique per kind) and entry ids.
    let source = format!("{owner}:{request}");
    for (kind, amount) in entries {
        let entry = format!("ledger:{kind}:{source}");
        sqlx::query("INSERT INTO api_cloud_billing_ledger(entry_id,period_id,account_id,kind,amount_micros,source_id,metadata,occurred_at,created_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$8)")
            .bind(entry)
            .bind(id)
            .bind(owner)
            .bind(kind)
            .bind(amount)
            .bind(&source)
            .bind(&metadata)
            .bind(now)
            .execute(&mut **tx)
            .await?;
    }
    if let Some(member) = row["membership_id"].as_str()
        && super::member_limits::installed(&mut **tx).await?
    {
        super::member_limits::record(
            tx,
            id,
            plans::period_rate(period),
            owner,
            member,
            charge,
            now,
        )
        .await?;
    }
    if let Some(provider) = provider {
        super::settlement::export_overage(tx, period, owner, provider, now, now).await?;
    }
    plans::refresh_hold(tx, id).await?;
    Ok(())
}

#[cfg(test)]
mod pg_tests;
#[cfg(test)]
mod tests {
    use super::*;
    use zuse_protocol::cloud_billing::plans::PlanId;

    #[test]
    fn rate_defaults_to_list_price_and_refuses_bad_settings() {
        assert_eq!(rate_from_lookup(|_| None), Some(10_000));
        assert_eq!(rate_from_lookup(|_| Some("12000".into())), Some(12_000));
        for bad in ["0", "-1", "100001", "1.5", ""] {
            assert_eq!(rate_from_lookup(|_| Some(bad.into())), None, "{bad}");
        }
    }
    #[test]
    fn credit_is_cost_at_the_rate() {
        assert_eq!(credit(1_000_000, 10_000).unwrap(), 1_000_000);
        assert_eq!(credit(1_000_000, 12_500).unwrap(), 1_250_000);
        // Half a micro rounds up.
        assert_eq!(credit(1, 5_000).unwrap(), 1);
        assert!(credit(-1, 10_000).is_err());
        assert!(credit(1, 0).is_err());
    }
    #[test]
    fn limit_is_the_allowance_plus_the_cap_with_pay_as_you_go() {
        assert_eq!(limit(PlanId::Cloud, 20_000_000, 25_000_000), 45_000_000);
        assert_eq!(limit(PlanId::CloudTrial, 5_000_000, 25_000_000), 5_000_000);
        assert!(fits(40_000_000, 4_000_000, 1_000_000, 45_000_000));
        assert!(!fits(40_000_000, 4_000_000, 1_000_001, 45_000_000));
    }
}
