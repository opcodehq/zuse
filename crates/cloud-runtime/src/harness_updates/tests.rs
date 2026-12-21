//! Fake bundles end to end: build, sign, serve, download, verify, install,
//! adopt at a boundary, keep what is in use, roll back, attest.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signer, SigningKey};

fn signing() -> SigningKey {
    SigningKey::from_bytes(&[9u8; 32])
}
fn sha(bytes: &[u8]) -> String {
    use sha2::Digest;
    format!("{:x}", sha2::Sha256::digest(bytes))
}

/// A deterministic bundle tar: `bin/<agent>` prints `version`, plus a notice.
fn bundle_tar(agent: &str, version: &str, extra: &[(&str, &[u8], u32)]) -> Vec<u8> {
    let mut builder = ::tar::Builder::new(Vec::new());
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = resume ]; then exec cat \"$2\"; fi\n[ \"$1\" = --version ] || exit 2\necho '{version} (fixture)'\n"
    );
    let mut files: Vec<(String, Vec<u8>, u32)> = vec![
        ("LICENSE".into(), b"fixture".to_vec(), 0o444),
        (format!("bin/{agent}"), script.into_bytes(), 0o555),
    ];
    files.extend(
        extra
            .iter()
            .map(|(p, b, m)| ((*p).to_owned(), b.to_vec(), *m)),
    );
    for (path, bytes, mode) in files {
        let mut header = ::tar::Header::new_ustar();
        header.set_size(bytes.len() as u64);
        header.set_mode(mode);
        header.set_mtime(0);
        header.set_entry_type(::tar::EntryType::Regular);
        builder
            .append_data(&mut header, &path, bytes.as_slice())
            .unwrap();
    }
    builder.into_inner().unwrap()
}

fn signed(agent: &str, version: &str, tar: &[u8], reads: &[&str]) -> (SignedHarnessBundle, String) {
    let bundle = SignedHarnessBundle {
        sha256: sha(tar),
        agent: agent.into(),
        version: version.into(),
        architecture: std::env::consts::ARCH.into(),
        executable: format!("bin/{agent}"),
        adapter: wire::adapter_for(agent).unwrap().into(),
        state_format: format!("{agent}-sessions-v1"),
        reads_state_formats: std::iter::once(format!("{agent}-sessions-v1"))
            .chain(reads.iter().map(|r| (*r).to_owned()))
            .collect(),
        capabilities: vec![],
    };
    let signature = STANDARD.encode(signing().sign(&bundle.signing_bytes()).to_bytes());
    (bundle, signature)
}

struct Fixture {
    dir: tempfile::TempDir,
    config: Config,
}
fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let image = |version: &str| {
        Some(HarnessBinding {
            sha256: None,
            version: version.into(),
            state_format: "image-tested-v1".into(),
        })
    };
    let config = Config {
        root: dir.path().join("data/harnesses"),
        verifying_key: signing().verifying_key(),
        architecture: std::env::consts::ARCH.into(),
        agents: vec![
            AgentConfig {
                agent: "claude".into(),
                image: image("2.1.300"),
            },
            AgentConfig {
                agent: "codex".into(),
                image: None,
            },
        ],
    };
    Fixture { dir, config }
}

#[test]
fn artifacts_are_verified_before_anything_is_installed() {
    let f = fixture();
    let dir = f.dir.path().join("work");
    private_directory(&dir).unwrap();
    let tar = bundle_tar("claude", "2.1.312", &[]);
    let (bundle, signature) = signed("claude", "2.1.312", &tar, &[]);
    verify_bundle(
        &bundle,
        &signature,
        &signing().verifying_key(),
        std::env::consts::ARCH,
    )
    .unwrap();
    let mut tampered = bundle.clone();
    tampered.version = "2.1.313".into();
    assert!(
        verify_bundle(
            &tampered,
            &signature,
            &signing().verifying_key(),
            std::env::consts::ARCH
        )
        .is_err()
    );
    assert!(
        verify_bundle(
            &bundle,
            &signature,
            &SigningKey::from_bytes(&[1; 32]).verifying_key(),
            std::env::consts::ARCH
        )
        .is_err()
    );
    assert!(verify_bundle(&bundle, &signature, &signing().verifying_key(), "riscv64").is_err());

    // Digest mismatch.
    let compressed = dir.join("evil.zst");
    std::fs::write(&compressed, zstd::encode_all(&b"evil"[..], 3).unwrap()).unwrap();
    assert_eq!(
        store::decompress(&compressed, &dir.join("evil.tar"), &bundle.sha256)
            .unwrap_err()
            .to_string(),
        ARTIFACT_INVALID
    );
    // Links and traversal are refused.
    for evil in ["link", "traversal"] {
        let mut builder = ::tar::Builder::new(Vec::new());
        let mut header = ::tar::Header::new_gnu();
        header.set_size(0);
        if evil == "link" {
            header.set_entry_type(::tar::EntryType::Symlink);
            builder
                .append_link(&mut header, "bin/claude", "/etc/passwd")
                .unwrap();
        } else {
            header.set_entry_type(::tar::EntryType::Regular);
            header.as_old_mut().name[..9].copy_from_slice(b"../escape");
            header.set_cksum();
            builder.append(&header, &[][..]).unwrap();
        }
        let path = dir.join(format!("{evil}.tar"));
        std::fs::write(&path, builder.into_inner().unwrap()).unwrap();
        let tree = dir.join(format!("{evil}-tree"));
        private_directory(&tree).unwrap();
        assert!(store::extract(&path, &tree, &bundle).is_err(), "{evil}");
    }
    // The probe demands the exact version.
    let tree = dir.join("tree");
    private_directory(&tree).unwrap();
    std::fs::write(dir.join("ok.tar"), &tar).unwrap();
    let executable = store::extract(&dir.join("ok.tar"), &tree, &bundle).unwrap();
    store::probe(&executable, "2.1.312").unwrap();
    assert_eq!(
        store::probe(&executable, "2.1.31").unwrap_err().to_string(),
        PROBE_FAILED
    );
    assert!(store::reports_version("claude 2.1.312 (x)", "2.1.312"));
    assert!(!store::reports_version("2.1.3120", "2.1.312"));
    assert!(!store::reports_version("12.1.312", "2.1.312"));
}

#[tokio::test]
async fn wake_reconfirms_staged_codex_and_continues_image_session_at_idle_boundary() {
    use axum::{
        Json, Router,
        routing::{get, post},
    };
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use tokio_util::sync::CancellationToken;
    struct Busy(AtomicBool);
    impl crate::updates::Activity for Busy {
        fn working(&self) -> bool {
            self.0.load(Ordering::SeqCst)
        }
        fn mailbox_quiescent(&self) -> bool {
            true
        }
    }
    const IMAGE: &str = "codex-claude-grok-candidate-v1";
    let mut f = fixture();
    f.config.agents[1].image = Some(HarnessBinding {
        sha256: None,
        version: "0.166.0".into(),
        state_format: IMAGE.into(),
    });
    let session = f.dir.path().join("session.jsonl");
    let transcript = b"{\"session\":\"old-chat\",\"turn\":12}\n";
    std::fs::write(&session, transcript).unwrap();
    let store = Harnesses::open(f.config.clone());
    let tar = bundle_tar("codex", "0.177.3", &[]);
    let (incompatible, _) = signed("codex", "0.177.3", &tar, &[]);
    assert_eq!(
        store.compatible(&incompatible).unwrap_err().to_string(),
        STATE_INCOMPATIBLE
    );
    let (bundle, signature) = signed("codex", "0.177.3", &tar, &[IMAGE]);
    let compressed = zstd::encode_all(tar.as_slice(), 1).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let offer = wire::HarnessOffer {
        directives: vec![wire::HarnessDirective {
            update_id: "codex-1".into(),
            artifact: wire::HarnessArtifact {
                bundle,
                signature,
                url: format!("{origin}/bundle"),
                compressed_size_bytes: compressed.len() as u64,
                url_expires_at: crate::now_ms() + 60_000,
            },
        }],
    };
    let app = Router::new()
        .route(
            "/v1/cloud/workspaces/workspace/runtime/updates/swap",
            post(|| async {
                Json(serde_json::json!({"token":"swap-test","expiresAt":crate::now_ms()+5000}))
            }),
        )
        .route("/bundle", get(move || async move { compressed }))
        .route(
            "/v1/cloud/workspaces/workspace/runtime/harness-updates",
            post(move || async move { Json(offer) }),
        )
        .route(
            "/v1/cloud/workspaces/workspace/runtime/harness-updates/attestation",
            post(|| async { Json(serde_json::json!({})) }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let authority = crate::Authority::new(&origin).unwrap();
    let (_credentials, watched) = tokio::sync::watch::channel(serde_json::from_value(serde_json::json!({"workspaceId":"workspace","zuseAccountId":"account","chatId":"chat","initialSessionId":"session","runtimeCredential":"test","runtimeGeneration":1,"gatewayEpoch":1,"runtimeCredentialExpiresAt":crate::now_ms()+600_000,"gatewayUrl":"wss://test.invalid","gatewayProtocol":"test","sealedTranscriptKey":"synthetic"})).unwrap());
    let busy = Arc::new(Busy(AtomicBool::new(true)));
    let cancel = CancellationToken::new();
    let task = tokio::spawn(Updater::new(store.clone()).unwrap().run(
        authority.clone(),
        watched,
        busy.clone(),
        cancel.clone(),
    ));
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !store.has_staged() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(store.has_staged());
    assert_eq!(store.current("codex").unwrap().version, "0.166.0");
    authority.update_wake.wake();
    busy.0.store(false, Ordering::SeqCst);
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        // Adoption is local; the durable report completes asynchronously.
        while store.current("codex").unwrap().version != "0.177.3"
            || !store.pending_attestations().is_empty()
        {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(store.current("codex").unwrap().version, "0.177.3");
    assert!(store.pending_attestations().is_empty());
    cancel.cancel();
    task.await.unwrap();
    server.abort();
    let reopened = Harnesses::open(f.config);
    let output = std::process::Command::new(reopened.executable("codex").unwrap())
        .arg("resume")
        .arg(&session)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout.as_slice(), transcript);
}

#[tokio::test]
async fn missing_bundles_are_permanent_failures_while_server_outages_are_retryable() {
    use axum::{Router, http::StatusCode};
    let fixture = fixture();
    let store = Harnesses::open(fixture.config);
    let updater = Updater::new(store).unwrap();
    for (status, expected) in [
        (StatusCode::NOT_FOUND, agent::ARTIFACT_UNAVAILABLE),
        (StatusCode::GONE, agent::ARTIFACT_UNAVAILABLE),
        (StatusCode::SERVICE_UNAVAILABLE, DOWNLOAD_FAILED),
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/missing", listener.local_addr().unwrap());
        let app = Router::new().fallback(move || async move { status });
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let (bundle, signature) = signed("codex", "0.177.3", b"missing", &[]);
        let directive = wire::HarnessDirective {
            update_id: "missing-release".into(),
            artifact: wire::HarnessArtifact {
                bundle,
                signature,
                url,
                compressed_size_bytes: 1,
                url_expires_at: crate::now_ms() + 60_000,
            },
        };
        assert_eq!(updater.download(&directive).await.unwrap_err(), expected);
        server.abort();
    }
}

/// INVARIANT (2026-12-16: a Claude Intern's unanswered question held a Codex
/// update back for 15 hours): an agent's bundle waits only for a working turn
/// of that same agent. Another agent's working turn, or a turn waiting for the
/// user's answer, never holds it.
#[tokio::test]
async fn an_agents_update_waits_only_for_its_own_working_turn() {
    use axum::{
        Json, Router,
        routing::{get, post},
    };
    use std::sync::{Arc, Mutex};
    use tokio_util::sync::CancellationToken;
    /// `working` agents have a working turn; another turn waits for input.
    struct Turns {
        working: Mutex<Vec<&'static str>>,
    }
    impl crate::updates::Activity for Turns {
        fn working(&self) -> bool {
            !self.working.lock().unwrap().is_empty()
        }
        fn agent_working(&self, agent: &str) -> bool {
            self.working.lock().unwrap().contains(&agent)
        }
        fn swap_would_interrupt(&self) -> bool {
            true
        }
        fn mailbox_quiescent(&self) -> bool {
            true
        }
    }
    const IMAGE: &str = "codex-claude-grok-candidate-v1";
    let mut f = fixture();
    f.config.agents[1].image = Some(HarnessBinding {
        sha256: None,
        version: "0.166.0".into(),
        state_format: IMAGE.into(),
    });
    let store = Harnesses::open(f.config.clone());
    let tar = bundle_tar("codex", "0.177.3", &[]);
    let (bundle, signature) = signed("codex", "0.177.3", &tar, &[IMAGE]);
    let compressed = zstd::encode_all(tar.as_slice(), 1).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let offer = wire::HarnessOffer {
        directives: vec![wire::HarnessDirective {
            update_id: "codex-1".into(),
            artifact: wire::HarnessArtifact {
                bundle,
                signature,
                url: format!("{origin}/bundle"),
                compressed_size_bytes: compressed.len() as u64,
                url_expires_at: crate::now_ms() + 60_000,
            },
        }],
    };
    let app = Router::new()
        .route(
            "/v1/cloud/workspaces/workspace/runtime/updates/swap",
            post(|| async {
                Json(serde_json::json!({"token":"swap-test","expiresAt":crate::now_ms()+5000}))
            }),
        )
        .route("/bundle", get(move || async move { compressed }))
        .route(
            "/v1/cloud/workspaces/workspace/runtime/harness-updates",
            post(move || async move { Json(offer) }),
        )
        .route(
            "/v1/cloud/workspaces/workspace/runtime/harness-updates/attestation",
            post(|| async { Json(serde_json::json!({})) }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let authority = crate::Authority::new(&origin).unwrap();
    let (_credentials, watched) = tokio::sync::watch::channel(serde_json::from_value(serde_json::json!({"workspaceId":"workspace","zuseAccountId":"account","chatId":"chat","initialSessionId":"session","runtimeCredential":"test","runtimeGeneration":1,"gatewayEpoch":1,"runtimeCredentialExpiresAt":crate::now_ms()+600_000,"gatewayUrl":"wss://test.invalid","gatewayProtocol":"test","sealedTranscriptKey":"synthetic"})).unwrap());
    // A Codex turn works; a Claude turn waits for its answer.
    let turns = Arc::new(Turns {
        working: Mutex::new(vec!["codex"]),
    });
    let cancel = CancellationToken::new();
    let task = tokio::spawn(Updater::new(store.clone()).unwrap().run(
        authority.clone(),
        watched,
        turns.clone(),
        cancel.clone(),
    ));
    let budget = std::time::Duration::from_secs(10);
    tokio::time::timeout(budget, async {
        while !store.has_staged() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    // Staged in the background while the turns go on; the working Codex turn
    // holds only the swap of its own agent.
    tokio::time::sleep(agent::BOUNDARY_CHECK + std::time::Duration::from_millis(500)).await;
    assert_eq!(store.current("codex").unwrap().version, "0.166.0");
    // Codex finishes; Claude starts working; the other turn still waits.
    *turns.working.lock().unwrap() = vec!["claude"];
    tokio::time::timeout(budget, async {
        while store.current("codex").unwrap().version != "0.177.3" {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("codex adopts while claude works and another turn waits for input");
    cancel.cancel();
    task.await.unwrap();
    server.abort();
}
