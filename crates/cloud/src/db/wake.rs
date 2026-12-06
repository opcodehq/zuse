//! Wakeups for background loops.
//!
//! Loops sleep until the earliest of:
//! - a PostgreSQL `NOTIFY` saying matching work was created or rescheduled
//!   (triggers from migrations `0043_work_wakeups.sql` and
//!   `0045_auth_wakeups.sql`),
//! - the next known due time of their work (`due_at`, `next_attempt_at`,
//!   lease expiry), or
//! - an idle fallback timer.
//!
//! `NOTIFY` is only a latency optimisation. A lost notification, a dropped
//! `LISTEN` connection or `ZUSE_CLOUD_DB_LISTEN=false` only delays work until
//! its due time or the idle timer; correctness never depends on delivery.
//!
//! The `LISTEN` connection heals itself: it notifies its own channel every
//! [`Heartbeat::interval`], and a heartbeat that does not come back within
//! [`Heartbeat::timeout`] (for example on a half-open TCP connection the
//! client cannot otherwise detect) replaces the connection and wakes every
//! loop with [`Work::All`].
use super::Budget;
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgListener, PgPoolOptions},
};
use std::{
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{sync::broadcast, time::Instant};

/// Channel prefix; the schema name follows so staging and production sharing
/// one database never wake each other.
pub const CHANNEL_PREFIX: &str = "zuse_cloud_work:";

/// What kind of work a notification announces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Work {
    Jobs,
    TaskDrain,
    Recreation,
    MachineImages,
    ProjectCache,
    AccountEvents,
    /// A command mailbox revision changed.
    Mailbox,
    /// Credential worker: a sign-in or proposal became claimable, a refresh
    /// started, or a refresh result went stale (migration 0045).
    Auth,
    /// An account's shared-credit hold turned on; its online computers should
    /// be paused (trigger from optional migration `0047_billing_wakeups.sql`).
    IdleSleep,
    /// A plugin connection or custom server row changed (migration
    /// `0046_plugin_wakeups.sql`); cached plugin views must be re-read.
    Plugins,
    /// An archived computer's deletion due time appeared or moved earlier
    /// (migration `0050_archive_machine_deletion.sql`).
    ArchiveRetention,
    /// A computer request was made, decided, claimed, finished or stopped
    /// (sent by the API with its `computer-request` hint); bridge long-polls
    /// re-read.
    Bridge,
    /// Notifications may have been missed (listener reconnected or lagged).
    All,
}

impl Work {
    pub fn parse(payload: &str) -> Option<Self> {
        Some(match payload {
            "jobs" => Self::Jobs,
            "task_drain" => Self::TaskDrain,
            "recreation" => Self::Recreation,
            "machine_images" => Self::MachineImages,
            "project_cache" => Self::ProjectCache,
            "account_events" => Self::AccountEvents,
            "mailbox" => Self::Mailbox,
            "auth" => Self::Auth,
            "idle_sleep" => Self::IdleSleep,
            "plugins" => Self::Plugins,
            "archive_retention" => Self::ArchiveRetention,
            "bridge" => Self::Bridge,
            _ => return None,
        })
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Jobs => "jobs",
            Self::TaskDrain => "task_drain",
            Self::Recreation => "recreation",
            Self::MachineImages => "machine_images",
            Self::ProjectCache => "project_cache",
            Self::AccountEvents => "account_events",
            Self::Mailbox => "mailbox",
            Self::Auth => "auth",
            Self::IdleSleep => "idle_sleep",
            Self::Plugins => "plugins",
            Self::ArchiveRetention => "archive_retention",
            Self::Bridge => "bridge",
            Self::All => "all",
        }
    }
    fn matches(self, interest: &[Work]) -> bool {
        self == Self::All || interest.contains(&self)
    }
}

/// The channel name for one schema, truncated like PostgreSQL truncates identifiers.
pub fn channel(schema: &str) -> String {
    let mut name = format!("{CHANNEL_PREFIX}{schema}");
    while name.len() > 63 {
        name.pop();
    }
    name
}

/// Payload prefix of the listener's own liveness notifications. Every
/// listener ignores heartbeats; each one only waits for its own token.
pub const HEARTBEAT_PREFIX: &str = "heartbeat:";

/// Longest sleep for loops while the `LISTEN` connection is down or being
/// replaced, so wakeups missed in that window cost at most this long.
pub const DEGRADED_POLL: Duration = Duration::from_secs(2);

/// Operator alert kind raised when a listener stays unhealthy.
pub const STALE_ALERT_KIND: &str = "database-listen:stale";

/// How the listener proves its connection still delivers notifications.
///
/// The client cannot see a half-open TCP connection (sqlx exposes no socket
/// keepalive and the listener only ever reads), so the listener notifies its
/// own channel every `interval` and expects the notification back within
/// `timeout`. A send that hangs or a heartbeat that never arrives marks the
/// connection stale: it is abandoned and a fresh one opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Heartbeat {
    pub interval: Duration,
    pub timeout: Duration,
    /// Unhealthy this long (no delivered heartbeat and no working
    /// connection) raises an operator alert.
    pub alert_after: Duration,
}

impl Heartbeat {
    pub const DEFAULT: Self = Self {
        interval: Duration::from_secs(30),
        timeout: Duration::from_secs(10),
        alert_after: Duration::from_secs(120),
    };
}

/// Fan-out of database notifications to the loops of one process.
pub struct Wakeups {
    sender: broadcast::Sender<Work>,
    enabled: bool,
    /// The listener is stale or reconnecting; loops should not rely on it.
    degraded: AtomicBool,
}

impl Wakeups {
    fn new(enabled: bool, capacity: usize) -> Self {
        Self {
            sender: broadcast::channel(capacity).0,
            enabled,
            degraded: AtomicBool::new(false),
        }
    }
    /// No `LISTEN` connection: loops rely on due times and the idle timer.
    pub fn disabled() -> Arc<Self> {
        Arc::new(Self::new(false, 1))
    }
    pub fn enabled(&self) -> bool {
        self.enabled
    }
    /// The listener is enabled but currently not known to deliver.
    pub fn degraded(&self) -> bool {
        self.degraded.load(Ordering::Acquire)
    }
    /// `wait`, shortened to [`DEGRADED_POLL`] while the listener is degraded.
    pub fn bounded(&self, wait: Duration) -> Duration {
        if self.degraded() {
            wait.min(DEGRADED_POLL)
        } else {
            wait
        }
    }
    pub fn subscribe(&self) -> broadcast::Receiver<Work> {
        self.sender.subscribe()
    }
    /// In-process wake for loops of this process (also used by tests).
    pub fn notify(&self, work: Work) {
        let _ = self.sender.send(work);
    }
    /// Opens one dedicated connection (`<role>-listen`) and forwards
    /// notifications for this schema until the process exits. A stale or
    /// lost connection is replaced; an operator alert is written through
    /// `alerts` (an existing pool, never a new connection) if the listener
    /// stays unhealthy for [`Heartbeat::alert_after`].
    pub async fn listen(
        url: &str,
        budget: &Budget,
        alerts: Option<PgPool>,
    ) -> anyhow::Result<Arc<Self>> {
        let options =
            super::connect_options(url, &format!("zuse-cloud-{}-listen", budget.role.as_str()))?;
        Self::listen_options(options, budget.acquire_timeout, Heartbeat::DEFAULT, alerts).await
    }
    /// [`Self::listen`] with explicit connection options and heartbeat.
    pub async fn listen_options(
        options: PgConnectOptions,
        acquire_timeout: Duration,
        heartbeat: Heartbeat,
        alerts: Option<PgPool>,
    ) -> anyhow::Result<Arc<Self>> {
        let source = Source::Options {
            options,
            acquire_timeout,
        };
        Self::start(source, heartbeat, alerts).await
    }
    /// [`Self::listen`] on a caller-provided single-connection pool. A stale
    /// connection goes back to that pool, so production uses
    /// [`Self::listen_options`], which abandons it with a private pool.
    pub async fn listen_with(pool: PgPool) -> anyhow::Result<Arc<Self>> {
        Self::start(Source::Pool(pool), Heartbeat::DEFAULT, None).await
    }
    async fn start(
        source: Source,
        heartbeat: Heartbeat,
        alerts: Option<PgPool>,
    ) -> anyhow::Result<Arc<Self>> {
        let session = source.open(heartbeat).await?;
        let wakeups = Arc::new(Self::new(true, 256));
        let listener = Listener {
            wakeups: Arc::downgrade(&wakeups),
            source,
            heartbeat,
            alerts,
            token: format!("{HEARTBEAT_PREFIX}{}:", uuid::Uuid::new_v4().simple()),
            sent: 0,
        };
        tokio::spawn(listener.run(session));
        Ok(wakeups)
    }
}

/// Where the listener's connection comes from.
enum Source {
    /// A private single-connection pool per connection, closed with it, so
    /// a stale socket is never reused.
    Options {
        options: PgConnectOptions,
        acquire_timeout: Duration,
    },
    /// A caller's pool (tests).
    Pool(PgPool),
}

/// One `LISTEN` connection.
struct Session {
    listener: PgListener,
    channel: String,
    /// The private pool to close with this session, if any.
    owned: Option<PgPool>,
    /// The backend serving this session, for logs.
    pid: i32,
}

impl Source {
    fn application_name(&self) -> String {
        match self {
            Self::Options { options, .. } => options.get_application_name().unwrap_or("").into(),
            Self::Pool(pool) => pool
                .connect_options()
                .get_application_name()
                .unwrap_or("")
                .into(),
        }
    }
    /// Opens and subscribes a connection, bounded in time: a network that
    /// silently drops packets must not hang the reconnect loop.
    async fn open(&self, heartbeat: Heartbeat) -> anyhow::Result<Session> {
        let (pool, owned, acquire_timeout) = match self {
            Self::Options {
                options,
                acquire_timeout,
            } => {
                let pool = PgPoolOptions::new()
                    .max_connections(1)
                    .min_connections(0)
                    .acquire_timeout(*acquire_timeout)
                    .idle_timeout(None)
                    .max_lifetime(None)
                    .connect_lazy_with(options.clone());
                (pool.clone(), Some(pool), *acquire_timeout)
            }
            Self::Pool(pool) => (pool.clone(), None, pool.options().get_acquire_timeout()),
        };
        let subscribe = async {
            let mut listener = PgListener::connect_with(&pool).await?;
            listener.ignore_pool_close_event(true);
            // Reconnecting is ours: a fresh session replaces a lost one.
            listener.eager_reconnect(false);
            let (schema, pid): (String, i32) =
                sqlx::query_as("SELECT current_schema(), pg_backend_pid()")
                    .fetch_one(&mut listener)
                    .await?;
            let channel = channel(&schema);
            listener.listen(&channel).await?;
            Ok::<_, sqlx::Error>((listener, channel, pid))
        };
        match tokio::time::timeout(acquire_timeout + heartbeat.timeout, subscribe).await {
            Ok(Ok((listener, channel, pid))) => Ok(Session {
                listener,
                channel,
                owned,
                pid,
            }),
            failed => {
                close_pool(owned);
                match failed {
                    Ok(Err(error)) => Err(error.into()),
                    _ => Err(anyhow::anyhow!("database listen connection timed out")),
                }
            }
        }
    }
}

impl Session {
    /// Abandons the connection. Its socket may be half-open, so nothing
    /// here waits for the server.
    fn close(self) {
        drop(self.listener);
        close_pool(self.owned);
    }
}

fn close_pool(pool: Option<PgPool>) {
    if let Some(pool) = pool {
        tokio::spawn(async move {
            let _ = tokio::time::timeout(Duration::from_secs(5), pool.close()).await;
        });
    }
}

/// Why a session ended.
enum Ended {
    /// The heartbeat was not delivered (or could not be sent) in time.
    Stale(&'static str),
    /// The connection reported an error or closed.
    Lost(Option<sqlx::Error>),
}

struct Listener {
    wakeups: Weak<Wakeups>,
    source: Source,
    heartbeat: Heartbeat,
    alerts: Option<PgPool>,
    /// This process's heartbeat payload prefix.
    token: String,
    sent: u64,
}

impl Listener {
    async fn run(mut self, mut session: Session) {
        let name = self.source.application_name();
        let mut healthy_at = Instant::now();
        let mut alerted = false;
        loop {
            let ended = self.serve(&mut session, &mut healthy_at).await;
            let pid = session.pid;
            session.close();
            let Some(ended) = ended else { return };
            let Some(wakeups) = self.wakeups.upgrade() else {
                return;
            };
            wakeups.degraded.store(true, Ordering::Release);
            match ended {
                Ended::Stale(cause) => tracing::warn!(
                    code = "database_listen_stale",
                    application_name = %name,
                    backend_pid = pid,
                    cause,
                    "Database wakeups stopped arriving; reconnecting"
                ),
                Ended::Lost(error) => tracing::warn!(
                    code = "database_listen_failed",
                    application_name = %name,
                    backend_pid = pid,
                    error = error.map(|e| e.to_string()).unwrap_or_else(|| "connection closed".into()),
                    "Database wakeups interrupted; reconnecting"
                ),
            }
            // Anything sent since the last delivered heartbeat may be lost.
            wakeups.notify(Work::All);
            drop(wakeups);
            let mut failures = 0u32;
            session = loop {
                match self.source.open(self.heartbeat).await {
                    Ok(session) => break session,
                    Err(error) => {
                        failures = failures.saturating_add(1);
                        let wait = super::failure_backoff(
                            failures,
                            Duration::from_secs(1),
                            Duration::from_secs(30),
                        );
                        tracing::warn!(
                            code = "database_listen_failed",
                            application_name = %name,
                            error = %error,
                            retry_ms = wait.as_millis() as u64,
                            "Database wakeups reconnect failed"
                        );
                        if !alerted && healthy_at.elapsed() >= self.heartbeat.alert_after {
                            alerted = self.raise_alert(&name, healthy_at.elapsed()).await;
                        }
                        tokio::time::sleep(wait).await;
                        let Some(wakeups) = self.wakeups.upgrade() else {
                            return;
                        };
                        // Loops poll on their own; keep caches from aging.
                        wakeups.notify(Work::All);
                    }
                }
            };
            healthy_at = Instant::now();
            let Some(wakeups) = self.wakeups.upgrade() else {
                return;
            };
            wakeups.degraded.store(false, Ordering::Release);
            tracing::warn!(
                code = "database_listen_reconnected",
                application_name = %name,
                backend_pid = session.pid,
                attempts = failures + 1,
                "Database wakeups reconnected"
            );
            // Anything sent while reconnecting was lost.
            wakeups.notify(Work::All);
            drop(wakeups);
            if alerted {
                self.resolve_alert(&name).await;
                alerted = false;
            }
        }
    }

    /// Forwards notifications until the session goes stale or fails;
    /// `None` once the [`Wakeups`] is dropped.
    async fn serve(&mut self, session: &mut Session, healthy_at: &mut Instant) -> Option<Ended> {
        let mut next_send = Instant::now() + self.heartbeat.interval;
        // The outstanding heartbeat and when it must have arrived.
        let mut awaiting: Option<(String, Instant)> = None;
        loop {
            let deadline = awaiting.as_ref().map_or(next_send, |(_, at)| *at);
            tokio::select! {
                // Cancel-safe: with eager reconnect off, `try_recv` only
                // reads whole messages from the open connection.
                received = session.listener.try_recv() => {
                    let wakeups = self.wakeups.upgrade()?;
                    match received {
                        Ok(Some(notification)) => {
                            let payload = notification.payload();
                            if payload.starts_with(HEARTBEAT_PREFIX) {
                                if awaiting.as_ref().is_some_and(|(sent, _)| sent == payload) {
                                    awaiting = None;
                                    *healthy_at = Instant::now();
                                    next_send = *healthy_at + self.heartbeat.interval;
                                }
                                continue;
                            }
                            match Work::parse(payload) {
                                Some(work) => wakeups.notify(work),
                                None => tracing::debug!(payload, "Ignored unknown database wakeup"),
                            }
                        }
                        Ok(None) => return Some(Ended::Lost(None)),
                        Err(error) => return Some(Ended::Lost(Some(error))),
                    }
                }
                _ = tokio::time::sleep_until(deadline) => {
                    if self.wakeups.strong_count() == 0 {
                        return None;
                    }
                    if awaiting.is_some() {
                        return Some(Ended::Stale("heartbeat_not_delivered"));
                    }
                    self.sent += 1;
                    let payload = format!("{}{}", self.token, self.sent);
                    let started = Instant::now();
                    let send = sqlx::query("SELECT pg_notify($1, $2)")
                        .bind(&session.channel)
                        .bind(&payload)
                        .execute(&mut session.listener);
                    match tokio::time::timeout(self.heartbeat.timeout, send).await {
                        Ok(Ok(_)) => awaiting = Some((payload, started + self.heartbeat.timeout)),
                        Ok(Err(error)) => return Some(Ended::Lost(Some(error))),
                        Err(_) => return Some(Ended::Stale("heartbeat_send_timed_out")),
                    }
                }
            }
        }
    }

    async fn raise_alert(&self, name: &str, unhealthy: Duration) -> bool {
        let summary = format!(
            "Database wakeups for {name} have been down for {}s; loops are polling",
            unhealthy.as_secs()
        );
        tracing::warn!(
            kind = STALE_ALERT_KIND,
            subject = name,
            summary,
            "Operator alert"
        );
        let Some(pool) = &self.alerts else {
            return true;
        };
        let details = serde_json::json!({ "unhealthySeconds": unhealthy.as_secs() });
        let write = sqlx::query("INSERT INTO zuse_rust_operator_alerts(kind,subject,summary,details,first_seen_at,last_seen_at) VALUES($1,$2,$3,$4,$5,$5) ON CONFLICT (kind,subject) DO UPDATE SET summary=EXCLUDED.summary,details=EXCLUDED.details,last_seen_at=EXCLUDED.last_seen_at,occurrences=zuse_rust_operator_alerts.occurrences+1,first_seen_at=CASE WHEN zuse_rust_operator_alerts.resolved_at IS NULL THEN zuse_rust_operator_alerts.first_seen_at ELSE EXCLUDED.first_seen_at END,resolved_at=NULL")
            .bind(STALE_ALERT_KIND)
            .bind(name)
            .bind(&summary)
            .bind(details)
            .bind(chrono::Utc::now().timestamp_millis())
            .execute(pool);
        match tokio::time::timeout(Duration::from_secs(5), write).await {
            Ok(Ok(_)) => true,
            // Retried on the next failed reconnect.
            _ => {
                tracing::debug!("Database wakeups alert not recorded");
                false
            }
        }
    }

    async fn resolve_alert(&self, name: &str) {
        let Some(pool) = &self.alerts else { return };
        let write = sqlx::query("UPDATE zuse_rust_operator_alerts SET resolved_at=$3 WHERE kind=$1 AND subject=$2 AND resolved_at IS NULL")
            .bind(STALE_ALERT_KIND)
            .bind(name)
            .bind(chrono::Utc::now().timestamp_millis())
            .execute(pool);
        if !matches!(
            tokio::time::timeout(Duration::from_secs(5), write).await,
            Ok(Ok(_))
        ) {
            tracing::debug!("Database wakeups alert not resolved");
        }
    }
}

/// Why a loop woke up; logged at debug level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Notify(Work),
    /// Known work became due.
    Due,
    /// Nothing known is due; periodic safety poll.
    Idle,
    /// A same-host hint or in-process signal.
    Hint,
    Shutdown,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Notify(_) => "notify",
            Self::Due => "due",
            Self::Idle => "idle",
            Self::Hint => "hint",
            Self::Shutdown => "shutdown",
        }
    }
}

/// Cadence of one sleeping loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cadence {
    /// Longest sleep when nothing is known to be due.
    pub idle: Duration,
    /// Shortest sleep when work stays due after a round (it could not be
    /// claimed, for example while another owner runs). Bounds any spin.
    pub busy: Duration,
}

impl Cadence {
    /// `ZUSE_CLOUD_WORKER_IDLE_POLL_MS` (default 5 minutes with `LISTEN`, 5s
    /// without) and `ZUSE_CLOUD_WORKER_POLL_MS` (default 1s) for the busy floor.
    ///
    /// With `LISTEN` every work source sends `NOTIFY` and every timed transition
    /// is a known due time, so the idle timer is only a safety net for a lost
    /// notification.
    pub fn from_env(listening: bool, busy_ms: u64) -> anyhow::Result<Self> {
        Self::from_lookup(listening, busy_ms, |name| std::env::var(name).ok())
    }
    pub fn from_lookup(
        listening: bool,
        busy_ms: u64,
        lookup: impl Fn(&str) -> Option<String>,
    ) -> anyhow::Result<Self> {
        let idle_ms =
            match lookup("ZUSE_CLOUD_WORKER_IDLE_POLL_MS").filter(|v| !v.trim().is_empty()) {
                None if listening => IDLE_WITH_LISTEN_MS,
                None => 5_000,
                Some(raw) => raw
                    .trim()
                    .parse::<u64>()
                    .ok()
                    .filter(|ms| (1_000..=300_000).contains(ms))
                    .ok_or_else(|| anyhow::anyhow!("Invalid ZUSE_CLOUD_WORKER_IDLE_POLL_MS"))?,
            };
        anyhow::ensure!(
            (50..=60_000).contains(&busy_ms),
            "Invalid ZUSE_CLOUD_WORKER_POLL_MS"
        );
        Ok(Self {
            idle: Duration::from_millis(idle_ms),
            busy: Duration::from_millis(busy_ms.min(idle_ms)),
        })
    }
    /// Longest backoff after failed database rounds. Kept short so a loop
    /// recovers quickly from an outage even when its idle timer is long.
    pub fn failure_cap(&self) -> Duration {
        self.idle.min(Duration::from_millis(FAILURE_CAP_MS))
    }
}

/// Idle safety net when `LISTEN` is enabled.
pub const IDLE_WITH_LISTEN_MS: u64 = 300_000;
/// Longest backoff after consecutive database failures.
pub const FAILURE_CAP_MS: u64 = 20_000;

/// How long to sleep given the earliest known due time (epoch ms).
///
/// - nothing known: the idle fallback;
/// - due in the future: until then, but never longer than the idle fallback;
/// - already due after a full round: the busy floor, so unclaimable work
///   cannot spin.
pub fn next_wait(now_ms: i64, next_due_ms: Option<i64>, cadence: Cadence) -> (Duration, Reason) {
    let Some(due) = next_due_ms else {
        return (cadence.idle, Reason::Idle);
    };
    let until = due.saturating_sub(now_ms);
    if until <= 0 {
        return (cadence.busy, Reason::Due);
    }
    let until = Duration::from_millis(until as u64);
    if until >= cadence.idle {
        (cadence.idle, Reason::Idle)
    } else {
        // Wake slightly after the due instant so the round sees it as due.
        (until + Duration::from_millis(5), Reason::Due)
    }
}

/// The earliest of several optional due times.
pub fn earliest(times: impl IntoIterator<Item = Option<i64>>) -> Option<i64> {
    times.into_iter().flatten().min()
}

/// Waits up to `wait` for a notification matching `interest`. Unrelated
/// notifications keep waiting for the remaining time.
pub async fn sleep_or_notify(
    receiver: &mut broadcast::Receiver<Work>,
    interest: &[Work],
    wait: Duration,
    timer_reason: Reason,
) -> Reason {
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => return timer_reason,
            received = receiver.recv() => match received {
                Ok(work) if work.matches(interest) => return Reason::Notify(work),
                Ok(_) => {}
                Err(broadcast::error::RecvError::Lagged(_)) => return Reason::Notify(Work::All),
                // Disabled or shut down: only the timer remains.
                Err(broadcast::error::RecvError::Closed) => {
                    tokio::time::sleep_until(deadline).await;
                    return timer_reason;
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CADENCE: Cadence = Cadence {
        idle: Duration::from_secs(20),
        busy: Duration::from_secs(1),
    };

    #[test]
    fn next_wait_sleeps_until_due_bounded_by_idle_and_busy() {
        assert_eq!(
            next_wait(1_000, None, CADENCE),
            (CADENCE.idle, Reason::Idle)
        );
        assert_eq!(
            next_wait(1_000, Some(4_000), CADENCE),
            (Duration::from_millis(3_005), Reason::Due)
        );
        assert_eq!(
            next_wait(1_000, Some(1_000 + 60_000), CADENCE),
            (CADENCE.idle, Reason::Idle)
        );
        // Still due after a round: never spin faster than the busy floor.
        assert_eq!(
            next_wait(1_000, Some(1_000), CADENCE),
            (CADENCE.busy, Reason::Due)
        );
        assert_eq!(
            next_wait(1_000, Some(-5), CADENCE),
            (CADENCE.busy, Reason::Due)
        );
        assert_eq!(
            next_wait(0, Some(i64::MAX), CADENCE),
            (CADENCE.idle, Reason::Idle)
        );
        assert_eq!(next_wait(i64::MAX, Some(i64::MIN), CADENCE).1, Reason::Due);
    }

    #[test]
    fn earliest_ignores_unknown_times() {
        assert_eq!(earliest([None, Some(5), Some(3), None]), Some(3));
        assert_eq!(earliest([None, None]), None);
    }

    #[test]
    fn cadence_defaults_depend_on_listening() {
        let none = |_: &str| None;
        assert_eq!(
            Cadence::from_lookup(true, 1_000, none).unwrap(),
            Cadence {
                idle: Duration::from_secs(300),
                busy: Duration::from_secs(1)
            }
        );
        // Failure backoff stays short even with the long idle safety net.
        assert_eq!(
            Cadence::from_lookup(true, 1_000, none)
                .unwrap()
                .failure_cap(),
            Duration::from_secs(20)
        );
        assert_eq!(
            Cadence::from_lookup(false, 1_000, none)
                .unwrap()
                .failure_cap(),
            Duration::from_secs(5)
        );
        assert_eq!(
            Cadence::from_lookup(false, 1_000, none).unwrap().idle,
            Duration::from_secs(5)
        );
        let custom =
            |name: &str| (name == "ZUSE_CLOUD_WORKER_IDLE_POLL_MS").then(|| "30000".to_owned());
        assert_eq!(
            Cadence::from_lookup(true, 1_000, custom).unwrap().idle,
            Duration::from_secs(30)
        );
        let bad = |_: &str| Some("10".to_owned());
        assert!(Cadence::from_lookup(true, 1_000, bad).is_err());
        assert!(Cadence::from_lookup(true, 0, none).is_err());
        // The busy floor never exceeds the idle fallback.
        let short = |_: &str| Some("2000".to_owned());
        assert_eq!(
            Cadence::from_lookup(true, 5_000, short).unwrap().busy,
            Duration::from_secs(2)
        );
    }

    #[test]
    fn channel_names_are_schema_scoped_and_bounded() {
        assert_eq!(
            channel("zuse_production"),
            "zuse_cloud_work:zuse_production"
        );
        assert_eq!(channel(&"s".repeat(80)).len(), 63);
        for kind in [
            Work::Jobs,
            Work::TaskDrain,
            Work::Recreation,
            Work::MachineImages,
            Work::ProjectCache,
            Work::AccountEvents,
            Work::Mailbox,
            Work::Auth,
            Work::IdleSleep,
            Work::Plugins,
            Work::ArchiveRetention,
            Work::Bridge,
        ] {
            assert_eq!(Work::parse(kind.as_str()), Some(kind));
        }
        assert_eq!(Work::parse("all"), None);
    }

    #[test]
    fn degraded_listener_bounds_waits() {
        let wakeups = Wakeups::new(true, 4);
        let long = Duration::from_secs(300);
        assert_eq!(wakeups.bounded(long), long);
        wakeups.degraded.store(true, Ordering::Release);
        assert_eq!(wakeups.bounded(long), DEGRADED_POLL);
        assert_eq!(
            wakeups.bounded(Duration::from_millis(500)),
            Duration::from_millis(500)
        );
        // A disabled waker never degrades: its loops already poll.
        assert_eq!(Wakeups::disabled().bounded(long), long);
    }

    #[tokio::test(start_paused = true)]
    async fn sleep_or_notify_filters_by_interest() {
        let wakeups = Wakeups::new(true, 4);
        let mut receiver = wakeups.subscribe();
        wakeups.notify(Work::AccountEvents);
        wakeups.notify(Work::Jobs);
        assert_eq!(
            sleep_or_notify(
                &mut receiver,
                &[Work::Jobs],
                Duration::from_secs(5),
                Reason::Idle
            )
            .await,
            Reason::Notify(Work::Jobs)
        );
        // Unrelated work does not end the sleep early.
        wakeups.notify(Work::AccountEvents);
        let started = tokio::time::Instant::now();
        assert_eq!(
            sleep_or_notify(
                &mut receiver,
                &[Work::Jobs],
                Duration::from_secs(5),
                Reason::Due
            )
            .await,
            Reason::Due
        );
        assert_eq!(started.elapsed(), Duration::from_secs(5));
        // A reconnect wakes every loop.
        wakeups.notify(Work::All);
        assert_eq!(
            sleep_or_notify(
                &mut receiver,
                &[Work::TaskDrain],
                Duration::from_secs(5),
                Reason::Idle
            )
            .await,
            Reason::Notify(Work::All)
        );
        // A disabled waker only ever times out.
        let disabled = Wakeups::disabled();
        let mut receiver = disabled.subscribe();
        drop(disabled);
        assert_eq!(
            sleep_or_notify(
                &mut receiver,
                &[Work::Jobs],
                Duration::from_secs(3),
                Reason::Idle
            )
            .await,
            Reason::Idle
        );
    }
}
