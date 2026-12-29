//! Provider-owned billing management. Existing customers and subscriptions keep their identity.
use super::BillingControl;
mod checkout;
mod credits;
mod meter;
mod plan_start;
pub use credits::{CreditDispute, CreditEvent, CreditPurchase, RefundedPlan};
pub mod events;
use crate::{error::ApiError, store::Store};
use async_trait::async_trait;
pub use checkout::{CheckoutSummary, CustomerPage};
pub use events::{PaymentEvent, Subscription};
pub use plan_start::{PlanStart, PlanStartOffer};
use reqwest::{Client, Url};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc, time::Duration};
use zeroize::Zeroizing;

#[async_trait]
pub trait PortalProvider: Send + Sync {
    fn provider_id(&self) -> &'static str;
    async fn portal(&self, owner: &str, customer: Option<&str>) -> Result<String, ApiError>;
    fn supports_checkout(&self, _offer: &str) -> bool {
        false
    }
    async fn verify_customer(&self, _owner: &str, _customer: &str) -> Result<(), ApiError> {
        Err(unavailable())
    }
    async fn create_customer(&self, _owner: &str, _key: &str) -> Result<String, ApiError> {
        Err(unavailable())
    }
    async fn customer_page(
        &self,
        _owner: &str,
        _cursor: Option<&str>,
    ) -> Result<CustomerPage, ApiError> {
        Err(unavailable())
    }
    async fn checkout(
        &self,
        _owner: &str,
        _customer: Option<&str>,
        _offer: &str,
        _success: &str,
    ) -> Result<String, ApiError> {
        Err(unavailable())
    }
    async fn checkout_summary(
        &self,
        _owner: &str,
        _id: &str,
    ) -> Result<Option<CheckoutSummary>, ApiError> {
        Err(unavailable())
    }
    fn prepaid_available(&self) -> bool {
        false
    }
    async fn prepaid_balance(
        &self,
        _owner: &str,
        _customer: Option<&str>,
    ) -> Result<zuse_protocol::cloud_billing::PrepaidBalance, ApiError> {
        Ok(zuse_protocol::cloud_billing::PrepaidBalance {
            available: false,
            credit_cents: 0,
            debit_cents: 0,
            currency: "usd".into(),
            invoice_credit_cents: None,
        })
    }
    async fn prepaid_checkout(
        &self,
        _owner: &str,
        _customer: &str,
        _amount: i64,
        _success: &str,
    ) -> Result<String, ApiError> {
        Err(unavailable())
    }
    async fn credit_purchase(
        &self,
        _event: &CreditEvent,
    ) -> Result<Option<CreditPurchase>, ApiError> {
        Err(unavailable())
    }
    async fn credit_adjustment(
        &self,
        _customer: &str,
        _amount: i64,
        _key: &str,
        _purchase: &str,
    ) -> Result<(), ApiError> {
        Err(unavailable())
    }
    async fn report_meter(
        &self,
        _event: &super::MeterEvent,
        _customer: Option<&str>,
    ) -> Result<(), ApiError> {
        Err(unavailable())
    }
    async fn meter_total(
        &self,
        _owner: &str,
        _customer: Option<&str>,
        _meter: &str,
        _start: i64,
        _end: i64,
    ) -> Result<i64, ApiError> {
        Err(unavailable())
    }
    fn verify_event(
        &self,
        _headers: &axum::http::HeaderMap,
        _body: &[u8],
        _now: i64,
    ) -> Result<Option<PaymentEvent>, ApiError> {
        Err(unavailable())
    }
    async fn subscription(&self, _id: &str) -> Result<Subscription, ApiError> {
        Err(unavailable())
    }
    /// Ends every subscription the owner has, now. Ones already ended are left alone.
    async fn cancel_subscriptions(
        &self,
        _owner: &str,
        _customers: &[String],
        _known: &[String],
    ) -> Result<(), ApiError> {
        Err(unavailable())
    }
    /// Count invoices for `customers` that are neither `paid` nor `void`.
    async fn unpaid_invoices(
        &self,
        _owner: &str,
        _customers: &[String],
    ) -> Result<usize, ApiError> {
        Err(unavailable())
    }
    /// The plan's monthly price in the subscription's currency, before tax.
    async fn plan_price(&self, _id: &str) -> Result<(i64, String), ApiError> {
        Err(unavailable())
    }
    /// Charges the plan's first month now and ends the first week, only if the
    /// payment goes through. `key` makes a repeated press one payment.
    async fn start_plan(&self, _id: &str, _key: &str) -> Result<PlanStart, ApiError> {
        Err(unavailable())
    }
    /// The customer cancelled before the plan's first payment went through:
    /// stops the provider from collecting it later.
    async fn drop_unpaid_start(&self, _sub: &Subscription) -> Result<(), ApiError> {
        Err(unavailable())
    }
    /// Ends the subscription now: nothing more is collected for it.
    async fn end_subscription(&self, _id: &str) -> Result<(), ApiError> {
        Err(unavailable())
    }
    /// The plan `event`'s charge paid for, once that charge is refunded in
    /// full. `None` for a partial refund and for any other charge.
    async fn refunded_plan(&self, _event: &CreditEvent) -> Result<Option<RefundedPlan>, ApiError> {
        Ok(None)
    }
}
#[derive(Clone)]
pub struct PaymentProviders {
    default: String,
    checkout: Option<Arc<checkout::CheckoutSettings>>,
    pub(super) providers: HashMap<String, Arc<dyn PortalProvider>>,
}
impl PaymentProviders {
    pub fn default_provider_id(&self) -> &str {
        &self.default
    }
    pub fn new(default: String, providers: Vec<Arc<dyn PortalProvider>>) -> anyhow::Result<Self> {
        let mut registered = HashMap::new();
        for provider in providers {
            let id = provider.provider_id();
            anyhow::ensure!(
                registered.insert(id.to_owned(), provider).is_none(),
                "Duplicate billing provider"
            );
        }
        anyhow::ensure!(
            default == "manual" || registered.contains_key(&default),
            "Default billing provider is unavailable"
        );
        Ok(Self {
            default,
            checkout: None,
            providers: registered,
        })
    }
    pub fn from_env() -> anyhow::Result<Option<Self>> {
        let mut providers: Vec<Arc<dyn PortalProvider>> = vec![];
        if let Ok(secret) = std::env::var("STRIPE_SECRET_KEY") {
            if !secret.trim().is_empty() {
                let test = secret.starts_with("sk_test_") || secret.starts_with("rk_test_");
                let live = secret.starts_with("sk_live_") || secret.starts_with("rk_live_");
                anyhow::ensure!(test || live, "Invalid Stripe credential configuration");
                if let Ok(environment) = std::env::var("STRIPE_ENVIRONMENT") {
                    anyhow::ensure!(
                        matches!(environment.as_str(), "production" | "sandbox")
                            && ((environment == "sandbox") == test),
                        "Stripe environment/key mismatch"
                    );
                }
                let return_url = std::env::var("API_ISSUER")
                    .unwrap_or_else(|_| "https://api-rust.zuse.sh".into());
                secure_url(&return_url)
                    .map_err(|_| anyhow::anyhow!("Invalid billing return origin"))?;
                #[cfg(not(feature = "local-acceptance"))]
                let stripe_origin = "https://api.stripe.com/v1/".to_owned();
                #[cfg(feature = "local-acceptance")]
                let stripe_origin = crate::local_acceptance::directory_origin()?
                    .join("v1/")?
                    .to_string();
                providers.push(Arc::new(StripePortal {
                    http: ProviderHttp::new(&stripe_origin, secret)?,
                    return_url,
                    events: events::EventConfig::from_env("STRIPE", "PRICE")?,
                    checkout: checkout::ProviderCheckout::from_env("STRIPE", "PRICE")?,
                    meter_price: std::env::var("STRIPE_CLOUD_OVERAGE_PRICE_ID")
                        .ok()
                        .filter(|v| !v.trim().is_empty()),
                    credit_price: std::env::var("STRIPE_PREPAID_CREDIT_PRICE_ID")
                        .ok()
                        .filter(|v| !v.trim().is_empty()),
                    configuration: std::env::var("STRIPE_PORTAL_CONFIGURATION_ID")
                        .ok()
                        .filter(|s| !s.is_empty()),
                }));
            }
        }
        if let Ok(secret) = std::env::var("POLAR_ACCESS_TOKEN") {
            if !secret.trim().is_empty() {
                let environment =
                    std::env::var("POLAR_ENVIRONMENT").unwrap_or_else(|_| "production".into());
                let origin = match environment.as_str() {
                    "production" => "https://api.polar.sh/v1/",
                    "sandbox" => "https://sandbox-api.polar.sh/v1/",
                    _ => anyhow::bail!("Invalid Polar environment"),
                };
                providers.push(Arc::new(PolarPortal {
                    events: events::EventConfig::from_env("POLAR", "PRODUCT")?,
                    checkout: checkout::ProviderCheckout::from_env("POLAR", "PRODUCT")?,
                    http: ProviderHttp::new(origin, secret)?,
                }));
            }
        }
        if providers.is_empty() {
            return Ok(None);
        }
        let default = std::env::var("BILLING_DEFAULT_PROVIDER")
            .unwrap_or_else(|_| providers[0].provider_id().into());
        let mut configured = Self::new(default, providers)?;
        if std::env::var("MACHINE_LIVE_CHECKOUT_ENABLED").as_deref() == Ok("true") {
            let issuer =
                std::env::var("API_ISSUER").unwrap_or_else(|_| "https://api-rust.zuse.sh".into());
            let key = Zeroizing::new(std::env::var("RELAY_MINT_PRIVATE_JWK").map_err(|_| {
                anyhow::anyhow!("Checkout requires the original platform signing key")
            })?);
            let signer = crate::tickets::TicketSigner::from_jwk(&key, &issuer)
                .map_err(|_| anyhow::anyhow!("Invalid checkout signing configuration"))?;
            configured = configured.with_checkout(signer);
        }
        Ok(Some(configured))
    }
}
fn unavailable() -> ApiError {
    ApiError::unavailable("billing_provider_unavailable")
}
fn secure_url(value: &str) -> Result<Url, ApiError> {
    let url = Url::parse(value).map_err(|_| unavailable())?;
    #[cfg(feature = "local-acceptance")]
    if crate::local_acceptance::loopback_http(&url) {
        return Ok(url);
    }
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(unavailable());
    }
    Ok(url)
}
const STRIPE_API_VERSION: &str = "2026-09-30.endive";
struct ProviderHttp {
    client: Client,
    origin: Url,
    secret: Zeroizing<String>,
}
impl ProviderHttp {
    fn new(origin: &str, secret: String) -> anyhow::Result<Self> {
        let origin =
            secure_url(origin).map_err(|_| anyhow::anyhow!("Invalid billing provider endpoint"))?;
        let mut headers = reqwest::header::HeaderMap::new();
        if origin.host_str() == Some("api.stripe.com") {
            headers.insert(
                "stripe-version",
                reqwest::header::HeaderValue::from_static(STRIPE_API_VERSION),
            );
        }
        Ok(Self {
            client: Client::builder()
                .default_headers(headers)
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(15))
                .build()?,
            origin,
            secret: Zeroizing::new(secret),
        })
    }
    fn request(
        &self,
        method: reqwest::Method,
        path: &[&str],
    ) -> Result<reqwest::RequestBuilder, ApiError> {
        let mut url = self.origin.clone();
        url.path_segments_mut()
            .map_err(|_| unavailable())?
            .pop_if_empty()
            .extend(path.iter().copied());
        Ok(self
            .client
            .request(method, url)
            .bearer_auth(self.secret.as_str()))
    }
    async fn json(request: reqwest::RequestBuilder) -> Result<Value, ApiError> {
        let mut response = request.send().await.map_err(|_| unavailable())?;
        if !response.status().is_success() {
            return Err(unavailable());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| unavailable())? {
            if bytes.len() + chunk.len() > 1024 * 1024 {
                return Err(unavailable());
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| unavailable())
    }
}
struct StripePortal {
    meter_price: Option<String>,
    credit_price: Option<String>,
    checkout: Option<checkout::ProviderCheckout>,
    events: Option<events::EventConfig>,
    http: ProviderHttp,
    return_url: String,
    configuration: Option<String>,
}
#[async_trait]
impl PortalProvider for StripePortal {
    async fn report_meter(
        &self,
        event: &super::MeterEvent,
        customer: Option<&str>,
    ) -> Result<(), ApiError> {
        self.report_usage(event, customer.ok_or_else(unavailable)?)
            .await
    }
    async fn meter_total(
        &self,
        owner: &str,
        customer: Option<&str>,
        meter: &str,
        start: i64,
        end: i64,
    ) -> Result<i64, ApiError> {
        self.usage_total(owner, customer.ok_or_else(unavailable)?, meter, start, end)
            .await
    }

    fn prepaid_available(&self) -> bool {
        self.credit_price.is_some() && self.events.is_some()
    }
    async fn prepaid_balance(
        &self,
        owner: &str,
        customer: Option<&str>,
    ) -> Result<zuse_protocol::cloud_billing::PrepaidBalance, ApiError> {
        self.credit_balance(owner, customer).await
    }
    async fn prepaid_checkout(
        &self,
        owner: &str,
        customer: &str,
        amount: i64,
        success: &str,
    ) -> Result<String, ApiError> {
        self.credit_checkout(owner, customer, amount, success).await
    }
    async fn credit_purchase(
        &self,
        event: &CreditEvent,
    ) -> Result<Option<CreditPurchase>, ApiError> {
        self.purchase(event).await
    }
    async fn credit_adjustment(
        &self,
        customer: &str,
        amount: i64,
        key: &str,
        purchase: &str,
    ) -> Result<(), ApiError> {
        ProviderHttp::json(
            self.http
                .request(
                    reqwest::Method::POST,
                    &["customers", customer, "balance_transactions"],
                )?
                .header("Idempotency-Key", key)
                .form(&[
                    ("amount", amount.to_string()),
                    ("currency", "usd".into()),
                    ("description", "Zuse prepaid invoice balance".into()),
                    ("metadata[zuse_operation]", key.into()),
                    ("metadata[checkout_id]", purchase.into()),
                ]),
        )
        .await?;
        Ok(())
    }
    fn supports_checkout(&self, offer: &str) -> bool {
        self.events.is_some()
            && self.checkout.as_ref().is_some_and(|c| {
                if offer == zuse_protocol::cloud_billing::plans::CLOUD_TRIAL_OFFER {
                    c.trial_fee.is_some()
                        && c.offers
                            .contains_key(zuse_protocol::cloud_billing::plans::CLOUD_OFFER)
                } else {
                    c.offers.contains_key(offer)
                }
            })
    }
    async fn cancel_subscriptions(
        &self,
        owner: &str,
        customers: &[String],
        known: &[String],
    ) -> Result<(), ApiError> {
        let mut ids: std::collections::BTreeSet<String> = known.iter().cloned().collect();
        for customer in customers {
            let value = ProviderHttp::json(
                self.http
                    .request(reqwest::Method::GET, &["customers", customer])?,
            )
            .await?;
            // Deleting a customer ended its subscriptions.
            if value["id"] == customer.as_str() && value["deleted"] == true {
                continue;
            }
            if !stripe_customer_owned(&value, owner, customer) {
                return Err(ApiError::conflict("billing_customer_mismatch"));
            }
            // A checkout left open could still start a new subscription.
            for session in self
                .listed(
                    &["checkout", "sessions"],
                    &[("customer", customer), ("status", "open")],
                )
                .await?
            {
                ProviderHttp::json(self.http.request(
                    reqwest::Method::POST,
                    &["checkout", "sessions", &session, "expire"],
                )?)
                .await?;
            }
            ids.extend(
                self.listed(
                    &["subscriptions"],
                    &[("customer", customer), ("status", "all")],
                )
                .await?,
            );
        }
        for id in ids {
            let value = ProviderHttp::json(
                self.http
                    .request(reqwest::Method::GET, &["subscriptions", &id])?,
            )
            .await?;
            let mine = value["customer"]
                .as_str()
                .is_some_and(|c| customers.iter().any(|known| known == c))
                || value["metadata"]["account_id"] == owner;
            if value["id"] != id.as_str() || !mine {
                return Err(ApiError::conflict("billing_customer_mismatch"));
            }
            if matches!(
                value["status"].as_str(),
                Some("canceled" | "incomplete_expired")
            ) {
                continue;
            }
            // The final invoice covers only usage already used; unused time isn't refunded.
            let ended = ProviderHttp::json(
                self.http
                    .request(reqwest::Method::DELETE, &["subscriptions", &id])?
                    .form(&[("invoice_now", "true"), ("prorate", "false")]),
            )
            .await?;
            if !matches!(
                ended["status"].as_str(),
                Some("canceled" | "incomplete_expired")
            ) {
                return Err(unavailable());
            }
        }
        Ok(())
    }
    async fn unpaid_invoices(&self, owner: &str, customers: &[String]) -> Result<usize, ApiError> {
        let mut unpaid = 0usize;
        for customer in customers {
            self.verify_customer(owner, customer).await?;
            let invoices = self
                .pages(
                    &["invoices"],
                    &[
                        ("customer".into(), customer.clone()),
                        ("limit".into(), "100".into()),
                    ],
                )
                .await?;
            unpaid += invoices
                .iter()
                .filter(|invoice| !matches!(invoice["status"].as_str(), Some("paid" | "void")))
                .count();
        }
        Ok(unpaid)
    }
    async fn plan_price(&self, id: &str) -> Result<(i64, String), ApiError> {
        let value = ProviderHttp::json(
            self.http
                .request(reqwest::Method::GET, &["subscriptions", id])?
                .query(&[("expand[]", "items.data.price.currency_options")]),
        )
        .await?;
        self.events
            .as_ref()
            .ok_or_else(unavailable)?
            .stripe_plan_price(&value)
    }
    async fn start_plan(&self, id: &str, key: &str) -> Result<PlanStart, ApiError> {
        // `pending_if_incomplete`: a declined payment leaves the first week as
        // it was, and Stripe drops the invoice when it isn't paid within a day.
        let value = ProviderHttp::json(
            self.http
                .request(reqwest::Method::POST, &["subscriptions", id])?
                .header("Idempotency-Key", key)
                .form(&[
                    ("trial_end", "now"),
                    ("proration_behavior", "none"),
                    ("payment_behavior", "pending_if_incomplete"),
                    ("expand[]", "latest_invoice"),
                ]),
        )
        .await?;
        PlanStart::stripe(&value)
    }
    async fn drop_unpaid_start(&self, sub: &Subscription) -> Result<(), ApiError> {
        if sub.trialing {
            // Setting the week's end again voids the invoice of an early
            // start that was declined. The week itself stays as it was.
            let end = (sub.paid_through / 1000).to_string();
            ProviderHttp::json(
                self.http
                    .request(reqwest::Method::POST, &["subscriptions", &sub.id])?
                    .form(&[("trial_end", end.as_str()), ("proration_behavior", "none")]),
            )
            .await?;
        } else {
            // Ending it now stops Stripe's retries of the open invoice.
            self.end_subscription(&sub.id).await?;
        }
        Ok(())
    }
    async fn end_subscription(&self, id: &str) -> Result<(), ApiError> {
        ProviderHttp::json(
            self.http
                .request(reqwest::Method::DELETE, &["subscriptions", id])?
                .form(&[("invoice_now", "false"), ("prorate", "false")]),
        )
        .await?;
        Ok(())
    }
    async fn refunded_plan(&self, event: &CreditEvent) -> Result<Option<RefundedPlan>, ApiError> {
        self.refunded_plan_of(event).await
    }
    async fn verify_customer(&self, owner: &str, id: &str) -> Result<(), ApiError> {
        let value = ProviderHttp::json(
            self.http
                .request(reqwest::Method::GET, &["customers", id])?,
        )
        .await?;
        if !stripe_customer_owned(&value, owner, id) {
            return Err(unavailable());
        }
        Ok(())
    }
    async fn create_customer(&self, owner: &str, key: &str) -> Result<String, ApiError> {
        let value = ProviderHttp::json(
            self.http
                .request(reqwest::Method::POST, &["customers"])?
                .header("Idempotency-Key", key)
                .form(&[("metadata[account_id]", owner)]),
        )
        .await?;
        if value["metadata"]["account_id"] != owner {
            return Err(unavailable());
        }
        Ok(checkout::required(&value, "id")?.into())
    }
    async fn customer_page(
        &self,
        owner: &str,
        cursor: Option<&str>,
    ) -> Result<CustomerPage, ApiError> {
        let mut request = self
            .http
            .request(reqwest::Method::GET, &["customers"])?
            .query(&[("limit", "100")]);
        if let Some(cursor) = cursor {
            request = request.query(&[("starting_after", cursor)]);
        }
        let value = ProviderHttp::json(request).await?;
        let data = value["data"].as_array().ok_or_else(unavailable)?;
        let mut matches = vec![];
        for customer in data {
            if customer["metadata"]["account_id"] == owner && customer["deleted"] != true {
                matches.push(checkout::required(customer, "id")?.into());
            }
        }
        let more = value["has_more"].as_bool().ok_or_else(unavailable)?;
        let next_cursor = if more {
            Some(checkout::required(data.last().ok_or_else(unavailable)?, "id")?.into())
        } else {
            None
        };
        Ok(CustomerPage {
            matches,
            next_cursor,
        })
    }
    async fn checkout(
        &self,
        owner: &str,
        customer: Option<&str>,
        offer: &str,
        success: &str,
    ) -> Result<String, ApiError> {
        use zuse_protocol::cloud_billing::plans;
        let config = self.checkout.as_ref().ok_or_else(unavailable)?;
        let customer = customer.ok_or_else(unavailable)?;
        self.verify_customer(owner, customer).await?;
        // The trial is a Cloud subscription with a 7-day trial and a one-time
        // $1 price on its first invoice, paid by a card collected now.
        let trial = offer == plans::CLOUD_TRIAL_OFFER;
        let subscribed_offer = if trial { plans::CLOUD_OFFER } else { offer };
        let price = config
            .offers
            .get(subscribed_offer)
            .ok_or_else(unavailable)?;
        let trial_fee = if trial {
            Some(config.trial_fee.as_ref().ok_or_else(unavailable)?)
        } else {
            None
        };
        let trial_days = plans::TRIAL_DAYS.to_string();
        let success = success.replace("{CHECKOUT_ID}", "{CHECKOUT_SESSION_ID}");
        let mut params = vec![
            ("mode", "subscription"),
            ("allow_promotion_codes", "true"),
            ("customer", customer),
            ("client_reference_id", owner),
            ("success_url", success.as_str()),
            ("line_items[0][price]", price.as_str()),
            ("line_items[0][quantity]", "1"),
            ("metadata[account_id]", owner),
            ("metadata[offer_id]", subscribed_offer),
            ("subscription_data[metadata][account_id]", owner),
            ("subscription_data[metadata][offer_id]", subscribed_offer),
            (
                "automatic_tax[enabled]",
                if config.automatic_tax {
                    "true"
                } else {
                    "false"
                },
            ),
            ("billing_address_collection", "required"),
            ("tax_id_collection[enabled]", "true"),
            ("customer_update[address]", "auto"),
            ("customer_update[name]", "auto"),
        ];
        let mut item = 1;
        let items = ["line_items[1][price]", "line_items[2][price]"];
        let quantities = ["line_items[1][quantity]", "line_items[2][quantity]"];
        if plans::CLOUD_OFFERS.contains(&subscribed_offer) {
            if let Some(overage) = &config.overage {
                params.push((items[item - 1], overage.as_str()));
                item += 1;
            }
        }
        if let Some(fee) = trial_fee {
            params.push((items[item - 1], fee.as_str()));
            params.push((quantities[item - 1], "1"));
            params.push(("subscription_data[trial_period_days]", trial_days.as_str()));
            params.push(("payment_method_collection", "always"));
            params.push((
                "subscription_data[trial_settings][end_behavior][missing_payment_method]",
                "cancel",
            ));
            params.push(("subscription_data[metadata][trial]", "first-week"));
        }
        let result = ProviderHttp::json(
            self.http
                .request(reqwest::Method::POST, &["checkout", "sessions"])?
                .form(&params),
        )
        .await?;
        let url = checkout::required(&result, "url")?;
        secure_url(url)?;
        Ok(url.into())
    }
    async fn checkout_summary(
        &self,
        owner: &str,
        id: &str,
    ) -> Result<Option<CheckoutSummary>, ApiError> {
        let value = ProviderHttp::json(
            self.http
                .request(reqwest::Method::GET, &["checkout", "sessions", id])?,
        )
        .await?;
        if value["id"] != id || value["client_reference_id"] != owner {
            return Ok(None);
        }
        checkout::CheckoutSummary::stripe(&value).map(Some)
    }
    fn provider_id(&self) -> &'static str {
        "stripe"
    }
    fn verify_event(
        &self,
        headers: &axum::http::HeaderMap,
        body: &[u8],
        now: i64,
    ) -> Result<Option<PaymentEvent>, ApiError> {
        self.events
            .as_ref()
            .ok_or_else(unavailable)?
            .stripe_event(headers, body, now)
    }
    async fn subscription(&self, id: &str) -> Result<Subscription, ApiError> {
        let value = ProviderHttp::json(
            self.http
                .request(reqwest::Method::GET, &["subscriptions", id])?
                .query(&[
                    ("expand[]", "customer"),
                    ("expand[]", "default_payment_method"),
                ]),
        )
        .await?;
        self.events
            .as_ref()
            .ok_or_else(unavailable)?
            .stripe_subscription(id, &value)
    }
    async fn portal(&self, owner: &str, customer: Option<&str>) -> Result<String, ApiError> {
        let id = customer.filter(|s| !s.is_empty()).ok_or_else(unavailable)?;
        let customer = ProviderHttp::json(
            self.http
                .request(reqwest::Method::GET, &["customers", id])?,
        )
        .await?;
        if customer["id"] != id
            || customer["deleted"] == true
            || customer["metadata"]["account_id"] != owner
        {
            return Err(unavailable());
        }
        let mut params = vec![("customer", id), ("return_url", self.return_url.as_str())];
        if let Some(config) = &self.configuration {
            params.push(("configuration", config));
        }
        let session = ProviderHttp::json(
            self.http
                .request(reqwest::Method::POST, &["billing_portal", "sessions"])?
                .form(&params),
        )
        .await?;
        if session["customer"] != id {
            return Err(unavailable());
        }
        let url = session["url"].as_str().ok_or_else(unavailable)?;
        secure_url(url)?;
        Ok(url.into())
    }
}
impl StripePortal {
    /// The ids of everything a list returns, across its pages.
    async fn listed(&self, path: &[&str], query: &[(&str, &str)]) -> Result<Vec<String>, ApiError> {
        let mut ids: Vec<String> = vec![];
        loop {
            let mut request = self
                .http
                .request(reqwest::Method::GET, path)?
                .query(query)
                .query(&[("limit", "100")]);
            if let Some(last) = ids.last() {
                request = request.query(&[("starting_after", last)]);
            }
            let page = ProviderHttp::json(request).await?;
            let data = page["data"].as_array().ok_or_else(unavailable)?;
            for item in data {
                ids.push(checkout::required(item, "id")?.into());
            }
            if page["has_more"] != true {
                return Ok(ids);
            }
            if data.is_empty() || ids.len() > 10_000 {
                return Err(unavailable());
            }
        }
    }
}
/// Compute exports retain their original delivery identities after billing enrollment.
/// Either canonical metadata contract must name the exact application account.
fn stripe_customer_owned(value: &Value, owner: &str, id: &str) -> bool {
    let legacy = value["metadata"]["account_id"].as_str();
    let native = value["metadata"]["brokeboy_customer"].as_str();
    value["id"] == id
        && value["deleted"] != true
        && legacy.is_none_or(|id| id == owner)
        && native.is_none_or(|id| id == owner)
        && (legacy == Some(owner)
            || (native == Some(owner)
                && matches!(
                    value["metadata"]["brokeboy_environment"].as_str(),
                    Some("test" | "live")
                )))
}
struct PolarPortal {
    checkout: Option<checkout::ProviderCheckout>,
    events: Option<events::EventConfig>,
    http: ProviderHttp,
}
#[async_trait]
impl PortalProvider for PolarPortal {
    async fn report_meter(
        &self,
        event: &super::MeterEvent,
        _customer: Option<&str>,
    ) -> Result<(), ApiError> {
        self.report_usage(event).await
    }
    async fn meter_total(
        &self,
        owner: &str,
        _customer: Option<&str>,
        meter: &str,
        _start: i64,
        _end: i64,
    ) -> Result<i64, ApiError> {
        self.usage_total(owner, meter).await
    }

    async fn cancel_subscriptions(
        &self,
        owner: &str,
        _customers: &[String],
        known: &[String],
    ) -> Result<(), ApiError> {
        let page = ProviderHttp::json(
            self.http
                .request(reqwest::Method::GET, &["subscriptions", ""])?
                .query(&[
                    ("external_customer_id", owner),
                    ("active", "true"),
                    ("limit", "100"),
                ]),
        )
        .await?;
        let mut ids: std::collections::BTreeSet<String> = known.iter().cloned().collect();
        for item in page["items"].as_array().ok_or_else(unavailable)? {
            ids.insert(checkout::required(item, "id")?.into());
        }
        for id in ids {
            let value = ProviderHttp::json(
                self.http
                    .request(reqwest::Method::GET, &["subscriptions", &id])?,
            )
            .await?;
            if value["id"] != id.as_str()
                || (value["customer"]["external_id"] != owner
                    && value["metadata"]["account_id"] != owner)
            {
                return Err(ApiError::conflict("billing_customer_mismatch"));
            }
            if matches!(
                value["status"].as_str(),
                Some("canceled" | "incomplete_expired")
            ) {
                continue;
            }
            ProviderHttp::json(
                self.http
                    .request(reqwest::Method::DELETE, &["subscriptions", &id])?,
            )
            .await?;
        }
        Ok(())
    }

    fn supports_checkout(&self, offer: &str) -> bool {
        self.events.is_some()
            && self
                .checkout
                .as_ref()
                .is_some_and(|c| c.offers.contains_key(offer))
    }
    async fn checkout(
        &self,
        owner: &str,
        _customer: Option<&str>,
        offer: &str,
        success: &str,
    ) -> Result<String, ApiError> {
        let product = self
            .checkout
            .as_ref()
            .and_then(|c| c.offers.get(offer))
            .ok_or_else(unavailable)?;
        let value=ProviderHttp::json(self.http.request(reqwest::Method::POST,&["checkouts",""])?.json(&json!({"products":[product],"external_customer_id":owner,"success_url":success,"metadata":{"account_id":owner,"offer_id":offer},"allow_trial":false}))).await?;
        let url = checkout::required(&value, "url")?;
        secure_url(url)?;
        Ok(url.into())
    }
    async fn checkout_summary(
        &self,
        owner: &str,
        id: &str,
    ) -> Result<Option<CheckoutSummary>, ApiError> {
        let value = ProviderHttp::json(
            self.http
                .request(reqwest::Method::GET, &["checkouts", id])?,
        )
        .await?;
        if value["id"] != id
            || value["external_customer_id"]
                .as_str()
                .or_else(|| value["customer"]["external_id"].as_str())
                != Some(owner)
        {
            return Ok(None);
        }
        checkout::CheckoutSummary::polar(&value).map(Some)
    }
    fn provider_id(&self) -> &'static str {
        "polar"
    }
    fn verify_event(
        &self,
        headers: &axum::http::HeaderMap,
        body: &[u8],
        now: i64,
    ) -> Result<Option<PaymentEvent>, ApiError> {
        self.events
            .as_ref()
            .ok_or_else(unavailable)?
            .polar_event(headers, body, now)
    }
    async fn subscription(&self, id: &str) -> Result<Subscription, ApiError> {
        let value = ProviderHttp::json(
            self.http
                .request(reqwest::Method::GET, &["subscriptions", id])?,
        )
        .await?;
        self.events
            .as_ref()
            .ok_or_else(unavailable)?
            .polar_subscription(id, &value)
    }
    async fn portal(&self, owner: &str, _customer: Option<&str>) -> Result<String, ApiError> {
        let session = ProviderHttp::json(
            self.http
                .request(reqwest::Method::POST, &["customer-sessions", ""])?
                .json(&json!({"external_customer_id":owner})),
        )
        .await?;
        let url = session["customer_portal_url"]
            .as_str()
            .ok_or_else(unavailable)?;
        secure_url(url)?;
        Ok(url.into())
    }
}
impl BillingControl {
    pub fn with_payment_providers(mut self, providers: PaymentProviders) -> Self {
        self.payments = Some(Arc::new(providers));
        self
    }
    /// Ends everything a deleted account is paying for. Succeeds only once the
    /// payment providers confirm nothing is left to charge.
    pub(crate) async fn cancel_account(&self, owner: &str, now: i64) -> Result<(), ApiError> {
        let subscriptions: Vec<(String, String)> = sqlx::query_as("SELECT DISTINCT provider,provider_subscription_id FROM api_entitlements WHERE account_id=$1 AND provider_subscription_id IS NOT NULL AND status<>'ended' AND provider<>'manual'")
            .bind(owner).fetch_all(&self.pool).await?;
        let mut customers: Vec<String> = sqlx::query_scalar("SELECT customer_id FROM api_stripe_customers WHERE account_id=$1 AND customer_id IS NOT NULL")
            .bind(owner).fetch_all(&self.pool).await?;
        let embedded: bool = crate::db::schema::present(
            &self.pool,
            "SELECT to_regclass('zuse_brokeboy_accounts') IS NOT NULL",
        )
        .await?;
        if embedded {
            let more: Vec<String> = sqlx::query_scalar("SELECT stripe_customer_id FROM zuse_brokeboy_accounts WHERE account_id=$1 AND stripe_customer_id IS NOT NULL")
                .bind(owner).fetch_all(&self.pool).await?;
            customers.extend(more);
        }
        customers.sort();
        customers.dedup();
        let configured = self.payments.as_ref().map(|p| &p.providers);
        let reachable = |id: &str| configured.is_some_and(|p| p.contains_key(id));
        if subscriptions.iter().any(|(id, _)| !reachable(id))
            || (!customers.is_empty() && !reachable("stripe"))
        {
            return Err(unavailable());
        }
        // Every provider is asked: a checkout finished moments ago may not be
        // recorded here yet.
        for (id, provider) in configured.into_iter().flatten() {
            let known: Vec<String> = subscriptions
                .iter()
                .filter(|(provider, _)| provider == id)
                .map(|(_, subscription)| subscription.clone())
                .collect();
            provider
                .cancel_subscriptions(owner, &customers, &known)
                .await?;
        }
        sqlx::query("UPDATE api_entitlements SET status='ended',ended_at=COALESCE(ended_at,$2),paid_through=LEAST(COALESCE(paid_through,$2),$2),updated_at=$2 WHERE account_id=$1 AND (status<>'ended' OR paid_through>$2)")
            .bind(owner).bind(now).execute(&self.pool).await?;
        Ok(())
    }
    async fn portal(&self, owner: &str) -> Result<String, ApiError> {
        if let Some(url) = self.native_portal(owner).await? {
            return Ok(url);
        }
        let providers = self.payments.as_ref().ok_or_else(unavailable)?;
        let mut tx = self.owned_transaction(owner).await?;
        let ids:Vec<String>=sqlx::query_scalar("SELECT DISTINCT provider FROM api_entitlements WHERE account_id=$1 AND provider_subscription_id IS NOT NULL AND status<>'ended'").bind(owner).fetch_all(&mut *tx).await?;
        if ids.len() > 1 {
            return Err(ApiError::conflict("billing_provider_ambiguous"));
        }
        let id = ids
            .first()
            .map(String::as_str)
            .unwrap_or(&providers.default);
        let provider = providers.providers.get(id).ok_or_else(unavailable)?;
        let customer: Option<String> = if id == "stripe" {
            sqlx::query_scalar("SELECT customer_id FROM api_stripe_customers WHERE account_id=$1")
                .bind(owner)
                .fetch_optional(&mut *tx)
                .await?
                .flatten()
        } else {
            None
        };
        // The portal session is created with no connection held.
        tx.commit().await?;
        let url = provider.portal(owner, customer.as_deref()).await?;
        secure_url(&url)?;
        Ok(url)
    }
}
impl Store {
    pub async fn billing_portal(&self, owner: &str) -> Result<String, ApiError> {
        self.billing
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("cloud_billing_writes_disabled"))?
            .portal(owner)
            .await
    }
}
#[cfg(test)]
mod tests;

pub(super) fn stripe_meter_command(
    event: &super::MeterEvent,
    customer: &str,
    now: i64,
) -> Result<(String, String), ApiError> {
    let command = meter::StripeCommand::new(event, customer, now)?;
    Ok((
        command.key().into(),
        serde_json::to_string(&command)
            .map_err(|_| ApiError::conflict("billing_meter_reconciliation_required"))?,
    ))
}
