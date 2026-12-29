//! Cloud contracts shared by the hosted API and native/browser clients.
use serde::{Deserialize, Serialize};

/// Negotiates storage preparation in bootstrap and commitment on gateway bind.
pub const STARTUP_BIND_CAPABILITY: &str = "rust-startup-bind-v2";
pub const STARTUP_BIND_HEADER: &str = "x-zuse-runtime-storage";

/// A cloud call could not get a current access token because the account
/// service was unreachable (or briefly cooling down after a miss). The saved
/// sign-in is intact and the next attempt usually succeeds, so callers retry
/// quietly instead of asking the owner to reconnect.
pub const SESSION_RENEWAL_UNAVAILABLE: &str =
    "Couldn't reach Zuse to renew your Cloud session. Check your connection.";
/// The saved sign-in is gone or was revoked: only signing in again helps.
pub const SESSION_SIGNED_OUT: &str = "Your Zuse sign-in ended. Sign in again in Settings.";

/// RPC capability errors from Projects and Workspaces when the account API
/// explicitly refuses the requested catalog scope or session.
pub const CATALOG_SCOPE_REFUSED: &str = "cloud_catalog_scope_refused";
pub const CATALOG_SESSION_REFUSED: &str = "cloud_catalog_session_refused";

/// RPC capability error from `CloudHistory`: the conversation has nothing
/// saved yet (it was just created and its computer has not written to it).
/// A live conversation reads that as starting, not as a failure; a saved
/// history viewer shows [`HISTORY_NOT_SAVED_MESSAGE`].
pub const HISTORY_NOT_SAVED: &str = "cloud_history_not_saved";
pub const HISTORY_NOT_SAVED_MESSAGE: &str = "Nothing is saved in this conversation yet.";

/// How long an archived chat keeps its sleeping computer before the computer
/// is backed up and deleted. The chat, transcript and project stay; opening
/// the chat again restores a fresh computer from the backup.
pub const ARCHIVE_RETENTION_MS: i64 = 24 * 60 * 60 * 1000;
pub const DELETION_TOMBSTONE_RETENTION_MS: i64 = 30 * 24 * 60 * 60 * 1000;

/// Public runtime keys only; reusable credentials are never part of enrollment input.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudRuntimeBootstrapRequest {
    pub credential_public_jwk: String,
    pub signing_public_jwk: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rpc_protocol: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudRuntimeBootstrapAck {
    pub runtime_generation: i64,
    pub gateway_epoch: i64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudRuntimeCredentialRenewRequest {
    pub request_id: String,
    pub proof: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CloudRuntimeMode {
    Auto,
    AutoAcceptEdits,
    AutoAcceptEditsAndBash,
    FullAccess,
    /// Also what a mode a newer server added reads as: an older runtime asks
    /// before acting rather than refusing to start the computer.
    #[serde(other)]
    ApprovalRequired,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudForkSource {
    pub chat_id: String,
    pub session_id: String,
    pub message_id: String,
}

/// The sealed initial intent retains the original command/turn identity.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudLaunchIntent {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<crate::cloud_assets::Asset>,
    pub command_id: String,
    pub turn_id: String,
    pub title: String,
    pub agent: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<crate::ReasoningLevel>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub model_options: std::collections::BTreeMap<String, serde_json::Value>,
    pub permissions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_mode: Option<CloudRuntimeMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_rename: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_source: Option<CloudForkSource>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArchivePhase {
    Uploading,
    Verifying,
    Retiring,
    Retired,
    Restoring,
    Restored,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveManifest {
    pub version: u32,
    pub operation_id: String,
    pub workspace_id: String,
    pub chat_id: String,
    pub session_id: String,
    pub chunks: Vec<String>,
    pub archive_sha256: String,
}

impl ArchiveManifest {
    pub fn valid(&self) -> bool {
        self.version == 1
            && !self.operation_id.is_empty()
            && !self.workspace_id.is_empty()
            && !self.chat_id.is_empty()
            && !self.session_id.is_empty()
            && (1..=8192).contains(&self.chunks.len())
            && digest(&self.archive_sha256)
            && self.chunks.iter().all(|s| digest(s))
    }
}
fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// Exact legacy request_config.recoveryArchive shape; object contents stay encrypted.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryArchive {
    pub version: u32,
    pub id: String,
    pub source_sandbox_id: String,
    pub archived_at_ms: i64,
    pub expires_at_ms: i64,
    pub phase: ArchivePhase,
    pub verified_chunks: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<ArchiveManifest>,
}

impl RecoveryArchive {
    pub fn valid_for(&self, workspace: &str, chat: &str, session: &str) -> bool {
        self.version == 1
            && !self.id.is_empty()
            && !self.source_sandbox_id.is_empty()
            && self.archived_at_ms >= 0
            && self.expires_at_ms > self.archived_at_ms
            && match &self.manifest {
                Some(manifest) => {
                    manifest.valid()
                        && manifest.operation_id == self.id
                        && manifest.workspace_id == workspace
                        && manifest.chat_id == chat
                        && manifest.session_id == session
                        && self.verified_chunks <= manifest.chunks.len()
                }
                None => self.verified_chunks == 0 && self.phase == ArchivePhase::Uploading,
            }
    }

    pub fn backup_verified(&self) -> bool {
        self.manifest.as_ref().is_some_and(|manifest| {
            manifest.valid() && self.verified_chunks == manifest.chunks.len()
        }) && matches!(
            self.phase,
            ArchivePhase::Retiring
                | ArchivePhase::Retired
                | ArchivePhase::Restoring
                | ArchivePhase::Restored
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudArchiveStatus {
    pub workspace_id: String,
    pub archived: bool,
    pub machine_retained: bool,
    pub backup_verified: bool,
    pub compute_retired: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retention_deadline: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phase: Option<ArchivePhase>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifecycle_phase: Option<String>,
    pub verified_chunks: usize,
    pub total_chunks: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
}

/// Legacy rows without an archive request preserve their existing deadline.
pub fn archive_deadline(requested: Option<i64>, previous: Option<i64>) -> Option<i64> {
    requested
        .map(|at| at.saturating_add(ARCHIVE_RETENTION_MS))
        .map(|at| previous.map_or(at, |prior| at.min(prior)))
        .or(previous)
}

#[cfg(test)]
mod tests {
    use super::*;
    /// An Intern launch goes out under its pre-rename names; either reads.
    #[test]
    fn an_intern_launch_goes_out_under_pre_rename_names() {
        for (field, id) in [("intern", "internId"), ("zapper", "zapperId")] {
            let mut body = serde_json::json!({"projectId":"p","providerId":"boxd","baseRef":"main",
                "agent":"codex","model":"m","idempotencyKey":"zapper:seo","purpose":"zapper"});
            body[field] =
                serde_json::json!({"commandId":"zapper-launch-seo","action":{"type":"delete"}});
            body[field][id] = serde_json::json!("seo");
            let request: CloudWorkspaceCreateRequest = serde_json::from_value(body).unwrap();
            assert_eq!(request.intern.as_ref().unwrap().intern_id, "seo");
            let wire = request.to_wire().unwrap();
            assert_eq!(wire["zapper"]["zapperId"], "seo");
            assert!(wire.get("intern").is_none() && wire["zapper"].get("internId").is_none());
        }
    }
    #[test]
    fn legacy_launch_configuration_keeps_its_serialized_request() {
        let text = r#"{"projectId":"project","providerId":"boxd","baseRef":"main","agent":"claude-code","model":"sonnet","idempotencyKey":"original"}"#;
        let request: CloudWorkspaceCreateRequest = serde_json::from_str(text).unwrap();
        assert!(request.reasoning.is_none());
        assert!(request.model_options.is_empty());
        assert_eq!(serde_json::to_string(&request).unwrap(), text);

        let intent = serde_json::json!({"commandId":"command","turnId":"turn","title":"Title","agent":"claude-code","model":"sonnet","permissions":[]});
        let decoded: CloudLaunchIntent = serde_json::from_value(intent.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), intent);
    }

    #[test]
    fn legacy_archive_round_trip_and_retirement_barrier() {
        let mut value = serde_json::json!({"version":1,"id":"operation","sourceSandboxId":"machine",
            "archivedAtMs":100,"expiresAtMs":3600100,"phase":"verifying","verifiedChunks":0,
            "manifest":{"version":1,"operationId":"operation","workspaceId":"workspace","chatId":"chat",
                "sessionId":"session","chunks":["a".repeat(64)],"archiveSha256":"b".repeat(64)}});
        let mut archive: RecoveryArchive = serde_json::from_value(value.clone()).unwrap();
        assert!(archive.valid_for("workspace", "chat", "session"));
        assert!(!archive.backup_verified());
        assert_eq!(serde_json::to_value(&archive).unwrap(), value);
        archive.phase = ArchivePhase::Retiring;
        assert!(!archive.backup_verified());
        archive.verified_chunks = 1;
        assert!(archive.backup_verified());
        assert!(!archive.valid_for("other", "chat", "session"));
        value["manifest"]["chunks"] = serde_json::json!([]);
        let invalid: RecoveryArchive = serde_json::from_value(value).unwrap();
        assert!(!invalid.valid_for("workspace", "chat", "session"));
        assert!(!invalid.backup_verified());
    }
    #[test]
    fn retention_does_not_extend_or_drop_old_deadlines() {
        assert_eq!(archive_deadline(None, Some(100)), Some(100));
        assert_eq!(
            archive_deadline(Some(100), None),
            Some(100 + ARCHIVE_RETENTION_MS)
        );
        assert_eq!(archive_deadline(Some(100), Some(200)), Some(200));
        assert_eq!(
            archive_deadline(Some(100), Some(100 + 30 * 86400000)),
            Some(100 + ARCHIVE_RETENTION_MS)
        );
        assert_eq!(archive_deadline(None, None), None);
    }
}

pub const RUST_RUNTIME_STORAGE_FORMAT: &str = "zuse-rust-engine-v1";
/// Storage formats this build can read: the one it writes plus, during a
/// two-phase migration, the one before it (release N reads the new format,
/// N+1 writes it). A retained computer's stored format must be *readable*,
/// not equal to [`RUST_RUNTIME_STORAGE_FORMAT`], so an in-place runtime
/// update or a rollback by one release never strands its storage.
pub const READABLE_RUST_RUNTIME_STORAGE_FORMATS: &[&str] = &[RUST_RUNTIME_STORAGE_FORMAT];
pub fn rust_runtime_storage_readable(format: &str) -> bool {
    READABLE_RUST_RUNTIME_STORAGE_FORMATS.contains(&format)
}
#[cfg(test)]
mod storage_format_tests {
    use super::*;
    #[test]
    fn the_written_format_is_always_readable_and_unknown_ones_are_not() {
        assert!(rust_runtime_storage_readable(RUST_RUNTIME_STORAGE_FORMAT));
        assert!(!rust_runtime_storage_readable(
            "zuse-rust-engine-v0-unknown"
        ));
        assert!(!rust_runtime_storage_readable(""));
    }
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudRuntimeStorage {
    pub format: String,
    pub storage_incarnation_id: String,
}

/// Enrollment response contains credentials; deliberately never implements Debug.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudRuntimeBootstrap {
    pub workspace_id: String,
    pub zuse_account_id: String,
    pub chat_id: String,
    pub initial_session_id: String,
    pub runtime_credential: String,
    pub runtime_generation: i64,
    pub gateway_epoch: i64,
    pub runtime_credential_expires_at: i64,
    pub gateway_url: String,
    pub gateway_protocol: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rpc_protocol: Option<String>,
    pub sealed_transcript_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_storage: Option<CloudRuntimeStorage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_intent: Option<CloudLaunchIntent>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudRuntimeReady {
    pub phase: String,
    #[serde(default)]
    pub launch_command_id: Option<String>,
    #[serde(default)]
    pub session_head_version: Option<i64>,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CloudStoragePhase {
    Prepare,
    Commit,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudStorageEnrollment {
    pub phase: CloudStoragePhase,
    pub runtime_generation: i64,
    pub gateway_epoch: i64,
    pub storage_incarnation_id: String,
    #[serde(default)]
    pub enrollment_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Vec<String>>,
}

/// Original cloud create contract. Unsupported guest capabilities are rejected before admission.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloudWorkspaceCreateRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_connection_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_revision: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<crate::cloud_assets::Asset>,
    /// First-message files whose bytes are still uploading. The computer
    /// starts at once; the first turn waits until every one is committed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_attachments: Vec<crate::cloud_assets::PendingAsset>,
    pub project_id: String,
    pub provider_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_connection_id: Option<String>,
    pub base_ref: String,
    pub agent: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<crate::ReasoningLevel>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub model_options: std::collections::BTreeMap<String, serde_json::Value>,
    pub idempotency_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_mode: Option<CloudRuntimeMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_bindings: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_device_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_message_delivery: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_source: Option<serde_json::Value>,
    /// What the chat is for. [`crate::machine_setup::PURPOSE`] starts a setup
    /// chat that configures the account's machine image; absent is a task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    /// An Intern computer's Intern (purpose
    /// [`crate::interns::COMPUTER_PURPOSE`]): its creation command, sealed
    /// with the launch. The computer creates the Intern itself when it starts.
    /// Written under its pre-rename name, which servers of every version read.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "zapper",
        alias = "intern"
    )]
    pub intern: Option<crate::interns::InternCommand>,
}

impl CloudWorkspaceCreateRequest {
    /// The request as servers of every version read it: an Intern launch's
    /// command carries `zapperId`, the only name servers and runtimes from
    /// before Zappers were renamed Interns read.
    pub fn to_wire(&self) -> serde_json::Result<serde_json::Value> {
        let mut body = serde_json::to_value(self)?;
        if let Some(launch) = body.get_mut(crate::interns::legacy::LAUNCH_FIELD) {
            *launch = crate::interns::legacy::to_legacy_params(launch.take());
        }
        Ok(body)
    }
}
