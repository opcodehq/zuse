//! Account-owned Drive cleanup is separate from organization-owned storage.
use super::*;

impl RuntimeControl {
    pub(crate) async fn purge_personal_drive(
        &self,
        account: &str,
        settled: i64,
    ) -> Result<bool, ApiError> {
        let pending: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM zuse_drive_uploads WHERE owner_id=$1 AND expires_at>$2)",
        )
        .bind(account)
        .bind(settled)
        .fetch_one(&self.pool)
        .await?;
        if pending {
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
        let mut tx = self.pool.begin().await?;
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
