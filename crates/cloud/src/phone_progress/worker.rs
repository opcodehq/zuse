//! Tells phones what changed.
use super::*;
use crate::db::wake::{Sleeper, Wakeups, Work};
use futures::StreamExt;
use plan::{Next, REFRESH_MS, Shown, plan};
use sqlx::{Row, postgres::PgRow};
use std::time::Duration;

/// Phones told at the same time.
const AT_ONCE: usize = 16;
/// The longest pause before a push that did not go out is tried again.
const MAX_RETRY_MS: i64 = 5 * 60_000;

struct Due {
    account_id: String,
    phone_id: String,
    phone: sqlx::types::Json<Phone>,
    shown: sqlx::types::Json<Shown>,
    attempts: i32,
}

impl sqlx::FromRow<'_, PgRow> for Due {
    fn from_row(row: &PgRow) -> Result<Self, sqlx::Error> {
        Ok(Self {
            account_id: row.try_get("account_id")?,
            phone_id: row.try_get("phone_id")?,
            phone: row.try_get("phone")?,
            shown: row.try_get("shown")?,
            attempts: row.try_get("attempts")?,
        })
    }
}

impl PhoneProgress {
    pub fn start_worker(&self, wakeups: Arc<Wakeups>) -> tokio::task::JoinHandle<()> {
        let service = self.clone();
        let mut sleeper = Sleeper::new(wakeups, Work::PhoneProgress, Duration::from_secs(2));
        tokio::spawn(async move {
            loop {
                match service.work_once(now()).await {
                    Ok(true) => continue,
                    Ok(false) => {}
                    Err(error) => tracing::warn!(code = error.code, "Phone progress deferred"),
                }
                sleeper.sleep(service.next_due().await).await;
            }
        })
    }

    async fn next_due(&self) -> Result<Option<i64>, ApiError> {
        Ok(sqlx::query_scalar(
            "SELECT CASE WHEN EXISTS(SELECT 1 FROM zuse_rust_progress_wakes) THEN 0 ELSE (SELECT min(due_at) FROM zuse_rust_progress_phones) END",
        )
        .fetch_one(&self.pool)
        .await?)
    }

    /// Tells every phone that is due. False when none was.
    pub(super) async fn work_once(&self, now: i64) -> Result<bool, ApiError> {
        // One replica works at a time; the lock holds no connection.
        let key = self
            .lock_key
            .get(&self.pool, ":zuse-phone-progress", 0)
            .await?;
        let Some(_lock) = self.locks.try_lock(key, "phone_progress_busy").await? else {
            return Ok(false);
        };
        sqlx::query(
            "WITH woken AS (DELETE FROM zuse_rust_progress_wakes RETURNING account_id)
             UPDATE zuse_rust_progress_phones SET due_at=$1,attempts=0 WHERE account_id IN (SELECT account_id FROM woken)",
        )
        .bind(now)
        .execute(&self.pool)
        .await?;
        let due: Vec<Due> = sqlx::query_as(
            "SELECT account_id,phone_id,phone,shown,attempts FROM zuse_rust_progress_phones WHERE due_at<=$1 ORDER BY due_at LIMIT 200",
        )
        .bind(now)
        .fetch_all(&self.pool)
        .await?;
        let any = !due.is_empty();
        futures::stream::iter(due)
            .for_each_concurrent(AT_ONCE, |due| async move {
                if let Err(error) = self.tell(&due, now).await {
                    tracing::warn!(code = error.code, "A phone was not told");
                    self.put_off(&due, now).await;
                }
            })
            .await;
        Ok(any)
    }

    async fn tell(&self, due: &Due, now: i64) -> Result<(), ApiError> {
        let (picture, until) = self.picture(&due.account_id, &due.phone_id, now).await?;
        let live = picture.live();
        let push = match plan(&due.shown, picture, now) {
            Next::Push(push) => push,
            Next::At(at) => {
                let next = Some(sooner(at, until));
                return self.settle(due, &due.phone, &due.shown, next).await;
            }
            Next::Never => return self.settle(due, &due.phone, &due.shown, None).await,
        };
        let Some(carrier) = self.carrier(due.phone.platform) else {
            return self.settle(due, &due.phone, &due.shown, None).await;
        };
        let delivered = carrier.deliver(&due.phone, &push, now).await;
        if delivered.lost.contains(&Target::App) {
            return self.remove(&due.account_id, &due.phone_id).await;
        }
        let mut phone = due.phone.0.clone();
        if delivered.lost.contains(&Target::Start) {
            phone.start_token = None;
        }
        if delivered.lost.contains(&Target::Activity) {
            phone.activity_token = None;
        }
        if delivered.later {
            self.put_off(due, now).await;
            return Ok(());
        }
        let next = live.then(|| sooner(now + REFRESH_MS, until));
        self.settle(due, &phone, &Shown::after(&push.picture, now), next)
            .await
    }

    /// Records what the phone was told. The phone may have registered again
    /// meanwhile; then its new tokens stay and it is looked at once more.
    async fn settle(
        &self,
        due: &Due,
        phone: &Phone,
        shown: &Shown,
        next: Option<i64>,
    ) -> Result<(), ApiError> {
        sqlx::query(
            "UPDATE zuse_rust_progress_phones SET shown=$3,attempts=0,
              phone=CASE WHEN phone=$4 THEN $5 ELSE phone END,
              due_at=CASE WHEN phone=$4 THEN $6 ELSE due_at END
             WHERE account_id=$1 AND phone_id=$2",
        )
        .bind(&due.account_id)
        .bind(&due.phone_id)
        .bind(sqlx::types::Json(shown))
        .bind(&due.phone)
        .bind(sqlx::types::Json(phone))
        .bind(next)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn put_off(&self, due: &Due, now: i64) {
        let wait = (5000_i64 << due.attempts.clamp(0, 6)).min(MAX_RETRY_MS);
        let put_off = sqlx::query("UPDATE zuse_rust_progress_phones SET due_at=$3,attempts=attempts+1 WHERE account_id=$1 AND phone_id=$2")
            .bind(&due.account_id)
            .bind(&due.phone_id)
            .bind(now + wait)
            .execute(&self.pool)
            .await;
        if let Err(error) = put_off {
            tracing::warn!(%error, "A phone could not be put off");
        }
    }
}

/// When a phone is looked at again: as soon as part of its picture ends by
/// itself, or at `at`.
fn sooner(at: i64, until: Option<i64>) -> i64 {
    until.map_or(at, |until| until.min(at))
}
