//! Onboarding's Plan step: checkout opens in the browser and the panel
//! watches the workspace's entitlements until the plan is active. The
//! state machine is plain data so its waiting, cancel and retry rules are
//! tested apart from any view; the panel owns the calls and the poll.
use super::*;
use zuse_protocol::cloud_billing::plans::PlanCatalog;

/// How often the entitlements are read again while checkout is open.
pub(crate) const POLL: std::time::Duration = std::time::Duration::from_secs(3);
/// Reads after which the wait says it is taking longer than usual (about
/// five minutes): the tab may have been closed.
pub(crate) const SLOW_AFTER: u32 = 100;

/// Where the Plan step's checkout stands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PlanCheckout {
    /// Plans are shown; nothing has been chosen yet.
    #[default]
    Choosing,
    /// A checkout link was asked for.
    Opening { offer: &'static str },
    /// Checkout is open in the browser (or a trial is converting); the plan
    /// is being watched for. `url` reopens an abandoned tab.
    Waiting {
        offer: &'static str,
        url: Option<String>,
        polls: u32,
    },
    /// The plan arrived.
    Active,
    /// Checkout could not open; the plans stay to try again.
    Failed { offer: &'static str, error: String },
}

impl PlanCheckout {
    /// Asks for `offer`'s checkout. Returns whether a request should go out:
    /// never twice at once, and never once the plan is active.
    pub fn start(&mut self, offer: &'static str) -> bool {
        match self {
            Self::Opening { .. } | Self::Active => false,
            _ => {
                *self = Self::Opening { offer };
                true
            }
        }
    }
    /// The checkout request's answer. Returns the link to open, if any.
    pub fn opened(&mut self, result: Result<Value, String>) -> Option<String> {
        let Self::Opening { offer } = *self else {
            return None;
        };
        let url = result.as_ref().ok().and_then(|value| {
            value["data"]["checkoutUrl"]
                .as_str()
                .or_else(|| value["data"]["portalUrl"].as_str())
                .filter(|url| url.starts_with("https://"))
                .map(str::to_owned)
        });
        *self = match (result, &url) {
            (_, Some(url)) => Self::Waiting {
                offer,
                url: Some(url.clone()),
                polls: 0,
            },
            // A trial turned into Cloud: nothing to open, the plan follows.
            (Ok(value), None) if value["data"]["trialConverted"] == true => Self::Waiting {
                offer,
                url: None,
                polls: 0,
            },
            (Ok(_), None) => Self::Failed {
                offer,
                error: "The billing provider returned an invalid checkout link. Try again.".into(),
            },
            (Err(error), None) => Self::Failed { offer, error },
        };
        url
    }
    /// The workspace's plan as last read. An active plan ends any wait.
    pub fn plan_read(&mut self, subscribed: Option<bool>) {
        if subscribed == Some(true) && self.watching() {
            *self = Self::Active;
        }
    }
    /// One more entitlements read went out while waiting.
    pub fn polled(&mut self) {
        if let Self::Waiting { polls, .. } = self {
            *polls = polls.saturating_add(1);
        }
    }
    /// "Choose another plan": stops waiting. A payment finished later still
    /// arrives with the next entitlements read.
    pub fn cancel(&mut self) {
        if !matches!(self, Self::Active) {
            *self = Self::Choosing;
        }
    }
    /// Checkout was asked for or is open: keep reading the plan.
    pub fn watching(&self) -> bool {
        matches!(self, Self::Opening { .. } | Self::Waiting { .. })
    }
    /// The wait has gone on long enough to offer reopening or another plan.
    pub fn slow(&self) -> bool {
        matches!(self, Self::Waiting { polls, .. } if *polls >= SLOW_AFTER)
    }
    /// The offer being checked out, or the one that failed.
    pub fn offer(&self) -> Option<&'static str> {
        match self {
            Self::Opening { offer } | Self::Waiting { offer, .. } | Self::Failed { offer, .. } => {
                Some(offer)
            }
            _ => None,
        }
    }
    pub fn error(&self) -> Option<&str> {
        match self {
            Self::Failed { error, .. } => Some(error),
            _ => None,
        }
    }
    pub fn url(&self) -> Option<&str> {
        match self {
            Self::Waiting { url, .. } => url.as_deref(),
            _ => None,
        }
    }
}

impl RepositoryPanel {
    /// Whether the workspace has an active Cloud plan: the host's answer,
    /// else this panel's own entitlements read; `None` until either knows.
    pub fn plan_status(&self) -> Option<bool> {
        if self.host_subscribed == Some(true) || self.plan_subscribed == Some(true) {
            return Some(true);
        }
        self.plan_subscribed.or(self.host_subscribed)
    }
    /// The plans the server offers (from the entitlements read).
    pub fn plan_catalog(&self) -> Option<&PlanCatalog> {
        self.plan_catalog.as_ref()
    }
    pub fn plan_checkout(&self) -> &PlanCheckout {
        &self.plan_checkout
    }
    /// Opens checkout for `offer` in the browser, then watches for the plan.
    pub fn start_plan_checkout(&mut self, offer: &'static str, cx: &mut Context<Self>) {
        if !self.plan_checkout.start(offer) {
            return;
        }
        // One idempotency key per offer, so a retried request never opens a
        // second checkout.
        let key = match &self.plan_checkout_key {
            Some((pending, key)) if *pending == offer => key.clone(),
            _ => {
                let key = uuid::Uuid::new_v4().to_string();
                self.plan_checkout_key = Some((offer, key.clone()));
                key
            }
        };
        self.call(
            "plan-checkout",
            methods::CLOUD_BILLING_CHECKOUT,
            json!({"offerId": offer, "idempotencyKey": key}),
            cx,
        );
        cx.notify();
    }
    /// Opens the checkout tab again.
    pub fn reopen_plan_checkout(&mut self, cx: &mut Context<Self>) {
        if let Some(url) = self.plan_checkout.url() {
            cx.open_url(url);
        }
    }
    /// "Choose another plan".
    pub fn cancel_plan_checkout(&mut self, cx: &mut Context<Self>) {
        self.plan_checkout.cancel();
        self.plan_poll = None;
        cx.notify();
    }
    pub(super) fn receive_plan_checkout(
        &mut self,
        result: Result<Value, String>,
        cx: &mut Context<Self>,
    ) {
        if result.is_ok() {
            self.plan_checkout_key = None;
        }
        if let Some(url) = self.plan_checkout.opened(result) {
            cx.open_url(&url);
        }
        self.schedule_plan_poll(cx);
        cx.notify();
    }
    /// A fresh plan read: ends the wait once the plan is active and lets
    /// the image start building.
    pub(super) fn plan_arrived(&mut self, cx: &mut Context<Self>) {
        let before = self.plan_checkout.clone();
        self.plan_checkout.plan_read(self.plan_status());
        if self.plan_checkout != before {
            self.plan_poll = None;
        }
        if self.plan_status() == Some(true) {
            self.schedule_image_check(cx);
        }
    }
    /// While checkout is open, rereads the plan every few seconds until it
    /// arrives; the account feed's billing hint may bring it sooner.
    fn schedule_plan_poll(&mut self, cx: &mut Context<Self>) {
        if self.plan_poll.is_some() || !self.plan_checkout.watching() {
            return;
        }
        self.plan_poll = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(POLL).await;
            let _ = this.update(cx, |this, cx| {
                this.plan_poll = None;
                if !this.plan_checkout.watching() {
                    return;
                }
                if !this.pending.values().any(|p| p.kind == "plan-entitlements") {
                    this.plan_checkout.polled();
                    this.call(
                        "plan-entitlements",
                        methods::CLOUD_BILLING_ENTITLEMENTS,
                        json!({}),
                        cx,
                    );
                }
                this.schedule_plan_poll(cx);
                cx.notify();
            });
        }));
    }
    /// Puts the checkout in `state` as if it got there. For fixtures.
    #[doc(hidden)]
    pub fn fixture_plan_checkout(&mut self, state: PlanCheckout, cx: &mut Context<Self>) {
        if state == PlanCheckout::Active {
            self.plan_subscribed = Some(true);
        }
        self.plan_checkout = state;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::prelude::v1::test;
    use zuse_protocol::cloud_billing::plans;

    #[test]
    fn checkout_waits_for_the_plan_then_is_active() {
        let mut checkout = PlanCheckout::default();
        assert!(checkout.start(plans::CLOUD_TRIAL_OFFER));
        // Never a second request while the first is out.
        assert!(!checkout.start(plans::CLOUD_OFFER));
        assert!(checkout.watching());
        let url = checkout.opened(Ok(
            json!({"data": {"checkoutUrl": "https://pay.example.test/c"}}),
        ));
        assert_eq!(url.as_deref(), Some("https://pay.example.test/c"));
        assert_eq!(checkout.url(), Some("https://pay.example.test/c"));
        assert_eq!(checkout.offer(), Some(plans::CLOUD_TRIAL_OFFER));
        // Not paid yet: still waiting.
        checkout.plan_read(Some(false));
        checkout.polled();
        assert!(checkout.watching() && !checkout.slow());
        checkout.plan_read(Some(true));
        assert_eq!(checkout, PlanCheckout::Active);
        // Cancelling after the plan arrived changes nothing.
        checkout.cancel();
        assert_eq!(checkout, PlanCheckout::Active);
        assert!(!checkout.start(plans::CLOUD_OFFER));
    }

    #[test]
    fn cancel_and_retry_choose_again() {
        let mut checkout = PlanCheckout::default();
        checkout.start(plans::CLOUD_OFFER);
        checkout.opened(Ok(
            json!({"data": {"checkoutUrl": "https://pay.example.test/c"}}),
        ));
        for _ in 0..SLOW_AFTER {
            checkout.polled();
        }
        assert!(checkout.slow());
        checkout.cancel();
        assert_eq!(checkout, PlanCheckout::Choosing);
        assert!(!checkout.watching());
        // A plan arriving after cancel doesn't pretend a checkout finished.
        checkout.plan_read(Some(true));
        assert_eq!(checkout, PlanCheckout::Choosing);
        // Failures keep the offer so Try again picks it up.
        assert!(checkout.start(plans::CLOUD_MAX_OFFER));
        checkout.opened(Err("Card declined".into()));
        assert_eq!(checkout.error(), Some("Card declined"));
        assert_eq!(checkout.offer(), Some(plans::CLOUD_MAX_OFFER));
        assert!(checkout.start(plans::CLOUD_MAX_OFFER));
    }

    #[test]
    fn only_secure_checkout_links_open_and_trials_convert_in_place() {
        let mut checkout = PlanCheckout::default();
        checkout.start(plans::CLOUD_OFFER);
        assert_eq!(
            checkout.opened(Ok(
                json!({"data": {"checkoutUrl": "http://pay.example.test"}})
            )),
            None
        );
        assert!(checkout.error().is_some());
        checkout.start(plans::CLOUD_OFFER);
        assert_eq!(
            checkout.opened(Ok(json!({"data": {"trialConverted": true}}))),
            None
        );
        assert!(checkout.watching());
        assert_eq!(checkout.url(), None);
        // A stray answer after cancel is ignored.
        checkout.cancel();
        assert_eq!(
            checkout.opened(Ok(
                json!({"data": {"checkoutUrl": "https://pay.example.test"}})
            )),
            None
        );
        assert_eq!(checkout, PlanCheckout::Choosing);
    }
}
