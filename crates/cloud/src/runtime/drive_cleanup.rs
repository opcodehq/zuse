//! Account-owned Drive cleanup is separate from organization-owned storage.
use super::*;

impl RuntimeControl {
    pub(crate) async fn purge_personal_drive(
        &self,
        account: &str,
        now: i64,
    ) -> Result<bool, ApiError> {
        if account.starts_with("organization:") {
            return Err(ApiError::bad_request("invalid_account"));
        }
        let mut tx = self.pool.begin().await?;
        // The request acquired the exclusive fence before its tombstone. Take
        // it again to drain every old or new API process admitted beforehand.
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,65001))")
            .bind(account)
            .execute(&mut *tx)
            .await?;
        let deadline: Option<i64> = sqlx::query_scalar(
            "SELECT drive_cleanup_after FROM zuse_rust_account_deletions WHERE account_id=$1",
        )
        .bind(account)
        .fetch_optional(&mut *tx)
        .await?
        .flatten();
        let Some(deadline) = deadline else {
            return Ok(false);
        };
        // The durable deadline was recorded only after pending upload rows
        // were drained. It survives sweeps and bounds old API renewals too.
        if now < deadline {
            return Ok(false);
        }
        let objects = self
            .transcript_objects
            .as_deref()
            .ok_or_else(|| ApiError::unavailable("drive_storage_unconfigured"))?;
        let scope = &self.master.digest_api("drive-scope", account)[..32];
        if !objects.purge_prefix(&format!("drive/{scope}/")).await? {
            return Ok(false);
        }
        for table in [
            "zuse_drive_uploads",
            "zuse_drive_versions",
            "zuse_drive_items",
        ] {
            sqlx::query(&format!("DELETE FROM {table} WHERE owner_id=$1"))
                .bind(account)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(true)
    }
}
