use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signer, SigningKey};
use std::{os::unix::fs::PermissionsExt, time::Duration};
use swap::{Decision, Phase};
use zuse_protocol::cloud_runtime_updates::{Outcome, SignedRelease};

fn signing() -> SigningKey {
    SigningKey::from_bytes(&[7u8; 32])
}
fn release(sha256: &str) -> SignedRelease {
    SignedRelease {
        sha256: sha256.into(),
        version: "0.27.0".into(),
        architecture: std::env::consts::ARCH.into(),
        storage_formats: vec![zuse_protocol::cloud::RUST_RUNTIME_STORAGE_FORMAT.into()],
    }
}
fn sign(release: &SignedRelease) -> String {
    STANDARD.encode(signing().sign(&release.signing_bytes()).to_bytes())
}
fn sha(bytes: &[u8]) -> String {
    use sha2::Digest;
    format!("{:x}", sha2::Sha256::digest(bytes))
}

/// `<root>/bin/zuse-cloud-runtime`, data in `<root>/data`.
struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    config: Config,
}
fn fixture(layout: impl FnOnce(&Path) -> Layout) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    std::fs::create_dir_all(root.join("bin")).unwrap();
    let binary = root.join("bin").join(stage::BINARY);
    let config = Config {
        data: root.join("data"),
        layout: layout(&root),
        binary,
        verifying_key: signing().verifying_key(),
        architecture: std::env::consts::ARCH.into(),
    };
    Fixture {
        _dir: dir,
        root,
        config,
    }
}
fn owned() -> Fixture {
    fixture(|root| Layout::Owned {
        journal: root.join("runtime-update"),
    })
}

/// A stand-in runtime: `runtime-capabilities` prints a valid receipt for its
/// own digest (as the real binary does). `marker` makes each version unique.
fn runtime_script(marker: &str) -> Vec<u8> {
    let receipt = serde_json::to_string(&crate::capabilities::CommandAdmissionReceipt {
        version: 1,
        runtime_sha256: "SHA".into(),
        command_admission_version: zuse_protocol::cloud_task_commands::VERSION,
        runtime_rpc_protocol: zuse_protocol::cloud_gateway::RUST_RPC.into(),
        storage_format: zuse_protocol::cloud::RUST_RUNTIME_STORAGE_FORMAT.into(),
        session_command_version: 1,
        execution_progress_version: 1,
        managed_agent_version: Some(1),
        managed_inference_version: None,
    })
    .unwrap();
    let (before, after) = receipt.split_once("SHA").unwrap();
    format!(
        "#!/bin/sh\n# {marker}\n[ \"$1\" = runtime-capabilities ] || exit 2\n\
         sha=$(/usr/bin/sha256sum \"$0\" | /usr/bin/cut -d' ' -f1)\n\
         printf '%s' '{before}'\"$sha\"'{after}'\n"
    )
    .into_bytes()
}
fn write_executable(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}
/// Stage `bytes` the way the poller does (incoming directory, then rename).
fn stage_bytes(config: &Config, update_id: &str, bytes: &[u8]) -> stage::Staged {
    let release = release(&sha(bytes));
    let incoming = stage::incoming(config).unwrap();
    let binary = incoming.join(stage::BINARY);
    std::fs::write(&binary, bytes).unwrap();
    stage::stage(
        config,
        stage::ReleaseFile {
            signature: sign(&release),
            release,
            update_id: update_id.into(),
        },
        &binary,
    )
    .unwrap()
}

#[test]
fn release_verification_checks_signature_architecture_and_storage() {
    let key = signing().verifying_key();
    let good = release(&"a".repeat(64));
    let arch = std::env::consts::ARCH;
    verify::release(&good, &sign(&good), &key, arch).unwrap();

    let mut tampered = good.clone();
    tampered.version = "9.9.9".into();
    let error = verify::release(&tampered, &sign(&good), &key, arch).unwrap_err();
    assert_eq!(error.to_string(), ARTIFACT_INVALID);

    let other = if arch == "x86_64" {
        "aarch64"
    } else {
        "x86_64"
    };
    let error = verify::release(&good, &sign(&good), &key, other).unwrap_err();
    assert_eq!(error.to_string(), ARTIFACT_INVALID);

    let mut storage = good.clone();
    storage.storage_formats = vec!["future-format".into()];
    let error = verify::release(&storage, &sign(&storage), &key, arch).unwrap_err();
    assert_eq!(error.to_string(), STORAGE_INCOMPATIBLE);

    assert!(verify::release(&good, "not base64!", &key, arch).is_err());
}

#[cfg(target_os = "linux")]
#[test]
fn owned_swap_probes_keeps_previous_and_commits_after_probation() {
    let f = owned();
    let old = runtime_script("v1");
    let new = runtime_script("v2");
    write_executable(&f.config.binary, &old);
    let staged = stage_bytes(&f.config, "update-1", &new);
    let Layout::Owned { journal } = f.config.layout.clone() else {
        unreachable!()
    };

    swap::prepare_owned(&f.config, &journal, &staged, &sha(&old)).unwrap();
    let next = swap::install(&f.config, &staged, &sha(&old), Duration::ZERO, &|| false).unwrap();
    assert_eq!(next.as_deref(), Some(f.config.binary.as_path()));
    assert_eq!(std::fs::read(&f.config.binary).unwrap(), new);
    assert_eq!(std::fs::read(journal.join("previous")).unwrap(), old);
    assert_eq!(swap::read_journal(&journal).unwrap().phase, Phase::Swapped);
    let pending = stage::read_pending(&f.config).unwrap();
    assert_eq!(swap::decision(&f.config, &pending), Decision::Installed);
    // The old image never attests the swap it handed over.
    assert_eq!(
        swap::attestation_outcome(&f.config, &pending, &sha(&old)),
        None
    );

    // New runtime starts: probation, then commits once healthy.
    assert_eq!(
        swap::cold_boot(&f.config, &sha(&new), Duration::ZERO).unwrap(),
        None
    );
    assert_eq!(
        swap::read_journal(&journal).unwrap().phase,
        Phase::Probation
    );
    assert_eq!(
        swap::attestation_outcome(&f.config, &pending, &sha(&new)),
        None
    );
    swap::commit_with(&f.config, &sha(&new)).unwrap();
    assert_eq!(
        swap::read_journal(&journal).unwrap().phase,
        Phase::Committed
    );
    assert_eq!(
        swap::attestation_outcome(&f.config, &pending, &sha(&new)),
        Some((Outcome::Committed, None))
    );
}

#[cfg(target_os = "linux")]
#[test]
fn owned_swap_rolls_back_when_the_new_runtime_never_becomes_healthy() {
    let f = owned();
    let old = runtime_script("v1");
    let new = runtime_script("v2");
    write_executable(&f.config.binary, &old);
    let staged = stage_bytes(&f.config, "update-1", &new);
    let Layout::Owned { journal } = f.config.layout.clone() else {
        unreachable!()
    };
    swap::prepare_owned(&f.config, &journal, &staged, &sha(&old)).unwrap();
    swap::install(&f.config, &staged, &sha(&old), Duration::ZERO, &|| false)
        .unwrap()
        .unwrap();
    // First start enters probation; a second start still in probation rolls back.
    swap::cold_boot(&f.config, &sha(&new), Duration::ZERO).unwrap();
    let next = swap::cold_boot(&f.config, &sha(&new), Duration::ZERO).unwrap();
    assert_eq!(next.as_deref(), Some(f.config.binary.as_path()));
    assert_eq!(std::fs::read(&f.config.binary).unwrap(), old);
    let entry = swap::read_journal(&journal).unwrap();
    assert_eq!(entry.phase, Phase::RolledBack);

    // The restored runtime attests the rollback and does not retry the release.
    let pending = stage::read_pending(&f.config).unwrap();
    assert_eq!(
        swap::attestation_outcome(&f.config, &pending, &sha(&old)),
        Some((Outcome::RolledBack, Some(ROLLED_BACK.into())))
    );
    assert_eq!(
        swap::cold_boot(&f.config, &sha(&old), Duration::ZERO).unwrap(),
        None
    );
    assert_eq!(std::fs::read(&f.config.binary).unwrap(), old);
}

fn root() -> Fixture {
    fixture(|root| Layout::Root {
        result: root.join("result.json"),
    })
}
/// Plays the root helper: waits for `request.json`, then writes `result`.
fn helper(f: &Fixture, outcome: &'static str) -> std::thread::JoinHandle<()> {
    let request = stage::request_path(&f.config);
    let result = f.root.join("result.json");
    std::thread::spawn(move || {
        for _ in 0..500 {
            if let Some(request) = read_json::<stage::Request>(&request) {
                let body = serde_json::json!({
                    "updateId": request.update_id,
                    "outcome": outcome,
                    "sha256": request.sha256,
                    "previousSha256": "c".repeat(64),
                    "errorCode": (outcome != "committed").then_some("runtime_update_probe_failed"),
                });
                std::fs::write(&result, serde_json::to_vec(&body).unwrap()).unwrap();
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    })
}

#[test]
fn root_swap_restarts_once_the_helper_commits() {
    let f = root();
    let staged = stage_bytes(&f.config, "update-1", b"new");
    let helper = helper(&f, "committed");
    let next = swap::install(
        &f.config,
        &staged,
        &"c".repeat(64),
        Duration::from_secs(10),
        &|| false,
    )
    .unwrap();
    helper.join().unwrap();
    assert_eq!(next.as_deref(), Some(f.config.binary.as_path()));
    assert!(!stage::request_path(&f.config).exists());
    let pending = stage::read_pending(&f.config).unwrap();
    let new = sha(b"new");
    // Not attested until the new runtime proves healthy.
    assert_eq!(swap::attestation_outcome(&f.config, &pending, &new), None);
    assert_eq!(
        swap::cold_boot(&f.config, &new, Duration::ZERO).unwrap(),
        None
    );
    let probation: swap::RootProbation = read_json(&swap::probation_path(&f.config)).unwrap();
    assert_eq!(
        (probation.sha256.as_str(), probation.update_id.as_str()),
        (new.as_str(), "update-1")
    );
    assert_eq!(swap::attestation_outcome(&f.config, &pending, &new), None);

    swap::commit_with(&f.config, &new).unwrap();
    let healthy: swap::Healthy = read_json(&swap::healthy_path(&f.config)).unwrap();
    assert_eq!(
        (healthy.sha256.as_str(), healthy.update_id.as_str()),
        (new.as_str(), "update-1")
    );
    assert!(!swap::probation_path(&f.config).exists());
    assert_eq!(
        swap::attestation_outcome(&f.config, &pending, &new),
        Some((Outcome::Committed, None))
    );
    // Later starts of the healthy release stay out of probation.
    swap::cold_boot(&f.config, &new, Duration::ZERO).unwrap();
    assert!(!swap::probation_path(&f.config).exists());
    assert!(!swap::rollback_path(&f.config).exists());
}

/// Root fixture whose helper already committed `new` for `update-1`.
fn root_committed(new: &[u8]) -> Fixture {
    let f = root();
    let staged = stage_bytes(&f.config, "update-1", new);
    swap::request_root(&f.config, &staged, &"c".repeat(64)).unwrap();
    stage::remove_request(&f.config);
    std::fs::write(
        f.root.join("result.json"),
        serde_json::to_vec(&serde_json::json!({
            "updateId": "update-1",
            "outcome": "committed",
            "sha256": sha(new),
            "previousSha256": "c".repeat(64),
        }))
        .unwrap(),
    )
    .unwrap();
    f
}
/// Plays the root helper's rollback mode: waits for `rollback.json`, checks
/// it, removes it and writes `rolled-back`.
fn rollback_helper(f: &Fixture) -> std::thread::JoinHandle<serde_json::Value> {
    let request = swap::rollback_path(&f.config);
    let result = f.root.join("result.json");
    std::thread::spawn(move || {
        for _ in 0..500 {
            if let Some(value) = read_json::<serde_json::Value>(&request) {
                std::fs::remove_file(&request).unwrap();
                let body = serde_json::json!({
                    "updateId": value["updateId"],
                    "outcome": "rolled-back",
                    "sha256": value["sha256"],
                    "previousSha256": "c".repeat(64),
                    "errorCode": ROLLED_BACK,
                });
                std::fs::write(&result, serde_json::to_vec(&body).unwrap()).unwrap();
                return value;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        serde_json::Value::Null
    })
}

#[test]
fn root_second_start_in_probation_asks_the_helper_to_roll_back() {
    let f = root_committed(b"new");
    let new = sha(b"new");
    assert_eq!(
        swap::cold_boot(&f.config, &new, Duration::ZERO).unwrap(),
        None
    );
    let helper = rollback_helper(&f);
    let next = swap::cold_boot(&f.config, &new, Duration::from_secs(10)).unwrap();
    let request = helper.join().unwrap();
    assert_eq!(
        request,
        serde_json::json!({"updateId": "update-1", "sha256": new})
    );
    assert_eq!(next.as_deref(), Some(f.config.binary.as_path()));
    assert!(!swap::probation_path(&f.config).exists());
    assert!(!swap::healthy_path(&f.config).exists());
    // The restored runtime attests the rollback so the server stops offering it.
    let pending = stage::read_pending(&f.config).unwrap();
    assert_eq!(
        swap::attestation_outcome(&f.config, &pending, &"c".repeat(64)),
        Some((Outcome::RolledBack, Some(ROLLED_BACK.into())))
    );
}

#[test]
fn mailbox_blocks_a_swap_until_every_lease_is_acknowledged_and_delivered() {
    let dir = tempfile::tempdir().unwrap();
    let database = dir.path().join("runtime.sqlite3");
    assert!(!agent::mailbox_quiescent(&database));
    let db = rusqlite::Connection::open(&database).unwrap();
    db.execute_batch("CREATE TABLE unrelated (id INTEGER);")
        .unwrap();
    assert!(agent::mailbox_quiescent(&database));
    db.execute_batch(
        "CREATE TABLE zuse_cloud_command_receipts (command_id TEXT PRIMARY KEY, acknowledgment TEXT, delivered INTEGER NOT NULL DEFAULT 0);",
    )
    .unwrap();
    assert!(agent::mailbox_quiescent(&database));
    db.execute(
        "INSERT INTO zuse_cloud_command_receipts(command_id) VALUES ('a')",
        [],
    )
    .unwrap();
    assert!(!agent::mailbox_quiescent(&database));
    db.execute(
        "UPDATE zuse_cloud_command_receipts SET acknowledgment='{}' WHERE command_id='a'",
        [],
    )
    .unwrap();
    assert!(!agent::mailbox_quiescent(&database));
    db.execute(
        "UPDATE zuse_cloud_command_receipts SET delivered=1 WHERE command_id='a'",
        [],
    )
    .unwrap();
    assert!(agent::mailbox_quiescent(&database));
}

/// Lifecycle invariant: a release staged before a cold start is never
/// installed at cold boot on the guest's own say-so. Retiring it on the server
/// must stop computers that staged it before they slept.
#[test]
fn cold_boot_never_installs_an_unconfirmed_staged_release() {
    for f in [root(), owned()] {
        write_executable(&f.config.binary, b"old");
        stage_bytes(&f.config, "update-1", b"new");
        assert_eq!(
            swap::cold_boot(&f.config, &sha(b"old"), Duration::ZERO).unwrap(),
            None
        );
        assert_eq!(std::fs::read(&f.config.binary).unwrap(), b"old");
        assert!(!stage::request_path(&f.config).exists());
        assert!(stage::read_pending(&f.config).is_none());
        // Kept for the server to confirm or withdraw.
        assert!(stage::latest(&f.config).is_some());
    }
}

/// REGRESSION GUARD (2026-11-24, #352; guard deleted in #592, restored by the
/// reliability ledger `internal-docs/reliability/updates.md`, UPD-05): a
/// release staged before a cold start installs only when the server's first
/// offer after the start still names it, and exactly once. A withdrawn offer
/// (the release was retired) discards it, so it can never land later. A swap
/// already handed to the root helper keeps its files until it is attested.
#[test]
fn a_staged_release_installs_after_a_cold_start_only_once_the_server_confirms_it() {
    use zuse_protocol::cloud_runtime_updates::Urgency;
    let running = "c".repeat(64);

    let f = root();
    stage_bytes(&f.config, "update-1", b"new");
    let updater = Updater::new(f.config.clone(), running.clone(), Vec::new()).unwrap();
    assert_eq!(
        updater.confirmed_urgency(Urgency::Background),
        Urgency::Now,
        "the first confirmation after a cold start swaps the staged release now"
    );
    assert_eq!(
        updater.confirmed_urgency(Urgency::Background),
        Urgency::Background,
        "only once"
    );

    let f = root();
    let updater = Updater::new(f.config.clone(), running.clone(), Vec::new()).unwrap();
    assert_eq!(
        updater.confirmed_urgency(Urgency::Background),
        Urgency::Background,
        "nothing staged at start: the server's urgency stands"
    );

    let f = root();
    stage_bytes(&f.config, "update-1", b"new");
    let updater = Updater::new(f.config.clone(), running.clone(), Vec::new()).unwrap();
    updater.withdrawn();
    assert!(
        stage::latest(&f.config).is_none(),
        "a withdrawn release is discarded"
    );
    assert_eq!(
        updater.confirmed_urgency(Urgency::Background),
        Urgency::Background,
        "a later offer is not promoted by the old start"
    );

    let f = root();
    let staged = stage_bytes(&f.config, "update-2", b"newer");
    swap::request_root(&f.config, &staged, &running).unwrap();
    let updater = Updater::new(f.config.clone(), running, Vec::new()).unwrap();
    updater.withdrawn();
    assert!(
        stage::latest(&f.config).is_some(),
        "a swap in flight keeps its staged files until it is attested"
    );
}

/// REGRESSION GUARD (2026-11-24, #351; guard deleted in #592, restored by the
/// reliability ledger, UPD-06): an in-place restart exec'd the new binary
/// directly and skipped the image's harness gate. A computer updated to a
/// version its base's gate refuses kept serving, then failed every cold launch
/// after its first sleep without memory (production: 120 failed launches).
/// A runtime the launcher started must restart through that launcher, so a
/// refused binary fails during probation and is rolled back.
#[test]
fn an_in_place_restart_goes_through_the_launchers_harness_gate() {
    use std::{collections::HashMap, ffi::OsString};
    assert_eq!(
        launcher_for(Path::new("/usr/local/bin/zuse-cloud-runtime")),
        Path::new(LAUNCHER)
    );
    assert_eq!(
        launcher_for(Path::new("/home/prized/.zuse/bin/zuse-cloud-runtime")),
        Path::new("/home/prized/.zuse/lib/launch-rust-runtime")
    );

    let dir = tempfile::tempdir().unwrap();
    let launcher = dir.path().join("launch-rust-runtime-core");
    write_executable(&launcher, b"#!/bin/sh\n");
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("cloud-runtime-identity.json"), "{}").unwrap();
    let token = dir.path().join("boot-token");
    std::fs::write(&token, "boot").unwrap();
    let binary = dir.path().join("zuse-cloud-runtime");
    let base: HashMap<&str, OsString> = [
        ("ZUSE_HARNESS_ROOT", "/opt/zuse/harnesses".into()),
        ("ZUSE_CLOUD_WORKSPACE_ID", "workspace".into()),
        ("ZUSE_API_URL", "https://api.example.test".into()),
        ("ZUSE_RUNTIME_GENERATION", "1".into()),
        ("ZUSE_STORAGE_INCARNATION_ID", "disk".into()),
        ("ZUSE_USER_DATA", data.clone().into_os_string()),
    ]
    .into_iter()
    .collect();
    let command = |vars: &HashMap<&str, OsString>| {
        restart_command(&binary, &launcher, &|name| vars.get(name).cloned())
    };
    let envs = |c: &std::process::Command| -> HashMap<String, Option<String>> {
        c.get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect()
    };

    // A retained computer (identity stored): through the launcher, gate included.
    let mut retained = base.clone();
    retained.insert("ZUSE_RUNTIME_RETAINED", "true".into());
    let c = command(&retained);
    assert_eq!(c.get_program(), launcher.as_os_str());
    assert_eq!(c.get_args().collect::<Vec<_>>(), ["--foreground"]);
    let e = envs(&c);
    assert_eq!(e["ZUSE_RUNTIME_BINARY"].as_deref(), binary.to_str());
    assert_eq!(e["ZUSE_RUNTIME_RETAINED"].as_deref(), Some("true"));

    // A swap before enrollment (boot token not yet consumed): also through
    // the launcher, which passes the token itself.
    let mut first = base.clone();
    first.insert("ZUSE_RUNTIME_BOOT_TOKEN_FILE", token.into_os_string());
    let c = command(&first);
    assert_eq!(c.get_program(), launcher.as_os_str());
    assert!(!envs(&c).contains_key("ZUSE_RUNTIME_RETAINED"));
}

/// REGRESSION GUARD (2026-12-11): on wake the poller asked for updates with
/// the credential from before the sleep, and the server logged it as fenced
/// (`credential_expired`) on every wake. An expired credential sends nothing;
/// the poll goes out with the next published credential.
#[tokio::test]
async fn an_expired_credential_sends_no_poll_until_a_new_one_is_published() {
    use axum::{Json, Router, http::HeaderMap, routing::get};
    struct Idle;
    impl Activity for Idle {
        fn working(&self) -> bool {
            false
        }
        fn mailbox_quiescent(&self) -> bool {
            true
        }
    }
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let record = seen.clone();
    let app = Router::new().route(
        "/v1/cloud/workspaces/workspace/runtime/update",
        get(move |headers: HeaderMap| {
            let record = record.clone();
            async move {
                record
                    .lock()
                    .unwrap()
                    .push(headers["authorization"].to_str().unwrap().to_owned());
                Json(serde_json::json!({"directive":null}))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let boot = |credential: &str, expires: i64| -> zuse_protocol::cloud::CloudRuntimeBootstrap {
        serde_json::from_value(serde_json::json!({"workspaceId":"workspace","zuseAccountId":"account","chatId":"chat","initialSessionId":"session","runtimeCredential":credential,"runtimeGeneration":1,"gatewayEpoch":1,"runtimeCredentialExpiresAt":expires,"gatewayUrl":"wss://test.invalid","gatewayProtocol":"test","sealedTranscriptKey":"synthetic"})).unwrap()
    };
    let (credentials, watched) =
        tokio::sync::watch::channel(boot("before-sleep", crate::now_ms() - 1_000));
    let fixture = owned();
    let updater = Updater::new(fixture.config.clone(), "a".repeat(64), Vec::new()).unwrap();
    let cancel = tokio_util::sync::CancellationToken::new();
    let task = tokio::spawn(updater.run(
        crate::Authority::new(&origin).unwrap(),
        watched,
        std::sync::Arc::new(Idle),
        cancel.clone(),
    ));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        seen.lock().unwrap().is_empty(),
        "no poll with an expired credential"
    );
    credentials.send_replace(boot("after-wake", crate::now_ms() + 600_000));
    for _ in 0..100 {
        if !seen.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(*seen.lock().unwrap(), vec!["Bearer after-wake".to_owned()]);
    cancel.cancel();
    task.await.unwrap();
    server.abort();
}

#[tokio::test]
async fn wake_interrupts_old_transfer_and_promotes_fresh_background_offer_only_when_idle() {
    use axum::{Json, Router, routing::get};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use tokio::time::timeout;
    use zuse_protocol::cloud_runtime_updates::{
        RuntimeArtifact, UpdateDirective, UpdateOffer, Urgency,
    };
    struct ActivityState {
        acknowledged: AtomicBool,
    }
    impl Activity for ActivityState {
        fn working(&self) -> bool {
            false
        }
        fn mailbox_quiescent(&self) -> bool {
            self.acknowledged.load(Ordering::SeqCst)
        }
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let bytes = runtime_script("new");
    let release = release(&sha(&bytes));
    let compressed = zstd::encode_all(bytes.as_slice(), 1).unwrap();
    let artifact = RuntimeArtifact {
        signature: sign(&release),
        release,
        url: format!("{origin}/artifact"),
        compressed_size_bytes: compressed.len() as u64,
        url_expires_at: crate::now_ms() + 60_000,
    };
    let started = Arc::new(tokio::sync::Notify::new());
    let notify = started.clone();
    let first = Arc::new(AtomicBool::new(true));
    let app = Router::new()
        .route(
            "/v1/cloud/workspaces/workspace/runtime/update",
            get(move || async move {
                let mut artifact = artifact;
                let id = if first.swap(false, Ordering::SeqCst) {
                    artifact.url.push_str("-old");
                    "old"
                } else {
                    "fresh"
                };
                Json(UpdateOffer {
                    directive: Some(UpdateDirective {
                        update_id: id.into(),
                        artifact,
                        urgency: Urgency::Now,
                    }),
                })
            }),
        )
        .route(
            "/artifact-old",
            get(move || async move {
                notify.notify_one();
                std::future::pending::<Vec<u8>>().await
            }),
        )
        .route("/artifact", get(move || async move { compressed }));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let authority = crate::Authority::new(&origin).unwrap();
    let (_credentials, watched) = tokio::sync::watch::channel(serde_json::from_value(serde_json::json!({"workspaceId":"workspace","zuseAccountId":"account","chatId":"chat","initialSessionId":"session","runtimeCredential":"test","runtimeGeneration":1,"gatewayEpoch":1,"runtimeCredentialExpiresAt":crate::now_ms()+600_000,"gatewayUrl":"wss://test.invalid","gatewayProtocol":"test","sealedTranscriptKey":"synthetic"})).unwrap());
    let fixture = owned();
    write_executable(&fixture.config.binary, b"old");
    let updater = Updater::new(fixture.config.clone(), sha(b"old"), vec![]).unwrap();
    let activity = Arc::new(ActivityState {
        acknowledged: AtomicBool::new(false),
    });
    let cancel = tokio_util::sync::CancellationToken::new();
    let task = tokio::spawn(updater.clone().run(
        authority.clone(),
        watched,
        activity.clone(),
        cancel.clone(),
    ));
    let budget = Duration::from_secs(10);
    timeout(budget, started.notified()).await.unwrap();
    authority.update_wake.wake();
    updater.woke();
    // Recovery must be allowed to deliver the missing acknowledgment first.
    timeout(budget, async {
        while updater.ready().is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(updater.ready().unwrap().update_id, "fresh");
    assert!(futures::poll!(Box::pin(updater.now_ready(activity.as_ref()))).is_pending());
    activity.acknowledged.store(true, Ordering::SeqCst);
    let ready = timeout(budget, updater.now_ready(activity.as_ref()))
        .await
        .unwrap();
    assert_eq!(ready.urgency, Urgency::Now);
    assert_eq!(ready.sha256, sha(&bytes));
    cancel.cancel();
    task.await.unwrap();
    server.abort();
}

/// A fixed answer for every question the update gates ask. `waiting`: a
/// turn waits for the user's answer in a way the swap cannot carry (a
/// question it can carry is not reported at all; the engine's
/// `update_carries_a_question_and_its_answer_resumes_the_turn_once` covers
/// that).
struct Turns {
    working: bool,
    waiting: bool,
}
impl Activity for Turns {
    fn working(&self) -> bool {
        self.working
    }
    fn swap_would_interrupt(&self) -> bool {
        self.working || self.waiting
    }
    fn mailbox_quiescent(&self) -> bool {
        true
    }
}

/// INVARIANT (2026-12-16: an unanswered Intern question held every runtime
/// update at 0 bytes for 15 hours): a turn waiting for the user's answer is
/// not work, so a background download starts at once; only the in-place swap
/// waits for it, as it waits for a working turn.
#[tokio::test]
async fn a_waiting_turn_never_holds_a_download_and_a_working_turn_holds_the_swap() {
    let long_awake = std::sync::Mutex::new(
        std::time::Instant::now() - agent::FIRST_TURN_GRACE - Duration::from_secs(1),
    );
    let waiting = Turns {
        working: false,
        waiting: true,
    };
    let passed = tokio::time::timeout(
        Duration::from_secs(5),
        agent::background_gate(
            &waiting,
            &long_awake,
            Duration::from_secs(3600),
            Duration::from_millis(10),
        ),
    )
    .await
    .expect("a waiting turn does not hold the download");
    assert!(
        passed,
        "it passed because nothing works, not at the backstop"
    );
    assert!(
        !waiting.swappable(),
        "a wait the swap cannot carry holds it"
    );
    assert!(waiting.try_swap().is_none());
    assert!(
        waiting.try_adopt(&["codex".into()]).is_some(),
        "a waiting turn holds no CLI adoption"
    );
    let working = Turns {
        working: true,
        waiting: false,
    };
    assert!(
        !working.swappable(),
        "a working turn holds the in-place swap"
    );
    assert!(working.try_swap().is_none());
    assert!(working.try_adopt(&["codex".into()]).is_none());
    let idle = Turns {
        working: false,
        waiting: false,
    };
    assert!(idle.swappable());
}

/// Backstop: however long a turn keeps working, the download waits at most
/// its bound, then stages (staging never interrupts the turn; the swap still
/// waits for a boundary).
#[tokio::test]
async fn a_download_waits_for_a_working_turn_only_up_to_its_bound() {
    let woke = std::sync::Mutex::new(std::time::Instant::now());
    let working = Turns {
        working: true,
        waiting: false,
    };
    let passed = tokio::time::timeout(
        Duration::from_secs(5),
        agent::background_gate(
            &working,
            &woke,
            Duration::from_millis(100),
            Duration::from_millis(10),
        ),
    )
    .await
    .expect("the bound ends the wait");
    assert!(!passed, "it passed at the backstop");
    assert!(agent::BACKGROUND_GATE_MAX <= Duration::from_secs(60 * 60));
}

/// INVARIANT (ZUSE-303, 2026-12-22: a new computer restarted twice in four
/// minutes, image -> 0.29.1 -> 0.29.2, and a message sent at the first
/// restart was lost): once the server targets a newer release, the staged
/// older one is no longer offered to the swap boundary while the newer one
/// downloads, so the computer goes straight to the newest release.
#[tokio::test]
async fn a_newer_target_withdraws_the_staged_older_release_from_the_swap() {
    use axum::{Json, Router, routing::get};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use tokio::time::timeout;
    use zuse_protocol::cloud_runtime_updates::{
        RuntimeArtifact, UpdateDirective, UpdateOffer, Urgency,
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let artifact = |bytes: &[u8], path: &str| {
        let release = release(&sha(bytes));
        RuntimeArtifact {
            signature: sign(&release),
            release,
            url: format!("{origin}/{path}"),
            compressed_size_bytes: zstd::encode_all(bytes, 1).unwrap().len() as u64,
            url_expires_at: crate::now_ms() + 60_000,
        }
    };
    let (older, newer) = (runtime_script("older"), runtime_script("newer"));
    let (older_artifact, newer_artifact) = (artifact(&older, "older"), artifact(&newer, "newer"));
    let older_zst = zstd::encode_all(older.as_slice(), 1).unwrap();
    let newer_zst = zstd::encode_all(newer.as_slice(), 1).unwrap();
    let target_newer = Arc::new(AtomicBool::new(false));
    let release_newer = Arc::new(tokio::sync::Notify::new());
    let (switch, gate) = (target_newer.clone(), release_newer.clone());
    let app = Router::new()
        .route(
            "/v1/cloud/workspaces/workspace/runtime/update",
            get(move || async move {
                let (id, artifact) = if switch.load(Ordering::SeqCst) {
                    ("newer", newer_artifact)
                } else {
                    ("older", older_artifact)
                };
                Json(UpdateOffer {
                    directive: Some(UpdateDirective {
                        update_id: id.into(),
                        artifact,
                        urgency: Urgency::Now,
                    }),
                })
            }),
        )
        .route("/older", get(move || async move { older_zst }))
        .route(
            "/newer",
            get(move || async move {
                gate.notified().await;
                newer_zst
            }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let authority = crate::Authority::new(&origin).unwrap();
    let (_credentials, watched) = tokio::sync::watch::channel(serde_json::from_value(serde_json::json!({"workspaceId":"workspace","zuseAccountId":"account","chatId":"chat","initialSessionId":"session","runtimeCredential":"test","runtimeGeneration":1,"gatewayEpoch":1,"runtimeCredentialExpiresAt":crate::now_ms()+600_000,"gatewayUrl":"wss://test.invalid","gatewayProtocol":"test","sealedTranscriptKey":"synthetic"})).unwrap());
    let fixture = owned();
    write_executable(&fixture.config.binary, b"image");
    let updater = Updater::new(fixture.config.clone(), sha(b"image"), vec![]).unwrap();
    let idle = Arc::new(Turns {
        working: false,
        waiting: false,
    });
    let cancel = tokio_util::sync::CancellationToken::new();
    let task = tokio::spawn(updater.clone().run(
        authority.clone(),
        watched,
        idle.clone(),
        cancel.clone(),
    ));
    let budget = Duration::from_secs(10);
    let until = |want: Option<&'static str>| {
        let updater = updater.clone();
        async move {
            while updater.ready().map(|ready| ready.update_id).as_deref() != want {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    };
    timeout(budget, until(Some("older"))).await.unwrap();
    // The server now targets a newer release; its download is in flight.
    target_newer.store(true, Ordering::SeqCst);
    authority.update_wake.wake();
    updater.woke();
    timeout(budget, until(None))
        .await
        .expect("the older staged release is withdrawn while the newer one downloads");
    assert!(
        futures::poll!(Box::pin(updater.now_ready(idle.as_ref()))).is_pending(),
        "an idle computer must not swap to the older release meanwhile"
    );
    release_newer.notify_one();
    timeout(budget, until(Some("newer"))).await.unwrap();
    assert_eq!(updater.ready().unwrap().sha256, sha(&newer));
    cancel.cancel();
    task.await.unwrap();
    server.abort();
}

/// A supervisor that runs now, holding an order for `to`.
fn ordered(config: &Config, to: &str, outcome: &str, nonce: &str) {
    write_json(
        &config.data.join(".runtime-supervision/supervisor.json"),
        &serde_json::json!({"version":1,"bootNonce":"now","residentPid":1}),
    )
    .unwrap();
    write_json(
        &config.root().join("order.json"),
        &serde_json::json!({"frame":{"command":{"action":"swap","to":to}},"outcome":outcome,"supervisorNonce":nonce}),
    )
    .unwrap();
}

/// With an order the supervisor alone brings the previous version back: a
/// second start and a failed one leave the new version in place (UPD-25).
#[cfg(target_os = "linux")]
#[test]
fn a_runtime_with_a_standing_order_never_restores_the_previous_version_itself() {
    let f = owned();
    let (old, new) = (runtime_script("v1"), runtime_script("v2"));
    write_executable(&f.config.binary, &old);
    let staged = stage_bytes(&f.config, "update-1", &new);
    let Layout::Owned { journal } = f.config.layout.clone() else {
        unreachable!()
    };
    swap::prepare_owned(&f.config, &journal, &staged, &sha(&old)).unwrap();
    swap::install(&f.config, &staged, &sha(&old), Duration::ZERO, &|| false).unwrap();
    ordered(&f.config, &sha(&new), "in-progress", "now");
    for _ in 0..3 {
        let next = swap::cold_boot(&f.config, &sha(&new), Duration::ZERO).unwrap();
        assert_eq!(next, None);
    }
    assert_eq!(swap::rollback_with(&f.config, &sha(&new)).unwrap(), None);
    assert_eq!(std::fs::read(&f.config.binary).unwrap(), new);
    // An order that is settled, for another version, or left behind by a
    // supervisor that is gone does not count: the runtime looks after itself.
    for (to, outcome, nonce) in [
        (sha(&new), "restored", "now"),
        (sha(&old), "in-progress", "now"),
        (sha(&new), "in-progress", "before"),
    ] {
        ordered(&f.config, &to, outcome, nonce);
        assert!(!super::order::governs(&f.config, &sha(&new)));
    }
    assert_eq!(
        swap::cold_boot(&f.config, &sha(&new), Duration::ZERO).unwrap(),
        Some(f.config.binary.clone())
    );
    assert_eq!(std::fs::read(&f.config.binary).unwrap(), old);
}

#[test]
fn a_root_installed_release_with_an_order_is_left_to_the_supervisor() {
    let f = root_committed(b"new");
    let new = sha(b"new");
    ordered(&f.config, &new, "in-progress", "now");
    for _ in 0..3 {
        let next = swap::cold_boot(&f.config, &new, Duration::ZERO).unwrap();
        assert_eq!(next, None);
    }
    assert!(!swap::rollback_path(&f.config).exists());
}

/// The frame on the socket is the shared example the supervisor's own tests
/// read (infra/cloud/tests/computer-control.py).
#[cfg(target_os = "linux")]
#[test]
fn an_order_reaches_the_supervisor_as_the_shared_example() {
    use std::io::{BufRead, Write};
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let example: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("crates/protocol/fixtures/computer-control/v1/command-swap.json"))
            .unwrap(),
    )
    .unwrap();
    let frame = zuse_protocol::computer_control::parse_command(&example["frame"]).unwrap();
    let (to, from) = ("b".repeat(64), "a".repeat(64));
    let dir = tempfile::tempdir().unwrap();
    let hand =
        |id: &str, to: &str, from: &str| super::order::hand_over(dir.path(), &frame, id, to, from);
    // Nobody listens: the update goes ahead without an order.
    assert!(!hand(&frame.step_id, &to, &from));
    std::fs::create_dir(dir.path().join(".runtime-supervision")).unwrap();
    let socket = std::os::unix::net::UnixListener::bind(
        dir.path().join(".runtime-supervision/control.sock"),
    )
    .unwrap();
    // Another update, another target, another running version: not sent.
    assert!(!hand("other", &to, &from));
    assert!(!hand(&frame.step_id, &from, &from));
    assert!(!hand(&frame.step_id, &to, &to));
    let supervisor = std::thread::spawn(move || {
        let mut asked = vec![];
        for status in ["accepted", "refused"] {
            let (mut stream, _) = socket.accept().unwrap();
            let mut line = String::new();
            std::io::BufReader::new(stream.try_clone().unwrap())
                .read_line(&mut line)
                .unwrap();
            asked.push(serde_json::from_str::<serde_json::Value>(&line).unwrap());
            writeln!(
                stream,
                r#"{{"version":1,"stepId":"s","status":"{status}"}}"#
            )
            .unwrap();
        }
        asked
    });
    assert!(hand(&frame.step_id, &to, &from));
    assert!(!hand(&frame.step_id, &to, &from));
    let asked = supervisor.join().unwrap();
    assert_eq!(
        asked[0],
        serde_json::json!({"version":1,"action":"control","frame":example["frame"]})
    );
}
