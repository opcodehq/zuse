//! Engine-free encrypted read projections. These values never admit commands or replace engine storage.
#[cfg(not(target_arch = "wasm32"))]
mod cache;
#[cfg(not(target_arch = "wasm32"))]
pub mod protected_metadata;
#[cfg(not(target_arch = "wasm32"))]
mod secure_cache;
use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use anyhow::{Result, ensure};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use rand::{RngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use zuse_model::{TranscriptBaseline, TranscriptFrame};

pub const FORMAT: &str = "zuse-rust-transcript-v1";
pub const HEAD_LIMIT: usize = 1024 * 1024;
pub const PAGE_LIMIT: usize = 4 * 1024 * 1024;
pub const PLAIN_LIMIT: usize = 32 * 1024 * 1024;
pub use zuse_model::cloud::{Cursor, Head, Page};
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Upload {
    pub session_id: String,
    pub cursor: Cursor,
    pub ciphertext: String,
    pub ciphertext_sha256: String,
    pub before_sequence: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload_format: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preserved_prefix_cursor: Option<Cursor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preserved_prefix_count: Option<i64>,
}
/// Does not implement Debug or Serialize, and owns a zeroized copy of the workspace key.
pub struct TranscriptKey(zeroize::Zeroizing<Vec<u8>>);
#[derive(Serialize, Deserialize)]
struct Envelope {
    version: u32,
    compression: String,
    iv: String,
    ciphertext: String,
}
pub fn digest(bytes: &[u8]) -> String {
    B64.encode(Sha256::digest(bytes))
}
fn aad(workspace: &str, session: &str, cursor: &Cursor, page: Option<i64>) -> Vec<u8> {
    format!(
        "zuse-cloud-transcript-v1\n{workspace}\n{session}\n{}\n{}\n1\n{}",
        cursor.epoch,
        cursor.version,
        page.map(|n| format!("page:{n}"))
            .unwrap_or_else(|| "head".into())
    )
    .into_bytes()
}
impl TranscriptKey {
    pub fn parse(encoded: &str) -> Result<Self> {
        let bytes = zeroize::Zeroizing::new(B64.decode(encoded)?);
        ensure!(bytes.len() == 32, "invalid_transcript_key");
        Ok(Self(bytes))
    }
    pub fn seal(
        &self,
        workspace: &str,
        session: &str,
        cursor: &Cursor,
        page: Option<i64>,
        value: &impl Serialize,
    ) -> Result<Upload> {
        let bytes = serde_json::to_vec(value)?;
        ensure!(
            bytes.len() <= PLAIN_LIMIT,
            "transcript_projection_too_large"
        );
        let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
        gzip.write_all(&bytes)?;
        let compressed = gzip.finish()?;
        let mut iv = [0; 12];
        OsRng.fill_bytes(&mut iv);
        let ciphertext = Aes256Gcm::new_from_slice(&self.0)
            .map_err(|_| anyhow::anyhow!("invalid_transcript_key"))?
            .encrypt(
                Nonce::from_slice(&iv),
                Payload {
                    msg: &compressed,
                    aad: &aad(workspace, session, cursor, page),
                },
            )
            .map_err(|_| anyhow::anyhow!("transcript_encryption_failed"))?;
        let ciphertext = serde_json::to_string(&Envelope {
            version: 1,
            compression: "gzip".into(),
            iv: B64.encode(iv),
            ciphertext: B64.encode(ciphertext),
        })?;
        ensure!(
            ciphertext.len()
                <= if page.is_some() {
                    PAGE_LIMIT
                } else {
                    HEAD_LIMIT
                },
            "transcript_projection_too_large"
        );
        Ok(Upload {
            session_id: session.into(),
            cursor: cursor.clone(),
            ciphertext_sha256: digest(ciphertext.as_bytes()),
            ciphertext,
            before_sequence: page,
            payload_format: Some(FORMAT.into()),
            preserved_prefix_cursor: None,
            preserved_prefix_count: None,
        })
    }
    pub fn open<T: serde::de::DeserializeOwned>(
        &self,
        workspace: &str,
        session: &str,
        cursor: &Cursor,
        page: Option<i64>,
        ciphertext: &str,
    ) -> Result<T> {
        ensure!(
            ciphertext.len()
                <= if page.is_some() {
                    PAGE_LIMIT
                } else {
                    HEAD_LIMIT
                },
            "transcript_projection_too_large"
        );
        let env: Envelope = serde_json::from_str(ciphertext)?;
        ensure!(
            env.version == 1 && env.compression == "gzip",
            "unsupported_transcript_ciphertext"
        );
        let iv = B64.decode(env.iv)?;
        ensure!(iv.len() == 12, "invalid_transcript_nonce");
        let bytes = B64.decode(env.ciphertext)?;
        let plain = Aes256Gcm::new_from_slice(&self.0)
            .map_err(|_| anyhow::anyhow!("invalid_transcript_key"))?
            .decrypt(
                Nonce::from_slice(&iv),
                Payload {
                    msg: &bytes,
                    aad: &aad(workspace, session, cursor, page),
                },
            )
            .map_err(|_| anyhow::anyhow!("transcript_authentication_failed"))?;
        let mut decoded = Vec::new();
        GzDecoder::new(plain.as_slice())
            .take((PLAIN_LIMIT + 1) as u64)
            .read_to_end(&mut decoded)?;
        ensure!(
            decoded.len() <= PLAIN_LIMIT,
            "transcript_projection_too_large"
        );
        Ok(serde_json::from_slice(&decoded)?)
    }
}
/// Retain complete native message/part types rather than translating or dropping tool state.
pub fn encode(mut head: Head, key: &TranscriptKey) -> Result<Vec<Upload>> {
    let TranscriptFrame::Reset { reset: entries } = &head.transcript.frame else {
        anyhow::bail!("projection_requires_full_snapshot")
    };
    let all = entries.clone();
    let mut count = all.len().min(64);
    let upload = loop {
        let start = all.len() - count;
        head.transcript.frame = TranscriptFrame::Reset {
            reset: all[start..].to_vec().into(),
        };
        head.transcript.replay_baseline = Some(TranscriptBaseline::capture(&all[start..]));
        head.older_message_sequence = (start > 0).then_some(start as i64);
        match key.seal(
            &head.workspace_id,
            &head.session_id,
            &head.cursor,
            None,
            &head,
        ) {
            Ok(upload) => break upload,
            Err(_) if count > 0 => count /= 2,
            Err(e) => return Err(e),
        }
    };
    let mut uploads = vec![upload];
    let mut end = all.len() - count;
    while end > 0 {
        let mut count = end.min(64);
        loop {
            let start = end - count;
            let page = Page {
                schema_version: 1,
                payload_format: FORMAT.into(),
                workspace_id: head.workspace_id.clone(),
                session_id: head.session_id.clone(),
                runtime_generation: head.runtime_generation,
                cursor: head.cursor.clone(),
                before_sequence: end as i64,
                entries: all[start..end].to_vec(),
                older_message_sequence: (start > 0).then_some(start as i64),
            };
            match key.seal(
                &head.workspace_id,
                &head.session_id,
                &head.cursor,
                Some(end as i64),
                &page,
            ) {
                Ok(upload) => {
                    uploads.push(upload);
                    end = start;
                    break;
                }
                Err(_) if count > 1 => count /= 2,
                Err(e) => return Err(e),
            }
        }
    }
    Ok(uploads)
}
pub mod reader;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_original_node_ciphertext_and_rejects_changed_scope_and_digest() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../cloud/tests/fixtures/transcript-crypto.json"
        ))
        .unwrap();
        let key = TranscriptKey::parse(fixture["transcriptKey"].as_str().unwrap()).unwrap();
        let upload: Upload = serde_json::from_value(fixture["head2"].clone()).unwrap();
        let value: serde_json::Value = key
            .open(
                "ws-bob",
                "session-bob",
                &upload.cursor,
                None,
                &upload.ciphertext,
            )
            .unwrap();
        assert_eq!(
            value["projection"]["messages"][0]["content"]["text"],
            "Latest preserved user text"
        );
        assert!(
            key.open::<serde_json::Value>(
                "other-workspace",
                "session-bob",
                &upload.cursor,
                None,
                &upload.ciphertext
            )
            .is_err()
        );
        assert!(
            key.open::<serde_json::Value>(
                "ws-bob",
                "session-bob",
                &upload.cursor,
                Some(10),
                &upload.ciphertext
            )
            .is_err()
        );
    }

    #[test]
    fn default_gzip_improves_projection_compression_and_prefix_fields_are_optional() {
        let key = TranscriptKey::parse(&B64.encode([7u8; 32])).unwrap();
        let entries: Vec<serde_json::Value> = (0..40)
            .map(|n| {
                serde_json::json!({
                    "id": format!("msg-{n}"),
                    "role": if n % 2 == 0 { "user" } else { "assistant" },
                    "createdAt": 1_700_000_000_000i64 + n,
                    "deviceId": "cloud-runtime",
                    "parts": [
                        {
                            "kind": "text",
                            "id": format!("part-{n}"),
                            "text": format!("Checking cloud workspace transcript projection turn {n} across multiple repeated status updates and tool calls.")
                        },
                        {
                            "kind": "tool",
                            "id": format!("tool-{n}"),
                            "call": {"kind": "exec", "command": "cargo test --offline -p zuse-cloud-projection"},
                            "resolved": true,
                            "outputRef": format!("sess/out-{n}")
                        }
                    ]
                })
            })
            .collect();
        let plain = serde_json::to_vec(&entries).unwrap();
        let mut fast = GzEncoder::new(Vec::new(), Compression::fast());
        fast.write_all(&plain).unwrap();
        let fast_gz = fast.finish().unwrap();
        let mut def = GzEncoder::new(Vec::new(), Compression::default());
        def.write_all(&plain).unwrap();
        let def_gz = def.finish().unwrap();
        let saved = 100.0 * (1.0 - def_gz.len() as f64 / fast_gz.len() as f64);
        println!(
            "MEASURED_PR7_GZIP plain={} fast={} default={} saved={:.1}%",
            plain.len(),
            fast_gz.len(),
            def_gz.len(),
            saved
        );
        assert!(def_gz.len() <= fast_gz.len());

        let head: Head = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1,
            "payloadFormat": FORMAT,
            "workspaceId": "ws-1",
            "sessionId": "s-1",
            "runtimeGeneration": 1,
            "cursor": {"epoch": "e1", "version": 2},
            "chat": {
                "id": "s-1",
                "deviceId": "d-1",
                "title": "Test",
                "archived": false,
                "cwd": "/repo",
                "branch": "main",
                "checkoutId": null,
                "config": null,
                "lastMessagePreview": null,
                "lastMessageAt": null,
                "createdAt": "2026-10-30T00:00:00Z"
            },
            "conversations": [],
            "transcript": {"reset": entries},
            "queue": [],
            "queuePaused": false,
            "olderMessageSequence": null
        }))
        .unwrap();
        let mut upload = encode(head, &key).unwrap().remove(0);
        let without_prefix = serde_json::to_string(&upload).unwrap();
        assert!(!without_prefix.contains("preservedPrefixCursor"));
        assert!(!without_prefix.contains("preservedPrefixCount"));
        upload.preserved_prefix_cursor = Some(Cursor {
            epoch: "e1".into(),
            version: 1,
        });
        upload.preserved_prefix_count = Some(64);
        let with_prefix: Upload =
            serde_json::from_str(&serde_json::to_string(&upload).unwrap()).unwrap();
        assert_eq!(with_prefix.preserved_prefix_count, Some(64));
        assert_eq!(
            with_prefix
                .preserved_prefix_cursor
                .as_ref()
                .unwrap()
                .version,
            1
        );
    }
}
