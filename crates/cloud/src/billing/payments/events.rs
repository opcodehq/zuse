//! Signed delivery is a notification. Canonical provider state authorizes subscription changes.
use super::*;
use axum::http::HeaderMap;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use sqlx::Row;
use zuse_protocol::cloud_billing::plans::{self, PlanId};

#[derive(Clone, Debug)]
pub enum PaymentEvent {
    Subscription {
        event_id: String,
        subscription_id: String,
        /// Money was collected for it, the $1 first week included.
        paid: bool,
    },
    Prepaid(CreditEvent),
}
impl PaymentEvent {
    pub fn event_id(&self) -> &str {
        match self {
            Self::Subscription { event_id, .. } => event_id,
            Self::Prepaid(event) => &event.event_id,
        }
    }
    pub fn subscription_id(&self) -> Option<&str> {
        match self {
            Self::Subscription {
                subscription_id, ..
            } => Some(subscription_id),
            _ => None,
        }
    }
}
#[derive(Clone, Debug)]
pub struct Subscription {
    pub owner: String,
    pub id: String,
    pub offer: String,
    pub status: String,
    pub period_start: i64,
    pub paid_through: i64,
    pub customer: Option<String>,
    /// The subscription is in its first-week trial.
    pub trialing: bool,
    /// Fingerprint of the card or UPI address paying the subscription, when known.
    pub card_fingerprint: Option<String>,
    /// Cancelled at the end of the paid period; it keeps working until then.
    pub canceling: bool,
    /// The plan's first month was charged and the payment didn't go through.
    pub unpaid_start: bool,
    /// The payment for its current period was refunded in full.
    pub refunded: bool,
}
/// The first month starts within this many seconds of the first week's end.
const START_SLACK: u64 = 60;
pub(super) struct EventConfig {
    secret: Zeroizing<String>,
    offers: HashMap<String, String>,
}
fn invalid() -> ApiError {
    ApiError::unauthorized("invalid_billing_event")
}
fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str, ApiError> {
    v[key]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 1024)
        .ok_or_else(unavailable)
}
fn header<'a>(h: &'a HeaderMap, key: &str) -> Result<&'a str, ApiError> {
    h.get(key)
        .and_then(|v| v.to_str().ok())
        .filter(|v| v.len() <= 8192)
        .ok_or_else(invalid)
}
fn recent(timestamp: &str, now: i64) -> Result<(), ApiError> {
    let t = timestamp.parse::<i64>().map_err(|_| invalid())?;
    if t.abs_diff(now / 1000) > 300 {
        return Err(invalid());
    }
    Ok(())
}
fn signature(key: &[u8], prefix: &str, body: &[u8], expected: &[u8]) -> bool {
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(key) else {
        return false;
    };
    mac.update(prefix.as_bytes());
    mac.update(body);
    mac.verify_slice(expected).is_ok()
}
fn hex(value: &str) -> Option<Vec<u8>> {
    if value.len() != 64 {
        return None;
    }
    (0..64)
        .step_by(2)
        .map(|i| u8::from_str_radix(value.get(i..i + 2)?, 16).ok())
        .collect()
}
fn status(value: &str) -> String {
    match value {
        "active" | "trialing" => "active",
        "past_due" => "grace",
        "incomplete" => "pending",
        _ => "ended",
    }
    .into()
}
impl EventConfig {
    #[cfg(test)]
    pub(super) fn fixture(secret: &str, price: &str) -> Self {
        Self {
            secret: Zeroizing::new(secret.into()),
            offers: HashMap::from([
                (price.into(), plans::CLOUD_OFFER.into()),
                (format!("{price}_max"), plans::CLOUD_MAX_OFFER.into()),
            ]),
        }
    }

    pub(super) fn from_env(prefix: &str, kind: &str) -> anyhow::Result<Option<Self>> {
        let secret = std::env::var(format!("{prefix}_WEBHOOK_SECRET")).unwrap_or_default();
        if secret.trim().is_empty() {
            return Ok(None);
        }
        let mut offers = HashMap::new();
        for (suffix, offer) in [
            ("PERSISTENT_STANDARD_V1", "persistent-standard-v1"),
            ("CLOUD_STARTER_V1", plans::CLOUD_OFFER),
            ("CLOUD_PRO_V1", plans::CLOUD_MAX_OFFER),
            ("CLOUD_MAX_2X_V1", plans::CLOUD_MAX_2X_OFFER),
            ("CLOUD_MAX_4X_V1", plans::CLOUD_MAX_4X_OFFER),
            ("BOUNDLESS_MAX_V1", plans::BOUNDLESS_MAX_OFFER),
        ] {
            let configured = std::env::var(format!("{prefix}_{kind}_{suffix}")).ok();
            if let Some(id) = configured {
                if !id.trim().is_empty() {
                    anyhow::ensure!(
                        offers.insert(id, offer.into()).is_none(),
                        "Duplicate billing offer identifier"
                    );
                }
            }
        }
        anyhow::ensure!(
            !offers.is_empty(),
            "Billing webhook requires configured offers"
        );
        Ok(Some(Self {
            secret: Zeroizing::new(secret),
            offers,
        }))
    }
    pub(super) fn stripe_event(
        &self,
        h: &HeaderMap,
        body: &[u8],
        now: i64,
    ) -> Result<Option<PaymentEvent>, ApiError> {
        let fields: Vec<_> = header(h, "stripe-signature")?
            .split(',')
            .filter_map(|s| s.trim().split_once('='))
            .collect();
        let ts = fields
            .iter()
            .find(|(k, _)| *k == "t")
            .map(|(_, v)| *v)
            .ok_or_else(invalid)?;
        recent(ts, now)?;
        if !fields
            .iter()
            .filter(|(k, _)| *k == "v1")
            .filter_map(|(_, v)| hex(v))
            .any(|expected| signature(self.secret.as_bytes(), &format!("{ts}."), body, &expected))
        {
            return Err(invalid());
        }
        let v: Value = serde_json::from_slice(body).map_err(|_| invalid())?;
        let event_id = text(&v, "id").map_err(|_| invalid())?.to_owned();
        let object = &v["data"]["object"];
        if let Some(event) = CreditEvent::from_verified(&event_id, &v)? {
            return Ok(Some(PaymentEvent::Prepaid(event)));
        }

        let id = match v["type"].as_str() {
            Some(
                "customer.subscription.created"
                | "customer.subscription.updated"
                | "customer.subscription.deleted"
                | "customer.subscription.paused"
                | "customer.subscription.resumed",
            ) => Some(text(object, "id").map_err(|_| invalid())?),
            Some("invoice.paid" | "invoice.payment_failed") => {
                let id = &object["parent"]["subscription_details"]["subscription"];
                id.as_str().or_else(|| id["id"].as_str())
            }
            _ => None,
        };
        let paid = v["type"] == "invoice.paid" && object["amount_paid"].as_i64() > Some(0);
        Ok(id.map(|id| PaymentEvent::Subscription {
            event_id,
            subscription_id: id.into(),
            paid,
        }))
    }
    pub(super) fn polar_event(
        &self,
        h: &HeaderMap,
        body: &[u8],
        now: i64,
    ) -> Result<Option<PaymentEvent>, ApiError> {
        let event_id = header(h, "webhook-id")?;
        let ts = header(h, "webhook-timestamp")?;
        recent(ts, now)?;
        if event_id.is_empty() || event_id.len() > 1024 {
            return Err(invalid());
        }
        // Original Polar SDK signs with literal UTF-8 secret bytes, including its prefix.
        let valid = header(h, "webhook-signature")?
            .split_whitespace()
            .filter_map(|v| v.strip_prefix("v1,"))
            .filter_map(|v| STANDARD.decode(v).ok())
            .any(|expected| {
                signature(
                    self.secret.as_bytes(),
                    &format!("{event_id}.{ts}."),
                    body,
                    &expected,
                )
            });
        // New Standard Webhooks secrets encode their key after whsec_. Preserve
        // literal-key verification for existing Polar endpoints at the pinned reference.
        let standard_key = self
            .secret
            .strip_prefix("whsec_")
            .and_then(|s| STANDARD.decode(s).ok())
            .map(Zeroizing::new);
        let valid = valid
            || standard_key.as_ref().is_some_and(|key| {
                header(h, "webhook-signature").is_ok_and(|value| {
                    value
                        .split_whitespace()
                        .filter_map(|v| v.strip_prefix("v1,"))
                        .filter_map(|v| STANDARD.decode(v).ok())
                        .any(|expected| {
                            signature(key, &format!("{event_id}.{ts}."), body, &expected)
                        })
                })
            });
        if !valid {
            return Err(invalid());
        }
        let v: Value = serde_json::from_slice(body).map_err(|_| invalid())?;
        match v["type"].as_str() {
            Some(
                "subscription.active"
                | "subscription.canceled"
                | "subscription.created"
                | "subscription.past_due"
                | "subscription.revoked"
                | "subscription.uncanceled"
                | "subscription.updated",
            ) => Ok(Some(PaymentEvent::Subscription {
                event_id: event_id.into(),
                subscription_id: text(&v["data"], "id").map_err(|_| invalid())?.into(),
                paid: false,
            })),
            _ => Ok(None),
        }
    }
    pub(super) fn stripe_subscription(
        &self,
        id: &str,
        v: &Value,
    ) -> Result<Subscription, ApiError> {
        if v["id"] != id || v["customer"]["deleted"] == true {
            return Err(unavailable());
        }
        let customer = &v["customer"];
        let owner = customer["metadata"]["account_id"]
            .as_str()
            .filter(|v| !v.trim().is_empty())
            .ok_or_else(|| ApiError::conflict("subscription_unlinked"))?;
        let items = v["items"]["data"].as_array().ok_or_else(unavailable)?;
        let base: Vec<_> = items
            .iter()
            .filter(|i| {
                i["price"]["id"]
                    .as_str()
                    .is_some_and(|p| self.offers.contains_key(p))
            })
            .collect();
        if base.len() != 1 {
            return Err(unavailable());
        }
        let item = base[0];
        let offer = &self.offers[item["price"]["id"].as_str().unwrap()];
        if v["metadata"]["account_id"]
            .as_str()
            .is_some_and(|s| s != owner)
            || v["metadata"]["offer_id"]
                .as_str()
                .is_some_and(|s| s != offer)
        {
            return Err(unavailable());
        }
        let start = item["current_period_start"]
            .as_i64()
            .and_then(|v| v.checked_mul(1000))
            .ok_or_else(unavailable)?;
        let end = item["current_period_end"]
            .as_i64()
            .and_then(|v| v.checked_mul(1000))
            .ok_or_else(unavailable)?;
        let sub = Subscription {
            owner: owner.into(),
            id: id.into(),
            offer: offer.clone(),
            status: status(text(v, "status")?),
            period_start: start,
            paid_through: end,
            customer: Some(text(customer, "id")?.into()),
            trialing: v["status"] == "trialing",
            card_fingerprint: self.payer_fingerprint(&v["default_payment_method"]),
            canceling: v["cancel_at_period_end"] == true || v["cancel_at"].is_i64(),
            unpaid_start: match v["status"].as_str() {
                Some("trialing") => v["pending_update"].is_object(),
                Some("past_due") => v["trial_end"]
                    .as_i64()
                    .is_some_and(|end| end.abs_diff(start / 1000) <= START_SLACK),
                _ => false,
            },
            refunded: false,
        };
        sub.validate()?;
        Ok(sub)
    }
    /// What identifies the payer for the one first week each may have: the
    /// card's fingerprint, or a keyed digest of the UPI address, which names a
    /// person and so is never stored as it is.
    fn payer_fingerprint(&self, method: &Value) -> Option<String> {
        if let Some(card) = method["card"]["fingerprint"].as_str() {
            return (!card.is_empty() && card.len() <= 256).then(|| card.to_owned());
        }
        let address = method["upi"]["vpa"].as_str()?.trim().to_lowercase();
        if address.is_empty() || address.len() > 256 {
            return None;
        }
        let mut mac = Hmac::<Sha256>::new_from_slice(self.secret.as_bytes()).ok()?;
        mac.update(b"zuse-upi-payer:");
        mac.update(address.as_bytes());
        Some(format!("upi:{:x}", mac.finalize().into_bytes()))
    }
    pub(super) fn polar_subscription(&self, id: &str, v: &Value) -> Result<Subscription, ApiError> {
        if v["id"] != id {
            return Err(unavailable());
        }
        let owner = v["customer"]["external_id"]
            .as_str()
            .or_else(|| v["metadata"]["account_id"].as_str())
            .filter(|v| !v.trim().is_empty())
            .ok_or_else(|| ApiError::conflict("subscription_unlinked"))?;
        let offer = self
            .offers
            .get(text(v, "product_id")?)
            .ok_or_else(unavailable)?;
        if v["metadata"]["offer_id"]
            .as_str()
            .is_some_and(|v| v != offer)
        {
            return Err(unavailable());
        }
        let date = |key| {
            chrono::DateTime::parse_from_rfc3339(text(v, key)?)
                .map(|d| d.timestamp_millis())
                .map_err(|_| unavailable())
        };
        let sub = Subscription {
            owner: owner.into(),
            id: id.into(),
            offer: offer.clone(),
            status: status(text(v, "status")?),
            period_start: date("current_period_start")?,
            paid_through: date("current_period_end")?,
            customer: None,
            trialing: v["status"] == "trialing",
            card_fingerprint: None,
            canceling: v["cancel_at_period_end"] == true,
            unpaid_start: false,
            refunded: false,
        };
        sub.validate()?;
        Ok(sub)
    }
}
impl EventConfig {
    /// The plan's price in the subscription's own currency.
    pub(super) fn stripe_plan_price(&self, v: &Value) -> Result<(i64, String), ApiError> {
        let currency = text(v, "currency")?;
        let price = v["items"]["data"]
            .as_array()
            .and_then(|items| {
                items.iter().map(|item| &item["price"]).find(|price| {
                    price["id"]
                        .as_str()
                        .is_some_and(|id| self.offers.contains_key(id))
                })
            })
            .ok_or_else(unavailable)?;
        let cents = if price["currency"] == currency {
            &price["unit_amount"]
        } else {
            &price["currency_options"][currency]["unit_amount"]
        };
        Ok((cents.as_i64().ok_or_else(unavailable)?, currency.into()))
    }
}
impl Subscription {
    /// The subscription with only the time that was paid for. One that ends
    /// while its period was unpaid, or whose payment was refunded, ends now,
    /// not at the period's end, and stays ended then; `known` is the
    /// entitlement's status, period start and end as stored.
    pub(super) fn settled(
        &self,
        known: Option<(&str, Option<i64>, Option<i64>)>,
        now: i64,
    ) -> Self {
        let mut sub = self.clone();
        if self.status != "ended" {
            return sub;
        }
        let mut end = match known {
            Some(("grace", Some(start), _)) if start == self.period_start => now,
            Some(("ended", Some(start), Some(end))) if start == self.period_start => end,
            _ => self.paid_through,
        };
        if self.refunded {
            end = end.min(now);
        }
        sub.paid_through = end.min(self.paid_through).max(self.period_start + 1);
        sub
    }
    /// When the entitlement ends: now for a subscription that has ended, the
    /// end of the paid period for an add-on cancelled at period end (Billing
    /// shows it as canceling until then), else none. Cloud plans keep their
    /// cancellation in the billing portal only.
    pub(crate) fn ended_at(&self, kind: &str, now: i64) -> Option<i64> {
        if self.status == "ended" && self.paid_through <= now {
            Some(now)
        } else if kind == plans::BOUNDLESS_ADDON_KIND
            && self.paid_through > now
            && (self.canceling || self.status == "ended")
        {
            Some(self.paid_through)
        } else {
            None
        }
    }
    fn validate(&self) -> Result<(), ApiError> {
        if self.owner.trim().is_empty()
            || self.owner.len() > 1024
            || self.id.is_empty()
            || self.id.len() > 1024
            || self.period_start < 0
            || self.paid_through <= self.period_start
            || self.paid_through > 9_007_199_254_740_991
            || !matches!(
                self.status.as_str(),
                "pending" | "active" | "grace" | "ended"
            )
        {
            return Err(unavailable());
        }
        Ok(())
    }
}
impl BillingControl {
    async fn webhook(
        &self,
        provider_id: Option<&str>,
        headers: &HeaderMap,
        body: &[u8],
        now: i64,
    ) -> Result<Value, ApiError> {
        if let Some(result) = self.native_webhook(provider_id, headers, body).await? {
            return Ok(result);
        }
        let providers = self.payments.as_ref().ok_or_else(unavailable)?;
        let id = match provider_id {
            Some(id) => id,
            None if providers.providers.len() == 1 => providers.providers.keys().next().unwrap(),
            None => return Err(ApiError::bad_request("billing_provider_required")),
        };
        let provider = providers.providers.get(id).ok_or_else(unavailable)?;
        let Some(event) = provider.verify_event(headers, body, now)? else {
            return Ok(json!({"ok":true,"ignored":true}));
        };
        let (event_id, subscription_id, refunded, paid) = match event {
            PaymentEvent::Prepaid(event) => {
                let plan = provider.refunded_plan(&event).await?;
                let Some(plan) = plan else {
                    return self.process_credit(provider.as_ref(), &event, now).await;
                };
                (event.event_id, plan.subscription_id, plan.periods, false)
            }
            PaymentEvent::Subscription {
                event_id,
                subscription_id,
                paid,
            } => (event_id, subscription_id, Vec::new(), paid),
        };
        if event_id.is_empty()
            || event_id.len() > 1024
            || subscription_id.is_empty()
            || subscription_id.len() > 1024
        {
            return Err(invalid());
        }
        // Serialize before fetching canonical state, so old/parallel notifications cannot rewind it.
        // A session lock: no pool connection is held while the provider is asked.
        let _serial = crate::db::session_lock::SessionLocks::shared(&self.pool)
            .lock(
                crate::db::session_lock::LockKey::new(format!("{id}:{}", subscription_id), 68129),
                std::time::Duration::from_secs(10),
                "billing_event_busy",
            )
            .await?;
        let mut sub = match provider.subscription(&subscription_id).await {
            Err(e) if e.code == "subscription_unlinked" => {
                return Ok(json!({"ok":true,"deferred":"subscription-unlinked"}));
            }
            other => other?,
        };
        sub.validate()?;
        if sub.id != subscription_id {
            return Err(unavailable());
        }
        if !self.accounts.contains(&sub.owner) {
            return Err(ApiError::forbidden("cloud_billing_writes_disabled"));
        }
        if sub.canceling && sub.unpaid_start {
            // Cancelled before the plan was ever paid for: nothing may be
            // collected later. A delivery that fails here is sent again.
            provider.drop_unpaid_start(&sub).await?;
            sub = provider.subscription(&subscription_id).await?;
        }
        if refunded.contains(&sub.period_start) {
            // The money for the time that runs now went back, so that time is
            // over and nothing renews. An earlier period's refund changes
            // nothing. A delivery that fails here is sent again.
            if sub.status != "ended" {
                provider.end_subscription(&sub.id).await?;
                sub = provider.subscription(&subscription_id).await?;
            }
            sub.refunded = true;
        }
        let mut tx = self.pool.begin().await?;
        crate::access_policy::claim_rust_owner(
            &mut tx,
            &self.accounts,
            &sub.owner,
            &["billing", "billing-export"],
            now,
        )
        .await?;
        let backend:Option<String>=sqlx::query_scalar("SELECT backend FROM zuse_rust_control_owners WHERE resource_kind='billing' AND resource_id=$1 FOR SHARE").bind(&sub.owner).fetch_optional(&mut *tx).await?;
        if backend.as_deref() != Some("rust") {
            return Err(ApiError::conflict("cloud_billing_owner_not_rust"));
        }
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,68130))")
            .bind(&sub.owner)
            .execute(&mut *tx)
            .await?;
        if id == "stripe" {
            let customer: Option<String> = sqlx::query_scalar(
                "SELECT customer_id FROM api_stripe_customers WHERE account_id=$1",
            )
            .bind(&sub.owner)
            .fetch_optional(&mut *tx)
            .await?
            .flatten();
            if customer.is_none() {
                return Ok(json!({"ok":true,"deferred":"subscription-unlinked"}));
            }
            if customer != sub.customer {
                return Err(unavailable());
            }
        }
        // Persistent subscription processing also needs the machine lifecycle writer (separate milestone).
        if !plans::CLOUD_OFFERS.contains(&sub.offer.as_str()) {
            return Err(ApiError::unavailable(
                "billing_machine_processing_unavailable",
            ));
        }
        let result = self
            .project_subscription(&mut tx, id, &event_id, &sub, now, true)
            .await?;
        tx.commit().await?;
        if paid && !sub.trialing && sub.status == "active" {
            // Counting campaigns must never undo or repeat a payment.
            if let Err(error) = self.campaign_plan_paid(&sub.owner, now).await {
                tracing::warn!(code = error.code, "Campaign payment not recorded");
            }
        }
        Ok(result)
    }
    pub(crate) async fn project_subscription(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        id: &str,
        event_id: &str,
        sub: &Subscription,
        now: i64,
        deduplicate: bool,
    ) -> Result<Value, ApiError> {
        let consumed:Option<String>=sqlx::query_scalar("INSERT INTO api_billing_events(provider,event_id,payload,received_at,processed_at) VALUES($1,$2,NULL,$3,$3) ON CONFLICT(provider,event_id) DO NOTHING RETURNING event_id").bind(id).bind(&event_id).bind(now).fetch_optional(&mut **tx).await?;
        if consumed.is_none() && deduplicate {
            return Ok(json!({"ok":true,"duplicate":true,"provisioningQueued":false}));
        }
        let existing=sqlx::query("SELECT entitlement_id,account_id,status,period_start,paid_through FROM api_entitlements WHERE provider=$1 AND provider_subscription_id=$2 FOR UPDATE").bind(id).bind(&sub.id).fetch_all(&mut **tx).await?;
        if existing.len() > 1
            || existing
                .first()
                .is_some_and(|r| r.get::<String, _>("account_id") != sub.owner)
        {
            return Err(ApiError::conflict("billing_subscription_owner_conflict"));
        }
        let known: Option<(String, Option<i64>, Option<i64>)> = existing
            .first()
            .map(|r| {
                Ok::<_, sqlx::Error>((
                    r.try_get("status")?,
                    r.try_get("period_start")?,
                    r.try_get("paid_through")?,
                ))
            })
            .transpose()?;
        let sub = &sub.settled(known.as_ref().map(|(s, a, b)| (s.as_str(), *a, *b)), now);
        let entitlement = existing
            .first()
            .map(|r| r.get::<String, _>("entitlement_id"))
            .unwrap_or_else(|| {
                format!(
                    "ent_{}",
                    &format!("{:x}", Sha256::digest(format!("{id}:{}", sub.id)))[..24]
                )
            });
        let kind = if plans::BOUNDLESS_OFFERS.contains(&sub.offer.as_str()) {
            plans::BOUNDLESS_ADDON_KIND
        } else {
            "cloud-workspace"
        };
        let ended = sub.ended_at(kind, now);
        let written:Option<String>=sqlx::query_scalar("INSERT INTO api_entitlements(entitlement_id,account_id,kind,offer_id,provider,provider_subscription_id,status,period_start,paid_through,ended_at,credit_balance,created_at,updated_at) VALUES($1,$2,$11,$3,$4,$5,$6,$7,$8,$9,NULL,$10,$10) ON CONFLICT(entitlement_id) DO UPDATE SET kind=EXCLUDED.kind,offer_id=EXCLUDED.offer_id,status=EXCLUDED.status,period_start=EXCLUDED.period_start,paid_through=EXCLUDED.paid_through,ended_at=EXCLUDED.ended_at,updated_at=EXCLUDED.updated_at WHERE api_entitlements.account_id=EXCLUDED.account_id AND api_entitlements.provider=EXCLUDED.provider AND api_entitlements.provider_subscription_id=EXCLUDED.provider_subscription_id RETURNING entitlement_id").bind(&entitlement).bind(&sub.owner).bind(&sub.offer).bind(id).bind(&sub.id).bind(&sub.status).bind(sub.period_start).bind(sub.paid_through).bind(ended).bind(now).bind(kind).fetch_optional(&mut **tx).await?;
        if written.is_none() {
            return Err(ApiError::conflict("billing_subscription_owner_conflict"));
        }
        if kind == plans::BOUNDLESS_ADDON_KIND {
            crate::boundless::sync::record_addon_change(
                tx,
                crate::boundless::sync::AddonSubscriptionChange {
                    account_id: &sub.owner,
                    offer: &sub.offer,
                    subscription_id: &sub.id,
                    status: &sub.status,
                    period_start: sub.period_start,
                    now,
                },
            )
            .await?;
            return Ok(json!({"ok":true,"duplicate":false,"provisioningQueued":false}));
        }
        let period_status = match sub.status.as_str() {
            "pending" | "grace" => "billing-hold",
            "ended" if sub.paid_through <= now => "ended",
            _ => "active",
        };
        let period = format!("cloud:{}:{}", sub.owner, sub.period_start);
        let mut plan = PlanId::for_offer(&sub.offer, sub.trialing);
        if plan.is_none() && deduplicate {
            return Err(ApiError::unavailable(
                "billing_machine_processing_unavailable",
            ));
        }
        if plan == Some(PlanId::Cloud) && sub.status == "ended" {
            // Cancelled during the trial: no paid period, the trial just ends.
            let trialing: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM api_cloud_trials WHERE subscription_id=$1 AND state IN ('active','rejected'))").bind(&sub.id).fetch_one(&mut **tx).await?;
            if trialing {
                plan = Some(PlanId::CloudTrial);
                sqlx::query("UPDATE api_cloud_trials SET state='ended',updated_at=$2 WHERE subscription_id=$1 AND state='active'").bind(&sub.id).bind(now).execute(&mut **tx).await?;
            }
        }
        if plan == Some(PlanId::CloudTrial) && sub.trialing {
            record_trial(tx, sub, now).await?;
        } else if let Some(ended) = trial_outcome(sub) {
            sqlx::query("UPDATE api_cloud_trials SET state=$2,updated_at=$3 WHERE subscription_id=$1 AND state='active'").bind(&sub.id).bind(ended).bind(now).execute(&mut **tx).await?;
        }
        // A trial ended early starts the paid period now: the earlier period
        // of the same subscription ends where the new one starts, so periods
        // never overlap.
        sqlx::query("UPDATE api_cloud_billing_periods SET period_end=$3,updated_at=$4 WHERE account_id=$1 AND provider_subscription_id=$2 AND period_start<$3 AND period_end>$3").bind(&sub.owner).bind(&sub.id).bind(sub.period_start).bind(now).execute(&mut **tx).await?;
        let (base, included, markup) = plan.map_or((0, 0, 500), crate::billing::plans::terms);
        let price_catalog = if plan.is_some() {
            crate::billing::plans::CATALOG_VERSION
        } else {
            "provider-compute-v1"
        };
        // New periods get machine-minute terms. A plan change within a period
        // (Cloud to Cloud Max) updates machine-minute terms in place; periods
        // on original terms keep them until they renew.
        let written:Option<String>=sqlx::query_scalar("INSERT INTO api_cloud_billing_periods(period_id,account_id,provider_subscription_id,billing_provider,status,currency,period_start,period_end,base_price_micros,included_provider_cost_micros,markup_basis_points,price_catalog_version,overage_cap_micros,created_at,updated_at,plan_id) VALUES($1,$2,$3,$4,$5,'USD',$6,$7,$9,$10,$11,$12,CASE WHEN $14=0 THEN 0 ELSE COALESCE((SELECT overage_cap_micros FROM api_cloud_billing_periods WHERE account_id=$2 AND period_start<$6 AND plan_id IS DISTINCT FROM 'cloud-trial' ORDER BY period_start DESC LIMIT 1),$14) END,$8,$8,$13) ON CONFLICT(account_id,period_start) DO UPDATE SET status=EXCLUDED.status,period_end=EXCLUDED.period_end,provider_subscription_id=EXCLUDED.provider_subscription_id,updated_at=EXCLUDED.updated_at,plan_id=CASE WHEN (api_cloud_billing_periods.price_catalog_version=EXCLUDED.price_catalog_version OR (api_cloud_billing_periods.price_catalog_version=$15 AND EXCLUDED.plan_id IN ('cloud','cloud-max','cloud-max-2x','cloud-max-4x') AND api_cloud_billing_periods.plan_id IN ('cloud','cloud-max','cloud-max-2x','cloud-max-4x'))) THEN EXCLUDED.plan_id ELSE api_cloud_billing_periods.plan_id END,base_price_micros=CASE WHEN (api_cloud_billing_periods.price_catalog_version=EXCLUDED.price_catalog_version OR (api_cloud_billing_periods.price_catalog_version=$15 AND EXCLUDED.plan_id IN ('cloud','cloud-max','cloud-max-2x','cloud-max-4x') AND api_cloud_billing_periods.plan_id IN ('cloud','cloud-max','cloud-max-2x','cloud-max-4x'))) THEN EXCLUDED.base_price_micros ELSE api_cloud_billing_periods.base_price_micros END,included_provider_cost_micros=CASE WHEN (api_cloud_billing_periods.price_catalog_version=EXCLUDED.price_catalog_version OR (api_cloud_billing_periods.price_catalog_version=$15 AND EXCLUDED.plan_id IN ('cloud','cloud-max','cloud-max-2x','cloud-max-4x') AND api_cloud_billing_periods.plan_id IN ('cloud','cloud-max','cloud-max-2x','cloud-max-4x'))) THEN EXCLUDED.included_provider_cost_micros ELSE api_cloud_billing_periods.included_provider_cost_micros END WHERE api_cloud_billing_periods.billing_provider=EXCLUDED.billing_provider AND (api_cloud_billing_periods.provider_subscription_id IS NULL OR api_cloud_billing_periods.provider_subscription_id=EXCLUDED.provider_subscription_id) RETURNING period_id")
            .bind(period).bind(&sub.owner).bind(&sub.id).bind(id).bind(period_status).bind(sub.period_start).bind(sub.paid_through).bind(now)
            .bind(base).bind(included).bind(markup).bind(price_catalog).bind(plan.map(PlanId::as_str))
            .bind(if plan.is_none_or(|plan| plan.plan().pay_as_you_go) { crate::billing::plans::DEFAULT_CAP_MICROS } else { 0 })
            .bind(crate::billing::plans::LEGACY_CATALOG_VERSION)
            .fetch_optional(&mut **tx).await?;
        let Some(period) = written else {
            return Err(ApiError::conflict("billing_period_owner_conflict"));
        };
        if plan.is_some() {
            crate::billing::plans::refresh_hold(tx, &period).await?;
        }
        Ok(json!({"ok":true,"duplicate":false,"provisioningQueued":false}))
    }
}
/// Record a trialing subscription once. It is rejected (no allowance) when
/// its account or card already had a trial, or the account already paid for
/// cloud computers. A fingerprint learned later is checked the same way.
async fn record_trial(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    sub: &Subscription,
    now: i64,
) -> Result<(), ApiError> {
    let existing: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT state,card_fingerprint FROM api_cloud_trials WHERE subscription_id=$1 FOR UPDATE",
    )
    .bind(&sub.id)
    .fetch_optional(&mut **tx)
    .await?;
    match existing {
        Some((state, known)) => {
            if state == "active" && known.is_none() && sub.card_fingerprint.is_some() {
                let rejected = card_used(tx, sub).await?;
                sqlx::query("UPDATE api_cloud_trials SET card_fingerprint=CASE WHEN $2 THEN card_fingerprint ELSE $3 END,state=CASE WHEN $2 THEN 'rejected' ELSE state END,updated_at=$4 WHERE subscription_id=$1").bind(&sub.id).bind(rejected).bind(&sub.card_fingerprint).bind(now).execute(&mut **tx).await?;
            }
        }
        None => {
            let account_used: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM api_cloud_trials WHERE account_id=$1 AND state<>'rejected') OR EXISTS(SELECT 1 FROM api_entitlements WHERE account_id=$1 AND kind='cloud-workspace' AND provider_subscription_id IS DISTINCT FROM $2)").bind(&sub.owner).bind(&sub.id).fetch_one(&mut **tx).await?;
            let rejected = account_used || card_used(tx, sub).await?;
            sqlx::query("INSERT INTO api_cloud_trials(subscription_id,account_id,card_fingerprint,state,started_at,updated_at) VALUES($1,$2,$3,$4,$5,$5)").bind(&sub.id).bind(&sub.owner).bind(if rejected { None } else { sub.card_fingerprint.clone() }).bind(if rejected { "rejected" } else { "active" }).bind(now).execute(&mut **tx).await?;
        }
    }
    Ok(())
}
/// The subscription's card already started another trial.
async fn card_used(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    sub: &Subscription,
) -> Result<bool, ApiError> {
    Ok(match &sub.card_fingerprint {
        Some(f) => sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM api_cloud_trials WHERE card_fingerprint=$1 AND subscription_id<>$2 AND state<>'rejected')").bind(f).bind(&sub.id).fetch_one(&mut **tx).await?,
        None => false,
    })
}
/// What a non-trialing state means for a trial of the same subscription.
fn trial_outcome(sub: &Subscription) -> Option<&'static str> {
    if sub.offer != plans::CLOUD_OFFER {
        return None;
    }
    Some(if sub.status == "ended" {
        "ended"
    } else {
        "converted"
    })
}
impl Store {
    pub async fn billing_webhook(
        &self,
        provider: Option<&str>,
        headers: &HeaderMap,
        body: &[u8],
        now: i64,
    ) -> Result<Value, ApiError> {
        self.billing
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("cloud_billing_writes_disabled"))?
            .webhook(provider, headers, body, now)
            .await
    }
}

#[cfg(test)]
mod tests;
