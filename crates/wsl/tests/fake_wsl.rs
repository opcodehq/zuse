//! The whole path against a stand-in for `wsl.exe`: a script that runs the
//! program it is given with a temporary home, as the real one does.
#![cfg(target_os = "linux")]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use zuse_wsl::{Bundle, Error, HOST_READY, Launcher};

struct Fixture {
    root: tempfile::TempDir,
}

fn executable(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("home")).unwrap();
        // -d <distro> --cd ~ --exec <program…>
        executable(
            &root.path().join("wsl"),
            &format!(
                r#"#!/bin/sh
root='{}'
if [ "$1" = --list ]; then
  printf '  NAME      STATE           VERSION\n* Ubuntu    Running         2\n'
  exit 0
fi
[ "$1" = -d ] && [ "$3" = --cd ] && [ "$4" = '~' ] && [ "$5" = --exec ] || exit 64
if [ "$2" != Ubuntu ]; then
  echo 'There is no distribution with the supplied name.'
  echo 'Error code: Wsl/Service/WSL_E_DISTRO_NOT_FOUND'
  exit 255
fi
shift 5
echo "$1" >> "$root/ran"
export HOME="$root/home"
cd "$HOME"
exec "$@"
"#,
                root.path().display()
            ),
        );
        Self { root }
    }

    fn launcher(&self) -> Launcher {
        Launcher::at(self.root.path().join("wsl"))
    }

    fn engines(&self) -> PathBuf {
        self.root.path().join("home/.local/share/zuse-wsl")
    }

    fn installed(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.engines())
            .into_iter()
            .flatten()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// Programs run in the distribution since the last call.
    fn ran(&self) -> Vec<String> {
        let path = self.root.path().join("ran");
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let _ = std::fs::remove_file(path);
        text.lines().map(str::to_owned).collect()
    }

    /// An archive holding `script` as the engine.
    fn bundle(&self, name: &str, script: &str) -> Bundle {
        let stage = self.root.path().join(name);
        std::fs::create_dir(&stage).unwrap();
        executable(&stage.join("zuse"), script);
        let archive = self.root.path().join(format!("{name}.tar.gz"));
        assert!(
            Command::new("tar")
                .arg("-czf")
                .arg(&archive)
                .arg("-C")
                .arg(&stage)
                .arg(".")
                .status()
                .unwrap()
                .success()
        );
        let digest = Command::new("sha256sum").arg(&archive).output().unwrap();
        std::fs::write(
            self.root.path().join(format!("{name}.tar.gz.sha256")),
            digest.stdout,
        )
        .unwrap();
        Bundle::at(&archive).unwrap()
    }
}

/// Answers `--version`, then echoes frames back with its session in front.
fn echo_engine() -> String {
    format!(
        r#"#!/bin/sh
if [ "$1" = --version ]; then echo zuse 1; exit 0; fi
[ "$1" = wsl-host ] && [ "$2" = --session ] || exit 9
echo 'a warning from the system'
echo '{HOST_READY}'
while IFS= read -r line; do printf '%s %s\n' "$3" "$line"; done
echo stopped > "$HOME/stopped"
"#
    )
}

#[tokio::test]
async fn the_first_connection_installs_the_engine_and_later_ones_only_start_it() {
    let fixture = Fixture::new();
    let launcher = fixture.launcher();
    let bundle = fixture.bundle("one", &echo_engine());

    let mut channel = zuse_wsl::connect(&launcher, "Ubuntu", &bundle, "s1")
        .await
        .unwrap();
    assert_eq!(fixture.ran(), ["env", "sh", "tar", "sh", "env"]);
    channel.outgoing.send(r#"{"id":1}"#.into()).await.unwrap();
    channel.outgoing.send("é".repeat(200_000)).await.unwrap();
    assert_eq!(channel.incoming.recv().await.unwrap(), r#"s1 {"id":1}"#);
    assert_eq!(channel.incoming.recv().await.unwrap().len(), 400_003);
    // Letting go of the channel stops the engine through its stdin.
    drop(channel);
    let stopped = fixture.root.path().join("home/stopped");
    for _ in 0..200 {
        if stopped.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(stopped.exists());

    let _again = zuse_wsl::connect(&launcher, "Ubuntu", &bundle, "s1")
        .await
        .unwrap();
    assert_eq!(fixture.ran(), ["env"]);
}

#[tokio::test]
async fn an_engine_that_ends_closes_its_channel() {
    let fixture = Fixture::new();
    let bundle = fixture.bundle(
        "short",
        &format!("#!/bin/sh\n[ \"$1\" = --version ] && exit 0\necho '{HOST_READY}'\n"),
    );
    let mut channel = zuse_wsl::connect(&fixture.launcher(), "Ubuntu", &bundle, "s")
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), channel.closed.cancelled())
        .await
        .unwrap();
    assert_eq!(channel.incoming.recv().await, None);
}

#[tokio::test]
async fn an_update_replaces_the_old_engine_but_not_one_that_runs() {
    let fixture = Fixture::new();
    let launcher = fixture.launcher();
    let old = fixture.bundle("old", &echo_engine());
    drop(
        zuse_wsl::connect(&launcher, "Ubuntu", &old, "s")
            .await
            .unwrap(),
    );
    let old_name = fixture.installed();
    // A program of its own, so /proc names the engine's directory.
    let running = fixture.engines().join("running");
    std::fs::create_dir(&running).unwrap();
    std::fs::copy("/bin/sleep", running.join("zuse")).unwrap();
    let mut sleeper = Command::new(running.join("zuse"))
        .arg("60")
        .spawn()
        .unwrap();

    let new = fixture.bundle("new", &format!("{}# newer\n", echo_engine()));
    let _channel = zuse_wsl::connect(&launcher, "Ubuntu", &new, "s")
        .await
        .unwrap();
    let names = fixture.installed();
    sleeper.kill().unwrap();
    sleeper.wait().unwrap();
    assert_eq!(names.len(), 2, "{names:?}");
    assert!(names.contains(&"running".to_owned()));
    assert!(!names.contains(&old_name[0]));
}

#[tokio::test]
async fn a_distribution_that_cannot_run_the_engine_says_so_and_keeps_nothing() {
    let fixture = Fixture::new();
    for (name, script) in [
        (
            "old-glibc",
            "#!/bin/sh\necho \"zuse: version \\`GLIBC_2.31' not found\" >&2\nexit 1\n",
        ),
        (
            "old-libstdcxx",
            "#!/bin/sh\necho \"zuse: version \\`GLIBCXX_3.4.28' not found\" >&2\nexit 1\n",
        ),
        ("no-loader", "#!/no/such/loader\n"),
    ] {
        let bundle = fixture.bundle(name, script);
        let error = zuse_wsl::connect(&fixture.launcher(), "Ubuntu", &bundle, "s")
            .await
            .err()
            .unwrap();
        assert!(
            matches!(&error, Error::Unsupported(message) if message.contains("Ubuntu 20.04")),
            "{name}: {error:?}"
        );
        assert_eq!(fixture.installed(), Vec::<String>::new(), "{name}");
    }
}

#[tokio::test]
async fn a_damaged_archive_is_never_installed() {
    let fixture = Fixture::new();
    fixture.bundle("good", &echo_engine());
    let archive = fixture.root.path().join("good.tar.gz");
    std::fs::write(
        fixture.root.path().join("good.tar.gz.sha256"),
        format!("{}  good.tar.gz\n", "0".repeat(64)),
    )
    .unwrap();
    let bundle = Bundle::at(&archive).unwrap();
    let error = zuse_wsl::connect(&fixture.launcher(), "Ubuntu", &bundle, "s")
        .await
        .err()
        .unwrap();
    assert!(
        matches!(&error, Error::Unsupported(m) if m.contains("damaged")),
        "{error:?}"
    );
    assert!(
        fixture
            .installed()
            .iter()
            .all(|name| name.starts_with(".stage."))
    );
}

#[tokio::test]
async fn a_removed_distribution_waits_for_another_choice() {
    let fixture = Fixture::new();
    let bundle = fixture.bundle("one", &echo_engine());
    let error = zuse_wsl::connect(&fixture.launcher(), "Debian", &bundle, "s")
        .await
        .err()
        .unwrap();
    assert!(
        matches!(&error, Error::Unsupported(m) if m.contains("no longer installed")),
        "{error:?}"
    );
    assert_eq!(
        zuse_wsl::list(&fixture.launcher()).await.unwrap()[0].name,
        "Ubuntu"
    );
}

/// What an administrator forbids on the computer is forbidden inside it too.
#[tokio::test]
async fn the_engine_gets_the_computers_policy() {
    let fixture = Fixture::new();
    let root = fixture.root.path().canonicalize().unwrap();
    std::fs::create_dir_all(root.join("etc/zuse")).unwrap();
    std::fs::write(root.join("etc/zuse/policy.json"), r#"{"sharing":false}"#).unwrap();
    for part in ["", "etc", "etc/zuse"] {
        std::fs::set_permissions(root.join(part), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::set_permissions(
        root.join("etc/zuse/policy.json"),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    // SAFETY: nextest gives every test a process of its own.
    unsafe { std::env::set_var("ZUSE_POLICY_ROOT", &root) };
    let bundle = fixture.bundle(
        "policy",
        &format!(
            "#!/bin/sh\n[ \"$1\" = --version ] && exit 0\necho '{HOST_READY}'\necho \"$ZUSE_POLICY_FROM_HOST\"\nread -r _\n"
        ),
    );
    let mut channel = zuse_wsl::connect(&fixture.launcher(), "Ubuntu", &bundle, "s")
        .await
        .unwrap();
    let handed = hex::decode(channel.incoming.recv().await.unwrap()).unwrap();
    let policy: serde_json::Value = serde_json::from_slice(&handed).unwrap();
    assert_eq!(policy["rules"]["blocked"], serde_json::json!(["sharing"]));
}
