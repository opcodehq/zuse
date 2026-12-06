//! Exporting a chat for a move to a connected device. The computer captures
//! a checkpoint and PUTs its sealed parts straight to object storage through
//! links the API signs for that handoff; no checkpoint byte passes through
//! the API (`zuse_protocol::cloud_handoff`).
use crate::authority::Authority;
use anyhow::{Context, Result, ensure};
use futures::{StreamExt as _, TryStreamExt as _};
use std::{
    io::{Read, Seek, SeekFrom},
    path::Path,
    time::Duration,
};
use zuse_protocol::cloud::CloudRuntimeBootstrap;
use zuse_protocol::cloud_handoff::{self as wire, cipher};

/// Parts in flight at once.
const PARALLEL: usize = 6;

fn link_allowed(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        || (url.scheme() == "http"
            && url.host_str().is_some_and(|h| {
                h == "localhost"
                    || h.parse::<std::net::IpAddr>()
                        .is_ok_and(|ip| ip.is_loopback())
            }))
}

fn read_part(file: &Path, size: u64, seq: u64) -> Result<Vec<u8>> {
    let mut handle = std::fs::File::open(file)?;
    handle.seek(SeekFrom::Start(seq * wire::PART_BYTES))?;
    let mut part = vec![0; wire::part_len(size, seq) as usize];
    handle.read_exact(&mut part)?;
    Ok(part)
}

async fn put_part(
    client: reqwest::Client,
    link: wire::PartLink,
    key: [u8; 32],
    handoff: String,
    file: std::path::PathBuf,
    size: u64,
) -> Result<()> {
    let url = reqwest::Url::parse(&link.url)
        .ok()
        .filter(link_allowed)
        .context("runtime_handoff_link_invalid")?;
    let seq = link.seq;
    let sealed = tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
        let key = zeroize::Zeroizing::new(key);
        let part = read_part(&file, size, seq)?;
        Ok(cipher::seal(&key, &handoff, seq, size, &part))
    })
    .await??;
    let mut attempt = 0;
    loop {
        attempt += 1;
        let response = client
            .put(url.clone())
            .header("if-none-match", "*")
            .header(reqwest::header::CONTENT_LENGTH, sealed.len())
            .body(sealed.clone())
            .send()
            .await;
        match response {
            // 412: an earlier attempt already stored this same sealed part.
            Ok(response)
                if response.status().is_success()
                    || response.status() == reqwest::StatusCode::PRECONDITION_FAILED =>
            {
                return Ok(());
            }
            Ok(response) if attempt < 3 && response.status().is_server_error() => {}
            Err(_) if attempt < 3 => {}
            Ok(response) => {
                anyhow::bail!("runtime_handoff_upload_failed: {}", response.status())
            }
            Err(error) => return Err(error).context("runtime_handoff_upload_failed"),
        }
        tokio::time::sleep(Duration::from_millis(500 * attempt)).await;
    }
}

/// Upload a checkpoint file for `handoff` and commit it.
pub async fn upload(
    authority: &Authority,
    bootstrap: &CloudRuntimeBootstrap,
    handoff: &str,
    file: &Path,
    sha256: &str,
    source: wire::Source,
) -> Result<()> {
    let size = std::fs::metadata(file)?.len();
    ensure!(
        size > 0 && size <= wire::MAX_BYTES,
        "cloud_handoff_too_large"
    );
    let start = wire::UploadStart {
        size_bytes: size,
        sha256: sha256.into(),
        source,
    };
    let links: wire::Links = serde_json::from_value(
        authority
            .post(
                &bootstrap.workspace_id,
                &["runtime", "handoffs", handoff, "upload"],
                &bootstrap.runtime_credential,
                &serde_json::to_value(&start)?,
            )
            .await?,
    )
    .context("runtime_handoff_links_invalid")?;
    ensure!(
        links.size_bytes == size
            && links.part_bytes == wire::PART_BYTES
            && links.parts.len() as u64 == wire::part_count(size)
            && links
                .parts
                .iter()
                .enumerate()
                .all(|(index, link)| link.seq == index as u64),
        "runtime_handoff_links_invalid"
    );
    let key = zuse_protocol::cloud_assets::cipher::key(&links.key)
        .context("runtime_handoff_links_invalid")?;
    // Uploads outlast the API client's short request timeout.
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(300))
        .build()?;
    futures::stream::iter(links.parts.into_iter().map(|link| {
        put_part(
            client.clone(),
            link,
            key,
            handoff.to_owned(),
            file.to_path_buf(),
            size,
        )
    }))
    .buffer_unordered(PARALLEL)
    .try_collect::<Vec<()>>()
    .await?;
    authority
        .post(
            &bootstrap.workspace_id,
            &["runtime", "handoffs", handoff, "commit"],
            &bootstrap.runtime_credential,
            &serde_json::json!({}),
        )
        .await?;
    Ok(())
}

/// Tell the API this computer could not export; the chat stays here.
pub async fn report_failure(
    authority: &Authority,
    bootstrap: &CloudRuntimeBootstrap,
    handoff: &str,
    reason: &str,
) -> Result<()> {
    let reason: String = reason.chars().take(300).collect();
    authority
        .post(
            &bootstrap.workspace_id,
            &["runtime", "handoffs", handoff, "fail"],
            &bootstrap.runtime_credential,
            &serde_json::to_value(wire::Fail { reason })?,
        )
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Json, Router,
        body::Bytes,
        extract::{Path as AxumPath, State},
        http::{HeaderMap, StatusCode},
        routing::{post, put},
    };
    use std::{
        collections::BTreeMap,
        sync::{Arc, Mutex},
    };

    #[derive(Clone, Default)]
    struct Server {
        origin: Arc<Mutex<String>>,
        objects: Arc<Mutex<BTreeMap<u64, Vec<u8>>>>,
        committed: Arc<Mutex<bool>>,
        failed: Arc<Mutex<Option<String>>>,
        refused_once: Arc<Mutex<bool>>,
    }

    const KEY: [u8; 32] = [5; 32];

    fn bootstrap() -> CloudRuntimeBootstrap {
        serde_json::from_value(serde_json::json!({
            "workspaceId":"workspace", "zuseAccountId":"owner", "chatId":"chat",
            "initialSessionId":"session", "runtimeCredential":"fixture",
            "runtimeGeneration":1, "gatewayEpoch":1,
            "runtimeCredentialExpiresAt":crate::now_ms()+60_000,
            "gatewayUrl":"wss://api.test.example", "gatewayProtocol":"fixture",
            "rpcProtocol":"zuse-rpc-v1", "sealedTranscriptKey":"fixture"
        }))
        .unwrap()
    }

    async fn serve(server: Server) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        *server.origin.lock().unwrap() = origin.clone();
        let app = Router::new()
            .route(
                "/v1/cloud/workspaces/workspace/runtime/handoffs/handoff_1/upload",
                post(
                    |State(server): State<Server>,
                     headers: HeaderMap,
                     Json(start): Json<wire::UploadStart>| async move {
                        assert_eq!(headers["authorization"], "Bearer fixture");
                        let origin = server.origin.lock().unwrap().clone();
                        Json(wire::Links {
                            handoff_id: "handoff_1".into(),
                            key: zuse_protocol::cloud_assets::cipher::encode_key(&KEY),
                            size_bytes: start.size_bytes,
                            sha256: start.sha256,
                            part_bytes: wire::PART_BYTES,
                            parts: (0..wire::part_count(start.size_bytes))
                                .map(|seq| wire::PartLink {
                                    seq,
                                    url: format!("{origin}/objects/{seq}"),
                                })
                                .collect(),
                            expires_at: 0,
                        })
                    },
                ),
            )
            .route(
                "/objects/{seq}",
                put(
                    |State(server): State<Server>,
                     AxumPath(seq): AxumPath<u64>,
                     headers: HeaderMap,
                     body: Bytes| async move {
                        assert_eq!(headers["if-none-match"], "*");
                        assert!(headers.get("authorization").is_none());
                        // One transient storage failure is retried.
                        let mut refused = server.refused_once.lock().unwrap();
                        if seq == 1 && !*refused {
                            *refused = true;
                            return StatusCode::SERVICE_UNAVAILABLE;
                        }
                        server.objects.lock().unwrap().insert(seq, body.to_vec());
                        StatusCode::OK
                    },
                )
                .layer(axum::extract::DefaultBodyLimit::disable()),
            )
            .route(
                "/v1/cloud/workspaces/workspace/runtime/handoffs/handoff_1/commit",
                post(|State(server): State<Server>| async move {
                    *server.committed.lock().unwrap() = true;
                    Json(serde_json::json!({}))
                }),
            )
            .route(
                "/v1/cloud/workspaces/workspace/runtime/handoffs/handoff_1/fail",
                post(
                    |State(server): State<Server>, Json(fail): Json<wire::Fail>| async move {
                        *server.failed.lock().unwrap() = Some(fail.reason);
                        Json(serde_json::json!({}))
                    },
                ),
            )
            .with_state(server);
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        origin
    }

    #[tokio::test]
    async fn sealed_parts_go_to_their_links_and_the_checkpoint_is_committed() {
        let server = Server::default();
        let origin = serve(server.clone()).await;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("checkpoint.zip");
        let bytes: Vec<u8> = (0..wire::PART_BYTES * 2 + 7)
            .map(|i| (i % 253) as u8)
            .collect();
        std::fs::write(&file, &bytes).unwrap();
        let authority = Authority::new(&origin).unwrap();
        upload(
            &authority,
            &bootstrap(),
            "handoff_1",
            &file,
            &"a".repeat(64),
            wire::Source::default(),
        )
        .await
        .unwrap();
        assert!(*server.committed.lock().unwrap());
        let objects = server.objects.lock().unwrap();
        assert_eq!(objects.len(), 3);
        let size = bytes.len() as u64;
        let mut restored = Vec::new();
        for (seq, sealed) in objects.iter() {
            assert_eq!(
                sealed.len() as u64,
                wire::part_len(size, *seq) + wire::PART_TAG_BYTES
            );
            restored.extend(cipher::open(&KEY, "handoff_1", *seq, size, sealed).unwrap());
        }
        assert_eq!(restored, bytes);
    }

    #[tokio::test]
    async fn a_failure_is_reported_on_the_handoff() {
        let server = Server::default();
        let origin = serve(server.clone()).await;
        let authority = Authority::new(&origin).unwrap();
        report_failure(
            &authority,
            &bootstrap(),
            "handoff_1",
            "Finish or abort the rebase in progress before handing off",
        )
        .await
        .unwrap();
        assert_eq!(
            server.failed.lock().unwrap().as_deref(),
            Some("Finish or abort the rebase in progress before handing off")
        );
    }

    #[test]
    fn only_https_or_loopback_links_are_followed() {
        let ok = |u: &str| link_allowed(&reqwest::Url::parse(u).unwrap());
        assert!(ok("https://bucket.example/x"));
        assert!(ok("http://127.0.0.1:9/x"));
        assert!(!ok("http://bucket.example/x"));
        assert!(!ok("file:///etc/passwd"));
    }
}
