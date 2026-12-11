//! The cloud computer's side of a move to the cloud: put a device's chat
//! into one of this computer's conversations. The caller claims the handoff
//! on the API and completes it after this returns; the checkpoint comes
//! straight from object storage, the base from the Git host.
use super::*;
use std::path::{Path, PathBuf};

/// How long a new computer may take to set up the conversation.
const SETUP_WAIT: Duration = Duration::from_secs(10 * 60);
/// How long the conversation's folder may take to become a Git checkout
/// once the conversation exists. The computer gates the import on its
/// project preparation; this covers a checkout still being swapped in.
const CHECKOUT_WAIT: Duration = if cfg!(test) {
    Duration::from_secs(2)
} else {
    Duration::from_secs(60)
};

/// What a received chat looked like, for the computer's logs.
#[derive(Debug, Clone)]
pub struct Received {
    pub size_bytes: u64,
    /// The branch the work landed on, if HEAD was not detached.
    pub branch: Option<String>,
    pub download_ms: u64,
    pub restore_ms: u64,
}

/// Where the computer records a received handoff, so a retry after a crash
/// between the import and the API's completion imports nothing twice.
fn receipt(data: &Path, handoff: &str) -> PathBuf {
    use sha2::Digest as _;
    data.join("handoff-received")
        .join(format!("{:x}", sha2::Sha256::digest(handoff.as_bytes())))
}

impl EngineRpc {
    /// Receive handoff `links` into conversation `chat_id` of this computer:
    /// download and open the checkpoint, fetch its base from the Git host,
    /// restore the staged, unstaged and untracked work and unpushed commits
    /// into the conversation's checkout, import the history and leave the
    /// agent a "what moved" note for its next prompt. Its agent CLI's own
    /// session continues when the same CLI wrote it.
    pub async fn receive_moved_chat(
        &self,
        chat_id: &str,
        links: &api::Links,
    ) -> anyhow::Result<Received> {
        let data = self.repos.data_dir().to_path_buf();
        let done = receipt(&data, &links.handoff_id);
        if let Ok(text) = std::fs::read_to_string(&done) {
            return Ok(Received {
                size_bytes: links.size_bytes,
                branch: Some(text).filter(|b| !b.is_empty()),
                download_ms: 0,
                restore_ms: 0,
            });
        }
        // A new computer may still be setting up its first conversation.
        let waiting = Instant::now();
        let chat = loop {
            if let Some(chat) = self.workspace.chat(chat_id)? {
                break chat;
            }
            anyhow::ensure!(
                waiting.elapsed() < SETUP_WAIT,
                "The conversation to move into is missing."
            );
            tokio::time::sleep(POLL).await;
        };
        anyhow::ensure!(
            chat.device_id == self.doc_host.device_id() && !chat.archived,
            "The conversation to move into is not on this computer."
        );
        anyhow::ensure!(
            !self.sessions.works_in_folder(chat_id),
            "The conversation to move into is already working."
        );
        let cwd = chat
            .cwd
            .clone()
            .ok_or_else(|| anyhow::anyhow!("The conversation has no checkout."))?;
        let cwd = crate::repos::map_chat_cwd(&cwd, &self.repos.scratch_root())
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        // Before downloading anything: the checkout the work lands in.
        let root = checkout_root(PathBuf::from(&cwd), CHECKOUT_WAIT).await?;

        let downloads = data.join("handoff-downloads");
        std::fs::create_dir_all(&downloads)?;
        let file = downloads.join(format!("{}.zip", moved_chat_name(&links.handoff_id)));
        let downloading = Instant::now();
        if let Err(error) = transfer::download(links, &file).await {
            let _ = std::fs::remove_file(&file);
            return Err(error);
        }
        let download_ms = downloading.elapsed().as_millis() as u64;
        let restoring = Instant::now();
        let sha256 = links.sha256.clone();
        let (opened, root, restored) = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
            let scratch = file.with_extension("open");
            let opened = zuse_handoff::v2::open(&file, &sha256, &scratch);
            let _ = std::fs::remove_file(&file);
            let opened = opened?;
            if let Some(base) = opened.manifest.base.as_deref() {
                transfer::fetch_base(&root, base, "the Git host")?;
            }
            let restored = zuse_handoff::v2::restore(&opened, &root)?;
            Ok((opened, root, restored))
        })
        .await??;
        let restore_ms = restoring.elapsed().as_millis() as u64;

        let conversation = &opened.manifest.conversation;
        let messages =
            self.import_moved_transcript(chat_id, conversation, api::CLOUD_NAME, false)?;
        let cwd_here = restored.cwd.to_string_lossy().into_owned();
        self.finish_moved_import(
            chat_id,
            &opened,
            &root,
            &cwd_here,
            chat.config.as_ref().map(|c| c.harness),
            &messages,
            &crate::handoff_sessions::Stores::from_env(),
        )
        .await?;
        let note = transfer::what_moved_between(
            &opened.manifest,
            &root,
            &restored,
            "the user's device",
            "a cloud computer",
        );
        self.sessions.set_handoff_note(chat_id, &note)?;
        if let Some(parent) = done.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&done, restored.branch.clone().unwrap_or_default())?;
        Ok(Received {
            size_bytes: links.size_bytes,
            branch: restored.branch,
            download_ms,
            restore_ms,
        })
    }
}

/// The Git checkout holding `cwd`, waiting up to `wait` for it to appear.
async fn checkout_root(cwd: PathBuf, wait: Duration) -> anyhow::Result<PathBuf> {
    let started = Instant::now();
    loop {
        let path = cwd.clone();
        let root = tokio::task::spawn_blocking(move || {
            crate::cloud::checkout_sync::repo::clone_root(&path)
        })
        .await?;
        if let Some(root) = root {
            return Ok(root);
        }
        if started.elapsed() >= wait {
            let path = cwd.clone();
            let why = tokio::task::spawn_blocking(move || not_a_checkout(&path)).await?;
            anyhow::bail!(
                "The conversation's folder on the cloud computer ({}) isn't a Git checkout: {why}. Try the move again once the computer has finished preparing the project.",
                cwd.display()
            );
        }
        tokio::time::sleep(POLL).await;
    }
}

/// Why `path` is not a checkout, in a few words.
pub(super) fn not_a_checkout(path: &Path) -> String {
    match std::fs::read_dir(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return "the folder doesn't exist".into();
        }
        Err(error) => return format!("the folder can't be read ({error})"),
        Ok(mut entries) => {
            if entries.next().is_none() {
                return "the folder is empty".into();
            }
        }
    }
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["rev-parse", "--show-toplevel"])
        .stdin(std::process::Stdio::null())
        .output();
    let stderr = match output {
        Ok(output) if output.status.success() => {
            return "the repository has no commit checked out".into();
        }
        Ok(output) => String::from_utf8_lossy(&output.stderr).into_owned(),
        Err(error) => return format!("Git couldn't run ({error})"),
    };
    let first = stderr
        .lines()
        .map(|line| line.trim().trim_start_matches("fatal:").trim())
        .find(|line| !line.is_empty())
        .unwrap_or("Git doesn't recognise it");
    if first.contains("dubious ownership") {
        return "Git refuses it because another user owns it".into();
    }
    first.chars().take(160).collect()
}

/// A file name for a handoff's download.
fn moved_chat_name(handoff: &str) -> String {
    super::super::cloud_move::moved_chat_id(handoff)
}
