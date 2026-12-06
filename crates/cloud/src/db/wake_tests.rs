//! The `LISTEN` connection against a real PostgreSQL behind a TCP proxy that
//! can silently stop forwarding (a half-open connection: no error, no EOF,
//! nothing delivered). The listener must notice through its heartbeat,
//! replace the connection, wake every loop and deliver wakeups again.
use super::wake::{DEGRADED_POLL, Heartbeat, STALE_ALERT_KIND, Wakeups, Work, channel};
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use std::{
    str::FromStr,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{broadcast, watch},
    time::Instant,
};

const HEARTBEAT: Heartbeat = Heartbeat {
    interval: Duration::from_millis(300),
    timeout: Duration::from_secs(1),
    alert_after: Duration::from_secs(2),
};

/// Forwards TCP to PostgreSQL. `freeze` makes every open connection drop
/// bytes while keeping its sockets open; `blackhole` does the same to new
/// connections from the start.
struct Proxy {
    port: u16,
    epoch: watch::Sender<u64>,
    blackhole: Arc<AtomicBool>,
    accepted: Arc<AtomicUsize>,
}

impl Proxy {
    async fn start(target: String) -> Self {
        let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = socket.local_addr().unwrap().port();
        let (epoch, _) = watch::channel(0u64);
        let blackhole = Arc::new(AtomicBool::new(false));
        let accepted = Arc::new(AtomicUsize::new(0));
        let (rx, hole, count) = (epoch.subscribe(), blackhole.clone(), accepted.clone());
        tokio::spawn(async move {
            while let Ok((client, _)) = socket.accept().await {
                count.fetch_add(1, Ordering::SeqCst);
                let Ok(server) = TcpStream::connect(&target).await else {
                    continue;
                };
                let mine = *rx.borrow();
                let dead = hole.load(Ordering::SeqCst);
                let (cr, cw) = client.into_split();
                let (sr, sw) = server.into_split();
                tokio::spawn(forward(cr, sw, rx.clone(), mine, dead));
                tokio::spawn(forward(sr, cw, rx.clone(), mine, dead));
            }
        });
        Self {
            port,
            epoch,
            blackhole,
            accepted,
        }
    }
    fn freeze(&self) {
        self.epoch.send_modify(|e| *e += 1);
    }
    fn blackhole(&self, on: bool) {
        self.blackhole.store(on, Ordering::SeqCst);
    }
    fn accepted(&self) -> usize {
        self.accepted.load(Ordering::SeqCst)
    }
}

async fn forward(
    mut from: tokio::net::tcp::OwnedReadHalf,
    mut to: tokio::net::tcp::OwnedWriteHalf,
    epoch: watch::Receiver<u64>,
    mine: u64,
    dead: bool,
) {
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        let n = match from.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        if dead || *epoch.borrow() != mine {
            // A dead path: bytes vanish, both sockets stay open.
            let _held = (from, to);
            std::future::pending::<()>().await;
            unreachable!();
        }
        if to.write_all(&buf[..n]).await.is_err() {
            break;
        }
    }
    let _ = to.shutdown().await;
}

/// Consumes wakeups until `want` arrives; false after `within`.
async fn until(receiver: &mut broadcast::Receiver<Work>, want: Work, within: Duration) -> bool {
    let deadline = Instant::now() + within;
    loop {
        match tokio::time::timeout_at(deadline, receiver.recv()).await {
            Ok(Ok(work)) if work == want => return true,
            Ok(Ok(_)) | Ok(Err(broadcast::error::RecvError::Lagged(_))) => {}
            Ok(Err(broadcast::error::RecvError::Closed)) | Err(_) => return false,
        }
    }
}

async fn eventually(within: Duration, mut check: impl AsyncFnMut() -> bool) -> bool {
    let deadline = Instant::now() + within;
    while Instant::now() < deadline {
        if check().await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn stale_listen_connection_is_replaced_and_wakeups_resume() {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("localhost" | "127.0.0.1" | "::1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    let schema = format!("listen_stale_{}", uuid::Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    // The alert table from migration 0053.
    sqlx::query(&format!("CREATE TABLE {schema}.zuse_rust_operator_alerts (kind text NOT NULL, subject text NOT NULL, summary text NOT NULL, details jsonb NOT NULL DEFAULT '{{}}'::jsonb, first_seen_at bigint NOT NULL, last_seen_at bigint NOT NULL, occurrences bigint NOT NULL DEFAULT 1, resolved_at bigint, PRIMARY KEY (kind, subject))"))
        .execute(&admin)
        .await
        .unwrap();
    let base = PgConnectOptions::from_str(&url)
        .unwrap()
        .options([("search_path", schema.as_str())]);
    let proxy = Proxy::start(format!("{}:{}", base.get_host(), base.get_port())).await;
    let name = format!("zuse-test-{schema}");
    let options = base
        .clone()
        .host("127.0.0.1")
        .port(proxy.port)
        .application_name(&name);
    let alerts = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(base.clone())
        .await
        .unwrap();
    let wakeups = Wakeups::listen_options(
        options,
        Duration::from_secs(1),
        HEARTBEAT,
        Some(alerts.clone()),
    )
    .await
    .unwrap();
    let mut receiver = wakeups.subscribe();
    let channel = channel(&schema);
    let notify = |payload: &'static str| {
        sqlx::query("SELECT pg_notify($1, $2)")
            .bind(channel.clone())
            .bind(payload)
            .execute(&admin)
    };
    let alert_sql = format!(
        "SELECT resolved_at FROM {schema}.zuse_rust_operator_alerts WHERE kind=$1 AND subject=$2"
    );
    let alert = || {
        sqlx::query_as::<_, (Option<i64>,)>(&alert_sql)
            .bind(STALE_ALERT_KIND)
            .bind(name.clone())
            .fetch_optional(&admin)
    };
    let wait = Duration::from_secs(10);

    notify("jobs").await.unwrap();
    assert!(until(&mut receiver, Work::Jobs, wait).await);
    // Heartbeats keep a healthy connection; they never reach the loops.
    tokio::time::sleep(HEARTBEAT.interval * 5).await;
    assert_eq!(proxy.accepted(), 1);
    assert!(!wakeups.degraded());
    while let Ok(work) = receiver.try_recv() {
        assert_ne!(work, Work::All, "healthy listener reconnected");
    }

    // The connection goes half-open: no error and no EOF, just silence.
    proxy.freeze();
    let frozen = Instant::now();
    notify("jobs").await.unwrap();
    assert!(until(&mut receiver, Work::All, wait).await);
    assert!(
        frozen.elapsed() < HEARTBEAT.interval + HEARTBEAT.timeout + Duration::from_secs(3),
        "staleness noticed after {:?}",
        frozen.elapsed()
    );
    assert!(eventually(wait, async || !wakeups.degraded()).await);
    assert_eq!(proxy.accepted(), 2);
    notify("jobs").await.unwrap();
    assert!(until(&mut receiver, Work::Jobs, wait).await);

    // Reconnects keep failing: loops poll, and an alert is raised after
    // `alert_after` and resolved once wakeups work again.
    proxy.blackhole(true);
    proxy.freeze();
    assert!(eventually(wait, async || wakeups.degraded()).await);
    assert_eq!(wakeups.bounded(Duration::from_secs(300)), DEGRADED_POLL);
    assert!(
        eventually(wait, async || matches!(
            alert().await.unwrap(),
            Some((None,))
        ))
        .await
    );
    proxy.blackhole(false);
    assert!(eventually(Duration::from_secs(40), async || !wakeups.degraded()).await);
    assert_eq!(
        wakeups.bounded(Duration::from_secs(300)),
        Duration::from_secs(300)
    );
    notify("jobs").await.unwrap();
    assert!(until(&mut receiver, Work::Jobs, wait).await);
    assert!(
        eventually(wait, async || matches!(
            alert().await.unwrap(),
            Some((Some(_),))
        ))
        .await
    );

    // The server ends the backend: the listener sees the close directly.
    while receiver.try_recv().is_ok() {}
    let before = proxy.accepted();
    sqlx::query("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE application_name=$1")
        .bind(&name)
        .execute(&admin)
        .await
        .unwrap();
    assert!(until(&mut receiver, Work::All, wait).await);
    assert!(eventually(wait, async || !wakeups.degraded()).await);
    assert!(proxy.accepted() > before);
    notify("jobs").await.unwrap();
    assert!(until(&mut receiver, Work::Jobs, wait).await);

    drop(receiver);
    drop(wakeups);
    alerts.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
}
