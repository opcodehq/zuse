//! The cross-process lock of plugin management operations.
//!
//! Plugin operations of one tenant must not interleave across processes:
//! `serve`, the operator CLI and the old and new `serve` of a deploy overlap
//! may all run them. The lock is a PostgreSQL *session* advisory lock on key
//! `plugin-operation:<tenant>`, held on the process's session lock
//! connection (`<application name>-session-lock`, see
//! [`crate::db::session_lock`]) that opens lazily on the first lock.
//!
//! An operation runs for seconds and may call upstream servers, so the lock
//! must never pin a connection of the shared pool: in December 2026 two
//! concurrent operations each held a shared-pool transaction for their
//! advisory lock and then waited for a third connection, deadlocking a
//! 3-connection pool for the full acquire timeout. The lock connection is
//! used only for the instant of each `pg_try_advisory_lock` or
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
use crate::{
    db::session_lock::{LockKey, SessionLock, SessionLocks},
    error::ApiError,
};
use sqlx::PgPool;
use std::{sync::Arc, time::Duration};

/// Longest wait for another process to release a tenant's lock before the
/// operation is refused with `plugins_busy`.
const WAIT: Duration = Duration::from_secs(10);

/// This process's plugin operation locks, on its session lock connection.
pub(super) struct OperationLocks {
    locks: Arc<SessionLocks>,
    wait: Duration,
}

/// One held `plugin-operation:<tenant>` lock; released when dropped.
pub(super) type OperationLock = SessionLock;

impl OperationLocks {
    /// The process's session locks for `shared`'s database. Nothing connects
    /// until the first lock.
    pub fn new(shared: &PgPool) -> Self {
        Self {
            locks: SessionLocks::shared(shared),
            wait: WAIT,
        }
    }

    /// Takes the lock of `tenant`, waiting up to 10 seconds for another
    /// process to release it. Operations of this process on one tenant
    /// stack: their in-process tenant fences order them.
    pub async fn lock(&self, tenant: &str) -> Result<OperationLock, ApiError> {
        self.locks
            .lock_stacking(
                LockKey::new(format!("plugin-operation:{tenant}"), 0),
                self.wait,
                "plugins_busy",
            )
            .await
    }
}

#[cfg(test)]
impl OperationLocks {
    /// Locks on a connection of their own, as another process would hold.
    pub fn with_wait(shared: &PgPool, wait: Duration) -> Self {
        Self {
            locks: Arc::new(SessionLocks::private(shared)),
            wait,
        }
    }
}
