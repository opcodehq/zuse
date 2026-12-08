//! Moving a cloud chat to a connected device (see
//! `internal-docs/local-cloud-handoff.md`).
//!
//! ```text
//! destination: create ─▶ 'preparing' (no new command for the chat)
//! computer:    upload ─▶ 'uploading' + sealed part PUT links
//! computer:    commit ─▶ every part present ─▶ 'uploaded'
//! destination: claim  ─▶ 'restoring' (one claim wins) + part GET links
//! destination: complete ─▶ 'completed', chat "Moved to <device>", computer paused
//! either:      fail   ─▶ 'failed', chat stays on the computer
//! ```
//!
//! Checkpoint bytes go from the computer straight to object storage and from
//! there straight to the destination; the API server only signs links.
//!
//! The other way, a device's chat moves to a cloud computer
//! ([`Direction::ToCloud`]):
//!
//! ```text
//! device:   create ─▶ 'uploading' + sealed part PUT links (chat fenced)
//! device:   commit ─▶ every part present ─▶ 'uploaded'
//! computer: claim  ─▶ 'restoring' + part GET links
//! computer: complete ─▶ 'completed', parts deleted, the chat takes commands
//! either:   fail   ─▶ 'failed', the device chat stays where it was
//! ```
use serde::{Deserialize, Serialize};

/// The computer's runtime can export and upload a handoff checkpoint.
/// Older runtimes never advertised it: "Update computer to hand off".
pub const CAPABILITY: &str = "rust-chat-handoff-v1";
/// The computer's runtime can receive a device's chat
/// ([`Direction::ToCloud`]).
pub const TO_CLOUD_CAPABILITY: &str = "rust-chat-handoff-to-cloud-v1";
/// The destination app takes the chat's server-queued messages with it
/// ([`Create::capabilities`], [`Claimed::carried`]). Without it a chat with
/// queued messages is refused with [`MESSAGES_QUEUED`].
pub const CARRY_QUEUE_CAPABILITY: &str = "rust-chat-handoff-carry-queue-v1";
/// What a device chat that moved to a cloud computer reads: "Moved to Cloud".
pub const CLOUD_NAME: &str = "Cloud";
/// Largest checkpoint, matching `zuse_handoff::v2::MAX_BYTES`.
pub const MAX_BYTES: u64 = 200 * 1024 * 1024;
/// Each part is its own object with its own signed link.
pub const PART_BYTES: u64 = 4 * 1024 * 1024;
pub const PART_TAG_BYTES: u64 = 16;
pub const LINK_EXPIRES_SECS: u32 = 900;
/// An unfinished handoff stops fencing its chat after this long.
pub const DEADLINE_MS: i64 = 30 * 60 * 1000;
/// A restored checkpoint is deleted this long after completion.
pub const RESTORED_TTL_MS: i64 = 24 * 60 * 60 * 1000;
/// A failed handoff's parts are deleted after this long.
pub const FAILED_TTL_MS: i64 = 60 * 60 * 1000;

pub const RUNTIME_UPDATE_REQUIRED: &str = "cloud_handoff_runtime_update_required";
/// Sent by servers that refused a handoff while any other chat on the
/// computer ran; current servers leave that to the runtime's folder check.
pub const OTHER_CHAT_RUNNING: &str = "cloud_handoff_other_chat_running";
pub const IN_PROGRESS: &str = "cloud_handoff_in_progress";
/// Messages are queued on the server for the chat and the destination app
/// can't take them along ([`CARRY_QUEUE_CAPABILITY`]).
pub const MESSAGES_QUEUED: &str = "cloud_handoff_messages_queued";
pub const CHAT_MOVED: &str = "cloud_chat_moved";
pub const NOT_FOUND: &str = "cloud_handoff_not_found";
pub const STATE_CONFLICT: &str = "cloud_handoff_state_conflict";
pub const INCOMPLETE: &str = "cloud_handoff_incomplete";
pub const TOO_LARGE: &str = "cloud_handoff_too_large";
/// The handoff goes the other way for this call.
pub const WRONG_DIRECTION: &str = "cloud_handoff_wrong_direction";

pub fn part_count(size: u64) -> u64 {
    size.div_ceil(PART_BYTES)
}

pub fn part_len(size: u64, seq: u64) -> u64 {
    size.saturating_sub(seq * PART_BYTES).min(PART_BYTES)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum State {
    Preparing,
    Uploading,
    Uploaded,
    Restoring,
    Completed,
    Failed,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Preparing => "preparing",
            Self::Uploading => "uploading",
            Self::Uploaded => "uploaded",
            Self::Restoring => "restoring",
            Self::Completed => "completed",
            Self::Failed => "failed",
        }
    }
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "preparing" => Self::Preparing,
            "uploading" => Self::Uploading,
            "uploaded" => Self::Uploaded,
            "restoring" => Self::Restoring,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            _ => return None,
        })
    }
    pub fn finished(self) -> bool {
        matches!(self, Self::Completed | Self::Failed)
    }
}

/// Which way a chat moves. Records from servers without it are
/// [`Direction::ToDevice`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Direction {
    /// A cloud chat moves to a connected device.
    #[default]
    ToDevice,
    /// A device's chat moves to a cloud computer.
    ToCloud,
}

impl Direction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ToDevice => "to-device",
            Self::ToCloud => "to-cloud",
        }
    }
}

/// `POST /v1/cloud/workspaces/{id}/handoffs`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Create {
    pub session_id: String,
    pub destination_device_id: String,
    pub destination_name: String,
    /// Repeating a create with the same key returns the same handoff.
    pub idempotency_key: String,
    /// What the destination app can do, e.g. [`CARRY_QUEUE_CAPABILITY`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
}

/// A message that was queued on the server for the chat and moves with the
/// handoff, in queue order. Attachments stay where they are: server-held
/// files as references read through their usual signed links, files on the
/// computer as its paths, read from the computer while it is awake.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CarriedMessage {
    pub queue_id: String,
    pub message_id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<crate::cloud_assets::Asset>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub computer_files: Vec<String>,
    #[serde(default)]
    pub hold_for_turn_end: bool,
    pub queued_at: i64,
}

/// What the source looked like at handoff, kept for a later move back.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub head: String,
    pub head_tree: String,
    pub worktree_tree: String,
    #[serde(default)]
    pub base: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Handoff {
    pub handoff_id: String,
    pub workspace_id: String,
    pub session_id: String,
    pub destination_device_id: String,
    pub destination_name: String,
    pub state: State,
    #[serde(default)]
    pub size_bytes: Option<u64>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub source: Option<Source>,
    #[serde(default)]
    pub local_chat_id: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    /// Whether the computer was paused on completion.
    #[serde(default)]
    pub paused: bool,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default)]
    pub direction: Direction,
    /// [`Direction::ToCloud`]: the device the chat came from and its chat
    /// there, for a later move back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_device_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_chat_id: Option<String>,
}

/// `POST /v1/cloud/workspaces/{id}/handoffs/to-cloud`: a device moves its
/// chat into conversation `session_id` of computer `{id}`. The device has
/// captured the checkpoint already; the reply carries its PUT links.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateToCloud {
    pub session_id: String,
    pub source_device_id: String,
    pub source_chat_id: String,
    /// Repeating a create with the same key returns the same handoff.
    pub idempotency_key: String,
    pub size_bytes: u64,
    /// Lowercase hex SHA-256 of the whole checkpoint.
    pub sha256: String,
    pub source: Source,
}

/// A [`CreateToCloud`] reply: the record and the device's PUT links.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Started {
    pub handoff: Handoff,
    pub links: Links,
}

/// `POST /v1/cloud/workspaces/{id}/runtime/handoffs/{handoff}/upload`
/// (runtime credential).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadStart {
    pub size_bytes: u64,
    /// Lowercase hex SHA-256 of the whole checkpoint.
    pub sha256: String,
    pub source: Source,
}

/// One part's signed link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartLink {
    pub seq: u64,
    pub url: String,
}

/// Signed PUT (upload) or GET (claim) links for every sealed part. A PUT
/// sends `If-None-Match: *` and exactly the sealed part's length.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Links {
    pub handoff_id: String,
    /// Unpadded base64url of the 32-byte part key.
    pub key: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub part_bytes: u64,
    pub parts: Vec<PartLink>,
    pub expires_at: i64,
}

/// `POST /v1/cloud/handoffs/{handoff}/claim`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Claim {
    pub destination_device_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Claimed {
    pub handoff: Handoff,
    pub links: Links,
    /// The chat's server-queued messages the handoff took along, in order;
    /// the destination queues them behind the checkpoint's own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub carried: Vec<CarriedMessage>,
    /// The server queue was paused when the handoff took it.
    #[serde(default)]
    pub queue_paused: bool,
}

/// `POST /v1/cloud/handoffs/{handoff}/complete`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Complete {
    pub destination_device_id: String,
    pub local_chat_id: String,
}

/// `POST /v1/cloud/workspaces/{id}/runtime/handoffs/{handoff}/complete`
/// (runtime credential, [`Direction::ToCloud`]): the computer restored the
/// chat into the handoff's conversation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeComplete {
    pub session_id: String,
}

/// `POST /v1/cloud/handoffs/{handoff}/fail` (destination) and
/// `…/runtime/handoffs/{handoff}/fail` (computer).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fail {
    /// A short reason shown in the app's tooltip.
    pub reason: String,
}

/// Sealing for handoff parts, shared by the computer and the destination.
#[cfg(feature = "asset-cipher")]
pub mod cipher {
    use super::{PART_BYTES, PART_TAG_BYTES};
    use aes_gcm::{Aes256Gcm, KeyInit, Nonce, aead::Aead, aead::Payload};

    fn aad(handoff: &str, seq: u64, size: u64) -> Vec<u8> {
        format!("zuse-handoff-part-v1\n{handoff}\n{seq}\n{size}").into_bytes()
    }
    fn nonce(seq: u64) -> [u8; 12] {
        let mut nonce = [0u8; 12];
        nonce[..4].copy_from_slice(b"zho1");
        nonce[4..].copy_from_slice(&seq.to_be_bytes());
        nonce
    }
    /// Seal part `seq` of a checkpoint of `size` bytes. A key seals exactly
    /// one checkpoint, so a resent part is byte-identical.
    pub fn seal(key: &[u8; 32], handoff: &str, seq: u64, size: u64, plain: &[u8]) -> Vec<u8> {
        Aes256Gcm::new(key.into())
            .encrypt(
                Nonce::from_slice(&nonce(seq)),
                Payload {
                    msg: plain,
                    aad: &aad(handoff, seq, size),
                },
            )
            .expect("AES-GCM seals any part")
    }
    pub fn open(
        key: &[u8; 32],
        handoff: &str,
        seq: u64,
        size: u64,
        sealed: &[u8],
    ) -> Option<Vec<u8>> {
        let len = sealed.len() as u64;
        if len < PART_TAG_BYTES || len > PART_BYTES + PART_TAG_BYTES {
            return None;
        }
        Aes256Gcm::new(key.into())
            .decrypt(
                Nonce::from_slice(&nonce(seq)),
                Payload {
                    msg: sealed,
                    aad: &aad(handoff, seq, size),
                },
            )
            .ok()
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn a_part_opens_only_for_its_handoff_seq_and_size() {
            let key = [3u8; 32];
            let sealed = super::seal(&key, "handoff_a", 2, 9_000_000, b"bytes");
            assert_eq!(sealed.len() as u64, 5 + super::PART_TAG_BYTES);
            assert_eq!(
                super::open(&key, "handoff_a", 2, 9_000_000, &sealed).as_deref(),
                Some(&b"bytes"[..])
            );
            assert!(super::open(&key, "handoff_b", 2, 9_000_000, &sealed).is_none());
            assert!(super::open(&key, "handoff_a", 1, 9_000_000, &sealed).is_none());
            assert!(super::open(&key, "handoff_a", 2, 9_000_001, &sealed).is_none());
            // Not interchangeable with attachment parts.
            assert!(
                crate::cloud_assets::cipher::open(&key, "handoff_a", 2, 9_000_000, &sealed)
                    .is_none()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_from_older_servers_move_to_a_device() {
        let record: Handoff = serde_json::from_value(serde_json::json!({
            "handoffId": "handoff_a", "workspaceId": "ws", "sessionId": "s",
            "destinationDeviceId": "d", "destinationName": "Laptop",
            "state": "completed", "createdAt": 1, "updatedAt": 2,
        }))
        .unwrap();
        assert_eq!(record.direction, Direction::ToDevice);
        let json = serde_json::to_value(Handoff {
            direction: Direction::ToCloud,
            ..record
        })
        .unwrap();
        assert_eq!(json["direction"], "to-cloud");
        assert!(json.get("sourceChatId").is_none());
    }

    #[test]
    fn older_apps_and_servers_carry_no_queued_messages() {
        let create: Create = serde_json::from_value(serde_json::json!({
            "sessionId": "s", "destinationDeviceId": "d",
            "destinationName": "Laptop", "idempotencyKey": "k",
        }))
        .unwrap();
        assert!(create.capabilities.is_empty());
        let claimed: Claimed = serde_json::from_value(serde_json::json!({
            "handoff": {
                "handoffId": "handoff_a", "workspaceId": "ws", "sessionId": "s",
                "destinationDeviceId": "d", "destinationName": "Laptop",
                "state": "restoring", "createdAt": 1, "updatedAt": 2,
            },
            "links": {
                "handoffId": "handoff_a", "key": "", "sizeBytes": 1, "sha256": "",
                "partBytes": PART_BYTES, "parts": [], "expiresAt": 0,
            },
        }))
        .unwrap();
        assert!(claimed.carried.is_empty() && !claimed.queue_paused);
    }

    #[test]
    fn parts_cover_the_checkpoint_exactly() {
        assert_eq!(part_count(1), 1);
        assert_eq!(part_count(PART_BYTES), 1);
        assert_eq!(part_count(PART_BYTES + 1), 2);
        assert_eq!(part_count(MAX_BYTES), 50);
        assert_eq!(part_len(PART_BYTES + 1, 0), PART_BYTES);
        assert_eq!(part_len(PART_BYTES + 1, 1), 1);
        assert_eq!(part_len(PART_BYTES + 1, 2), 0);
    }
}
