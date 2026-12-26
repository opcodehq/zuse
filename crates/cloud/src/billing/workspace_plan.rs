//! Single source of truth for active workspace plans, credit eligibility, and
//! separate Boundless add-on entitlements.
use crate::error::ApiError;
use zuse_protocol::cloud_billing::plans::{BOUNDLESS_ADDON_KIND, PlanId};

/// Which optional tables this database has, asked once per check.
struct Tables {
    personal_moves: bool,
    billing: bool,
    agreements: bool,
}
impl Tables {
    async fn read(connection: &mut sqlx::PgConnection) -> Result<Self, ApiError> {
        let (personal_moves, billing, agreements) = sqlx::query_as("SELECT to_regclass('zuse_personal_workspace_migrations') IS NOT NULL,to_regclass('api_entitlements') IS NOT NULL AND to_regclass('api_cloud_billing_periods') IS NOT NULL,to_regclass('zuse_brokeboy_workspace_agreements') IS NOT NULL")
            .fetch_one(connection)
            .await?;
        Ok(Self {
            personal_moves,
            billing,
            agreements,
        })
    }
}

async fn active_plan_in(
    connection: &mut sqlx::PgConnection,
    tables: &Tables,
    owner: &str,
    now: i64,
    plans: &[&str],
) -> Result<Option<PlanId>, ApiError> {
    let ended_agreement = if tables.agreements {
        " AND NOT EXISTS(SELECT 1 FROM (SELECT plan_id,ends_at FROM zuse_brokeboy_workspace_agreements
             WHERE account_id=$1 AND effective_at<=$2 ORDER BY effective_at DESC LIMIT 1) a
             WHERE a.plan_id=e.offer_id AND a.ends_at IS NOT NULL AND a.ends_at<=$2)"
    } else {
        ""
    };
    let plan: Option<String> = sqlx::query_scalar(&format!(
        "SELECT p.plan_id FROM api_entitlements e
         JOIN api_cloud_billing_periods p
           ON p.account_id=e.account_id AND p.provider_subscription_id=e.provider_subscription_id
          AND p.billing_provider=e.provider
         WHERE e.account_id=$1 AND e.kind='cloud-workspace'
           AND e.status IN ('active','ended') AND e.period_start<=$2 AND e.paid_through>$2
           AND p.period_start<=$2 AND p.period_end>$2 AND p.plan_id=ANY($3){ended_agreement}
         ORDER BY p.period_start DESC
         LIMIT 1"
    ))
    .bind(owner)
    .bind(now)
    .bind(plans)
    .fetch_optional(connection)
    .await?;
    Ok(plan.as_deref().and_then(PlanId::parse))
}

/// Active workspace plan across all known plan tiers, respecting ended agreements.
pub(crate) async fn active_plan(
    connection: &mut sqlx::PgConnection,
    owner: &str,
    now: i64,
) -> Result<Option<PlanId>, ApiError> {
    let tables = Tables::read(&mut *connection).await?;
    active_plan_in(connection, &tables, owner, now, &all_plans()).await
}
fn all_plans() -> Vec<&'static str> {
    PlanId::ALL.into_iter().map(PlanId::as_str).collect()
}

/// Whether `owner` pays for a non-trial workspace plan.
async fn paid_subscription_in(
    connection: &mut sqlx::PgConnection,
    tables: &Tables,
    owner: &str,
    now: i64,
) -> Result<bool, ApiError> {
    let plans: Vec<&str> = PlanId::ALL
        .into_iter()
        .filter(|plan| *plan != PlanId::CloudTrial)
        .map(PlanId::as_str)
        .collect();
    Ok(active_plan_in(connection, tables, owner, now, &plans)
        .await?
        .is_some())
}

#[cfg(test)]
pub(crate) async fn paid_subscription(
    connection: &mut sqlx::PgConnection,
    owner: &str,
    now: i64,
) -> Result<bool, ApiError> {
    let tables = Tables::read(&mut *connection).await?;
    paid_subscription_in(connection, &tables, owner, now).await
}

/// Whether `owner` may use credit models (any active plan period, trials included).
pub(crate) async fn credit_eligible(
    connection: &mut sqlx::PgConnection,
    owner: &str,
    now: i64,
) -> Result<bool, ApiError> {
    Ok(active_plan(connection, owner, now).await?.is_some())
}

pub(crate) async fn require_credit_eligible(
    connection: &mut sqlx::PgConnection,
    owner: &str,
    now: i64,
) -> Result<(), ApiError> {
    if credit_eligible(connection, owner, now).await? {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "managed_inference_subscription_required",
        ))
    }
}

/// Active separate Boundless add-on offer id (e.g. `boundless-max-v1`) for `owner`.
pub(crate) async fn active_boundless_addon(
    connection: &mut sqlx::PgConnection,
    owner: &str,
    now: i64,
) -> Result<Option<String>, ApiError> {
    Ok(sqlx::query_scalar(
        "SELECT offer_id
         FROM api_entitlements
         WHERE account_id = $1
           AND kind = $2
           AND status IN ('active', 'ended')
           AND period_start <= $3
           AND paid_through > $3
         ORDER BY updated_at DESC
         LIMIT 1",
    )
    .bind(owner)
    .bind(BOUNDLESS_ADDON_KIND)
    .bind(now)
    .fetch_optional(connection)
    .await?)
}

pub(crate) async fn billing_required(
    connection: &mut sqlx::PgConnection,
    owner: &str,
    now: i64,
) -> Result<bool, ApiError> {
    if !owner.starts_with("organization:") {
        return Ok(false);
    }
    let tables = Tables::read(&mut *connection).await?;
    billing_required_in(connection, &tables, owner, now).await
}

async fn billing_required_in(
    connection: &mut sqlx::PgConnection,
    tables: &Tables,
    owner: &str,
    now: i64,
) -> Result<bool, ApiError> {
    let Some(org) = owner.strip_prefix("organization:") else {
        return Ok(false);
    };
    // A migrated personal space remains personal even though its owner is an organization.
    if tables.personal_moves {
        let personal: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_personal_workspace_migrations WHERE organization_id=$1 AND state='migrated')")
            .bind(org).fetch_one(&mut *connection).await?;
        if personal {
            return Ok(false);
        }
    }
    if !tables.billing {
        return Ok(true);
    }
    if tables.agreements {
        // Match the existing platform subscription rule for negotiated plans.
        let paid: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM (SELECT plan_id,ends_at FROM zuse_brokeboy_workspace_agreements WHERE account_id=$1 AND effective_at<=$2 ORDER BY effective_at DESC LIMIT 1) a JOIN api_entitlements e ON e.account_id=$1 AND e.offer_id=a.plan_id WHERE (a.ends_at IS NULL OR a.ends_at>$2) AND e.status IN ('active','ended') AND e.paid_through>$2)")
            .bind(owner).bind(now).fetch_one(&mut *connection).await?;
        if paid {
            return Ok(false);
        }
    }
    Ok(!paid_subscription_in(connection, tables, owner, now).await?)
}

/// Unified workspace entitlement view separating UI subscription visibility
/// (which intentionally includes settling `pending` checkouts) from compute
/// execution eligibility and credit model eligibility.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WorkspaceEntitlement {
    pub subscription_visible: bool,
    pub can_run_cloud: bool,
    pub can_use_credits: bool,
    pub execution_block: Option<&'static str>,
}

pub(crate) async fn entitlement(
    connection: &mut sqlx::PgConnection,
    owner: &str,
    now: i64,
) -> Result<WorkspaceEntitlement, ApiError> {
    let tables = Tables::read(&mut *connection).await?;
    let blocked = billing_required_in(connection, &tables, owner, now).await?;
    // Credit eligibility reads plan periods; a deployment without the billing
    // tables has no plan, so it never grants credits (and never errors).
    let can_use_credits = tables.billing
        && active_plan_in(&mut *connection, &tables, owner, now, &all_plans())
            .await?
            .is_some();
    // Same rule the subscription badge always used: a settling checkout shows
    // as subscribed, an ended plan only until its paid period runs out.
    let subscription_visible: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM api_entitlements
         WHERE account_id=$1 AND kind='cloud-workspace'
           AND (status='pending'
                OR (status IN ('active','grace') AND (paid_through IS NULL OR paid_through>$2))
                OR (status='ended' AND paid_through>$2)))",
    )
    .bind(owner)
    .bind(now)
    .fetch_one(&mut *connection)
    .await?;
    Ok(WorkspaceEntitlement {
        subscription_visible,
        can_run_cloud: !blocked,
        can_use_credits,
        execution_block: blocked
            .then_some(zuse_protocol::workspace_account::WORKSPACE_PLAN_REQUIRED),
    })
}

pub(crate) async fn require_plan(
    connection: &mut sqlx::PgConnection,
    owner: &str,
    now: i64,
) -> Result<(), ApiError> {
    if billing_required(connection, owner, now).await? {
        Err(ApiError::forbidden(
            zuse_protocol::workspace_account::WORKSPACE_PLAN_REQUIRED,
        ))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::response::IntoResponse;

    #[tokio::test]
    async fn plan_error_keeps_its_typed_wire_code() {
        let response =
            ApiError::forbidden(zuse_protocol::workspace_account::WORKSPACE_PLAN_REQUIRED)
                .into_response();
        assert_eq!(response.status(), axum::http::StatusCode::FORBIDDEN);
        let body = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["error"], "workspace_plan_required");
    }

    #[tokio::test]
    #[ignore = "requires explicit isolated localhost PostgreSQL"]
    async fn team_requires_its_own_paid_period_and_personal_is_exempt() {
        let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL")
            .expect("isolated localhost PostgreSQL required");
        assert!(matches!(
            reqwest::Url::parse(&url).unwrap().host_str(),
            Some("localhost" | "127.0.0.1" | "::1")
        ));
        let admin = sqlx::PgPool::connect(&url).await.unwrap();
        let schema = format!("workspace_plan_{}", uuid::Uuid::new_v4().simple());
        sqlx::raw_sql(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let mut scoped = reqwest::Url::parse(&url).unwrap();
        scoped
            .query_pairs_mut()
            .append_pair("options", &format!("-csearch_path={schema}"));
        let pool = sqlx::PgPool::connect(scoped.as_str()).await.unwrap();
        crate::inference::tests::subscription_fixture(&pool).await;
        let now = 1_000_000;
        let mut db = pool.acquire().await.unwrap();
        // Buying a personal plan does not pay for a separate team.
        crate::inference::tests::fixture_subscription(&pool, "alice", "cloud", now).await;
        require_plan(&mut db, "alice", now).await.unwrap();
        require_plan(&mut db, "bob", now).await.unwrap();
        assert_eq!(
            require_plan(&mut db, "organization:team", now)
                .await
                .unwrap_err()
                .code,
            "workspace_plan_required"
        );
        crate::inference::tests::fixture_subscription(
            &pool,
            "organization:team",
            "cloud-trial",
            now,
        )
        .await;
        assert!(
            billing_required(&mut db, "organization:team", now)
                .await
                .unwrap()
        );
        sqlx::query("UPDATE api_cloud_billing_periods SET plan_id='cloud' WHERE account_id='organization:team'").execute(&pool).await.unwrap();
        require_plan(&mut db, "organization:team", now)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE api_entitlements SET status='ended' WHERE account_id='organization:team'",
        )
        .execute(&pool)
        .await
        .unwrap();
        require_plan(&mut db, "organization:team", now)
            .await
            .unwrap();
        assert!(
            billing_required(&mut db, "organization:team", now + 3_600_000)
                .await
                .unwrap()
        );
        for status in ["grace", "billing-hold"] {
            sqlx::query(
                "UPDATE api_entitlements SET status=$1 WHERE account_id='organization:team'",
            )
            .bind(status)
            .execute(&pool)
            .await
            .unwrap();
            assert!(
                billing_required(&mut db, "organization:team", now)
                    .await
                    .unwrap()
            );
        }
        sqlx::raw_sql("CREATE TABLE zuse_personal_workspace_migrations(organization_id text,state text); INSERT INTO zuse_personal_workspace_migrations VALUES('personal-org','migrated')").execute(&pool).await.unwrap();
        require_plan(&mut db, "organization:personal-org", now)
            .await
            .unwrap();
        sqlx::raw_sql("CREATE TABLE zuse_brokeboy_workspace_agreements(account_id text,plan_id text,effective_at bigint,ends_at bigint); INSERT INTO zuse_brokeboy_workspace_agreements VALUES('organization:team','partner',0,NULL); UPDATE api_entitlements SET offer_id='partner',status='active' WHERE account_id='organization:team'").execute(&pool).await.unwrap();
        require_plan(&mut db, "organization:team", now)
            .await
            .unwrap();
        sqlx::query("UPDATE zuse_brokeboy_workspace_agreements SET ends_at=$1")
            .bind(now)
            .execute(&pool)
            .await
            .unwrap();
        assert!(
            billing_required(&mut db, "organization:team", now)
                .await
                .unwrap()
        );
        drop(db);
        pool.close().await;
        sqlx::raw_sql(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
        admin.close().await;
    }
}
