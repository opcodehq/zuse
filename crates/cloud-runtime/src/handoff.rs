//! Exporting a chat for a move to a connected device. The computer captures
//! a checkpoint and PUTs its sealed parts straight to object storage through
//! links the API signs for that handoff; no checkpoint byte passes through
//! the API (`zuse_protocol::cloud_handoff`).
//!
//! The other way, a device's chat moving here: the computer claims the
//! device's uploaded checkpoint (signed GET links) and completes the move
//! once it restored the chat.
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

/// Claim a device's uploaded checkpoint for a move to this computer: its
/// signed GET links.
pub async fn claim(
    authority: &Authority,
    bootstrap: &CloudRuntimeBootstrap,
    handoff: &str,
) -> Result<wire::Claimed> {
    serde_json::from_value(
        authority
            .post(
                &bootstrap.workspace_id,
                &["runtime", "handoffs", handoff, "claim"],
                &bootstrap.runtime_credential,
                &serde_json::json!({}),
            )
            .await?,
    )
    .context("runtime_handoff_links_invalid")
}

/// The device's chat is restored into conversation `session`: the API lets
/// it take commands and deletes the checkpoint.
pub async fn complete(
    authority: &Authority,
    bootstrap: &CloudRuntimeBootstrap,
    handoff: &str,
    session: &str,
) -> Result<()> {
    authority
        .post(
            &bootstrap.workspace_id,
            &["runtime", "handoffs", handoff, "complete"],
            &bootstrap.runtime_credential,
            &serde_json::to_value(wire::RuntimeComplete {
                session_id: session.into(),
            })?,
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

    #[test]
    fn only_https_or_loopback_links_are_followed() {
        let ok = |u: &str| link_allowed(&reqwest::Url::parse(u).unwrap());
        assert!(ok("https://bucket.example/x"));
        assert!(ok("http://127.0.0.1:9/x"));
        assert!(!ok("http://bucket.example/x"));
        assert!(!ok("file:///etc/passwd"));
    }
}
