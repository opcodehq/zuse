//! Read-only copies of the Zappers living on a cloud computer. The computer
//! publishes them after every change (`runtime/zappers`); people read them
//! (`GET …/zappers`) without waking the computer. The computer's engine stays
//! the authority: writes still go to it.
use super::*;
use crate::access::Access;
use zuse_protocol::zappers::ZapperSnapshot;

/// Zappers one computer may publish.
const MAX_ZAPPERS: usize = 32;

fn context(owner: &str, workspace: &str, zapper: &str) -> String {
    format!("zapper-snapshot\n{owner}\n{workspace}\n{zapper}")
}
fn invalid() -> ApiError {
    ApiError::bad_request("zapper_snapshot_invalid")
}

// Keep accepted read responses below the engine's 8 MiB transport limit,
// and plaintext rows small enough for the 4 MiB sealed-row constraint.
const MAX_ROW_BYTES: usize = 2 * 1024 * 1024;
const MAX_READ_BYTES: usize = 6 * 1024 * 1024;

fn bounded_snapshots(snapshots: Vec<ZapperSnapshot>) -> Result<Vec<ZapperSnapshot>, ApiError> {
    // Serialize metadata and each file once. Removing many empty previews must
    // not repeatedly serialize the remaining request.
    let mut entries = Vec::with_capacity(snapshots.len());
    let mut metadata_bytes = 2 + snapshots.len().saturating_sub(1);
    for mut snapshot in snapshots {
        let files = std::mem::take(&mut snapshot.files);
        let bytes = serde_json::to_vec(&snapshot).map_err(|_| invalid())?.len();
        if bytes > MAX_ROW_BYTES {
            return Err(invalid());
        }
        metadata_bytes += bytes;
        entries.push((snapshot, files, bytes));
    }
    let mut remaining = MAX_READ_BYTES
        .checked_sub(metadata_bytes)
        .ok_or_else(invalid)?;
    let mut bounded = Vec::with_capacity(entries.len());
    for (mut snapshot, files, metadata) in entries {
        let mut row_remaining = MAX_ROW_BYTES - metadata;
        for file in files {
            let bytes = serde_json::to_vec(&file).map_err(|_| invalid())?.len()
                + usize::from(!snapshot.files.is_empty());
            if bytes <= remaining && bytes <= row_remaining {
                remaining -= bytes;
                row_remaining -= bytes;
                snapshot.files.push(file);
            }
        }
        bounded.push(snapshot);
    }
    Ok(bounded)
}

impl RuntimeControl {
    /// The picture a cloud Zapper's last published copy carries, for chat
    /// bridges to show. Anyone with its address may fetch it, like any avatar.
    pub async fn zapper_picture(
        &self,
        workspace: &str,
        zapper: &str,
    ) -> Result<Option<String>, ApiError> {
        let row: Option<(String, String)> = sqlx::query_as(
            "SELECT w.account_id,s.sealed FROM zuse_rust_zapper_snapshots s JOIN api_cloud_workspaces w USING(workspace_id) WHERE s.workspace_id=$1 AND s.zapper_id=$2 AND w.state NOT IN ('deleted','deleting')",
        )
        .bind(workspace)
        .bind(zapper)
        .fetch_optional(&self.pool)
        .await?;
        let Some((owner, sealed)) = row else {
            return Ok(None);
        };
        let plain = self
            .master
            .open_api(&context(&owner, workspace, zapper), &sealed)
            .map_err(|_| ApiError::unavailable("zapper_snapshot_unavailable"))?;
        let snapshot: ZapperSnapshot = serde_json::from_slice(&plain)
            .map_err(|_| ApiError::unavailable("zapper_snapshot_unavailable"))?;
        Ok(snapshot
            .zapper
            .config
            .avatar_image
            .filter(|image| zuse_protocol::zappers::avatar_image_ok(image)))
    }
    /// Replace the computer's published Zappers with `snapshots`. A Zapper
    /// missing from the list was deleted and its copy goes too.
    pub async fn runtime_publish_zappers(
        &self,
        id: &str,
        credential: &str,
        snapshots: Vec<ZapperSnapshot>,
        now: i64,
    ) -> Result<Value, ApiError> {
        if snapshots.len() > MAX_ZAPPERS
            || snapshots.iter().any(|s| {
                s.zapper.id.is_empty()
                    || s.zapper.id.len() > 160
                    || s.files
                        .iter()
                        .any(|f| f.content.len() > zuse_protocol::zappers::SNAPSHOT_FILE_BYTES)
            })
        {
            return Err(invalid());
        }
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace(&mut tx, id).await?;
        super::mailbox::runtime_auth(&row, credential, now)?;
        let snapshots = bounded_snapshots(snapshots)?;
        let owner = required(&row, "account_id")?;
        let ids: Vec<&str> = snapshots.iter().map(|s| s.zapper.id.as_str()).collect();
        sqlx::query(
            "DELETE FROM zuse_rust_zapper_snapshots WHERE workspace_id=$1 AND NOT (zapper_id=ANY($2))",
        )
        .bind(id)
        .bind(&ids)
        .execute(&mut *tx)
        .await?;
        for snapshot in &snapshots {
            let plain = serde_json::to_string(snapshot).map_err(|_| invalid())?;
            let sealed = self
                .master
                .seal_api(&context(owner, id, &snapshot.zapper.id), &plain)
                .map_err(|_| ApiError::unavailable("zapper_snapshot_encryption_failed"))?;
            sqlx::query("INSERT INTO zuse_rust_zapper_snapshots(workspace_id,zapper_id,sealed,published_at) VALUES($1,$2,$3,$4) ON CONFLICT(workspace_id,zapper_id) DO UPDATE SET sealed=EXCLUDED.sealed,published_at=EXCLUDED.published_at")
                .bind(id)
                .bind(&snapshot.zapper.id)
                .bind(sealed)
                .bind(now)
                .execute(&mut *tx)
                .await
                .map_err(|_| invalid())?;
        }
        tx.commit().await?;
        Ok(json!({"published": snapshots.len()}))
    }

    /// The published Zappers of a computer the caller can view.
    pub async fn workspace_zappers(
        &self,
        id: &str,
        access: &Access,
    ) -> Result<Vec<ZapperSnapshot>, ApiError> {
        let row: Value = sqlx::query_scalar(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1 AND account_id=$2 AND state NOT IN ('deleted','deleting')",
        )
        .bind(id)
        .bind(&access.owner_id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("cloud_workspace_not_found"))?;
        access.workspace_permission(&access.owner_id, &row["request_config"])?;
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT zapper_id,sealed FROM zuse_rust_zapper_snapshots WHERE workspace_id=$1 ORDER BY zapper_id",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|(zapper, sealed)| {
                let plain = self
                    .master
                    .open_api(&context(&access.owner_id, id, &zapper), &sealed)
                    .map_err(|_| ApiError::unavailable("zapper_snapshot_unavailable"))?;
                serde_json::from_slice(&plain)
                    .map_err(|_| ApiError::unavailable("zapper_snapshot_unavailable"))
            })
            .collect()
    }
}
