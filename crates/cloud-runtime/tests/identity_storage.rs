use serde_json::json;
use zuse_cloud_runtime::{DataLock, Identity, IdentityBinding, Storage};
use zuse_protocol::cloud::CloudRuntimeBootstrap;

fn bootstrap() -> CloudRuntimeBootstrap {
    serde_json::from_value(json!({"workspaceId":"workspace-original","zuseAccountId":"user-original","chatId":"thread-original","initialSessionId":"conversation-original","runtimeCredential":"runtime-synthetic","runtimeGeneration":2,"gatewayEpoch":3,"runtimeCredentialExpiresAt":9999999999999i64,"gatewayUrl":"wss://api-rust.zuse.sh/v1/cloud/workspaces/workspace-original/gateway","gatewayProtocol":"zuse-workspace-rust-v1","rpcProtocol":"zuse-rpc-v1","sealedTranscriptKey":"ciphertext","runtimeStorage":{"format":"zuse-rust-engine-v1","storageIncarnationId":"original-storage"}})).unwrap()
}
fn binding() -> IdentityBinding {
    IdentityBinding {
        workspace: "workspace-original".into(),
        api_url: "https://api-rust.zuse.sh".into(),
        incarnation: "original-storage".into(),
        generation: 2,
    }
}
#[test]
fn lifetime_lock_and_storage_binding_preserve_existing_bytes_and_reject_empty_replacements() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("runtime");
    let guard = DataLock::acquire(&directory, None).unwrap();
    assert!(DataLock::acquire(&directory, None).is_err());
    let database = directory.join("orgs/workspace-original/user-original/docs.sqlite3");
    let boot = bootstrap();
    let mut storage = Storage::prepare(
        &directory,
        &database,
        &boot,
        "original-storage",
        "enrollment-original",
    )
    .unwrap();
    std::fs::create_dir_all(database.parent().unwrap()).unwrap();
    let db = rusqlite::Connection::open(&database).unwrap();
    db.execute_batch("CREATE TABLE retained_content (body TEXT); INSERT INTO retained_content VALUES ('original transcript bytes');").unwrap();
    storage.commit().unwrap();
    // Startup must reopen the exact path recorded by an older guest.
    #[cfg(feature = "engine")]
    let database =
        zuse_engine::EngineProfile::hosted(&directory, &boot.workspace_id, &boot.zuse_account_id)
            .store_root()
            .join("docs.sqlite3");
    let reopened = Storage::prepare(
        &directory,
        &database,
        &boot,
        "original-storage",
        "enrollment-original",
    )
    .unwrap();
    drop(reopened);
    let retained: String = db
        .query_row("SELECT body FROM retained_content", [], |r| r.get(0))
        .unwrap();
    assert_eq!(retained, "original transcript bytes");
    let mut wrong = boot.clone();
    wrong.zuse_account_id = "other-account".into();
    assert!(
        Storage::prepare(
            &directory,
            &database,
            &wrong,
            "original-storage",
            "enrollment-original"
        )
        .is_err()
    );
    drop(db);
    let retained = database.with_extension("retained");
    std::fs::rename(&database, &retained).unwrap();
    assert!(
        Storage::prepare(
            &directory,
            &database,
            &boot,
            "original-storage",
            "enrollment-original"
        )
        .unwrap_err_message()
        .contains("runtime_storage_missing")
    );
    assert!(!database.exists());
    assert!(retained.is_file());
    std::fs::rename(retained, &database).unwrap();
    let db = rusqlite::Connection::open(&database).unwrap();
    db.execute(
        "UPDATE zuse_cloud_storage_identity SET workspace_id='unrelated-workspace'",
        [],
    )
    .unwrap();
    assert!(
        Storage::prepare(
            &directory,
            &database,
            &boot,
            "original-storage",
            "enrollment-original"
        )
        .is_err()
    );
    drop(db);
    drop(guard);
    DataLock::acquire(&directory, None).unwrap();
    let legacy = root.path().join("legacy");
    let _guard = DataLock::acquire(&legacy, None).unwrap();
    std::fs::write(legacy.join("db.sqlite"), "retained legacy state").unwrap();
    assert!(
        Storage::prepare(
            &legacy,
            &legacy.join("orgs/new/docs.sqlite3"),
            &boot,
            "original-storage",
            "enrollment-original"
        )
        .unwrap_err_message()
        .contains("runtime_storage_migration_required")
    );
    assert_eq!(
        std::fs::read_to_string(legacy.join("db.sqlite")).unwrap(),
        "retained legacy state"
    );
    assert!(!legacy.join("rust-runtime-storage.json").exists());
}
trait ErrorMessage {
    fn unwrap_err_message(self) -> String;
}
impl<T> ErrorMessage for anyhow::Result<T> {
    fn unwrap_err_message(self) -> String {
        match self {
            Ok(_) => panic!("Expected admission rejection"),
            Err(e) => e.to_string(),
        }
    }
}
#[test]
fn durable_identity_keeps_keys_and_rejects_other_workspace_and_storage_owners() {
    let root = tempfile::tempdir().unwrap();
    let _lock = DataLock::acquire(root.path(), None).unwrap();
    let original = binding();
    let identity = Identity::open(root.path(), &original, Some("synthetic-boot")).unwrap();
    let request = identity.request();
    drop(identity);
    let bytes = std::fs::read(root.path().join("cloud-runtime-identity.json")).unwrap();
    let reopened = Identity::open(root.path(), &original, None).unwrap();
    assert_eq!(
        request.credential_public_jwk,
        reopened.request().credential_public_jwk
    );
    assert_eq!(
        request.signing_public_jwk,
        reopened.request().signing_public_jwk
    );
    drop(reopened);
    for wrong in [
        IdentityBinding {
            workspace: "other".into(),
            ..original.clone()
        },
        IdentityBinding {
            incarnation: "new-database".into(),
            ..original.clone()
        },
    ] {
        assert!(Identity::open(root.path(), &wrong, Some("new-boot")).is_err());
    }
    assert_eq!(
        bytes,
        std::fs::read(root.path().join("cloud-runtime-identity.json")).unwrap()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(root.path().join("cloud-runtime-identity.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o077,
            0
        );
    }
}
/// A new computer's first start, across the two programs a base ships: the
/// supervisor (`infra/cloud/runtime-supervisor.py`) launches the runtime, and
/// the runtime enrolls a fresh store in the data directory the supervisor has
/// just written to. The runtime accepts only the supervision files it knows
/// (`storage/boot.rs`). On 2026-12-16 the supervisor in #1026 put a relaunch
/// marker into `.runtime-supervision`, and every first start on a base with it
/// failed with `runtime_storage_boot_artifact_invalid` (caught on staging).
/// This drives the real supervisor through a fresh launch and enrolls the
/// result with the real `Storage::prepare`, so a change on either side that
/// breaks first start fails here.
#[cfg(target_os = "linux")]
#[test]
fn a_fresh_supervisor_launch_leaves_a_data_directory_the_runtime_enrolls() {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    let supervisor = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../infra/cloud/runtime-supervisor.py");
    let root = tempfile::tempdir().unwrap();
    let path = |name: &str| root.path().join(name);
    for name in ["data", "status", "recovery"] {
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(path(name))
            .unwrap();
    }
    std::fs::create_dir(path("repo")).unwrap();
    let script = |name: &str, body: &str| {
        let file = path(name);
        std::fs::write(&file, body).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700)).unwrap();
        file
    };
    // Stands in for launch-rust-runtime: stays up like a runtime, and records
    // its pid in HOME (the data directory's parent), not in the data directory.
    let launcher = script(
        "launch",
        "#!/bin/sh\necho $$ > \"$HOME/runtime.pid\"\nexec sleep 60\n",
    );
    let binary = script("runtime", "#!/bin/sh\nexit 0\n");
    let recovery = script("recovery-launch", "#!/bin/sh\nexec sleep 60\n");

    struct Stop(Child, std::path::PathBuf);
    impl Drop for Stop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
            if let Ok(pid) = std::fs::read_to_string(&self.1) {
                let _ = Command::new("kill")
                    .args(["-9", pid.trim()])
                    .stderr(std::process::Stdio::null())
                    .status();
            }
        }
    }
    let _serve = Stop(
        Command::new("python3")
            .arg(&supervisor)
            .arg("--data-dir")
            .arg(path("data"))
            .arg("--workspace-root")
            .arg(path("repo"))
            .arg("--status-dir")
            .arg(path("status"))
            .arg("--launcher")
            .arg(&launcher)
            .arg("--binary")
            .arg(&binary)
            .arg("--recovery-root")
            .arg(path("recovery"))
            .arg("--recovery-launcher")
            .arg(&recovery)
            .arg("serve")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
        path("runtime.pid"),
    );
    let rpc = |request: serde_json::Value| -> Option<serde_json::Value> {
        let mut client = Command::new("python3")
            .arg(&supervisor)
            .arg("--data-dir")
            .arg(path("data"))
            .arg("rpc")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        client
            .stdin
            .take()
            .unwrap()
            .write_all(request.to_string().as_bytes())
            .unwrap();
        let output = client.wait_with_output().unwrap();
        if !output.status.success() {
            return None;
        }
        serde_json::from_slice(&output.stdout).ok()
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while rpc(json!({"version":1,"action":"ping"})).is_none() {
        assert!(Instant::now() < deadline, "the supervisor never answered");
        std::thread::sleep(Duration::from_millis(50));
    }

    // The server's first launch of a new computer: a boot token, not retained.
    let token = path("status").join("rust-boot-op-first");
    std::fs::write(&token, "fixture-boot-token").unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    let accepted = rpc(json!({
        "version":1,"action":"launch","operationId":"op-first","workspaceId":"task",
        "generation":2,"storageIncarnationId":"disk","apiUrl":"http://127.0.0.1",
        "retained":false,"bootTokenFile":token.to_str().unwrap()
    }));
    assert_eq!(
        accepted.as_ref().map(|reply| reply["status"].clone()),
        Some(json!("accepted")),
        "the supervisor refused a first launch"
    );
    // The reply comes after the supervisor has written everything for this
    // launch; wait for the stand-in runtime only so cleanup can stop it.
    let deadline = Instant::now() + Duration::from_secs(10);
    while !path("runtime.pid").exists() {
        assert!(Instant::now() < deadline, "the runtime was never started");
        std::thread::sleep(Duration::from_millis(20));
    }

    let data = path("data");
    let _lock = DataLock::acquire(&data, None).unwrap();
    let boot: CloudRuntimeBootstrap = serde_json::from_value(json!({
        "workspaceId":"task","zuseAccountId":"owner","chatId":"session",
        "initialSessionId":"session","runtimeCredential":"runtime-synthetic",
        "runtimeGeneration":2,"gatewayEpoch":1,"runtimeCredentialExpiresAt":9999999999999i64,
        "gatewayUrl":"ws://127.0.0.1/v1/cloud/workspaces/task/gateway",
        "gatewayProtocol":"zuse-workspace-rust-v1","sealedTranscriptKey":"ciphertext",
        "runtimeStorage":{"format":"zuse-rust-engine-v1","storageIncarnationId":"disk"}
    }))
    .unwrap();
    let database = data.join("orgs/task/owner/docs.sqlite3");
    if let Err(error) = Storage::prepare(&data, &database, &boot, "disk", "enrollment-first") {
        let entries: Vec<String> = std::fs::read_dir(&data)
            .unwrap()
            .chain(std::fs::read_dir(data.join(".runtime-supervision")).unwrap())
            .map(|entry| entry.unwrap().path().display().to_string())
            .collect();
        panic!("a new computer's first start was refused: {error:#}; entries: {entries:?}");
    }
}
