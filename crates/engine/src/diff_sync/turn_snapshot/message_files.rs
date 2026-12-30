//! A worktree's files as they were before each message of its chat, so going
//! back to a message can put them back.
//!
//! Each chat has its own folder: an index and one pack per different state. It
//! is separate from the latest-turn base, whose store is replaced every turn.
use super::persistence::{fail, open_store, private_dir, remove_store, repository};
use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::io::Write;

pub(crate) const DIR: &str = "message-files";
const INDEX: &str = "index.json";
/// How far back one chat's files go; the newest state always stays.
const MAX_MESSAGES: usize = 50;
const MAX_BYTES: u64 = 128 * 1024 * 1024;

/// A tree in a pack of its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SavedTree {
    pub root: PathBuf,
    repository_objects: PathBuf,
    store_id: String,
    tree: String,
    /// The index as a tree, for a state somebody may come back to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged: Option<String>,
    skipped: Vec<Vec<u8>>,
}

/// How to take back the last time files were put back.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Undo {
    pub before: SavedTree,
    /// What was put back. A file that differs from it was edited since.
    pub put_back: SavedTree,
    /// Files edited between two steps back, which stay as they are.
    #[serde(default, skip_serializing_if = "HashSet::is_empty")]
    pub edited: HashSet<Vec<u8>>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Index {
    chat_id: String,
    /// Oldest first.
    messages: Vec<Before>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo: Option<Undo>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Before {
    message_id: String,
    files: SavedTree,
}

impl Index {
    pub fn before(&self, message: &str) -> Option<&SavedTree> {
        self.messages
            .iter()
            .find(|before| before.message_id == message)
            .map(|before| &before.files)
    }

    fn stores(&self) -> HashSet<&str> {
        let undo = self.undo.iter().flat_map(|u| [&u.before, &u.put_back]);
        self.messages
            .iter()
            .map(|before| &before.files)
            .chain(undo)
            .map(|files| files.store_id.as_str())
            .collect()
    }
}

/// One chat's folder. Callers hold the chat's `persist_gates` lock.
pub(super) struct MessageFiles {
    dir: PathBuf,
    chat: String,
}

impl MessageFiles {
    pub fn of(data: &Path, chat: &str) -> Result<Self, EngineError> {
        let name = format!("{:x}", Sha256::digest(chat.as_bytes()));
        Ok(Self {
            dir: std::path::absolute(data.join(DIR).join(name))?,
            chat: chat.to_owned(),
        })
    }

    pub fn load(&self) -> Result<Index, EngineError> {
        match std::fs::read(self.dir.join(INDEX)) {
            Ok(bytes) => serde_json::from_slice::<Index>(&bytes)
                .ok()
                .filter(|index| index.chat_id == self.chat)
                .ok_or_else(|| fail("This chat's saved files are damaged; they were kept.")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Index {
                chat_id: self.chat.clone(),
                ..Default::default()
            }),
            Err(error) => Err(error.into()),
        }
    }

    /// Write the index, then remove every pack it no longer names.
    pub fn save(&self, index: &Index) -> Result<(), EngineError> {
        private_dir(&self.dir)?;
        let bytes = serde_json::to_vec(index).map_err(|e| EngineError::Other(e.to_string()))?;
        let mut file = tempfile::NamedTempFile::new_in(&self.dir)?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        file.persist(self.dir.join(INDEX)).map_err(|e| e.error)?;
        crate::rewind::sync_folder(&self.dir)?;
        let kept = index.stores();
        for entry in std::fs::read_dir(self.stores())?.flatten() {
            if !kept.contains(entry.file_name().to_string_lossy().as_ref()) {
                remove_store(&entry.path());
            }
        }
        Ok(())
    }

    pub async fn pack(
        &self,
        root: &Path,
        snapshot: &TreeSnapshot,
        staged: Option<String>,
    ) -> Result<SavedTree, EngineError> {
        private_dir(&self.dir)?;
        let (repository_objects, commit) = repository(root).await?;
        let (store_id, store) = snapshot
            .pack_into(
                &self.stores(),
                root,
                &repository_objects,
                commit,
                staged.as_deref(),
                MAX_BYTES,
            )
            .await?;
        // From here on `save` decides what stays.
        store.persistent.store(true, Ordering::Release);
        Ok(SavedTree {
            root: root.to_owned(),
            repository_objects,
            store_id,
            tree: snapshot.tree.clone(),
            staged,
            skipped: (*snapshot.skipped).clone(),
        })
    }

    pub fn open(&self, saved: &SavedTree) -> Result<TreeSnapshot, EngineError> {
        let dir = self.stores().join(&saved.store_id);
        if !dir.join("objects/pack").is_dir() {
            return Err(fail("The saved files are missing."));
        }
        Ok(TreeSnapshot {
            tree: saved.tree.clone(),
            store: open_store(dir, &saved.repository_objects),
            skipped: Arc::new(saved.skipped.clone()),
        })
    }

    /// Remember `snapshot` as the files before `message`. A message whose turn
    /// starts again keeps its first state.
    pub async fn keep(
        &self,
        message: &str,
        root: &Path,
        snapshot: &TreeSnapshot,
    ) -> Result<(), EngineError> {
        let mut index = self.load()?;
        if index.before(message).is_some() {
            return Ok(());
        }
        // Something new was sent: the last rewind can't be undone any more.
        let had_undo = index.undo.take().is_some();
        let same = index
            .messages
            .last()
            .map(|before| &before.files)
            .filter(|last| {
                last.root == root && last.tree == snapshot.tree && last.skipped == *snapshot.skipped
            })
            .cloned();
        let files = match same {
            Some(files) => files,
            None => match self.pack(root, snapshot, None).await {
                Ok(files) => files,
                Err(error) => {
                    if had_undo {
                        self.save(&index)?;
                    }
                    return Err(error);
                }
            },
        };
        index.messages.push(Before {
            message_id: message.to_owned(),
            files,
        });
        self.evict(&mut index);
        self.save(&index)
    }

    fn evict(&self, index: &mut Index) {
        let mut seen = HashSet::new();
        let mut bytes = 0;
        let fits = index
            .messages
            .iter()
            .rev()
            .take(MAX_MESSAGES)
            .take_while(|before| {
                if seen.insert(before.files.store_id.clone()) {
                    bytes += pack_bytes(&self.stores().join(&before.files.store_id));
                }
                bytes <= MAX_BYTES
            })
            .count()
            .max(1);
        index.messages.drain(..index.messages.len() - fits);
    }

    /// Nothing was sent for `unused`: only what Undo still needs stays.
    pub fn expire(&self, unused: Duration) -> Result<(), EngineError> {
        if unused_for(&self.dir).is_none_or(|time| time <= unused) {
            return Ok(());
        }
        let mut index = self.load()?;
        if index.undo.is_none() {
            self.forget();
            return Ok(());
        }
        index.messages.clear();
        self.save(&index)
    }

    #[cfg(test)]
    pub fn age(&self, by: Duration) {
        let index = std::fs::File::options()
            .write(true)
            .open(self.dir.join(INDEX))
            .unwrap();
        index
            .set_modified(std::time::SystemTime::now() - by)
            .unwrap();
    }

    pub fn forget(&self) {
        for entry in std::fs::read_dir(self.stores())
            .into_iter()
            .flatten()
            .flatten()
        {
            remove_store(&entry.path());
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }

    fn stores(&self) -> PathBuf {
        self.dir.join("stores")
    }
}

fn pack_bytes(store: &Path) -> u64 {
    std::fs::read_dir(store.join("objects/pack"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.metadata().ok())
        .map(|metadata| metadata.len())
        .sum()
}

/// How long ago the saved files in `dir` last changed.
fn unused_for(dir: &Path) -> Option<Duration> {
    let changed = std::fs::metadata(dir.join(INDEX)).ok()?.modified().ok()?;
    Some(changed.elapsed().unwrap_or_default())
}

/// Chats with saved files.
pub(super) fn chats(data: &Path) -> Vec<String> {
    std::fs::read_dir(data.join(DIR))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let index = std::fs::read(entry.path().join(INDEX)).ok()?;
            let index: Index = serde_json::from_slice(&index).ok()?;
            Some(index.chat_id)
        })
        .collect()
}
