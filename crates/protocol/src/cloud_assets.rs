//! API-owned launch assets. Content is uploaded before workspace allocation.
use serde::{Deserialize, Serialize};
/// Largest single file.
pub const MAX_BYTES: usize = 20 * 1024 * 1024;
/// Most files one cloud message carries. Every agent a cloud computer runs
/// takes more images per request than this (Claude's API 100 or 600, OpenAI
/// 1,500, Grok no fixed limit), and twenty is the most Claude takes before
/// it tightens every image's dimensions (images shrunk for the cloud stay
/// inside that tighter limit anyway).
pub const MAX_ASSETS: usize = 20;
/// What servers and guest runtimes released before [`MAX_ASSETS`] rose take
/// per message. An app assumes it when its server doesn't advertise a limit;
/// a server holds a message carrying more until the computer's runtime
/// updates.
pub const LEGACY_MAX_ASSETS: usize = 8;
/// Most bytes one message's files hold together. Apps check it against the
/// files as added, before images shrink for the cloud, so twenty full-size
/// Retina screenshots (5 to 10 MB each) fit; what an agent reads is far
/// smaller once shrunk (2576 px, 3.75 MP at most).
pub const MAX_MESSAGE_BYTES: usize = 200 * 1024 * 1024;
/// What older guest runtimes take, together, of a message's server-held files.
pub const LEGACY_MAX_MESSAGE_BYTES: usize = MAX_BYTES;
/// Where a server advertises its per-message file limit: its account context
/// for a new chat's first message, a workspace's metadata for later ones.
/// Older servers advertise neither.
pub const LAUNCH_LIMIT_FIELD: &str = "launchAttachmentLimit";
pub const MESSAGE_LIMIT_FIELD: &str = "messageAttachmentLimit";
/// The per-message file limit an app uses: what its server advertises
/// (`value`), never above this build's [`MAX_ASSETS`];
/// [`LEGACY_MAX_ASSETS`] when the server says nothing.
pub fn advertised_limit(value: &serde_json::Value) -> usize {
    value
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .map_or(LEGACY_MAX_ASSETS, |n| n.clamp(1, MAX_ASSETS))
}
/// A server's refusal of a new chat whose first message carries more files
/// (or held bytes) than the runtime its computer would boot takes.
pub const LAUNCH_LIMITED: &str = "cloud_launch_attachments_limited";
/// Why a message with more than `limit` files can't go.
pub fn too_many_message(limit: usize) -> String {
    format!("A cloud message takes up to {limit} files. Remove some and send again.")
}
/// Why a message whose files together pass [`MAX_MESSAGE_BYTES`] can't go.
pub const TOO_LARGE_MESSAGE: &str =
    "A cloud message's files can total 200 MB. Remove some and send again.";
/// A commit whose chunks this app's engine no longer holds (it restarted, or
/// the upload sat too long). The sender still has the file and uploads it again.
pub const STAGING_EXPIRED: &str = "Attachment staging expired. Attach the file again.";
/// [`STAGING_EXPIRED`] with only the chunks sent since the restart left.
pub const STAGING_INCOMPLETE: &str = "Attachment has missing chunks.";
/// The same two for a file going to a device's uploads folder.
pub const UPLOAD_EXPIRED: &str = "Unknown or expired upload";
pub const UPLOAD_INCOMPLETE: &str = "Upload is missing a chunk";
/// Whether a commit failed because its chunks are gone, so sending the file
/// again from the start recovers. Released engines answer these same texts.
pub fn staging_missing(error: &str) -> bool {
    [
        STAGING_EXPIRED,
        STAGING_INCOMPLETE,
        UPLOAD_EXPIRED,
        UPLOAD_INCOMPLETE,
    ]
    .iter()
    .any(|known| error.contains(known))
}
pub const CHUNK_BYTES: usize = 512 * 1024;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Asset {
    pub asset_id: String,
    pub mime_type: String,
    pub original_name: String,
    pub size_bytes: usize,
    #[serde(default)]
    pub sha256: String,
}
/// How a stored file is named where a computer's own would be by its path:
/// this, the [`Asset`] itself, and its name.
pub const REF_PREFIX: &str = "cloud-asset://";
/// Version of [`PendingAsset`] launches a server accepts (its context's
/// `launchAttachmentHoldVersion`).
pub const LAUNCH_ATTACHMENT_HOLD_VERSION: u32 = 1;
/// How long a new chat's first turn waits for files still uploading. Past
/// this the turn goes to the computer, which reports the missing file.
pub const PENDING_ASSET_WAIT_MS: i64 = 15 * 60 * 1000;
/// A first-message file declared before its bytes arrive. The server derives
/// its asset id from `upload_id`; the bytes then upload to the new computer's
/// asset storage under the same id.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PendingAsset {
    pub upload_id: String,
    pub mime_type: String,
    pub original_name: String,
    pub size_bytes: usize,
    pub sha256: String,
}
/// The file name a commit records: the last path segment, trimmed.
pub fn committed_name(name: &str) -> &str {
    name.rsplit(['/', '\\']).next().unwrap_or("").trim()
}
/// The type recorded for a file storage has no closer type for.
pub const UNKNOWN_MIME: &str = "application/octet-stream";
/// The MIME type cloud storage records for a file name's extension. Any file
/// can be attached, so unknown extensions are plain bytes.
pub fn mime_for_name(name: &str) -> &'static str {
    match std::path::Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "pdf" => "application/pdf",
        "txt" => "text/plain",
        "md" | "markdown" => "text/markdown",
        "json" => "application/json",
        "zip" => "application/zip",
        _ => UNKNOWN_MIME,
    }
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Chunk {
    pub idempotency_key: String,
    pub upload_id: String,
    pub seq: usize,
    pub bytes: String,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Commit {
    pub idempotency_key: String,
    pub upload_id: String,
    pub mime_type: String,
    pub original_name: String,
    pub size_bytes: usize,
    pub sha256: String,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Download {
    pub asset: Asset,
    /// The file inline (older uploads, or a computer that didn't ask for
    /// links). Empty when `links` carries it.
    #[serde(default)]
    pub bytes: String,
    /// Where to fetch a directly uploaded file from object storage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub links: Option<Links>,
}

// Direct uploads: file bytes go from the uploading app straight to object
// storage and from there straight to the computer. The API server only
// issues short-lived signed links and records metadata; the bytes never pass
// through it or PostgreSQL.
//
// ```text
// app ── DirectStart ──▶ API: asset id, part key, signed PUT links
// app ── sealed parts (PUT, in parallel) ─────────────────▶ object storage
// app ── Commit ───────▶ API: checks every part's size, records the file
// computer ── ?links=1 ▶ API: part key, signed GET links
// computer ◀── sealed parts (GET, in parallel) ─────────── object storage
// ```
//
// Each part is AES-256-GCM sealed under a random per-file key the server
// generates and keeps sealed in its own records, so object storage alone
// never holds readable bytes (the guarantee server-sealed chunks gave).

/// Plaintext bytes per direct part (the last part may be shorter). The same
/// split as [`CHUNK_BYTES`], so an app's chunks map one to one onto parts.
pub const PART_BYTES: usize = CHUNK_BYTES;
/// Bytes sealing adds to a part (the GCM tag).
pub const PART_TAG_BYTES: usize = 16;
/// How long a signed part link stays valid.
pub const LINK_EXPIRES_SECS: u32 = 600;
/// Query flag a computer sends to receive [`Links`] instead of inline bytes.
pub const LINKS_QUERY: &str = "links";

/// Number of parts of a `size`-byte file.
pub fn part_count(size: usize) -> usize {
    size.div_ceil(PART_BYTES)
}
/// Plaintext length of part `seq` of a `size`-byte file.
pub fn part_len(size: usize, seq: usize) -> usize {
    size.saturating_sub(seq * PART_BYTES).min(PART_BYTES)
}

/// Ask for signed links to upload one file's parts.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectStart {
    pub idempotency_key: String,
    pub upload_id: String,
    pub size_bytes: usize,
}
/// The `CloudTaskAsset` action that drops an upload no message took (its
/// chip was removed before Send): the app forgets the bytes it held, and the
/// server deletes the parts from object storage. The file never reaches a
/// computer, so the server refuses to drop one a message already holds.
pub const DISCARD: &str = "UploadDiscard";
/// Body of `POST …/assets/uploads/discard`.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectDiscard {
    pub idempotency_key: String,
    pub upload_id: String,
}
/// One part's signed link.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PartLink {
    pub seq: usize,
    pub url: String,
}
/// Where to PUT a file's sealed parts. Each PUT sends `If-None-Match: *` and
/// exactly the sealed part's length.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectUpload {
    pub asset_id: String,
    /// The file's part key: unpadded base64url of 32 bytes.
    pub key: String,
    pub parts: Vec<PartLink>,
    /// Unix ms after which the links stop working; ask again.
    pub expires_at: i64,
}
/// Where to GET a directly uploaded file's sealed parts.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Links {
    pub key: String,
    pub parts: Vec<PartLink>,
    pub expires_at: i64,
}

/// Sealing for direct parts, shared by the uploader, the server and the
/// computer.
#[cfg(feature = "asset-cipher")]
pub mod cipher {
    use super::{PART_BYTES, PART_TAG_BYTES};
    use aes_gcm::{Aes256Gcm, KeyInit, Nonce, aead::Aead, aead::Payload};
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};

    /// A part key from its wire form.
    pub fn key(encoded: &str) -> Option<[u8; 32]> {
        URL_SAFE_NO_PAD.decode(encoded).ok()?.try_into().ok()
    }
    /// A part key's wire form.
    pub fn encode_key(key: &[u8; 32]) -> String {
        URL_SAFE_NO_PAD.encode(key)
    }
    fn aad(asset: &str, seq: usize, size: usize) -> Vec<u8> {
        format!("zuse-asset-part-v1\n{asset}\n{seq}\n{size}").into_bytes()
    }
    /// Unique per (key, seq); a key seals exactly one file.
    fn nonce(seq: usize) -> [u8; 12] {
        let mut nonce = [0u8; 12];
        nonce[..4].copy_from_slice(b"zap1");
        nonce[4..].copy_from_slice(&(seq as u64).to_be_bytes());
        nonce
    }
    /// Seal part `seq` of `asset`, a file of `size` bytes. Deterministic, so
    /// a resent part is byte-identical to the first send.
    pub fn seal(key: &[u8; 32], asset: &str, seq: usize, size: usize, plain: &[u8]) -> Vec<u8> {
        Aes256Gcm::new(key.into())
            .encrypt(
                Nonce::from_slice(&nonce(seq)),
                Payload {
                    msg: plain,
                    aad: &aad(asset, seq, size),
                },
            )
            .expect("AES-GCM seals any part")
    }
    /// Open a sealed part; `None` when it was altered or belongs elsewhere.
    pub fn open(
        key: &[u8; 32],
        asset: &str,
        seq: usize,
        size: usize,
        sealed: &[u8],
    ) -> Option<Vec<u8>> {
        if sealed.len() < PART_TAG_BYTES || sealed.len() > PART_BYTES + PART_TAG_BYTES {
            return None;
        }
        Aes256Gcm::new(key.into())
            .decrypt(
                Nonce::from_slice(&nonce(seq)),
                Payload {
                    msg: sealed,
                    aad: &aad(asset, seq, size),
                },
            )
            .ok()
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn a_part_opens_only_where_it_was_sealed() {
            let key = [9u8; 32];
            let sealed = super::seal(&key, "asset_a", 1, 600_000, b"hello");
            assert_eq!(sealed.len(), 5 + super::PART_TAG_BYTES);
            assert_eq!(sealed, super::seal(&key, "asset_a", 1, 600_000, b"hello"));
            assert_eq!(
                super::open(&key, "asset_a", 1, 600_000, &sealed).as_deref(),
                Some(&b"hello"[..])
            );
            assert!(super::open(&key, "asset_a", 0, 600_000, &sealed).is_none());
            assert!(super::open(&key, "asset_b", 1, 600_000, &sealed).is_none());
            assert!(super::open(&key, "asset_a", 1, 600_001, &sealed).is_none());
            assert!(super::open(&[8u8; 32], "asset_a", 1, 600_000, &sealed).is_none());
            assert_eq!(super::key(&super::encode_key(&key)), Some(key));
        }
    }
}
pub fn supported_mime(value: &str) -> bool {
    matches!(
        value,
        "image/png"
            | "image/jpeg"
            | "image/gif"
            | "image/webp"
            | "image/avif"
            | "application/pdf"
            | "text/plain"
            | "text/markdown"
            | "application/json"
            | "application/zip"
            | UNKNOWN_MIME
    )
}

#[cfg(test)]
mod mime_tests {
    use super::*;
    #[test]
    fn every_file_name_has_a_type_storage_accepts() {
        for (name, mime) in [
            ("Photo.JPG", "image/jpeg"),
            ("report.pdf", "application/pdf"),
            ("budget.xlsx", UNKNOWN_MIME),
            ("data.csv", UNKNOWN_MIME),
            ("main.rs", UNKNOWN_MIME),
            ("Makefile", UNKNOWN_MIME),
            (".env", UNKNOWN_MIME),
        ] {
            assert_eq!(mime_for_name(name), mime, "{name}");
            assert!(supported_mime(mime), "{name}");
        }
        // Types a browser would run are never recorded.
        assert!(!supported_mime("text/html"));
        assert!(!supported_mime("image/svg+xml"));
    }
}
