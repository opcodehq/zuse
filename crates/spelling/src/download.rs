//! Getting the English dictionary: pinned files, each checked against its
//! digest, and in place only once all of them are whole.
use sha2::{Digest, Sha256};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;
use zuse_protocol::dictation::DownloadProblem;

const SILENCE: Duration = Duration::from_secs(30);

pub(crate) struct Source {
    pub name: &'static str,
    url: &'static str,
    size: usize,
    sha256: &'static str,
}

pub(crate) const AFFIXES: Source = Source {
    name: "en.aff",
    url: "https://cdn.jsdelivr.net/npm/dictionary-en@4.0.0/index.aff",
    size: 3_086,
    sha256: "8ae1f19d4840d957728ad90555d5a8dff6cc5c046279c95ff0c00fc0a0136c7b",
};
pub(crate) const AMERICAN: Source = Source {
    name: "en-US.dic",
    url: "https://cdn.jsdelivr.net/npm/dictionary-en@4.0.0/index.dic",
    size: 551_762,
    sha256: "f0b1a234bd178bdd01875b2a392a9647f888b8fe879f79c52aae62c2759b3647",
};
/// Shares its affixes with the American list, byte for byte.
pub(crate) const BRITISH: Source = Source {
    name: "en-GB.dic",
    url: "https://cdn.jsdelivr.net/npm/dictionary-en-gb@3.0.0/index.dic",
    size: 552_106,
    sha256: "869fe17ba4ee4b5401c60a666ee2d6a3dcc237f460b7294435df1cc6a799aa57",
};
const SOURCES: [Source; 3] = [AFFIXES, AMERICAN, BRITISH];

/// Bytes on the disk once downloaded.
pub const DOWNLOAD_SIZE: u64 = (AFFIXES.size + AMERICAN.size + BRITISH.size) as u64;

pub fn is_downloaded(folder: &Path) -> bool {
    folder.is_dir()
}

/// Leaves the dictionary in `folder`, or nothing there at all.
pub async fn download(folder: PathBuf) -> Result<(), DownloadProblem> {
    let client = reqwest::Client::builder()
        .https_only(true)
        .connect_timeout(SILENCE)
        .read_timeout(SILENCE)
        .build()
        .map_err(|_| DownloadProblem::Other)?;
    let mut files = Vec::new();
    for source in SOURCES {
        let bytes = fetch(&client, &source).await?;
        files.push((source.name, bytes));
    }
    let part = folder.with_extension("part");
    let write = || {
        let _ = std::fs::remove_dir_all(&part);
        std::fs::create_dir_all(&part)?;
        for (name, bytes) in &files {
            std::fs::write(part.join(name), bytes)?;
        }
        if folder.exists() {
            std::fs::remove_dir_all(&folder)?;
        }
        std::fs::rename(&part, &folder)
    };
    write().map_err(|error| match error.kind() {
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => DownloadProblem::DiskFull,
        _ => DownloadProblem::Other,
    })
}

async fn fetch(client: &reqwest::Client, source: &Source) -> Result<Vec<u8>, DownloadProblem> {
    let connection = |_| DownloadProblem::Connection;
    let mut response = client
        .get(source.url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(connection)?;
    let mut bytes = Vec::with_capacity(source.size);
    while let Some(chunk) = response.chunk().await.map_err(connection)? {
        if bytes.len() + chunk.len() > source.size {
            return Err(DownloadProblem::Checksum);
        }
        bytes.extend_from_slice(&chunk);
    }
    if format!("{:x}", Sha256::digest(&bytes)) != source.sha256 {
        return Err(DownloadProblem::Checksum);
    }
    Ok(bytes)
}
