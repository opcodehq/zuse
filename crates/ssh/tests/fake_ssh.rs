//! The whole flow against a stand-in `ssh`: a shell script that runs the remote script locally
//! with a fake `zuse`, and answers `-W` by echoing. No network or sshd is needed.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use zuse_remote::{Invitation, PairedTarget};
use zuse_ssh::{Forward, RemoteError, Routes, Ssh, SshTarget, Start, Tunnel, remote};

fn fake_ssh(dir: &Path, body: &str) -> PathBuf {
    let path = dir.join("ssh");
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// A stand-in that runs the remote script with `zuse` (and `nohup`) defined as shell functions,
/// which take precedence over any real `zuse` on PATH. `$HOME` is the test directory.
fn fake_remote(dir: &Path, zuse: &str) -> Ssh {
    let home = dir.display();
    let body = format!(
        "{{ cat <<'ZUSE'\nnohup() {{ \"$@\"; }}\nzuse() {{\n{zuse}\n}}\nZUSE\ncat; }} | HOME='{home}' sh -s"
    );
    Ssh::with_program(fake_ssh(dir, &body))
}

fn invitation_link() -> String {
    PairedTarget::for_route("http://127.0.0.1:27656", Invitation::generate().unwrap())
        .unwrap()
        .export_link()
        .unwrap()
}

fn target() -> SshTarget {
    SshTarget::parse("me@sandbox").unwrap()
}

#[tokio::test]
async fn pairs_a_running_computer_and_reaches_it_through_the_tunnel() {
    let dir = tempfile::tempdir().unwrap();
    let link = invitation_link();
    let ssh = fake_remote(
        dir.path(),
        &format!(
            "case \"$1\" in --version) echo 'zuse 0.28.0' ;; pair) echo 'banner'; echo '{{\"app\":\"{link}\",\"browser\":null}}' ;; esac"
        ),
    );
    assert_eq!(remote::version(&ssh, &target()).await.unwrap(), "0.28.0");
    let paired = remote::pair(&ssh, &target(), "Laptop").await.unwrap();
    let forward = zuse_ssh::forward_for(target(), &paired).unwrap();
    assert_eq!((forward.host.as_str(), forward.port), ("127.0.0.1", 27656));

    let mut routes = Routes::new(dir.path(), ssh);
    let port = routes.add(forward).unwrap();
    let local = zuse_ssh::tunnel_link(&paired, port).unwrap();
    assert_eq!(zuse_ssh::tunnel_port(&local), Some(port));
}

#[tokio::test]
async fn reports_a_missing_or_stopped_zuse() {
    let dir = tempfile::tempdir().unwrap();
    let missing = fake_remote(dir.path(), "echo 'sh: zuse: not found' >&2; return 127");
    assert_eq!(
        remote::version(&missing, &target()).await,
        Err(RemoteError::NotInstalled("me@sandbox".into()))
    );
    let stopped = fake_remote(
        dir.path(),
        "echo 'Error: No Zuse server is running on agent port 27654. Start zuse serve first, or pass --ipc-port.' >&2; return 1",
    );
    assert!(
        remote::pair(&stopped, &target(), "Laptop")
            .await
            .unwrap_err()
            .needs_start()
    );
}

#[tokio::test]
async fn starts_zuse_then_pairs() {
    let dir = tempfile::tempdir().unwrap();
    let link = invitation_link();
    let flag = dir.path().join("started");
    let ssh = fake_remote(
        dir.path(),
        &format!(
            "case \"$1\" in\n serve) touch '{flag}' ;;\n pair) if [ -e '{flag}' ]; then echo '{{\"app\":\"{link}\"}}'; else echo 'No Zuse server is running' >&2; return 1; fi ;;\nesac",
            flag = flag.display()
        ),
    );
    assert!(
        remote::pair(&ssh, &target(), "Laptop")
            .await
            .unwrap_err()
            .needs_start()
    );
    remote::start(&ssh, &target(), Start::Background)
        .await
        .unwrap();
    let paired = remote::pair_when_ready(&ssh, &target(), "Laptop")
        .await
        .unwrap();
    assert_eq!(paired.origin(), "http://127.0.0.1:27656");
}

#[tokio::test]
async fn the_tunnel_carries_bytes_both_ways() {
    let dir = tempfile::tempdir().unwrap();
    // `ssh -W` joins stdin and stdout to the remote port; `cat` stands in for an echo server.
    let ssh = Ssh::with_program(fake_ssh(
        dir.path(),
        "for a in \"$@\"; do [ \"$a\" = \"-W\" ] && exec cat; done; exit 2",
    ));
    let forward = Forward {
        target: target(),
        host: "127.0.0.1".into(),
        port: 27656,
    };
    let tunnel = Tunnel::bind(ssh, forward, 0).unwrap();
    let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", tunnel.port()))
        .await
        .unwrap();
    socket.write_all(b"hello over ssh").await.unwrap();
    let mut echoed = [0u8; 14];
    tokio::time::timeout(Duration::from_secs(5), socket.read_exact(&mut echoed))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&echoed, b"hello over ssh");
    assert_eq!(tunnel.health().open, 1);
    drop(socket);
    wait_for(|| {
        let health = tunnel.health();
        health.open == 0 && health.reached
    })
    .await;
}

#[tokio::test]
async fn a_refused_login_shows_on_the_tunnel() {
    let dir = tempfile::tempdir().unwrap();
    let ssh = Ssh::with_program(fake_ssh(
        dir.path(),
        "echo 'me@sandbox: Permission denied (publickey).' >&2; exit 255",
    ));
    let forward = Forward {
        target: target(),
        host: "127.0.0.1".into(),
        port: 27656,
    };
    let tunnel = Tunnel::bind(ssh, forward, 0).unwrap();
    let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", tunnel.port()))
        .await
        .unwrap();
    let mut buffer = Vec::new();
    // The connection closes with nothing received.
    let _ = tokio::time::timeout(Duration::from_secs(5), socket.read_to_end(&mut buffer)).await;
    assert!(buffer.is_empty());
    wait_for(|| tunnel.health().error.is_some()).await;
    let error = tunnel.health().error.unwrap();
    assert!(error.contains("didn't accept your SSH keys"), "{error}");
}

async fn wait_for(mut ready: impl FnMut() -> bool) {
    for _ in 0..100 {
        if ready() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("condition never became true");
}

/// A computer with no Zuse: `connect` installs this app's version from a release (a real
/// archive and checksum file served from disk), starts it, and pairs, reporting each step.
#[tokio::test]
async fn connect_installs_starts_and_pairs_a_bare_computer() {
    use zuse_ssh::{Progress, Step};
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir(&home).unwrap();
    let version = "9.9.9";
    let system = if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    let arch = std::env::consts::ARCH;
    let name = format!("zuse-cli-{version}-{system}-{arch}");

    // The release: a CLI package whose `zuse` pairs once `zuse serve` has run.
    let release = dir.path().join("releases").join(format!("v{version}"));
    let package = release.join(&name);
    std::fs::create_dir_all(package.join("bin")).unwrap();
    let zuse = package.join("bin/zuse");
    std::fs::write(
        &zuse,
        format!(
            "#!/bin/sh\ncase \"$1\" in\n --version) echo 'zuse {version}' ;;\n serve) touch \"$HOME/running\" ;;\n pair) if [ -e \"$HOME/running\" ]; then echo '{{\"app\":\"{link}\"}}'; else echo 'No Zuse server is running' >&2; exit 1; fi ;;\nesac\n",
            link = invitation_link()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&zuse, std::fs::Permissions::from_mode(0o755)).unwrap();
    let archive = format!("{name}.tar.gz");
    let packed = std::process::Command::new("tar")
        .args(["-czf", &archive, &name])
        .current_dir(&release)
        .status()
        .unwrap();
    assert!(packed.success());
    let sum = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!(
            "(sha256sum '{archive}' 2>/dev/null || shasum -a 256 '{archive}') > SHA256SUMS.cli"
        ))
        .current_dir(&release)
        .status()
        .unwrap();
    assert!(sum.success());
    std::fs::remove_dir_all(&package).unwrap();

    // The other computer: a clean PATH and none of this Mac's own Zuse locations.
    let ssh = Ssh::with_program(fake_ssh(
        dir.path(),
        &format!(
            "sed -e 's#/Applications/Zuse.app/Contents/MacOS##' -e 's#/usr/local/bin##' -e 's#/opt/homebrew/bin##' | PATH=/usr/bin:/bin HOME='{}' sh -s",
            home.display()
        ),
    ));
    let releases = format!("file://{}", dir.path().join("releases").display());
    let mut seen = Vec::new();
    let paired = remote::connect(&ssh, &target(), "Laptop", version, &releases, |p| {
        seen.push(p)
    })
    .await
    .unwrap();
    assert_eq!(paired.origin(), "http://127.0.0.1:27656");
    assert_eq!(
        seen,
        [
            Progress::Started(Step::SignIn),
            Progress::Done(Step::SignIn, None),
            Progress::Started(Step::Install),
            Progress::Done(Step::Install, Some("Zuse 9.9.9".into())),
            Progress::Started(Step::Pair),
            Progress::Started(Step::Start),
            Progress::Done(Step::Start, None),
            Progress::Started(Step::Pair),
            Progress::Done(Step::Pair, None),
        ]
    );
    assert!(home.join(".zuse/remote/current/bin/zuse").exists());

    // The next time, Zuse is found and running: sign in, then pair.
    seen.clear();
    remote::connect(&ssh, &target(), "Laptop", version, &releases, |p| {
        seen.push(p)
    })
    .await
    .unwrap();
    assert_eq!(
        seen,
        [
            Progress::Started(Step::SignIn),
            Progress::Done(Step::SignIn, Some("Zuse 9.9.9".into())),
            Progress::Started(Step::Pair),
            Progress::Done(Step::Pair, None),
        ]
    );
}

#[tokio::test]
async fn a_release_without_this_computer_fails_at_install() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("releases/v9.9.9")).unwrap();
    std::fs::write(dir.path().join("releases/v9.9.9/SHA256SUMS.cli"), "").unwrap();
    let ssh = Ssh::with_program(fake_ssh(
        dir.path(),
        &format!(
            "sed -e 's#/Applications/Zuse.app/Contents/MacOS##' -e 's#/usr/local/bin##' -e 's#/opt/homebrew/bin##' | PATH=/usr/bin:/bin HOME='{}' sh -s",
            dir.path().display()
        ),
    ));
    let releases = format!("file://{}", dir.path().join("releases").display());
    let error = remote::connect(&ssh, &target(), "Laptop", "9.9.9", &releases, |_| {})
        .await
        .unwrap_err();
    assert_eq!(error.step, zuse_ssh::Step::Install);
    assert!(
        error.error.to_string().contains("has no download for"),
        "{}",
        error.error
    );
}
