//! Operator credits for machine time our faults caused, and for credit-model
//! requests whose charge we hand back.
//!
//! A credit lowers settled machine time on named usage entries, for example
//! the hours a computer kept running after a failed archive backup. Each
//! credited entry keeps one shape, the same one settlement writes when it
//! excludes such time itself (see `settlement::Excluded`):
//! - the usage row's status becomes `corrected`;
//! - its `machine-time` ledger row carries the real awake time and amount,
//!   with the original values under `metadata.correction`. Minutes used and
//!   left (the sum of machine time) and the awake hours per chat in Usage both
//!   read this row, so both drop;
//! - per period, appended reversal rows keep the allowance accounting adding
//!   up (`machine-time = included-allowance + overage-provider-cost`): the
//!   credit reverses overage first, then included allowance;
//! - provider cost stays as reported: it is what the provider billed us.
//!
//! Periods with a settled pay-as-you-go charge are refused: that money was
//! sent to the payment provider and is refunded there, not here.
use super::{BillingControl, invalid, model_usage::MODEL_USAGE};
use crate::error::ApiError;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::{Postgres, Transaction};
use std::collections::BTreeMap;

/// Awake time to take off one settled usage entry.
#[derive(Clone, Debug)]
pub struct MachineTimeCredit {
    pub entry_id: String,
    pub awake_ms: i64,
}

/// One credited entry, as planned or written.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreditedEntry {
    pub entry_id: String,
    pub period_id: String,
    pub resource_id: String,
    /// Awake time of a machine-time entry; a model request has none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub awake_ms_before: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub awake_ms_after: Option<i64>,
    pub credit_micros: i64,
    pub credit_machine_minutes: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreditReport {
    pub reference: String,
    pub applied: bool,
    pub entries: Vec<CreditedEntry>,
    pub credit_micros: i64,
    pub credit_machine_minutes: i64,
}

/// Amounts the credit reverses: `(overage, included allowance)`. Overage is
/// the most recent use, so it goes first.
pub(super) fn reversal(credit: i64, overage: i64) -> (i64, i64) {
    let from_overage = credit.min(overage.max(0)).max(0);
    (from_overage, credit - from_overage)
}

/// `metadata.correction` of a corrected machine-time row.
pub(super) fn correction_metadata(
    reference: &str,
    reason: &str,
    original_awake_ms: i64,
    original_micros: i64,
    credited_awake_ms: i64,
    credited_micros: i64,
    at: i64,
) -> Value {
    json!({"ref":reference,"reason":reason,"originalAwakeMs":original_awake_ms,"originalAmountMicros":original_micros,"creditedAwakeMs":credited_awake_ms,"creditedMicros":credited_micros,"correctedAt":at})
}

fn bad(code: &'static str) -> ApiError {
    ApiError::bad_request(code)
}

impl BillingControl {
    /// Credit machine time on `owner`'s settled usage entries. Writes only
    /// when `apply`; otherwise returns the same report and rolls back.
    pub async fn credit_machine_time(
        &self,
        owner: &str,
        reference: &str,
        reason: &str,
        credits: &[MachineTimeCredit],
        apply: bool,
        now: i64,
    ) -> Result<CreditReport, ApiError> {
        let mut tx = self.begin_credit(owner, reference, reason).await?;
        if credits.is_empty() {
            return Err(bad("invalid_billing_credit"));
        }
        let mut entries = Vec::new();
        let mut per_period: BTreeMap<String, i64> = BTreeMap::new();
        for credit in credits {
            let row: Option<(String, String, String, Value, i64, String)> = sqlx::query_as("SELECT u.period_id,u.resource_id,u.status,l.metadata,l.amount_micros,p.price_catalog_version FROM api_cloud_billing_usage u JOIN api_cloud_billing_periods p ON p.period_id=u.period_id JOIN api_cloud_billing_ledger l ON l.entry_id='ledger:machine-time:'||u.entry_id AND l.kind='machine-time' WHERE u.entry_id=$1 AND u.account_id=$2 FOR UPDATE OF u,l")
                .bind(&credit.entry_id).bind(owner).fetch_optional(&mut *tx).await?;
            let (period, resource, status, metadata, amount, version) =
                row.ok_or_else(|| bad("billing_credit_entry_not_found"))?;
            if status != "confirmed" || metadata.get("correction").is_some() {
                return Err(ApiError::conflict("billing_credit_entry_already_corrected"));
            }
            let awake = metadata["awakeMs"].as_i64().ok_or_else(invalid)?;
            let rate = metadata["machineRate"]
                .as_u64()
                .and_then(|r| u32::try_from(r).ok())
                .filter(|r| *r > 0)
                .ok_or_else(invalid)?;
            if credit.awake_ms <= 0 || credit.awake_ms > awake {
                return Err(bad("invalid_billing_credit"));
            }
            let after = awake - credit.awake_ms;
            let pricing = super::plans::catalog_rate(&version);
            let amount_after = pricing.machine_time_micros(after, rate);
            let credited = amount - amount_after;
            sqlx::query("UPDATE api_cloud_billing_ledger SET amount_micros=$2,metadata=metadata||jsonb_build_object('awakeMs',$3::bigint,'correction',$4::jsonb) WHERE entry_id=$1")
                .bind(format!("ledger:machine-time:{}", credit.entry_id)).bind(amount_after).bind(after)
                .bind(correction_metadata(reference, reason, awake, amount, credit.awake_ms, credited, now))
                .execute(&mut *tx).await?;
            sqlx::query("UPDATE api_cloud_billing_usage SET status='corrected' WHERE entry_id=$1")
                .bind(&credit.entry_id)
                .execute(&mut *tx)
                .await?;
            if let Some(shares) = metadata["memberMicros"].as_object() {
                let shares = shares
                    .iter()
                    .filter_map(|(member, micros)| Some((member.clone(), micros.as_i64()?)));
                for (member, micros) in super::turn_attribution::prorate(shares, amount, credited) {
                    super::member_limits::record(
                        &mut tx, &period, pricing, owner, &member, -micros, now,
                    )
                    .await?;
                }
            } else if credited > 0
                && let Some(member) = metadata["membershipId"].as_str()
            {
                super::member_limits::record(
                    &mut tx, &period, pricing, owner, member, -credited, now,
                )
                .await?;
            }
            *per_period.entry(period.clone()).or_default() += credited;
            entries.push(CreditedEntry {
                entry_id: credit.entry_id.clone(),
                period_id: period,
                resource_id: resource,
                awake_ms_before: Some(awake),
                awake_ms_after: Some(after),
                credit_micros: credited,
                credit_machine_minutes: pricing.credit_machine_minutes(credited),
            });
        }
        finish_credit(
            tx, owner, reference, reason, entries, per_period, apply, now,
        )
        .await
    }

    /// Hand back what `owner` was charged for the named settled credit-model
    /// requests. Their `model-usage` rows and charges become zero, with the
    /// original amount under `metadata.correction`; the request itself and what
    /// the provider billed us stay as they are. Writes only when `apply`.
    pub async fn credit_model_usage(
        &self,
        owner: &str,
        reference: &str,
        reason: &str,
        requests: &[String],
        apply: bool,
        now: i64,
    ) -> Result<CreditReport, ApiError> {
        let mut tx = self.begin_credit(owner, reference, reason).await?;
        if requests.is_empty() {
            return Err(bad("invalid_billing_credit"));
        }
        // No model request of this account is charged meanwhile either.
        super::model_usage::lock_account(&mut tx, owner).await?;
        let mut entries = Vec::new();
        let mut per_period: BTreeMap<String, i64> = BTreeMap::new();
        for request in requests {
            let entry = format!("ledger:{MODEL_USAGE}:{owner}:{request}");
            let row: Option<(String, String, Option<String>, Value, i64, String)> = sqlx::query_as("SELECT m.period_id,m.chat_id,m.membership_id,l.metadata,l.amount_micros,p.price_catalog_version FROM api_cloud_model_usage m JOIN api_cloud_billing_periods p ON p.period_id=m.period_id JOIN api_cloud_billing_ledger l ON l.entry_id=$3 AND l.kind=$4 WHERE m.account_id=$1 AND m.request_id=$2 AND m.state='settled' FOR UPDATE OF m,l")
                .bind(owner).bind(request).bind(&entry).bind(MODEL_USAGE).fetch_optional(&mut *tx).await?;
            let (period, chat, member, metadata, amount, version) =
                row.ok_or_else(|| bad("billing_credit_entry_not_found"))?;
            if metadata.get("correction").is_some() {
                return Err(ApiError::conflict("billing_credit_entry_already_corrected"));
            }
            let pricing = super::plans::catalog_rate(&version);
            sqlx::query("UPDATE api_cloud_billing_ledger SET amount_micros=0,metadata=metadata||jsonb_build_object('correction',$2::jsonb) WHERE entry_id=$1")
                .bind(&entry)
                .bind(json!({"ref":reference,"reason":reason,"originalAmountMicros":amount,"creditedMicros":amount,"correctedAt":now}))
                .execute(&mut *tx).await?;
            sqlx::query("UPDATE api_cloud_model_usage SET charge_micros=0 WHERE account_id=$1 AND request_id=$2")
                .bind(owner)
                .bind(request)
                .execute(&mut *tx)
                .await?;
            if let Some(member) = member.filter(|_| amount > 0) {
                super::member_limits::record(
                    &mut tx, &period, pricing, owner, &member, -amount, now,
                )
                .await?;
            }
            *per_period.entry(period.clone()).or_default() += amount;
            entries.push(CreditedEntry {
                entry_id: request.clone(),
                period_id: period,
                resource_id: chat,
                awake_ms_before: None,
                awake_ms_after: None,
                credit_micros: amount,
                credit_machine_minutes: pricing.credit_machine_minutes(amount),
            });
        }
        finish_credit(
            tx, owner, reference, reason, entries, per_period, apply, now,
        )
        .await
    }

    /// Checks a credit run's names and takes the settlement fence.
    async fn begin_credit(
        &self,
        owner: &str,
        reference: &str,
        reason: &str,
    ) -> Result<Transaction<'_, Postgres>, ApiError> {
        let valid_text = |s: &str| {
            !s.is_empty()
                && s.len() <= 128
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
        };
        if !valid_text(reference) || !valid_text(reason) {
            return Err(bad("invalid_billing_credit"));
        }
        let mut tx = self.owned_transaction(owner).await?;
        // The settlement fence: no usage settles for this account meanwhile.
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,68130))")
            .bind(owner)
            .execute(&mut *tx)
            .await?;
        Ok(tx)
    }
}

/// The end of every credit run: reversal rows that keep each period adding up,
/// then the hold looked at again. Rolled back unless `apply`.
#[allow(clippy::too_many_arguments)]
async fn finish_credit(
    mut tx: Transaction<'_, Postgres>,
    owner: &str,
    reference: &str,
    reason: &str,
    entries: Vec<CreditedEntry>,
    per_period: BTreeMap<String, i64>,
    apply: bool,
    now: i64,
) -> Result<CreditReport, ApiError> {
    for (period, credit) in &per_period {
        let p: Value = sqlx::query_scalar(
            "SELECT to_jsonb(p) FROM api_cloud_billing_periods p WHERE period_id=$1 FOR UPDATE",
        )
        .bind(period)
        .fetch_one(&mut *tx)
        .await?;
        if super::plans::period_plan(&p).is_none() {
            return Err(bad("billing_credit_period_not_machine_minutes"));
        }
        let (overage, included, charged): (i64, i64, i64) = sqlx::query_as("SELECT COALESCE(SUM(amount_micros) FILTER(WHERE kind='overage-provider-cost'),0)::bigint,COALESCE(SUM(amount_micros) FILTER(WHERE kind='included-allowance'),0)::bigint,COALESCE(SUM(amount_micros) FILTER(WHERE kind='overage-charge'),0)::bigint FROM api_cloud_billing_ledger WHERE period_id=$1")
                .bind(period).fetch_one(&mut *tx).await?;
        if charged != 0 {
            return Err(ApiError::conflict("billing_credit_refund_through_payments"));
        }
        let (from_overage, from_included) = reversal(*credit, overage);
        if from_included > included {
            return Err(ApiError::conflict("billing_credit_exceeds_allowance"));
        }
        let pair = if p["status"] == "manual" {
            "manual-entitlement-credit"
        } else {
            "overshoot-absorbed"
        };
        let source = format!("correction:{reference}:{period}");
        for (kind, amount) in [
            ("overage-provider-cost", from_overage),
            (pair, from_overage),
            ("included-allowance", from_included),
        ] {
            if amount == 0 {
                continue;
            }
            sqlx::query("INSERT INTO api_cloud_billing_ledger(entry_id,period_id,account_id,kind,amount_micros,source_id,metadata,occurred_at,created_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$8)")
                    .bind(format!("ledger:{kind}:{source}")).bind(period).bind(owner).bind(kind).bind(-amount).bind(&source)
                    .bind(json!({"correctionRef":reference,"reason":reason,"creditedMicros":credit}))
                    .bind(now).execute(&mut *tx).await?;
        }
        super::plans::refresh_hold(&mut tx, period).await?;
    }
    let total: i64 = per_period.values().sum();
    if apply {
        tx.commit().await?;
    } else {
        tx.rollback().await?;
    }
    Ok(CreditReport {
        reference: reference.to_owned(),
        applied: apply,
        credit_machine_minutes: entries.iter().map(|e| e.credit_machine_minutes).sum(),
        entries,
        credit_micros: total,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn credits_reverse_overage_before_allowance() {
        assert_eq!(reversal(5, 13), (5, 0));
        assert_eq!(reversal(20, 13), (13, 7));
        assert_eq!(reversal(20, 0), (0, 20));
        assert_eq!(reversal(20, -1), (0, 20));
    }
}
