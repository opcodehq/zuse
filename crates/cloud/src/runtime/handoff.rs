//! Moving a cloud chat to a connected device (`zuse_protocol::cloud_handoff`).
//! This server records metadata and signs links only. Checkpoint bytes go from
//! the computer straight to object storage and from there straight to the
//! destination device; they never pass through this process or PostgreSQL.
//!
//! The record is the fence: while a handoff of a chat is unfinished, or once
//! it completed, no new command for that chat is admitted (interrupts still
//! are). Exactly one destination can claim the uploaded checkpoint.
//!
//! A device's chat moving to a computer ([`wire::Direction::ToCloud`]) is the
//! mirror: the device uploads, the computer claims and completes, and the
//! chat on the computer is fenced only until it has been restored there.
//!
//! Messages queued on the server for a chat move with its handoff to a
//! device when the destination app can take them
//! ([`wire::CARRY_QUEUE_CAPABILITY`]): creation marks them `carried` under
//! the workspace lock, the claim hands their text and attachment references
//! to the destination, completion deletes them, and a failed handoff puts
//! them back in the queue at their old positions, exactly once.
use super::*;
use crate::access::Access;
use futures::{StreamExt as _, TryStreamExt as _};
use zuse_protocol::cloud_handoff::{self as wire, State};

pub const MIGRATION: &str = include_str!("../../migrations/0064_chat_handoffs.sql");
pub const TO_CLOUD_MIGRATION: &str =
    include_str!("../../migrations/0068_chat_handoffs_to_cloud.sql");
pub const CARRY_MIGRATION: &str = include_str!("../../migrations/0069_handoff_carried_queue.sql");
const SCHEMA: &str = "SELECT to_regclass('zuse_rust_chat_handoffs') IS NOT NULL";
/// Moves to a computer need the direction column; servers without it keep
/// serving moves to devices.
const TO_CLOUD_SCHEMA: &str = "SELECT EXISTS(SELECT 1 FROM pg_attribute WHERE attrelid=to_regclass('zuse_rust_chat_handoffs') AND attname='direction' AND NOT attisdropped)";
/// Carrying queued messages needs the queue's `carried` state; servers
/// without it keep refusing a chat with queued messages.
const CARRY_SCHEMA: &str = "SELECT EXISTS(SELECT 1 FROM pg_attribute WHERE attrelid=to_regclass('zuse_rust_task_command_queue') AND attname='carried_handoff_id' AND NOT attisdropped)";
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
        direction: direction(row),
        source_device_id: text("source_device_id"),
        source_chat_id: text("source_chat_id"),
    })
}

fn direction(row: &Value) -> wire::Direction {
    if row["direction"] == "to-cloud" {
        wire::Direction::ToCloud
    } else {
        wire::Direction::ToDevice
    }
}

/// Refuse a call made for the other direction.
fn expect(row: &Value, want: wire::Direction) -> Result<(), ApiError> {
    if direction(row) != want {
        return Err(ApiError::conflict(wire::WRONG_DIRECTION));
    }
    Ok(())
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
    // A chat that moved here from a device takes commands once restored.
    let moved_away = if crate::db::schema::present_in(tx, TO_CLOUD_SCHEMA).await? {
        "(state='completed' AND direction='to-device')"
    } else {
        "state='completed'"
    };
    let state: Option<String> = sqlx::query_scalar(&format!("SELECT state FROM zuse_rust_chat_handoffs WHERE workspace_id=$1 AND session_id=$2 AND ({moved_away} OR (state IN {ACTIVE} AND deadline_at>$3)) ORDER BY (state='completed') DESC LIMIT 1")).bind(workspace).bind(session).bind(now).fetch_optional(&mut **tx).await?;
    Ok(state.map(|state| {
        if state == "completed" {
            wire::CHAT_MOVED
        } else {
            wire::IN_PROGRESS
        }
    }))
}

/// Hold the sharing policy while an incoming checkpoint still contains private history.
pub(crate) async fn incoming_pending(
    tx: &mut Transaction<'_, Postgres>,
    workspace: &str,
) -> Result<bool, ApiError> {
    if !crate::db::schema::present_in(tx, TO_CLOUD_SCHEMA).await? {
        return Ok(false);
    }
    Ok(sqlx::query_scalar(&format!(
        "SELECT EXISTS(SELECT 1 FROM zuse_rust_chat_handoffs WHERE workspace_id=$1 AND direction='to-cloud' AND state IN {ACTIVE})"
    ))
    .bind(workspace)
    .fetch_one(&mut **tx)
    .await?)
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
    /// runtime cannot export a checkpoint. Messages queued for the chat move
    /// with it when the destination app can take them; otherwise they refuse
    /// the handoff ([`wire::MESSAGES_QUEUED`]).
    /// Other chats on the computer keep running: the runtime refuses the
    /// capture only when one works in the same folder, and completion leaves
    /// the computer awake while any of them runs.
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
        crate::access::WorkspaceChat::from_row(&early)?
            .authorize(access, crate::access::ChatOperation::Handoff)?;
        let fence = super::mailbox::destruction_fence(&early);
        let digest = self.master.digest_api(
            &format!("chat-handoff:{}", access.owner_id),
            &request.idempotency_key,
        );
        // Checked before the transaction: it may take its own connection.
        let carry_schema = crate::db::schema::present(&self.pool, CARRY_SCHEMA).await?;
        let mut tx = self.pool.begin().await?;
        let row = self
            .workspace_asset_locked(id, access, fence, &mut tx)
            .await?;
        if !crate::access::WorkspaceChat::from_row(&early)?.same_revision(&row)? {
            return Err(ApiError::conflict("workspace_sharing_changed"));
        }
        let existing: Option<Value> = sqlx::query_scalar("SELECT to_jsonb(h) FROM zuse_rust_chat_handoffs h WHERE owner_id=$1 AND idempotency_digest=$2").bind(&access.owner_id).bind(&digest).fetch_optional(&mut *tx).await?;
        if let Some(existing) = existing {
            if existing["actor_id"] != access.actor.account_id
                || existing["workspace_id"] != id
                || existing["session_id"] != request.session_id.as_str()
                || existing["destination_device_id"] != request.destination_device_id.as_str()
            {
                return Err(ApiError::conflict("cloud_handoff_idempotency_conflict"));
            }
            return record(&existing);
        }
        if !super::capabilities::RuntimeCapabilities::of(&mut *tx, &row)
            .await?
            .has(wire::CAPABILITY)
        {
            return Err(ApiError::conflict(wire::RUNTIME_UPDATE_REQUIRED));
        }
        let session_active: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_sessions WHERE workspace_id=$1 AND session_id=$2 AND state='active')").bind(id).bind(&request.session_id).fetch_one(&mut *tx).await?;
        if !session_active {
            return Err(ApiError::not_found("cloud_task_session_not_found"));
        }
        if let Some(code) = fence_tx(&mut tx, id, &request.session_id, now).await? {
            return Err(ApiError::conflict(code));
        }
        let queued: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND session_id=$2 AND state='queued')").bind(id).bind(&request.session_id).fetch_one(&mut *tx).await?;
        if queued
            && !(request
                .capabilities
                .iter()
                .any(|c| c == wire::CARRY_QUEUE_CAPABILITY)
                && carry_schema)
        {
            return Err(ApiError::conflict(wire::MESSAGES_QUEUED));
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
        if queued {
            // Under the workspace lock every queue write takes, so no message
            // is sent to the computer or edited in between.
            sqlx::query("UPDATE zuse_rust_task_command_queue SET state='carried',carried_handoff_id=$3,revision=revision+1,updated_at=$4 WHERE workspace_id=$1 AND session_id=$2 AND state='queued'").bind(id).bind(&request.session_id).bind(&handoff).bind(now).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        record(&created)
    }

    /// The messages handoff `row` carries, in queue order, and whether the
    /// queue was paused. Text and attachment references only.
    async fn carried(&self, row: &Value) -> Result<(Vec<wire::CarriedMessage>, bool), ApiError> {
        if !crate::db::schema::present(&self.pool, CARRY_SCHEMA).await? {
            return Ok((Vec::new(), false));
        }
        let handoff = row["handoff_id"].as_str().ok_or_else(failed)?;
        let workspace = row["workspace_id"].as_str().ok_or_else(failed)?;
        let session = row["session_id"].as_str().ok_or_else(failed)?;
        let items: Vec<Value> = sqlx::query_scalar("SELECT to_jsonb(q) FROM zuse_rust_task_command_queue q WHERE workspace_id=$1 AND session_id=$2 AND carried_handoff_id=$3 AND state='carried' ORDER BY position,queue_id").bind(workspace).bind(session).bind(handoff).fetch_all(&self.pool).await?;
        if items.is_empty() {
            return Ok((Vec::new(), false));
        }
        // Queue rows are sealed under the computer's owner, the handoff's.
        let sealing = json!({"account_id": row["owner_id"], "workspace_id": workspace});
        let carried = items
            .iter()
            .map(|item| {
                let input = self.open_queue_input(&sealing, session, item)?;
                Ok(wire::CarriedMessage {
                    queue_id: required(item, "queue_id")?.into(),
                    message_id: required(item, "message_id")?.into(),
                    text: input.text,
                    attachments: input.attachments,
                    computer_files: input.computer_files,
                    hold_for_turn_end: item["hold_for_turn_end"].as_bool().unwrap_or(false),
                    queued_at: item["created_at"].as_i64().unwrap_or(0),
                })
            })
            .collect::<Result<Vec<_>, ApiError>>()?;
        let paused: Option<bool> = sqlx::query_scalar("SELECT queue_paused FROM zuse_rust_task_command_sessions WHERE workspace_id=$1 AND session_id=$2").bind(workspace).bind(session).fetch_optional(&self.pool).await?;
        Ok((carried, paused.unwrap_or(false)))
    }

    /// Lock computer `workspace` as queue writes do. `None` when the computer
    /// is gone, and its queue with it.
    async fn lock_queue(
        tx: &mut Transaction<'_, Postgres>,
        workspace: &str,
    ) -> Result<Option<Value>, ApiError> {
        Ok(sqlx::query_scalar(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1 FOR NO KEY UPDATE",
        )
        .bind(workspace)
        .fetch_optional(&mut **tx)
        .await?)
    }

    async fn handoff_row(&self, handoff: &str, access: &Access) -> Result<Value, ApiError> {
        if !valid_id(handoff, 100) || !handoff.starts_with("handoff_") {
            return Err(ApiError::not_found(wire::NOT_FOUND));
        }
        self.handoff_schema().await?;
        let row: Value = sqlx::query_scalar(
            "SELECT to_jsonb(h) FROM zuse_rust_chat_handoffs h WHERE handoff_id=$1 AND owner_id=$2 AND actor_id=$3",
        )
        .bind(handoff)
        .bind(&access.owner_id)
        .bind(&access.actor.account_id)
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
        // "Moved to <device>" only: a chat that arrived from a device is here.
        let direction = if crate::db::schema::present(&self.pool, TO_CLOUD_SCHEMA).await? {
            " AND direction='to-device'"
        } else {
            ""
        };
        let row: Option<Value> = sqlx::query_scalar(&format!("SELECT to_jsonb(h) FROM zuse_rust_chat_handoffs h WHERE workspace_id=$1 AND session_id=$2 AND owner_id=$3{direction} ORDER BY created_at DESC LIMIT 1")).bind(id).bind(session).bind(&access.owner_id).fetch_optional(&self.pool).await?;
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
        expect(&row, wire::Direction::ToDevice)?;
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
        let (carried, queue_paused) = self.carried(&claimed).await?;
        Ok(wire::Claimed {
            links: self.handoff_links(&claimed, false, now)?,
            handoff: record(&claimed)?,
            carried,
            queue_paused,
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
        expect(&row, wire::Direction::ToDevice)?;
        if row["destination_device_id"] != request.destination_device_id.as_str() {
            return Err(ApiError::forbidden("cloud_handoff_other_device"));
        }
        if row["state"] == "completed" {
            if row["local_chat_id"] != request.local_chat_id.as_str() {
                return Err(conflict());
            }
            return record(&row);
        }
        let mut tx = self.pool.begin().await?;
        Self::lock_queue(&mut tx, row["workspace_id"].as_str().ok_or_else(failed)?).await?;
        let completed: Option<Value> = sqlx::query_scalar("UPDATE zuse_rust_chat_handoffs SET state='completed',local_chat_id=$3,updated_at=$4,checkpoint_expires_at=$5 WHERE handoff_id=$1 AND owner_id=$2 AND state='restoring' RETURNING to_jsonb(zuse_rust_chat_handoffs)").bind(handoff).bind(&access.owner_id).bind(&request.local_chat_id).bind(now).bind(now + wire::RESTORED_TTL_MS).fetch_optional(&mut *tx).await?;
        let completed = completed.ok_or_else(conflict)?;
        let workspace = completed["workspace_id"].as_str().ok_or_else(failed)?;
        let session = completed["session_id"].as_str().ok_or_else(failed)?;
        self.deliver_carried_tx(&mut tx, workspace, session, handoff, now)
            .await?;
        tx.commit().await?;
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
        let failed_row = self.fail_tx(handoff, &reason, now, false).await?;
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

    /// Fail `handoff` if it is unfinished (and, for `expired`, past its
    /// deadline), putting the messages it carried back in the queue at their
    /// old positions in the same transaction: exactly once, in order.
    async fn fail_tx(
        &self,
        handoff: &str,
        reason: &str,
        now: i64,
        expired: bool,
    ) -> Result<Option<Value>, ApiError> {
        let workspace: Option<String> = sqlx::query_scalar(
            "SELECT workspace_id FROM zuse_rust_chat_handoffs WHERE handoff_id=$1",
        )
        .bind(handoff)
        .fetch_optional(&self.pool)
        .await?;
        let Some(workspace) = workspace else {
            return Ok(None);
        };
        // Checked before the transaction: it may take its own connection.
        let carry_schema = crate::db::schema::present(&self.pool, CARRY_SCHEMA).await?;
        let mut tx = self.pool.begin().await?;
        let computer = Self::lock_queue(&mut tx, &workspace).await?;
        let deadline = if expired { " AND deadline_at<=$3" } else { "" };
        let expires = now + if expired { 0 } else { wire::FAILED_TTL_MS };
        let failed_row: Option<Value> = sqlx::query_scalar(&format!("UPDATE zuse_rust_chat_handoffs SET state='failed',error=$2,updated_at=$3,checkpoint_expires_at=$4 WHERE handoff_id=$1 AND state IN {ACTIVE}{deadline} RETURNING to_jsonb(zuse_rust_chat_handoffs)")).bind(handoff).bind(reason).bind(now).bind(expires).fetch_optional(&mut *tx).await?;
        if let (Some(row), Some(computer)) = (&failed_row, &computer)
            && carry_schema
        {
            let session = row["session_id"].as_str().ok_or_else(failed)?;
            let restored = sqlx::query("UPDATE zuse_rust_task_command_queue SET state='queued',carried_handoff_id=NULL,revision=revision+1,updated_at=$4 WHERE workspace_id=$1 AND session_id=$2 AND carried_handoff_id=$3 AND state='carried'").bind(&workspace).bind(session).bind(handoff).bind(now).execute(&mut *tx).await?;
            if restored.rows_affected() > 0 {
                // Send them on when the computer can take them.
                self.enqueue_task_drain_tx(&mut tx, computer, session, now)
                    .await?;
            }
        }
        tx.commit().await?;
        Ok(failed_row)
    }

    /// The destination has the carried messages: they leave the queue, and
    /// files only they held may leave object storage.
    async fn deliver_carried_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        workspace: &str,
        session: &str,
        handoff: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        if !crate::db::schema::present(&self.pool, CARRY_SCHEMA).await? {
            return Ok(());
        }
        let delivered: Vec<String> = sqlx::query_scalar("UPDATE zuse_rust_task_command_queue SET state='deleted',revision=revision+1,updated_at=$4 WHERE workspace_id=$1 AND session_id=$2 AND carried_handoff_id=$3 AND state='carried' RETURNING queue_id").bind(workspace).bind(session).bind(handoff).bind(now).fetch_all(&mut **tx).await?;
        if !delivered.is_empty() && self.asset_release_ready(&mut **tx).await? {
            // Their holds become delivered ones, as a sent message's do, so
            // the release sweep deletes files nothing else still needs.
            sqlx::query("INSERT INTO zuse_rust_launch_asset_holds(workspace_id,asset_id,kind,session_id,holder,created_at,delivered_at) SELECT workspace_id,asset_id,'command',session_id,'handoff:'||$4||':'||holder,created_at,$5 FROM zuse_rust_launch_asset_holds WHERE workspace_id=$1 AND kind='queue' AND session_id=$2 AND holder=ANY($3) ON CONFLICT DO NOTHING").bind(workspace).bind(session).bind(&delivered).bind(handoff).bind(now).execute(&mut **tx).await?;
            sqlx::query("DELETE FROM zuse_rust_launch_asset_holds WHERE workspace_id=$1 AND kind='queue' AND session_id=$2 AND holder=ANY($3)").bind(workspace).bind(session).bind(&delivered).execute(&mut **tx).await?;
        }
        Ok(())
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
        expect(&row, wire::Direction::ToDevice)?;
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
        expect(&row, wire::Direction::ToDevice)?;
        self.handoff_commit_row(&row, now).await
    }

    /// Every part is in object storage at its sealed size: mark the
    /// checkpoint uploaded.
    async fn handoff_commit_row(&self, row: &Value, now: i64) -> Result<wire::Handoff, ApiError> {
        match row["state"].as_str() {
            Some("uploading") => {}
            Some("uploaded" | "restoring" | "completed") => return record(row),
            _ => return Err(conflict()),
        }
        let handoff = row["handoff_id"].as_str().ok_or_else(failed)?;
        let workspace = row["workspace_id"].as_str().ok_or_else(failed)?;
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

    /// A device moves its chat `request.source_chat_id` into conversation
    /// `request.session_id` of computer `id`, which the caller owns and may
    /// edit. The device captured the checkpoint already; the reply carries
    /// signed PUT links for its sealed parts, which go straight to object
    /// storage. The conversation takes no command until the computer has
    /// restored the chat.
    pub async fn handoff_create_to_cloud(
        &self,
        id: &str,
        access: &Access,
        request: wire::CreateToCloud,
        now: i64,
    ) -> Result<wire::Started, ApiError> {
        if !valid_id(&request.session_id, 200)
            || !valid_id(&request.source_device_id, 200)
            || !valid_id(&request.source_chat_id, 200)
            || request.idempotency_key.is_empty()
            || request.idempotency_key.len() > 200
            || request.size_bytes == 0
            || !hex(&request.sha256, 64)
            || !valid_source(&request.source)
        {
            return Err(invalid());
        }
        if request.size_bytes > wire::MAX_BYTES {
            return Err(ApiError::bad_request(wire::TOO_LARGE));
        }
        self.handoff_schema().await?;
        if !crate::db::schema::present(&self.pool, TO_CLOUD_SCHEMA).await? {
            return Err(ApiError::unavailable("cloud_handoff_schema_required"));
        }
        self.transcript_objects.as_ref().ok_or_else(failed)?;
        let early = self.workspace_asset_authorize(id, access, true).await?;
        let fence = super::mailbox::destruction_fence(&early);
        let digest = self.master.digest_api(
            &format!("chat-handoff-to-cloud:{}", access.owner_id),
            &request.idempotency_key,
        );
        let sha256 = request.sha256.to_ascii_lowercase();
        let mut tx = self.pool.begin().await?;
        let row = self
            .workspace_asset_locked(id, access, fence, &mut tx)
            .await?;
        let chat = crate::access::WorkspaceChat::from_row(&row)?;
        chat.authorize(access, crate::access::ChatOperation::Handoff)?;
        let existing: Option<Value> = sqlx::query_scalar("SELECT to_jsonb(h) FROM zuse_rust_chat_handoffs h WHERE owner_id=$1 AND idempotency_digest=$2").bind(&access.owner_id).bind(&digest).fetch_optional(&mut *tx).await?;
        if let Some(existing) = existing {
            if existing["actor_id"] != access.actor.account_id
                || existing["workspace_id"] != id
                || existing["session_id"] != request.session_id.as_str()
                || existing["source_device_id"] != request.source_device_id.as_str()
                || existing["source_chat_id"] != request.source_chat_id.as_str()
                || existing["direction"] != "to-cloud"
                || existing["sha256"] != sha256.as_str()
            {
                return Err(ApiError::conflict("cloud_handoff_idempotency_conflict"));
            }
            tx.commit().await?;
            return self.handoff_started(&existing, now);
        }
        if access.membership.is_some()
            && crate::access::SharingPolicy::parse(&row["request_config"])?.shared()
        {
            return Err(ApiError::conflict(
                "workspace_handoff_requires_private_chat",
            ));
        }
        // A computer that is up says what it can do; one still starting
        // runs the newest runtime, and an older one never claims the move.
        if super::capabilities::RuntimeCapabilities::started(&row)
            .is_some_and(|runtime| !runtime.has(wire::TO_CLOUD_CAPABILITY))
        {
            return Err(ApiError::conflict(wire::RUNTIME_UPDATE_REQUIRED));
        }
        let session_active: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_sessions WHERE workspace_id=$1 AND session_id=$2 AND state='active')").bind(id).bind(&request.session_id).fetch_one(&mut *tx).await?;
        if !session_active {
            return Err(ApiError::not_found("cloud_task_session_not_found"));
        }
        if let Some(code) = fence_tx(&mut tx, id, &request.session_id, now).await? {
            return Err(ApiError::conflict(code));
        }
        // The chat arrives into an empty conversation only.
        let used: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND session_id=$2) OR EXISTS(SELECT 1 FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND session_id=$2 AND state='queued')").bind(id).bind(&request.session_id).fetch_one(&mut *tx).await?;
        if used {
            return Err(ApiError::conflict("cloud_handoff_session_not_empty"));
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
        let source = serde_json::to_value(&request.source).map_err(|_| invalid())?;
        let created: Value = sqlx::query_scalar("INSERT INTO zuse_rust_chat_handoffs(handoff_id,owner_id,actor_id,workspace_id,session_id,idempotency_digest,destination_device_id,destination_name,state,upload_key,size_bytes,sha256,source,created_at,updated_at,deadline_at,direction,source_device_id,source_chat_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8,'uploading',$9,$10,$11,$12,$13,$13,$14,'to-cloud',$15,$16) RETURNING to_jsonb(zuse_rust_chat_handoffs)")
            .bind(&handoff).bind(&access.owner_id).bind(&access.actor.account_id).bind(id).bind(&request.session_id).bind(&digest).bind(format!("cloud:{id}")).bind(wire::CLOUD_NAME).bind(&sealed).bind(request.size_bytes as i64).bind(&sha256).bind(source).bind(now).bind(now + wire::DEADLINE_MS).bind(&request.source_device_id).bind(&request.source_chat_id)
            .fetch_one(&mut *tx).await?;
        tx.commit().await?;
        self.handoff_started(&created, now)
    }

    fn handoff_started(&self, row: &Value, now: i64) -> Result<wire::Started, ApiError> {
        let handoff = record(row)?;
        // Links only while the device may still upload.
        let links = if handoff.state == State::Uploading {
            self.handoff_links(row, true, now)?
        } else {
            wire::Links {
                handoff_id: handoff.handoff_id.clone(),
                key: String::new(),
                size_bytes: handoff.size_bytes.unwrap_or_default(),
                sha256: handoff.sha256.clone().unwrap_or_default(),
                part_bytes: wire::PART_BYTES,
                parts: Vec::new(),
                expires_at: now,
            }
        };
        Ok(wire::Started { handoff, links })
    }

    /// The device uploaded every part of its checkpoint: the computer may
    /// claim it. Only the person who started the move commits it.
    pub async fn handoff_commit(
        &self,
        handoff: &str,
        access: &Access,
        now: i64,
    ) -> Result<wire::Handoff, ApiError> {
        let row = self.handoff_row(handoff, access).await?;
        expect(&row, wire::Direction::ToCloud)?;
        if row["actor_id"] != access.actor.account_id.as_str() {
            return Err(ApiError::not_found(wire::NOT_FOUND));
        }
        if row["deadline_at"].as_i64().is_some_and(|at| at <= now) {
            return Err(conflict());
        }
        self.handoff_commit_row(&row, now).await
    }

    /// The computer takes a device's uploaded checkpoint for its own
    /// conversation; only the computer the chat moves to can.
    pub async fn runtime_handoff_claim(
        &self,
        workspace: &str,
        credential: &str,
        handoff: &str,
        now: i64,
    ) -> Result<wire::Claimed, ApiError> {
        let row = self
            .runtime_handoff_row(workspace, credential, handoff, now)
            .await?;
        expect(&row, wire::Direction::ToCloud)?;
        let claimed: Option<Value> = sqlx::query_scalar("UPDATE zuse_rust_chat_handoffs SET state='restoring',updated_at=$3,deadline_at=$4 WHERE handoff_id=$1 AND workspace_id=$2 AND (state='uploaded' OR state='restoring') AND deadline_at>$3 RETURNING to_jsonb(zuse_rust_chat_handoffs)").bind(handoff).bind(workspace).bind(now).bind(now + wire::DEADLINE_MS).fetch_optional(&self.pool).await?;
        let Some(claimed) = claimed else {
            return Err(match row["state"].as_str() {
                Some("preparing" | "uploading") => ApiError::conflict(wire::INCOMPLETE),
                _ => conflict(),
            });
        };
        Ok(wire::Claimed {
            links: self.handoff_links(&claimed, false, now)?,
            handoff: record(&claimed)?,
            carried: Vec::new(),
            queue_paused: false,
        })
    }

    /// The computer restored the chat: its conversation takes commands, and
    /// the checkpoint leaves object storage now (the sweep retries).
    pub async fn runtime_handoff_complete(
        &self,
        workspace: &str,
        credential: &str,
        handoff: &str,
        request: wire::RuntimeComplete,
        now: i64,
    ) -> Result<wire::Handoff, ApiError> {
        let row = self
            .runtime_handoff_row(workspace, credential, handoff, now)
            .await?;
        expect(&row, wire::Direction::ToCloud)?;
        if row["session_id"] != request.session_id.as_str() {
            return Err(conflict());
        }
        if row["state"] == "completed" {
            return record(&row);
        }
        let completed: Option<Value> = sqlx::query_scalar("UPDATE zuse_rust_chat_handoffs SET state='completed',local_chat_id=session_id,updated_at=$2,checkpoint_expires_at=$2 WHERE handoff_id=$1 AND state='restoring' RETURNING to_jsonb(zuse_rust_chat_handoffs)").bind(handoff).bind(now).fetch_optional(&self.pool).await?;
        let completed = completed.ok_or_else(conflict)?;
        if let Some(objects) = self.transcript_objects.as_ref() {
            match objects.purge_prefix(&prefix(workspace, handoff)).await {
                Ok(_) => {
                    sqlx::query("UPDATE zuse_rust_chat_handoffs SET checkpoint_deleted_at=$2 WHERE handoff_id=$1")
                        .bind(handoff)
                        .bind(now)
                        .execute(&self.pool)
                        .await?;
                }
                Err(error) => {
                    tracing::warn!(code = error.code, "Delivered checkpoint left for the sweep")
                }
            }
        }
        record(&completed)
    }

    /// One bounded pass: fail handoffs past their deadline, and delete
    /// checkpoint parts past their expiry. True when any work was found.
    pub async fn sweep_handoffs_once(&self, now: i64) -> Result<bool, ApiError> {
        if !crate::db::schema::present(&self.pool, SCHEMA).await? {
            return Ok(false);
        }
        let overdue: Vec<String> = sqlx::query_scalar(&format!("SELECT handoff_id FROM zuse_rust_chat_handoffs WHERE state IN {ACTIVE} AND deadline_at<=$1 LIMIT $2")).bind(now).bind(SWEEP_BATCH).fetch_all(&self.pool).await?;
        let mut expired = 0;
        for handoff in &overdue {
            if self
                .fail_tx(handoff, "The handoff did not finish in time.", now, true)
                .await?
                .is_some()
            {
                expired += 1;
            }
        }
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
}
