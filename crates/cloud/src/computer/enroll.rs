//! Reads what the rows say about a computer, and brings computers under the
//! controller.
use super::{legacy::Rows, *};

/// How often the worker looks for new and changed computers.
const LOOK: std::time::Duration = std::time::Duration::from_secs(2);

impl Controller {
    /// Runs until the worker stops. A failure is logged and tried again.
    pub async fn run_rollout(self, clock: fn() -> Millis) {
        let mut forget_at = 0;
        loop {
            let now = clock();
            let round = async {
                if !self.installed().await? {
                    return Ok(());
                }
                {
                    let moved = self.apply_rollout(now).await?;
                    if moved > 0 {
                        tracing::debug!(moved, "Computers came under the controller");
                    }
                }
                if now >= forget_at {
                    self.forget_old(now).await?;
                    forget_at = now + 60 * 60 * 1000;
                }
                Ok::<_, ApiError>(())
            };
            if let Err(error) = round.await {
                tracing::warn!(
                    code = error.code,
                    "Computers not brought under the controller; trying again"
                );
            }
            tokio::time::sleep(LOOK).await;
        }
    }
    /// Whether migration 0115 is there: a worker may be newer than its
    /// database.
    pub(crate) async fn installed(&self) -> Result<bool, ApiError> {
        Ok(crate::db::schema::present(
            &self.pool,
            "SELECT to_regclass('zuse_rust_computer_comparisons') IS NOT NULL",
        )
        .await?)
    }
    pub(super) async fn rows(
        &self,
        computer: &ComputerId,
        now: Millis,
    ) -> Result<Option<(Rows, i64)>, ApiError> {
        let mut connection = self.pool.acquire().await?;
        Self::rows_on(&mut connection, computer, now).await
    }
    pub(super) async fn rows_on(
        connection: &mut PgConnection,
        computer: &ComputerId,
        now: Millis,
    ) -> Result<Option<(Rows, i64)>, ApiError> {
        let row = sqlx::query(include_str!("snapshot.sql"))
            .bind(&computer.0)
            .bind(now)
            .fetch_optional(connection)
            .await?;
        let Some(row) = row else { return Ok(None) };
        let json = |name| {
            row.try_get::<Option<serde_json::Value>, _>(name)
                .map(Option::unwrap_or_default)
        };
        let workspace = json("workspace")?;
        let revision = workspace["revision"].as_i64().unwrap_or(0);
        Ok(Some((
            Rows {
                workspace,
                operation: json("operation")?,
                jobs: json("jobs")?,
                commands: json("commands")?,
                launch_at: row.try_get("launch_at")?,
                swapping: row.try_get("swapping")?,
            },
            revision,
        )))
    }
}
