//! Negotiated workspace terms: platform price, included machine minutes and
//! capabilities. Public plans (Cloud, Cloud Max) are never agreements.
use serde::{Deserialize, Serialize};

pub const USD_MICROS_LIMIT: i64 = 9_007_199_254_740_991;
/// Largest monthly machine-minute allowance an agreement can include.
pub const MACHINE_MINUTES_LIMIT: i64 = 1_000_000_000;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AgreementInterval {
    Month,
    Year,
}
impl AgreementInterval {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Month => "month",
            Self::Year => "year",
        }
    }
    /// Months in one billing period of this interval.
    pub fn months(self) -> i64 {
        match self {
            Self::Month => 1,
            Self::Year => 12,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgreementCapabilities {
    pub own_machines: bool,
    pub byok: bool,
    pub hosted_compute: bool,
    pub hosted_models: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceAgreement {
    #[serde(default)]
    pub max_concurrent_machines: Option<u32>,
    /// Dedicated Stripe seat line; base subscription quantity always remains one.
    #[serde(default)]
    pub seat_price_micros: Option<i64>,
    #[serde(default)]
    pub seat_price_id: Option<String>,
    pub plan_id: String,
    pub name: String,
    pub price_micros: i64,
    pub interval: AgreementInterval,
    /// Machine minutes included each month, shared by every member of the
    /// workspace. A yearly agreement includes twelve months' worth per period.
    pub included_machine_minutes: i64,
    pub capabilities: AgreementCapabilities,
}
impl WorkspaceAgreement {
    /// Machine minutes one billing period of this agreement includes.
    pub fn period_machine_minutes(&self) -> i64 {
        self.included_machine_minutes
            .saturating_mul(self.interval.months())
    }
    pub fn valid(&self) -> bool {
        use crate::cloud_billing::plans;
        !self.plan_id.is_empty()
            && self.plan_id.len() <= 128
            && self
                .plan_id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
            // Public plan offers are sold at checkout, never assigned as terms.
            && !plans::CLOUD_OFFERS.contains(&self.plan_id.as_str())
            && self.plan_id != plans::CLOUD_TRIAL_OFFER
            && !self.name.trim().is_empty()
            && self.name.len() <= 128
            && (0..=USD_MICROS_LIMIT).contains(&self.price_micros)
            && (0..=MACHINE_MINUTES_LIMIT).contains(&self.included_machine_minutes)
            && self.max_concurrent_machines.is_none_or(|n| n > 0)
            && self.seat_price_micros.is_some() == self.seat_price_id.is_some()
            && self.seat_price_id.as_ref().is_none_or(|s| {
                s.starts_with("price_") && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            })
            && self
                .seat_price_micros
                .is_none_or(|n| (0..=USD_MICROS_LIMIT).contains(&n))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgreementAssignment {
    pub agreement: WorkspaceAgreement,
    pub effective_at: i64,
    pub ends_at: Option<i64>,
    pub expected_revision: i64,
    pub idempotency_key: String,
    pub reason: String,
}

#[cfg(test)]
pub(crate) fn example() -> WorkspaceAgreement {
    WorkspaceAgreement {
        max_concurrent_machines: None,
        seat_price_micros: None,
        seat_price_id: None,
        plan_id: "partner-acme-v1".into(),
        name: "Acme agreement".into(),
        price_micros: 73_000_000,
        interval: AgreementInterval::Month,
        included_machine_minutes: 50_000,
        capabilities: AgreementCapabilities {
            own_machines: true,
            byok: true,
            hosted_compute: true,
            hosted_models: true,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partner_price_does_not_imply_minutes() {
        let mut terms = example();
        terms.included_machine_minutes = 0;
        assert!(terms.valid());
        terms.price_micros = -1;
        assert!(!terms.valid());
    }
    #[test]
    fn agreements_include_machine_minutes_per_month() {
        let mut terms = example();
        assert_eq!(terms.period_machine_minutes(), 50_000);
        terms.interval = AgreementInterval::Year;
        assert_eq!(terms.period_machine_minutes(), 600_000);
        terms.included_machine_minutes = -1;
        assert!(!terms.valid());
        terms.included_machine_minutes = MACHINE_MINUTES_LIMIT + 1;
        assert!(!terms.valid());
    }
    #[test]
    fn public_plans_cannot_be_assigned_as_agreements() {
        use crate::cloud_billing::plans;
        for id in [
            plans::CLOUD_OFFER,
            plans::CLOUD_MAX_OFFER,
            plans::CLOUD_TRIAL_OFFER,
        ] {
            let mut terms = example();
            terms.plan_id = id.into();
            assert!(!terms.valid(), "{id}");
        }
    }
    #[test]
    fn credit_terms_are_rejected() {
        let mut value = serde_json::to_value(example()).unwrap();
        value["includedCreditsMicros"] = serde_json::json!(40_000_000);
        assert!(serde_json::from_value::<WorkspaceAgreement>(value).is_err());
    }
}
