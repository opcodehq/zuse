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
//! No code holds a shared-pool connection or transaction while it awaits
//! another acquire, network I/O or a long-running operation. With a pool
//! this small, two such holders deadlock it until the acquire timeout
//! (2026-12-19, ZUSE-78: plugin operations, checkouts, GitHub deliveries
//! and device links holding advisory-lock transactions across upstream
//! calls). Code reads in a short transaction, calls out with no connection
//! held, then writes in another short transaction that re-checks what it
//! read. Long-held state gets one private connection instead:
//!
//! - `serve`'s `LISTEN` connection also carries automation notifications
//!   (`zuse_automation_work`), so no listener holds a shared connection;
//! - locks that span network calls or a whole worker step (plugin
//!   operations, chat bridge workers, device links, subscription webhooks,
//!   workspace member changes, GitHub deliveries) are session advisory
//!   locks on one private connection per process (`<role>-session-lock`,
//!   [`session_lock`]), opened on the first lock and used only for each
//!   lock and unlock query.
//!
//! `db::scope_lint::no_transaction_scope_awaits_anything_else` checks the source
//! for transactions and pool connections held across other awaits.
//!
//! The app must connect to PostgreSQL directly: a transaction-pooling proxy
//! cannot deliver `LISTEN` notifications and breaks prepared statements.
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use std::{str::FromStr, task::Poll, time::Duration};

pub(crate) mod chat_messages;
pub(crate) mod chat_row;
pub(crate) mod held;
pub(crate) mod message_rows;
pub mod schema;
#[cfg(test)]
mod scope_lint;
pub(crate) mod sealed;
pub mod session_lock;
#[cfg(test)]
mod sql_names_lint;
pub(crate) mod versions;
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
    /// The session lock connection (`serve` only, [`session_lock`]), opened
    /// lazily on the first lock. Plugin operations, chat bridge workers and
    /// every other lock that spans network calls share it.
    pub session_lock: u32,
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
        let session_lock = u32::from(role == Role::Serve);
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
            session_lock,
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
    /// Every connection this process can open, including `LISTEN` and the
    /// session lock connection.
    pub fn total(&self) -> u32 {
        self.connections + u32::from(self.listen) + self.session_lock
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
        tracing::info!(
            role = budget.role.as_str(),
            shared = budget.shared_connections(),
            read_only = budget.read_only_connections(),
            receipts = budget.receipt_connections(),
            session_lock = budget.session_lock,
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
    clean_on_release(PgPoolOptions::new())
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
                use sqlx::Executor;
                if read_only {
                    sqlx::query("SET default_transaction_read_only = on")
                        .execute(&mut *connection)
                        .await?;
                }
                // The second one is no limit for the code, which never waits
                // that long in a transaction: see `end_unknown_transaction`.
                connection
                    .execute(sqlx::raw_sql(
                        "SET statement_timeout = '10s'; \
                         SET idle_in_transaction_session_timeout = '5min'",
                    ))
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

/// A pool whose connections come back without an open transaction, as every
/// pool of the server's. A test that drops requests needs it as well.
pub fn clean_on_release(options: PgPoolOptions) -> PgPoolOptions {
    options.after_release(|connection, _| Box::pin(end_unknown_transaction(connection)))
}

/// End a transaction the driver does not know of before a connection is used
/// again. A request dropped while its `BEGIN` is on the way leaves one open.
/// What the next user of the connection wrote by itself would then be saved
/// only if somebody after it commits a transaction there, and its locks stay
/// until then.
///
/// The driver reads one answer from every connection that comes back, before
/// anybody else gets it. This is sent ahead of that and answered with it, so
/// it costs no round trip of its own: awaiting it here would hold each
/// connection for one more. With nothing open it does nothing and logs
/// nothing. An open transaction is ended by its `ROLLBACK`; the driver logs
/// "there is already a transaction in progress". In a failed transaction it
/// is refused, so the driver closes the connection, and logs that. Over TLS
/// the driver's close waits for the server to say something; it never does in
/// a failed transaction, so the server ends that one itself after 5 minutes
/// (`idle_in_transaction_session_timeout`) and the pool gets its place back.
/// No code here can leave one: it takes a statement after a dropped `BEGIN`.
async fn end_unknown_transaction(connection: &mut sqlx::PgConnection) -> Result<bool, sqlx::Error> {
    use sqlx::Connection;
    if connection.is_in_transaction() {
        return Ok(false);
    }
    // The first poll queues it, behind whatever is still unanswered.
    match futures::poll!(connection.begin_with("BEGIN; ROLLBACK")) {
        // No transaction is open after it, as wanted.
        Poll::Pending | Poll::Ready(Ok(_) | Err(sqlx::Error::BeginFailed)) => Ok(true),
        Poll::Ready(Err(error)) => Err(error),
    }
}

/// Something a loop does once in a while, not every time it looks for work.
#[derive(Clone, Default)]
pub struct Every(std::sync::Arc<std::sync::Mutex<Option<std::time::Instant>>>);
impl Every {
    /// Whether `period` passed since this last said so.
    pub fn due(&self, period: Duration) -> bool {
        let mut last = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let due = last.is_none_or(|at| at.elapsed() >= period);
        if due {
            *last = Some(std::time::Instant::now());
        }
        due
    }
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
    use sqlx::{Executor, Row};

    fn budget(role: Role, env: &[(&str, &str)]) -> Budget {
        Budget::from_lookup(role, |name| {
            env.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        })
        .unwrap()
    }

    #[test]
    fn locks_never_come_from_the_shared_pool() {
        let plain = budget(Role::Serve, &[]);
        let everything = budget(
            Role::Serve,
            &[
                ("ZUSE_SLACK_ENABLED", "true"),
                ("ZUSE_DISCORD_ENABLED", "true"),
                ("ZUSE_CLOUD_PLUGIN_ENCRYPTION_KEY", "configured"),
            ],
        );
        // One session lock connection beside the shared pool, whatever is
        // enabled: plugins and both chat bridges share it.
        assert_eq!(plain.session_lock, 1);
        assert_eq!(everything.session_lock, 1);
        assert_eq!(everything.shared_connections(), plain.shared_connections());
        assert_eq!(everything.total(), plain.total());
        assert_eq!(plain.total(), plain.connections + 2);
        // Only `serve` takes these locks.
        let worker = budget(Role::Worker, &[("ZUSE_SLACK_ENABLED", "true")]);
        assert_eq!(worker.session_lock, 0);
    }

    /// 2026-12-24, `sqlstate 25001` on staging and in production: a client
    /// that disconnected while its request's `BEGIN` was on the way left the
    /// transaction open on the pooled connection. The next request's write
    /// was then not saved.
    #[tokio::test]
    #[ignore = "requires isolated localhost PostgreSQL"]
    async fn a_request_dropped_during_begin_leaves_no_transaction_open() {
        let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
        let budget = budget(Role::Serve, &[]);
        let connect = async || {
            pool_options(&budget, 1, Kind::Shared)
                .connect(&url)
                .await
                .unwrap()
        };
        let (pool, other) = (connect().await, connect().await);
        let table = format!("dropped_begin_{}", uuid::Uuid::new_v4().simple());
        sqlx::raw_sql(&format!("CREATE TABLE {table}(n integer)"))
            .execute(&other)
            .await
            .unwrap();
        for n in 1..=20i32 {
            let mut begin = Box::pin(pool.begin());
            // Sent, and not answered yet.
            for _ in 0..n % 3 + 1 {
                if futures::poll!(&mut begin).is_ready() {
                    break;
                }
            }
            drop(begin);
            sqlx::query(&format!("INSERT INTO {table} VALUES($1)"))
                .bind(n)
                .execute(&pool)
                .await
                .unwrap();
            let saved: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
                .fetch_one(&other)
                .await
                .unwrap();
            assert_eq!(saved, i64::from(n), "the write is saved at once");
            // As the reads of a conversation begin.
            let mut tx = pool.begin().await.unwrap();
            sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
                .execute(&mut *tx)
                .await
                .unwrap();
            tx.rollback().await.unwrap();
        }
        sqlx::raw_sql(&format!("DROP TABLE {table}"))
            .execute(&other)
            .await
            .unwrap();
    }

    /// What the process logs from here on, on this thread.
    fn logged() -> (
        std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
        tracing::subscriber::DefaultGuard,
    ) {
        #[derive(Clone, Default)]
        struct Log(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
        impl std::io::Write for Log {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let log = Log::default();
        let lines = log.0.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::WARN)
            .with_writer(move || log.clone())
            .finish();
        (lines, tracing::subscriber::set_default(subscriber))
    }

    /// DB-7: whatever state a connection comes back in, the next user gets
    /// one with no transaction open and with its session settings and locks.
    /// Finding a transaction logs one line, and ordinary use none.
    #[tokio::test]
    #[ignore = "requires isolated localhost PostgreSQL"]
    async fn a_connection_that_comes_back_in_a_transaction_is_clean_or_closed() {
        let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
        for (role, kind, setting, value) in [
            (Role::Serve, Kind::Shared, "statement_timeout", "10s"),
            (
                Role::Serve,
                Kind::ReadOnly,
                "default_transaction_read_only",
                "on",
            ),
            (Role::BillingWorker, Kind::Shared, "lock_timeout", "5s"),
        ] {
            let (log, _logging) = logged();
            let pool = pool_options(&budget(role, &[]), 1, kind)
                .connect(&url)
                .await
                .unwrap();
            // The connection's process, its setting, whether the next
            // statement is in a transaction, and the session locks it holds.
            let stands = async || {
                let mut connection = pool.acquire().await.unwrap();
                let rows = connection
                    .fetch_all(sqlx::raw_sql(&format!(
                        "SELECT pg_backend_pid(), current_setting('{setting}'), \
                         now() <> statement_timestamp(), (SELECT count(*) FROM pg_locks \
                         WHERE locktype='advisory' AND pid=pg_backend_pid())"
                    )))
                    .await
                    .unwrap();
                let row = &rows[0];
                assert_eq!(row.get::<&str, _>(1), value);
                assert!(!row.get::<bool, _>(2), "no transaction is open");
                (row.get::<i32, _>(0), row.get::<i64, _>(3))
            };
            let lines = || {
                let text = String::from_utf8(std::mem::take(&mut *log.lock().unwrap())).unwrap();
                text.lines().map(str::to_owned).collect::<Vec<_>>()
            };
            let leave = async |statements: &[&'static str]| {
                let mut connection = pool.acquire().await.unwrap();
                for statement in statements {
                    // One of them fails on purpose.
                    let _ = connection.execute(sqlx::raw_sql(statement)).await;
                }
            };

            leave(&["SELECT pg_advisory_lock(pg_backend_pid())"]).await;
            let first = stands().await;
            assert_eq!(first.1, 1);
            let limit: String =
                sqlx::query_scalar("SELECT current_setting('idle_in_transaction_session_timeout')")
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            assert_eq!(limit, "5min");
            // Ordinary use, also a transaction dropped after an error, which
            // the driver knows of and ends itself.
            for _ in 0..3 {
                let mut tx = pool.begin().await.unwrap();
                tx.execute("SELECT 1").await.unwrap();
                tx.commit().await.unwrap();
                let mut tx = pool.begin().await.unwrap();
                tx.execute("SELECT 1/0").await.unwrap_err();
                drop(tx);
                assert_eq!(stands().await, first);
            }
            assert_eq!(lines(), [""; 0]);

            leave(&["BEGIN", "SELECT 1"]).await;
            assert_eq!(stands().await, first, "ended, and used again");
            let found = lines();
            assert_eq!(found.len(), 1, "{found:?}");
            assert!(found[0].contains("there is already a transaction in progress"));

            leave(&[
                "SET idle_in_transaction_session_timeout = '200ms'",
                "BEGIN",
                "SELECT 1/0",
            ])
            .await;
            let (process, locks) = stands().await;
            assert_ne!(process, first.0, "closed, and a new one opened");
            assert_eq!(locks, 0);
            let found = lines();
            assert_eq!(found.len(), 1, "{found:?}");
            assert!(found[0].contains("current transaction is aborted"));
        }
    }
}
