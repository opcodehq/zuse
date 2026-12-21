//! Existing cloud billing wire contracts. Amounts are USD millionths, never floats.
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum BillingStatus {
    Active,
    Grace,
    BillingHold,
    Ended,
    Manual,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BillingSummary {
    pub currency: String,
    pub status: BillingStatus,
    pub period_start: i64,
    pub period_end: i64,
    pub base_price_micros: i64,
    pub included_provider_cost_micros: i64,
    pub provider_cost_micros: i64,
    pub storage_cost_micros: i64,
    pub included_used_micros: i64,
    pub included_remaining_micros: i64,
    pub overage_provider_cost_micros: i64,
    pub overage_charge_micros: i64,
    pub overage_cap_micros: i64,
    pub markup_basis_points: i64,
    pub current_invoice_estimate_micros: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_provider_reconciled_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_billing_reconciled_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_polar_reconciled_at: Option<i64>,
    pub usage_provisional: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agreement: Option<crate::workspace_agreement::WorkspaceAgreement>,
    /// Plan allowance and usage in machine minutes. Absent for periods
    /// billed before machine-minute plans, and to an app that can't read a
    /// newer server's plan (the rest of billing still shows).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::skew::known_or_none"
    )]
    pub plan: Option<PlanUsage>,
}
/// What a billing period includes and how much of it is used, in machine
/// minutes (one minute of a 1 vCPU / 4 GB machine). Money stays in micros.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PlanUsage {
    pub plan_id: plans::PlanId,
    pub plan_name: String,
    pub price_micros: i64,
    pub trial: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trial_ends_at: Option<i64>,
    /// The plan renews (or the trial converts) at the end of the period.
    pub renews_at: i64,
    pub included_machine_minutes: i64,
    pub used_machine_minutes: i64,
    pub remaining_machine_minutes: i64,
    /// Machine minutes beyond the allowance, billed as pay as you go.
    pub extra_machine_minutes: i64,
    pub extra_charge_micros: i64,
    pub overage_cap_micros: i64,
    pub pay_as_you_go: bool,
    /// Cloud computers are paused until the hold clears.
    pub usage_hold: bool,
    /// A reason a newer server added reads as none: the hold still shows.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::skew::known_or_none"
    )]
    pub hold_reason: Option<HoldReason>,
    /// Machine minutes the default machine uses per awake minute (4).
    pub default_machine_rate: u32,
    pub max_vcpus: u32,
    pub max_memory_mib: u32,
    /// Machine minutes since `settled_through`, estimated from computers'
    /// awake time. Billing settles whole days, so today's time shows here
    /// until it does; never part of `used_machine_minutes`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub estimated_machine_minutes: i64,
    /// End of the newest settled time; the estimate starts here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_through: Option<i64>,
    /// Settled credit used by machine and phone time this period, in micros.
    /// With `model_usage_micros` it makes up the one shared allowance.
    #[serde(default)]
    pub machine_usage_micros: i64,
    /// Settled credit used by credit models this period, in micros.
    #[serde(default)]
    pub model_usage_micros: i64,
}
fn is_zero(value: &i64) -> bool {
    *value == 0
}
impl PlanUsage {
    /// Whether the shown usage includes time billing has not settled yet.
    pub fn estimated(&self) -> bool {
        self.estimated_machine_minutes > 0
    }
    /// This usage as shown: settled and estimated minutes together. The
    /// extra charge stays the settled one.
    pub fn with_estimate(&self) -> Self {
        let mut shown = self.clone();
        let estimate = self.estimated_machine_minutes.max(0);
        shown.used_machine_minutes = self.used_machine_minutes.saturating_add(estimate);
        shown.remaining_machine_minutes =
            (self.included_machine_minutes - shown.used_machine_minutes).max(0);
        shown.extra_machine_minutes = self
            .extra_machine_minutes
            .max(shown.used_machine_minutes - self.included_machine_minutes)
            .max(0);
        shown
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum HoldReason {
    /// The trial allowance is used up; starting the plan restores access.
    TrialAllowanceUsed,
    /// This card or account already had a trial.
    TrialUnavailable,
    /// Pay-as-you-go usage reached the monthly cap.
    CapReached,
    /// A workspace agreement's included machine minutes are used up.
    AllowanceUsed,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BillingUsageItem {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creator_user_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creator_membership_id: Option<String>,
    pub entry_id: String,
    pub resource_kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage_kind: Option<String>,
    pub resource_id: String,
    pub provider: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_execution_id: Option<String>,
    pub started_at: i64,
    pub ended_at: i64,
    pub vcpu_count: i64,
    pub memory_mib: i64,
    pub provider_cost_micros: i64,
    pub status: String,
    /// Time the computer was awake in this entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub awake_ms: Option<i64>,
    /// Machine minutes the computer used per awake minute (4 for 4 vCPU / 16 GB).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_rate: Option<u32>,
    /// Machine minutes this entry used from the allowance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_minutes: Option<i64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BillingUsagePage {
    pub items: Vec<BillingUsageItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BillingCapRequest {
    pub overage_cap_micros: i64,
    pub idempotency_key: String,
}

/// Largest per-member monthly limit, in machine minutes (about 100 days of
/// the largest machine). Larger values are rejected rather than clamped.
pub const MEMBER_LIMIT_MAX_MINUTES: i64 = 10_000_000;
/// Most per-member overrides a workspace can hold.
pub const MEMBER_LIMIT_MAX_OVERRIDES: usize = 1_000;

/// A per-member monthly machine-minute limit. `machine_minutes: None` on an
/// override means that member has no limit even when a default is set.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MemberLimit {
    pub membership_id: String,
    pub machine_minutes: Option<i64>,
}
/// One member's machine minutes this billing period against their limit.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MemberMinutes {
    pub membership_id: String,
    pub used_machine_minutes: i64,
    /// The limit that applies: the member's override, else the workspace default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_machine_minutes: Option<i64>,
    /// The member reached their limit; only their cloud computers are paused.
    pub limited: bool,
}
/// Per-member monthly limits of a workspace: off unless a default or an
/// override is set. Usage is for the current billing period.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MemberLimits {
    pub revision: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_machine_minutes: Option<i64>,
    #[serde(default)]
    pub overrides: Vec<MemberLimit>,
    #[serde(default)]
    pub usage: Vec<MemberMinutes>,
}
impl MemberLimits {
    /// The limit that applies to a member, if any.
    pub fn limit_for(&self, membership_id: &str) -> Option<i64> {
        match self
            .overrides
            .iter()
            .find(|o| o.membership_id == membership_id)
        {
            Some(o) => o.machine_minutes,
            None => self.default_machine_minutes,
        }
    }
}
/// Replace a workspace's per-member limits. Owners, admins and billing members only.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemberLimitsUpdate {
    pub expected_revision: i64,
    #[serde(default)]
    pub default_machine_minutes: Option<i64>,
    #[serde(default)]
    pub overrides: Vec<MemberLimit>,
}
impl MemberLimitsUpdate {
    pub fn valid(&self) -> bool {
        let minutes =
            |m: Option<i64>| m.is_none_or(|m| (0..=MEMBER_LIMIT_MAX_MINUTES).contains(&m));
        let mut ids = std::collections::HashSet::new();
        self.expected_revision >= 0
            && minutes(self.default_machine_minutes)
            && self.overrides.len() <= MEMBER_LIMIT_MAX_OVERRIDES
            && self.overrides.iter().all(|o| {
                !o.membership_id.is_empty()
                    && o.membership_id.len() <= 256
                    && minutes(o.machine_minutes)
                    && ids.insert(o.membership_id.as_str())
            })
    }
}
#[cfg(test)]
mod member_limit_tests {
    use super::*;
    #[test]
    fn overrides_win_over_the_default_and_limits_are_bounded() {
        let limits = MemberLimits {
            revision: 1,
            default_machine_minutes: Some(6_000),
            overrides: vec![
                MemberLimit {
                    membership_id: "om_a".into(),
                    machine_minutes: Some(100),
                },
                MemberLimit {
                    membership_id: "om_b".into(),
                    machine_minutes: None,
                },
            ],
            usage: vec![],
        };
        assert_eq!(limits.limit_for("om_a"), Some(100));
        assert_eq!(limits.limit_for("om_b"), None);
        assert_eq!(limits.limit_for("om_c"), Some(6_000));
        assert_eq!(MemberLimits::default().limit_for("om_c"), None);
        let mut update = MemberLimitsUpdate {
            expected_revision: 1,
            default_machine_minutes: Some(MEMBER_LIMIT_MAX_MINUTES),
            overrides: limits.overrides.clone(),
        };
        assert!(update.valid());
        update.default_machine_minutes = Some(-1);
        assert!(!update.valid());
        update.default_machine_minutes = None;
        update.overrides.push(update.overrides[0].clone());
        assert!(!update.valid(), "duplicate members are rejected");
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BillingUsageRequest {
    pub cursor: Option<String>,
    pub limit: Option<u16>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BillingCheckoutRequest {
    pub offer_id: String,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

pub const PREPAID_CREDIT_AMOUNTS: [i64; 4] = [1000, 2500, 5000, 10000];
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepaidBalance {
    pub available: bool,
    pub credit_cents: i64,
    pub debit_cents: i64,
    pub currency: String,
    /// Legacy invoice credit remains spendable only by invoices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invoice_credit_cents: Option<i64>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepaidCheckoutRequest {
    pub amount_cents: i64,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

/// Cloud plans are sold in machine minutes: one minute of a 1 vCPU / 4 GB
/// machine. A machine uses one more machine minute per awake minute for each
/// additional 4 GB of memory, so the default 4 vCPU / 16 GB machine uses 4
/// and an 8 vCPU / 32 GB machine 8. Asleep machines use none. One credit
/// balance in dollars backs new public plans at `$20 / 9,600` machine minutes.
pub mod plans {
    use serde::{Deserialize, Serialize};

    pub const DEFAULT_VCPUS: u32 = 4;
    pub const DEFAULT_MEMORY_MIB: u32 = 16 * 1024;
    pub const LARGE_VCPUS: u32 = 8;
    pub const LARGE_MEMORY_MIB: u32 = 32 * 1024;
    /// Memory that one machine minute per minute pays for.
    pub const UNIT_MEMORY_MIB: u32 = 4 * 1024;
    /// The rate: `RATE_MICROS` buys `RATE_MACHINE_MINUTES`.
    pub const RATE_MICROS: i64 = 20_000_000;
    pub const RATE_MACHINE_MINUTES: i64 = 9_600;
    /// Machine minutes per awake minute of the default machine.
    pub const DEFAULT_RATE: u32 = 4;
    const MINUTE_MS: i128 = 60_000;

    /// Offer ids sold at checkout.
    pub const CLOUD_OFFER: &str = "cloud-starter-v1";
    pub const CLOUD_MAX_OFFER: &str = "cloud-pro-v1";
    pub const CLOUD_MAX_2X_OFFER: &str = "cloud-max-2x-v1";
    pub const CLOUD_MAX_4X_OFFER: &str = "cloud-max-4x-v1";
    /// Cloud with the first week for $1; the subscription itself is Cloud.
    pub const CLOUD_TRIAL_OFFER: &str = "cloud-starter-trial-v1";
    /// Every public offer whose subscription grants cloud computers.
    pub const CLOUD_OFFERS: [&str; 4] = [
        CLOUD_OFFER,
        CLOUD_MAX_OFFER,
        CLOUD_MAX_2X_OFFER,
        CLOUD_MAX_4X_OFFER,
    ];
    /// Entitlement kind for separate Boundless inference add-on subscriptions.
    pub const BOUNDLESS_ADDON_KIND: &str = "boundless-inference";
    /// Separate $209/mo Boundless add-on offer sold at checkout.
    pub const BOUNDLESS_MAX_OFFER: &str = "boundless-max-v1";
    pub const BOUNDLESS_MAX_PRICE_MICROS: i64 = 209_000_000;
    /// Every public offer whose subscription grants a Boundless add-on plan.
    pub const BOUNDLESS_OFFERS: [&str; 1] = [BOUNDLESS_MAX_OFFER];

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
    #[serde(rename_all = "kebab-case")]
    pub enum PlanId {
        Cloud,
        CloudTrial,
        CloudMax,
        #[serde(rename = "cloud-max-2x")]
        CloudMax2x,
        #[serde(rename = "cloud-max-4x")]
        CloudMax4x,
        /// A negotiated workspace agreement. Its price and included machine
        /// minutes come from the agreement, recorded on each period.
        Agreement,
    }
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Plan {
        pub id: PlanId,
        pub name: &'static str,
        pub price_micros: i64,
        pub included_credit_micros: i64,
        pub max_vcpus: u32,
        pub max_memory_mib: u32,
        /// Usage past the allowance is billed up to the monthly cap.
        pub pay_as_you_go: bool,
    }
    impl PlanId {
        pub const ALL: [Self; 6] = [
            Self::Cloud,
            Self::CloudTrial,
            Self::CloudMax,
            Self::CloudMax2x,
            Self::CloudMax4x,
            Self::Agreement,
        ];
        pub fn as_str(self) -> &'static str {
            match self {
                Self::Cloud => "cloud",
                Self::CloudTrial => "cloud-trial",
                Self::CloudMax => "cloud-max",
                Self::CloudMax2x => "cloud-max-2x",
                Self::CloudMax4x => "cloud-max-4x",
                Self::Agreement => "agreement",
            }
        }
        pub fn parse(value: &str) -> Option<Self> {
            Self::ALL.into_iter().find(|id| id.as_str() == value)
        }
        /// The plan an offer grants. A trialing Cloud subscription is the trial.
        pub fn for_offer(offer: &str, trialing: bool) -> Option<Self> {
            match offer {
                CLOUD_OFFER if trialing => Some(Self::CloudTrial),
                CLOUD_OFFER => Some(Self::Cloud),
                CLOUD_MAX_OFFER => Some(Self::CloudMax),
                CLOUD_MAX_2X_OFFER => Some(Self::CloudMax2x),
                CLOUD_MAX_4X_OFFER => Some(Self::CloudMax4x),
                _ => None,
            }
        }
        pub fn plan(self) -> Plan {
            let (name, price, credit, overage) = match self {
                Self::Cloud => ("Cloud", 20_000_000, 20_000_000, true),
                // $1 for the first week, 8 vCPU-hours, no overage.
                Self::CloudTrial => ("Cloud trial", 1_000_000, 1_000_000, false),
                Self::CloudMax => ("Cloud Max", 50_000_000, 50_000_000, true),
                Self::CloudMax2x => ("Cloud Max 2x", 100_000_000, 100_000_000, true),
                Self::CloudMax4x => ("Cloud Max 4x", 200_000_000, 200_000_000, true),
                // Terms live on the period; the agreement allows large machines
                // and stops at its allowance unless the period has a cap.
                Self::Agreement => ("Workspace agreement", 0, 0, false),
            };
            Plan {
                id: self,
                name,
                price_micros: price,
                included_credit_micros: credit,
                max_vcpus: LARGE_VCPUS,
                max_memory_mib: LARGE_MEMORY_MIB,
                pay_as_you_go: overage,
            }
        }
    }
    impl Plan {
        pub fn included_machine_minutes(&self) -> i64 {
            credit_machine_minutes(self.included_credit_micros)
        }
        pub fn allows(&self, vcpus: u32, memory_mib: u32) -> bool {
            vcpus <= self.max_vcpus && memory_mib <= self.max_memory_mib
        }
    }
    /// Machine minutes per awake minute: one per 4 GB of memory, rounded up,
    /// at least one. 4 vCPU / 16 GB is 4, 8 vCPU / 32 GB is 8.
    pub fn machine_rate(memory_mib: u32) -> u32 {
        memory_mib.div_ceil(UNIT_MEMORY_MIB).max(1)
    }
    /// Machine minutes used by awake time, rounded down to whole minutes for display.
    pub fn machine_minutes(awake_ms: i64, rate: u32) -> i64 {
        let value = i128::from(awake_ms.max(0)) * i128::from(rate) / MINUTE_MS;
        i64::try_from(value).unwrap_or(i64::MAX)
    }
    /// Rates are immutable for the lifetime of a billing period.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub enum MachineRate {
        V1,
        #[default]
        V2,
    }
    impl MachineRate {
        fn minutes_per_twenty(self) -> i128 {
            match self {
                Self::V1 => 33_600,
                Self::V2 => i128::from(RATE_MACHINE_MINUTES),
            }
        }
        /// Credit used by awake time at the period's list rate, rounded to
        /// the nearest micro. This is what the allowance and overage are counted in.
        pub fn machine_time_micros(self, awake_ms: i64, rate: u32) -> i64 {
            let numerator =
                i128::from(awake_ms.max(0)) * i128::from(rate) * i128::from(RATE_MICROS);
            let denominator = MINUTE_MS * self.minutes_per_twenty();
            i64::try_from((numerator + denominator / 2) / denominator).unwrap_or(i64::MAX)
        }
        /// Machine minutes a credit amount buys, rounded to the nearest minute.
        pub fn credit_machine_minutes(self, micros: i64) -> i64 {
            let value = i128::from(micros.max(0)) * self.minutes_per_twenty();
            let rate = i128::from(RATE_MICROS);
            i64::try_from((value + rate / 2) / rate).unwrap_or(i64::MAX)
        }
        /// Price of `count` machine minutes in micros, rounded.
        pub fn machine_minutes_micros(self, count: i64) -> i64 {
            let value = i128::from(count.max(0)) * i128::from(RATE_MICROS);
            let rate = self.minutes_per_twenty();
            i64::try_from((value + rate / 2) / rate).unwrap_or(i64::MAX)
        }
    }
    pub fn machine_time_micros(awake_ms: i64, rate: u32) -> i64 {
        MachineRate::default().machine_time_micros(awake_ms, rate)
    }
    pub fn credit_machine_minutes(micros: i64) -> i64 {
        MachineRate::default().credit_machine_minutes(micros)
    }
    pub fn machine_minutes_micros(count: i64) -> i64 {
        MachineRate::default().machine_minutes_micros(count)
    }
    /// Awake hours of a machine with `rate` that `machine_minutes` cover, in tenths.
    pub fn hours_tenths(machine_minutes: i64, rate: u32) -> i64 {
        machine_minutes.max(0) / i64::from(rate.max(1)) / 6
    }
    /// A size option for new cloud computers.
    #[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
    #[serde(rename_all = "camelCase")]
    pub struct SizeOption {
        pub id: String,
        pub label: String,
        pub vcpus: u32,
        pub memory_mib: u32,
        /// Machine minutes per awake minute.
        pub machine_rate: u32,
        /// The account's plan allows this size.
        pub available: bool,
        /// Plan to upgrade to when not available.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub requires_plan: Option<PlanId>,
    }
    /// Size ids the server allocates, with their resources.
    pub const DEFAULT_SIZE: &str = "default";
    pub const LARGE_SIZE: &str = "large";
    pub fn size_resources(id: &str) -> Option<(u32, u32)> {
        match id {
            DEFAULT_SIZE => Some((DEFAULT_VCPUS, DEFAULT_MEMORY_MIB)),
            LARGE_SIZE => Some((LARGE_VCPUS, LARGE_MEMORY_MIB)),
            _ => None,
        }
    }
    pub fn size_label(id: &str) -> Option<&'static str> {
        match id {
            DEFAULT_SIZE => Some("Standard · 4 vCPU · 16 GB"),
            LARGE_SIZE => Some("Large · 8 vCPU · 32 GB"),
            _ => None,
        }
    }
    /// A plan shown before subscribing or when changing plans.
    #[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
    #[serde(rename_all = "camelCase")]
    pub struct PlanOffer {
        pub offer_id: String,
        pub plan_id: PlanId,
        pub name: String,
        pub price_micros: i64,
        pub included_machine_minutes: i64,
        pub max_vcpus: u32,
        pub max_memory_mib: u32,
        pub pay_as_you_go: bool,
        /// Checkout can sell this offer right now.
        pub available: bool,
    }
    pub fn offer(offer_id: &str, plan: PlanId, available: bool) -> PlanOffer {
        let p = plan.plan();
        PlanOffer {
            offer_id: offer_id.into(),
            plan_id: plan,
            name: p.name.into(),
            price_micros: p.price_micros,
            included_machine_minutes: p.included_machine_minutes(),
            max_vcpus: p.max_vcpus,
            max_memory_mib: p.max_memory_mib,
            pay_as_you_go: p.pay_as_you_go,
            available,
        }
    }
    /// Plans, trial eligibility and the enterprise contact, returned with
    /// entitlements so clients can show plans before subscribing.
    #[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
    #[serde(rename_all = "camelCase")]
    pub struct PlanCatalog {
        /// A plan a newer server sells that this app can't read is left out;
        /// the others still show at the server's prices.
        #[serde(deserialize_with = "crate::skew::known_items")]
        pub plans: Vec<PlanOffer>,
        pub trial_available: bool,
        pub trial_days: u32,
        pub trial_price_micros: i64,
        pub trial_machine_minutes: i64,
        pub enterprise_contact_url: String,
        /// The unlimited open models add-on. Absent from servers that don't
        /// sell it, and to an app that can't read a newer server's add-on:
        /// apps then show no add-on card.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::skew::known_or_none"
        )]
        pub unlimited: Option<AddonOffer>,
    }
    /// A monthly add-on sold next to the cloud plans.
    #[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
    #[serde(rename_all = "camelCase")]
    pub struct AddonOffer {
        pub offer_id: String,
        pub price_micros: i64,
        /// Checkout can sell this add-on right now.
        pub available: bool,
        /// The account's add-on subscription, while it has one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub subscription: Option<AddonSubscription>,
    }
    #[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
    #[serde(rename_all = "camelCase")]
    pub struct AddonSubscription {
        pub status: AddonStatus,
        /// When it renews (active), ends (canceling) or was paid through
        /// (suspended), in ms.
        pub until: i64,
    }
    #[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
    #[serde(rename_all = "kebab-case")]
    pub enum AddonStatus {
        Active,
        /// Cancelled; it keeps working until `until`.
        Canceling,
        /// A payment failed or is pending; covered models run on credits.
        Suspended,
    }
    /// The add-on offer before the account's subscription is known.
    pub fn unlimited_offer(available: bool) -> AddonOffer {
        AddonOffer {
            offer_id: BOUNDLESS_MAX_OFFER.into(),
            price_micros: BOUNDLESS_MAX_PRICE_MICROS,
            available,
            subscription: None,
        }
    }
    pub const TRIAL_DAYS: u32 = 7;
    /// Used when no enterprise contact is configured. Placeholder until the
    /// owner provides a booking link (`ZUSE_ENTERPRISE_CONTACT_URL`).
    pub const ENTERPRISE_CONTACT_FALLBACK: &str = "mailto:swaraj@zuse.sh?subject=Zuse%20Enterprise";
    /// Default booking link for the 1-on-1 setup call included with every paid
    /// Cloud subscription. Can be overridden on the server with `ZUSE_SETUP_CALL_URL`.
    pub const SETUP_CALL_URL: &str = "https://cal.com/swaraj-zuse";
    pub fn catalog(
        trial_available: bool,
        available: &dyn Fn(&str) -> bool,
        contact: &str,
    ) -> PlanCatalog {
        PlanCatalog {
            plans: CLOUD_OFFERS
                .into_iter()
                .map(|id| {
                    let plan = PlanId::for_offer(id, false).expect("public cloud offer");
                    offer(id, plan, available(id))
                })
                .collect(),
            trial_available: trial_available && available(CLOUD_TRIAL_OFFER),
            trial_days: TRIAL_DAYS,
            trial_price_micros: PlanId::CloudTrial.plan().price_micros,
            trial_machine_minutes: PlanId::CloudTrial.plan().included_machine_minutes(),
            enterprise_contact_url: contact.into(),
            unlimited: None,
        }
    }
    /// User-visible text never names the infrastructure behind cloud computers.
    pub fn names_infrastructure(text: &str) -> bool {
        let lower = text.to_ascii_lowercase();
        ["boxd", "boat", "prized", "e2b", "daytona"]
            .iter()
            .any(|name| {
                lower.match_indices(name).any(|(at, _)| {
                    let before = lower[..at].chars().next_back();
                    let after = lower[at + name.len()..].chars().next();
                    !before.is_some_and(|c| c.is_ascii_alphanumeric())
                        && !after.is_some_and(|c| c.is_ascii_alphanumeric())
                })
            })
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn awake_time_times_machine_rate() {
            assert_eq!(machine_rate(16384), 4);
            assert_eq!(machine_rate(32768), 8);
            assert_eq!(machine_rate(4096), 1);
            assert_eq!(machine_rate(2048), 1);
            assert_eq!(machine_rate(6144), 2);
            assert_eq!(
                MachineRate::V1.machine_time_micros(140 * 3_600_000, 4),
                20_000_000
            );
            // 40 awake hours of the default machine use exactly $20.
            assert_eq!(machine_time_micros(40 * 3_600_000, 4), 20_000_000);
            assert_eq!(machine_minutes(40 * 3_600_000, 4), 9_600);
            // The large machine uses machine minutes twice as fast.
            assert_eq!(machine_time_micros(20 * 3_600_000, 8), 20_000_000);
            assert_eq!(machine_time_micros(60_000, 1), 2_083);
            assert_eq!(machine_time_micros(0, 8), 0);
            assert_eq!(credit_machine_minutes(20_000_000), 9_600);
            assert_eq!(machine_minutes_micros(9_600), 20_000_000);
            assert_eq!(machine_minutes_micros(2_880), 6_000_000);
        }
        #[test]
        fn both_sizes_draw_from_the_same_vcpu_hours() {
            for (id, hours) in [
                (PlanId::CloudTrial, 8),
                (PlanId::Cloud, 160),
                (PlanId::CloudMax, 400),
                (PlanId::CloudMax2x, 800),
                (PlanId::CloudMax4x, 1_600),
            ] {
                let plan = id.plan();
                assert_eq!(plan.included_machine_minutes(), hours * 60);
                for size in [DEFAULT_SIZE, LARGE_SIZE] {
                    let (cpus, memory) = size_resources(size).unwrap();
                    assert!(plan.allows(cpus, memory));
                    assert_eq!(machine_rate(memory), cpus);
                }
            }
        }
        #[test]
        fn offers_map_to_plans() {
            assert_eq!(
                PlanId::for_offer(CLOUD_OFFER, true),
                Some(PlanId::CloudTrial)
            );
            assert_eq!(PlanId::for_offer("persistent-standard-v1", false), None);
            for id in PlanId::ALL {
                assert_eq!(PlanId::parse(id.as_str()), Some(id));
                assert!(!names_infrastructure(id.plan().name));
            }
            let c = catalog(true, &|_| true, ENTERPRISE_CONTACT_FALLBACK);
            assert_eq!(c.trial_machine_minutes, 480);
            assert_eq!(c.plans[1].included_machine_minutes, 24_000);
            assert_eq!(c.plans[2].included_machine_minutes, 48_000);
            assert_eq!(c.plans[3].included_machine_minutes, 96_000);
            assert!(!catalog(true, &|o| o != CLOUD_TRIAL_OFFER, "").trial_available);
        }
    }
}
