//! Internal staging-pilot diagnostics. Never a customer or model-selected capability.
use super::*;
fn requested(environment: Option<&str>, pilot_owner: Option<&str>, row: &Value) -> bool {
    environment == Some("staging")
        && pilot_owner.is_some_and(|owner| {
            !owner.is_empty()
                && owner.len() <= 256
                && owner
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b':' | b'-'))
                && row["account_id"].as_str() == Some(owner)
        })
        && row["request_config"]["agent"] == "codex"
        && row["request_config"]["managedBaseReadiness"] == "uncertified-staging"
        && row["request_config"]["managedCandidateSha256"]
            .as_str()
            .is_some_and(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
}
pub(super) fn same_binding(before: &Value, after: &Value) -> bool {
    before["account_id"] == after["account_id"]
        && before["provider"] == after["provider"]
        && [
            "agent",
            "rustActorId",
            "managedReleaseId",
            "managedCandidateSha256",
            "managedCandidateArtifactId",
            "runtimeGeneration",
        ]
        .iter()
        .all(|key| before["request_config"][key] == after["request_config"][key])
}
impl RuntimeControl {
    pub(super) async fn internal_codex_tool_observations(
        &self,
        row: &Value,
        environment: Option<&str>,
        pilot_owner: Option<&str>,
        now: i64,
    ) -> bool {
        self.internal_codex_tool_observations_on(row, environment, pilot_owner, now, None)
            .await
    }
    pub(super) async fn internal_codex_tool_observations_on(
        &self,
        row: &Value,
        environment: Option<&str>,
        pilot_owner: Option<&str>,
        now: i64,
        connection: Option<&mut sqlx::PgConnection>,
    ) -> bool {
        if !requested(environment, pilot_owner, row) || self.staging_candidate.is_none() {
            return false;
        }
        // Reuse full persisted candidate/digest/owner/actor/expiry validation before
        // the workspace transaction; it never runs under its SQL lock.
        match connection {
            Some(connection) => self
                .staging_candidate
                .as_ref()
                .unwrap()
                .row_allowed_on(connection, row, now)
                .await
                .is_ok(),
            None => self.candidate_row_allowed(row, now).await.is_ok(),
        }
    }
}
