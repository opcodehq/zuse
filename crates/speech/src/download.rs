//! Fetching a model file: resumable, checked against its pinned digest, and
//! only given its real name once it is whole.
use crate::catalog::Model;
use futures::StreamExt as _;
use sha2::{Digest, Sha256};
use std::io::{ErrorKind, Read as _};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::AsyncWriteExt as _;
use zuse_protocol::dictation::DownloadProblem;

const ATTEMPTS: u32 = 4;
/// A connection that sends nothing for this long is dropped and resumed.
const SILENCE: Duration = Duration::from_secs(30);

pub(crate) enum Progress {
    Received(u64),
    Checking,
}

pub(crate) fn partial(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".part");
    name.into()
}

/// What an earlier attempt left behind is continued. A file that fails its
/// check is deleted.
pub(crate) async fn fetch(
    model: &Model,
    path: &Path,
    progress: impl Fn(Progress),
) -> Result<(), DownloadProblem> {
    if let Some(folder) = path.parent() {
        tokio::fs::create_dir_all(folder).await.map_err(disk)?;
    }
    let part = partial(path);
    let client = reqwest::Client::builder()
        .connect_timeout(SILENCE)
        .read_timeout(SILENCE)
        .build()
        .map_err(|_| DownloadProblem::Other)?;
    let mut attempt = 1;
    while let Err(problem) = receive(&client, model, &part, &progress).await {
        if problem == DownloadProblem::Checksum {
            let _ = tokio::fs::remove_file(&part).await;
        }
        if problem != DownloadProblem::Connection || attempt == ATTEMPTS {
            return Err(problem);
        }
        tokio::time::sleep(Duration::from_secs(1 << attempt)).await;
        attempt += 1;
    }
    progress(Progress::Checking);
    let whole = part.clone();
    let digest = tokio::task::spawn_blocking(move || sha256(&whole))
        .await
        .map_err(|_| DownloadProblem::Other)?
        .map_err(disk)?;
    if digest != model.sha256 {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(DownloadProblem::Checksum);
    }
    // Not a point where cancelling can cut in: the model is there or it isn't.
    std::fs::rename(&part, path).map_err(disk)
}

/// Adds the bytes `part` still lacks.
async fn receive(
    client: &reqwest::Client,
    model: &Model,
    part: &Path,
    progress: &impl Fn(Progress),
) -> Result<(), DownloadProblem> {
    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(part)
        .await
        .map_err(disk)?;
    let mut received = file.metadata().await.map_err(disk)?.len();
    if received == model.size {
        return Ok(());
    }
    let mut request = client.get(&model.url);
    if received > 0 && received < model.size {
        request = request.header(reqwest::header::RANGE, format!("bytes={received}-"));
    }
    let response = request
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| DownloadProblem::Connection)?;
    if response.status() != reqwest::StatusCode::PARTIAL_CONTENT {
        file.set_len(0).await.map_err(disk)?;
        received = 0;
    }
    progress(Progress::Received(received));
    let saved = save(response, &mut file, received, model.size, progress).await;
    // Also after a lost connection: the next attempt continues from what is
    // on the disk.
    file.flush().await.map_err(disk)?;
    file.sync_all().await.map_err(disk)?;
    saved
}

async fn save(
    response: reqwest::Response,
    file: &mut tokio::fs::File,
    mut received: u64,
    size: u64,
    progress: &impl Fn(Progress),
) -> Result<(), DownloadProblem> {
    let mut chunks = response.bytes_stream();
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk.map_err(|_| DownloadProblem::Connection)?;
        received += chunk.len() as u64;
        if received > size {
            return Err(DownloadProblem::Checksum);
        }
        file.write_all(&chunk).await.map_err(disk)?;
        progress(Progress::Received(received));
    }
    if received == size {
        Ok(())
    } else {
        Err(DownloadProblem::Connection)
    }
}

fn disk(error: std::io::Error) -> DownloadProblem {
    match error.kind() {
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => DownloadProblem::DiskFull,
        _ => DownloadProblem::Other,
    }
}

fn sha256(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut block = vec![0; 1 << 20];
    loop {
        let read = file.read(&mut block)?;
        if read == 0 {
            return Ok(format!("{:x}", hash.finalize()));
        }
        hash.update(&block[..read]);
    }
}
