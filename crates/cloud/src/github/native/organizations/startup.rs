//! Restart and missed-webhook recovery seeds one coalesced inspection per
//! enabled organization installation. No machine is allocated or woken here.
use super::*;
impl Joining {
    pub async fn seed(&self, now: i64) -> Result<(), ApiError> {
        let policies: Vec<(i64, String)> = sqlx::query_as(
            "SELECT DISTINCT installation_id,organization_id FROM api_github_join_policies",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut ids: Vec<i64> = policies
            .into_iter()
            .filter(|(_, org)| self.rolled_out(org))
            .map(|(id, _)| id)
            .collect();
        ids.sort_unstable();
        ids.dedup();
        for id in ids {
            self.schedule(id, now).await?;
        }
        Ok(())
    }
}
