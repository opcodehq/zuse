//! Original checkout contracts, durable Stripe customer reservations and signed receipts.
use super::*;
use crate::tickets::TicketSigner;
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Row};
use zuse_protocol::cloud_billing::plans;
pub(super) struct CheckoutSettings {
    pub(super) signer: TicketSigner,
}
pub(super) struct ProviderCheckout {
    pub offers: HashMap<String, String>,
    pub overage: Option<String>,
    pub automatic_tax: bool,
    /// One-time $1 price charged when the Cloud trial starts.
    pub trial_fee: Option<String>,
}
#[derive(Clone, Debug)]
pub struct CustomerPage {
    pub matches: Vec<String>,
    pub next_cursor: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutSummary {
    pub checkout_id: String,
    pub amount_cents: i64,
    pub currency: String,
    pub created_at_ms: i64,
    pub status: String,
}
pub(super) fn required<'a>(v: &'a Value, key: &str) -> Result<&'a str, ApiError> {
    v[key]
        .as_str()
        .filter(|v| !v.is_empty() && v.len() <= 16384)
        .ok_or_else(unavailable)
}
impl ProviderCheckout {
    pub(super) fn from_env(prefix: &str, kind: &str) -> anyhow::Result<Option<Self>> {
        let mut offers = HashMap::new();
        let mut ids = std::collections::HashSet::new();
        for (suffix, offer) in [
            ("PERSISTENT_STANDARD_V1", "persistent-standard-v1"),
            ("CLOUD_STARTER_V1", plans::CLOUD_OFFER),
            ("CLOUD_PRO_V1", plans::CLOUD_MAX_OFFER),
            ("CLOUD_MAX_2X_V1", plans::CLOUD_MAX_2X_OFFER),
            ("CLOUD_MAX_4X_V1", plans::CLOUD_MAX_4X_OFFER),
            ("BOUNDLESS_MAX_V1", plans::BOUNDLESS_MAX_OFFER),
        ] {
            // The unlimited add-on is sold only while it can be delivered.
            if offer == plans::BOUNDLESS_MAX_OFFER
                && [
                    crate::boundless::PROVISIONING_KEY_ENV,
                    crate::boundless::INFERENCE_KEY_ENV,
                ]
                .iter()
                .all(|name| std::env::var(name).map_or(true, |key| key.trim().is_empty()))
            {
                continue;
            }
            let value = std::env::var(format!("{prefix}_{kind}_{suffix}")).ok();
            if let Some(value) = value.filter(|v| !v.trim().is_empty()) {
                anyhow::ensure!(
                    ids.insert(value.clone()),
                    "Duplicate checkout offer identifier"
                );
                offers.insert(offer.into(), value);
            }
        }
        if offers.is_empty() {
            return Ok(None);
        }
        let mode = std::env::var("STRIPE_CLOUD_BILLING_MODE").unwrap_or_else(|_| "metered".into());
        anyhow::ensure!(
            prefix != "STRIPE" || matches!(mode.as_str(), "metered" | "subscription-only"),
            "Invalid Stripe cloud billing mode"
        );
        let cloud = plans::CLOUD_OFFERS
            .iter()
            .any(|offer| offers.contains_key(*offer));
        let overage = if prefix == "STRIPE" && mode == "metered" && cloud {
            let price = std::env::var("STRIPE_CLOUD_OVERAGE_PRICE_ID")
                .ok()
                .filter(|v| !v.trim().is_empty());
            let meter = std::env::var("STRIPE_CLOUD_OVERAGE_METER_ID")
                .ok()
                .filter(|v| !v.trim().is_empty());
            // Incomplete metering configuration cannot sell a metered cloud subscription.
            if price.is_none() || meter.is_none() {
                for offer in plans::CLOUD_OFFERS {
                    offers.remove(offer);
                }
                None
            } else {
                price
            }
        } else {
            None
        };
        anyhow::ensure!(
            overage.as_ref().is_none_or(|id| !ids.contains(id)),
            "Overage price cannot be a base price"
        );
        let trial_fee = (prefix == "STRIPE" && offers.contains_key(plans::CLOUD_OFFER))
            .then(|| std::env::var("STRIPE_PRICE_CLOUD_TRIAL_FEE_V1").ok())
            .flatten()
            .filter(|v| !v.trim().is_empty());
        anyhow::ensure!(
            trial_fee.as_ref().is_none_or(|id| !ids.contains(id)),
            "Trial fee cannot be a base price"
        );
        Ok(Some(Self {
            offers,
            overage,
            automatic_tax: std::env::var("STRIPE_AUTOMATIC_TAX_ENABLED").as_deref() != Ok("false"),
            trial_fee,
        }))
    }
}
impl CheckoutSummary {
    fn validate(self) -> Result<Self, ApiError> {
        if self.amount_cents < 0
            || self.amount_cents > 9_007_199_254_740_991
            || self.created_at_ms < 0
            || self.created_at_ms > 9_007_199_254_740_991
            || self.currency.len() != 3
            || !self.currency.bytes().all(|v| v.is_ascii_alphabetic())
        {
            return Err(unavailable());
        }
        Ok(self)
    }
    pub(super) fn stripe(v: &Value) -> Result<Self, ApiError> {
        Self {
            checkout_id: required(v, "id")?.into(),
            amount_cents: v["amount_total"].as_i64().unwrap_or(0),
            currency: v["currency"].as_str().unwrap_or("usd").into(),
            created_at_ms: v["created"]
                .as_i64()
                .and_then(|v| v.checked_mul(1000))
                .ok_or_else(unavailable)?,
            status: if matches!(
                v["payment_status"].as_str(),
                Some("paid" | "no_payment_required")
            ) {
                "paid"
            } else if v["status"] == "expired" {
                "failed"
            } else {
                "pending"
            }
            .into(),
        }
        .validate()
    }
    pub(super) fn polar(v: &Value) -> Result<Self, ApiError> {
        Self {
            checkout_id: required(v, "id")?.into(),
            amount_cents: v["total_amount"].as_i64().ok_or_else(unavailable)?,
            currency: required(v, "currency")?.into(),
            created_at_ms: chrono::DateTime::parse_from_rfc3339(required(v, "created_at")?)
                .map_err(|_| unavailable())?
                .timestamp_millis(),
            status: match v["status"].as_str() {
                Some("succeeded") => "paid",
                Some("open" | "confirmed") => "pending",
                _ => "failed",
            }
            .into(),
        }
        .validate()
    }
}
impl PaymentProviders {
    pub fn with_checkout(mut self, signer: TicketSigner) -> Self {
        self.checkout = Some(Arc::new(CheckoutSettings { signer }));
        self
    }
}
fn reconcile() -> ApiError {
    ApiError::conflict("billing_customer_reconciliation_required")
}
pub(super) async fn stripe_customer(
    pool: &PgPool,
    provider: &dyn PortalProvider,
    owner: &str,
    now: i64,
) -> Result<String, ApiError> {
    // Commit reservation before remote creation. Losing its reply retains the original retry key.
    sqlx::query("INSERT INTO api_stripe_customers(account_id,created_at) VALUES($1,$2) ON CONFLICT DO NOTHING").bind(owner).bind(now).execute(pool).await?;
    let mut row:Value=sqlx::query_scalar("SELECT to_jsonb(c)||jsonb_build_object('reserved_at',COALESCE(reservation_created_at,created_at)) FROM api_stripe_customers c WHERE account_id=$1").bind(owner).fetch_one(pool).await?;
    if let Some(id) = row["customer_id"].as_str() {
        provider.verify_customer(owner, id).await?;
        return Ok(id.into());
    }
    let mut generation = row["generation"].as_i64().ok_or_else(unavailable)?;
    if generation < 0 {
        return Err(reconcile());
    }
    let created = row["reserved_at"].as_i64().ok_or_else(unavailable)?;
    if now - created >= 23 * 3600000 {
        if row["recovery_complete"] != true {
            let cursor = row["recovery_cursor"].as_str();
            let page = provider.customer_page(owner, cursor).await?;
            if page.next_cursor.as_deref() == cursor && cursor.is_some() {
                return Err(reconcile());
            }
            let mut matches: Vec<String> = serde_json::from_value(row["recovery_matches"].clone())
                .map_err(|_| unavailable())?;
            for id in page.matches {
                if !matches.contains(&id) {
                    matches.push(id);
                }
                if matches.len() >= 2 {
                    break;
                }
            }
            let complete = page.next_cursor.is_none() || matches.len() > 1;
            let updated:Option<Value>=sqlx::query_scalar("UPDATE api_stripe_customers SET recovery_cursor=$3,recovery_matches=$4,recovery_complete=$5,recovery_lease_until=0,recovery_attempted_at=$6 WHERE account_id=$1 AND generation=$2 AND customer_id IS NULL AND NOT recovery_complete AND recovery_cursor IS NOT DISTINCT FROM $7 RETURNING to_jsonb(api_stripe_customers)").bind(owner).bind(generation).bind(&page.next_cursor).bind(json!(matches)).bind(complete).bind(now).bind(cursor).fetch_optional(pool).await?;
            row = updated.ok_or_else(reconcile)?;
            if !complete {
                return Err(reconcile());
            }
        }
        let matches: Vec<String> =
            serde_json::from_value(row["recovery_matches"].clone()).map_err(|_| unavailable())?;
        if matches.len() > 1 {
            return Err(reconcile());
        }
        if let Some(id) = matches.first() {
            provider.verify_customer(owner, id).await?;
            link_customer(pool, owner, id).await?;
            return Ok(id.clone());
        }
        let renewed:Option<i64>=sqlx::query_scalar("UPDATE api_stripe_customers SET generation=generation+1,reservation_created_at=$3,recovery_cursor=NULL,recovery_matches='[]'::jsonb,recovery_complete=FALSE,recovery_attempted_at=NULL,recovery_lease_until=0 WHERE account_id=$1 AND generation=$2 AND customer_id IS NULL AND recovery_complete AND recovery_matches='[]'::jsonb RETURNING generation::bigint").bind(owner).bind(generation).bind(now).fetch_optional(pool).await?;
        generation = renewed.ok_or_else(reconcile)?;
    }
    let key = if generation == 0 {
        format!("zuse-customer:{owner}")
    } else {
        format!("zuse-customer:{owner}:generation:{generation}")
    };
    let id = provider.create_customer(owner, &key).await?;
    provider.verify_customer(owner, &id).await?;
    link_customer(pool, owner, &id).await?;
    Ok(id)
}
/// The owner's live plans in `offers`, locked, with each row's version
/// (`xmin`) so a later read can tell whether any of them changed.
async fn current_plans(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    owner: &str,
    offers: &[&str],
) -> Result<Vec<sqlx::postgres::PgRow>, ApiError> {
    Ok(sqlx::query("SELECT entitlement_id,provider,provider_subscription_id,status,period_start,paid_through,offer_id,xmin::text AS version FROM api_entitlements WHERE account_id=$1 AND offer_id=ANY($2) AND status<>'ended' ORDER BY entitlement_id FOR UPDATE").bind(owner).bind(offers).fetch_all(&mut **tx).await?)
}
fn same_plans(
    before: &[sqlx::postgres::PgRow],
    after: &[sqlx::postgres::PgRow],
) -> Result<bool, ApiError> {
    let versions = |rows: &[sqlx::postgres::PgRow]| {
        rows.iter()
            .map(|row| {
                Ok((
                    row.try_get::<String, _>("entitlement_id")?,
                    row.try_get::<String, _>("version")?,
                ))
            })
            .collect::<Result<Vec<_>, sqlx::Error>>()
    };
    Ok(versions(before)? == versions(after)?)
}
async fn link_customer(pool: &PgPool, owner: &str, id: &str) -> Result<(), ApiError> {
    let owner:Option<String>=sqlx::query_scalar("UPDATE api_stripe_customers SET customer_id=$2 WHERE account_id=$1 AND (customer_id IS NULL OR customer_id=$2) RETURNING account_id").bind(owner).bind(id).fetch_optional(pool).await?;
    if owner.is_none() {
        return Err(reconcile());
    }
    Ok(())
}
impl BillingControl {
    /// The page to open: a checkout, the page that confirms starting the plan
    /// during the first week, or the billing portal to change plans. Asking
    /// for it never charges anyone.
    async fn checkout(
        &self,
        owner: &str,
        offer: &str,
        now: i64,
        key: Option<&str>,
    ) -> Result<String, ApiError> {
        let cloud = plans::CLOUD_OFFERS.contains(&offer) || offer == plans::CLOUD_TRIAL_OFFER;
        let boundless = plans::BOUNDLESS_OFFERS.contains(&offer);
        if !cloud && !boundless && offer != "persistent-standard-v1" {
            return Err(ApiError::bad_request("invalid_machine_offer"));
        }
        if owner.starts_with("organization:") && !cloud && !boundless {
            return Err(ApiError::forbidden("workspace_scope_not_supported"));
        }
        if let Some(url) = self.native_checkout(owner, offer, now, key).await? {
            return Ok(url);
        }
        self.require_workspace_capability(owner, "checkout", now)
            .await?;
        if self.workspace_agreement(owner, now).await?.is_some() {
            return Err(ApiError::forbidden(
                "workspace_agreement_managed_by_operator",
            ));
        }
        let providers = self.payments.as_ref().ok_or_else(unavailable)?;
        let settings = providers
            .checkout
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("billing_approval_pending"))?;
        if !cloud && !boundless {
            return Err(ApiError::unavailable(
                "billing_machine_processing_unavailable",
            ));
        }
        let provider = providers
            .providers
            .get(&providers.default)
            .ok_or_else(unavailable)?;
        if !provider.supports_checkout(offer) {
            return Err(ApiError::unavailable("billing_approval_pending"));
        }
        let scope_offers: &[&str] = if boundless {
            &plans::BOUNDLESS_OFFERS[..]
        } else {
            &plans::CLOUD_OFFERS[..]
        };
        // Read the owner's plans in a short transaction, ask the provider
        // about each with no connection held, then apply what it said in a
        // second short transaction that refuses if any plan changed between
        // the two (a webhook wrote it): never a transaction across a call.
        let read = {
            let mut tx = self.owned_transaction(owner).await?;
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,68130))")
                .bind(owner)
                .execute(&mut *tx)
                .await?;
            if offer == plans::CLOUD_TRIAL_OFFER {
                // One trial per workspace, a person's or a team's: never for
                // one that had a trial or a plan.
                let used: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM api_cloud_trials WHERE account_id=$1) OR EXISTS(SELECT 1 FROM api_entitlements WHERE account_id=$1 AND kind='cloud-workspace')").bind(owner).fetch_one(&mut *tx).await?;
                if used {
                    return Err(ApiError::conflict("cloud_trial_unavailable"));
                }
            }
            let rows = current_plans(&mut tx, owner, scope_offers).await?;
            tx.commit().await?;
            rows
        };
        let mut fetched = Vec::with_capacity(read.len());
        for row in &read {
            let id: Option<String> = row.try_get("provider_subscription_id")?;
            let Some(id) = id else {
                fetched.push(None);
                continue;
            };
            let original_provider: String = row.try_get("provider")?;
            let adapter = providers
                .providers
                .get(&original_provider)
                .ok_or_else(unavailable)?;
            let sub = adapter.subscription(&id).await?;
            let current: Option<String> = row.try_get("offer_id")?;
            if sub.owner != owner || sub.id != id || Some(&sub.offer) != current.as_ref() {
                return Err(ApiError::unavailable("billing_subscription_mismatch"));
            }
            fetched.push(Some((original_provider, sub)));
        }
        let mut subscribed = None;
        let mut apply = None;
        if fetched.iter().any(Option::is_some) {
            let mut tx = self.owned_transaction(owner).await?;
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,68130))")
                .bind(owner)
                .execute(&mut *tx)
                .await?;
            if !same_plans(&read, &current_plans(&mut tx, owner, scope_offers).await?)? {
                return Err(ApiError::unavailable("billing_checkout_busy"));
            }
            apply = Some(tx);
        }
        for (row, remote) in read.iter().zip(fetched) {
            let (status, through, current) = if let Some((original_provider, sub)) = remote {
                let tx = apply.as_mut().ok_or_else(unavailable)?;
                if original_provider == "stripe" {
                    let customer: Option<String> = sqlx::query_scalar(
                        "SELECT customer_id FROM api_stripe_customers WHERE account_id=$1",
                    )
                    .bind(owner)
                    .fetch_optional(&mut **tx)
                    .await?
                    .flatten();
                    if customer.is_none() || customer != sub.customer {
                        return Err(unavailable());
                    }
                }
                let entitlement: String = row.try_get("entitlement_id")?;
                // A month that was refunded or never paid for stays over.
                let known: String = row.try_get("status")?;
                let sub = sub.settled(
                    Some((
                        known.as_str(),
                        row.try_get("period_start")?,
                        row.try_get("paid_through")?,
                    )),
                    now,
                );
                let kind = if boundless {
                    plans::BOUNDLESS_ADDON_KIND
                } else {
                    "cloud-workspace"
                };
                sqlx::query("UPDATE api_entitlements SET status=$2,period_start=$3,paid_through=$4,ended_at=CASE WHEN $2='ended' AND $4<=$5 THEN COALESCE(ended_at,$5) ELSE $6 END,updated_at=$5 WHERE entitlement_id=$1").bind(entitlement).bind(&sub.status).bind(sub.period_start).bind(sub.paid_through).bind(now).bind(sub.ended_at(kind, now).filter(|end| *end > now)).execute(&mut **tx).await?;
                let current = (sub.offer.clone(), sub.trialing && !sub.canceling);
                (sub.status, Some(sub.paid_through), current)
            } else {
                (
                    row.try_get::<String, _>("status")?,
                    row.try_get::<Option<i64>, _>("paid_through")?,
                    (
                        row.try_get::<Option<String>, _>("offer_id")?
                            .unwrap_or_default(),
                        false,
                    ),
                )
            };
            if matches!(status.as_str(), "pending" | "active" | "grace")
                && through.is_none_or(|end| end > now)
            {
                subscribed = Some(current);
            }
        }
        if let Some(tx) = apply {
            tx.commit().await?;
        }
        if let Some((current, week_running)) = subscribed {
            if offer == plans::CLOUD_TRIAL_OFFER {
                return Err(ApiError::conflict("cloud_trial_unavailable"));
            }
            if week_running && offer == plans::CLOUD_OFFER && current == plans::CLOUD_OFFER {
                // Every app opens this page, so none can charge by itself.
                let mut page = Url::parse(&format!(
                    "{}/v1/billing/start-plan",
                    settings.signer.issuer()
                ))
                .map_err(|_| unavailable())?;
                page.query_pairs_mut()
                    .append_pair("t", &settings.signer.plan_start(owner, now)?);
                return Ok(page.into());
            }
            if current != offer {
                // Changing plans happens in the billing portal.
                return self.portal(owner).await;
            }
            return Err(ApiError::conflict("machine_subscription_exists"));
        }
        let customer = if provider.provider_id() == "stripe" {
            Some(stripe_customer(&self.effects_pool, provider.as_ref(), owner, now).await?)
        } else {
            None
        };
        let ticket = settings.signer.checkout(owner, offer, now)?;
        let mut success = Url::parse(&format!(
            "{}/v1/billing/checkout/complete",
            settings.signer.issuer()
        ))
        .map_err(|_| unavailable())?;
        success
            .query_pairs_mut()
            .append_pair("offer", offer)
            .append_pair("t", &ticket);
        let success = format!("{success}&checkout_id={{CHECKOUT_ID}}");
        let url = provider
            .checkout(owner, customer.as_deref(), offer, &success)
            .await?;
        secure_url(&url)?;
        Ok(url)
    }
}
impl BillingControl {
    pub(in crate::billing) fn receipt_claims(&self, ticket: &str, now: i64) -> Option<Value> {
        let native = self.native.as_ref().and_then(|n| n.signer.as_ref());
        let signer = match native {
            Some(signer) => signer,
            None => &self.payments.as_ref()?.checkout.as_ref()?.signer,
        };
        signer.verify_checkout(ticket, now).ok()
    }
}
impl Store {
    /// Whether the checkout a receipt ticket belongs to was for the $1 week.
    pub fn checkout_was_first_week(&self, ticket: &str, now: i64) -> bool {
        self.billing
            .as_ref()
            .and_then(|billing| billing.receipt_claims(ticket, now))
            .is_some_and(|claims| claims["offerId"] == plans::CLOUD_TRIAL_OFFER)
    }
    pub async fn billing_checkout(
        &self,
        owner: &str,
        offer: &str,
        now: i64,
    ) -> Result<String, ApiError> {
        self.billing_checkout_with_key(owner, offer, now, None)
            .await
    }
    pub async fn billing_checkout_with_key(
        &self,
        owner: &str,
        offer: &str,
        now: i64,
        key: Option<&str>,
    ) -> Result<String, ApiError> {
        self.billing
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("cloud_billing_writes_disabled"))?
            .checkout(owner, offer, now, key)
            .await
    }
    /// Plans for the account, with trial eligibility. Never fails on missing
    /// billing configuration: offers are then shown as unavailable.
    pub async fn plan_catalog(&self, owner: &str) -> Result<plans::PlanCatalog, ApiError> {
        let trial_used: bool = match self.billing.as_ref() {
            Some(billing) => sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM api_cloud_trials WHERE account_id=$1) OR EXISTS(SELECT 1 FROM api_entitlements WHERE account_id=$1 AND kind='cloud-workspace')").bind(owner).fetch_one(&billing.pool).await.or_else(|e| match &e {
                // Schemas before migration 0054 have no trial table.
                sqlx::Error::Database(d) if d.code().as_deref() == Some("42P01") => Ok(true),
                _ => Err(e),
            })?,
            None => true,
        };
        let public_checkout = match self.billing.as_ref() {
            Some(billing) if owner.starts_with("organization:") => {
                let now = chrono::Utc::now().timestamp_millis();
                billing.workspace_agreement(owner, now).await?.is_none()
                    && !billing.has_native_enrollment(owner).await?
            }
            _ => true,
        };
        let provider = self
            .billing
            .as_ref()
            .filter(|_| public_checkout)
            .and_then(|b| {
                let providers = b.payments.as_ref()?;
                providers.providers.get(&providers.default).cloned()
            });
        let contact = std::env::var("ZUSE_ENTERPRISE_CONTACT_URL")
            .ok()
            .filter(|v| secure_url(v).is_ok() || v.starts_with("mailto:"))
            .unwrap_or_else(|| plans::ENTERPRISE_CONTACT_FALLBACK.into());
        let mut catalog = plans::catalog(
            !trial_used,
            &|offer| {
                provider
                    .as_ref()
                    .is_some_and(|p| p.supports_checkout(offer))
            },
            &contact,
        );
        // Sold only while its keys are configured, so checkout lists it then.
        let sold = provider
            .as_ref()
            .is_some_and(|p| p.supports_checkout(plans::BOUNDLESS_MAX_OFFER));
        let subscription = self.unlimited_subscription(owner).await?;
        if sold || subscription.is_some() {
            let mut offer = plans::unlimited_offer(sold);
            offer.subscription = subscription;
            catalog.unlimited = Some(offer);
        }
        Ok(catalog)
    }
    /// The account's unlimited open models add-on as Billing shows it.
    async fn unlimited_subscription(
        &self,
        owner: &str,
    ) -> Result<Option<plans::AddonSubscription>, ApiError> {
        let Some(billing) = self.billing.as_ref() else {
            return Ok(None);
        };
        let now = chrono::Utc::now().timestamp_millis();
        let row: Option<(String, Option<i64>, Option<i64>)> = sqlx::query_as("SELECT status,paid_through,ended_at FROM api_entitlements WHERE account_id=$1 AND kind=$2 AND offer_id=ANY($3) AND (status<>'ended' OR paid_through>$4) ORDER BY updated_at DESC, entitlement_id LIMIT 1")
            .bind(owner)
            .bind(plans::BOUNDLESS_ADDON_KIND)
            .bind(&plans::BOUNDLESS_OFFERS[..])
            .bind(now)
            .fetch_optional(&billing.pool)
            .await?;
        let Some((status, paid_through, ended_at)) = row else {
            return Ok(None);
        };
        // The add-on's own state: payment trouble upstream suspends it.
        let account: Option<String> = match self.boundless.as_ref() {
            Some(boundless) => {
                let mut conn = boundless.pool.acquire().await?;
                if crate::boundless::schema_present(&mut conn, "zuse_boundless_accounts").await? {
                    sqlx::query_scalar(
                        "SELECT status FROM zuse_boundless_accounts WHERE account_id=$1",
                    )
                    .bind(owner)
                    .fetch_optional(&mut *conn)
                    .await?
                } else {
                    None
                }
            }
            None => None,
        };
        Ok(unlimited_status(
            &status,
            paid_through,
            ended_at,
            account.as_deref(),
            now,
        ))
    }
    pub async fn checkout_receipt(
        &self,
        ticket: Option<&str>,
        checkout: Option<&str>,
        now: i64,
    ) -> Option<CheckoutSummary> {
        let billing = self.billing.as_ref()?;
        let claims = billing.receipt_claims(ticket?, now)?;
        let owner = claims["sub"].as_str()?;
        let id = checkout?.trim();
        if id.is_empty() || id.len() > 1024 || id.contains('{') {
            return None;
        }
        if id.starts_with("payment:") {
            return self.billing.as_ref()?.native_receipt(owner, id).await;
        }
        let providers = billing.payments.as_ref()?;
        // Unauthenticated browser receipt lookup requires the signed account ticket.
        tokio::time::timeout(Duration::from_secs(2), async {
            for provider in std::iter::once(&providers.default).chain(
                providers
                    .providers
                    .keys()
                    .filter(|id| *id != &providers.default),
            ) {
                if let Ok(Some(summary)) = providers
                    .providers
                    .get(provider)?
                    .checkout_summary(owner, id)
                    .await
                {
                    return Some(summary);
                }
            }
            None
        })
        .await
        .ok()
        .flatten()
    }
}

#[cfg(test)]
mod tests;

/// The add-on's state from its entitlement and, once provisioned, its
/// Boundless account: canceling when it ends at a set time, suspended while
/// a payment is due or past its paid period, else active.
pub(crate) fn unlimited_status(
    status: &str,
    paid_through: Option<i64>,
    ended_at: Option<i64>,
    account: Option<&str>,
    now: i64,
) -> Option<plans::AddonSubscription> {
    use plans::AddonStatus::*;
    let through = paid_through.unwrap_or(0);
    let status = match (status, account) {
        ("ended", _) if through <= now => return None,
        ("grace" | "pending", _) | (_, Some("suspended")) => Suspended,
        _ if through <= now => Suspended,
        ("ended", _) | (_, Some("canceling")) => Canceling,
        _ if ended_at.is_some_and(|end| end > now) => Canceling,
        _ => Active,
    };
    Some(plans::AddonSubscription {
        status,
        until: through,
    })
}
#[cfg(test)]
mod unlimited_tests {
    use super::unlimited_status;
    use zuse_protocol::cloud_billing::plans::{self, AddonStatus};
    const NOW: i64 = 1_000;
    fn status(status: &str, ended_at: Option<i64>, account: Option<&str>) -> Option<AddonStatus> {
        unlimited_status(status, Some(2_000), ended_at, account, NOW).map(|s| s.status)
    }
    #[test]
    fn the_add_on_shows_active_canceling_or_suspended() {
        assert_eq!(status("active", None, None), Some(AddonStatus::Active));
        assert_eq!(
            status("active", None, Some("active")),
            Some(AddonStatus::Active)
        );
        // Cancelled at period end: Stripe still says active until then.
        assert_eq!(
            status("active", Some(2_000), None),
            Some(AddonStatus::Canceling)
        );
        assert_eq!(
            status("ended", Some(2_000), None),
            Some(AddonStatus::Canceling)
        );
        assert_eq!(
            status("active", None, Some("canceling")),
            Some(AddonStatus::Canceling)
        );
        assert_eq!(status("grace", None, None), Some(AddonStatus::Suspended));
        assert_eq!(status("pending", None, None), Some(AddonStatus::Suspended));
        assert_eq!(
            status("active", None, Some("suspended")),
            Some(AddonStatus::Suspended)
        );
        assert_eq!(
            unlimited_status("active", Some(NOW), None, None, NOW).map(|s| s.status),
            Some(AddonStatus::Suspended),
            "past its paid period without a renewal"
        );
        assert_eq!(unlimited_status("ended", Some(NOW), None, None, NOW), None);
        // A re-subscribed account is provisioned again on first use.
        assert_eq!(
            status("active", None, Some("deleted")),
            Some(AddonStatus::Active)
        );
        assert_eq!(
            unlimited_status("active", Some(2_000), None, None, NOW)
                .unwrap()
                .until,
            2_000
        );
    }
    #[test]
    fn an_add_on_cancelled_at_period_end_ends_then() {
        let sub = |status: &str, canceling: bool| super::Subscription {
            owner: "user".into(),
            id: "sub".into(),
            offer: plans::BOUNDLESS_MAX_OFFER.into(),
            status: status.into(),
            period_start: 0,
            paid_through: 2_000,
            customer: None,
            trialing: false,
            card_fingerprint: None,
            canceling,
            unpaid_start: false,
            refunded: false,
        };
        let addon = plans::BOUNDLESS_ADDON_KIND;
        assert_eq!(sub("active", true).ended_at(addon, NOW), Some(2_000));
        assert_eq!(sub("active", false).ended_at(addon, NOW), None);
        assert_eq!(
            sub("active", true).ended_at("cloud-workspace", NOW),
            None,
            "cloud plans keep their cancellation in the portal"
        );
        assert_eq!(sub("ended", false).ended_at(addon, 3_000), Some(3_000));
    }
}
