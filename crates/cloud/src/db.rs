//! One capped PostgreSQL pool per process.
//!
//! Every long-running process (`serve`, `worker`, `billing-worker`,
//! `auth-worker`, ...) opens its connections here, once, and hands clones of
//! the same pool to every subsystem. The connection count is therefore fixed
//! by the process role (overridable with `ZUSE_CLOUD_DB_MAX_CONNECTIONS`),
//! not by how many subsystems happen to be enabled.
//!
//! A worker process may also hold one dedicated `LISTEN` connection (see
//! [`wake`]). It is counted separately in [`Budget::total`] and can be turned
//! off with `ZUSE_CLOUD_DB_LISTEN=false`.
//!
//! Chat bridge workers (Slack, Discord) serialize replicas with an advisory
//! lock held in a transaction for a whole delivery step, outside requests
//! included. Those lock transactions get their own pool, one connection per
//! enabled bridge, so they never take a connection from the shared pool.
//!
//! No code holds a shared-pool connection or transaction while it awaits
//! another acquire, network I/O or a long-running operation. With a pool
//! this small, two such holders deadlock it until the acquire timeout
//! (2026-12-19: plugin operations holding their advisory lock transactions).
//! Long-held connections get their own private pool instead:
//!
//! - `serve`'s `LISTEN` connection also carries automation notifications
//!   (`zuse_automation_work`), so no listener holds a shared connection;
//! - plugin operation locks are session advisory locks on one private
//!   connection (`<role>-plugin-lock`), opened on the first plugin
//!   operation and used only for each lock and unlock query.
//!
//! The app must connect to PostgreSQL directly: a transaction-pooling proxy
//! cannot deliver `LISTEN` notifications and breaks prepared statements.
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use std::{str::FromStr, time::Duration};

pub mod schema;
pub mod wake;

/// Connections kept open while idle are closed after this long.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// Connections are recycled after this long, so server-side state never grows unbounded.
pub const MAX_LIFETIME: Duration = Duration::from_secs(30 * 60);
/// An idle connection is pinged before reuse only after this long.
const PING_AFTER_IDLE: Duration = Duration::from_secs(15);
const MAX_CONFIGURED_CONNECTIONS: u32 = 64;
/// Upper bound for `ZUSE_CLOUD_EXECUTOR_DB_MAX_CONNECTIONS`.
const MAX_EXECUTOR_CONNECTIONS: u32 = 16;

/// Connections the plugin executor (a child process of `serve`) may open:
/// `ZUSE_CLOUD_EXECUTOR_DB_MAX_CONNECTIONS`, 1–16, default 1. The executor
/// runs every SDK and state statement on one pool of this size.
pub fn executor_connections(lookup: impl Fn(&str) -> Option<String>) -> anyhow::Result<u32> {
    match lookup("ZUSE_CLOUD_EXECUTOR_DB_MAX_CONNECTIONS")
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
    {
        None => Ok(1),
        Some(raw) => raw
            .parse::<u32>()
            .ok()
            .filter(|n| (1..=MAX_EXECUTOR_CONNECTIONS).contains(n))
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "Invalid ZUSE_CLOUD_EXECUTOR_DB_MAX_CONNECTIONS (expected 1..={MAX_EXECUTOR_CONNECTIONS})"
                )
            }),
    }
}

/// The long-running process a pool belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Serve,
    Gateway,
    Worker,
    BillingWorker,
    AuthWorker,
    ImageWorker,
    ProjectPreparationWorker,
    /// One-shot operator commands.
    Operator,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Serve => "serve",
            Self::Gateway => "gateway",
            Self::Worker => "worker",
            Self::BillingWorker => "billing-worker",
            Self::AuthWorker => "auth-worker",
            Self::ImageWorker => "image-worker",
            Self::ProjectPreparationWorker => "project-preparation-worker",
            Self::Operator => "operator",
        }
    }
    /// Pool connections when `ZUSE_CLOUD_DB_MAX_CONNECTIONS` is unset.
    ///
    /// The production set (`serve` + `worker` + `billing-worker` +
    /// `auth-worker`) is 6 + 3 + 2 + 1 = 12 pool connections, plus one
    /// `LISTEN` connection each for `serve`, `worker` and `auth-worker`: 15
    /// in total.
    pub const fn default_connections(self) -> u32 {
        match self {
            Self::Serve | Self::Gateway => 6,
            Self::Worker => 3,
            // One control connection plus one for delivery receipts, which
            // commit while the control transaction still holds its fence.
            Self::BillingWorker => 2,
            Self::ImageWorker | Self::ProjectPreparationWorker => 2,
            Self::AuthWorker | Self::Operator => 1,
        }
    }
    /// The fewest connections this role can run with.
    const fn minimum_connections(self) -> u32 {
        match self {
            // Serve keeps one read-only catalog connection and one for billing
            // receipts beside its shared pool.
            Self::Serve => 3,
            Self::Gateway | Self::BillingWorker => 2,
            _ => 1,
        }
    }
    /// Roles with background loops that sleep until woken.
    pub const fn listens(self) -> bool {
        matches!(self, Self::Serve | Self::Worker | Self::AuthWorker)
    }
    fn application_name(self) -> String {
        format!("zuse-cloud-{}", self.as_str())
    }
}

/// How many connections one process may hold, and how it waits for them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budget {
    pub role: Role,
    /// Pool connections, across every pool in the process.
    pub connections: u32,
    /// Whether the process holds one extra dedicated `LISTEN` connection.
    pub listen: bool,
    /// Connections of the plugin executor child process (`serve` with
    /// plugins enabled), outside this process's pools.
    pub executor: u32,
    /// Connections reserved for chat bridge worker locks (`serve` only): one
    /// per enabled bridge, outside the shared pool.
    pub worker_locks: u32,
    /// The plugin operation lock connection (`serve` with plugins enabled),
    /// opened lazily on the first plugin operation.
    pub plugin_lock: u32,
    pub acquire_timeout: Duration,
}

impl Budget {
    pub fn from_env(role: Role) -> anyhow::Result<Self> {
        Self::from_lookup(role, |name| std::env::var(name).ok())
    }
    /// Pure parser behind [`Self::from_env`].
    pub fn from_lookup(
        role: Role,
        lookup: impl Fn(&str) -> Option<String>,
    ) -> anyhow::Result<Self> {
        let value = |name: &str| {
            lookup(name)
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        };
        let connections = match value("ZUSE_CLOUD_DB_MAX_CONNECTIONS") {
            None => role.default_connections(),
            Some(raw) => raw
                .parse::<u32>()
                .ok()
                .filter(|n| (role.minimum_connections()..=MAX_CONFIGURED_CONNECTIONS).contains(n))
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "Invalid ZUSE_CLOUD_DB_MAX_CONNECTIONS for {} (expected {}..={})",
                        role.as_str(),
                        role.minimum_connections(),
                        MAX_CONFIGURED_CONNECTIONS
                    )
                })?,
        };
        let listen = match value("ZUSE_CLOUD_DB_LISTEN").as_deref() {
            None => role.listens(),
            Some("true") => role.listens(),
            Some("false") => false,
            Some(_) => anyhow::bail!("Invalid ZUSE_CLOUD_DB_LISTEN (expected true or false)"),
        };
        let executor = match role {
            Role::Serve if value("ZUSE_CLOUD_PLUGIN_ENCRYPTION_KEY").is_some() => {
                executor_connections(&lookup)?
            }
            _ => 0,
        };
        let worker_locks = match role {
            Role::Serve => ["ZUSE_SLACK_ENABLED", "ZUSE_DISCORD_ENABLED"]
                .into_iter()
                .filter(|name| value(name).as_deref() == Some("true"))
                .count() as u32,
            _ => 0,
        };
        let plugin_lock = u32::from(executor > 0);
        let acquire_timeout = match value("ZUSE_CLOUD_DB_ACQUIRE_TIMEOUT_MS") {
            None => Duration::from_secs(5),
            Some(raw) => raw
                .parse::<u64>()
                .ok()
                .filter(|ms| (100..=60_000).contains(ms))
                .map(Duration::from_millis)
                .ok_or_else(|| anyhow::anyhow!("Invalid ZUSE_CLOUD_DB_ACQUIRE_TIMEOUT_MS"))?,
        };
        Ok(Self {
            role,
            connections,
            listen,
            executor,
            worker_locks,
            plugin_lock,
            acquire_timeout,
        })
    }
    /// Connections reserved for the read-only catalog pool (serve and gateway only).
    pub fn read_only_connections(&self) -> u32 {
        match self.role {
            Role::Serve | Role::Gateway => (self.connections / 3).max(1),
            _ => 0,
        }
    }
    /// Connections reserved for billing delivery receipts. Checkout and export
    /// paths take a receipt connection while their control transaction is still
    /// open; a separate pool means they never wait on a connection they hold.
    pub fn receipt_connections(&self) -> u32 {
        match self.role {
            Role::BillingWorker | Role::Serve => 1,
            _ => 0,
        }
    }
    /// Connections in the shared writable pool.
    pub fn shared_connections(&self) -> u32 {
        self.connections - self.read_only_connections() - self.receipt_connections()
    }
    /// Every connection this process can open, including `LISTEN`, worker
    /// locks and the plugin lock.
    pub fn total(&self) -> u32 {
        self.connections + u32::from(self.listen) + self.worker_locks + self.plugin_lock
    }
    /// [`Self::total`] plus the plugin executor child's connections.
    pub fn total_with_executor(&self) -> u32 {
        self.total() + self.executor
    }
}

/// The pools of one process. Subsystems receive clones of these.
#[derive(Clone)]
pub struct ProcessDb {
    pub budget: Budget,
    /// Shared writable pool used by every subsystem.
    pub pool: PgPool,
    /// `default_transaction_read_only` catalog pool (serve and gateway).
    pub read_only: Option<PgPool>,
    /// Billing delivery receipts (serve and billing worker).
    pub receipts: Option<PgPool>,
    /// Chat bridge worker lock transactions (serve with Slack or Discord).
    pub worker_locks: Option<PgPool>,
    url: String,
}

impl ProcessDb {
    pub async fn connect(url: &str, budget: Budget) -> anyhow::Result<Self> {
        let pool = connect_pool(url, &budget, budget.shared_connections(), Kind::Shared).await?;
        let read_only = match budget.read_only_connections() {
            0 => None,
            n => Some(connect_pool(url, &budget, n, Kind::ReadOnly).await?),
        };
        let receipts = match budget.receipt_connections() {
            0 => None,
            n => Some(connect_pool(url, &budget, n, Kind::Shared).await?),
        };
        let worker_locks = match budget.worker_locks {
            0 => None,
            n => Some(connect_pool(url, &budget, n, Kind::WorkerLock).await?),
        };
        tracing::info!(
            role = budget.role.as_str(),
            shared = budget.shared_connections(),
            read_only = budget.read_only_connections(),
            receipts = budget.receipt_connections(),
            worker_locks = budget.worker_locks,
            plugin_lock = budget.plugin_lock,
            listen = budget.listen,
            total = budget.total(),
            executor = budget.executor,
            total_with_executor = budget.total_with_executor(),
            acquire_timeout_ms = budget.acquire_timeout.as_millis() as u64,
            "Database connection budget"
        );
        Ok(Self {
            budget,
            pool,
            read_only,
            receipts,
            worker_locks,
            url: url.to_owned(),
        })
    }
    /// Starts the dedicated `LISTEN` connection, or a disabled waker.
    pub async fn wakeups(&self) -> std::sync::Arc<wake::Wakeups> {
        if !self.budget.listen {
            return wake::Wakeups::disabled();
        }
        // Stale-listener alerts go through the shared pool: no extra connection.
        match wake::Wakeups::listen(&self.url, &self.budget, Some(self.pool.clone())).await {
            Ok(wakeups) => wakeups,
            Err(error) => {
                tracing::warn!(
                    code = "database_listen_unavailable",
                    error = %error,
                    "Database wakeups unavailable; using due-time scheduling and idle polling"
                );
                wake::Wakeups::disabled()
            }
        }
    }
    pub fn receipts_pool(&self) -> PgPool {
        self.receipts.clone().unwrap_or_else(|| self.pool.clone())
    }
    /// The pool chat bridge workers hold their lock transactions on. Falls
    /// back to the shared pool where none is reserved (tests, other roles).
    pub fn worker_lock_pool(&self) -> PgPool {
        self.worker_locks
            .clone()
            .unwrap_or_else(|| self.pool.clone())
    }
    pub fn url(&self) -> &str {
        &self.url
    }
    pub fn read_only_pool(&self) -> PgPool {
        self.read_only.clone().unwrap_or_else(|| self.pool.clone())
    }
}

/// A single-connection read-only pool for one-shot operator commands.
pub async fn read_only_pool(url: &str) -> anyhow::Result<PgPool> {
    let budget = Budget::from_lookup(Role::Operator, |_| None)?;
    connect_pool(url, &budget, 1, Kind::ReadOnly).await
}

/// A small writable pool for a different database URL than the process
/// database (operator commands, or a separately configured device database).
pub async fn dedicated_pool(url: &str, role: Role, max: u32) -> anyhow::Result<PgPool> {
    let budget = Budget::from_lookup(role, |_| None)?;
    connect_pool(url, &budget, max, Kind::Shared).await
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Shared,
    ReadOnly,
    WorkerLock,
}

pub(crate) fn connect_options(
    url: &str,
    application_name: &str,
) -> anyhow::Result<PgConnectOptions> {
    Ok(PgConnectOptions::from_str(url)
        .map_err(|_| anyhow::anyhow!("Invalid cloud PostgreSQL configuration"))?
        .application_name(application_name))
}

async fn connect_pool(url: &str, budget: &Budget, max: u32, kind: Kind) -> anyhow::Result<PgPool> {
    let name = match kind {
        Kind::Shared => budget.role.application_name(),
        Kind::WorkerLock => format!("{}-lock", budget.role.application_name()),
        Kind::ReadOnly => format!("{}-read", budget.role.application_name()),
    };
    let options = connect_options(url, &name)?;
    pool_options(budget, max, kind)
        .connect_with(options)
        .await
        .map_err(|_| anyhow::anyhow!("Cannot connect to cloud PostgreSQL"))
}

fn pool_options(budget: &Budget, max: u32, kind: Kind) -> PgPoolOptions {
    let read_only = kind == Kind::ReadOnly;
    // The billing writer always bounded its lock waits; keep that.
    let lock_timeout = budget.role == Role::BillingWorker;
    PgPoolOptions::new()
        .max_connections(max.max(1))
        .min_connections(u32::from(budget.role == Role::Serve && !read_only))
        .acquire_timeout(budget.acquire_timeout)
        .idle_timeout(IDLE_TIMEOUT)
        .max_lifetime(MAX_LIFETIME)
        .test_before_acquire(false)
        .before_acquire(|connection, metadata| {
            Box::pin(async move {
                // A recently used connection does not pay another round trip
                // before every query; an idle one is checked first.
                if metadata.idle_for >= PING_AFTER_IDLE {
                    use sqlx::Connection;
                    connection.ping().await?;
                }
                Ok(true)
            })
        })
        .after_connect(move |connection, _| {
            Box::pin(async move {
                if read_only {
                    sqlx::query("SET default_transaction_read_only = on")
                        .execute(&mut *connection)
                        .await?;
                }
                sqlx::query("SET statement_timeout = '10s'")
                    .execute(&mut *connection)
                    .await?;
                if lock_timeout {
                    sqlx::query("SET lock_timeout = '5s'")
                        .execute(&mut *connection)
                        .await?;
                }
                Ok(())
            })
        })
}

/// Backoff for a loop whose last database round failed (for example an
/// exhausted pool): doubles from `base` up to `cap`, never a tight retry.
pub fn failure_backoff(consecutive_failures: u32, base: Duration, cap: Duration) -> Duration {
    let shift = consecutive_failures.saturating_sub(1).min(16);
    base.saturating_mul(1u32 << shift).min(cap)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn budget(role: Role, env: &[(&str, &str)]) -> Budget {
        Budget::from_lookup(role, |name| {
            env.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        })
        .unwrap()
    }

    #[test]
    fn chat_bridge_locks_never_come_from_the_shared_pool() {
        let plain = budget(Role::Serve, &[]);
        let both = budget(
            Role::Serve,
            &[
                ("ZUSE_SLACK_ENABLED", "true"),
                ("ZUSE_DISCORD_ENABLED", "true"),
            ],
        );
        assert_eq!(plain.worker_locks, 0);
        assert_eq!(both.worker_locks, 2);
        // Enabling bridges adds lock connections beside the shared pool.
        assert_eq!(both.shared_connections(), plain.shared_connections());
        assert_eq!(both.total(), plain.total() + 2);
        let one = budget(Role::Serve, &[("ZUSE_DISCORD_ENABLED", "true")]);
        assert_eq!(one.worker_locks, 1);
        // Only `serve` runs the bridge workers.
        let worker = budget(Role::Worker, &[("ZUSE_SLACK_ENABLED", "true")]);
        assert_eq!(worker.worker_locks, 0);
    }

    #[test]
    fn plugin_operation_locks_never_come_from_the_shared_pool() {
        let plain = budget(Role::Serve, &[]);
        let plugins = budget(
            Role::Serve,
            &[("ZUSE_CLOUD_PLUGIN_ENCRYPTION_KEY", "configured")],
        );
        assert_eq!(plain.plugin_lock, 0);
        assert_eq!(plugins.plugin_lock, 1);
        assert_eq!(plugins.shared_connections(), plain.shared_connections());
        assert_eq!(plugins.total(), plain.total() + 1);
    }
}
