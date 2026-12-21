//! Closing a workspace: no new checkouts once deletion starts, outstanding
//! liabilities, and cancelling its subscription.
use super::*;
use sqlx::{Postgres, Transaction};
pub(super) async fn closing(
    tx: &mut Transaction<'_, Postgres>,
    owner: &str,
) -> Result<bool, ApiError> {
    let installed: bool =
        sqlx::query_scalar("SELECT to_regclass('zuse_workspace_deletions') IS NOT NULL")
            .fetch_one(&mut **tx)
            .await?;
    if !installed {
        return Ok(false);
    }
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM zuse_workspace_deletions WHERE organization_id=$1)",
    )
    .bind(owner.strip_prefix("organization:").unwrap_or(owner))
    .fetch_one(&mut **tx)
    .await?)
}
impl BillingControl {
    pub(crate) async fn workspace_financial_liabilities(
        &self,
        owner: &str,
    ) -> Result<Value, ApiError> {
        let has_native = self.native_for(owner).await?.is_some();
        let (invoice_status_known, unpaid, financial) = if has_native {
            let tx = self.owned_transaction(owner).await?;
            tx.commit().await?;
            let financial = self.financial_customer_owner(owner).await?;
            let invoice_key = format!("closure-invoices:{}", uuid::Uuid::new_v4());
            let invoices = self
                .native_payment(
                    owner,
                    &invoice_key,
                    "commerce.invoices",
                    json!({"customerId":owner,"provider":"stripe","idempotencyKey":invoice_key}),
                )
                .await?;
            let invoice_status_known = invoices["status"] == "done"
                && invoices["result"]["invoices"].is_array()
                && invoices["result"]["hasMore"] == false;
            let unpaid = invoices["result"]["invoices"]
                .as_array()
                .map(|rows| {
                    rows.iter()
                        .filter(|invoice| {
                            !matches!(invoice["status"].as_str(), Some("paid" | "void"))
                        })
                        .count()
                })
                .unwrap_or(0);
            (invoice_status_known, unpaid, Some(financial))
        } else {
            let customers: Vec<String> = if sqlx::query_scalar::<_, bool>(
                "SELECT to_regclass('api_stripe_customers') IS NOT NULL",
            )
            .fetch_one(&self.pool)
            .await?
            {
                sqlx::query_scalar(
                    "SELECT customer_id FROM api_stripe_customers WHERE account_id=$1 AND customer_id IS NOT NULL",
                )
                .bind(owner)
                .fetch_all(&self.pool)
                .await?
            } else {
                vec![]
            };
            if customers.is_empty() {
                (true, 0, None)
            } else if let Some(stripe) = self
                .payments
                .as_ref()
                .and_then(|p| p.providers.get("stripe"))
            {
                let unpaid = stripe.unpaid_invoices(owner, &customers).await?;
                (true, unpaid, None)
            } else {
                (false, 0, None)
            }
        };
        let mut pending = if let Some(financial) = financial {
            sqlx::query_scalar::<_, Value>("SELECT jsonb_build_object('models',(SELECT count(*) FROM zuse_brokeboy_model_requests WHERE account_id=$1 AND state NOT IN ('settled','released','failed')),'nativeWork',(SELECT count(*) FROM brokeboy_work WHERE scope IN ('test:c:'||$2,'live:c:'||$2) AND state<>'done'),'walletReservations',(SELECT count(*) FROM brokeboy_reservations WHERE scope IN ('test:c:'||$2,'live:c:'||$2) AND state NOT IN ('settled','released','expired')),'meterExports',(SELECT count(*) FROM api_cloud_billing_outbox WHERE account_id=$1 AND acknowledged_at IS NULL),'storage',(SELECT count(*) FROM api_cloud_snapshots WHERE account_id=$1 AND (state<>'deleted' OR ((record->>'retainedAtMs')::bigint IS NOT NULL AND ((record->>'stoppedAtMs')::bigint IS NULL OR COALESCE((record->>'checkpointAtMs')::bigint,(record->>'retainedAtMs')::bigint)<(record->>'stoppedAtMs')::bigint)))))").bind(owner).bind(financial).fetch_one(&self.pool).await?
        } else {
            let outbox: i64 = if sqlx::query_scalar::<_, bool>(
                "SELECT to_regclass('api_cloud_billing_outbox') IS NOT NULL",
            )
            .fetch_one(&self.pool)
            .await?
            {
                sqlx::query_scalar("SELECT count(*) FROM api_cloud_billing_outbox WHERE account_id=$1 AND acknowledged_at IS NULL")
                    .bind(owner)
                    .fetch_one(&self.pool)
                    .await?
            } else {
                0
            };
            let storage: i64 = if sqlx::query_scalar::<_, bool>(
                "SELECT to_regclass('api_cloud_snapshots') IS NOT NULL",
            )
            .fetch_one(&self.pool)
            .await?
            {
                sqlx::query_scalar("SELECT count(*) FROM api_cloud_snapshots WHERE account_id=$1 AND (state<>'deleted' OR ((record->>'retainedAtMs')::bigint IS NOT NULL AND ((record->>'stoppedAtMs')::bigint IS NULL OR COALESCE((record->>'checkpointAtMs')::bigint,(record->>'retainedAtMs')::bigint)<(record->>'stoppedAtMs')::bigint)))")
                    .bind(owner)
                    .fetch_one(&self.pool)
                    .await?
            } else {
                0
            };
            json!({"models":0,"nativeWork":0,"walletReservations":0,"meterExports":outbox,"storage":storage})
        };
        pending["invoices"] = json!(unpaid);
        let ready = pending
            .as_object()
            .is_some_and(|v| v.values().all(|n| n.as_i64() == Some(0)));
        Ok(
            json!({"readyToClose":ready && invoice_status_known,"pending":pending,"invoiceStatusKnown":invoice_status_known}),
        )
    }
    pub(crate) async fn cancel_workspace_subscription(
        &self,
        owner: &str,
        key: &str,
        now: i64,
    ) -> Result<Value, ApiError> {
        if let Some(native) = self.native_for(owner).await? {
            let tx = self.owned_transaction(owner).await?;
            tx.commit().await?;
            let subscriptions = native
                .engine
                .call("subscriptions.list", json!({"customerId":owner}))
                .await
                .map_err(failure)?;
            for sub in subscriptions
                .as_array()
                .ok_or_else(|| ApiError::unavailable("invalid_billing_result"))?
            {
                if matches!(
                    sub["status"].as_str(),
                    Some("active" | "past_due" | "trialing" | "paused")
                ) {
                    let id = text(sub, "id")?;
                    let result=self.native_payment(owner,&format!("{key}:{id}"),"subscriptions.cancel",json!({"customerId":owner,"subscriptionId":id,"immediately":true,"idempotencyKey":format!("{key}:{id}")})).await?;
                    commerce::completed(&result)?;
                }
            }
        }
        // Also cancel any legacy/entitlement-tracked subscriptions and end entitlements.
        self.cancel_account(owner, now).await?;
        self.workspace_financial_liabilities(owner).await
    }
}
