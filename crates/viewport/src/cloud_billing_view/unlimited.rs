//! The unlimited open models add-on: a card under the plans that sells it,
//! or shows its state once subscribed.
use super::*;
use crate::cloud_settings::kit::{self, Tone};
use crate::cloud_settings::style::icon_label_button;
use zuse_model::cloud_billing::dollars;
use zuse_protocol::cloud_billing::plans::{
    self, AddonOffer, AddonStatus, AddonSubscription, PlanCatalog,
};

pub const UNLIMITED_TITLE: &str = "Unlimited open models";
pub const UNLIMITED_LINE: &str =
    "Open models like DeepSeek, Kimi, Qwen and GLM without using credits";
const UNLIMITED_TIP: &str = "Covered open models show Unlimited in the model picker and don't use your credits. Billed monthly, separately from your Cloud plan.";

/// What the add-on card shows, if anything.
#[derive(Debug, PartialEq, Eq)]
pub enum UnlimitedCard<'a> {
    /// Offered and not subscribed: the price and a checkout button.
    Offer {
        offer: &'static str,
        price_micros: i64,
    },
    /// Subscribed: its state and a Manage button.
    Subscribed(&'a AddonSubscription),
}

/// The card for this account: its state while subscribed, the offer while
/// the server sells it to an account with a cloud plan, else none (and none
/// from servers that don't send the add-on).
pub fn unlimited_card(
    catalog: Option<&PlanCatalog>,
    cloud_plan: Option<bool>,
) -> Option<UnlimitedCard<'_>> {
    let addon: &AddonOffer = catalog?.unlimited.as_ref()?;
    if let Some(subscription) = &addon.subscription {
        return Some(UnlimitedCard::Subscribed(subscription));
    }
    let offer = plans::BOUNDLESS_OFFERS
        .into_iter()
        .find(|offer| *offer == addon.offer_id)?;
    (addon.available && cloud_plan == Some(true)).then_some(UnlimitedCard::Offer {
        offer,
        price_micros: addon.price_micros,
    })
}

/// The state pill and the line beside it.
pub fn unlimited_state(subscription: &AddonSubscription) -> (&'static str, Tone, String) {
    match subscription.status {
        AddonStatus::Active => (
            "Active",
            Tone::Ready,
            format!("Renews {}", super::plans::date(subscription.until)),
        ),
        AddonStatus::Canceling => (
            "Canceling",
            Tone::Attention,
            format!("Ends {}", super::plans::date(subscription.until)),
        ),
        AddonStatus::Suspended => ("Suspended", Tone::Error, "Payment needed".into()),
    }
}

pub(super) fn card<T: 'static>(
    card: UnlimitedCard<'_>,
    busy: bool,
    cx: &mut Context<T>,
    act: impl Fn(&mut T, Action, &mut Window, &mut Context<T>) + Copy + 'static,
) -> Div {
    let (pill, title, trailing) = match card {
        UnlimitedCard::Offer {
            offer,
            price_micros,
        } => (
            None,
            format!("{}/mo", dollars(price_micros)),
            kit::primary_button("unlimited-models-checkout", "Add unlimited", !busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    if !busy {
                        act(this, Action::Checkout(offer), window, cx)
                    }
                }))
                .into_any_element(),
        ),
        UnlimitedCard::Subscribed(subscription) => {
            let (label, tone, line) = unlimited_state(subscription);
            (
                Some(kit::pill(label, tone)),
                line,
                icon_label_button(
                    "unlimited-models-manage",
                    "arrow-up-right",
                    "Manage",
                    false,
                    busy,
                    busy,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if !busy {
                        act(this, Action::ManageSubscription, window, cx)
                    }
                }))
                .into_any_element(),
            )
        }
    };
    kit::section(
        UNLIMITED_TITLE,
        UNLIMITED_TIP,
        pill.map(IntoElement::into_any_element),
        kit::row_item(true, None, title, UNLIMITED_LINE, Some(trailing)),
    )
}

#[cfg(test)]
mod tests {
    use super::{Tone, UnlimitedCard, unlimited_card, unlimited_state};
    use zuse_protocol::cloud_billing::plans::{self, AddonOffer, AddonStatus, PlanCatalog};
    use zuse_protocol::cloud_billing::plans::{AddonSubscription, unlimited_offer};

    fn with(addon: Option<AddonOffer>) -> PlanCatalog {
        let mut catalog = plans::catalog(false, &|_| true, plans::ENTERPRISE_CONTACT_FALLBACK);
        catalog.unlimited = addon;
        catalog
    }

    #[test]
    fn the_card_shows_only_what_the_server_offers() {
        let offered = with(Some(unlimited_offer(true)));
        assert_eq!(
            unlimited_card(Some(&offered), Some(true)),
            Some(UnlimitedCard::Offer {
                offer: plans::BOUNDLESS_MAX_OFFER,
                price_micros: 209_000_000
            }),
            "offered to an account with a cloud plan"
        );
        assert_eq!(
            unlimited_card(Some(&offered), Some(false)),
            None,
            "no cloud plan, no add-on"
        );
        assert_eq!(unlimited_card(Some(&offered), None), None);
        let unsold = with(Some(unlimited_offer(false)));
        assert_eq!(unlimited_card(Some(&unsold), Some(true)), None);
        let mut renamed = unlimited_offer(true);
        renamed.offer_id = "boundless-ultra-v9".into();
        assert_eq!(
            unlimited_card(Some(&with(Some(renamed))), Some(true)),
            None,
            "an offer this app can't check out"
        );
    }

    #[test]
    fn a_subscription_shows_its_state_and_manage() {
        let mut addon = unlimited_offer(false);
        addon.subscription = Some(AddonSubscription {
            status: AddonStatus::Canceling,
            until: 1_800_000_000_000,
        });
        let catalog = with(Some(addon));
        let Some(UnlimitedCard::Subscribed(subscription)) =
            unlimited_card(Some(&catalog), Some(false))
        else {
            panic!("a subscription shows even when it's no longer sold");
        };
        let (label, tone, line) = unlimited_state(subscription);
        assert_eq!((label, tone), ("Canceling", Tone::Attention));
        assert!(line.starts_with("Ends "), "{line}");
        let active = AddonSubscription {
            status: AddonStatus::Active,
            until: 1_800_000_000_000,
        };
        assert!(unlimited_state(&active).2.starts_with("Renews "));
        let suspended = AddonSubscription {
            status: AddonStatus::Suspended,
            until: 0,
        };
        assert_eq!(unlimited_state(&suspended).0, "Suspended");
    }

    #[test]
    fn servers_without_the_add_on_show_no_card() {
        // The current production server sends a catalog without `unlimited`.
        let old: PlanCatalog = serde_json::from_value(serde_json::json!({
            "plans": [], "trialAvailable": false, "trialDays": 7, "trialPriceMicros": 1_000_000,
            "trialMachineMinutes": 480, "enterpriseContactUrl": "mailto:a@example.invalid"
        }))
        .unwrap();
        assert_eq!(unlimited_card(Some(&old), Some(true)), None);
        assert_eq!(unlimited_card(None, Some(true)), None, "no catalog at all");
    }
}
