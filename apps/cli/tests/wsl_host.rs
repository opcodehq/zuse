//! The engine the Windows app runs inside a WSL distribution, reached the way
//! the app reaches it, with a script standing in for `wsl.exe`.
#![cfg(target_os = "linux")]
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::time::Duration;
use zuse_rpc::{methods, reconnect::Channel};
use zuse_wsl::{Bundle, Launcher};

fn executable(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn distribution(root: &Path) -> (Launcher, Bundle) {
    let home = root.join("home");
    std::fs::create_dir(&home).unwrap();
    // A distribution shares none of this computer's Zuse environment.
    executable(
        &root.join("wsl"),
        &format!(
            "#!/bin/sh\nshift 5\ncd '{home}'\n\
             exec env -i HOME='{home}' PATH=\"$PATH\" ZUSE_NO_LOGIN_SHELL=1 \"$@\"\n",
            home = home.display()
        ),
    );
    let stage = root.join("stage");
    std::fs::create_dir(&stage).unwrap();
    executable(
        &stage.join("zuse"),
        &format!(
            "#!/bin/sh\nexec '{}' \"$@\"\n",
            env!("CARGO_BIN_EXE_zuse-cli")
        ),
    );
    let archive = root.join("engine.tar.gz");
    let packed = Command::new("tar")
        .args(["-czf".as_ref(), archive.as_os_str(), "-C".as_ref()])
        .args([stage.as_os_str(), ".".as_ref()])
        .status()
        .unwrap();
    assert!(packed.success());
    let digest = Command::new("sha256sum").arg(&archive).output().unwrap();
    std::fs::write(root.join("engine.tar.gz.sha256"), digest.stdout).unwrap();
    (
        Launcher::at(root.join("wsl")),
        Bundle::at(&archive).unwrap(),
    )
}

async fn ask(channel: &mut Channel, method: &str, params: Value) -> Value {
    channel
        .outgoing
        .send(json!({"id": 1, "method": method, "params": params}).to_string())
        .await
        .unwrap();
    let frame = tokio::time::timeout(Duration::from_secs(20), channel.incoming.recv())
        .await
        .unwrap()
        .expect("the engine answers");
    let frame: Value = serde_json::from_str(&frame).unwrap();
    assert_eq!(frame["id"], 1, "{frame}");
    frame["ok"].clone()
}

/// With WSL only, one process runs the engine and the app's connections come
/// and go beside it.
#[tokio::test(flavor = "multi_thread")]
async fn a_held_engine_outlives_its_connections_and_ends_with_the_app() {
    let root = tempfile::tempdir().unwrap();
    let (launcher, bundle) = distribution(root.path());
    let held = zuse_wsl::hold(&launcher, "Ubuntu", &bundle, "one")
        .await
        .unwrap();
    let connect = || zuse_wsl::connect(&launcher, "Ubuntu", &bundle, "one");
    let mut first = connect().await.unwrap();
    let info = ask(&mut first, methods::ENGINE_INFO, json!({})).await;
    drop(first);
    let mut second = connect().await.unwrap();
    assert_eq!(
        ask(&mut second, methods::ENGINE_INFO, json!({})).await,
        info
    );
    assert!(!held.closed.is_cancelled());

    let ended = held.closed.clone();
    drop(held);
    for closed in [ended, second.closed.clone()] {
        tokio::time::timeout(Duration::from_secs(20), closed.cancelled())
            .await
            .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_engine_in_a_distribution_serves_the_app_and_continues_after_a_drop() {
    let root = tempfile::tempdir().unwrap();
    let (launcher, bundle) = distribution(root.path());
    let open = |session: &'static str| {
        let (launcher, bundle) = (launcher.clone(), bundle.clone());
        async move {
            zuse_wsl::connect(&launcher, "Ubuntu", &bundle, session)
                .await
                .unwrap()
        }
    };

    let mut first = open("one").await;
    let info = ask(&mut first, methods::ENGINE_INFO, json!({})).await;
    assert!(!info["deviceId"].as_str().unwrap().is_empty(), "{info}");
    // The engine runs in the distribution, with its home and its files.
    let folders = ask(&mut first, methods::LIST_FOLDERS, json!({})).await;
    assert_eq!(
        folders["path"].as_str().map(Path::new),
        Some(root.path().join("home").as_path()),
        "{folders}"
    );

    // A second connection (voice) reaches the same engine.
    let mut second = open("one").await;
    assert_eq!(
        ask(&mut second, methods::ENGINE_INFO, json!({})).await,
        info
    );

    // The engine went away with its connection. The next one starts it again
    // and the same run of the app continues with it.
    drop(first);
    tokio::time::timeout(Duration::from_secs(20), second.closed.cancelled())
        .await
        .unwrap();
    let mut again = open("one").await;
    assert_eq!(ask(&mut again, methods::ENGINE_INFO, json!({})).await, info);
    drop(again);

    // Another run of the app is another viewer of the same computer.
    let mut other = open("two").await;
    let fresh = ask(&mut other, methods::ENGINE_INFO, json!({})).await;
    assert_eq!(fresh["deviceId"], info["deviceId"]);
    assert_ne!(fresh["capabilities"], info["capabilities"]);
}
