//! Paying for the plan before the first week is over. The API only ever hands
//! out a link; the charge happens when the person presses the button on that
//! page, which names the price and says the week is already paid.
use super::*;
use zuse_protocol::cloud_billing::plans;

/// What the confirmation page shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanStartOffer {
    /// The first month's price in the subscription's currency, before tax.
    pub cents: i64,
    pub currency: String,
    /// When the plan starts by itself.
    pub week_ends_at: i64,
}
/// What pressing the button did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanStart {
    /// Paid: the plan runs from now.
    Paid { cents: i64, currency: String },
    /// Not paid, so the first week goes on. `pay_url` takes another card.
    Unpaid { pay_url: String },
}
impl PlanStart {
    /// The provider's answer: a change it holds back is one it wasn't paid for.
    pub(super) fn stripe(v: &Value) -> Result<Self, ApiError> {
        let invoice = &v["latest_invoice"];
        if v["pending_update"].is_object() {
            let pay_url = checkout::required(invoice, "hosted_invoice_url")?;
            secure_url(pay_url)?;
            return Ok(Self::Unpaid {
                pay_url: pay_url.into(),
            });
        }
        if v["status"] != "active" {
            return Err(unavailable());
        }
        Ok(Self::Paid {
            cents: invoice["amount_paid"].as_i64().ok_or_else(unavailable)?,
            currency: checkout::required(invoice, "currency")?.into(),
        })
    }
}
/// The running first week a ticket's account could end early.
struct FirstWeek {
    provider: Arc<dyn PortalProvider>,
    sub: Subscription,
}
impl BillingControl {
    /// The account's first week as the provider knows it, or `None` when it is
    /// over, already became the plan, or is being cancelled.
    async fn first_week(&self, owner: &str) -> Result<Option<FirstWeek>, ApiError> {
        let providers = self.payments.as_ref().ok_or_else(unavailable)?;
        let rows: Vec<(String, String)> = sqlx::query_as("SELECT provider,provider_subscription_id FROM api_entitlements WHERE account_id=$1 AND offer_id=$2 AND status<>'ended' AND provider_subscription_id IS NOT NULL").bind(owner).bind(plans::CLOUD_OFFER).fetch_all(&self.pool).await?;
        for (provider, id) in rows {
            let Some(provider) = providers.providers.get(&provider).cloned() else {
                continue;
            };
            let sub = provider.subscription(&id).await?;
            if sub.owner != owner {
                return Err(ApiError::unavailable("billing_subscription_mismatch"));
            }
            if sub.trialing && !sub.canceling && sub.offer == plans::CLOUD_OFFER {
                return Ok(Some(FirstWeek { provider, sub }));
            }
        }
        Ok(None)
    }
    fn plan_start_owner(&self, ticket: &str, now: i64) -> Result<String, ApiError> {
        self.payments
            .as_ref()
            .and_then(|providers| providers.checkout.as_ref())
            .ok_or_else(|| ApiError::unavailable("billing_approval_pending"))?
            .signer
            .verify_plan_start(ticket, now)
    }
}
impl Store {
    /// What the confirmation page for `ticket` offers; `None` when there is
    /// nothing left to start.
    pub async fn plan_start_offer(
        &self,
        ticket: &str,
        now: i64,
    ) -> Result<Option<PlanStartOffer>, ApiError> {
        let billing = self.billing.as_ref().ok_or_else(unavailable)?;
        let owner = billing.plan_start_owner(ticket, now)?;
        let Some(week) = billing.first_week(&owner).await? else {
            return Ok(None);
        };
        let (cents, currency) = week.provider.plan_price(&week.sub.id).await?;
        Ok(Some(PlanStartOffer {
            cents,
            currency,
            week_ends_at: week.sub.paid_through,
        }))
    }
    /// Pays for the plan now, as the person confirmed on that page.
    pub async fn start_plan(&self, ticket: &str, now: i64) -> Result<Option<PlanStart>, ApiError> {
        use sha2::{Digest, Sha256};
        let billing = self.billing.as_ref().ok_or_else(unavailable)?;
        let owner = billing.plan_start_owner(ticket, now)?;
        let Some(week) = billing.first_week(&owner).await? else {
            return Ok(None);
        };
        // One page is one payment, however often its button is pressed.
        let key = format!("zuse-plan-start:{:x}", Sha256::digest(ticket));
        week.provider.start_plan(&week.sub.id, &key).await.map(Some)
    }
}
