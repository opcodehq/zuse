//! Team admission uses the workspace's own billing account, never a member's plan.
use crate::error::ApiError;

pub(crate) async fn billing_required(
    connection: &mut sqlx::PgConnection,
    owner: &str,
    now: i64,
) -> Result<bool, ApiError> {
    let Some(org) = owner.strip_prefix("organization:") else {
        return Ok(false);
    };
    // A migrated personal space remains personal even though its owner is an organization.
    let installed: bool =
        sqlx::query_scalar("SELECT to_regclass('zuse_personal_workspace_migrations') IS NOT NULL")
            .fetch_one(&mut *connection)
            .await?;
    if installed {
        let personal: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_personal_workspace_migrations WHERE organization_id=$1 AND state='migrated')")
            .bind(org).fetch_one(&mut *connection).await?;
        if personal {
            return Ok(false);
        }
    }
    let billing_installed: bool = sqlx::query_scalar("SELECT to_regclass('api_entitlements') IS NOT NULL AND to_regclass('api_cloud_billing_periods') IS NOT NULL")
        .fetch_one(&mut *connection).await?;
    if !billing_installed {
        return Ok(true);
    }
    let agreements: bool =
        sqlx::query_scalar("SELECT to_regclass('zuse_brokeboy_workspace_agreements') IS NOT NULL")
            .fetch_one(&mut *connection)
            .await?;
    if agreements {
        // Match the existing platform subscription rule for negotiated plans.
        let paid: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM (SELECT plan_id,ends_at FROM zuse_brokeboy_workspace_agreements WHERE account_id=$1 AND effective_at<=$2 ORDER BY effective_at DESC LIMIT 1) a JOIN api_entitlements e ON e.account_id=$1 AND e.offer_id=a.plan_id WHERE (a.ends_at IS NULL OR a.ends_at>$2) AND e.status IN ('active','ended') AND e.paid_through>$2)")
            .bind(owner).bind(now).fetch_one(&mut *connection).await?;
        if paid {
            return Ok(false);
        }
    }
    Ok(!crate::inference::paid_subscription(connection, owner, now).await?)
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
