//! Moving a cloud chat to a connected device (`zuse_protocol::cloud_handoff`).
//! This server records metadata and signs links only. Checkpoint bytes go from
//! the computer straight to object storage and from there straight to the
//! destination device; they never pass through this process or PostgreSQL.
//!
//! The record is the fence: while a handoff of a chat is unfinished, or once
//! it completed, no new command for that chat is admitted (interrupts still
//! are). Exactly one destination can claim the uploaded checkpoint.
use super::*;
use crate::access::Access;
use futures::{StreamExt as _, TryStreamExt as _};
use zuse_protocol::cloud_handoff::{self as wire, State};

pub const MIGRATION: &str = include_str!("../../migrations/0064_chat_handoffs.sql");
const SCHEMA: &str = "SELECT to_regclass('zuse_rust_chat_handoffs') IS NOT NULL";
const ACTIVE: &str = "('preparing','uploading','uploaded','restoring')";
const SWEEP_BATCH: i64 = 50;

fn invalid() -> ApiError {
    ApiError::bad_request("invalid_cloud_handoff")
}
fn failed() -> ApiError {
    ApiError::unavailable("cloud_handoff_unavailable")
}
fn conflict() -> ApiError {
    ApiError::conflict(wire::STATE_CONFLICT)
}
fn valid_id(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':' | b'.'))
}
fn hex(value: &str, len: usize) -> bool {
    value.len() == len && value.bytes().all(|b| b.is_ascii_hexdigit())
}
fn prefix(workspace: &str, handoff: &str) -> String {
    format!("workspaces/{workspace}/handoffs/{handoff}/")
}
fn part_key(workspace: &str, handoff: &str, seq: u64) -> String {
    format!("{}{seq}.part", prefix(workspace, handoff))
}
fn key_context(owner: &str, workspace: &str, handoff: &str) -> String {
    format!("handoff\n{owner}\n{workspace}\n{handoff}\nupload-key")
}
fn valid_source(source: &wire::Source) -> bool {
    let oid = |v: &str| hex(v, 40) || hex(v, 64);
    oid(&source.head)
        && oid(&source.head_tree)
        && oid(&source.worktree_tree)
        && source.base.as_deref().is_none_or(oid)
        && source
            .branch
            .as_deref()
            .is_none_or(|b| !b.is_empty() && b.len() <= 255 && !b.chars().any(char::is_control))
}

fn record(row: &Value) -> Result<wire::Handoff, ApiError> {
    let text = |key: &str| row[key].as_str().map(str::to_owned);
    Ok(wire::Handoff {
        handoff_id: text("handoff_id").ok_or_else(failed)?,
        workspace_id: text("workspace_id").ok_or_else(failed)?,
        session_id: text("session_id").ok_or_else(failed)?,
        destination_device_id: text("destination_device_id").ok_or_else(failed)?,
        destination_name: text("destination_name").ok_or_else(failed)?,
        state: row["state"]
            .as_str()
            .and_then(State::parse)
            .ok_or_else(failed)?,
        size_bytes: row["size_bytes"].as_u64(),
        sha256: text("sha256"),
        source: serde_json::from_value(row["source"].clone()).ok().flatten(),
        local_chat_id: text("local_chat_id"),
        error: text("error"),
        paused: row["paused"].as_bool().unwrap_or(false),
        created_at: row["created_at"].as_i64().unwrap_or(0),
        updated_at: row["updated_at"].as_i64().unwrap_or(0),
    })
}

/// Why a chat may not take new commands: `None` when no handoff holds it.
pub(crate) async fn fence_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace: &str,
    session: &str,
    now: i64,
) -> Result<Option<&'static str>, ApiError> {
    if !crate::db::schema::present_in(&mut **tx, SCHEMA).await? {
        return Ok(None);
    }
    let state: Option<String> = sqlx::query_scalar(&format!("SELECT state FROM zuse_rust_chat_handoffs WHERE workspace_id=$1 AND session_id=$2 AND (state='completed' OR (state IN {ACTIVE} AND deadline_at>$3)) ORDER BY (state='completed') DESC LIMIT 1")).bind(workspace).bind(session).bind(now).fetch_optional(&mut **tx).await?;
    Ok(state.map(|state| {
        if state == "completed" {
            wire::CHAT_MOVED
        } else {
            wire::IN_PROGRESS
        }
    }))
}

impl RuntimeControl {
    async fn handoff_schema(&self) -> Result<(), ApiError> {
        if !crate::db::schema::present(&self.pool, SCHEMA).await? {
            return Err(ApiError::unavailable("cloud_handoff_schema_required"));
        }
        Ok(())
    }

    fn handoff_key(
        &self,
        owner: &str,
        workspace: &str,
        handoff: &str,
        sealed: &str,
    ) -> Result<String, ApiError> {
        let plain = self
            .master
            .open_api(&key_context(owner, workspace, handoff), sealed)
            .map_err(|_| failed())?;
        String::from_utf8(plain.to_vec()).map_err(|_| failed())
    }

    fn handoff_links(&self, row: &Value, put: bool, now: i64) -> Result<wire::Links, ApiError> {
        let objects = self.transcript_objects.as_ref().ok_or_else(failed)?;
        let handoff = row["handoff_id"].as_str().ok_or_else(failed)?;
        let workspace = row["workspace_id"].as_str().ok_or_else(failed)?;
        let owner = row["owner_id"].as_str().ok_or_else(failed)?;
        let size = row["size_bytes"].as_u64().ok_or_else(failed)?;
        let sha256 = row["sha256"].as_str().ok_or_else(failed)?.to_owned();
        let key = self.handoff_key(
            owner,
            workspace,
            handoff,
            row["upload_key"].as_str().ok_or_else(failed)?,
        )?;
        let parts = (0..wire::part_count(size))
            .map(|seq| {
                let request = if put {
                    crate::objects::Presign::Put {
                        length: (wire::part_len(size, seq) + wire::PART_TAG_BYTES) as usize,
                    }
                } else {
                    crate::objects::Presign::Get
                };
                Ok(wire::PartLink {
                    seq,
                    url: objects.presign(request, &part_key(workspace, handoff, seq), now)?,
                })
            })
            .collect::<Result<Vec<_>, ApiError>>()?;
        Ok(wire::Links {
            handoff_id: handoff.into(),
            key,
            size_bytes: size,
            sha256,
            part_bytes: wire::PART_BYTES,
            parts,
            expires_at: now + i64::from(wire::LINK_EXPIRES_SECS) * 1000,
        })
    }

    /// Begin moving `session` on computer `id` to a device. Refuses when the
    /// runtime cannot export a checkpoint, when another chat on the computer
    /// is running (it is paused at the end), and when messages are queued.
    pub async fn handoff_create(
        &self,
        id: &str,
        access: &Access,
        request: wire::Create,
        now: i64,
    ) -> Result<wire::Handoff, ApiError> {
        if !valid_id(&request.session_id, 200)
            || !valid_id(&request.destination_device_id, 200)
            || request.idempotency_key.is_empty()
            || request.idempotency_key.len() > 200
            || request.destination_name.trim().is_empty()
            || request.destination_name.len() > 200
            || request.destination_name.chars().any(char::is_control)
        {
            return Err(invalid());
        }
        self.handoff_schema().await?;
        self.transcript_objects.as_ref().ok_or_else(failed)?;
        let early = self.workspace_asset_authorize(id, access, true).await?;
        let fence = super::mailbox::destruction_fence(&early);
        let digest = self.master.digest_api(
            &format!("chat-handoff:{}", access.owner_id),
            &request.idempotency_key,
        );
        let mut tx = self.pool.begin().await?;
        let row = self
            .workspace_asset_locked(id, access, fence, &mut tx)
            .await?;
        let existing: Option<Value> = sqlx::query_scalar("SELECT to_jsonb(h) FROM zuse_rust_chat_handoffs h WHERE owner_id=$1 AND idempotency_digest=$2").bind(&access.owner_id).bind(&digest).fetch_optional(&mut *tx).await?;
        if let Some(existing) = existing {
            if existing["workspace_id"] != id
                || existing["session_id"] != request.session_id.as_str()
                || existing["destination_device_id"] != request.destination_device_id.as_str()
            {
                return Err(ApiError::conflict("cloud_handoff_idempotency_conflict"));
            }
            return record(&existing);
        }
        if !runtime_capable(&row, wire::CAPABILITY) {
            return Err(ApiError::conflict(wire::RUNTIME_UPDATE_REQUIRED));
        }
        let session_active: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_sessions WHERE workspace_id=$1 AND session_id=$2 AND state='active')").bind(id).bind(&request.session_id).fetch_one(&mut *tx).await?;
        if !session_active {
            return Err(ApiError::not_found("cloud_task_session_not_found"));
        }
        if let Some(code) = fence_tx(&mut tx, id, &request.session_id, now).await? {
            return Err(ApiError::conflict(code));
        }
        let others: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND session_id<>$2 AND state IN ('queued','starting','running','waiting-input'))").bind(id).bind(&request.session_id).fetch_one(&mut *tx).await?;
        if others {
            return Err(ApiError::conflict(wire::OTHER_CHAT_RUNNING));
        }
        let queued: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND session_id=$2 AND state='queued')").bind(id).bind(&request.session_id).fetch_one(&mut *tx).await?;
        if queued {
            return Err(ApiError::conflict("cloud_handoff_messages_queued"));
        }
        let handoff = format!("handoff_{}", uuid::Uuid::new_v4().simple());
        let mut key = zeroize::Zeroizing::new([0u8; 32]);
        aes_gcm::aead::rand_core::RngCore::fill_bytes(&mut aes_gcm::aead::OsRng, key.as_mut());
        let sealed = self
            .master
            .seal_api(
                &key_context(&access.owner_id, id, &handoff),
                &zuse_protocol::cloud_assets::cipher::encode_key(&key),
            )
            .map_err(|_| failed())?;
        let created: Value = sqlx::query_scalar("INSERT INTO zuse_rust_chat_handoffs(handoff_id,owner_id,actor_id,workspace_id,session_id,idempotency_digest,destination_device_id,destination_name,state,upload_key,created_at,updated_at,deadline_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,'preparing',$9,$10,$10,$11) RETURNING to_jsonb(zuse_rust_chat_handoffs)")
            .bind(&handoff).bind(&access.owner_id).bind(&access.actor.account_id).bind(id).bind(&request.session_id).bind(&digest).bind(&request.destination_device_id).bind(request.destination_name.trim()).bind(&sealed).bind(now).bind(now + wire::DEADLINE_MS)
            .fetch_one(&mut *tx).await?;
        tx.commit().await?;
        record(&created)
    }

    async fn handoff_row(&self, handoff: &str, access: &Access) -> Result<Value, ApiError> {
        if !valid_id(handoff, 100) || !handoff.starts_with("handoff_") {
            return Err(ApiError::not_found(wire::NOT_FOUND));
        }
        self.handoff_schema().await?;
        let row: Value = sqlx::query_scalar(
            "SELECT to_jsonb(h) FROM zuse_rust_chat_handoffs h WHERE handoff_id=$1 AND owner_id=$2",
        )
        .bind(handoff)
        .bind(&access.owner_id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| ApiError::not_found(wire::NOT_FOUND))?;
        // Membership and sharing still hold for the computer it came from.
        self.workspace_asset_authorize(
            row["workspace_id"].as_str().ok_or_else(failed)?,
            access,
            true,
        )
        .await?;
        Ok(row)
    }

    pub async fn handoff_get(
        &self,
        handoff: &str,
        access: &Access,
    ) -> Result<wire::Handoff, ApiError> {
        record(&self.handoff_row(handoff, access).await?)
    }

    /// The newest handoff of a chat, for "Moved to <device>".
    pub async fn handoff_latest(
        &self,
        id: &str,
        session: &str,
        access: &Access,
    ) -> Result<Option<wire::Handoff>, ApiError> {
        if !valid_id(session, 200) {
            return Err(invalid());
        }
        if !crate::db::schema::present(&self.pool, SCHEMA).await? {
            return Ok(None);
        }
        self.workspace_asset_authorize(id, access, false).await?;
        let row: Option<Value> = sqlx::query_scalar("SELECT to_jsonb(h) FROM zuse_rust_chat_handoffs h WHERE workspace_id=$1 AND session_id=$2 AND owner_id=$3 ORDER BY created_at DESC LIMIT 1").bind(id).bind(session).bind(&access.owner_id).fetch_optional(&self.pool).await?;
        row.as_ref().map(record).transpose()
    }

    /// The destination takes the uploaded checkpoint. Exactly one claim wins;
    /// repeating it from the same device returns fresh links.
    pub async fn handoff_claim(
        &self,
        handoff: &str,
        access: &Access,
        request: wire::Claim,
        now: i64,
    ) -> Result<wire::Claimed, ApiError> {
        let row = self.handoff_row(handoff, access).await?;
        if row["destination_device_id"] != request.destination_device_id.as_str() {
            return Err(ApiError::forbidden("cloud_handoff_other_device"));
        }
        let claimed: Option<Value> = sqlx::query_scalar("UPDATE zuse_rust_chat_handoffs SET state='restoring',updated_at=$3,deadline_at=$4 WHERE handoff_id=$1 AND owner_id=$2 AND (state='uploaded' OR state='restoring') AND deadline_at>$3 RETURNING to_jsonb(zuse_rust_chat_handoffs)").bind(handoff).bind(&access.owner_id).bind(now).bind(now + wire::DEADLINE_MS).fetch_optional(&self.pool).await?;
        let Some(claimed) = claimed else {
            return Err(match row["state"].as_str() {
                Some("preparing" | "uploading") => ApiError::conflict(wire::INCOMPLETE),
                _ => conflict(),
            });
        };
        Ok(wire::Claimed {
            links: self.handoff_links(&claimed, false, now)?,
            handoff: record(&claimed)?,
        })
    }

    /// The destination restored the chat. The cloud chat becomes "Moved to
    /// <device>", and the computer is paused with its disk kept unless
    /// another chat on it is running.
    pub async fn handoff_complete(
        &self,
        handoff: &str,
        access: &Access,
        request: wire::Complete,
        now: i64,
    ) -> Result<wire::Handoff, ApiError> {
        if !valid_id(&request.local_chat_id, 200) {
            return Err(invalid());
        }
        let row = self.handoff_row(handoff, access).await?;
        if row["destination_device_id"] != request.destination_device_id.as_str() {
            return Err(ApiError::forbidden("cloud_handoff_other_device"));
        }
        if row["state"] == "completed" {
            if row["local_chat_id"] != request.local_chat_id.as_str() {
                return Err(conflict());
            }
            return record(&row);
        }
        let completed: Option<Value> = sqlx::query_scalar("UPDATE zuse_rust_chat_handoffs SET state='completed',local_chat_id=$3,updated_at=$4,checkpoint_expires_at=$5 WHERE handoff_id=$1 AND owner_id=$2 AND state='restoring' RETURNING to_jsonb(zuse_rust_chat_handoffs)").bind(handoff).bind(&access.owner_id).bind(&request.local_chat_id).bind(now).bind(now + wire::RESTORED_TTL_MS).fetch_optional(&self.pool).await?;
        let completed = completed.ok_or_else(conflict)?;
        let workspace = completed["workspace_id"].as_str().ok_or_else(failed)?;
        let session = completed["session_id"].as_str().ok_or_else(failed)?;
        let others: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND session_id<>$2 AND state IN ('queued','starting','running','waiting-input'))").bind(workspace).bind(session).fetch_one(&self.pool).await?;
        if others {
            return record(&completed);
        }
        match self
            .lifecycle_action(
                workspace,
                access,
                zuse_protocol::cloud_lifecycle::Action::Pause,
                Some(&format!("{handoff}:pause")),
                now,
            )
            .await
        {
            Ok(_) => {
                let paused: Value = sqlx::query_scalar("UPDATE zuse_rust_chat_handoffs SET paused=true WHERE handoff_id=$1 RETURNING to_jsonb(zuse_rust_chat_handoffs)").bind(handoff).fetch_one(&self.pool).await?;
                record(&paused)
            }
            Err(error) => {
                // The chat moved either way; idle sleep still stops the computer.
                tracing::warn!(code = error.code, "Pause after handoff deferred");
                record(&completed)
            }
        }
    }

    /// The destination gave up. The chat stays on the computer.
    pub async fn handoff_fail(
        &self,
        handoff: &str,
        access: &Access,
        request: wire::Fail,
        now: i64,
    ) -> Result<wire::Handoff, ApiError> {
        self.handoff_row(handoff, access).await?;
        self.handoff_fail_row(handoff, &request.reason, now).await
    }

    async fn handoff_fail_row(
        &self,
        handoff: &str,
        reason: &str,
        now: i64,
    ) -> Result<wire::Handoff, ApiError> {
        let reason: String = reason
            .chars()
            .filter(|c| !c.is_control())
            .take(300)
            .collect();
        let failed_row: Option<Value> = sqlx::query_scalar(&format!("UPDATE zuse_rust_chat_handoffs SET state='failed',error=$2,updated_at=$3,checkpoint_expires_at=$4 WHERE handoff_id=$1 AND state IN {ACTIVE} RETURNING to_jsonb(zuse_rust_chat_handoffs)")).bind(handoff).bind(&reason).bind(now).bind(now + wire::FAILED_TTL_MS).fetch_optional(&self.pool).await?;
        match failed_row {
            Some(row) => record(&row),
            None => {
                let row: Value = sqlx::query_scalar(
                    "SELECT to_jsonb(h) FROM zuse_rust_chat_handoffs h WHERE handoff_id=$1",
                )
                .bind(handoff)
                .fetch_one(&self.pool)
                .await?;
                if row["state"] == "failed" {
                    record(&row)
                } else {
                    Err(conflict())
                }
            }
        }
    }

    async fn runtime_handoff_row(
        &self,
        workspace: &str,
        credential: &str,
        handoff: &str,
        now: i64,
    ) -> Result<Value, ApiError> {
        if !valid_id(handoff, 100) || !handoff.starts_with("handoff_") {
            return Err(ApiError::not_found(wire::NOT_FOUND));
        }
        self.handoff_schema().await?;
        let mut tx = self.pool.begin().await?;
        let (row, _, _) =
            locked_workspace_with(&mut tx, workspace, WorkspaceLock::Artifact).await?;
        super::mailbox::runtime_auth(&row, credential, now)?;
        let handoff: Value = sqlx::query_scalar("SELECT to_jsonb(h) FROM zuse_rust_chat_handoffs h WHERE handoff_id=$1 AND workspace_id=$2 AND owner_id=$3").bind(handoff).bind(workspace).bind(required(&row, "account_id")?).fetch_optional(&mut *tx).await?.ok_or_else(|| ApiError::not_found(wire::NOT_FOUND))?;
        tx.commit().await?;
        Ok(handoff)
    }

    /// The computer's signed PUT links for its checkpoint parts.
    pub async fn runtime_handoff_upload(
        &self,
        workspace: &str,
        credential: &str,
        handoff: &str,
        request: wire::UploadStart,
        now: i64,
    ) -> Result<wire::Links, ApiError> {
        if request.size_bytes == 0 || !hex(&request.sha256, 64) || !valid_source(&request.source) {
            return Err(invalid());
        }
        if request.size_bytes > wire::MAX_BYTES {
            return Err(ApiError::bad_request(wire::TOO_LARGE));
        }
        let row = self
            .runtime_handoff_row(workspace, credential, handoff, now)
            .await?;
        let sha256 = request.sha256.to_ascii_lowercase();
        let source = serde_json::to_value(&request.source).map_err(|_| invalid())?;
        let started: Option<Value> = sqlx::query_scalar("UPDATE zuse_rust_chat_handoffs SET state='uploading',size_bytes=$2,sha256=$3,source=$4,updated_at=$5 WHERE handoff_id=$1 AND deadline_at>$5 AND (state='preparing' OR (state='uploading' AND size_bytes=$2 AND sha256=$3)) RETURNING to_jsonb(zuse_rust_chat_handoffs)").bind(handoff).bind(request.size_bytes as i64).bind(&sha256).bind(source).bind(now).fetch_optional(&self.pool).await?;
        let started = started.ok_or_else(|| match row["state"].as_str() {
            Some("uploading") => ApiError::conflict("cloud_handoff_checkpoint_changed"),
            _ => conflict(),
        })?;
        self.handoff_links(&started, true, now)
    }

    /// Every part is in object storage at its sealed size: the destination may
    /// claim it. The bytes themselves are checked by the destination (part
    /// seals and the checkpoint's SHA-256).
    pub async fn runtime_handoff_commit(
        &self,
        workspace: &str,
        credential: &str,
        handoff: &str,
        now: i64,
    ) -> Result<wire::Handoff, ApiError> {
        let row = self
            .runtime_handoff_row(workspace, credential, handoff, now)
            .await?;
        match row["state"].as_str() {
            Some("uploading") => {}
            Some("uploaded" | "restoring" | "completed") => return record(&row),
            _ => return Err(conflict()),
        }
        let objects = self.transcript_objects.as_ref().ok_or_else(failed)?;
        let size = row["size_bytes"].as_u64().ok_or_else(failed)?;
        futures::stream::iter(0..wire::part_count(size))
            .map(|seq| {
                let key = part_key(workspace, handoff, seq);
                async move {
                    if objects.size(&key).await?
                        != Some(wire::part_len(size, seq) + wire::PART_TAG_BYTES)
                    {
                        return Err(ApiError::conflict(wire::INCOMPLETE));
                    }
                    Ok(())
                }
            })
            .buffer_unordered(16)
            .try_collect::<Vec<()>>()
            .await?;
        let uploaded: Option<Value> = sqlx::query_scalar("UPDATE zuse_rust_chat_handoffs SET state='uploaded',updated_at=$2 WHERE handoff_id=$1 AND state='uploading' AND deadline_at>$2 RETURNING to_jsonb(zuse_rust_chat_handoffs)").bind(handoff).bind(now).fetch_optional(&self.pool).await?;
        record(&uploaded.ok_or_else(conflict)?)
    }

    /// The computer could not export (a merge in progress, too large, …).
    pub async fn runtime_handoff_fail(
        &self,
        workspace: &str,
        credential: &str,
        handoff: &str,
        request: wire::Fail,
        now: i64,
    ) -> Result<wire::Handoff, ApiError> {
        self.runtime_handoff_row(workspace, credential, handoff, now)
            .await?;
        self.handoff_fail_row(handoff, &request.reason, now).await
    }

    /// One bounded pass: fail handoffs past their deadline, and delete
    /// checkpoint parts past their expiry. True when any work was found.
    pub async fn sweep_handoffs_once(&self, now: i64) -> Result<bool, ApiError> {
        if !crate::db::schema::present(&self.pool, SCHEMA).await? {
            return Ok(false);
        }
        let expired = sqlx::query(&format!("UPDATE zuse_rust_chat_handoffs SET state='failed',error='The handoff did not finish in time.',updated_at=$1,checkpoint_expires_at=$1 WHERE handoff_id IN (SELECT handoff_id FROM zuse_rust_chat_handoffs WHERE state IN {ACTIVE} AND deadline_at<=$1 LIMIT $2)")).bind(now).bind(SWEEP_BATCH).execute(&self.pool).await?.rows_affected();
        let due: Vec<(String, String)> = sqlx::query_as("SELECT workspace_id,handoff_id FROM zuse_rust_chat_handoffs WHERE checkpoint_deleted_at IS NULL AND checkpoint_expires_at IS NOT NULL AND checkpoint_expires_at<=$1 ORDER BY checkpoint_expires_at LIMIT $2").bind(now).bind(SWEEP_BATCH).fetch_all(&self.pool).await?;
        let Some(objects) = self.transcript_objects.as_ref() else {
            return Ok(expired > 0);
        };
        let worked = expired > 0 || !due.is_empty();
        for (workspace, handoff) in due {
            objects.purge_prefix(&prefix(&workspace, &handoff)).await?;
            sqlx::query(
                "UPDATE zuse_rust_chat_handoffs SET checkpoint_deleted_at=$2 WHERE handoff_id=$1",
            )
            .bind(&handoff)
            .bind(now)
            .execute(&self.pool)
            .await?;
        }
        Ok(worked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_keys_stay_inside_the_workspace() {
        assert_eq!(
            part_key("ws", "handoff_x", 3),
            "workspaces/ws/handoffs/handoff_x/3.part"
        );
        assert!(part_key("ws", "handoff_x", 0).starts_with(&prefix("ws", "handoff_x")));
    }

    #[test]
    fn sources_must_be_object_ids() {
        let oid = "a".repeat(40);
        let mut source = wire::Source {
            head: oid.clone(),
            head_tree: oid.clone(),
            worktree_tree: oid.clone(),
            base: None,
            branch: Some("feature".into()),
        };
        assert!(valid_source(&source));
        source.base = Some("main".into());
        assert!(!valid_source(&source));
        source.base = None;
        source.branch = Some("bad\nname".into());
        assert!(!valid_source(&source));
    }
}
