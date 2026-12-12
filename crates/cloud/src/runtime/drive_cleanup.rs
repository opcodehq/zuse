//! Account-owned Drive cleanup is separate from organization-owned storage.
use super::*;

impl RuntimeControl {
    pub(crate) fn supports_drive_cleanup(&self) -> bool {
        self.transcript_objects
            .as_ref()
            .is_some_and(|objects| objects.supports_purge())
    }

    pub(crate) async fn purge_personal_drive(&self, account: &str) -> Result<bool, ApiError> {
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
        let backfill = sqlx::query(
            "UPDATE zuse_rust_account_deletions SET drive_cleanup_after=zuse_personal_drive_deadline(account_id) WHERE account_id=$1 AND completed_at IS NULL AND drive_cleanup_after IS NULL",
        )
        .bind(account)
        .execute(&mut *tx)
        .await?;
        if backfill.rows_affected() != 0 {
            tx.commit().await?;
            return Ok(false);
        }
        let due: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM zuse_rust_account_deletions WHERE account_id=$1 AND drive_cleanup_after <= EXTRACT(EPOCH FROM clock_timestamp()) * 1000)",
        )
        .bind(account)
        .fetch_one(&mut *tx)
        .await?;
        // The durable deadline was recorded only after pending upload rows
        // were drained. It survives sweeps and bounds old API renewals too.
        if !due {
            return Ok(false);
        }
        if !self.drive()?.purge_scope(account).await? {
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
