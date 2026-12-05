//! Direct attachment uploads (see `zuse_protocol::cloud_assets`): this server
//! issues signed object links and records metadata only. File bytes go from
//! the app straight to object storage and from there straight to the
//! computer; they never pass through this process or PostgreSQL.
//!
//! ```text
//! start ─▶ row 'uploading' + sealed part key ─▶ signed PUT links
//! commit ─▶ every part present at its sealed size ─▶ sealed manifest v3, 'ready'
//! discard ─▶ no message holds it ─▶ 'releasing' ─▶ parts deleted, 'released'
//! computer / app read ─▶ part key + signed GET links
//! ```
//!
//! Each file's parts are sealed under its own random key. The key is kept
//! sealed with the server key in `upload_key` and, once committed, inside the
//! sealed manifest, so object storage alone never holds readable bytes.
use super::*;
use futures::{StreamExt as _, TryStreamExt as _};
use wire::cipher;

/// The manifest version of a directly uploaded file.
pub(super) const DIRECT_VERSION: u64 = 3;
/// Part checks in flight at once: every part of the largest file, so a
/// commit costs one storage round trip (~0.25 s) however many parts it has.
const PARALLEL: usize = wire::MAX_BYTES.div_ceil(wire::PART_BYTES);

fn part_key(workspace: &str, asset: &str, seq: usize) -> String {
    format!("{}/{seq}.part", prefix(workspace, asset))
}
fn key_context(owner: &str, workspace: &str, asset: &str) -> String {
    context(owner, workspace, asset, "\nupload-key")
}
const UPLOAD_KEY_SCHEMA: &str = "SELECT EXISTS(SELECT 1 FROM information_schema.columns WHERE table_schema=current_schema() AND table_name='zuse_rust_launch_assets' AND column_name='upload_key')";

impl RuntimeControl {
    /// Whether any of `assets` was uploaded directly (its parts are in object
    /// storage under its own key), so only a computer that reads links can
    /// fetch it.
    pub(in crate::runtime) async fn direct_uploads_among_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        workspace: &str,
        assets: &[Asset],
    ) -> Result<bool, ApiError> {
        if assets.is_empty() || !crate::db::schema::present_in(&mut **tx, UPLOAD_KEY_SCHEMA).await?
        {
            return Ok(false);
        }
        let ids: Vec<&str> = assets.iter().map(|asset| asset.asset_id.as_str()).collect();
        Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_launch_assets WHERE workspace_id=$1 AND asset_id=ANY($2) AND upload_key IS NOT NULL)")
            .bind(workspace)
            .bind(&ids)
            .fetch_one(&mut **tx)
            .await?)
    }
    /// Signed links for every part of `manifest`'s file, for a computer or an
    /// app to read it straight from object storage. `None` for files stored
    /// through this server by older apps.
    pub(super) fn direct_links(
        &self,
        workspace: &str,
        manifest: &Value,
        now: i64,
    ) -> Result<Option<wire::Links>, ApiError> {
        if manifest["version"].as_u64() != Some(DIRECT_VERSION) {
            return Ok(None);
        }
        let asset: Asset =
            serde_json::from_value(manifest["asset"].clone()).map_err(|_| failed())?;
        let key = manifest["key"].as_str().ok_or_else(failed)?;
        let count = wire::part_count(asset.size_bytes);
        if asset.size_bytes == 0
            || asset.size_bytes > wire::MAX_BYTES
            || manifest["parts"].as_u64() != Some(count as u64)
            || cipher::key(key).is_none()
        {
            return Err(failed());
        }
        let objects = self.transcript_objects.as_ref().ok_or_else(failed)?;
        let parts = (0..count)
            .map(|seq| {
                Ok(wire::PartLink {
                    seq,
                    url: objects.presign(
                        crate::objects::Presign::Get,
                        &part_key(workspace, &asset.asset_id, seq),
                        now,
                    )?,
                })
            })
            .collect::<Result<Vec<_>, ApiError>>()?;
        Ok(Some(wire::Links {
            key: key.into(),
            parts,
            expires_at: now + i64::from(wire::LINK_EXPIRES_SECS) * 1000,
        }))
    }

    /// Begin (or resume) one file's direct upload: its asset id, part key and
    /// signed PUT links. Repeating it returns the same id and key.
    pub async fn workspace_asset_direct_start(
        &self,
        id: &str,
        access: &Access,
        request: wire::DirectStart,
        now: i64,
    ) -> Result<wire::DirectUpload, ApiError> {
        if request.idempotency_key != format!("workspace:{id}")
            || request.size_bytes == 0
            || request.size_bytes > wire::MAX_BYTES
        {
            return Err(invalid());
        }
        let objects = self.transcript_objects.as_ref().ok_or_else(failed)?;
        let early = self.workspace_asset_authorize(id, access, true).await?;
        let fence = super::super::mailbox::destruction_fence(&early);
        let asset = self.asset_id(&access.owner_id, id, &request.upload_id)?;
        let mut tx = self.pool.begin().await?;
        self.workspace_asset_locked(id, access, fence, &mut tx)
            .await?;
        if !crate::db::schema::present_in(&mut tx, UPLOAD_KEY_SCHEMA).await? {
            return Err(ApiError::unavailable("cloud_direct_upload_schema_required"));
        }
        let pending:i64=sqlx::query_scalar("SELECT COUNT(*) FROM zuse_rust_launch_assets WHERE workspace_id=$1 AND state='uploading'").bind(id).fetch_one(&mut *tx).await?;
        let exists:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_launch_assets WHERE workspace_id=$1 AND asset_id=$2)").bind(id).bind(&asset).fetch_one(&mut *tx).await?;
        if pending >= 2 * wire::MAX_ASSETS as i64 && !exists {
            return Err(ApiError::conflict("cloud_task_upload_limit"));
        }
        sqlx::query("INSERT INTO zuse_rust_launch_assets(workspace_id,asset_id,state,created_at,updated_at) VALUES($1,$2,'uploading',$3,$3) ON CONFLICT DO NOTHING").bind(id).bind(&asset).bind(now).execute(&mut *tx).await?;
        let (state, sealed, chunks): (String, Option<String>, Value) = sqlx::query_as("SELECT state,upload_key,chunks FROM zuse_rust_launch_assets WHERE workspace_id=$1 AND asset_id=$2 FOR UPDATE").bind(id).bind(&asset).fetch_one(&mut *tx).await?;
        if matches!(state.as_str(), "releasing" | "released") {
            return Err(released());
        }
        let aad = key_context(&access.owner_id, id, &asset);
        let key = match sealed {
            Some(sealed) => {
                let plain = self.master.open_api(&aad, &sealed).map_err(|_| failed())?;
                String::from_utf8(plain.to_vec()).map_err(|_| failed())?
            }
            // Another upload already went through this server under this id.
            None if state == "ready" || chunks.as_object().is_some_and(|c| !c.is_empty()) => {
                return Err(ApiError::conflict("launch_asset_already_committed"));
            }
            None => {
                let mut fresh = zeroize::Zeroizing::new([0u8; 32]);
                aes_gcm::aead::rand_core::RngCore::fill_bytes(
                    &mut aes_gcm::aead::OsRng,
                    fresh.as_mut(),
                );
                let key = cipher::encode_key(&fresh);
                let sealed = self.master.seal_api(&aad, &key).map_err(|_| failed())?;
                sqlx::query("UPDATE zuse_rust_launch_assets SET upload_key=$3,updated_at=$4 WHERE workspace_id=$1 AND asset_id=$2").bind(id).bind(&asset).bind(sealed).bind(now).execute(&mut *tx).await?;
                key
            }
        };
        tx.commit().await?;
        let parts = (0..wire::part_count(request.size_bytes))
            .map(|seq| {
                Ok(wire::PartLink {
                    seq,
                    url: objects.presign(
                        crate::objects::Presign::Put {
                            length: wire::part_len(request.size_bytes, seq) + wire::PART_TAG_BYTES,
                        },
                        &part_key(id, &asset, seq),
                        now,
                    )?,
                })
            })
            .collect::<Result<Vec<_>, ApiError>>()?;
        Ok(wire::DirectUpload {
            asset_id: asset,
            key,
            parts,
            expires_at: now + i64::from(wire::LINK_EXPIRES_SECS) * 1000,
        })
    }

    /// Record a directly uploaded file once every part is in object storage
    /// at its sealed size. The bytes themselves are checked by the computer
    /// (part seals and the file's SHA-256) when it fetches them.
    pub async fn workspace_asset_direct_commit(
        &self,
        id: &str,
        access: &Access,
        request: Commit,
        now: i64,
    ) -> Result<Value, ApiError> {
        if request.idempotency_key != format!("workspace:{id}")
            || !wire::supported_mime(&request.mime_type)
            || request.size_bytes == 0
            || request.size_bytes > wire::MAX_BYTES
            || request.sha256.len() != 43
            || !request
                .sha256
                .bytes()
                .all(|v| v.is_ascii_alphanumeric() || b"_-".contains(&v))
        {
            return Err(invalid());
        }
        let name = wire::committed_name(&request.original_name);
        if name.is_empty() || name.len() > 255 || name.chars().any(char::is_control) {
            return Err(invalid());
        }
        let objects = self.transcript_objects.as_ref().ok_or_else(failed)?;
        let early = self.workspace_asset_authorize(id, access, true).await?;
        let fence = super::super::mailbox::destruction_fence(&early);
        let asset_id = self.asset_id(&access.owner_id, id, &request.upload_id)?;
        let expected = Asset {
            asset_id: asset_id.clone(),
            mime_type: request.mime_type,
            original_name: name.into(),
            size_bytes: request.size_bytes,
            sha256: request.sha256,
        };
        let manifest_aad = context(&access.owner_id, id, &asset_id, "");
        let row: Option<(String, Option<String>, Option<Value>)> = sqlx::query_as("SELECT state,upload_key,manifest FROM zuse_rust_launch_assets WHERE workspace_id=$1 AND asset_id=$2").bind(id).bind(&asset_id).fetch_optional(&self.pool).await?;
        let (state, sealed_key, manifest) =
            row.ok_or_else(|| ApiError::conflict("launch_asset_incomplete"))?;
        if matches!(state.as_str(), "releasing" | "released") {
            return Err(released());
        }
        let key = String::from_utf8(
            self.master
                .open_api(
                    &key_context(&access.owner_id, id, &asset_id),
                    &sealed_key.ok_or_else(|| ApiError::conflict("launch_asset_incomplete"))?,
                )
                .map_err(|_| failed())?
                .to_vec(),
        )
        .map_err(|_| failed())?;
        let count = wire::part_count(expected.size_bytes);
        let canonical = json!({"version":DIRECT_VERSION,"asset":expected,"parts":count,"key":key});
        if let Some(manifest) = manifest.filter(|m| !m.is_null()) {
            // Already committed: only the very same file may commit again.
            let plain = self
                .master
                .open_api(&manifest_aad, &manifest.to_string())
                .map_err(|_| failed())?;
            if serde_json::from_slice::<Value>(&plain).map_err(|_| failed())? != canonical {
                return Err(ApiError::conflict("launch_asset_manifest_conflict"));
            }
            return Ok(json!({"workspaceId":id,"asset":expected}));
        }
        // No SQL lock spans these checks.
        futures::stream::iter(0..count)
            .map(|seq| {
                let key = part_key(id, &asset_id, seq);
                async move {
                    let size = objects.size(&key).await?;
                    if size
                        != Some(
                            (wire::part_len(expected.size_bytes, seq) + wire::PART_TAG_BYTES)
                                as u64,
                        )
                    {
                        return Err(ApiError::conflict("launch_asset_incomplete"));
                    }
                    Ok(())
                }
            })
            .buffer_unordered(PARALLEL)
            .try_collect::<Vec<()>>()
            .await?;
        let authorized = self.workspace_asset_authorize(id, access, true).await?;
        let sealed = self
            .master
            .seal_api(&manifest_aad, &canonical.to_string())
            .map_err(|_| failed())?;
        let mut tx = self.pool.begin().await?;
        let current = self
            .workspace_asset_locked(id, access, fence, &mut tx)
            .await?;
        if current["request_config"]["sharingPolicy"]
            != authorized["request_config"]["sharingPolicy"]
        {
            return Err(ApiError::conflict("workspace_sharing_changed"));
        }
        let changed=sqlx::query("UPDATE zuse_rust_launch_assets SET manifest=$3,state='ready',updated_at=$4 WHERE workspace_id=$1 AND asset_id=$2 AND state='uploading' AND manifest IS NULL").bind(id).bind(&asset_id).bind(serde_json::from_str::<Value>(&sealed).map_err(|_|failed())?).bind(now).execute(&mut *tx).await?;
        if changed.rows_affected() != 1 {
            // A concurrent commit of the same file won; anything else conflicts.
            tx.rollback().await?;
            let manifest: Option<Value> = sqlx::query_scalar("SELECT manifest FROM zuse_rust_launch_assets WHERE workspace_id=$1 AND asset_id=$2 AND state='ready'").bind(id).bind(&asset_id).fetch_optional(&self.pool).await?.flatten();
            let plain = self
                .master
                .open_api(
                    &manifest_aad,
                    &manifest
                        .ok_or_else(|| ApiError::conflict("launch_asset_manifest_conflict"))?
                        .to_string(),
                )
                .map_err(|_| failed())?;
            if serde_json::from_slice::<Value>(&plain).map_err(|_| failed())? != canonical {
                return Err(ApiError::conflict("launch_asset_manifest_conflict"));
            }
            return Ok(json!({"workspaceId":id,"asset":expected}));
        }
        tx.commit().await?;
        // A first turn waiting for this file may go to the computer now.
        let _ = self.mailbox_changes.send(());
        Ok(json!({"workspaceId":id,"asset":expected}))
    }

    /// Drop a file no message holds: its chip left the draft before Send
    /// (the app uploads files as soon as they are attached). Its parts are
    /// deleted from object storage now instead of when it would expire. A
    /// file any message or queued message holds is never dropped here; it is
    /// released on delivery as usual. `discarded` is false when there was
    /// nothing to drop.
    pub async fn workspace_asset_direct_discard(
        &self,
        id: &str,
        access: &Access,
        request: wire::DirectDiscard,
        now: i64,
    ) -> Result<Value, ApiError> {
        if request.idempotency_key != format!("workspace:{id}") {
            return Err(invalid());
        }
        self.workspace_asset_authorize(id, access, true).await?;
        let asset = self.asset_id(&access.owner_id, id, &request.upload_id)?;
        let mut tx = self.pool.begin().await?;
        if !self.asset_release_ready(&mut *tx).await? {
            return Ok(json!({"workspaceId":id,"discarded":false}));
        }
        // FOR UPDATE: an admission binding this file holds it FOR SHARE, so
        // either it committed first (and holds it) or it sees 'releasing'.
        let state: Option<String> = sqlx::query_scalar("SELECT state FROM zuse_rust_launch_assets WHERE workspace_id=$1 AND asset_id=$2 FOR UPDATE").bind(id).bind(&asset).fetch_optional(&mut *tx).await?;
        if !matches!(state.as_deref(), Some("uploading" | "ready")) {
            return Ok(json!({"workspaceId":id,"discarded":false}));
        }
        // 'expired': the file was never delivered, like one past its TTL.
        let dropped = sqlx::query("UPDATE zuse_rust_launch_assets a SET state='releasing',release_reason='expired',updated_at=$3 WHERE a.workspace_id=$1 AND a.asset_id=$2 AND a.state IN ('uploading','ready') AND NOT EXISTS(SELECT 1 FROM zuse_rust_launch_asset_holds h WHERE h.workspace_id=a.workspace_id AND h.asset_id=a.asset_id)").bind(id).bind(&asset).bind(now).execute(&mut *tx).await?.rows_affected() == 1;
        tx.commit().await?;
        if dropped
            && let Err(error) = self
                .release_assets(id, std::slice::from_ref(&asset), now)
                .await
        {
            // Left 'releasing': the sweep deletes it.
            tracing::warn!(code = error.code, "Discarded attachment release deferred");
        }
        Ok(json!({"workspaceId":id,"discarded":dropped}))
    }
}
