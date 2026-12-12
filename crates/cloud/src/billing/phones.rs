//! Phone time: a finished cloud phone billed once in Zuse credit at
//! [`zuse_protocol::cloud_phones::RATE_MICROS_PER_MINUTE`]. It draws on the
//! period's allowance like machine time, so pay as you go, the cap and holds apply.
use super::{invalid, plans, settlement};
use crate::error::ApiError;
use serde_json::{Value, json};
use sqlx::{Postgres, Transaction};

/// Revyl's list price per phone minute, recorded as provider cost for margin reporting.
pub(crate) const PROVIDER_MICROS_PER_MINUTE: i64 = 75_000;

/// What settling a phone did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Settled {
    Charged(i64),
    /// Already settled, or the account had no period to bill (logged by the caller).
    Nothing,
}

/// Bill the phone `id` of `owner` that ran from `start` to `end`, once.
pub(crate) async fn settle_phone(
    tx: &mut Transaction<'_, Postgres>,
    owner: &str,
    id: &str,
    start: i64,
    end: i64,
    now: i64,
) -> Result<Settled, ApiError> {
    let period:Option<Value>=sqlx::query_scalar("SELECT to_jsonb(p) FROM api_cloud_billing_periods p WHERE account_id=$1 AND period_start<=$2 AND period_end>$2 ORDER BY period_start DESC LIMIT 1 FOR UPDATE")
        .bind(owner).bind(end.max(start)).fetch_optional(&mut **tx).await?;
    let Some(p) = period else {
        return Ok(Settled::Nothing);
    };
    if plans::period_plan(&p).is_none() {
        return Ok(Settled::Nothing);
    }
    let period = p["period_id"].as_str().ok_or_else(invalid)?;
    let provider = p["billing_provider"].as_str().unwrap_or("polar");
    if !matches!(provider, "stripe" | "polar") {
        return Err(invalid());
    }
    let ms = (end - start).max(0);
    let metered = zuse_protocol::cloud_phones::phone_time_micros(ms);
    let minutes = metered / zuse_protocol::cloud_phones::RATE_MICROS_PER_MINUTE;
    let entry = format!("phone:{id}");
    let (used, charged) = plans::usage_totals(&mut **tx, period).await?;
    let deltas = settlement::deltas(&p, used, charged, metered)?;
    let rows = std::iter::once(("provider-cost", minutes * PROVIDER_MICROS_PER_MINUTE))
        .chain(std::iter::once((plans::PHONE_TIME, metered)))
        .chain(deltas.into_iter().filter(|(_, amount)| *amount != 0));
    for (kind, amount) in rows {
        let ledger = format!("ledger:{kind}:{entry}");
        let metadata = json!({"provider":"revyl","resourceKind":"phone","resourceId":id,"phoneMs":ms,"phoneMinutes":minutes});
        let inserted = sqlx::query("INSERT INTO api_cloud_billing_ledger(entry_id,period_id,account_id,kind,amount_micros,source_id,metadata,occurred_at,created_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9) ON CONFLICT DO NOTHING")
            .bind(ledger).bind(period).bind(owner).bind(kind).bind(amount).bind(&entry).bind(metadata).bind(end).bind(now).execute(&mut **tx).await?.rows_affected();
        if inserted == 0 {
            return Ok(Settled::Nothing);
        }
    }
    settlement::export_overage(tx, &p, owner, provider, end, now).await?;
    plans::refresh_hold(tx, period).await?;
    Ok(Settled::Charged(metered))
}
