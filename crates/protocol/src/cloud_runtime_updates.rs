//! Updating a cloud computer's guest runtime without a new machine image.
//!
//! Design: `internal-docs/cloud-runtime-updates.md`. The server pins a signed
//! runtime release per computer; the computer downloads it in the background,
//! swaps it at an idle boundary (sleep, cold boot, or immediately when a
//! message needs it) and attests the result. Old runtimes ignore all of this.
//!
//! Flow:
//! ```text
//! runtime ── GET  /v1/cloud/workspaces/{id}/runtime/update ──▶ server
//!         ◀── 200 UpdateOffer { directive: Option<UpdateDirective> }
//! runtime: download → verify sha256 + signature → stage
//! runtime: swap at boundary (urgency) → restart → probe
//! runtime ── POST /v1/cloud/workspaces/{id}/runtime/update/attestation ──▶ server
//!            RuntimeAttestation { outcome, sha256, capabilities, … }
//! ```
//! The server may also nudge a connected runtime to poll now with the gateway
//! notification [`POLL_NOW_METHOD`] (used for demand updates).
use serde::{Deserialize, Serialize};

/// The runtime can download, verify, swap, roll back and attest a release.
pub const CAPABILITY: &str = "rust-runtime-update-v1";

/// Gateway notification asking a connected runtime to poll for an update now.
pub const POLL_NOW_METHOD: &str = "runtime.update.pollNow";

/// Ed25519 public key (raw 32 bytes, standard base64) that signs runtime
/// releases. The private key never leaves the release signer.
pub const RELEASE_SIGNING_PUBLIC_KEY: &str = "CTEMp+P0mILHcWFjITtV0yipAeHMNdlho7pxbsntKd8=";

/// Longest the server spends answering one update check
/// (`POST …/runtime/updates`). Past it the server answers busy rather than
/// keep the computer waiting.
pub const CHECK_SERVER_BUDGET_MS: u64 = 5_000;
/// Network and TLS time a check may take on top of the server's budget.
pub const CHECK_NETWORK_ALLOWANCE_MS: u64 = 5_000;
/// How long a computer waits for an update check: the server's budget plus
/// the network. Checks run in the
/// background, so a generous wait never holds up a message.
pub const CHECK_CLIENT_TIMEOUT_MS: u64 = CHECK_SERVER_BUDGET_MS + CHECK_NETWORK_ALLOWANCE_MS;
/// First wait before a failed check is tried again; it doubles per failure
/// up to the regular poll interval.
pub const CHECK_RETRY_FIRST_MS: u64 = 30_000;
/// How long a download waits for one progress report to be taken. Reports
/// are advisory and sent from the download loop, so this stays short.
pub const PROGRESS_CLIENT_TIMEOUT_MS: u64 = 2_500;
/// Longest an update download (runtime or CLI bundle) may go without
/// receiving a byte, headers included. A stalled transfer fails as a
/// transient download failure and the next check offers it again, instead of
/// holding the update loop until the whole-download timeout.
pub const DOWNLOAD_STALL_MS: u64 = 60_000;
/// How long a swap fence the server grants lasts.
pub const SWAP_LEASE_MS: i64 = 5_000;
/// How long a computer waits for a swap fence: half its lease, so a fence
/// that arrives always leaves the other half to swap in.
pub const SWAP_CLIENT_TIMEOUT_MS: u64 = (SWAP_LEASE_MS / 2) as u64;

/// Admission refused a message because the computer is updating its runtime
/// to gain a feature the message needs. The message did not run; the app keeps
/// it and resends once [`UpdateStatus`] reports `committed`. A client that
/// sends [`QUEUE_WHILE_WAITING`] gets the message queued on the server instead.
pub const CODEX_UPDATING: &str = "cloud_computer_codex_updating";
pub const CODEX_UPDATE_REQUIRED: &str = "cloud_task_codex_update_required";
pub const RUNTIME_UPDATING: &str = "cloud_computer_runtime_updating";
/// The computer cannot update in place (no update support, repeated rollbacks,
/// or a rollback barrier). The app offers "Update computer" (recreation onto
/// the current base with `targetRelease: "latest"`).
pub const RUNTIME_UPDATE_UNAVAILABLE: &str = "cloud_computer_runtime_update_unavailable";
/// The computer is being recreated (Update computer); nothing runs on it
/// until that finishes.
pub const RECREATING: &str = "computer_recreation_in_progress";
/// The computer's runtime is restarting (Restart, or setup Retry); a message
/// waits in the queue and is sent once it is back.
pub const RESTARTING: &str = "computer_runtime_restarting";

/// Query flag on `POST /v1/cloud/workspaces/{id}/task-commands` from a client
/// that shows server-queued messages. A run that would be refused with
/// [`RUNTIME_UPDATING`], [`RUNTIME_UPDATE_UNAVAILABLE`] or [`RECREATING`] is
/// instead saved in the conversation's queue (queue id = its message id) and
/// sent by the server once the computer can take it:
///
/// ```text
/// send ─▶ queued { waitingFor: code } ─▶ update commits / recreation ready
///                                      ─▶ drained to the computer
/// ```
///
/// The acceptance carries `state: "queued"` and `waitingFor` (one of the codes
/// above); the queue's `queueError` keeps the same code while it waits. Older
/// servers ignore the flag and refuse as before; older clients never send it.
pub const QUEUE_WHILE_WAITING: &str = "queueWhileWaiting";
/// Whether a refusal code means the run only has to wait for its computer.
pub fn waits_for_computer(code: &str) -> bool {
    matches!(
        code,
        CODEX_UPDATING | RUNTIME_UPDATING | RUNTIME_UPDATE_UNAVAILABLE | RECREATING
    )
}

/// The fields a release signature covers. Signed bytes are
/// [`SignedRelease::signing_bytes`]: canonical, compact JSON with keys in the
/// order declared here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SignedRelease {
    /// Lowercase hex SHA-256 of the uncompressed runtime binary.
    pub sha256: String,
    pub version: String,
    /// `x86_64` or `aarch64`.
    pub architecture: String,
    /// Storage/identity formats this release can read; see the design's
    /// two-phase rule.
    pub storage_formats: Vec<String>,
}
impl SignedRelease {
    pub fn signing_bytes(&self) -> Vec<u8> {
        let mut bytes = b"zuse-runtime-release-v1\n".to_vec();
        bytes.extend(serde_json::to_vec(self).expect("release serializes"));
        bytes
    }
}

/// Where and what to download. `url` is a short-lived presigned GET for a
/// zstd-compressed binary; never trust it without checking `release.sha256`
/// (after decompression) and `signature`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeArtifact {
    pub release: SignedRelease,
    /// Standard base64 Ed25519 signature over `release.signing_bytes()`.
    pub signature: String,
    pub url: String,
    pub compressed_size_bytes: u64,
    /// Unix ms after which `url` stops working; poll again for a fresh one.
    pub url_expires_at: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Urgency {
    /// A waiting message needs this release: swap as soon as the runtime is
    /// quiescent (no running turn, no leased command without a terminal ACK).
    Now,
    /// Download in the background; swap at the next sleep or cold boot.
    /// An urgency a newer server added reads as this one (`serde(other)`
    /// must be the last variant).
    #[serde(other)]
    Background,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateDirective {
    /// Server-minted id; echoed in the attestation.
    pub update_id: String,
    pub artifact: RuntimeArtifact,
    pub urgency: Urgency,
}

/// Response to the runtime's poll. `None` means "you are on the pinned release".
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateOffer {
    pub directive: Option<UpdateDirective>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    /// The new runtime started, passed its probe and is serving.
    Committed,
    /// The new runtime failed; the previous one was restored and is serving.
    RolledBack,
    /// Nothing was swapped (download, digest or signature failed).
    Failed,
    /// Sent by the runtime that asked for the swap, once the binary on disk is
    /// the new release and before it restarts into it. `sha256` is the
    /// installed release, `previousSha256` the runtime sending it.
    /// Provisional: the new runtime still reports `committed`, or the
    /// restored one `rolled-back`. It lets the server's pin follow the binary
    /// on disk, so a retained start in between verifies the right file.
    Installed,
}

/// Sent by the runtime that is serving after an update attempt (the new one on
/// `committed`, the restored one otherwise). Replaces the computer's stored
/// capabilities, so the server never judges a swapped runtime by its old
/// bootstrap receipt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeAttestation {
    pub update_id: Option<String>,
    pub outcome: Outcome,
    /// SHA-256 of the runtime now serving.
    pub sha256: String,
    pub version: String,
    pub capabilities: Vec<String>,
    pub previous_sha256: Option<String>,
    /// Short `[a-z0-9_-]` code when not committed, e.g.
    /// `runtime_update_artifact_invalid`, `runtime_update_rolled_back`.
    pub error_code: Option<String>,
}

/// What the app polls while a demand update runs:
/// `GET /v1/cloud/workspaces/{id}/runtime-update` (user-authenticated).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    pub update_id: Option<String>,
    pub state: UpdateState,
    pub error_code: Option<String>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UpdateState {
    /// On the pinned release; nothing to do.
    Current,
    Pending,
    Downloading,
    Swapping,
    Committed,
    RolledBack,
    Failed,
    /// Cannot update in place; offer "Update computer".
    Unavailable,
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The release pipeline (`infra/cloud/runtime-release.py`) signs the same
    /// fixture; both sides must produce these exact bytes.
    #[test]
    fn signing_bytes_match_the_release_pipeline_fixture() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../fixtures/runtime-release-v1.json")).unwrap();
        let release: SignedRelease = serde_json::from_value(fixture["release"].clone()).unwrap();
        assert_eq!(
            String::from_utf8(release.signing_bytes()).unwrap(),
            fixture["signingBytes"].as_str().unwrap()
        );
    }
}

/// One cheap wake poll carries the real CLI bindings and returns both update offers.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdatePoll {
    /// Rechecked on the running root disk, never inferred from a server flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launcher_verified: Option<bool>,
    pub harness: Option<crate::cloud_harness_updates::HarnessPoll>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputerUpdates {
    pub runtime: UpdateOffer,
    /// Never blocks the runtime offer: an old runtime must always be able
    /// to read the update that makes it current.
    #[serde(default)]
    pub harness: crate::cloud_harness_updates::HarnessOffer,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProgressPhase {
    Downloading,
    Staged,
    Swapped,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProgress {
    pub component: String,
    pub update_id: String,
    pub bytes_downloaded: u64,
    pub phase: ProgressPhase,
}
impl UpdateProgress {
    pub fn valid(&self) -> bool {
        (self.component == "runtime"
            || crate::cloud_harness_updates::AGENTS.contains(&self.component.as_str()))
            && !self.update_id.is_empty()
            && self.update_id.len() <= 128
            && self
                .update_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
            && self.bytes_downloaded <= 1024 * 1024 * 1024
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwapLease {
    pub token: String,
    pub expires_at: i64,
    /// What the supervisor is to do about this swap, on a computer the
    /// controller runs. Older runtimes ignore it; one a newer server words
    /// differently reads as absent.
    #[serde(
        default,
        deserialize_with = "crate::skew::known_or_none",
        skip_serializing_if = "Option::is_none"
    )]
    pub order: Option<crate::computer_control::CommandFrame>,
}
