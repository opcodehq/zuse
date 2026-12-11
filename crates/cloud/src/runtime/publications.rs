use super::*;
impl RuntimeControl {
    pub(crate) async fn publication_runtime_scope(
        &self,
        id: &str,
        credential: &str,
    ) -> Result<(), ApiError> {
        self.runtime_scope_access(id, credential, chrono::Utc::now().timestamp_millis())
            .await?;
        Ok(())
    }
    pub(crate) async fn publication_runtime_row(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        id: &str,
        credential: &str,
        meaningful: bool,
    ) -> Result<Value, ApiError> {
        let (row, _, _) = locked_workspace(tx, id).await?;
        mailbox::runtime_auth(&row, credential, chrono::Utc::now().timestamp_millis())?;
        if blocked(&row) || row["desired_state"] != "ready" {
            return Err(ApiError::unauthorized("workspace_runtime_fenced"));
        }
        if meaningful {
            self.record_activity_tx(tx, &row, chrono::Utc::now().timestamp_millis(), false)
                .await?;
        }
        Ok(row)
    }
}
