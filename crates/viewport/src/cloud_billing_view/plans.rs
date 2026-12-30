//! Cloud plans in machine minutes: plan copy, the plan comparison, the trial
//! offer, the minutes meter and holds. Machine minutes are the headline,
//! hours a hint; dollars appear only on prices and pay as you go.
use super::*;
use crate::tooltip::TooltipExt as _;
use zuse_model::cloud_billing::{dollars, grouped, machine_minutes, machine_size, monthly};
use zuse_protocol::cloud_billing::plans::{self, PlanCatalog, PlanId, PlanOffer};
use zuse_protocol::cloud_billing::{HoldReason, PlanUsage};

pub const TRIAL_COPY: &str = "Try Cloud for $1 for a week with 8 vCPU-hours, then $20/month for 160 vCPU-hours. Choose Standard or Large.";
pub const ENTERPRISE_COPY: &str =
    "More machine minutes, larger computers, invoicing and support for your team.";

/// The server's catalog, or the published plans from older servers.
pub fn catalog(catalog: Option<&PlanCatalog>) -> PlanCatalog {
    catalog
        .cloned()
        .unwrap_or_else(|| plans::catalog(false, &|_| true, plans::ENTERPRISE_CONTACT_FALLBACK))
}
pub(super) fn date(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|d| d.with_timezone(&chrono::Local).format("%b %-d").to_string())
        .unwrap_or_default()
}
pub fn plan_id(summary: Option<&BillingSummary>) -> Option<PlanId> {
    Some(summary?.plan.as_ref()?.plan_id)
}
/// One machine minute is one vCPU-minute, regardless of computer size.
pub(crate) fn vcpu_hours(minutes: i64) -> String {
    let minutes = minutes.max(0);
    match minutes {
        60 => "1 vCPU-hour".into(),
        n if n % 60 == 0 => format!("{} vCPU-hours", grouped(n / 60)),
        n => format!("≈{:.2} vCPU-hours", n as f64 / 60.),
    }
}

#[cfg(test)]
mod tests {
    use super::{PlanControl, PlanId, catalog, plan_control, plans, vcpu_hours};

    #[test]
    fn max_tiers_route_to_their_own_checkout() {
        let catalog = catalog(None);
        for (id, key, price, hours) in [
            (PlanId::CloudMax2x, "cloud-max-2x-v1", 100, "800 vCPU-hours"),
            (
                PlanId::CloudMax4x,
                "cloud-max-4x-v1",
                200,
                "1,600 vCPU-hours",
            ),
        ] {
            let card = catalog.plans.iter().find(|o| o.plan_id == id).unwrap();
            assert_eq!(card.price_micros, price * 1_000_000);
            assert_eq!(vcpu_hours(card.included_machine_minutes), hours);
            assert_eq!(
                plan_control(card, Some(id), true),
                PlanControl::Current("Current plan")
            );
            for from in [None, Some(PlanId::CloudMax)] {
                assert!(
                    matches!(plan_control(card, from, from.is_some()), PlanControl::Checkout { offer, primary: true, .. } if offer == key)
                );
            }
        }
        let lower = catalog
            .plans
            .iter()
            .find(|o| o.plan_id == PlanId::CloudMax2x)
            .unwrap();
        assert!(matches!(
            plan_control(lower, Some(PlanId::CloudMax4x), true),
            PlanControl::Checkout {
                offer: plans::CLOUD_MAX_2X_OFFER,
                primary: false,
                ..
            }
        ));
    }

    #[test]
    fn allowances_use_vcpu_time_including_legacy_periods() {
        for (id, hours) in [
            (PlanId::CloudTrial, 8),
            (PlanId::Cloud, 160),
            (PlanId::CloudMax, 400),
        ] {
            assert_eq!(
                vcpu_hours(id.plan().included_machine_minutes()),
                format!("{hours} vCPU-hours")
            );
        }
        assert_eq!(vcpu_hours(33_600), "560 vCPU-hours");
        assert_eq!(vcpu_hours(60), "1 vCPU-hour");
        assert_eq!(vcpu_hours(1), "≈0.02 vCPU-hours");
    }
}

/// "Cloud · $20/month"; in the first week, that it is paid and running, so
/// nobody takes the monthly plan for a step they still have to do.
pub fn plan_title(p: &PlanUsage) -> String {
    if week_on(p) {
        format!(
            "Paid. Your {} week is on until {}",
            dollars(p.price_micros),
            date(p.trial_ends_at.unwrap_or(p.renews_at))
        )
    } else if p.trial {
        format!(
            "Cloud trial · {} for the first week",
            dollars(p.price_micros)
        )
    } else {
        format!("{} · {}", p.plan_name, monthly(p.price_micros))
    }
}
/// The first week is running and has minutes left.
fn week_on(p: &PlanUsage) -> bool {
    p.trial && !p.usage_hold
}
/// "160 vCPU-hours · 9,600 machine minutes".
pub fn allowance_line(p: &PlanUsage) -> String {
    if week_on(p) {
        return "Nothing else to press. Start a cloud chat whenever you like.".into();
    }
    format!(
        "{} · {}",
        vcpu_hours(p.included_machine_minutes),
        machine_minutes(p.included_machine_minutes)
    )
}
/// "Renews Dec 1", or "$20/month from Jan 5" in the first week.
pub fn renews_line(p: &PlanUsage) -> String {
    if p.trial {
        format!(
            "{} from {}",
            monthly(PlanId::Cloud.plan().price_micros),
            date(p.trial_ends_at.unwrap_or(p.renews_at))
        )
    } else {
        format!("Renews {}", date(p.renews_at))
    }
}
/// "2,400 of 9,600 machine minutes used · 7,200 left".
pub fn meter_line(p: &PlanUsage) -> String {
    format!(
        "{} of {} used · {} left",
        grouped(p.used_machine_minutes.min(p.included_machine_minutes)),
        machine_minutes(p.included_machine_minutes),
        grouped(p.remaining_machine_minutes)
    )
}
pub fn meter_hint(p: &PlanUsage) -> String {
    format!("{} left", vcpu_hours(p.remaining_machine_minutes))
}
/// "2,880 extra machine minutes this month ($6.00) · cap $25"; none when zero.
pub fn extra_line(p: &PlanUsage) -> Option<String> {
    (p.extra_machine_minutes > 0).then(|| {
        format!(
            "{} extra machine minutes this month ({}) · cap {}",
            grouped(p.extra_machine_minutes),
            usd(p.extra_charge_micros),
            dollars(p.overage_cap_micros)
        )
    })
}
/// What the one shared balance went to: "Machine time $3.10 · Models $1.25".
/// `None` until credit models are used, when everything is machine time.
pub fn split_line(p: &PlanUsage) -> Option<String> {
    (p.model_usage_micros > 0).then(|| {
        format!(
            "Machine time {} · Models {}",
            usd(p.machine_usage_micros),
            usd(p.model_usage_micros)
        )
    })
}
/// "Trial · ends Nov 26 · 240 of 480 machine minutes left".
pub fn trial_line(p: &PlanUsage) -> String {
    let mut parts = vec!["Trial".to_owned()];
    if let Some(end) = p.trial_ends_at {
        parts.push(format!("ends {}", date(end)));
    }
    parts.push(format!(
        "{} of {} left",
        grouped(p.remaining_machine_minutes),
        machine_minutes(p.included_machine_minutes)
    ));
    parts.join(" · ")
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoldButton {
    StartCloud,
    RaiseCap,
    UpgradeMax,
    UpgradeMax2x,
    UpgradeMax4x,
}
/// Paying for Cloud before the first week ends. It opens a page that asks
/// first, and names the price everywhere it stands.
const PAY_NOW: &str = "Pay $20 now";
impl HoldButton {
    pub fn label(self) -> &'static str {
        match self {
            Self::StartCloud => PAY_NOW,
            Self::RaiseCap => "Raise cap",
            Self::UpgradeMax => "Upgrade to Cloud Max",
            Self::UpgradeMax2x => "Upgrade to Cloud Max 2x",
            Self::UpgradeMax4x => "Upgrade to Cloud Max 4x",
        }
    }
    fn action(self) -> Action {
        match self {
            Self::StartCloud => Action::Checkout(plans::CLOUD_OFFER),
            Self::RaiseCap => Action::RaiseCap,
            Self::UpgradeMax => Action::Checkout(plans::CLOUD_MAX_OFFER),
            Self::UpgradeMax2x => Action::Checkout(plans::CLOUD_MAX_2X_OFFER),
            Self::UpgradeMax4x => Action::Checkout(plans::CLOUD_MAX_4X_OFFER),
        }
    }
}
/// The hold message and the buttons that clear it.
pub fn hold(p: &PlanUsage) -> Option<(String, Vec<HoldButton>)> {
    if !p.usage_hold {
        return None;
    }
    Some(match p.hold_reason? {
        HoldReason::TrialAllowanceUsed => (
            format!(
                "Your first week's minutes are used up. Cloud starts by itself on {}, or pay now to go on today.",
                date(p.trial_ends_at.unwrap_or(p.renews_at))
            ),
            vec![HoldButton::StartCloud],
        ),
        HoldReason::TrialUnavailable => (
            "This card or account has already used a trial.".into(),
            vec![HoldButton::StartCloud],
        ),
        HoldReason::AllowanceUsed => (
            format!(
                "Your workspace agreement's machine minutes are used up. Cloud computers are paused until {}.",
                date(p.renews_at)
            ),
            vec![],
        ),
        HoldReason::CapReached => {
            let mut buttons = vec![HoldButton::RaiseCap];
            match p.plan_id {
                PlanId::Cloud => buttons.push(HoldButton::UpgradeMax),
                PlanId::CloudMax => buttons.push(HoldButton::UpgradeMax2x),
                PlanId::CloudMax2x => buttons.push(HoldButton::UpgradeMax4x),
                _ => {}
            }
            (
                format!(
                    "You reached your {} pay-as-you-go cap. Cloud computers are paused until {}.",
                    dollars(p.overage_cap_micros),
                    date(p.renews_at)
                ),
                buttons,
            )
        }
    })
}
fn warning_tone() -> Hsla {
    hsla(21.6 / 360., 0.982, 0.567, 1.)
}
fn lime() -> Hsla {
    palette::rgb(0x89ca21).into()
}
pub(super) fn hold_banner<T: 'static>(
    summary: &BillingSummary,
    busy: bool,
    cx: &mut Context<T>,
    act: impl Fn(&mut T, Action, &mut Window, &mut Context<T>) + Copy + 'static,
) -> Option<Stateful<Div>> {
    let (text, buttons) = hold(summary.plan.as_ref()?)?;
    let mut controls = div().flex().items_center().gap(px(6.));
    for (i, kind) in buttons.into_iter().enumerate() {
        let action = kind.action();
        let checkout = matches!(action, Action::Checkout(_));
        let disabled = checkout && busy;
        controls = controls.child(
            button(
                ("cloud-hold-action", i),
                kind.label(),
                i == 0,
                disabled,
                disabled,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                if !disabled {
                    act(this, action, window, cx)
                }
            })),
        );
    }
    Some(
        div()
            .id("cloud-usage-hold")
            .role(Role::Alert)
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(12.))
            .rounded(px(s::FRAME_RADIUS))
            .border_1()
            .border_color(s::destructive_text().opacity(0.3))
            .bg(palette::tone(
                hsla(349.3 / 360., 0.311, 0.14, 1.),
                hsla(0., 1., 0.975, 1.),
            ))
            .px(px(14.))
            .py(px(12.))
            .child(
                div()
                    .size(px(8.))
                    .flex_none()
                    .rounded_full()
                    .bg(s::destructive_text()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(200.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette::rgb(TEXT))
                            .child("Cloud computers are paused"),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .line_height(px(16.))
                            .text_color(s::destructive_text())
                            .child(SensitiveText::new(text)),
                    ),
            )
            .child(controls),
    )
}
/// A dithered meter `height` tall filled to `fraction`; amber from 90%.
pub(super) fn meter(id: &'static str, fraction: f32, height: f32, label: String) -> Stateful<Div> {
    let fill = if fraction >= 0.9 {
        warning_tone()
    } else {
        lime()
    };
    div()
        .id(id)
        .role(Role::ProgressIndicator)
        .aria_label(SharedString::from(label))
        .relative()
        .w_full()
        .h(px(height))
        .child(crate::dither::meter(
            fraction.clamp(0., 1.),
            fill,
            palette::rgb(MUTED).opacity(0.35).into(),
        ))
}
/// Shown beside machine minutes that include today's estimate.
pub(super) const ESTIMATE_TIP: &str =
    "Includes today's time, estimated until billing settles it (daily)";
/// "~21,120" while `p` includes time billing has not settled, else "21,120".
pub(super) fn estimated(p: &PlanUsage, minutes: i64) -> String {
    format!(
        "{}{}",
        if p.estimated() { "~" } else { "" },
        grouped(minutes)
    )
}
/// The big number, the dithered meter and the used/left line, with an
/// optional control at the line's end.
pub(super) fn minutes_block(p: &PlanUsage, trailing: Option<AnyElement>) -> Div {
    // Today's time is estimated until billing settles it.
    let shown = p.with_estimate();
    let p = &shown;
    let included = p.included_machine_minutes.max(1);
    let fraction = p.used_machine_minutes as f32 / included as f32;
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .flex()
                .items_end()
                .justify_between()
                .gap(px(12.))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(8.))
                        .child(
                            div()
                                .id("cloud-minutes-left")
                                .text_size(px(28.))
                                .line_height(px(32.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette::rgb(TEXT))
                                .child(estimated(p, p.remaining_machine_minutes))
                                .when(p.estimated(), |v| v.tip(ESTIMATE_TIP)),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .text_color(palette::rgb(MUTED))
                                .child("machine minutes left"),
                        ),
                )
                .child(
                    div()
                        .id("cloud-minutes-hint")
                        .text_size(px(11.))
                        .line_height(px(16.))
                        .text_color(palette::rgb(MUTED))
                        .child(meter_hint(p))
                        .tip(
                            "One vCPU-hour is 60 machine minutes. Each awake hour uses 4 vCPU-hours on Standard or 8 on Large. Asleep computers use none.",
                        ),
                ),
        )
        .child(meter("cloud-minutes-meter", fraction, 12., meter_line(p)))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .min_h(px(16.))
                .child(
                    div()
                        .min_w_0()
                        .text_size(px(11.))
                        .line_height(px(16.))
                        .text_color(palette::rgb(MUTED))
                        .child(if p.trial { trial_line(p) } else { meter_line(p) }),
                )
                .children(trailing),
        )
}
/// What a plan card's control does for this account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanControl {
    Current(&'static str),
    Checkout {
        label: String,
        offer: &'static str,
        primary: bool,
    },
}
pub fn plan_control(offer: &PlanOffer, current: Option<PlanId>, subscribed: bool) -> PlanControl {
    let Some(id) = plans::CLOUD_OFFERS
        .into_iter()
        .find(|id| *id == offer.offer_id && PlanId::for_offer(id, false) == Some(offer.plan_id))
    else {
        return PlanControl::Current("Unavailable");
    };
    let (label, primary) = match current.filter(|_| subscribed) {
        Some(PlanId::Agreement) => return PlanControl::Current("Workspace agreement"),
        Some(plan) if plan == offer.plan_id => return PlanControl::Current("Current plan"),
        Some(PlanId::CloudTrial) if offer.plan_id == PlanId::Cloud => (PAY_NOW.into(), false),
        Some(plan) if plan.plan().price_micros < offer.price_micros => {
            (format!("Upgrade to {}", offer.name), true)
        }
        Some(_) => (format!("Switch to {}", offer.name), false),
        None if subscribed => ("Switch plan".into(), false),
        None => (format!("Get {}", offer.name), true),
    };
    PlanControl::Checkout {
        label,
        offer: id,
        primary,
    }
}
/// What each plan includes, one line each.
pub fn plan_features(offer: &PlanOffer) -> Vec<String> {
    let mut lines = vec![machine_minutes(offer.included_machine_minutes)];
    lines.push(if offer.max_vcpus > plans::DEFAULT_VCPUS {
        format!(
            "Computers up to {}",
            machine_size(offer.max_vcpus, offer.max_memory_mib)
        )
    } else {
        "Standard 4 vCPU / 16 GB computers".into()
    });
    if offer.pay_as_you_go {
        lines.push("Pay as you go after, up to your cap".into());
    }
    lines.push("Asleep computers use nothing".into());
    lines.push("One-on-one setup call with our team".into());
    lines
}
/// The icon beside a feature line.
fn feature_glyph(line: &str) -> &'static str {
    if line.ends_with("machine minutes") {
        "clock-circle"
    } else if line.starts_with("Asleep") || line.ends_with("asleep") {
        "moon"
    } else if line.contains("setup call") {
        "calendar"
    } else if line.contains("vCPU") || line.contains("computers") {
        "monitor"
    } else if line.starts_with("Pay as you go") {
        "analytics"
    } else {
        "check"
    }
}
/// The price block of a plan card.
pub struct Price {
    pub was: Option<String>,
    pub amount: String,
    pub unit: &'static str,
    pub note: String,
}
/// One plan as the shared settings double card: the plan's name (and its
/// marker) in the frame header; price, minutes, the action and the feature
/// list as rows of the inner card. Neutral colours throughout.
#[allow(clippy::too_many_arguments)]
fn plan_card(
    tag: Option<&'static str>,
    name: String,
    price: Price,
    usage: String,
    control: AnyElement,
    today: Option<String>,
    intro: Option<&'static str>,
    features: Vec<String>,
    accent: bool,
) -> Div {
    // The marker sits in the title row rather than the 28px action slot, so
    // every plan's header keeps the plain title height.
    let header = s::header_bar(
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(s::title_text(name))
            .when_some(tag, |v, tag| {
                v.child(
                    crate::cloud_settings::kit::pill(
                        tag,
                        if accent {
                            crate::cloud_settings::kit::Tone::Ready
                        } else {
                            crate::cloud_settings::kit::Tone::Neutral
                        },
                    )
                    .my(px(-1.)),
                )
            }),
        None,
    );
    let inner = div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .px(px(s::ROW_PAD_X))
        .pt(px(14.))
        .pb(px(10.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px(26.))
                                .line_height(px(30.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette::rgb(TEXT))
                                .child(SensitiveText::value(price.amount)),
                        )
                        .child(s::description_text(price.unit))
                        .when_some(price.was, |v, was| {
                            v.child(
                                div()
                                    .text_size(px(11.))
                                    .line_through()
                                    .text_color(palette::rgb(MUTED))
                                    .child(SensitiveText::value(was)),
                            )
                        }),
                )
                .child(s::description_text(price.note)),
        )
        .child(
            div()
                .text_size(px(12.))
                .line_height(px(16.))
                .text_color(palette::rgb(TEXT))
                .child(SensitiveText::new(usage)),
        )
        .child(
            div().flex().flex_col().gap(px(8.)).child(control).child(
                div()
                    .h(px(16.))
                    .flex()
                    .justify_center()
                    .when_some(today, |v, t| v.child(s::description_text(t))),
            ),
        );
    let mut list = div()
        .flex()
        .flex_col()
        .gap(px(9.))
        .px(px(s::ROW_PAD_X))
        .py(px(s::ROW_PAD_Y))
        .border_t_1()
        .border_color(palette::rgb(BORDER));
    if let Some(intro) = intro {
        list = list.child(s::description_text(intro));
    }
    for line in features {
        list = list.child(
            div()
                .flex()
                .items_start()
                .gap(px(8.))
                .child(
                    crate::assets::icon(feature_glyph(&line))
                        .mt(px(2.))
                        .size(px(12.))
                        .text_color(palette::rgb(MUTED)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(palette::rgb(TEXT))
                        .child(SensitiveText::new(line)),
                ),
        );
    }
    // `s::section`, with the inner card stretched so side-by-side plans
    // share one height.
    s::frame()
        .flex_1()
        .min_w(px(200.))
        .child(header)
        .child(s::card().flex_grow(1.).child(inner).child(list))
}
/// One line under the page header for an account without a plan.
pub(super) fn plans_intro() -> Div {
    s::description_text(
        "Each awake hour uses 4 vCPU-hours on Standard or 8 on Large. Asleep computers use none.",
    )
}
/// Monthly plans and Enterprise in wrapping rows. While the $1 trial is
/// offered it lives in the Cloud card. Billing and onboarding's Plan step
/// both show it.
pub fn plans_group<T: 'static>(
    data: &Data<'_>,
    cx: &mut Context<T>,
    act: impl Fn(&mut T, Action, &mut Window, &mut Context<T>) + Copy + 'static,
) -> Div {
    let catalog = catalog(data.catalog);
    let current = plan_id(data.summary);
    let subscribed = data.subscribed == Some(true);
    let trial = catalog.trial_available && data.subscribed == Some(false);
    let busy = data.pending.subscription;
    let mut cards = div().flex().flex_wrap().gap(px(10.));
    for offer in catalog.plans.iter().filter(|o| {
        plans::CLOUD_OFFERS.contains(&o.offer_id.as_str())
            && PlanId::for_offer(&o.offer_id, false) == Some(o.plan_id)
    }) {
        let control = plan_control(offer, current, subscribed);
        let is_current = matches!(control, PlanControl::Current(_));
        let cloud_trial = trial && offer.plan_id == PlanId::Cloud;
        let element = match control {
            PlanControl::Current(label) => div()
                .h(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.))
                .border_1()
                .border_color(s::card_border())
                .text_size(px(11.))
                .text_color(palette::rgb(MUTED))
                .child(label)
                .into_any_element(),
            PlanControl::Checkout {
                label,
                offer: offer_id,
                ..
            } => {
                let (label, offer_id) = if cloud_trial {
                    ("Start for $1".into(), plans::CLOUD_TRIAL_OFFER)
                } else {
                    (label, offer_id)
                };
                let disabled = busy || !offer.available || data.subscribed.is_none();
                crate::cloud_settings::kit::primary_button(
                    SharedString::from(format!("cloud-plan-{offer_id}")),
                    label,
                    !disabled,
                )
                .w_full()
                .on_click(cx.listener(move |this, _, window, cx| {
                    if !disabled {
                        act(this, Action::Checkout(offer_id), window, cx)
                    }
                }))
                .into_any_element()
            }
        };
        let monthly_price = dollars(offer.price_micros);
        let price = if cloud_trial {
            Price {
                was: Some(monthly_price.clone()),
                amount: "$1".into(),
                unit: "first 7 days",
                note: format!("then {monthly_price}/mo"),
            }
        } else {
            Price {
                was: None,
                amount: monthly_price.clone(),
                unit: "/mo",
                note: "billed monthly".into(),
            }
        };
        let recommended = !subscribed && offer.plan_id == PlanId::Cloud;
        cards = cards.child(plan_card(
            if is_current {
                Some("Current plan")
            } else if cloud_trial {
                Some("$1 first week")
            } else if recommended {
                Some("Recommended")
            } else {
                None
            },
            offer.name.clone(),
            price,
            format!("{} / mo", vcpu_hours(offer.included_machine_minutes)),
            element,
            cloud_trial.then(|| {
                format!(
                    "$1 for {} this week, then {monthly_price}/mo",
                    vcpu_hours(catalog.trial_machine_minutes)
                )
            }),
            None,
            plan_features(offer),
            is_current || recommended,
        ));
    }
    let url = catalog.enterprise_contact_url.clone();
    let valid = url.starts_with("https://") || url.starts_with("mailto:");
    cards = cards.child(plan_card(
        None,
        "Enterprise".into(),
        Price {
            was: None,
            amount: "Custom".into(),
            unit: "",
            note: "for your team".into(),
        },
        "Machine minutes for your team".into(),
        crate::cloud_settings::kit::primary_button("cloud-plan-enterprise", "Contact us", valid)
            .w_full()
            .on_click(cx.listener(move |_, _, _, cx| {
                if valid {
                    cx.open_url(&url)
                }
            }))
            .into_any_element(),
        None,
        Some("Everything in Cloud Max, plus"),
        vec![ENTERPRISE_COPY.into(), "Larger computers on request".into()],
        false,
    ));
    cards
}
#[cfg(test)]
mod split_tests {
    use super::{HoldButton, allowance_line, dollars, hold, plan_title, split_line, usd};
    use zuse_protocol::cloud_billing::plans::PlanId;
    use zuse_protocol::cloud_billing::{HoldReason, PlanUsage};
    #[test]
    fn the_first_week_reads_as_paid_and_the_early_payment_names_its_price() {
        let mut p = usage();
        p.trial = true;
        p.price_micros = 1_000_000;
        assert!(plan_title(&p).starts_with("Paid. Your $1 week is on until "));
        assert!(allowance_line(&p).starts_with("Nothing else to press."));
        p.usage_hold = true;
        p.hold_reason = Some(HoldReason::TrialAllowanceUsed);
        assert!(!plan_title(&p).contains("is on"));
        assert_eq!(hold(&p).unwrap().1, [HoldButton::StartCloud]);
        let price = dollars(PlanId::Cloud.plan().price_micros);
        assert_eq!(HoldButton::StartCloud.label(), format!("Pay {price} now"));
    }
    #[test]
    fn the_shared_balance_splits_once_models_are_used() {
        let mut p = usage();
        assert_eq!(split_line(&p), None);
        p.model_usage_micros = 1_250_000;
        assert_eq!(
            split_line(&p).unwrap(),
            format!(
                "Machine time {} · Models {}",
                usd(3_100_000),
                usd(1_250_000)
            )
        );
    }
    fn usage() -> PlanUsage {
        let fields: [(&str, serde_json::Value); 17] = [
            ("planId", "cloud".into()),
            ("planName", "Cloud".into()),
            ("priceMicros", 20_000_000.into()),
            ("trial", false.into()),
            ("renewsAt", 0.into()),
            ("includedMachineMinutes", 33_600.into()),
            ("usedMachineMinutes", 5_000.into()),
            ("remainingMachineMinutes", 28_600.into()),
            ("extraMachineMinutes", 0.into()),
            ("extraChargeMicros", 0.into()),
            ("overageCapMicros", 25_000_000.into()),
            ("payAsYouGo", true.into()),
            ("usageHold", false.into()),
            ("defaultMachineRate", 4.into()),
            ("maxVcpus", 4.into()),
            ("maxMemoryMib", 16_384.into()),
            ("machineUsageMicros", 3_100_000.into()),
        ];
        let value = serde_json::Value::Object(
            fields
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value))
                .collect(),
        );
        serde_json::from_value(value).unwrap()
    }
}

/// Onboarding's plan picker: the same plans and details as Billing, at a
/// smaller size, all in one row.
pub fn plans_row<T: 'static>(
    data: &Data<'_>,
    cx: &mut Context<T>,
    act: impl Fn(&mut T, Action, &mut Window, &mut Context<T>) + Copy + 'static,
) -> Div {
    let catalog = catalog(data.catalog);
    let current = plan_id(data.summary);
    let subscribed = data.subscribed == Some(true);
    let trial = catalog.trial_available && data.subscribed == Some(false);
    let busy = data.pending.subscription;
    let mut cards = div().flex().w_full().gap(px(8.));
    for offer in catalog.plans.iter().filter(|o| {
        plans::CLOUD_OFFERS.contains(&o.offer_id.as_str())
            && PlanId::for_offer(&o.offer_id, false) == Some(o.plan_id)
    }) {
        let cloud_trial = trial && offer.plan_id == PlanId::Cloud;
        let monthly_price = dollars(offer.price_micros);
        let recommended = !subscribed && offer.plan_id == PlanId::Cloud;
        let (control, is_current) = match plan_control(offer, current, subscribed) {
            PlanControl::Current(label) => (
                compact_button(
                    SharedString::from(format!("cloud-plan-current-{}", offer.offer_id)),
                    label,
                    false,
                    false,
                ),
                true,
            ),
            PlanControl::Checkout {
                offer: offer_id, ..
            } => {
                let (label, offer_id) = if cloud_trial {
                    ("Start for $1", plans::CLOUD_TRIAL_OFFER)
                } else {
                    ("Choose", offer_id)
                };
                let disabled = busy || !offer.available || data.subscribed.is_none();
                (
                    compact_button(
                        SharedString::from(format!("cloud-plan-{offer_id}")),
                        label,
                        !disabled,
                        recommended,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if !disabled {
                            act(this, Action::Checkout(offer_id), window, cx)
                        }
                    })),
                    false,
                )
            }
        };
        let (amount, unit, note) = if cloud_trial {
            (
                "$1".to_string(),
                "first week",
                format!("then {monthly_price}/mo"),
            )
        } else {
            (monthly_price, "/mo", "billed monthly".to_string())
        };
        cards = cards.child(compact_card(
            if is_current {
                Some("Current")
            } else if cloud_trial {
                Some("$1 first week")
            } else {
                None
            },
            offer.name.clone(),
            amount,
            unit,
            note,
            format!("{} / mo", vcpu_hours(offer.included_machine_minutes)),
            // The minutes are the line above, in hours; the rest, short.
            plan_features(offer)
                .into_iter()
                .skip(1)
                .map(|line| {
                    if line.starts_with("Pay as you go") {
                        "Pay as you go, capped".into()
                    } else if line.starts_with("Asleep") {
                        "Free while asleep".into()
                    } else if line.contains("setup call") {
                        "1-on-1 setup call".into()
                    } else {
                        line.replace("Computers up to", "Up to")
                    }
                })
                .collect(),
            control,
        ));
    }
    let url = catalog.enterprise_contact_url.clone();
    let valid = url.starts_with("https://") || url.starts_with("mailto:");
    cards.child(compact_card(
        None,
        "Enterprise".into(),
        "Custom".into(),
        "",
        "for your team".into(),
        "Machine minutes to fit".into(),
        vec![
            "Larger computers".into(),
            "Invoicing".into(),
            "Support".into(),
        ],
        compact_button("cloud-plan-enterprise", "Contact us", valid, false).on_click(cx.listener(
            move |_, _, _, cx| {
                if valid {
                    cx.open_url(&url)
                }
            },
        )),
    ))
}
/// The full-width button in a compact plan.
fn compact_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
    primary: bool,
) -> Stateful<Div> {
    let button = crate::styling::solid_action(id, label, enabled, primary).tab_index(if enabled {
        0
    } else {
        -1
    });
    // The others are a quiet fill that reads in both themes.
    if primary {
        button
    } else {
        button
            .bg(Hsla::from(palette::rgb(TEXT)).opacity(0.08))
            .text_color(palette::rgb(TEXT))
    }
    .w_full()
    .h(px(26.))
}
/// One plan in [`plans_row`]: Billing's double card (name in the frame,
/// details in the inner card) at a smaller size.
#[allow(clippy::too_many_arguments)]
fn compact_card(
    tag: Option<&'static str>,
    name: String,
    amount: String,
    unit: &'static str,
    note: String,
    usage: String,
    features: Vec<String>,
    control: Stateful<Div>,
) -> Div {
    let line = |text: String, color: u32| {
        div()
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(palette::rgb(color))
            .child(SensitiveText::new(text))
    };
    let header = s::header_bar(
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.))
            .child(s::title_text(name).truncate())
            .when_some(tag, |v, tag| {
                v.child(
                    crate::cloud_settings::kit::pill(tag, crate::cloud_settings::kit::Tone::Ready)
                        .flex_none()
                        .my(px(-1.)),
                )
            }),
        None,
    );
    let top = div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .p(px(12.))
        .child(
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_size(px(22.))
                                .line_height(px(28.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette::rgb(TEXT))
                                .child(SensitiveText::value(amount)),
                        )
                        .child(line(unit.into(), MUTED)),
                )
                .child(line(note, MUTED)),
        )
        .child(line(usage, TEXT))
        .child(control);
    let mut list = div()
        .flex()
        .flex_col()
        .gap(px(7.))
        .p(px(12.))
        .border_t_1()
        .border_color(palette::rgb(BORDER));
    for feature in features {
        list = list.child(
            div()
                .flex()
                .items_start()
                .gap(px(7.))
                .child(
                    crate::assets::icon(feature_glyph(&feature))
                        .mt(px(2.))
                        .flex_none()
                        .size(px(12.))
                        .text_color(palette::rgb(MUTED)),
                )
                .child(line(feature, TEXT).flex_1().min_w_0()),
        );
    }
    s::frame()
        .flex_1()
        .min_w_0()
        .child(header)
        .child(s::card().flex_grow(1.).child(top).child(list))
}
