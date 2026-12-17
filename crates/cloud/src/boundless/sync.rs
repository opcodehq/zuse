//! Durable outbox sync between separate Boundless add-on entitlements and Boundless.
use super::{BoundlessControl, BoundlessError, schema_present};
use crate::error::ApiError;
use sqlx::{Postgres, Transaction};

const MAX_ATTEMPTS: i32 = 10;
const CLAIM_LEASE_MS: i64 = 60_000;

fn backoff_ms(attempts: i32) -> i64 {
    let shift = attempts.clamp(0, 8) as u32;
    (15_000i64).saturating_mul(1i64 << shift).min(3_600_000)
}

/// Billing webhook fact passed across the boundless seam when a separate
/// Boundless add-on subscription changes state.
pub(crate) struct AddonSubscriptionChange<'a> {
    pub account_id: &'a str,
    pub offer: &'a str,
    pub subscription_id: &'a str,
    pub status: &'a str,
    pub period_start: i64,
    pub now: i64,
}

/// Record a Boundless add-on subscription change inside an existing billing
/// transaction. No-op when the Boundless tables are absent or the account has
/// not been lazily provisioned yet.
pub(crate) async fn record_addon_change(
    tx: &mut Transaction<'_, Postgres>,
    change: AddonSubscriptionChange<'_>,
) -> Result<(), ApiError> {
    if !schema_present(&mut *tx, "zuse_boundless_accounts").await? {
        return Ok(());
    }

    let current: Option<String> = sqlx::query_scalar(
        "SELECT status FROM zuse_boundless_accounts WHERE account_id = $1 FOR UPDATE",
    )
    .bind(change.account_id)
    .fetch_optional(&mut **tx)
    .await?;

    let Some(current_status) = current else {
        return Ok(());
    };
    if current_status == "deleted" {
        return Ok(());
    }

    let idempotency_key = format!(
        "addon:{}:{}:{}:{}",
        change.subscription_id, change.status, change.offer, change.period_start
    );

    match change.status {
        "grace" | "pending" => {
            sqlx::query(
                "UPDATE zuse_boundless_accounts
                 SET status = 'suspended', updated_at = $2
                 WHERE account_id = $1 AND status <> 'deleted'",
            )
            .bind(change.account_id)
            .bind(change.now)
            .execute(&mut **tx)
            .await?;
        }
        "ended" => {
            sqlx::query(
                "INSERT INTO zuse_boundless_sync_jobs
                   (account_id, action, target_plan, idempotency_key, next_attempt_at, created_at)
                 VALUES ($1, 'cancel_plan', NULL, $2, $3, $3)
                 ON CONFLICT (idempotency_key) DO NOTHING",
            )
            .bind(change.account_id)
            .bind(&idempotency_key)
            .bind(change.now)
            .execute(&mut **tx)
            .await?;
        }
        "active" => {
            if current_status == "suspended" {
                sqlx::query(
                    "UPDATE zuse_boundless_accounts
                     SET status = 'active', updated_at = $2
                     WHERE account_id = $1 AND status = 'suspended'",
                )
                .bind(change.account_id)
                .bind(change.now)
                .execute(&mut **tx)
                .await?;
            }
            sqlx::query(
                "INSERT INTO zuse_boundless_sync_jobs
                   (account_id, action, target_plan, idempotency_key, next_attempt_at, created_at)
                 VALUES ($1, 'set_plan', $2, $3, $4, $4)
                 ON CONFLICT (idempotency_key) DO NOTHING",
            )
            .bind(change.account_id)
            .bind(change.offer)
            .bind(&idempotency_key)
            .bind(change.now)
            .execute(&mut **tx)
            .await?;
        }
        _ => {}
    }

    Ok(())
}

impl BoundlessControl {
    /// Claim and drain due rows in `zuse_boundless_sync_jobs` using
    /// `FOR UPDATE SKIP LOCKED` so concurrent replicas never double-dispatch.
    pub async fn drain_sync_jobs(&self, now: i64) -> Result<usize, ApiError> {
        let mut conn = self.pool.acquire().await?;
        if !schema_present(&mut conn, "zuse_boundless_sync_jobs").await? {
            return Ok(0);
        }
        drop(conn);

        let mut tx = self.pool.begin().await?;
        let jobs: Vec<(i64, String, String, Option<String>, String, i32)> = sqlx::query_as(
            "WITH claimed AS (
                SELECT job_id
                FROM zuse_boundless_sync_jobs
                WHERE attempts < $1 AND next_attempt_at <= $2
                ORDER BY next_attempt_at ASC, job_id ASC
                LIMIT 32
                FOR UPDATE SKIP LOCKED
             )
             UPDATE zuse_boundless_sync_jobs j
             SET next_attempt_at = $3
             FROM claimed c
             WHERE j.job_id = c.job_id
             RETURNING j.job_id, j.account_id, j.action, j.target_plan, j.idempotency_key, j.attempts",
        )
        .bind(MAX_ATTEMPTS)
        .bind(now)
        .bind(now.saturating_add(CLAIM_LEASE_MS))
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;

        let mut completed = 0usize;
        for (job_id, account_id, action, target_plan, idempotency_key, attempts) in jobs {
            let outcome = self
                .run_sync_job(
                    &account_id,
                    &action,
                    target_plan.as_deref(),
                    &idempotency_key,
                    now,
                )
                .await;
            match outcome {
                Ok(()) => {
                    sqlx::query("DELETE FROM zuse_boundless_sync_jobs WHERE job_id = $1")
                        .bind(job_id)
                        .execute(&self.pool)
                        .await?;
                    completed += 1;
                }
                Err(error) => {
                    let next_attempts = attempts.saturating_add(1);
                    let next_at = now.saturating_add(backoff_ms(next_attempts));
                    tracing::warn!(
                        job_id,
                        action = %action,
                        code = error.code,
                        attempts = next_attempts,
                        "Boundless sync job failed; retrying later"
                    );
                    sqlx::query(
                        "UPDATE zuse_boundless_sync_jobs
                         SET attempts = $2, next_attempt_at = $3, last_error = $4
                         WHERE job_id = $1",
                    )
                    .bind(job_id)
                    .bind(next_attempts)
                    .bind(next_at)
                    .bind(error.code)
                    .execute(&self.pool)
                    .await?;
                }
            }
        }
        Ok(completed)
    }

    async fn run_sync_job(
        &self,
        account_id: &str,
        action: &str,
        target_offer: Option<&str>,
        idempotency_key: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        let row: Option<(String, String)> = sqlx::query_as(
            "SELECT boundless_user_id, status FROM zuse_boundless_accounts WHERE account_id = $1",
        )
        .bind(account_id)
        .fetch_optional(&self.pool)
        .await?;

        let Some((user_id, status)) = row else {
            return Ok(());
        };
        if status == "deleted" {
            return Ok(());
        }

        match action {
            "set_plan" => {
                let Some(offer) = target_offer else {
                    return Ok(());
                };
                let Some(boundless_plan) = self.mapped_plan(offer) else {
                    self.backend
                        .cancel_subscription(&user_id, Some(idempotency_key))
                        .await
                        .map_err(BoundlessError::into_api_error)?;
                    sqlx::query(
                        "UPDATE zuse_boundless_accounts
                         SET status = 'canceling', updated_at = $2, last_synced_at = $2
                         WHERE account_id = $1 AND status <> 'deleted'",
                    )
                    .bind(account_id)
                    .bind(now)
                    .execute(&self.pool)
                    .await?;
                    return Ok(());
                };
                let sub = self
                    .backend
                    .set_subscription(&user_id, boundless_plan, false, Some(idempotency_key))
                    .await
                    .map_err(BoundlessError::into_api_error)?;
                let concurrency = sub.limits.as_ref().and_then(|l| l.concurrency);
                sqlx::query(
                    "UPDATE zuse_boundless_accounts
                     SET plan_id = $2,
                         status = CASE WHEN status = 'suspended' THEN 'suspended' ELSE 'active' END,
                         concurrency_limit = $3,
                         current_period_end = $4,
                         updated_at = $5,
                         last_synced_at = $5
                     WHERE account_id = $1 AND status <> 'deleted'",
                )
                .bind(account_id)
                .bind(&sub.plan)
                .bind(concurrency)
                .bind(&sub.current_period_end)
                .bind(now)
                .execute(&self.pool)
                .await?;
            }
            "cancel_plan" => {
                self.backend
                    .cancel_subscription(&user_id, Some(idempotency_key))
                    .await
                    .map_err(BoundlessError::into_api_error)?;
                sqlx::query(
                    "UPDATE zuse_boundless_accounts
                     SET status = 'canceling', updated_at = $2, last_synced_at = $2
                     WHERE account_id = $1 AND status <> 'deleted'",
                )
                .bind(account_id)
                .bind(now)
                .execute(&self.pool)
                .await?;
            }
            "delete_user" => {
                self.delete_account(account_id).await?;
            }
            "rotate_key" => {
                self.rotate_key(account_id).await?;
            }
            _ => {}
        }
        Ok(())
    }
}
