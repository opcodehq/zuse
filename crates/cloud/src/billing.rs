//! Ledger-backed billing and explicitly owned provider operations.
mod campaigns;
mod catalog;
mod corrections;
mod delivery;
mod exports;
pub mod schedule;
mod settlement;
mod storage;
pub(crate) mod unsettled;
pub(crate) mod workspace_plan;
pub use exports::{ExportReport, MeterEvent, MeterExportConfig};
pub use settlement::{BoxdSettlementConfig, SettlementReport};
pub use storage::{SnapshotSettlementConfig, SnapshotSettlementReport};
pub(crate) mod member_limits;
pub mod model_usage;
pub mod native;
mod payments;
pub(crate) mod phones;
pub(crate) mod plans;
pub(crate) mod turn_attribution;
use crate::error::ApiError;
pub use campaigns::Campaign;
pub use catalog::BillingControl;
pub use corrections::{CreditReport, MachineTimeCredit};
pub use payments::{
    CheckoutSummary, CreditDispute, CreditEvent, CreditPurchase, CustomerPage, PaymentEvent,
    PaymentProviders, PlanStart, PlanStartOffer, PortalProvider, Subscription,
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
    require_hosted_capability(tx, account, now).await?;
    let period:Option<Value>=sqlx::query_scalar("SELECT to_jsonb(p) FROM api_cloud_billing_periods p WHERE account_id=$1 AND period_start<=$2 AND period_end>$2 ORDER BY period_start DESC LIMIT 1 FOR SHARE")
        .bind(account).bind(now).fetch_optional(&mut **tx).await?;
    let period = period.ok_or_else(|| ApiError::forbidden("cloud_billing_period_missing"))?;
    if period["currency"] != "USD" {
        return Err(ApiError::unavailable("cloud_billing_policy_invalid"));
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
/// A workspace member's own monthly machine-minute limit, checked when that
/// member starts or resumes a cloud computer. The workspace pool and cap are
/// checked separately by `require_capacity`. `None` (personal accounts, or
/// computers without a recorded creator) never limits.
pub(crate) async fn require_member_capacity(
    tx: &mut Transaction<'_, Postgres>,
    account: &str,
    membership: Option<&str>,
    now: i64,
) -> Result<(), ApiError> {
    let Some(membership) = membership.filter(|_| account.starts_with("organization:")) else {
        return Ok(());
    };
    if member_limits::reached(tx, account, membership, now).await? {
        return Err(ApiError::forbidden("cloud_member_limit_reached"));
    }
    Ok(())
}
/// The member whose limit a turn on `workspace` spends: its sender's, except
/// on a team Intern, which always runs as (and spends for) its owner.
pub(crate) fn turn_member<'a>(workspace: &'a Value, sender: Option<&'a str>) -> Option<&'a str> {
    if crate::access::WorkspaceChat::from_row(workspace).is_ok_and(|chat| chat.team_intern()) {
        return workspace["request_config"]["sharingPolicy"]["creatorMembershipId"].as_str();
    }
    sender
}
/// `require_member_capacity` for the member who created a computer.
pub(crate) async fn require_creator_capacity(
    tx: &mut Transaction<'_, Postgres>,
    workspace: &Value,
    now: i64,
) -> Result<(), ApiError> {
    let Some(account) = workspace["account_id"].as_str() else {
        return Ok(());
    };
    let creator = workspace["request_config"]["sharingPolicy"]["creatorMembershipId"].as_str();
    require_member_capacity(tx, account, creator, now).await
}
/// Capability checks are independent from plan usage and run inside admission.
pub(crate) async fn require_hosted_capability(
    tx: &mut Transaction<'_, Postgres>,
    account: &str,
    now: i64,
) -> Result<(), ApiError> {
    let installed: bool =
        sqlx::query_scalar("SELECT to_regclass('zuse_brokeboy_workspace_agreements') IS NOT NULL")
            .fetch_one(&mut **tx)
            .await?;
    if !installed {
        return Ok(());
    }
    let terms:Option<(Value,Option<i64>)> = sqlx::query_as("SELECT t.terms,a.ends_at FROM zuse_brokeboy_workspace_agreements a JOIN zuse_brokeboy_agreement_terms t USING(plan_id) WHERE a.account_id=$1 AND a.effective_at<=$2 ORDER BY a.effective_at DESC LIMIT 1").bind(account).bind(now).fetch_optional(&mut **tx).await?;
    if let Some((terms, end)) = terms {
        if end.is_some_and(|end| end <= now) {
            return Err(ApiError::forbidden("workspace_agreement_expired"));
        }
        if terms["capabilities"]["hostedCompute"] != true {
            return Err(ApiError::forbidden("workspace_capability_unavailable"));
        }
    }
    Ok(())
}
/// Run only when admitting an additional hosted computer, never again for that
/// computer's allocation retries or an already-running resume.
pub(crate) async fn require_hosted_creation_capacity(
    tx: &mut Transaction<'_, Postgres>,
    account: &str,
    now: i64,
) -> Result<(), ApiError> {
    require_hosted_execution_capacity(tx, account, None, now).await
}
pub(crate) async fn require_hosted_execution_capacity(
    tx: &mut Transaction<'_, Postgres>,
    account: &str,
    exclude: Option<&str>,
    now: i64,
) -> Result<(), ApiError> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,68141))")
        .bind(account)
        .execute(&mut **tx)
        .await?;
    require_hosted_capability(tx, account, now).await?;
    let installed: bool =
        sqlx::query_scalar("SELECT to_regclass('zuse_brokeboy_workspace_agreements') IS NOT NULL")
            .fetch_one(&mut **tx)
            .await?;
    if !installed {
        return Ok(());
    }
    let terms:Option<Value>=sqlx::query_scalar("SELECT t.terms FROM zuse_brokeboy_workspace_agreements a JOIN zuse_brokeboy_agreement_terms t USING(plan_id) WHERE a.account_id=$1 AND a.effective_at<=$2 ORDER BY a.effective_at DESC LIMIT 1").bind(account).bind(now).fetch_optional(&mut **tx).await?;
    if let Some(terms) = terms {
        if let Some(limit) = terms["maxConcurrentMachines"].as_i64() {
            let count:i64=sqlx::query_scalar("SELECT COUNT(*) FROM api_cloud_workspaces WHERE account_id=$1 AND ($2::text IS NULL OR workspace_id<>$2) AND desired_state='ready' AND state IN ('queued','provisioning','ready')").bind(account).bind(exclude).fetch_one(&mut **tx).await?;
            if count >= limit {
                return Err(ApiError::forbidden("workspace_machine_limit_reached"));
            }
        }
    }
    Ok(())
}
/// Apply the same cumulative policy to facts read by the locked admission batch.
pub(crate) fn validate_capacity_snapshot(
    period: Option<Value>,
    totals: &Value,
) -> Result<(), ApiError> {
    let period = period.ok_or_else(|| ApiError::forbidden("cloud_billing_period_missing"))?;
    if period["currency"] != "USD" {
        return Err(invalid());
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
/// The payment provider that bills the period's pay-as-you-go charge. `None`
/// for comped periods: their use is recorded like any other, their overage is
/// credited, and nothing about them is sent to a payment provider. Every kind
/// of use asks here, so none can refuse a period another one accepts.
fn payer(period: &Value) -> Result<Option<&str>, ApiError> {
    match period["billing_provider"].as_str().unwrap_or("polar") {
        payer @ ("stripe" | "polar") => Ok(Some(payer)),
        "manual" => Ok(None),
        _ => Err(invalid()),
    }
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
mod tests {
    use super::*;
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

#[cfg(test)]
mod workspace_limit_tests {
    use super::*;
    #[tokio::test]
    #[ignore = "requires explicit isolated localhost PostgreSQL"]
    async fn limit_one_allows_first_allocation_retry_and_serializes_resumes() {
        let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
        assert!(matches!(
            reqwest::Url::parse(&url).unwrap().host_str(),
            Some("localhost" | "127.0.0.1")
        ));
        let admin = sqlx::PgPool::connect(&url).await.unwrap();
        let schema = format!("workspace_limits_{}", uuid::Uuid::new_v4().simple());
        sqlx::raw_sql(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let mut scoped = reqwest::Url::parse(&url).unwrap();
        scoped
            .query_pairs_mut()
            .append_pair("options", &format!("-csearch_path={schema}"));
        let pool = sqlx::PgPool::connect(scoped.as_str()).await.unwrap();
        sqlx::raw_sql("CREATE TABLE api_cloud_workspaces(workspace_id text PRIMARY KEY,account_id text,desired_state text,state text); CREATE TABLE api_cloud_billing_periods(period_id text,account_id text,period_start bigint,period_end bigint,status text,currency text,price_catalog_version text,plan_id text,usage_hold boolean); INSERT INTO api_cloud_billing_periods VALUES('p','organization:team',0,999999,'active','USD','machine-minutes-v1','cloud',false)").execute(&pool).await.unwrap();
        sqlx::raw_sql(include_str!("../migrations/0071_workspace_agreements.sql"))
            .execute(&pool)
            .await
            .unwrap();
        sqlx::raw_sql("INSERT INTO zuse_brokeboy_agreement_terms VALUES('limited','{\"maxConcurrentMachines\":1,\"capabilities\":{\"hostedCompute\":true}}',0); INSERT INTO zuse_brokeboy_workspace_agreements VALUES('organization:team',1,'limited',0,NULL,'fixture','{}','test',0)").execute(&pool).await.unwrap();
        let owner = "organization:team";
        let mut tx = pool.begin().await.unwrap();
        require_hosted_creation_capacity(&mut tx, owner, 10)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        sqlx::query("INSERT INTO api_cloud_workspaces VALUES('one',$1,'ready','queued')")
            .bind(owner)
            .execute(&pool)
            .await
            .unwrap();
        let mut tx = pool.begin().await.unwrap();
        require_capacity(&mut tx, owner, 10).await.unwrap();
        tx.commit().await.unwrap(); // retry does not add another computer
        let mut tx = pool.begin().await.unwrap();
        require_hosted_execution_capacity(&mut tx, owner, Some("one"), 10)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let mut tx = pool.begin().await.unwrap();
        assert_eq!(
            require_hosted_creation_capacity(&mut tx, owner, 10)
                .await
                .unwrap_err()
                .code,
            "workspace_machine_limit_reached"
        );
        tx.rollback().await.unwrap();
        sqlx::raw_sql("UPDATE api_cloud_workspaces SET desired_state='paused',state='paused'; INSERT INTO api_cloud_workspaces VALUES('two','organization:team','paused','paused')").execute(&pool).await.unwrap();
        let resume = |id: &'static str| {
            let pool = pool.clone();
            async move {
                let mut tx = pool.begin().await.unwrap();
                let allowed = require_hosted_execution_capacity(&mut tx, owner, Some(id), 10)
                    .await
                    .is_ok();
                if allowed {
                    sqlx::query("UPDATE api_cloud_workspaces SET state='provisioning',desired_state='ready' WHERE workspace_id=$1").bind(id).execute(&mut *tx).await.unwrap();
                    tx.commit().await.unwrap();
                }
                allowed
            }
        };
        let (one, two) = tokio::join!(resume("one"), resume("two"));
        assert_ne!(one, two);
        pool.close().await;
        sqlx::raw_sql(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
        admin.close().await;
    }
}
