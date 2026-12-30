//! What a chat's last step back to an earlier message removed, kept on its
//! computer for Undo until something new is sent.
use crate::EngineError;
use crate::sessions::AgentSession;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use zuse_doc::SessionMessageEntry;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Removed {
    pub rewind_id: String,
    pub entries: Vec<SessionMessageEntry>,
    pub agent: AgentMemory,
    #[serde(default)]
    pub goal: Option<zuse_protocol::ThreadGoal>,
    #[serde(default)]
    pub context: Option<zuse_protocol::ContextUsage>,
}

/// Which of its own conversations the chat's agent was in.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentMemory {
    pub session: Option<AgentSession>,
    pub history_session: Option<String>,
    pub history_owed: bool,
}

impl Removed {
    pub fn read(data: &Path, chat: &str) -> Option<Self> {
        serde_json::from_slice(&std::fs::read(path(data, chat)).ok()?).ok()
    }

    /// Returns once it would survive a crash.
    pub fn write(&self, data: &Path, chat: &str) -> Result<(), EngineError> {
        let path = path(data, chat);
        let folder = path.parent().unwrap_or(data);
        std::fs::create_dir_all(folder)?;
        let bytes = serde_json::to_vec(self).map_err(|e| EngineError::Other(e.to_string()))?;
        let mut file = tempfile::NamedTempFile::new_in(folder)?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        file.persist(&path).map_err(|e| e.error)?;
        Ok(sync_folder(folder)?)
    }

    /// Something was sent, or the chat was deleted.
    pub fn forget(data: &Path, chat: &str) {
        let _ = std::fs::remove_file(path(data, chat));
    }
}

/// Make a file just renamed into `folder` survive a power failure.
pub(crate) fn sync_folder(folder: &Path) -> std::io::Result<()> {
    // Windows can't open a folder as a file, and its journal covers renames.
    if cfg!(unix) {
        std::fs::File::open(folder)?.sync_all()?;
    }
    Ok(())
}

fn path(data: &Path, chat: &str) -> PathBuf {
    use sha2::Digest as _;
    let name = format!("{:x}.json", sha2::Sha256::digest(chat.as_bytes()));
    data.join("rewinds").join(name)
}
