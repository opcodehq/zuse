//! Embedded billing. Resource accounting, machine-minute allowances and legacy
//! invoice credit remain host-owned.
mod agreements;
mod closing;
mod commerce;
mod cutover;
pub(crate) use cutover::CUTOVER_ACCOUNT_TABLES;
mod cutover_resources;
mod financial_identity;
mod follow_up;
mod models;
mod projection;
mod restricted_portal;
mod seats;
pub(in crate::billing) use follow_up::FollowUps;
pub(crate) use models::validate_reservation;
pub use models::{MODEL_HOLD_MS, ModelReservation};

use super::BillingControl;
use crate::error::ApiError;
use brokeboy::{
    Billing, BillingOptions,
    core::{
        BillingError,
        models::{DatabaseConnection, Environment},
        schema::Dialect,
    },
    provider::{PaymentProvider, Providers},
};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{collections::HashSet, sync::Arc};

pub const MIGRATION: &str = include_str!("../../../migrations/0032_brokeboy.sql");
/// Prepaid USD balance for Zuse-billed models. Cloud computers never draw on
/// it: they use the period's machine-minute allowance.
pub const CREDIT_WALLET: &str = "zuse-usd";
/// Catalog plans that grant cloud computers.
pub(super) fn cloud_plan(id: &Value) -> bool {
    id.as_str()
        .is_some_and(|id| zuse_protocol::cloud_billing::plans::CLOUD_OFFERS.contains(&id))
}
/// Monthly price, in whole dollars, each public cloud plan must have.
fn compute_price(id: &str) -> Option<&'static str> {
    use zuse_protocol::cloud_billing::plans;
    match id {
        plans::CLOUD_OFFER => Some("20"),
        plans::CLOUD_MAX_OFFER => Some("50"),
        plans::CLOUD_MAX_2X_OFFER => Some("100"),
        plans::CLOUD_MAX_4X_OFFER => Some("200"),
        _ => None,
    }
}

pub struct NativeBilling {
    engine: financial_identity::FinancialEngine,
    environment: Environment,
    provider: Arc<dyn PaymentProvider>,
    accounts: HashSet<String>,
    default_provider: String,
    return_origin: String,
    automatic_tax: bool,
    portal_configuration: Option<String>,
    pub(in crate::billing) signer: Option<crate::tickets::TicketSigner>,
}

pub(super) fn failure(error: BillingError) -> ApiError {
    // Provider diagnostics can contain customer data; only expose our bounded error vocabulary.
    match error.code.as_str() {
        "invalid_signature" | "environment_mismatch" => {
            ApiError::unauthorized("invalid_billing_event")
        }
        "insufficient_balance" | "spend_limit_exceeded" => {
            ApiError::forbidden("prepaid_credit_exhausted")
        }
        "customer_mapping_conflict" => {
            ApiError::conflict("billing_customer_reconciliation_required")
        }
        "idempotency_conflict" | "settlement_conflict" => {
            ApiError::conflict("billing_idempotency_conflict")
        }
        "customer_not_found" => ApiError::conflict("billing_enrollment_required"),
        _ => ApiError::unavailable("billing_operation_incomplete"),
    }
}
pub(super) fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str, ApiError> {
    v[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::unavailable("invalid_billing_result"))
}
fn env_required(key: &str) -> anyhow::Result<String> {
    std::env::var(key)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("{key} is required for embedded billing"))
}
pub(super) fn secure_url(value: &str) -> Result<(), ApiError> {
    let url =
        reqwest::Url::parse(value).map_err(|_| ApiError::unavailable("invalid_billing_url"))?;
    #[cfg(feature = "local-acceptance")]
    if crate::local_acceptance::loopback_http(&url) {
        return Ok(());
    }
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(ApiError::unavailable("invalid_billing_url"));
    }
    Ok(())
}
impl NativeBilling {
    /// Opens its own SQLx pool. Schema/catalog changes are explicit operator actions.
    pub async fn from_env(database_url: &str) -> anyhow::Result<Option<Self>> {
        let accounts: HashSet<String> = std::env::var("ZUSE_BROKEBOY_ACCOUNTS")
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        if accounts.is_empty() {
            return Ok(None);
        }
        let environment = match env_required("BROKEBOY_ENVIRONMENT")?.as_str() {
            "test" => Environment::Test,
            "live" => Environment::Live,
            _ => anyhow::bail!("BROKEBOY_ENVIRONMENT must be test or live"),
        };
        let allowed =
            crate::access_policy::Accounts::from_env("ZUSE_CLOUD_BILLING_WRITE_ACCOUNTS")?;
        anyhow::ensure!(
            accounts.iter().all(|account| allowed.contains(account)),
            "Embedded billing accounts must have billing writer ownership"
        );
        for account in &accounts {
            brokeboy::core::error::identifier(account)
                .map_err(|_| anyhow::anyhow!("Invalid embedded billing account"))?;
        }
        let default_provider =
            std::env::var("BILLING_DEFAULT_PROVIDER").unwrap_or_else(|_| "stripe".into());
        let mut adapters: Vec<Arc<dyn PaymentProvider>> = vec![];
        if let Ok(key) = std::env::var("STRIPE_SECRET_KEY") {
            let mut options =
                brokeboy::stripe::StripeOptions::new(key, env_required("STRIPE_WEBHOOK_SECRET")?);
            options.environment = environment;
            #[cfg(feature = "local-acceptance")]
            {
                anyhow::ensure!(
                    environment == Environment::Test,
                    "Local billing requires test mode"
                );
                options.api_base = crate::local_acceptance::directory_origin()?
                    .join("v1")?
                    .into();
            }
            adapters.push(Arc::new(brokeboy::stripe::Stripe::new(options).map_err(
                |_| anyhow::anyhow!("Invalid embedded Stripe configuration"),
            )?));
        }
        if let Some(stripe) = adapters.pop() {
            adapters.push(
                seats::SeatStripe::wrap(stripe, env_required("STRIPE_SECRET_KEY")?)
                    .map_err(|e| anyhow::anyhow!("{}", e.code))?,
            );
        }
        let portal_configuration = std::env::var("STRIPE_WORKSPACE_PORTAL_CONFIGURATION")
            .ok()
            .filter(|s| !s.trim().is_empty());
        if let Some(configuration) = &portal_configuration {
            let stripe = adapters
                .pop()
                .ok_or_else(|| anyhow::anyhow!("Restricted portal requires Stripe"))?;
            let key = env_required("STRIPE_SECRET_KEY")?;
            adapters.push(
                restricted_portal::RestrictedPortal::wrap(stripe, key, configuration.clone())
                    .map_err(|e| anyhow::anyhow!("{}", e.code))?,
            );
        }
        if let Ok(key) = std::env::var("POLAR_ACCESS_TOKEN") {
            let mut options =
                brokeboy::polar::PolarOptions::new(key, env_required("POLAR_WEBHOOK_SECRET")?);
            options.environment = environment;
            options.legacy_literal_secret =
                std::env::var("POLAR_LEGACY_LITERAL_SECRET").as_deref() == Ok("true");
            adapters.push(Arc::new(brokeboy::polar::Polar::new(options).map_err(
                |_| anyhow::anyhow!("Invalid embedded Polar configuration"),
            )?));
        }
        let provider: Arc<dyn PaymentProvider> = Arc::new(
            Providers::new(default_provider.clone(), adapters)
                .map_err(|_| anyhow::anyhow!("Embedded payment processor unavailable"))?,
        );
        let return_origin = env_required("API_ISSUER")?;
        secure_url(&return_origin).map_err(|_| anyhow::anyhow!("Invalid billing return origin"))?;
        let signer = if std::env::var("MACHINE_LIVE_CHECKOUT_ENABLED").as_deref() == Ok("true") {
            Some(
                crate::tickets::TicketSigner::from_jwk(
                    &env_required("RELAY_MINT_PRIVATE_JWK")?,
                    &return_origin,
                )
                .map_err(|_| anyhow::anyhow!("Invalid checkout signing configuration"))?,
            )
        } else {
            None
        };
        let engine = Billing::open(
            DatabaseConnection {
                driver: Dialect::Postgres,
                url: database_url.into(),
                // The embedded engine opens its own pool from the URL. It runs
                // only for ZUSE_BROKEBOY_ACCOUNTS (staging), outside the
                // process budget; keep it small.
                max_connections: Some(2),
                acquire_timeout_ms: Some(5000),
            },
            BillingOptions {
                environment,
                provider: Some(provider.clone()),
                owns_provider: true,
                ..Default::default()
            },
        )
        .await
        .map_err(|_| anyhow::anyhow!("Cannot open embedded billing database"))?;
        engine
            .call("diagnostics.doctor", json!({}))
            .await
            .map_err(|_| {
                anyhow::anyhow!(
                    "Apply migration 0032_brokeboy.sql before enabling embedded billing"
                )
            })?;
        Ok(Some(Self {
            engine: engine.into(),
            environment,
            provider,
            accounts,
            default_provider,
            return_origin: return_origin.trim_end_matches('/').into(),
            automatic_tax: std::env::var("STRIPE_AUTOMATIC_TAX_ENABLED").as_deref() != Ok("false"),
            signer,
            portal_configuration,
        }))
    }
    pub async fn close(&self) -> Result<(), ApiError> {
        self.engine.close().await.map_err(failure)
    }
    pub async fn publish_catalog(
        &self,
        catalog: Value,
        expected_revision: i64,
    ) -> Result<Value, ApiError> {
        agreements::require_regular_catalog(&catalog)?;
        for plan in catalog["plans"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|p| cloud_plan(&p["id"]))
        {
            self.validate_compute_plan(plan)?;
        }
        self.engine
            .call(
                "catalog.publish",
                json!({"catalog":catalog,"expectedRevision":expected_revision}),
            )
            .await
            .map_err(failure)
    }
    pub(super) fn validate_compute_plan(&self, plan: &Value) -> Result<(), ApiError> {
        // Host resource accounting owns the machine-minute allowance. Do not
        // sell a catalog variant the period terms cannot represent.
        let Some(amount) = plan["id"].as_str().and_then(compute_price) else {
            return Err(ApiError::conflict("billing_compute_catalog_mismatch"));
        };
        if plan["amount"] != amount
            || plan["currency"] != "usd"
            || plan["interval"] != "month"
            || plan["kind"] != "subscription"
        {
            return Err(ApiError::conflict("billing_compute_catalog_mismatch"));
        }
        // No metered overage and no wallet grant: periods stop at their allowance.
        if plan["stripeMeterPriceIds"]
            .as_object()
            .is_some_and(|m| !m.is_empty())
            || plan["items"]
                .as_array()
                .is_some_and(|items| !items.is_empty())
        {
            return Err(ApiError::conflict("billing_compute_catalog_mismatch"));
        }
        Ok(())
    }
    pub(super) async fn enrolled(&self, pool: &PgPool, owner: &str) -> Result<bool, ApiError> {
        self.engine.refresh(pool, owner).await?;
        let bindings: bool = crate::db::schema::present(
            pool,
            "SELECT to_regclass('zuse_brokeboy_financial_bindings') IS NOT NULL",
        )
        .await?;
        if bindings && sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM zuse_brokeboy_financial_bindings WHERE financial_owner=$1 AND workspace_owner<>$1)").bind(owner).fetch_one(pool).await? {
            return Err(ApiError::conflict("billing_workspace_migration_required"));
        }
        // Always read the durable marker, including accounts removed from the allowlist.
        let state: Option<String> =
            sqlx::query_scalar("SELECT state FROM zuse_brokeboy_accounts WHERE account_id=$1")
                .bind(owner)
                .fetch_optional(pool)
                .await?;
        if state.is_some() && (!self.accounts.contains(owner) || state.as_deref() != Some("active"))
        {
            return Err(ApiError::conflict("billing_enrollment_incomplete"));
        }
        Ok(state.is_some())
    }
}
impl BillingControl {
    pub fn with_native_billing(mut self, billing: NativeBilling) -> Self {
        self.native = Some(Arc::new(billing));
        self
    }
    pub async fn connect_native_from_env(self, database_url: &str) -> anyhow::Result<Self> {
        match NativeBilling::from_env(database_url).await? {
            Some(native) => Ok(self.with_native_billing(native)),
            None => {
                // A removed configuration must never silently reactivate a legacy writer.
                let exists: bool =
                    sqlx::query_scalar("SELECT to_regclass('zuse_brokeboy_accounts') IS NOT NULL")
                        .fetch_one(&self.pool)
                        .await?;
                if exists {
                    let mut count: i64 = sqlx::query_scalar(
                        "SELECT COUNT(*) FROM zuse_brokeboy_accounts WHERE ($1::text[] IS NULL OR account_id=ANY($1))",
                    )
                    .bind(self.accounts.filter())
                    .fetch_one(&self.pool)
                    .await?;
                    let bindings: bool = sqlx::query_scalar(
                        "SELECT to_regclass('zuse_brokeboy_financial_bindings') IS NOT NULL",
                    )
                    .fetch_one(&self.pool)
                    .await?;
                    if bindings {
                        count+=sqlx::query_scalar::<_,i64>("SELECT COUNT(*) FROM zuse_brokeboy_financial_bindings WHERE ($1::text[] IS NULL OR financial_owner=ANY($1) OR workspace_owner=ANY($1))").bind(self.accounts.filter()).fetch_one(&self.pool).await?;
                    }
                    anyhow::ensure!(
                        count == 0,
                        "Embedded billing enrollment exists; restore ZUSE_BROKEBOY_ACCOUNTS before starting the billing writer"
                    );
                }
                Ok(self)
            }
        }
    }
    pub(in crate::billing) async fn has_native_enrollment(
        &self,
        owner: &str,
    ) -> Result<bool, ApiError> {
        let Some(native) = &self.native else {
            return Ok(false);
        };
        match native.enrolled(&self.pool, owner).await {
            Ok(enrolled) => Ok(enrolled),
            Err(error) if error.code == "billing_workspace_migration_required" => Ok(true),
            Err(error) => Err(error),
        }
    }
    pub async fn close_native_billing(&self) -> Result<(), ApiError> {
        if let Some(native) = &self.native {
            native.close().await?;
        }
        Ok(())
    }
    pub async fn publish_native_catalog(
        &self,
        catalog: Value,
        expected_revision: i64,
    ) -> Result<Value, ApiError> {
        self.native
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("embedded_billing_disabled"))?
            .publish_catalog(catalog, expected_revision)
            .await
    }
    pub async fn native_operation(
        &self,
        owner: &str,
        operation: &str,
        retry: bool,
    ) -> Result<Value, ApiError> {
        let native = self
            .native_for(owner)
            .await?
            .ok_or_else(|| ApiError::unavailable("embedded_billing_disabled"))?;
        let tx = self.owned_transaction(owner).await?;
        let mut input = json!({"customerId":owner,"operationId":operation});
        if retry {
            input["idempotencyKey"] = json!(uuid::Uuid::new_v4().to_string());
        }
        let result = native
            .engine
            .call(
                if retry {
                    "operations.retry"
                } else {
                    "operations.get"
                },
                input,
            )
            .await
            .map_err(failure)?;
        tx.commit().await?;
        Ok(result)
    }
    pub async fn native_maintenance(&self) -> Result<Value, ApiError> {
        let Some(native) = &self.native else {
            return Ok(json!({"enabled":false}));
        };
        let mut reports = vec![];
        for owner in &native.accounts {
            if let Some(report) = self.maintain_native_account(owner).await? {
                reports.push(report);
            }
        }
        Ok(json!({"enabled":true,"reports":reports}))
    }
    /// Engine work, subscription projection and expired model reservations
    /// for one enrolled account.
    /// `None` when the account is not active. The engine report's `more` is
    /// true when its work limit was reached.
    pub(in crate::billing) async fn maintain_native_account(
        &self,
        owner: &str,
    ) -> Result<Option<Value>, ApiError> {
        // Resolve the durable financial alias before taking the write fence.
        let native = match self.native_for(owner).await {
            Ok(Some(native)) => native,
            Ok(None) => return Ok(None),
            // The old financial ID remains in the allowlist after cutover.
            Err(error) if error.code == "billing_workspace_migration_required" => return Ok(None),
            Err(error) => return Err(error),
        };
        self.recover_model_requests(owner).await?;
        let tx = self.owned_transaction(owner).await?;
        let result = native
            .engine
            .call("maintenance.run", json!({"customerId":owner,"limit":100}))
            .await
            .map_err(failure)?;
        tx.commit().await?;
        let now = chrono::Utc::now().timestamp_millis();
        self.expire_workspace_agreement(owner, now).await?;
        self.sync_native_subscriptions(owner).await?;
        self.sync_expired_model_requests(owner).await?;
        Ok(Some(result))
    }
    /// Earliest instant after `floor` at which time alone changes embedded
    /// billing state for an enrolled account: engine work becoming available,
    /// or a model reservation, credit grant or subscription period expiring.
    /// Unfinished model request transitions retry a minute after `floor`.
    /// One statement over indexed rows; `None` when embedded billing is off or
    /// nothing is scheduled.
    pub async fn native_next_due(&self, floor: i64) -> Result<Option<i64>, ApiError> {
        let Some(native) = &self.native else {
            return Ok(None);
        };
        let accounts: Vec<String> = native.accounts.iter().cloned().collect();
        self.native_due_for(&accounts, floor).await
    }
    pub(in crate::billing) async fn native_due_for(
        &self,
        accounts: &[String],
        floor: i64,
    ) -> Result<Option<i64>, ApiError> {
        let Some(native) = &self.native else {
            return Ok(None);
        };
        let has_bindings: bool = crate::db::schema::present(
            &self.pool,
            "SELECT to_regclass('zuse_brokeboy_financial_bindings') IS NOT NULL",
        )
        .await?;
        let owners: Vec<String> = if has_bindings {
            sqlx::query_scalar("SELECT COALESCE(b.financial_owner, a.owner) FROM unnest($1::text[]) a(owner) LEFT JOIN zuse_brokeboy_financial_bindings b ON b.workspace_owner=a.owner")
                .bind(accounts)
                .fetch_all(&self.pool)
                .await?
        } else {
            accounts.to_vec()
        };
        let scopes: Vec<String> = owners
            .iter()
            .map(|account| format!("{}:c:{account}", native.environment.name()))
            .collect();
        Ok(sqlx::query_scalar(NEXT_DUE)
            .bind(accounts)
            .bind(&scopes)
            .bind(floor)
            .fetch_one(&self.pool)
            .await?)
    }
}
/// Engine records keep their times inside JSON text. Only active grants, held
/// reservations and active subscriptions change state when a time passes;
/// work rows carry an indexed `due` (`availableAt`, or the lease of running
/// work). The work states are the ones the engine's maintenance picks up.
const NEXT_DUE: &str = "SELECT LEAST(\
 (SELECT MIN(expires_at) FROM zuse_brokeboy_model_requests WHERE account_id=ANY($1) AND state='held' AND expires_at>$3),\
 (SELECT $3+60000 WHERE EXISTS(SELECT 1 FROM zuse_brokeboy_model_requests WHERE account_id=ANY($1) AND state IN ('reserving','increasing','settling','releasing'))),\
 (SELECT MIN(due) FROM brokeboy_work WHERE scope=ANY($2) AND state IN ('processing','internal_pending','internal_failed','meter_pending','meter_failed','pending','failed') AND due>$3),\
 (SELECT MIN((r.d->>k)::numeric)::bigint FROM (\
 SELECT data::jsonb AS d,ARRAY['expiresAt'] AS ks FROM brokeboy_grants WHERE scope=ANY($2) AND state='active' \
 UNION ALL SELECT data::jsonb,ARRAY['expiresAt'] FROM brokeboy_reservations WHERE scope=ANY($2) AND state='held' \
 UNION ALL SELECT data::jsonb,ARRAY['periodEnd','paidThrough','graceThrough'] FROM brokeboy_subscriptions WHERE scope=ANY($2) AND state='active'\
 ) r CROSS JOIN LATERAL unnest(r.ks) AS k WHERE jsonb_typeof(r.d->k)='number' AND (r.d->>k)::numeric>$3))";
impl crate::store::Store {
    pub async fn close_native_billing(&self) -> Result<(), ApiError> {
        if let Some(control) = &self.billing {
            control.close_native_billing().await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
