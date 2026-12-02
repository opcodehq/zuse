//! Ledger-backed billing and explicitly owned provider operations.
mod catalog;
mod corrections;
mod delivery;
mod exports;
pub mod schedule;
mod settlement;
mod storage;
pub(crate) mod unsettled;
pub use exports::{ExportReport, MeterEvent, MeterExportConfig};
pub use settlement::{BoxdSettlementConfig, SettlementReport};
pub use storage::{SnapshotSettlementConfig, SnapshotSettlementReport};
pub mod native;
mod payments;
pub(crate) mod plans;
use crate::error::ApiError;
pub use catalog::BillingControl;
pub use corrections::{CreditReport, MachineTimeCredit};
pub use payments::{
    CheckoutOutcome, CheckoutSummary, CreditDispute, CreditEvent, CreditPurchase, CustomerPage,
    PaymentEvent, PaymentProviders, PortalProvider, Subscription,
};
use serde_json::Value;
use sqlx::{Postgres, Transaction};

/// The paid `cloud-workspace` entitlement every billable compute path requires.
pub(crate) async fn require_entitlement(
    tx: &mut Transaction<'_, Postgres>,
    account: &str,
    now: i64,
) -> Result<(), ApiError> {
    let entitled:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM api_entitlements WHERE account_id=$1 AND kind='cloud-workspace' AND (status IN ('active','grace') OR (status='ended' AND paid_through>$2)) AND (paid_through IS NULL OR paid_through>$2))").bind(account).bind(now).fetch_one(&mut **tx).await?;
    if !entitled {
        return Err(ApiError::forbidden("cloud_entitlement_required"));
    }
    Ok(())
}
/// Entitlement, then the period's included allowance and overage cap.
pub(crate) async fn require_entitled_capacity(
    tx: &mut Transaction<'_, Postgres>,
    account: &str,
    now: i64,
) -> Result<(), ApiError> {
    require_entitlement(tx, account, now).await?;
    require_capacity(tx, account, now).await
}
pub(crate) async fn require_capacity(
    tx: &mut Transaction<'_, Postgres>,
    account: &str,
    now: i64,
) -> Result<(), ApiError> {
    let period:Option<Value>=sqlx::query_scalar("SELECT to_jsonb(p) FROM api_cloud_billing_periods p WHERE account_id=$1 AND period_start<=$2 AND period_end>$2 ORDER BY period_start DESC LIMIT 1 FOR SHARE")
        .bind(account).bind(now).fetch_optional(&mut **tx).await?;
    let period = period.ok_or_else(|| ApiError::forbidden("cloud_billing_period_missing"))?;
    if period["shared_credit_hold"] == true {
        return Err(ApiError::forbidden("shared_credit_exhausted"));
    }
    if period["currency"] != "USD" {
        return Err(ApiError::unavailable("cloud_billing_policy_invalid"));
    }
    if period["shared_credit_account"] == true {
        return match period["status"].as_str() {
            Some("active" | "pending" | "manual") => Ok(()),
            _ => Err(ApiError::forbidden("cloud_billing_hold")),
        };
    }
    if let Some(result) = plan_capacity(&period) {
        return result;
    }
    let id = period["period_id"].as_str().ok_or_else(invalid)?;
    let totals:(i64,i64,i64)=sqlx::query_as("SELECT (SELECT COALESCE(SUM(amount_micros),0)::bigint FROM api_cloud_billing_ledger WHERE period_id=$1 AND kind='provider-cost'),(SELECT COALESCE(SUM(amount_micros),0)::bigint FROM api_cloud_billing_ledger WHERE period_id=$1 AND kind='overage-charge'),(SELECT COALESCE(SUM(provider_cost_micros),0)::bigint FROM api_cloud_billing_reservations WHERE period_id=$1 AND expires_at>$2)")
        .bind(id).bind(now).fetch_one(&mut **tx).await?;
    if held(
        period["status"].as_str().ok_or_else(invalid)?,
        number(&period, "included_provider_cost_micros")?,
        number(&period, "markup_basis_points")?,
        number(&period, "overage_cap_micros")?,
        totals,
    )? {
        return Err(ApiError::forbidden("cloud_billing_hold"));
    }
    Ok(())
}
/// Apply the same cumulative policy to facts read by the locked admission batch.
pub(crate) fn validate_capacity_snapshot(
    period: Option<Value>,
    totals: &Value,
) -> Result<(), ApiError> {
    let period = period.ok_or_else(|| ApiError::forbidden("cloud_billing_period_missing"))?;
    if period["shared_credit_hold"] == true {
        return Err(ApiError::forbidden("shared_credit_exhausted"));
    }
    if period["currency"] != "USD" {
        return Err(invalid());
    }
    if period["shared_credit_account"] == true {
        return match period["status"].as_str() {
            Some("active" | "pending" | "manual") => Ok(()),
            _ => Err(ApiError::forbidden("cloud_billing_hold")),
        };
    }
    if let Some(result) = plan_capacity(&period) {
        return result;
    }
    period["period_id"].as_str().ok_or_else(invalid)?;
    let totals: (i64, i64, i64) = serde_json::from_value(totals.clone()).map_err(|_| invalid())?;
    if held(
        period["status"].as_str().ok_or_else(invalid)?,
        number(&period, "included_provider_cost_micros")?,
        number(&period, "markup_basis_points")?,
        number(&period, "overage_cap_micros")?,
        totals,
    )? {
        return Err(ApiError::forbidden("cloud_billing_hold"));
    }
    Ok(())
}
/// Machine-minute periods: the usage hold, recomputed whenever usage settles
/// or the cap changes, decides capacity. `None` for periods with original terms.
fn plan_capacity(period: &Value) -> Option<Result<(), ApiError>> {
    plans::period_plan(period)?;
    Some(match period["status"].as_str() {
        Some("active" | "pending" | "manual") if period["usage_hold"] == true => {
            Err(ApiError::forbidden("cloud_usage_hold"))
        }
        Some("active" | "pending" | "manual") => Ok(()),
        Some("grace" | "billing-hold" | "ended") => Err(ApiError::forbidden("cloud_billing_hold")),
        _ => Err(invalid()),
    })
}
fn invalid() -> ApiError {
    ApiError::unavailable("cloud_billing_policy_invalid")
}
fn number(value: &Value, key: &str) -> Result<i64, ApiError> {
    value[key]
        .as_i64()
        .filter(|n| (0..=9_007_199_254_740_991).contains(n))
        .ok_or_else(invalid)
}
/// Original cumulative policy: reserved cost consumes allowance; already settled charge is authoritative.
fn held(
    status: &str,
    included: i64,
    markup: i64,
    cap: i64,
    totals: (i64, i64, i64),
) -> Result<bool, ApiError> {
    cost_policy(status, included, markup, cap)?
        .held(totals.0, totals.1, totals.2)
        .map_err(|_| invalid())
}
/// Shared monetary policy, evaluated inside the host's existing admission transaction.
/// Mutable cap terms stay in the host ledger rather than creating a second authority.
fn cost_policy(
    status: &str,
    included: i64,
    markup_basis_points: i64,
    overage_cap: i64,
) -> Result<brokeboy::core::periods::CostPolicy, ApiError> {
    let status = serde_json::from_value(serde_json::json!(status)).map_err(|_| invalid())?;
    let policy = brokeboy::core::periods::CostPolicy {
        status,
        included,
        markup_basis_points,
        overage_cap,
    };
    policy.validate().map_err(|_| invalid())?;
    Ok(policy)
}

#[cfg(test)]
mod wake_tests;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_capacity_uses_credit_hold_instead_of_legacy_overage_cap() {
        let mut period = serde_json::json!({"currency":"USD","status":"active","shared_credit_account":true,"shared_credit_hold":false});
        assert!(
            validate_capacity_snapshot(
                Some(period.clone()),
                &serde_json::json!([100_000_000, 100_000_000, 0])
            )
            .is_ok()
        );
        period["shared_credit_hold"] = serde_json::json!(true);
        assert_eq!(
            validate_capacity_snapshot(Some(period.clone()), &serde_json::json!([0, 0, 0]))
                .unwrap_err()
                .code,
            "shared_credit_exhausted"
        );
        period["shared_credit_hold"] = serde_json::json!(false);
        period["status"] = serde_json::json!("billing-hold");
        assert!(validate_capacity_snapshot(Some(period), &serde_json::json!([0, 0, 0])).is_err());
    }
    #[test]
    fn machine_minute_periods_use_the_usage_hold() {
        let mut period = serde_json::json!({"period_id":"p","currency":"USD","status":"active","price_catalog_version":plans::CATALOG_VERSION,"plan_id":"cloud","usage_hold":false});
        // Ledger totals far past any provider-cost allowance do not hold a plan period.
        assert!(
            validate_capacity_snapshot(
                Some(period.clone()),
                &serde_json::json!([900_000_000, 0, 0])
            )
            .is_ok()
        );
        period["usage_hold"] = serde_json::json!(true);
        assert_eq!(
            validate_capacity_snapshot(Some(period.clone()), &serde_json::json!([0, 0, 0]))
                .unwrap_err()
                .code,
            "cloud_usage_hold"
        );
        period["usage_hold"] = serde_json::json!(false);
        period["status"] = serde_json::json!("grace");
        assert_eq!(
            validate_capacity_snapshot(Some(period), &serde_json::json!([0, 0, 0]))
                .unwrap_err()
                .code,
            "cloud_billing_hold"
        );
    }
    #[test]
    fn capacity_matches_cumulative_ledger_and_live_reservations() {
        assert!(!held("active", 35_000_000, 500, 25_000_000, (35_000_000, 0, 0)).unwrap());
        assert!(held("active", 35_000_000, 500, 0, (35_000_000, 0, 1)).unwrap());
        assert!(
            held(
                "active",
                35_000_000,
                500,
                1_050_000,
                (35_000_000, 0, 1_000_000)
            )
            .unwrap()
        );
        assert!(
            !held(
                "active",
                35_000_000,
                500,
                1_050_001,
                (35_000_000, 0, 1_000_000)
            )
            .unwrap()
        );
        // Corrections and already charged money must not be recalculated from current raw cost.
        assert!(
            !held(
                "active",
                35_000_000,
                500,
                25_000_000,
                (70_000_000, 10_000_000, 0)
            )
            .unwrap()
        );
        assert!(held("grace", 35_000_000, 500, 25_000_000, (0, 0, 0)).unwrap());
        assert!(!held("manual", 35_000_000, 500, 0, (i64::MAX, 0, i64::MAX)).unwrap());
        assert!(held("unknown", 35_000_000, 500, 25_000_000, (0, 0, 0)).is_err());
    }
}
