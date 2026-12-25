//! Deciding beside the older code: read what it knows, decide, and store where
//! the two differ. Nothing here reaches a provider, a guest or a table the
//! older code reads.
use super::{
    legacy::{Reading, Rows, compare},
    *,
};

/// How often the worker looks for computers that changed, and how often it
/// reads the rollout table.
pub const LOOK: std::time::Duration = std::time::Duration::from_secs(2);
const ROLLOUT_EVERY: Millis = 5_000;
/// Most computers one round decides on, so that a round ends.
const ROUND: usize = 50;

impl Controller {
    /// Compares until the worker stops. A failure is logged and tried again:
    /// it can delay nothing but the comparison.
    pub async fn run_shadow(self, clock: fn() -> Millis) {
        let (mut rollout_at, mut forget_at) = (0, 0);
        let (mut switch, mut failed) = (None, vec![]);
        loop {
            let now = clock();
            let round = async {
                if !self.installed().await? {
                    return Ok(());
                }
                if now >= rollout_at {
                    rollout_at = now + ROLLOUT_EVERY;
                    let word = self.switch().await?;
                    if switch != Some(word) {
                        tracing::info!(switch = word.word(), "Computer controller switch");
                        switch = Some(word);
                    }
                    let done = self.apply_rollout(now).await?;
                    if done.moved > 0 {
                        tracing::info!(
                            moved = done.moved,
                            "Computers changed their controller mode"
                        );
                    }
                    if done.failed != failed {
                        for (computer, code) in &done.failed {
                            tracing::error!(computer, code, "Computer keeps its controller mode");
                        }
                        failed = done.failed;
                    }
                }
                for _ in 0..if switch == Some(Switch::Off) {
                    0
                } else {
                    ROUND
                } {
                    if self.shadow_once(clock()).await?.is_none() {
                        break;
                    }
                }
                if now >= forget_at {
                    self.forget_old(now).await?;
                    let strays = self.clear_stray_markers().await?;
                    if strays > 0 {
                        tracing::error!(
                            strays,
                            "Computers had a controller marker without a record"
                        );
                    }
                    forget_at = now + 60 * 60 * 1000;
                }
                Ok::<_, ApiError>(())
            };
            if let Err(error) = round.await {
                tracing::warn!(code = error.code, "Computer controller comparison deferred");
            }
            // Switched off, only the switch itself is looked at.
            tokio::time::sleep(if switch == Some(Switch::Off) {
                LOOK * 30
            } else {
                LOOK
            })
            .await;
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
    /// Looks at one computer in shadow mode that is due.
    pub async fn shadow_once(&self, now: Millis) -> Result<Option<Advanced>, ApiError> {
        let Some(claimed) = self.claim(Mode::Shadow, now).await? else {
            return Ok(None);
        };
        let Some((rows, revision)) = self.rows(&claimed.computer, now).await? else {
            self.forget(&claimed.computer.0).await?;
            return Ok(None);
        };
        let reading = rows.read(self.idle_ms, now);
        let decision = step(&reading.record.desired, &reading.record.observed, now);
        self.keep(&claimed, &reading, &decision, revision, now)
            .await?;
        self.release(claimed, decision, now).await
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

    /// Saves what was read and how the two answers compare.
    async fn keep(
        &self,
        claimed: &Claimed,
        reading: &Reading,
        decision: &Decision,
        revision: i64,
        now: Millis,
    ) -> Result<(), ApiError> {
        let (would, verdict) = compare(reading, decision);
        let because = format!("{:?}", decision.because);
        let mut tx = self.pool.begin().await?;
        // `updated_at` stays: nobody else has to decide again because of this.
        let mine = sqlx::query("UPDATE zuse_rust_computers SET generation=$4,desired_presence=$5,desired_reason='shadow',desired_base=$6,awake_until=$7,observed=$8,failure=$9,source_revision=$10 WHERE workspace_id=$1 AND lease_token=$2 AND epoch=$3")
            .bind(&claimed.computer.0).bind(&claimed.token).bind(claimed.epoch)
            .bind(reading.record.generation)
            .bind(word(&reading.record.desired.presence)?)
            .bind(&reading.record.desired.base)
            .bind(reading.record.desired.awake_until)
            .bind(serde_json::to_value(&reading.record.observed).map_err(unreadable())?)
            .bind(reading.record.observed.failure.as_ref().map(serde_json::to_value).transpose().map_err(unreadable())?)
            .bind(revision)
            .execute(&mut *tx).await?.rows_affected();
        if mine == 1 {
            sqlx::query("INSERT INTO zuse_rust_computer_comparisons AS c(workspace_id,reference,legacy,controller,verdict,because,first_at,last_at) VALUES($1,$2,$3,$4,$5,$6,$7,$7) ON CONFLICT(workspace_id,reference,legacy,controller) DO UPDATE SET times=c.times+1,last_at=excluded.last_at,verdict=excluded.verdict,because=excluded.because")
                .bind(&claimed.computer.0).bind(&reading.reference)
                .bind(reading.doing.word()).bind(would.word()).bind(verdict.word())
                .bind(&because).bind(now).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        if verdict == legacy::Verdict::Different {
            tracing::info!(
                computer = %claimed.computer.0,
                reference = %reading.reference,
                legacy = reading.doing.word(),
                controller = would.word(),
                because,
                "The computer controller would do something else"
            );
        }
        Ok(())
    }
}
