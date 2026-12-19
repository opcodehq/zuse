//! Cross-process locks that may outlive a request or span network calls,
//! without holding a connection of the shared pool.
//!
//! A PostgreSQL *session* advisory lock is taken on one private connection
//! per process (`<application name>-session-lock`, counted as
//! [`super::Budget::session_lock`]) that opens lazily on the first lock. The
//! connection is used only for the instant of each `pg_try_advisory_lock` or
//! `pg_advisory_unlock` query, so any number of holders share it, and a
//! holder may then call Stripe, GitHub, WorkOS or a tunnel provider while
//! the shared pool stays free.
//!
//! Why not a transaction-scoped lock: `pg_advisory_xact_lock` pins a
//! shared-pool connection for as long as the lock is held. In December 2026
//! (ZUSE-78) such holders waited on network calls and on further pool
//! acquires, and the 3-connection shared pool stalled every request for the
//! 30 s acquire timeout.
//!
//! Session and transaction advisory locks on one key exclude each other, so
//! code that still takes the key with `pg_advisory_xact_lock` inside a short
//! transaction waits for a holder here, and vice versa. A holder must never
//! take its own key with `pg_advisory_xact_lock` on another connection: that
//! waits for itself.
//!
//! Session locks are re-entrant per session, and every lock of this process
//! shares one session. [`SessionLocks::lock`] and [`SessionLocks::try_lock`]
//! therefore also take an in-process lock on the key, so two holders in this
//! process exclude each other as two processes do.
//! [`SessionLocks::lock_stacking`] skips that for callers with their own
//! in-process fences (plugin operations); there every successful lock is
//! paired with exactly one unlock, so a key stays held until every holder
//! has released it.
//!
//! If the private connection dies, the server drops every lock it held.
//! Holders keep their in-process exclusion; row-level compare-and-set in
//! their writes keeps each statement consistent.
use crate::error::ApiError;
use sqlx::{PgPool, postgres::PgPoolOptions};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock, Weak},
    time::Duration,
};
use tokio::time::Instant;

const FIRST_RETRY: Duration = Duration::from_millis(50);
const LAST_RETRY: Duration = Duration::from_millis(500);
/// One lock or unlock query, including waiting for the private connection.
const QUERY_TIMEOUT: Duration = Duration::from_secs(5);

/// One advisory lock key: `hashtextextended(text, seed)`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LockKey {
    text: String,
    seed: i64,
}

impl LockKey {
    /// `hashtextextended(text, seed)`: the same key as
    /// `pg_advisory_xact_lock(hashtextextended(text, seed))`.
    pub fn new(text: impl Into<String>, seed: i64) -> Self {
        Self {
            text: text.into(),
            seed,
        }
    }
    /// `hashtextextended(current_schema() || text, seed)`, with `pool`'s
    /// schema, so environments and test schemas sharing a database do not
    /// exclude each other. Resolved here: the lock connection's own search
    /// path may differ from `pool`'s.
    pub async fn in_schema(pool: &PgPool, text: &str, seed: i64) -> Result<Self, ApiError> {
        let schema: String = sqlx::query_scalar("SELECT current_schema()")
            .fetch_one(pool)
            .await?;
        Ok(Self::new(format!("{schema}{text}"), seed))
    }
}

/// A [`LockKey::in_schema`] resolved once per worker.
#[derive(Clone, Default)]
pub struct SchemaKey(Arc<OnceLock<LockKey>>);

impl SchemaKey {
    pub async fn get(&self, pool: &PgPool, text: &str, seed: i64) -> Result<LockKey, ApiError> {
        if let Some(key) = self.0.get() {
            return Ok(key.clone());
        }
        let key = LockKey::in_schema(pool, text, seed).await?;
        Ok(self.0.get_or_init(|| key).clone())
    }
}

/// This process's session advisory locks, on one lazily opened connection.
pub struct SessionLocks {
    pool: PgPool,
    local: Mutex<HashMap<LockKey, Weak<tokio::sync::Mutex<()>>>>,
}

/// One held lock; released when dropped.
pub struct SessionLock {
    pool: PgPool,
    key: Option<LockKey>,
    _local: Option<tokio::sync::OwnedMutexGuard<()>>,
}

impl SessionLocks {
    /// The process-wide locks for `shared`'s database: every caller with a
    /// pool to the same database, user and settings gets the same instance,
    /// so the process opens at most one lock connection per database.
    pub fn shared(shared: &PgPool) -> Arc<Self> {
        static REGISTRY: OnceLock<Mutex<HashMap<String, Arc<SessionLocks>>>> = OnceLock::new();
        let options = lock_options(shared);
        let id = format!("{options:?}");
        let mut registry = REGISTRY
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        registry
            .entry(id)
            .or_insert_with(|| Arc::new(Self::with_options(options)))
            .clone()
    }

    /// A separate lock connection, as another process would have. Tests use
    /// it to stand in for a second replica.
    pub fn private(shared: &PgPool) -> Self {
        Self::with_options(lock_options(shared))
    }

    fn with_options(options: sqlx::postgres::PgConnectOptions) -> Self {
        Self {
            pool: PgPoolOptions::new()
                .max_connections(1)
                .min_connections(0)
                .acquire_timeout(QUERY_TIMEOUT)
                // A recycled connection would drop the locks it holds.
                .idle_timeout(None)
                .max_lifetime(None)
                .connect_lazy_with(options),
            local: Mutex::default(),
        }
    }

    /// Takes `key` if nobody holds it, in this process or another; `None`
    /// when it is held. Never waits.
    pub async fn try_lock(
        &self,
        key: LockKey,
        busy: &'static str,
    ) -> Result<Option<SessionLock>, ApiError> {
        let Ok(local) = self.local(&key).try_lock_owned() else {
            return Ok(None);
        };
        let pool = self.pool.clone();
        spawned(async move {
            Ok(
                if query(
                    &pool,
                    "SELECT pg_try_advisory_lock(hashtextextended($1,$2))",
                    &key,
                    busy,
                )
                .await?
                {
                    Some(SessionLock {
                        pool,
                        key: Some(key),
                        _local: Some(local),
                    })
                } else {
                    None
                },
            )
        })
        .await
        .unwrap_or_else(|| Err(ApiError::unavailable(busy)))
    }

    /// Takes `key`, waiting up to `wait` for another holder in this process
    /// or another to release it; then refuses with `busy` (503).
    pub async fn lock(
        &self,
        key: LockKey,
        wait: Duration,
        busy: &'static str,
    ) -> Result<SessionLock, ApiError> {
        let deadline = Instant::now() + wait;
        let local = tokio::time::timeout_at(deadline, self.local(&key).lock_owned())
            .await
            .map_err(|_| refuse(busy, wait))?;
        let pool = self.pool.clone();
        spawned(acquire(pool, key, deadline, wait, busy, Some(local)))
            .await
            .unwrap_or_else(|| Err(ApiError::unavailable(busy)))
    }

    /// Like [`Self::lock`] without in-process exclusion: two holders in this
    /// process may hold `key` at once. For callers with their own
    /// in-process fences.
    pub async fn lock_stacking(
        &self,
        key: LockKey,
        wait: Duration,
        busy: &'static str,
    ) -> Result<SessionLock, ApiError> {
        let deadline = Instant::now() + wait;
        let pool = self.pool.clone();
        spawned(acquire(pool, key, deadline, wait, busy, None))
            .await
            .unwrap_or_else(|| Err(ApiError::unavailable(busy)))
    }

    fn local(&self, key: &LockKey) -> Arc<tokio::sync::Mutex<()>> {
        let mut local = self
            .local
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(lock) = local.get(key).and_then(Weak::upgrade) {
            return lock;
        }
        local.retain(|_, lock| lock.strong_count() > 0);
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        local.insert(key.clone(), Arc::downgrade(&lock));
        lock
    }
}

/// The shared pool's connection settings under the lock connection's name.
fn lock_options(shared: &PgPool) -> sqlx::postgres::PgConnectOptions {
    let options = shared.connect_options();
    let name = options
        .get_application_name()
        .unwrap_or("zuse-cloud")
        .trim_end_matches("-read")
        .to_owned();
    (*options)
        .clone()
        .application_name(&format!("{name}-session-lock"))
}

/// Runs a lock attempt in its own task: a caller that gives up (a closed
/// request, a cancelled worker step) never leaves a lock taken with nobody
/// to release it. A lock nobody received is released by its drop.
async fn spawned<T: Send + 'static>(
    attempt: impl std::future::Future<Output = T> + Send + 'static,
) -> Option<T> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let _ = sender.send(attempt.await);
    });
    receiver.await.ok()
}

fn refuse(busy: &'static str, wait: Duration) -> ApiError {
    tracing::warn!(
        code = busy,
        wait_ms = wait.as_millis() as u64,
        "Advisory lock held elsewhere; refusing"
    );
    ApiError::unavailable(busy)
}

async fn acquire(
    pool: PgPool,
    key: LockKey,
    deadline: Instant,
    wait: Duration,
    busy: &'static str,
    local: Option<tokio::sync::OwnedMutexGuard<()>>,
) -> Result<SessionLock, ApiError> {
    let mut retry = FIRST_RETRY;
    loop {
        if query(
            &pool,
            "SELECT pg_try_advisory_lock(hashtextextended($1,$2))",
            &key,
            busy,
        )
        .await?
        {
            return Ok(SessionLock {
                pool,
                key: Some(key),
                _local: local,
            });
        }
        if Instant::now() + retry > deadline {
            return Err(refuse(busy, wait));
        }
        tokio::time::sleep(retry).await;
        retry = (retry * 2).min(LAST_RETRY);
    }
}

/// Runs one lock query on the private connection, holding it only for the
/// query. A connection that fails or hangs is closed, which releases every
/// lock it held instead of leaving them behind on a stuck session.
async fn query(
    pool: &PgPool,
    sql: &'static str,
    key: &LockKey,
    busy: &'static str,
) -> Result<bool, ApiError> {
    let mut connection = pool
        .acquire()
        .await
        .map_err(ApiError::unavailable_because(busy))?;
    let result = tokio::time::timeout(
        QUERY_TIMEOUT,
        sqlx::query_scalar::<_, bool>(sql)
            .bind(&key.text)
            .bind(key.seed)
            .fetch_one(&mut *connection),
    )
    .await;
    match result {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => {
            connection.close_on_drop();
            Err(ApiError::unavailable_because(busy)(error))
        }
        Err(_) => {
            connection.close_on_drop();
            Err(ApiError::unavailable(busy))
        }
    }
}

impl Drop for SessionLock {
    fn drop(&mut self) {
        let Some(key) = self.key.take() else {
            return;
        };
        let pool = self.pool.clone();
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            // No runtime left: the process is exiting and its connection with it.
            return;
        };
        // The in-process guard is released now, possibly before the unlock
        // query runs. A holder in this process that locks in between stacks
        // the session lock, and each unlock releases one level, so the key
        // stays held until both are done.
        runtime.spawn(async move {
            match query(
                &pool,
                "SELECT pg_advisory_unlock(hashtextextended($1,$2))",
                &key,
                "session_lock_release",
            )
            .await
            {
                Ok(true) => {}
                // The session ended since the lock was taken, and the lock with it.
                Ok(false) => tracing::warn!(
                    code = "session_lock_not_held",
                    "Advisory session lock was already released"
                ),
                // `query` closed the connection, which released the lock.
                Err(error) => tracing::warn!(
                    code = error.code,
                    "Advisory session lock released by closing its connection"
                ),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn pool(url: &str) -> PgPool {
        PgPoolOptions::new()
            .max_connections(1)
            .acquire_timeout(Duration::from_secs(2))
            .connect(url)
            .await
            .unwrap()
    }

    /// A held lock leaves a 1-connection shared pool free, excludes another
    /// process, another holder in this process and transaction-scoped locks
    /// on the same key, and is released on drop.
    #[tokio::test]
    #[ignore = "requires isolated localhost PostgreSQL"]
    async fn held_locks_exclude_everyone_without_holding_the_shared_pool() {
        let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
        let shared = pool(&url).await;
        let locks = SessionLocks::shared(&shared);
        assert!(Arc::ptr_eq(&locks, &SessionLocks::shared(&shared)));
        let key = LockKey::new(format!("session-lock-test:{}", uuid::Uuid::new_v4()), 5);

        let held = locks
            .lock(key.clone(), Duration::from_secs(5), "test_busy")
            .await
            .unwrap();
        tokio::time::timeout(
            Duration::from_secs(1),
            sqlx::query("SELECT 1").execute(&shared),
        )
        .await
        .expect("a held session lock must not hold the shared pool")
        .unwrap();

        // This process: refused while held, even though the session is the same.
        assert!(
            locks
                .try_lock(key.clone(), "test_busy")
                .await
                .unwrap()
                .is_none()
        );
        let refused = locks
            .lock(key.clone(), Duration::from_millis(200), "test_busy")
            .await
            .err()
            .expect("held in this process");
        assert_eq!(refused.code, "test_busy");

        // Another process and a transaction-scoped lock: refused.
        let elsewhere = SessionLocks::private(&shared);
        assert!(
            elsewhere
                .try_lock(key.clone(), "test_busy")
                .await
                .unwrap()
                .is_none()
        );
        let mut tx = shared.begin().await.unwrap();
        let taken: bool =
            sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtextextended($1,5))")
                .bind(&key.text)
                .fetch_one(&mut *tx)
                .await
                .unwrap();
        assert!(
            !taken,
            "a session lock must exclude transaction-scoped locks"
        );
        tx.rollback().await.unwrap();

        // Released on drop: another process takes it.
        drop(held);
        let taken = elsewhere
            .lock(key, Duration::from_secs(5), "test_busy")
            .await
            .unwrap();
        drop(taken);
    }
}
