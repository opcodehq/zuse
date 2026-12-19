//! The cross-process lock of plugin management operations.
//!
//! Plugin operations of one tenant must not interleave across processes:
//! `serve`, the operator CLI and the old and new `serve` of a deploy overlap
//! may all run them. The lock is a PostgreSQL *session* advisory lock on key
//! `plugin-operation:<tenant>`, held on one private connection
//! (`<application name>-plugin-lock`) that this process opens lazily on its
//! first plugin operation.
//!
//! An operation runs for seconds and may call upstream servers, so the lock
//! must never pin a connection of the shared pool: in December 2026 two
//! concurrent operations each held a shared-pool transaction for their
//! advisory lock and then waited for a third connection, deadlocking a
//! 3-connection pool for the full acquire timeout. Here the private
//! connection is used only for the instant of each `pg_try_advisory_lock` or
//! `pg_advisory_unlock` query, so any number of operations share it.
//!
//! Session and transaction advisory locks on the same key exclude each
//! other, so code that takes the key with `pg_advisory_xact_lock` inside its
//! own transaction (the personal workspace migration, a member leaving a
//! workspace) still waits for an operation holding it here, and vice versa.
//!
//! Session locks stack: a session that takes a key twice must release it
//! twice. Every successful lock is paired with exactly one unlock (on drop
//! of [`OperationLock`]), so two operations of this process on one key, as
//! can happen when one's unlock is still in flight as the next one locks,
//! keep it held until both have released it. If the connection dies, the
//! server drops every lock it held; operations keep their in-process tenant
//! fences, and row locks keep each statement's writes consistent.
use crate::error::ApiError;
use sqlx::{PgPool, postgres::PgPoolOptions};
use std::time::Duration;
use tokio::time::Instant;

/// Longest wait for another process to release a tenant's lock before the
/// operation is refused with `plugins_busy`.
const WAIT: Duration = Duration::from_secs(10);
const FIRST_RETRY: Duration = Duration::from_millis(50);
const LAST_RETRY: Duration = Duration::from_millis(500);
/// One lock or unlock query, including waiting for the private connection.
const QUERY_TIMEOUT: Duration = Duration::from_secs(5);

/// This process's plugin operation locks, on one lazily opened connection.
pub(super) struct OperationLocks {
    pool: PgPool,
    wait: Duration,
}

/// One held `plugin-operation:<tenant>` lock; released when dropped.
pub(super) struct OperationLock {
    pool: PgPool,
    key: String,
}

impl OperationLocks {
    /// A private single-connection pool with `shared`'s connection settings.
    /// Nothing connects until the first lock.
    pub fn new(shared: &PgPool) -> Self {
        let options = shared.connect_options();
        let name = format!(
            "{}-plugin-lock",
            options.get_application_name().unwrap_or("zuse-cloud")
        );
        let options = (*options).clone().application_name(&name);
        Self {
            pool: PgPoolOptions::new()
                .max_connections(1)
                .min_connections(0)
                .acquire_timeout(QUERY_TIMEOUT)
                // A recycled connection would drop the locks it holds.
                .idle_timeout(None)
                .max_lifetime(None)
                .connect_lazy_with(options),
            wait: WAIT,
        }
    }

    /// Takes the lock of `tenant`, waiting up to 10 seconds for another
    /// process to release it.
    ///
    /// The attempt runs in its own task: a caller that gives up (a closed
    /// request) never leaves a lock taken with nobody to release it.
    pub async fn lock(&self, tenant: &str) -> Result<OperationLock, ApiError> {
        let pool = self.pool.clone();
        let key = format!("plugin-operation:{tenant}");
        let wait = self.wait;
        let (sender, receiver) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            // A lock nobody received is released by its drop.
            let _ = sender.send(acquire(pool, key, wait).await);
        });
        receiver
            .await
            .unwrap_or_else(|_| Err(ApiError::unavailable("plugins_busy")))
    }
}

async fn acquire(pool: PgPool, key: String, wait: Duration) -> Result<OperationLock, ApiError> {
    let deadline = Instant::now() + wait;
    let mut retry = FIRST_RETRY;
    loop {
        if query(
            &pool,
            "SELECT pg_try_advisory_lock(hashtextextended($1,0))",
            &key,
        )
        .await?
        {
            return Ok(OperationLock { pool, key });
        }
        if Instant::now() + retry > deadline {
            tracing::warn!(
                code = "plugins_busy",
                wait_ms = wait.as_millis() as u64,
                "Plugin operation lock held elsewhere; refusing the operation"
            );
            return Err(ApiError::unavailable("plugins_busy"));
        }
        tokio::time::sleep(retry).await;
        retry = (retry * 2).min(LAST_RETRY);
    }
}

/// Runs one lock query on the private connection, holding it only for the
/// query. A connection that fails or hangs is closed, which releases every
/// lock it held instead of leaving them behind on a stuck session.
async fn query(pool: &PgPool, sql: &'static str, key: &str) -> Result<bool, ApiError> {
    let mut connection = pool
        .acquire()
        .await
        .map_err(ApiError::unavailable_because("plugins_busy"))?;
    let result = tokio::time::timeout(
        QUERY_TIMEOUT,
        sqlx::query_scalar::<_, bool>(sql)
            .bind(key)
            .fetch_one(&mut *connection),
    )
    .await;
    match result {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => {
            connection.close_on_drop();
            Err(ApiError::unavailable_because("plugins_busy")(error))
        }
        Err(_) => {
            connection.close_on_drop();
            Err(ApiError::unavailable("plugins_busy"))
        }
    }
}

impl Drop for OperationLock {
    fn drop(&mut self) {
        let pool = self.pool.clone();
        let key = std::mem::take(&mut self.key);
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            // No runtime left: the process is exiting and its connection with it.
            return;
        };
        runtime.spawn(async move {
            match query(
                &pool,
                "SELECT pg_advisory_unlock(hashtextextended($1,0))",
                &key,
            )
            .await
            {
                Ok(true) => {}
                // The session ended since the lock was taken, and the lock with it.
                Ok(false) => tracing::warn!(
                    code = "plugin_lock_not_held",
                    "Plugin operation lock was already released"
                ),
                // `query` closed the connection, which released the lock.
                Err(error) => tracing::warn!(
                    code = error.code,
                    "Plugin operation lock released by closing its connection"
                ),
            }
        });
    }
}

#[cfg(test)]
impl OperationLocks {
    pub fn with_wait(shared: &PgPool, wait: Duration) -> Self {
        Self {
            wait,
            ..Self::new(shared)
        }
    }
}
