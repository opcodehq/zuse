//! Merchant-configured payment/invoice portal that cannot reprice negotiated deals.
use super::*;
use brokeboy::{
    provider::{PaymentCommand, ProviderEvent},
    storage::BillingFuture,
};
use std::collections::BTreeMap;
use zeroize::Zeroizing;
pub(super) struct RestrictedPortal {
    inner: Arc<dyn PaymentProvider>,
    key: Zeroizing<String>,
    configuration: String,
    http: reqwest::Client,
}
fn configuration_safe(config: &Value, live: bool) -> bool {
    config["active"] == true
        && config["features"]["subscription_update"]["enabled"] == false
        && config["livemode"] == live
}
impl RestrictedPortal {
    pub(super) fn wrap(
        inner: Arc<dyn PaymentProvider>,
        key: String,
        configuration: String,
    ) -> Result<Arc<dyn PaymentProvider>, ApiError> {
        if !configuration.starts_with("bpc_")
            || !configuration
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_')
        {
            return Err(ApiError::bad_request(
                "invalid_billing_portal_configuration",
            ));
        }
        Ok(Arc::new(Self {
            inner,
            key: Zeroizing::new(key),
            configuration,
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(15))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|_| ApiError::unavailable("billing_portal_unavailable"))?,
        }))
    }
}
impl PaymentProvider for RestrictedPortal {
    fn provider_id(&self) -> &str {
        self.inner.provider_id()
    }
    fn supports_customer_refresh(&self, p: &str) -> bool {
        self.inner.supports_customer_refresh(p)
    }
    fn close(&self) -> BillingFuture<'_, ()> {
        self.inner.close()
    }
    fn verify_resource(&self, key: String, id: String) -> BillingFuture<'_, ()> {
        self.inner.verify_resource(key, id)
    }
    fn verify(
        &self,
        headers: BTreeMap<String, String>,
        body: Vec<u8>,
    ) -> BillingFuture<'_, Option<ProviderEvent>> {
        self.inner.verify(headers, body)
    }
    fn reconcile(&self, event: ProviderEvent) -> BillingFuture<'_, ProviderEvent> {
        self.inner.reconcile(event)
    }
    fn execute(&self, command: PaymentCommand) -> BillingFuture<'_, Value> {
        Box::pin(async move {
            let restricted = command.kind == "portal" && command.input["restrictedPortal"] == true;
            if !restricted {
                return self.inner.execute(command).await;
            }
            let key = format!("{}:restricted", command.id);
            let return_url = command.input["returnUrl"]
                .as_str()
                .ok_or_else(|| BillingError::new("billing_portal_unavailable"))?
                .to_owned();
            let config: Value = self
                .http
                .get(format!(
                    "https://api.stripe.com/v1/billing_portal/configurations/{}",
                    self.configuration
                ))
                .bearer_auth(self.key.as_str())
                .send()
                .await
                .map_err(|_| BillingError::new("billing_portal_unavailable"))?
                .error_for_status()
                .map_err(|_| BillingError::new("billing_portal_unavailable"))?
                .json()
                .await
                .map_err(|_| BillingError::new("billing_portal_unavailable"))?;
            if !configuration_safe(&config, self.key.starts_with("sk_live_")) {
                return Err(BillingError::new("billing_portal_configuration_unsafe"));
            }
            // Delegate customer verification and registration to the pinned adapter.
            let mut result = self.inner.execute(command).await?;
            let customer = result["stripeCustomerId"]
                .as_str()
                .ok_or_else(|| BillingError::new("billing_portal_unavailable"))?;
            let portal: Value = self
                .http
                .post("https://api.stripe.com/v1/billing_portal/sessions")
                .bearer_auth(self.key.as_str())
                .header("Idempotency-Key", key)
                .form(&[
                    ("customer", customer),
                    ("return_url", return_url.as_str()),
                    ("configuration", self.configuration.as_str()),
                ])
                .send()
                .await
                .map_err(|_| BillingError::new("billing_portal_unavailable"))?
                .error_for_status()
                .map_err(|_| BillingError::new("billing_portal_unavailable"))?
                .json()
                .await
                .map_err(|_| BillingError::new("billing_portal_unavailable"))?;
            let url = portal["url"]
                .as_str()
                .ok_or_else(|| BillingError::new("billing_portal_unavailable"))?;
            secure_url(url).map_err(|_| BillingError::new("billing_portal_unavailable"))?;
            result["url"] = json!(url);
            Ok(result)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn custom_portal_requires_explicit_no_repricing_and_matching_environment() {
        let mut config = json!({"active":true,"livemode":false,"features":{"subscription_update":{"enabled":false}}});
        assert!(configuration_safe(&config, false));
        assert!(!configuration_safe(&config, true));
        config["features"]["subscription_update"]["enabled"] = json!(true);
        assert!(!configuration_safe(&config, false));
        assert!(!configuration_safe(
            &json!({"active":true,"livemode":false}),
            false
        ));
    }
}
