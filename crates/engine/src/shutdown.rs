//! When this process was asked to end. Every long-running engine waits on
//! [`requested`], so a stop takes the graceful drain and never the crash
//! recovery path.

use std::sync::LazyLock;
use tokio_util::sync::CancellationToken;

static STDIN_CLOSED: LazyLock<CancellationToken> = LazyLock::new(CancellationToken::new);

/// Ctrl-C, or SIGTERM: how systemd and launchd stop a service, and how the
/// updater restarts one. After [`when_stdin_closes`], also the end of stdin.
pub async fn requested() -> std::io::Result<()> {
    let terminated = async {
        #[cfg(unix)]
        {
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?
                .recv()
                .await;
            std::io::Result::Ok(())
        }
        #[cfg(not(unix))]
        std::future::pending::<std::io::Result<()>>().await
    };
    tokio::select! {
        result = tokio::signal::ctrl_c() => result,
        result = terminated => result,
        () = STDIN_CLOSED.cancelled() => Ok(()),
    }
}

/// Windows has no SIGTERM. Whoever runs the engine there holds the other end
/// of its stdin, and closing it, or dying, ends the engine too.
pub fn when_stdin_closes() -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("stdin-watch".into())
        .spawn(|| {
            let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
            STDIN_CLOSED.cancel();
        })
        .map(drop)
}
