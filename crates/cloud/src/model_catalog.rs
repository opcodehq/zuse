//! The curated Claude Code catalogue cloud computers offer. This catalogue never probes a CLI.
//!
//! Managed bases carry the same Claude Code catalogue as the desktop's local
//! picker: base candidates read the checked-in copy
//! `infra/cloud/managed-base-claude-catalog.json`, which a test keeps
//! byte-for-byte equal to [`claude_code`].
use zuse_protocol::{
    HarnessId,
    cloud_catalog::{CloudAgentCatalog, CloudAgentModels},
};

/// Default kept from the first cloud catalogue so existing launch defaults do not move.
pub const CLAUDE_CODE_DEFAULT_MODEL: &str = "claude-sonnet-5";

/// Claude Code's curated models, labels, effort ladders and options. Model ids are the
/// concrete ids the Claude Code CLI accepts with `--model`; the aliases `opus`, `sonnet`,
/// `haiku` and `fable` still resolve through [`CloudAgentModels::resolve_model`].
pub fn claude_code() -> CloudAgentModels {
    CloudAgentModels {
        id: HarnessId::ClaudeCode,
        name: "Claude Code".into(),
        default_model: CLAUDE_CODE_DEFAULT_MODEL.into(),
        models: zuse_providers::claude::catalog::static_models(),
    }
}

/// Canonical JSON for the managed-base catalogue file (stable key order, trailing newline).
pub fn claude_code_base_catalog_json() -> String {
    let mut value = serde_json::to_value(claude_code()).expect("catalog serializes");
    // `preserve_order` can be on through the dependency graph; sort every nested object.
    value.sort_all_objects();
    let mut text = serde_json::to_string_pretty(&value).expect("catalog serializes");
    text.push('\n');
    text
}

pub fn launch_catalog() -> CloudAgentCatalog {
    CloudAgentCatalog {
        providers: vec![claude_code()],
    }
}

/// Advertise native execution only after an operator publishes a capable runtime
/// in this deployment's release channel. Older guests wait for its in-place update.
pub(crate) async fn native_models_available(
    pool: &sqlx::PgPool,
) -> Result<bool, crate::error::ApiError> {
    runtime_capability_available(pool, zuse_protocol::cloud_catalog::NATIVE_MODELS_CAPABILITY).await
}

/// Whether a runtime release new computers may run (this channel's states)
/// advertises bootstrap `capability`.
pub(crate) async fn runtime_capability_available(
    pool: &sqlx::PgPool,
    capability: &str,
) -> Result<bool, crate::error::ApiError> {
    let present: bool =
        sqlx::query_scalar("SELECT to_regclass('zuse_rust_runtime_releases') IS NOT NULL")
            .fetch_one(pool)
            .await?;
    if !present {
        return Ok(false);
    }
    let channel = crate::runtime_releases::Channel::from_env()
        .map_err(|_| crate::error::ApiError::unavailable("runtime_release_channel_invalid"))?;
    Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_runtime_releases WHERE state=ANY($1) AND COALESCE(bootstrap_capabilities,'[]'::jsonb) @> jsonb_build_array($2::text))").bind(channel.states()).bind(capability).fetch_one(pool).await?)
}
