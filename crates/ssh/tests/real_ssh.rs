//! The whole flow against a real computer over real SSH. Opt-in:
//!
//! ```sh
//! ZUSE_SSH_E2E_TARGET=me@sandbox cargo test -p zuse-ssh --test real_ssh -- --ignored --nocapture
//! ```
//!
//! The computer needs Zuse installed and running. `ZUSE_SSH_E2E_PROGRAM` replaces the `ssh`
//! binary (a wrapper that adds a test key, for example).
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use zuse_ssh::{Routes, Ssh, SshTarget, remote};

#[tokio::test]
#[ignore = "needs a real computer: set ZUSE_SSH_E2E_TARGET"]
async fn pairs_and_reaches_a_real_computer() {
    let target = std::env::var("ZUSE_SSH_E2E_TARGET").expect("set ZUSE_SSH_E2E_TARGET");
    let target = SshTarget::parse(&target).unwrap();
    let ssh = std::env::var("ZUSE_SSH_E2E_PROGRAM")
        .map(Ssh::with_program)
        .unwrap_or_else(|_| Ssh::system());

    let version = remote::version(&ssh, &target).await.unwrap();
    println!("Zuse {version} on {}", target.display());
    let paired = remote::pair(&ssh, &target, "zuse-ssh test").await.unwrap();
    let forward = zuse_ssh::forward_for(target, &paired).unwrap();
    println!("forwarding to {}:{} there", forward.host, forward.port);

    let dir = tempfile::tempdir().unwrap();
    let mut routes = Routes::new(dir.path(), ssh);
    let port = routes.add(forward).unwrap();
    let link = zuse_ssh::tunnel_link(&paired, port).unwrap();
    assert_eq!(zuse_ssh::tunnel_port(&link), Some(port));

    // Zuse answers plain HTTP on its paired origin; reaching it proves the tunnel.
    let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    socket
        .write_all(b"GET / HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n")
        .await
        .unwrap();
    let mut reply = Vec::new();
    tokio::time::timeout(Duration::from_secs(20), socket.read_to_end(&mut reply))
        .await
        .expect("no answer through the tunnel")
        .unwrap();
    let reply = String::from_utf8_lossy(&reply);
    println!("{}", reply.lines().next().unwrap_or_default());
    assert!(reply.starts_with("HTTP/1."), "{reply}");
    assert!(routes.status(port).unwrap().health.reached);
}
