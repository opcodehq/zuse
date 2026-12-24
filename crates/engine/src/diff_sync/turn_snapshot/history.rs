//! What a chat's folder looked like after each of its turns, so the code can
//! go back to one of them.
//!
//! ```text
//! {data}/turn-snapshots/history/{chat}/log.json        the points, oldest first
//!                                     /{store}/objects  their git objects
//! ```
//!
//! A point stores only what the commit checked out at the time does not hold:
//! the files a turn left uncommitted, once per chat. Everything else is read
//! from the checkout's own objects, so a point can outlive a commit it needs
//! (a branch deleted and pruned). [`missing_objects`] finds that out before
//! anything is offered.
//!
//! Bounded per chat by [`MAX_POINTS`] and [`MAX_STORE_BYTES`], and by
//! [`KEEP`] for chats nobody uses any more.
use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Write as _;

const HISTORY: &str = "history";
const MAX_LOG: u64 = 32 * 1024 * 1024;
/// Points a chat keeps. Dropping them rewrites the store, so it happens in
/// batches of [`POINTS_SLACK`].
pub(in crate::diff_sync) const MAX_POINTS: usize = 50;
const POINTS_SLACK: usize = 10;
const MAX_STORE_BYTES: u64 = 1024 * 1024 * 1024;
/// Untouched histories go after git's own default for unreachable commits.
const KEEP: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// One saved state, named by the transcript entry that offers it: a reply, or
/// the row a restore left (whose state is what the restore replaced).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::diff_sync) struct Point {
    pub id: String,
    pub root: PathBuf,
    pub at: chrono::DateTime<chrono::Utc>,
    /// The state this point brings back, byte for byte (see [`exact`]).
    pub tree: String,
    #[serde(default)]
    pub skipped: Vec<Vec<u8>>,
    pub head: Option<String>,
    pub branch: Option<String>,
    /// The folder before and after the event, for telling which files changed
    /// between events, as git stores them. A turn ends in this point's state;
    /// a restore starts from it.
    pub before: Option<String>,
    pub after: Option<String>,
    /// A restore's point: the state it left, byte for byte.
    #[serde(default)]
    pub left: Option<String>,
    /// Set on a restore's point: what it restored.
    #[serde(default)]
    pub restored: Option<Restored>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::diff_sync) struct Restored {
    pub message_id: String,
    pub title: String,
    pub undone: bool,
    /// Files it created. Undo removes them even where git ignores them now.
    #[serde(default)]
    pub created: Vec<Vec<u8>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::diff_sync) struct Log {
    version: u32,
    chat_id: String,
    repository_objects: PathBuf,
    store_id: String,
    pub points: Vec<Point>,
    /// Ids of points dropped for space, so a client can say why.
    #[serde(default)]
    pub dropped: Vec<String>,
}

fn history_root(data: &Path) -> PathBuf {
    data.join(STORE_DIR).join(HISTORY)
}

fn chat_dir(data: &Path, chat: &str) -> PathBuf {
    history_root(data).join(format!("{:x}", Sha256::digest(chat.as_bytes())))
}

fn private_dir(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn is_tree(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Point {
    /// Its state as git stores it.
    pub(in crate::diff_sync) fn stored(&self) -> &str {
        let stored = match self.restored {
            Some(_) => &self.before,
            None => &self.after,
        };
        stored.as_deref().unwrap_or(&self.tree)
    }

    fn trees(&self) -> impl Iterator<Item = &str> {
        [
            Some(&self.tree),
            self.before.as_ref(),
            self.after.as_ref(),
            self.left.as_ref(),
        ]
        .into_iter()
        .flatten()
        .map(String::as_str)
    }
}

/// The chat's points; `None` when it has none or they cannot be read.
pub(in crate::diff_sync) fn read(data: &Path, chat: &str) -> Option<Log> {
    let path = chat_dir(data, chat).join("log.json");
    if std::fs::metadata(&path).ok()?.len() > MAX_LOG {
        return None;
    }
    let log: Log = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    let valid = log.version == 1
        && log.chat_id == chat
        && uuid::Uuid::parse_str(&log.store_id).is_ok()
        && log.points.iter().all(|point| point.trees().all(is_tree));
    valid.then_some(log)
}

pub(in crate::diff_sync) fn forget(data: &Path, chat: &str) {
    let _ = std::fs::remove_dir_all(chat_dir(data, chat));
}

/// Drop the histories of chats that have not run for [`KEEP`]. Runs to its
/// end before any turn is admitted, so it never drops one just saved to.
pub(in crate::diff_sync) fn sweep(data: &Path) {
    let histories = std::fs::read_dir(history_root(data));
    for entry in histories.into_iter().flatten().flatten() {
        let used = std::fs::metadata(entry.path().join("log.json"))
            .or_else(|_| entry.metadata())
            .and_then(|metadata| metadata.modified());
        if used.is_ok_and(|at| at.elapsed().is_ok_and(|age| age > KEEP)) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

impl Log {
    fn store(&self, data: &Path) -> Result<ObjectStore, EngineError> {
        Ok(ObjectStore {
            dir: std::path::absolute(chat_dir(data, &self.chat_id).join(&self.store_id))?,
            alternates: ObjectStore::alternates_for_objects_dir(&self.repository_objects),
            _base: None,
            persistent: AtomicBool::new(true),
        })
    }

    /// The saved state of one point, readable by git.
    pub(in crate::diff_sync) fn snapshot(
        &self,
        data: &Path,
        point: &Point,
    ) -> Result<TreeSnapshot, EngineError> {
        Ok(TreeSnapshot {
            tree: point.tree.clone(),
            store: Arc::new(self.store(data)?),
            skipped: Arc::new(point.skipped.clone()),
        })
    }

    fn trees(&self) -> std::collections::BTreeSet<&str> {
        self.points.iter().flat_map(Point::trees).collect()
    }

    fn save(&self, data: &Path) -> Result<(), EngineError> {
        let dir = chat_dir(data, &self.chat_id);
        private_dir(&dir)?;
        let bytes = serde_json::to_vec(self).map_err(|e| EngineError::Other(e.to_string()))?;
        if bytes.len() as u64 > MAX_LOG {
            return Err(EngineError::Other(
                "saved turn list exceeds its limit".into(),
            ));
        }
        let mut file = tempfile::NamedTempFile::new_in(&dir)?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        file.persist(dir.join("log.json"))
            .map_err(|e| EngineError::Other(e.error.to_string()))?;
        #[cfg(unix)]
        std::fs::File::open(&dir)?.sync_all()?;
        Ok(())
    }
}

/// Drop one point. Its objects go with the next compaction.
pub(in crate::diff_sync) fn remove(data: &Path, chat: &str, id: &str) -> Result<(), EngineError> {
    let Some(mut log) = read(data, chat) else {
        return Ok(());
    };
    log.points.retain(|point| point.id != id);
    log.save(data)
}

/// Save `point`, whose trees `snapshot` can read. A point with an existing id
/// replaces it. The files are on disk when this returns. `trim`
/// drops points over the limits, which invalidates earlier [`TreeSnapshot`]s
/// of this chat.
pub(in crate::diff_sync) async fn record(
    data: &Path,
    chat: &str,
    root: &Path,
    point: Point,
    snapshot: &TreeSnapshot,
    trim: bool,
) -> Result<(), EngineError> {
    let repository_objects = repository_objects(root).await?;
    let mut log = match read(data, chat) {
        Some(log) if log.repository_objects == repository_objects => log,
        // Another repository, or nothing readable: earlier points are void.
        _ => {
            forget(data, chat);
            Log {
                version: 1,
                chat_id: chat.to_owned(),
                repository_objects,
                store_id: uuid::Uuid::new_v4().to_string(),
                points: Vec::new(),
                dropped: Vec::new(),
            }
        }
    };
    let store = log.store(data)?;
    private_dir(&chat_dir(data, chat))?;
    private_dir(&store.objects_dir().join("pack"))?;
    let known: Vec<String> = log.trees().into_iter().map(str::to_owned).collect();
    let trees: Vec<&str> = point
        .trees()
        .filter(|tree| !known.iter().any(|known| known == tree))
        .collect();
    // A turn that changed no file has nothing new to save.
    if !trees.is_empty() {
        let mut alternates = snapshot.store.alternates.clone();
        alternates.push(ALTERNATES_SEPARATOR.to_string());
        alternates.push(alternates_value(&[&store.objects_dir()]));
        let objects = snapshot.store.objects_dir();
        let write = |known: &[String]| {
            let head = point.head.as_deref().into_iter();
            let known = known.to_vec();
            let (objects, alternates, store, trees) = (&objects, &alternates, &store, &trees);
            async move { pack(root, objects, alternates, store, trees, head, &known).await }
        };
        // An older point git can no longer read must not stop newer ones.
        if write(&known).await.is_err() {
            write(&[]).await?;
        }
    }
    log.points.retain(|other| other.id != point.id);
    log.points.push(point);
    let oversized = dir_bytes(&store.objects_dir()) > MAX_STORE_BYTES;
    let excess = if !trim {
        0
    } else if oversized && log.points.len() > 1 {
        log.points.len() / 2
    } else if log.points.len() > MAX_POINTS + POINTS_SLACK {
        log.points.len() - MAX_POINTS
    } else {
        0
    };
    if excess > 0 {
        let old = store.dir.clone();
        log.dropped
            .extend(log.points.drain(..excess).map(|point| point.id));
        let stale = log.dropped.len().saturating_sub(1_000);
        log.dropped.drain(..stale);
        match compact(data, root, &log).await {
            Ok(store_id) => {
                log.store_id = store_id;
                log.save(data)?;
                let _ = std::fs::remove_dir_all(old);
                return Ok(());
            }
            Err(error) => {
                tracing::warn!(%chat, %error, "saved turns could not be compacted");
            }
        }
    }
    log.save(data)
}

/// Copy the objects the remaining points need into a fresh store.
async fn compact(data: &Path, root: &Path, log: &Log) -> Result<String, EngineError> {
    let old = log.store(data)?;
    let mut next = log.clone();
    next.store_id = uuid::Uuid::new_v4().to_string();
    let store = next.store(data)?;
    private_dir(&store.objects_dir().join("pack"))?;
    let trees: Vec<&str> = log.trees().into_iter().collect();
    let heads = log.points.iter().filter_map(|point| point.head.as_deref());
    let packed = pack(
        root,
        &old.objects_dir(),
        &old.alternates,
        &store,
        &trees,
        heads,
        &[],
    )
    .await;
    if packed.is_err() {
        let _ = std::fs::remove_dir_all(&store.dir);
    }
    packed.map(|()| next.store_id)
}

/// Write the objects of `trees` that neither the commits `heads` nor the
/// trees `known` hold into `into`, as one pack.
async fn pack(
    root: &Path,
    objects: &Path,
    alternates: &OsStr,
    into: &ObjectStore,
    trees: &[&str],
    heads: impl Iterator<Item = &str>,
    known: &[String],
) -> Result<(), EngineError> {
    let mut input = String::new();
    for tree in trees {
        input.push_str(&format!("{tree}\n"));
    }
    let heads: std::collections::BTreeSet<&str> = heads.collect();
    for head in heads {
        // A commit that is gone cannot lend its objects.
        if let Ok(tree) = capture_git(
            root,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{head}^{{tree}}"),
            ],
            256,
        )
        .await
        {
            let tree = String::from_utf8_lossy(&tree.stdout).trim().to_owned();
            if is_tree(&tree) {
                input.push_str(&format!("^{tree}\n"));
            }
        }
    }
    for tree in known {
        input.push_str(&format!("^{tree}\n"));
    }
    let pack_dir = into.objects_dir().join("pack");
    let mut cmd = tokio::process::Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.as_std_mut().creation_flags(0x08000000);
    }
    cmd.current_dir(root)
        .args([
            "-c",
            "pack.threads=1",
            "-c",
            "pack.windowMemory=16m",
            "pack-objects",
            "--revs",
            "--window=0",
            "--non-empty",
            "--quiet",
        ])
        .arg(pack_dir.join("turns"))
        .env("GIT_OBJECT_DIRECTORY", objects)
        .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", alternates)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let run = async {
        let mut child = cmd.spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(input.as_bytes()).await?;
        }
        if child.wait().await?.success() {
            Ok(())
        } else {
            Err(EngineError::Other(
                "Could not save the state of the files.".into(),
            ))
        }
    };
    tokio::time::timeout(SNAPSHOT_TIMEOUT, run)
        .await
        .map_err(|_| EngineError::Other("Saving the state of the files timed out.".into()))??;
    flush_packs(&pack_dir)?;
    Ok(())
}

/// Whether git can no longer read all of a point's state.
pub(in crate::diff_sync) async fn missing_objects(
    root: &Path,
    snapshot: &TreeSnapshot,
    point: &Point,
) -> bool {
    super::super::capture_git_in(
        root,
        &[
            "rev-list",
            "--objects",
            "--quiet",
            &point.tree,
            point.stored(),
        ],
        1024,
        Some(snapshot),
    )
    .await
    .is_err()
}

async fn repository_objects(root: &Path) -> Result<PathBuf, EngineError> {
    let listed = capture_git(
        root,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "objects",
        ],
        16 * 1024,
    )
    .await?;
    let path = listed.stdout.trim_ascii_end();
    if path.is_empty() {
        return Err(EngineError::Other("git object directory unknown".into()));
    }
    Ok(PathBuf::from(path_argument(path)))
}

fn dir_bytes(dir: &Path) -> u64 {
    std::fs::read_dir(dir.join("pack"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.metadata().ok())
        .map(|metadata| metadata.len())
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sweep_is_over_when_it_returns_and_keeps_recent_chats() {
        let tmp = tempfile::tempdir().unwrap();
        for (chat, age) in [("old", KEEP * 2), ("recent", KEEP / 2)] {
            let dir = chat_dir(tmp.path(), chat);
            std::fs::create_dir_all(&dir).unwrap();
            let log = std::fs::File::create(dir.join("log.json")).unwrap();
            log.set_modified(std::time::SystemTime::now() - age)
                .unwrap();
        }
        sweep(tmp.path());
        assert!(!chat_dir(tmp.path(), "old").exists());
        assert!(chat_dir(tmp.path(), "recent").exists());
    }
}
