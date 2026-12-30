//! One private latest-turn pack per chat; no checkout objects written.
//!
//! The pack holds only what the checkout's current commit does not: a full copy
//! per chat once cost 20 GB for repositories that already had 99.8% of it. A
//! private ref keeps that commit, so project garbage collection cannot take
//! away the part the pack leaves out. Without a commit the pack is complete.
use super::*;
use crate::diff_sync::TurnSnapshot;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};

const SAVED: &str = "saved";
const MAX_RECORD: u64 = 16 * 1024 * 1024;
/// Most new data one chat may keep. Past it the base lasts until restart only.
const MAX_SAVED_BYTES: u64 = 256 * 1024 * 1024;
/// Beside a store's objects: which ref keeps the commit its pack relies on.
/// Written before the ref, so removing a store always finds it.
const PIN: &str = "pin.json";
const PIN_REFS: &str = "refs/zuse/turn/";
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pin {
    git_dir: PathBuf,
    reference: String,
    commit: String,
}
/// A finished pack its record does not name yet; dropping it removes the pack.
pub(super) struct Unpublished {
    record: Record,
    snapshot: TreeSnapshot,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    version: u32,
    chat_id: String,
    root: PathBuf,
    repository_objects: PathBuf,
    store_id: String,
    tree: String,
    skipped: Vec<Vec<u8>>,
    at: chrono::DateTime<chrono::Utc>,
}
fn saved_root(data: &Path) -> PathBuf {
    data.join(STORE_DIR).join(SAVED)
}
fn record_path(data: &Path, chat: &str) -> PathBuf {
    saved_root(data).join(format!("{:x}.json", Sha256::digest(chat.as_bytes())))
}
pub(super) fn fail(message: &str) -> EngineError {
    EngineError::Other(message.into())
}
pub(super) fn private_dir(path: &Path) -> Result<(), EngineError> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}
fn read_record(data: &Path, chat: &str) -> Result<Option<Record>, EngineError> {
    let path = record_path(data, chat);
    let metadata = match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
        Ok(m) => m,
    };
    if !metadata.is_file() || metadata.len() > MAX_RECORD {
        return Err(fail(
            "Latest-turn metadata is invalid; the file was preserved.",
        ));
    }
    let r: Record = serde_json::from_slice(&std::fs::read(path)?)
        .map_err(|_| fail("Latest-turn metadata is damaged; the file was preserved."))?;
    if r.version != 1
        || r.chat_id != chat
        || !r.root.is_absolute()
        || !r.repository_objects.is_absolute()
        || uuid::Uuid::parse_str(&r.store_id).is_err()
        || !matches!(r.tree.len(), 40 | 64)
        || !r.tree.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(fail(
            "Latest-turn metadata has an invalid identity; the file was preserved.",
        ));
    }
    Ok(Some(r))
}
pub(in crate::diff_sync) fn load(
    data: &Path,
    chat: &str,
) -> Result<Option<TurnSnapshot>, EngineError> {
    let Some(r) = read_record(data, chat)? else {
        return Ok(None);
    };
    let dir = std::path::absolute(saved_root(data).join("objects").join(&r.store_id))?;
    if !std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir())
        || !dir.join("objects/pack").is_dir()
    {
        return Err(fail(
            "Latest-turn objects are missing; the metadata was preserved.",
        ));
    }
    Ok(Some(TurnSnapshot {
        root: r.root,
        at: r.at,
        tree: TreeSnapshot {
            tree: r.tree,
            skipped: Arc::new(r.skipped),
            store: open_store(dir, &r.repository_objects),
        },
    }))
}
/// Stores in use, by folder. Whoever retires one removes its files with the
/// last handle, so there may only be one set of handles per folder.
static OPEN: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<PathBuf, std::sync::Weak<ObjectStore>>>,
> = std::sync::LazyLock::new(Default::default);

pub(super) fn open_store(dir: PathBuf, repository_objects: &Path) -> Arc<ObjectStore> {
    let mut open = crate::diff_sync::lock(&OPEN);
    if let Some(store) = open.get(&dir).and_then(std::sync::Weak::upgrade) {
        return store;
    }
    let store = Arc::new(ObjectStore {
        dir: dir.clone(),
        alternates: alternates_value(&[repository_objects]),
        _base: None,
        persistent: AtomicBool::new(true),
    });
    open.retain(|_, store| store.strong_count() > 0);
    open.insert(dir, Arc::downgrade(&store));
    store
}
pub(in crate::diff_sync) fn forget(data: &Path, chat: &str) -> Result<(), EngineError> {
    // Refuse to overwrite malformed records with a new capture.
    if read_record(data, chat)?.is_some() {
        std::fs::remove_file(record_path(data, chat))?;
        #[cfg(unix)]
        std::fs::File::open(saved_root(data))?.sync_all()?;
    }
    Ok(())
}
impl TreeSnapshot {
    pub(in crate::diff_sync) fn retire(&self) {
        self.store.persistent.store(false, Ordering::Release);
    }
    pub(in crate::diff_sync) fn skipped_path(&self, path: &str) -> bool {
        self.skips(path.as_bytes())
    }
    pub(super) fn skips(&self, p: &[u8]) -> bool {
        self.skipped.iter().any(|skip| {
            p == skip
                || p.strip_prefix(skip.as_slice())
                    .is_some_and(|tail| tail.starts_with(b"/"))
        })
    }
    pub(in crate::diff_sync) async fn persist_latest(
        &self,
        data: &Path,
        chat: &str,
        root: &Path,
        at: chrono::DateTime<chrono::Utc>,
    ) -> Result<Self, EngineError> {
        // Corrupt metadata remains available for recovery, even after a later turn.
        let _ = read_record(data, chat)?;
        let (repository_objects, commit) = repository(root).await?;
        self.write_pack(data, chat, root, root, at, repository_objects, commit)
            .await?
            .publish(data)
    }
    /// A base as it was saved before packs left out the commit.
    #[cfg(test)]
    pub(super) async fn persist_full(
        &self,
        data: &Path,
        chat: &str,
        root: &Path,
        at: chrono::DateTime<chrono::Utc>,
    ) -> Result<Self, EngineError> {
        let objects = root.join(".git/objects");
        self.write_pack(data, chat, root, root, at, objects, None)
            .await?
            .publish(data)
    }
    /// Pack this tree into a new store, leaving out what `commit` holds.
    /// `cwd` is any folder git can run in; `root` is what the record names.
    #[allow(clippy::too_many_arguments)]
    async fn write_pack(
        &self,
        data: &Path,
        chat: &str,
        root: &Path,
        cwd: &Path,
        at: chrono::DateTime<chrono::Utc>,
        repository_objects: PathBuf,
        commit: Option<String>,
    ) -> Result<Unpublished, EngineError> {
        let parent = std::path::absolute(saved_root(data))?;
        private_dir(&parent)?;
        let (store_id, store) = self
            .pack_into(
                &parent.join("objects"),
                cwd,
                &repository_objects,
                commit,
                None,
                MAX_SAVED_BYTES,
            )
            .await?;
        Ok(Unpublished {
            record: Record {
                version: 1,
                chat_id: chat.into(),
                root: root.into(),
                repository_objects,
                store_id,
                tree: self.tree.clone(),
                skipped: (*self.skipped).clone(),
                at,
            },
            snapshot: Self {
                tree: self.tree.clone(),
                store,
                skipped: self.skipped.clone(),
            },
        })
    }
    /// Pack this tree, and `staged` when given, into a new store below
    /// `parent`, leaving out what `commit` holds. Dropping the store removes it
    /// unless it is made persistent.
    pub(super) async fn pack_into(
        &self,
        parent: &Path,
        cwd: &Path,
        repository_objects: &Path,
        commit: Option<String>,
        staged: Option<&str>,
        limit: u64,
    ) -> Result<(String, Arc<ObjectStore>), EngineError> {
        private_dir(parent)?;
        let id = uuid::Uuid::new_v4().to_string();
        let dir = parent.join(&id);
        private_dir(&dir)?;
        private_dir(&dir.join("objects"))?;
        private_dir(&dir.join("objects/pack"))?;
        let store = Arc::new(ObjectStore {
            dir,
            alternates: alternates_value(&[repository_objects]),
            _base: None,
            persistent: AtomicBool::new(false),
        });
        let mut wanted = format!("{}\n", self.tree());
        if let Some(staged) = staged {
            wanted.push_str(&format!("{staged}\n"));
        }
        // Where the ref cannot be written, the pack carries everything instead.
        if let Some(commit) = commit
            && pin(&store.dir, &id, repository_objects, &commit)
                .await
                .is_ok()
        {
            wanted.insert_str(0, &format!("^{commit}^{{tree}}\n"));
        }
        // Not thin: every object in the pack is whole. Git streams to disk;
        // disable delta windows to bound RAM.
        let prefix = store.objects_dir().join("pack/snapshot");
        let packed = async {
            let mut cmd = git_command();
            cmd.arg("-C")
                .arg(cwd)
                .args([
                    "-c",
                    "pack.threads=1",
                    "-c",
                    "pack.windowMemory=16m",
                    "pack-objects",
                    "--revs",
                    "--window=0",
                ])
                .arg(&prefix)
                .stdin(std::process::Stdio::piped());
            self.apply_to(&mut cmd);
            let mut child = cmd.spawn()?;
            let mut input = child.stdin.take().unwrap();
            input.write_all(wanted.as_bytes()).await?;
            drop(input);
            if !child.wait().await?.success() {
                return Err(fail("Could not preserve latest-turn objects."));
            }
            Ok::<_, EngineError>(())
        };
        tokio::time::timeout(SNAPSHOT_TIMEOUT, packed)
            .await
            .map_err(|_| fail("Preserving latest-turn objects timed out."))??;
        let pack_dir = store.objects_dir().join("pack");
        let mut packs = Vec::new();
        let mut bytes = 0;
        for entry in std::fs::read_dir(&pack_dir)? {
            let entry = entry?;
            bytes += entry.metadata()?.len();
            packs.push(entry.path());
        }
        if bytes > limit {
            return Err(fail("Latest-turn objects exceed their storage limit."));
        }
        for pack in packs {
            std::fs::File::open(pack)?.sync_all()?;
        }
        #[cfg(unix)]
        for path in [&pack_dir, &store.objects_dir(), &store.dir, parent] {
            std::fs::File::open(path)?.sync_all()?;
        }
        Ok((id, store))
    }
}
/// Where `root` keeps its objects, and its commit. An unborn branch has none:
/// a pack then carries everything.
pub(super) async fn repository(root: &Path) -> Result<(PathBuf, Option<String>), EngineError> {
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
    let objects = PathBuf::from(path_argument(strip_newline(listed.stdout.as_slice())));
    let commit = match capture_git(
        root,
        &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
        1024,
    )
    .await
    {
        Ok(head) => Some(commit_id(&head.stdout)?),
        Err(_) => None,
    };
    Ok((objects, commit))
}
impl Unpublished {
    /// Point the chat's record at this pack. Synchronous: nothing can interrupt
    /// between the durable pointer and retaining its store.
    pub(super) fn publish(self, data: &Path) -> Result<TreeSnapshot, EngineError> {
        let parent = saved_root(data);
        let bytes = serde_json::to_vec(&self.record)
            .map_err(|_| fail("Could not encode latest-turn metadata."))?;
        if bytes.len() as u64 > MAX_RECORD {
            return Err(fail("Latest-turn metadata exceeds its storage limit."));
        }
        let mut file = tempfile::NamedTempFile::new_in(&parent)?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        file.persist(record_path(data, &self.record.chat_id))
            .map_err(|e| EngineError::Other(e.error.to_string()))?;
        self.snapshot
            .store
            .persistent
            .store(true, Ordering::Release);
        crate::diff_sync::lock(&OPEN).insert(
            self.snapshot.store.dir.clone(),
            Arc::downgrade(&self.snapshot.store),
        );
        #[cfg(unix)]
        std::fs::File::open(&parent)?.sync_all()?;
        Ok(self.snapshot)
    }
}
fn strip_newline(bytes: &[u8]) -> &[u8] {
    let bytes = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    bytes.strip_suffix(b"\r").unwrap_or(bytes)
}
fn commit_id(bytes: &[u8]) -> Result<String, EngineError> {
    std::str::from_utf8(strip_newline(bytes))
        .ok()
        .filter(|id| matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_owned)
        .ok_or_else(|| fail("Git returned an invalid commit."))
}
fn git_command() -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.as_std_mut().creation_flags(0x08000000);
    }
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    cmd
}
/// `update-ref` without the project's own hooks: this ref is Zuse's business.
fn update_ref_args(git_dir: &Path) -> Vec<OsString> {
    let mut dir = OsString::from("--git-dir=");
    dir.push(git_dir);
    vec![
        dir,
        "-c".into(),
        "core.hooksPath=/dev/null".into(),
        "update-ref".into(),
    ]
}
async fn pin(
    store: &Path,
    id: &str,
    repository_objects: &Path,
    commit: &str,
) -> Result<(), EngineError> {
    let pin = Pin {
        git_dir: repository_objects
            .parent()
            .ok_or_else(|| fail("Git object directory has no parent."))?
            .to_owned(),
        reference: format!("{PIN_REFS}{id}"),
        commit: commit.to_owned(),
    };
    let bytes = serde_json::to_vec(&pin).map_err(|_| fail("Could not encode the saved commit."))?;
    let mut file = std::fs::File::create(store.join(PIN))?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    let status = git_command()
        .args(update_ref_args(&pin.git_dir))
        .args([&pin.reference, &pin.commit])
        .status()
        .await?;
    if !status.success() {
        std::fs::remove_file(store.join(PIN))?;
        return Err(fail("Could not keep the commit latest-turn objects need."));
    }
    Ok(())
}
/// Remove a store and the ref that kept its commit. Blocking.
pub(super) fn remove_store(dir: &Path) {
    if let Some(pin) = std::fs::read(dir.join(PIN))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Pin>(&bytes).ok())
        .filter(|pin| pin.reference.starts_with(PIN_REFS) && pin.git_dir.is_dir())
    {
        let mut cmd = std::process::Command::new("git");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        // A failure leaves one small ref behind, never a broken diff.
        let _ = cmd
            .args(update_ref_args(&pin.git_dir))
            .args(["-d", &pin.reference])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    let _ = std::fs::remove_dir_all(dir);
}
/// Chats with a readable record.
pub(super) fn saved_chats(data: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(saved_root(data)) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|e| e == "json"))
        .filter(|e| e.metadata().is_ok_and(|m| m.len() <= MAX_RECORD))
        .filter_map(|e| std::fs::read(e.path()).ok())
        .filter_map(|bytes| serde_json::from_slice::<Record>(&bytes).ok())
        .map(|record| record.chat_id)
        .collect()
}
/// A smaller pack for a base saved as a full copy of its repository, or `None`
/// when it already is small or nothing can stand in for the copy. The old
/// pack stays the chat's base until the caller publishes the new one.
pub(super) async fn shrink(data: &Path, chat: &str) -> Result<Option<Unpublished>, EngineError> {
    let (Some(record), Some(saved)) = (read_record(data, chat)?, load(data, chat)?) else {
        return Ok(None);
    };
    if saved.tree.store.dir.join(PIN).exists() {
        return Ok(None);
    }
    let Some(git_dir) = record.repository_objects.parent().filter(|d| d.is_dir()) else {
        return Ok(None);
    };
    let cwd = if record.root.is_dir() {
        record.root.as_path()
    } else {
        git_dir
    };
    // The commit nearest the turn shares the most with it.
    let before = format!("--before={}", record.at.to_rfc3339());
    let found = capture_git(cwd, &["rev-list", "-1", &before, "HEAD"], 1024).await?;
    let Ok(commit) = commit_id(&found.stdout) else {
        return Ok(None);
    };
    let small = saved
        .tree
        .write_pack(
            data,
            chat,
            &record.root,
            cwd,
            record.at,
            record.repository_objects.clone(),
            Some(commit),
        )
        .await?;
    if !small.snapshot.store.dir.join(PIN).exists() {
        return Ok(None);
    }
    // Read the whole tree back without the old pack before trusting it.
    let mut check = git_command();
    check
        .arg("-C")
        .arg(cwd)
        .args(["rev-list", "--objects", small.snapshot.tree()]);
    small.snapshot.apply_to(&mut check);
    let complete = tokio::time::timeout(SNAPSHOT_TIMEOUT, check.status())
        .await
        .map_err(|_| fail("Checking latest-turn objects timed out."))??;
    if !complete.success() {
        return Err(fail("The smaller latest-turn pack is incomplete."));
    }
    // That finds every object but does not read file contents.
    let mut packs = Vec::new();
    for entry in std::fs::read_dir(small.snapshot.store.objects_dir().join("pack"))? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "idx") {
            packs.push(path);
        }
    }
    if !packs.is_empty() {
        let mut check = git_command();
        check.arg("-C").arg(cwd).arg("verify-pack").args(&packs);
        let intact = tokio::time::timeout(SNAPSHOT_TIMEOUT, check.status())
            .await
            .map_err(|_| fail("Checking latest-turn objects timed out."))??;
        if !intact.success() {
            return Err(fail("The smaller latest-turn pack is damaged."));
        }
    }
    Ok(Some(small))
}
impl Unpublished {
    /// Whether the chat's record still names the base this was made from.
    pub(super) fn replaces_current(&self, data: &Path) -> bool {
        read_record(data, &self.record.chat_id)
            .ok()
            .flatten()
            .is_some_and(|now| now.at == self.record.at && now.tree == self.record.tree)
    }
}
/// Runs before turn admission is wired. Unknown/corrupt records inhibit collection.
pub(in crate::diff_sync) fn sweep_saved(data: &Path) {
    let parent = saved_root(data);
    let Ok(entries) = std::fs::read_dir(&parent) else {
        return;
    };
    let mut keep = std::collections::HashSet::new();
    for entry in entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|e| e == "json"))
    {
        let Ok(metadata) = entry.metadata() else {
            return;
        };
        if metadata.len() > MAX_RECORD {
            return;
        }
        let Ok(bytes) = std::fs::read(entry.path()) else {
            return;
        };
        let Ok(r) = serde_json::from_slice::<Record>(&bytes) else {
            return;
        };
        if r.version != 1 || uuid::Uuid::parse_str(&r.store_id).is_err() {
            return;
        }
        keep.insert(r.store_id);
    }
    let Ok(objects) = std::fs::read_dir(parent.join("objects")) else {
        return;
    };
    for entry in objects.flatten() {
        if !keep.contains(&entry.file_name().to_string_lossy().to_string()) {
            remove_store(&entry.path());
        }
    }
}
