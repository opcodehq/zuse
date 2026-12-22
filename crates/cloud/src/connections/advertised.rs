//! The models an agent advertises once signed in (Antigravity), as the
//! account's own cloud computer reported them.
//!
//! Antigravity has no model endpoint the server may call: its sign-in is
//! agy's own token file, which the server stores and forwards but never uses
//! (see `credentials.rs`). The computer that runs agy builds the picker rows
//! with the local engine's code (`AcpHarness::model_catalog`) and reports
//! them; the cloud picker then lists what the local picker lists. The list is
//! bound to the connection's authority epoch, so a reconnect or revoke
//! retires it and the curated base list applies until the next report.
use crate::error::ApiError;
use zuse_protocol::{Model, cloud_catalog::AdvertisedModels};

/// The connection's current advertised list, if its computer reported one
/// for this sign-in.
pub(crate) async fn read<'e>(
    executor: impl sqlx::PgExecutor<'e>,
    owner: &str,
    connection: &str,
    agent: &str,
) -> Result<Option<Vec<Model>>, ApiError> {
    let stored: Option<serde_json::Value> = sqlx::query_scalar(
        "SELECT advertised_models FROM cloud_agent_connections WHERE owner_id=$1 AND connection_id=$2 AND agent=$3 AND state='connected' AND advertised_models IS NOT NULL AND advertised_models_epoch=authority_epoch",
    )
    .bind(owner)
    .bind(connection)
    .bind(agent)
    .fetch_optional(executor)
    .await?;
    Ok(stored.and_then(|value| {
        let report = AdvertisedModels {
            agent: agent.into(),
            models: serde_json::from_value(value).ok()?,
        };
        report.valid().then_some(report.models)
    }))
}

/// Keep `report` as the connection's advertised list for its current
/// sign-in. Whether the stored list changed.
pub(crate) async fn record<'e>(
    executor: impl sqlx::PgExecutor<'e>,
    owner: &str,
    connection: &str,
    report: &AdvertisedModels,
) -> Result<bool, ApiError> {
    if !report.valid() {
        return Err(ApiError::bad_request("invalid_advertised_models"));
    }
    let models = serde_json::to_value(&report.models)
        .map_err(|_| ApiError::bad_request("invalid_advertised_models"))?;
    let changed = sqlx::query(
        "UPDATE cloud_agent_connections SET advertised_models=$4,advertised_models_epoch=authority_epoch WHERE owner_id=$1 AND connection_id=$2 AND agent=$3 AND state='connected' AND (advertised_models IS DISTINCT FROM $4 OR advertised_models_epoch IS DISTINCT FROM authority_epoch)",
    )
    .bind(owner)
    .bind(connection)
    .bind(&report.agent)
    .bind(models)
    .execute(executor)
    .await?
    .rows_affected();
    Ok(changed > 0)
}

/// What a signed-in agy advertises (Gemini 4 Neon next to the older models),
/// as the local engine turns it into picker rows. A cloud computer reports
/// exactly this list.
#[cfg(test)]
pub(crate) fn local_antigravity_list() -> Vec<Model> {
    let options = serde_json::json!([
        {"value":"gemini-4-neon-high","name":"Gemini 4 Neon (High)"},
        {"value":"gemini-4-neon-low","name":"Gemini 4 Neon (Low)"},
        {"value":"gemini-3.7-flash-high","name":"Gemini 3.7 Flash (High)"},
        {"value":"gemini-3.7-flash-medium","name":"Gemini 3.7 Flash (Medium)"},
        {"value":"gemini-3.7-flash-low","name":"Gemini 3.7 Flash (Low)"},
        {"value":"gemini-pro-agent","name":"Gemini 3.1 Pro (High)"},
        {"value":"gemini-3.1-pro-low","name":"Gemini 3.1 Pro (Low)"}
    ]);
    let session = serde_json::json!({"configOptions":[
        {"id":"model","category":"model","type":"select","options":options}]});
    zuse_providers::AcpHarness::antigravity().advertised_models(&session)
}
