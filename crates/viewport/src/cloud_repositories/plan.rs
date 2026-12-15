//! The account's Cloud plan as Overview and the Machine page show it: the
//! plan name, whether it is the first-week trial, and machine minutes. Read
//! from the billing summary's plan (the same numbers Billing shows); never
//! names a provider.
use serde_json::Value;
use zuse_protocol::cloud_billing::{
    PlanUsage,
    plans::{self, PlanId},
};

/// The machine every plan starts chats on.
pub(crate) const DEFAULT_MACHINE: &str = "4 vCPU · 16 GB";
/// The largest machine on all Cloud plans.
pub(crate) const LARGE_MACHINE: &str = "8 vCPU · 32 GB";
/// How long a quiet cloud computer stays awake before it sleeps.
pub(crate) const SLEEP_AFTER_MINUTES: i64 = 10;

pub(crate) type Tier = PlanId;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PlanGlance {
    pub tier: Tier,
    pub trial: bool,
    pub included_minutes: i64,
    pub used_minutes: i64,
}

/// Minutes a plan includes each cycle (the trial: its first week).
pub(crate) fn plan_minutes(tier: Tier, trial: bool) -> i64 {
    (if trial { PlanId::CloudTrial } else { tier })
        .plan()
        .included_machine_minutes()
}

/// The plan an entitlement offer grants.
fn tier_for_offer(offer: &str) -> Option<(Tier, bool)> {
    match offer {
        plans::CLOUD_TRIAL_OFFER => Some((Tier::Cloud, true)),
        _ => PlanId::for_offer(offer, false).map(|id| (id, false)),
    }
}

/// The active plan in a `CloudBillingEntitlements` answer. The highest tier wins
/// over lower tiers when both are briefly active during a plan change.
pub(crate) fn tier_from_entitlements(data: &Value, now: i64) -> Option<(Tier, bool)> {
    data["entitlements"]
        .as_array()?
        .iter()
        .filter(|ent| {
            matches!(
                ent["status"].as_str(),
                Some("pending" | "active" | "grace" | "trialing")
            ) && ent["paidThrough"].as_i64().is_none_or(|end| end > now)
        })
        .filter_map(|ent| {
            let (tier, trial) = tier_for_offer(ent["offerId"].as_str()?)?;
            Some((tier, trial || ent["status"] == "trialing"))
        })
        .max_by_key(|(tier, trial)| (tier.plan().price_micros, !trial))
}

/// The plan a `CloudBillingSummary` reports, when its period is on
/// machine-minute terms.
pub(crate) fn summary_plan(summary: &Value) -> Option<PlanUsage> {
    serde_json::from_value(summary.get("plan")?.clone()).ok()
}
/// Included and used minutes from a `CloudBillingSummary`. Prefers the
/// summary's plan; otherwise scales the plan's minutes by how much of the
/// included allowance is used (periods billed before machine minutes).
pub(crate) fn minutes_from_summary(summary: &Value, included: i64) -> (i64, i64) {
    if let Some(plan) = summary_plan(summary) {
        // Include today's time, estimated until billing settles it.
        let plan = plan.with_estimate();
        let total = plan.included_machine_minutes.max(0);
        return (total, plan.used_machine_minutes.clamp(0, total));
    }
    let allowance = summary["includedProviderCostMicros"].as_i64().unwrap_or(0);
    let spent = summary["includedUsedMicros"].as_i64().unwrap_or(0);
    if allowance <= 0 {
        return (included, 0);
    }
    let used = (included as i128 * spent.clamp(0, allowance) as i128 / allowance as i128) as i64;
    (included, used)
}

impl PlanGlance {
    pub(crate) fn new(tier: Tier, trial: bool, summary: Option<&Value>) -> Self {
        // The summary's plan is authoritative: it knows a trial and Cloud Max
        // even when entitlements only name the subscription's offer.
        let (tier, trial) = match summary.and_then(summary_plan) {
            Some(plan) => (
                match plan.plan_id {
                    PlanId::CloudTrial => Tier::Cloud,
                    id => id,
                },
                plan.trial,
            ),
            None => (tier, trial),
        };
        let included = plan_minutes(tier, trial);
        let (included_minutes, used_minutes) = summary
            .map(|s| minutes_from_summary(s, included))
            .unwrap_or((included, 0));
        Self {
            tier,
            trial,
            included_minutes,
            used_minutes,
        }
    }
    pub(crate) fn remaining_minutes(&self) -> i64 {
        (self.included_minutes - self.used_minutes).max(0)
    }
    /// Share of the included minutes still left, for the meter.
    pub(crate) fn fraction_left(&self) -> f32 {
        if self.included_minutes <= 0 {
            return 0.;
        }
        self.remaining_minutes() as f32 / self.included_minutes as f32
    }
    /// The plan name, with a trial suffix when applicable.
    pub(crate) fn label(&self) -> String {
        if self.trial {
            format!("{} · first-week trial", self.tier.plan().name)
        } else {
            self.tier.plan().name.to_owned()
        }
    }
    /// "9,600 of 9,600 minutes left".
    pub(crate) fn minutes_line(&self) -> String {
        format!(
            "{} of {} minutes left",
            crate::cloud_settings::kit::thousands(self.remaining_minutes()),
            crate::cloud_settings::kit::thousands(self.included_minutes)
        )
    }
    pub(crate) fn hours_line(&self) -> String {
        format!(
            "{} left {}. Asleep computers use none.",
            crate::cloud_billing_view::plans::vcpu_hours(self.remaining_minutes()),
            if self.trial {
                "this week"
            } else {
                "this cycle"
            }
        )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn max_tiers_resolve_overlapping_entitlements() {
        use super::*;
        let data = serde_json::json!({"entitlements": [
            {"offerId": plans::CLOUD_MAX_4X_OFFER, "status": "active", "paidThrough": 100},
            {"offerId": plans::CLOUD_MAX_2X_OFFER, "status": "active"},
            {"offerId": plans::CLOUD_MAX_OFFER, "status": "active"}
        ]});
        for (time, expected, minutes) in
            [(99, "Cloud Max 4x", 96_000), (100, "Cloud Max 2x", 48_000)]
        {
            let (tier, trial) = tier_from_entitlements(&data, time).unwrap();
            let glance = PlanGlance::new(tier, trial, None);
            assert_eq!(glance.label(), expected);
            assert_eq!(glance.included_minutes, minutes);
        }
    }
}
