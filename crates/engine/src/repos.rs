//! Repos — this device's git repositories, branches, worktrees, and the folder
//! browser (feature-inventory §3.5; port of zuse's `repos.ts` + `folder-lister.ts`).
//!
//! Repos are device-local (paths differ per machine), so the known set is a plain
//! JSON list (`{data_dir}/repos.json`) — no sync. Existing repos can live anywhere
//! the user points us; cloned/created ones land in `{data_dir}/repos`. Worktrees are
//! created under `~/.zuse/worktrees/<repoName>/<worktreeName>` (NOT the data
//! dir — worktrees are user-facing working checkouts), with an auto-generated name +
//! matching `zuse/<name>` branch. Device preferences can choose another root;
//! `ZUSE_WORKTREES_DIR` takes precedence over those preferences.
//!
//! All git access is via subprocess (`tokio::process`) — never libgit2.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::{StreamExt, stream};
use sha2::{Digest, Sha256};

use zuse_protocol::presentation::git_history::{compact_commits_to_visible, git_history_matches};
use zuse_protocol::pull_request_settings::prefixed_branch;
use zuse_protocol::{
    DriveEntry, FileSearchMatch, FolderEntry, FolderInspection, FolderListing, GitHistoryCommit,
    GitHistoryComparison, GitHistoryPage, GitHistoryRef, GitHistoryRefKind, HomeFolderMatch,
    HomeFolderSearchResult, Repo, RepoRef, Worktree,
};

use crate::EngineError;
use crate::WorkspaceSearch;
use crate::workspace_search::{NameKinds, normalize_name_query};

#[path = "repos_creation.rs"]
mod creation;

/// Existence probe timeout for user-chosen / remembered paths, which can point at
/// dead network mounts where a bare `stat` hangs for minutes.
const PATH_EXISTS_TIMEOUT: Duration = Duration::from_secs(2);
/// Hard wall-clock ceiling for a folder listing (the walk runs in a disposable
/// blocking task; on expiry the caller unblocks and the task is abandoned).
const FOLDER_LIST_TIMEOUT: Duration = Duration::from_secs(6);
/// Cap on returned folder entries (bounds response size).
const FOLDER_LIST_MAX_ENTRIES: usize = 500;
/// Cap on returned drives (a machine with more mounts than this is a server
/// farm, not a laptop picking a project folder).
const DRIVE_LIST_MAX_ENTRIES: usize = 50;
/// File mentions should remain responsive even in very large checkouts.
const FILE_SEARCH_MAX_RESULTS: usize = 8;
/// A dead network mount must not leave the composer search spinning forever.
const FILE_SEARCH_TIMEOUT: Duration = Duration::from_secs(6);
/// Folders `SearchHomeFolders` returns by default, and at most.
pub const HOME_FOLDER_RESULTS: usize = 20;
pub const HOME_FOLDER_MAX_RESULTS: usize = 50;
/// Candidates taken from the index before re-ranking by name; more for a
/// `/` query, which searches only its last segment.
const HOME_FOLDER_CANDIDATES: usize = 300;
const HOME_FOLDER_PATH_CANDIDATES: usize = 2_000;
const GITHUB_AVATAR_TIMEOUT: Duration = Duration::from_secs(6);
pub const GIT_HISTORY_DEFAULT_LIMIT: usize = 100;
pub const GIT_HISTORY_MAX_LIMIT: usize = 200;
/// Bounds the pre-worktree fetch; a slow remote must not hold up the run.
const WORKTREE_FETCH_TIMEOUT: Duration = Duration::from_secs(15);

/// A resolved worktree start point: `start` is handed to `worktree add`,
/// `label` is the branch name shown to the user.
struct WorktreeBase {
    label: String,
    start: String,
    offline: bool,
}

/// Fetch to a request-owned ref so neither narrow fetch configuration nor a
/// concurrent fetch changing FETCH_HEAD can select an unrelated/stale commit.
async fn fetch_branch(
    repo_path: &Path,
    remote: &str,
    branch: &str,
    destination: &str,
) -> Result<(), EngineError> {
    let mut cmd = tokio::process::Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.as_std_mut().creation_flags(0x08000000);
    }
    let refspec = format!("+refs/heads/{branch}:{destination}");
    cmd.args([
        "fetch",
        "--quiet",
        "--no-tags",
        "--no-write-fetch-head",
        "--",
        remote,
        &refspec,
    ])
    .current_dir(repo_path)
    .env("GIT_TERMINAL_PROMPT", "0")
    .env("GCM_INTERACTIVE", "never")
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::piped())
    .kill_on_drop(true);
    let reason = match tokio::time::timeout(WORKTREE_FETCH_TIMEOUT, cmd.output()).await {
        Ok(Ok(output)) if output.status.success() => return Ok(()),
        Ok(Ok(output)) => String::from_utf8_lossy(&output.stderr).trim().to_string(),
        Ok(Err(error)) => error.to_string(),
        Err(_) => "fetch timed out after 15 seconds".to_string(),
    };
    Err(EngineError::Other(format!(
        "Could not refresh {remote}/{branch}: {reason}. Check remote access and that the branch still exists, or explicitly select a local-only branch or commit. No worktree was created."
    )))
}

struct RemoteWorktreeBranch {
    remote: String,
    branch: String,
    local: Option<String>,
}

const ADJECTIVES: &[&str] = &[
    "swift", "calm", "bright", "bold", "keen", "brave", "clever", "lucky", "quiet", "warm", "cool",
    "sharp", "gentle", "vivid", "amber", "cobalt",
];
const NOUNS: &[&str] = &[
    "otter", "harbor", "falcon", "cedar", "meadow", "zuse", "delta", "ember", "lynx", "maple",
    "onyx", "quartz", "raven", "summit", "willow", "aspen",
];

/// Every name a worktree can get before numbers are added.
#[cfg(test)]
pub(crate) fn generated_worktree_names() -> impl Iterator<Item = String> {
    ADJECTIVES
        .iter()
        .flat_map(|adjective| NOUNS.iter().map(move |noun| format!("{adjective}-{noun}")))
}

/// Canonical identity shared by every chat operating in this exact worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckoutIdentity {
    /// `sha256(deviceId ‖ NUL ‖ canonical git dir)` — device-scoped, path-stable.
    pub id: String,
    /// Canonical worktree root (`rev-parse --show-toplevel`, symlinks resolved).
    pub root: PathBuf,
    /// Canonical git dir (worktree-specific for linked worktrees).
    pub git_dir: PathBuf,
}

/// Best-effort home directory (the `ListFolders` default and worktree root base).
pub(crate) fn home_dir() -> PathBuf {
    let variables = if cfg!(windows) {
        ["USERPROFILE", "HOME"]
    } else {
        ["HOME", "USERPROFILE"]
    };
    variables
        .into_iter()
        .find_map(|name| {
            std::env::var_os(name)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        })
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// `~` / `~/…` → this host's home directory. Anything else passes through.
/// An unavailable home is an error so `~` never silently becomes `/`.
pub(crate) fn expand_home(cwd: &str) -> Result<String, &'static str> {
    match cwd.strip_prefix('~') {
        Some("") => Ok(session_home_dir()?.to_string_lossy().into_owned()),
        Some(rest) if rest.starts_with('/') => Ok(session_home_dir()?
            .join(&rest[1..])
            .to_string_lossy()
            .into_owned()),
        _ => Ok(cwd.to_string()),
    }
}

/// A chat cwd on this host: [`expand_home`], or a projectless chat's scratch
/// folder under `scratch_root`, created on first use — createChat only names
/// it, possibly on another device.
pub(crate) fn resolve_chat_cwd(cwd: &str, scratch_root: &Path) -> Result<String, String> {
    let resolved = map_chat_cwd(cwd, scratch_root)?;
    if zuse_protocol::projectless::is_scratch_cwd(cwd) {
        std::fs::create_dir_all(&resolved)
            .map_err(|error| format!("could not create the chat's folder {resolved}: {error}"))?;
    }
    Ok(resolved)
}

/// Map a stored chat cwd to its host path without creating a scratch folder.
pub(crate) fn map_chat_cwd(cwd: &str, scratch_root: &Path) -> Result<String, String> {
    if !zuse_protocol::projectless::is_scratch_cwd(cwd) {
        return expand_home(cwd).map_err(str::to_string);
    }
    let name = cwd.trim().rsplit('/').next().unwrap_or_default();
    Ok(scratch_root.join(name).to_string_lossy().into_owned())
}

/// Resolve the host user's home for a session that explicitly uses `~`.
/// An absent home must not silently turn a projectless session into `/`.
pub(crate) fn session_home_dir() -> Result<PathBuf, &'static str> {
    session_home_dir_with(|name| std::env::var_os(name))
}

fn session_home_dir_with(
    mut env: impl FnMut(&str) -> Option<std::ffi::OsString>,
) -> Result<PathBuf, &'static str> {
    #[cfg(windows)]
    let names = ["USERPROFILE", "HOME"];
    #[cfg(not(windows))]
    let names = ["HOME", "USERPROFILE"];
    for name in names {
        let Some(value) = env(name).filter(|value| !value.is_empty()) else {
            continue;
        };
        let path = PathBuf::from(value);
        if path.is_absolute() && path.is_dir() && path.to_str().is_some() {
            return Ok(path);
        }
    }
    Err("User home directory unavailable on this device")
}

struct ReposInner {
    fetches: crate::git_fetch::Fetches,
    git_workspace_gates:
        tokio::sync::Mutex<HashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>>,
    data_dir: PathBuf,
    device_id: String,
    worktrees: crate::worktree_settings::WorktreePreferences,
    git_defaults: crate::git_defaults::GitDefaultsStore,
    http: reqwest::Client,
    github_avatars: std::sync::Mutex<HashMap<String, String>>,
    github_avatar_pages: std::sync::Mutex<HashSet<String>>,
    /// Lowercase login → the image URL GitHub's API gave for it.
    github_avatar_urls: std::sync::Mutex<HashMap<String, String>>,
    /// The engine's one workspace search index set (`@`, file tree, cmd+K).
    workspace_search: WorkspaceSearch,
    /// HEAD commit → its trunk's root commit. History behind a commit never
    /// changes, so the full first-parent walk runs once per HEAD, not on
    /// every spaces repair pass.
    trunk_roots: std::sync::Mutex<HashMap<String, String>>,
}

#[derive(Clone)]
pub struct Repos {
    inner: std::sync::Arc<ReposInner>,
}

/// `branch.<name>.zuseworktree` holds the worktree Zuse made the branch for.
const CREATED_BRANCH_KEY: &str = "zuseworktree";

impl Repos {
    pub(crate) async fn git_workspace_gate(
        &self,
        id: &str,
    ) -> std::sync::Arc<tokio::sync::Mutex<()>> {
        self.inner
            .git_workspace_gates
            .lock()
            .await
            .entry(id.into())
            .or_default()
            .clone()
    }
    pub(crate) fn data_dir(&self) -> &Path {
        &self.inner.data_dir
    }

    /// Where projectless chats' folders live on this host: the engine data
    /// dir's `scratch` (`~/.zuse/scratch` for the default data dir).
    pub(crate) fn scratch_root(&self) -> PathBuf {
        self.inner.data_dir.join("scratch")
    }

    pub fn workspace_search(&self) -> &WorkspaceSearch {
        &self.inner.workspace_search
    }

    /// Device preferences live in `data_dir`. New worktrees use the custom
    /// location or `~/.zuse/worktrees`; a nonempty `$ZUSE_WORKTREES_DIR`
    /// overrides both (including test isolation).
    pub fn new(data_dir: &Path, device_id: &str) -> Self {
        Self::with_worktree_preferences(
            data_dir,
            device_id,
            home_dir().join(".zuse").join("worktrees"),
            std::env::var_os("ZUSE_WORKTREES_DIR")
                .filter(|s| !s.is_empty())
                .map(PathBuf::from),
        )
    }

    /// Explicit default worktree root, without the environment override (tests).
    pub fn with_worktrees_root(data_dir: &Path, device_id: &str, worktrees_root: PathBuf) -> Self {
        Self::with_worktree_preferences(data_dir, device_id, worktrees_root, None)
    }

    fn with_worktree_preferences(
        data_dir: &Path,
        device_id: &str,
        worktrees_root: PathBuf,
        environment_override: Option<PathBuf>,
    ) -> Self {
        Self {
            inner: std::sync::Arc::new(ReposInner {
                git_workspace_gates: Default::default(),
                fetches: Default::default(),
                data_dir: data_dir.to_path_buf(),
                device_id: device_id.to_string(),
                worktrees: crate::worktree_settings::WorktreePreferences::open(
                    data_dir,
                    worktrees_root,
                    environment_override,
                ),
                git_defaults: crate::git_defaults::GitDefaultsStore::open(data_dir),
                http: reqwest::Client::builder()
                    .timeout(GITHUB_AVATAR_TIMEOUT)
                    .user_agent("Zuse-Git-History")
                    .build()
                    .unwrap_or_else(|_| reqwest::Client::new()),
                github_avatars: std::sync::Mutex::new(HashMap::new()),
                trunk_roots: std::sync::Mutex::new(HashMap::new()),
                github_avatar_pages: std::sync::Mutex::new(HashSet::new()),
                github_avatar_urls: std::sync::Mutex::new(HashMap::new()),
                workspace_search: WorkspaceSearch::new(),
            }),
        }
    }

    pub fn worktree_settings(&self) -> zuse_protocol::WorktreeSettingsStatus {
        self.inner.worktrees.status()
    }

    pub async fn set_worktree_settings(
        &self,
        settings: zuse_protocol::WorktreeSettings,
    ) -> Result<zuse_protocol::WorktreeSettingsStatus, EngineError> {
        self.inner.worktrees.set(settings).await
    }

    /// The user's branch and pull request settings on this device.
    pub fn git_defaults(&self) -> zuse_protocol::pull_request_settings::GitDefaults {
        self.inner.git_defaults.get()
    }

    pub fn set_git_defaults(
        &self,
        defaults: zuse_protocol::pull_request_settings::GitDefaults,
    ) -> Result<zuse_protocol::pull_request_settings::GitDefaults, EngineError> {
        self.inner.git_defaults.set(defaults)
    }

    /// Link pull requests opened from this computer to its chat's web page.
    pub fn set_chat_url(&self, url: Option<String>) {
        self.inner.git_defaults.set_chat_url(url);
    }

    pub(crate) fn pull_request_body(&self, body: &str) -> String {
        self.inner.git_defaults.pull_request_body(body)
    }

    // ── registry (repos.json) ───────────────────────────────────────────────

    fn registry_path(&self) -> PathBuf {
        self.inner.data_dir.join("repos.json")
    }

    fn load_paths(&self) -> Vec<String> {
        std::fs::read_to_string(self.registry_path())
            .ok()
            .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
            .unwrap_or_default()
    }

    fn save_paths(&self, paths: &[String]) -> Result<(), EngineError> {
        let mut seen = HashSet::new();
        let deduped: Vec<&String> = paths.iter().filter(|p| seen.insert(p.as_str())).collect();
        let json = serde_json::to_string_pretty(&deduped)
            .map_err(|e| EngineError::Other(format!("repos registry serialize: {e}")))?;
        std::fs::create_dir_all(&self.inner.data_dir)?;
        std::fs::write(self.registry_path(), json)?;
        Ok(())
    }

    fn register(&self, path: &str) -> Result<(), EngineError> {
        let mut paths = self.load_paths();
        paths.push(path.to_string());
        self.save_paths(&paths)
    }

    // ── git plumbing ────────────────────────────────────────────────────────

    /// Run `git <args>` (optionally under `cwd`), returning trimmed stdout.
    async fn git(&self, args: &[&str], cwd: Option<&Path>) -> Result<String, EngineError> {
        let mut cmd = tokio::process::Command::new("git");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.as_std_mut().creation_flags(0x08000000);
            // Let Git handle long native paths without persisting user config.
            cmd.args(["-c", "core.longpaths=true"]);
        }
        if let Some(cwd) = cwd {
            cmd.current_dir(cwd);
        }
        cmd.args(args);
        cmd.stdin(std::process::Stdio::null());
        let output = cmd.output().await.map_err(|e| {
            EngineError::Other(format!("git {args:?} in {cwd:?} failed to start: {e}"))
        })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let message = stderr.trim();
            return Err(EngineError::Other(if message.is_empty() {
                format!(
                    "git {} failed ({})",
                    args.first().unwrap_or(&"?"),
                    output.status
                )
            } else {
                format!("git: {message}")
            }));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    /// Like [`Self::git`], for commands that answer "no" with a silent exit
    /// status 1 (`rev-parse --verify --quiet`): `Ok(None)` then, `Err` for
    /// any other failure.
    async fn git_probe(
        &self,
        args: &[&str],
        cwd: Option<&Path>,
    ) -> Result<Option<String>, EngineError> {
        let mut cmd = tokio::process::Command::new("git");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.as_std_mut().creation_flags(0x08000000);
        }
        cmd.args(args);
        if let Some(cwd) = cwd {
            cmd.current_dir(cwd);
        }
        cmd.stdin(std::process::Stdio::null());
        let output = cmd
            .output()
            .await
            .map_err(|e| EngineError::Other(format!("git spawn failed: {e}")))?;
        if output.status.success() {
            return Ok(Some(
                String::from_utf8_lossy(&output.stdout).trim().to_string(),
            ));
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        if output.status.code() == Some(1) && stderr.trim().is_empty() {
            return Ok(None);
        }
        Err(EngineError::Other(format!(
            "git {} failed ({}): {}",
            args.first().unwrap_or(&"?"),
            output.status,
            stderr.trim()
        )))
    }

    /// Async existence probe with a timeout: a wedged network mount just reads
    /// as "gone" instead of hanging every caller.
    async fn path_exists(path: &Path) -> bool {
        let path = path.to_path_buf();
        matches!(
            tokio::time::timeout(PATH_EXISTS_TIMEOUT, tokio::fs::metadata(path)).await,
            Ok(Ok(_))
        )
    }

    /// Is `path` inside a git work tree? (Also the SpacesSync git-presence probe.)
    pub async fn is_repo(&self, path: &Path) -> bool {
        matches!(
            self.git(&["rev-parse", "--is-inside-work-tree"], Some(path)).await,
            Ok(out) if out == "true"
        )
    }

    /// The branch currently checked out at a repo/worktree path (`"HEAD"` when detached).
    pub async fn current_branch(&self, path: &Path) -> Result<String, EngineError> {
        let branch = self.git(&["branch", "--show-current"], Some(path)).await?;
        Ok(if branch.is_empty() {
            "HEAD".to_string()
        } else {
            branch
        })
    }

    /// Commit checked out at `path`, or `None` for a repository without an
    /// initial commit.
    pub async fn head_sha(&self, path: &Path) -> Result<Option<String>, EngineError> {
        match self
            .git(&["rev-parse", "--verify", "HEAD^{commit}"], Some(path))
            .await
        {
            Ok(sha) if !sha.is_empty() => Ok(Some(sha)),
            Ok(_) => Ok(None),
            Err(_) if self.is_repo(path).await => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// Fetch every configured remote without pruning or integrating anything
    /// into the active branch. This intentionally updates refs only.
    pub async fn fetch_all(&self, repo_path: &Path) -> Result<(), EngineError> {
        let remotes = crate::git_workspace::text(repo_path, &["remote"]).await?;
        for remote in remotes.lines() {
            self.fetch_remote(repo_path, remote, true).await?;
        }
        Ok(())
    }

    pub(crate) async fn fetch_remote(
        &self,
        root: &Path,
        remote: &str,
        explicit: bool,
    ) -> Result<(), EngineError> {
        self.inner
            .fetches
            .fetch(root, remote, explicit)
            .await
            .map_err(EngineError::Other)
    }

    /// The absolute Git `HEAD` file for event-driven external branch reconciliation.
    pub async fn git_head_path(&self, path: &Path) -> Result<PathBuf, EngineError> {
        let git_dir = self
            .git(&["rev-parse", "--absolute-git-dir"], Some(path))
            .await?;
        Ok(PathBuf::from(git_dir).join("HEAD"))
    }

    /// Canonical identity shared by every chat operating in this exact worktree:
    /// `sha256(deviceId ‖ NUL ‖ canonical git dir)`.
    pub async fn checkout_identity(&self, path: &Path) -> Result<CheckoutIdentity, EngineError> {
        let out = self
            .git(
                &[
                    "rev-parse",
                    "--show-toplevel",
                    "--path-format=absolute",
                    "--git-dir",
                ],
                Some(path),
            )
            .await?;
        let mut lines = out.lines();
        let (root, git_dir) = match (lines.next(), lines.next(), lines.next()) {
            (Some(root), Some(git_dir), None) => (root.to_owned(), git_dir.to_owned()),
            // Fallback for a path with a `\n` in its name.
            _ => (
                self.git(&["rev-parse", "--show-toplevel"], Some(path))
                    .await?,
                self.git(
                    &["rev-parse", "--path-format=absolute", "--git-dir"],
                    Some(path),
                )
                .await?,
            ),
        };
        let canonical_root = std::fs::canonicalize(&root).unwrap_or_else(|_| PathBuf::from(&root));
        let canonical_git_dir =
            std::fs::canonicalize(&git_dir).unwrap_or_else(|_| PathBuf::from(&git_dir));
        let mut hasher = Sha256::new();
        hasher.update(self.inner.device_id.as_bytes());
        hasher.update([0u8]);
        hasher.update(canonical_git_dir.to_string_lossy().as_bytes());
        let id = hex(&hasher.finalize());
        Ok(CheckoutIdentity {
            id,
            root: canonical_root,
            git_dir: canonical_git_dir,
        })
    }

    /// Identity shared by every clone and worktree of one repository: the
    /// root commit its trunk grew from, `commit:<sha>`. Unlike a remote URL it
    /// survives repository renames and transfers, SSH host aliases and
    /// transport spellings, and it needs no network. Forks share it with
    /// their upstream (the same codebase).
    ///
    /// A history that cannot vouch for its root — a shallow clone, or no
    /// commits yet — falls back to the normalized `origin` remote (else the
    /// first remote) as `host/owner/repo`, then to
    /// `local:sha256(deviceId ‖ NUL ‖ canonical common git dir)`, so the
    /// repository's worktrees on this device still match each other.
    ///
    /// A folder below the repository's top level carries its in-repository
    /// path (`<identity>:apps/web`): sibling folders of one monorepo, or
    /// plain folders inside an enclosing repository, stay separate projects,
    /// while the same subfolder in another clone or worktree still matches.
    ///
    /// Errors are real failures (git missing, a lock, I/O) — never a silent
    /// fallback to a different identity form, which would regroup the
    /// sidebar on a transient hiccup. Callers keep their last value.
    pub async fn repository_identity(&self, path: &Path) -> Result<String, EngineError> {
        let base = match self.trunk_root_commit(path).await? {
            Some(root) => format!("commit:{root}"),
            None => self.remote_or_local_identity(path).await?,
        };
        let prefix = self
            .git(&["rev-parse", "--show-prefix"], Some(path))
            .await?;
        let prefix = prefix.trim_end_matches('/');
        Ok(if prefix.is_empty() {
            base
        } else {
            format!("{base}:{prefix}")
        })
    }

    /// The `origin` remote (else the first remote) as `host/owner/repo`, in
    /// the remote's own spelling. `None` when the checkout has no parseable
    /// remote or git fails.
    pub async fn remote_repository(&self, path: &Path) -> Option<String> {
        let remote = match self.git(&["remote", "get-url", "origin"], Some(path)).await {
            Ok(url) => Some(url),
            Err(_) => match self.git(&["remote"], Some(path)).await {
                Ok(names) => match names.lines().next() {
                    Some(name) => self
                        .git(&["remote", "get-url", name.trim()], Some(path))
                        .await
                        .ok(),
                    None => None,
                },
                Err(_) => None,
            },
        };
        let remote = crate::source_control::parse_git_remote(remote.as_deref()?)?;
        Some(format!(
            "{}/{}/{}",
            remote.host, remote.owner, remote.repository
        ))
    }

    /// The normalized remote, else the device-scoped common-git-dir hash.
    async fn remote_or_local_identity(&self, path: &Path) -> Result<String, EngineError> {
        if let Some(remote) = self.remote_repository(path).await {
            return Ok(remote.to_ascii_lowercase());
        }
        let common_dir = self
            .git(
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
                Some(path),
            )
            .await?;
        let canonical =
            std::fs::canonicalize(&common_dir).unwrap_or_else(|_| PathBuf::from(&common_dir));
        let mut hasher = Sha256::new();
        hasher.update(self.inner.device_id.as_bytes());
        hasher.update([0u8]);
        hasher.update(canonical.to_string_lossy().as_bytes());
        Ok(format!("local:{}", hex(&hasher.finalize())))
    }

    /// The root of HEAD's first-parent chain — the trunk's first commit. A
    /// merged-in unrelated history arrives as a second parent, so its roots
    /// never displace this one. `Ok(None)` when the history can't vouch for
    /// a root: a shallow clone (its boundary commits only look parentless,
    /// and differ with the fetch depth) or an unborn HEAD.
    async fn trunk_root_commit(&self, path: &Path) -> Result<Option<String>, EngineError> {
        let shallow = self
            .git(&["rev-parse", "--is-shallow-repository"], Some(path))
            .await?;
        if shallow == "true" {
            return Ok(None);
        }
        let Some(head) = self
            .git_probe(
                &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
                Some(path),
            )
            .await?
        else {
            return Ok(None); // unborn HEAD: no commits yet
        };
        if let Some(root) = self
            .inner
            .trunk_roots
            .lock()
            .ok()
            .and_then(|cache| cache.get(&head).cloned())
        {
            return Ok(Some(root));
        }
        let roots = self
            .git(
                &["rev-list", "--first-parent", "--max-parents=0", &head],
                Some(path),
            )
            .await?;
        let Some(root) = roots
            .lines()
            .map(str::trim)
            .find(|sha| !sha.is_empty())
            .map(str::to_owned)
        else {
            return Ok(None);
        };
        if let Ok(mut cache) = self.inner.trunk_roots.lock() {
            if cache.len() >= 4096 {
                cache.clear();
            }
            cache.insert(head, root.clone());
        }
        Ok(Some(root))
    }

    async fn to_repo(&self, path: &Path) -> Result<Repo, EngineError> {
        let branch = self.current_branch(path).await.ok();
        Ok(Repo {
            path: path.to_string_lossy().to_string(),
            name: path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| path.to_string_lossy().to_string()),
            default_branch: branch,
        })
    }

    // ── ListRepos / AddRepo / CloneRepo / CreateRepo ────────────────────────

    /// Known repos that still exist, each with its current branch. Never fails:
    /// vanished paths and non-repos are silently dropped.
    pub async fn list(&self) -> Vec<Repo> {
        let mut repos = Vec::new();
        for path in self.load_paths() {
            let path = PathBuf::from(path);
            if !Self::path_exists(&path).await || !self.is_repo(&path).await {
                continue;
            }
            match self.to_repo(&path).await {
                Ok(repo) => repos.push(repo),
                Err(err) => {
                    tracing::debug!(path = %path.display(), error = %err, "repo listing skip")
                }
            }
        }
        repos
    }

    /// Remember an existing repository the user pointed us at.
    pub async fn add(&self, path: &str) -> Result<Repo, EngineError> {
        let expanded = expand_home(path).map_err(|error| EngineError::Other(error.into()))?;
        let abs = absolutize(Path::new(&expanded));
        if !Self::path_exists(&abs).await {
            return Err(EngineError::Other(format!(
                "No such folder: {}",
                abs.display()
            )));
        }
        if !self.is_repo(&abs).await {
            return Err(EngineError::Other(format!(
                "Not a git repository: {}",
                abs.display()
            )));
        }
        self.register(&abs.to_string_lossy())?;
        self.to_repo(&abs).await
    }

    /// `git clone <url>` under `{data_dir}/repos`. (Named `clone_repo` to keep
    /// `Clone::clone` unambiguous on the service handle.)
    pub async fn clone_repo(&self, url: &str) -> Result<Repo, EngineError> {
        let trimmed = url.trim().trim_end_matches('/');
        let name = trimmed
            .trim_end_matches(".git")
            .rsplit(['/', ':'])
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("repo")
            .to_string();
        let repos_dir = self.inner.data_dir.join("repos");
        let target = repos_dir.join(&name);
        if target.exists() {
            return Err(EngineError::Other(format!(
                "Already exists: {}",
                target.display()
            )));
        }
        std::fs::create_dir_all(&repos_dir)?;
        self.git(&["clone", trimmed, &target.to_string_lossy()], None)
            .await?;
        self.register(&target.to_string_lossy())?;
        self.to_repo(&target).await
    }

    /// `git init -b main` a fresh repository under `{data_dir}/repos`.
    pub async fn create(&self, name: &str) -> Result<Repo, EngineError> {
        let clean: String = name
            .trim()
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        if clean.is_empty() || clean.chars().all(|c| c == '-' || c == '.') {
            return Err(EngineError::Other("Invalid repository name".into()));
        }
        let target = self.inner.data_dir.join("repos").join(&clean);
        if target.exists() {
            return Err(EngineError::Other(format!(
                "Already exists: {}",
                target.display()
            )));
        }
        std::fs::create_dir_all(&target)?;
        self.git(&["init", "-b", "main"], Some(&target)).await?;
        self.register(&target.to_string_lossy())?;
        self.to_repo(&target).await
    }

    // ── branches ────────────────────────────────────────────────────────────

    /// Local and remote branch names, without network discovery or ordering.
    async fn branch_names(&self, repo_path: &Path) -> Result<Vec<String>, EngineError> {
        let out = self
            .git(&["branch", "-a", "--format=%(refname)"], Some(repo_path))
            .await?;
        let mut names: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut push = |name: &str| {
            if !name.is_empty() && name != "HEAD" && seen.insert(name.to_string()) {
                names.push(name.to_string());
            }
        };
        // Locals first, then remote-only branches (stripped of their remote prefix).
        for line in out.lines().map(str::trim) {
            if let Some(local) = line.strip_prefix("refs/heads/") {
                push(local);
            }
        }
        for line in out.lines().map(str::trim) {
            if let Some(remote) = line.strip_prefix("refs/remotes/")
                && let Some((_, name)) = remote.split_once('/')
            {
                push(name);
            }
        }
        Ok(names)
    }

    /// All branches, deduped against remote counterparts, default branch first.
    pub async fn branches(&self, repo_path: &Path) -> Result<Vec<String>, EngineError> {
        let mut names = self.branch_names(repo_path).await?;
        // Listing refs stays local. Creation refreshes the cached default.
        let remotes = self.git(&["remote"], Some(repo_path)).await?;
        let mut remotes: Vec<_> = remotes.lines().collect();
        remotes.sort_by_key(|remote| *remote != "origin");
        let mut default = None;
        for remote in remotes {
            if let Some(branch) = self.remote_default_branch(repo_path, remote).await {
                default = Some(branch);
                break;
            }
        }
        let default = if default.is_some() {
            default
        } else {
            self.current_branch(repo_path)
                .await
                .ok()
                .filter(|b| b != "HEAD")
        };
        // A newly discovered default may not have a local tracking ref yet.
        if let Some(branch) = default.as_ref()
            && !names.contains(branch)
        {
            names.push(branch.clone());
        }
        if let Some(default) = default
            && let Some(pos) = names.iter().position(|n| *n == default)
        {
            let head = names.remove(pos);
            names.insert(0, head);
        }
        Ok(names)
    }

    /// Where the checked-out branch left `base`; see [`crate::branch_base`].
    pub(crate) async fn fork_point(&self, root: &Path, base: &str) -> Result<String, EngineError> {
        let branch = self.current_branch(root).await.ok();
        crate::branch_base::fork_point(root, base, "HEAD", branch.as_deref()).await
    }

    /// [`Self::branches`] enriched with checkout state: which branch the MAIN
    /// folder has checked out (`current`) and which branches are materialized
    /// as linked worktrees (`worktree_path`). Feeds the composer's ref picker
    /// and its checkout-kind selector.
    pub async fn refs(&self, repo_path: &Path) -> Result<Vec<RepoRef>, EngineError> {
        let names = self.branches(repo_path).await?;
        let current = self.current_branch(repo_path).await.ok();
        // `git worktree list --porcelain`: stanzas of `worktree <path>` /
        // `HEAD <sha>` / `branch refs/heads/<name>`. The first stanza is the
        // main checkout — excluded (it's `current`, not a linked worktree).
        let mut worktrees: std::collections::HashMap<String, String> =
            std::collections::HashMap::new();
        if let Ok(out) = self
            .git(&["worktree", "list", "--porcelain"], Some(repo_path))
            .await
        {
            let mut stanza = 0usize;
            let mut path: Option<String> = None;
            for line in out.lines().map(str::trim) {
                if let Some(p) = line.strip_prefix("worktree ") {
                    stanza += 1;
                    // The first stanza is the main checkout, not a linked tree.
                    path = (stanza > 1).then(|| p.to_string());
                } else if let Some(branch) = line.strip_prefix("branch refs/heads/")
                    && let Some(path) = path.take()
                {
                    worktrees.insert(branch.to_string(), path);
                }
            }
        }
        Ok(names
            .into_iter()
            .map(|name| RepoRef {
                current: current.as_deref() == Some(name.as_str()),
                worktree_path: worktrees.get(&name).cloned(),
                name,
            })
            .collect())
    }

    /// Public commit history in topological order. Only user-facing branches,
    /// remotes, and tags seed the walk, so Zuse's internal refs never leak
    /// into the graph or keep otherwise-unreachable checkpoints visible.
    pub async fn history(
        &self,
        repo_path: &Path,
        cursor: usize,
        limit: usize,
    ) -> Result<GitHistoryPage, EngineError> {
        self.history_at(repo_path, cursor, limit, None).await
    }

    pub(crate) async fn history_at(
        &self,
        repo_path: &Path,
        cursor: usize,
        limit: usize,
        pinned_head: Option<&str>,
    ) -> Result<GitHistoryPage, EngineError> {
        let limit = limit.clamp(1, GIT_HISTORY_MAX_LIMIT);
        let head = pinned_head.unwrap_or("HEAD");
        let head_spec = format!("{head}^{{commit}}");
        let head_sha = self
            .git(
                &["rev-parse", "--verify", "--end-of-options", &head_spec],
                Some(repo_path),
            )
            .await
            .ok()
            .filter(|sha| !sha.is_empty());
        if pinned_head.is_some() && head_sha.is_none() {
            return Err(EngineError::Other(
                "Saved history commit is unavailable.".into(),
            ));
        }

        let refs_out = self
            .git(
                &[
                    "for-each-ref",
                    "--format=%(refname)%00%(objectname)%00%(objecttype)%00%(*objectname)%00%(*objecttype)%00%(symref)%00",
                    "refs/heads",
                    "refs/remotes",
                    "refs/tags",
                ],
                Some(repo_path),
            )
            .await?;
        let refs_by_sha = parse_history_refs(&refs_out);

        if head_sha.is_none() && refs_by_sha.is_empty() {
            return Ok(GitHistoryPage {
                commits: Vec::new(),
                branch_tips: Vec::new(),
                head_sha: None,
                next_cursor: None,
                total_count: Some(0),
                head_commit_count: Some(0),
                comparison: None,
            });
        }

        let skip = format!("--skip={cursor}");
        let max_count = format!("--max-count={}", limit + 1);
        let mut log_args = vec![
            "log",
            "--topo-order",
            "--no-color",
            "--no-decorate",
            "--no-show-signature",
            "--no-patch",
            skip.as_str(),
            max_count.as_str(),
            "--format=%H%x00%P%x00%s%x00%an%x00%ae%x00%aI%x00",
        ];
        if head_sha.is_some() {
            log_args.push(head);
        }
        if pinned_head.is_none() {
            log_args.extend(["--branches", "--remotes", "--tags"]);
        }
        let log = self.git(&log_args, Some(repo_path)).await?;
        let mut commits = parse_history_log(&log, &refs_by_sha);
        let has_next = commits.len() > limit;
        commits.truncate(limit);

        // Branch tips are deliberately independent from history pagination.
        // `--no-walk` resolves every local/remote tip while deduplicating refs
        // that point at the same commit. Include HEAD as a useful anchor for a
        // detached checkout, but do not let tags seed extra overview rows.
        let branch_tips = if cursor == 0 {
            let mut tip_args = vec![
                "log",
                "--no-walk=sorted",
                "--no-color",
                "--no-decorate",
                "--no-show-signature",
                "--no-patch",
                "--format=%H%x00%P%x00%s%x00%an%x00%ae%x00%aI%x00",
            ];
            if head_sha.is_some() {
                tip_args.push(head);
            }
            if pinned_head.is_none() {
                tip_args.extend(["--branches", "--remotes"]);
            }
            let tips = self.git(&tip_args, Some(repo_path)).await?;
            parse_history_log(&tips, &refs_by_sha)
        } else {
            Vec::new()
        };

        let total_count = if cursor == 0 {
            let mut count_args = vec!["rev-list", "--count"];
            if head_sha.is_some() {
                count_args.push(head);
            }
            if pinned_head.is_none() {
                count_args.extend(["--branches", "--remotes", "--tags"]);
            }
            self.git(&count_args, Some(repo_path))
                .await
                .ok()
                .and_then(|count| count.parse().ok())
        } else {
            None
        };
        let head_commit_count = if cursor == 0 && head_sha.is_some() {
            self.git(&["rev-list", "--count", head], Some(repo_path))
                .await
                .ok()
                .and_then(|count| count.parse().ok())
        } else {
            None
        };
        let comparison = if cursor == 0 && head_sha.is_some() && pinned_head.is_none() {
            self.history_comparison(repo_path).await
        } else {
            None
        };

        Ok(GitHistoryPage {
            next_cursor: has_next.then_some(cursor + commits.len()),
            commits,
            branch_tips,
            head_sha,
            total_count,
            head_commit_count,
            comparison,
        })
    }

    /// Compare the checked-out branch with the best locally available
    /// integration ref. This deliberately never talks to the network: `Fetch
    /// all` refreshes remote-tracking refs, then the next History load sees
    /// those new counts.
    async fn history_comparison(&self, repo_path: &Path) -> Option<GitHistoryComparison> {
        // Detached checkouts do not have a branch relationship to present.
        self.git(
            &["symbolic-ref", "--quiet", "--short", "HEAD"],
            Some(repo_path),
        )
        .await
        .ok()?;

        // An integration remote is more useful than the branch's push/tracking
        // ref: a feature usually tracks origin/feature, whereas the status the
        // user needs in History is its relationship to upstream/main.
        let mut candidates = Vec::new();
        for remote in ["upstream", "origin"] {
            let remote_head = format!("refs/remotes/{remote}/HEAD");
            if let Ok(base) = self
                .git(
                    &["symbolic-ref", "--quiet", "--short", &remote_head],
                    Some(repo_path),
                )
                .await
                && !base.is_empty()
            {
                candidates.push(base);
            }
        }
        // A remote HEAD is not guaranteed to have been configured locally.
        // Conventional default names keep the result useful in that case.
        candidates.extend([
            "upstream/main".to_string(),
            "origin/main".to_string(),
            "upstream/master".to_string(),
            "origin/master".to_string(),
        ]);
        // Fall back to the configured tracking ref only after integration
        // defaults. This still gives sensible data in a single-remote repo.
        if let Ok(base) = self
            .git(
                &[
                    "rev-parse",
                    "--abbrev-ref",
                    "--symbolic-full-name",
                    "@{upstream}",
                ],
                Some(repo_path),
            )
            .await
            && !base.is_empty()
        {
            candidates.push(base);
        }

        let mut seen = HashSet::new();
        for base in candidates
            .into_iter()
            .filter(|base| seen.insert(base.clone()))
        {
            let commit_ref = format!("{base}^{{commit}}");
            if self
                .git(
                    &["rev-parse", "--verify", "--quiet", &commit_ref],
                    Some(repo_path),
                )
                .await
                .is_err()
            {
                continue;
            }
            let range = format!("HEAD...{base}");
            let Ok(counts) = self
                .git(
                    &["rev-list", "--left-right", "--count", &range],
                    Some(repo_path),
                )
                .await
            else {
                continue;
            };
            let mut counts = counts.split_whitespace();
            let (Some(ahead), Some(behind)) = (counts.next(), counts.next()) else {
                continue;
            };
            let (Ok(ahead), Ok(behind)) = (ahead.parse(), behind.parse()) else {
                continue;
            };
            return Some(GitHistoryComparison {
                base,
                ahead,
                behind,
            });
        }
        None
    }

    /// Fuzzy subject / SHA search across the complete public history. Results
    /// stay in `--topo-order`; fuzzy score decides inclusion, never row order,
    /// so the client can keep rendering a meaningful commit graph.
    pub async fn search_history(
        &self,
        repo_path: &Path,
        query: &str,
        cursor: usize,
        limit: usize,
    ) -> Result<GitHistoryPage, EngineError> {
        self.search_history_at(repo_path, query, cursor, limit, None)
            .await
    }

    pub(crate) async fn search_history_at(
        &self,
        repo_path: &Path,
        query: &str,
        cursor: usize,
        limit: usize,
        pinned_head: Option<&str>,
    ) -> Result<GitHistoryPage, EngineError> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(GitHistoryPage {
                commits: Vec::new(),
                branch_tips: Vec::new(),
                head_sha: None,
                next_cursor: None,
                total_count: Some(0),
                head_commit_count: None,
                comparison: None,
            });
        }
        let limit = limit.clamp(1, GIT_HISTORY_MAX_LIMIT);
        let head = pinned_head.unwrap_or("HEAD");
        let head_spec = format!("{head}^{{commit}}");
        let head_sha = self
            .git(
                &["rev-parse", "--verify", "--end-of-options", &head_spec],
                Some(repo_path),
            )
            .await
            .ok()
            .filter(|sha| !sha.is_empty());
        if pinned_head.is_some() && head_sha.is_none() {
            return Err(EngineError::Other(
                "Saved history commit is unavailable.".into(),
            ));
        }
        let refs_out = self
            .git(
                &[
                    "for-each-ref",
                    "--format=%(refname)%00%(objectname)%00%(objecttype)%00%(*objectname)%00%(*objecttype)%00%(symref)%00",
                    "refs/heads",
                    "refs/remotes",
                    "refs/tags",
                ],
                Some(repo_path),
            )
            .await?;
        let refs_by_sha = parse_history_refs(&refs_out);
        if head_sha.is_none() && refs_by_sha.is_empty() {
            return Ok(GitHistoryPage {
                commits: Vec::new(),
                branch_tips: Vec::new(),
                head_sha: None,
                next_cursor: None,
                total_count: Some(0),
                head_commit_count: None,
                comparison: None,
            });
        }

        let mut log_args = vec![
            "log",
            "--topo-order",
            "--no-color",
            "--no-decorate",
            "--no-show-signature",
            "--no-patch",
            "--format=%H%x00%P%x00%s%x00%an%x00%ae%x00%aI%x00",
        ];
        if head_sha.is_some() {
            log_args.push(head);
        }
        if pinned_head.is_none() {
            log_args.extend(["--branches", "--remotes", "--tags"]);
        }
        let log = self.git(&log_args, Some(repo_path)).await?;
        let all_commits = parse_history_log(&log, &refs_by_sha);
        let visible: HashSet<String> = all_commits
            .iter()
            .filter(|commit| git_history_matches(query, commit))
            .map(|commit| commit.sha.clone())
            .collect();
        let matches = compact_commits_to_visible(&all_commits, &visible);
        let total_count = matches.len();
        let start = cursor.min(total_count);
        let end = start.saturating_add(limit).min(total_count);
        let commits = matches[start..end].to_vec();

        Ok(GitHistoryPage {
            commits,
            branch_tips: Vec::new(),
            head_sha,
            next_cursor: (end < total_count).then_some(end),
            total_count: Some(total_count),
            head_commit_count: None,
            comparison: None,
        })
    }

    /// Best-effort GitHub profile images for the authors in one history page.
    /// Git itself only stores names and emails, so this resolves the hosting
    /// metadata separately and caches it by both commit and normalized email.
    pub async fn history_avatar_urls(
        &self,
        repo_path: &Path,
        authors: &[(String, String)],
        cursor: usize,
        limit: usize,
    ) -> HashMap<String, String> {
        let remote = self
            .git(&["remote", "get-url", "origin"], Some(repo_path))
            .await
            .ok();
        let Some((owner, repo)) = remote.as_deref().and_then(parse_github_remote) else {
            // Outside GitHub only noreply addresses resolve: they name a
            // GitHub account already. Other emails never leave the machine.
            return self.email_avatar_paths("", authors, false).await;
        };
        let repo_key = format!("{owner}/{repo}").to_ascii_lowercase();
        let per_page = limit.clamp(1, 100);
        let page = cursor / per_page + 1;
        let page_key = format!("{repo_key}|{page}|{per_page}");
        let should_fetch = self
            .inner
            .github_avatar_pages
            .lock()
            .map(|mut pages| pages.insert(page_key.clone()))
            .unwrap_or(false);

        if should_fetch {
            let url = format!("https://api.github.com/repos/{owner}/{repo}/commits");
            let mut request = self.inner.http.get(url).query(&[
                ("per_page", per_page.to_string()),
                ("page", page.to_string()),
            ]);
            if let Some(token) = github_token() {
                request = request.bearer_auth(token);
            }

            let rows = match request.send().await {
                Ok(response) if response.status().is_success() => {
                    response.json::<Vec<GitHubCommitAvatar>>().await.ok()
                }
                _ => None,
            };
            if let Some(rows) = rows {
                let mut identities_by_url: HashMap<String, Vec<(String, String)>> = HashMap::new();
                for row in rows {
                    let Some(author) = row.author else {
                        continue;
                    };
                    if !author.avatar_url.starts_with("https://") {
                        continue;
                    }
                    let avatar_url = if author.avatar_url.contains('?') {
                        format!("{}&s=40", author.avatar_url)
                    } else {
                        format!("{}?s=40", author.avatar_url)
                    };
                    identities_by_url.entry(avatar_url).or_default().push((
                        row.sha.to_ascii_lowercase(),
                        row.commit.author.email.trim().to_ascii_lowercase(),
                    ));
                }
                let downloads = stream::iter(identities_by_url.into_iter().map(
                    |(url, identities)| async move {
                        self.cache_github_avatar(&url)
                            .await
                            .map(|path| (identities, path))
                    },
                ))
                .buffer_unordered(8)
                .filter_map(|download| async move { download })
                .collect::<Vec<_>>()
                .await;
                if let Ok(mut cache) = self.inner.github_avatars.lock() {
                    for (identities, path) in downloads {
                        for (sha, email) in identities {
                            cache.insert(format!("{repo_key}|sha|{sha}"), path.clone());
                            if !email.is_empty() {
                                cache.insert(format!("{repo_key}|email|{email}"), path.clone());
                            }
                        }
                    }
                }
            } else if let Ok(mut pages) = self.inner.github_avatar_pages.lock() {
                // A transient network/auth failure may be retried on refresh.
                pages.remove(&page_key);
            }
        }

        let mut found = HashMap::new();
        let mut missing = Vec::new();
        if let Ok(cache) = self.inner.github_avatars.lock() {
            for (sha, email) in authors {
                let avatar = cache
                    .get(&format!("{repo_key}|sha|{}", sha.to_ascii_lowercase()))
                    .or_else(|| {
                        cache.get(&format!(
                            "{repo_key}|email|{}",
                            email.trim().to_ascii_lowercase()
                        ))
                    });
                match avatar {
                    Some(path) => {
                        found.insert(email.trim().to_ascii_lowercase(), path.clone());
                    }
                    None => missing.push((sha.clone(), email.clone())),
                }
            }
        }
        // The repository listing covers only the default branch's recent
        // commits, and fails for private repositories without a token; the
        // rest are looked up by their email, as GitHub's own commit list does.
        found.extend(self.email_avatar_paths(&repo_key, &missing, true).await);
        found
    }

    /// Avatars for `authors` by email alone: GitHub's noreply addresses name
    /// the account, and any other address goes through GitHub's email
    /// avatar lookup. Cached per email, misses included, for the session.
    async fn email_avatar_paths(
        &self,
        repo_key: &str,
        authors: &[(String, String)],
        github_hosted: bool,
    ) -> HashMap<String, String> {
        const MAX_LOOKUPS: usize = 32;
        let mut emails: Vec<String> = authors
            .iter()
            .map(|(_, email)| email.trim().to_ascii_lowercase())
            .filter(|email| !email.is_empty() && email.contains('@'))
            .filter(|email| github_hosted || is_github_noreply(email))
            .collect();
        emails.sort();
        emails.dedup();
        let mut found = HashMap::new();
        let mut lookups = Vec::new();
        if let Ok(mut cache) = self.inner.github_avatars.lock() {
            for email in emails {
                let key = format!("{repo_key}|email|{email}");
                match cache.get(&key) {
                    Some(path) if !path.is_empty() => {
                        found.insert(email, path.clone());
                    }
                    Some(_) => {}
                    None if lookups.len() < MAX_LOOKUPS => {
                        // Claimed now so concurrent pages don't repeat it.
                        cache.insert(key, String::new());
                        lookups.push(email);
                    }
                    None => {}
                }
            }
        }
        let downloads = stream::iter(lookups.into_iter().map(|email| async move {
            let path = match email_avatar_url(&email) {
                Some(url) => self.cache_github_avatar(&url).await,
                None => None,
            };
            (email, path)
        }))
        .buffer_unordered(8)
        .collect::<Vec<_>>()
        .await;
        if let Ok(mut cache) = self.inner.github_avatars.lock() {
            for (email, path) in downloads {
                let key = format!("{repo_key}|email|{email}");
                if let Some(path) = path {
                    cache.insert(key, path.clone());
                    found.insert(email, path);
                }
            }
        }
        found
    }

    async fn cache_github_avatar(&self, url: &str) -> Option<String> {
        const MAX_AVATAR_BYTES: u64 = 2 * 1024 * 1024;

        let digest = Sha256::digest(url.as_bytes());
        let cache_dir = self.inner.data_dir.join("cache").join("git-avatars");
        let path = cache_dir.join(format!("{}.img", hex(&digest[..16])));
        if tokio::fs::metadata(&path)
            .await
            .ok()
            .is_some_and(|metadata| metadata.len() > 0)
        {
            return Some(path.to_string_lossy().into_owned());
        }
        tokio::fs::create_dir_all(&cache_dir).await.ok()?;
        let response = self.inner.http.get(url).send().await.ok()?;
        if !response.status().is_success()
            || response
                .content_length()
                .is_some_and(|size| size > MAX_AVATAR_BYTES)
        {
            return None;
        }
        let bytes = response.bytes().await.ok()?;
        if bytes.is_empty() || bytes.len() as u64 > MAX_AVATAR_BYTES {
            return None;
        }
        let temporary = cache_dir.join(format!(
            ".{}.{}.tmp",
            hex(&digest[..8]),
            uuid::Uuid::new_v4()
        ));
        tokio::fs::write(&temporary, &bytes).await.ok()?;
        if tokio::fs::rename(&temporary, &path).await.is_err() {
            let _ = tokio::fs::remove_file(&temporary).await;
            if !path.is_file() {
                return None;
            }
        }
        Some(path.to_string_lossy().into_owned())
    }

    /// The profile image of one account on a hosted git service, as bytes the
    /// browser can show without loading anything from a third-party origin.
    /// Only GitHub is supported; any other host has no image to give.
    /// The URL comes from the documented `avatar_url` field of `GET /users/{login}`.
    pub async fn avatar_image(&self, host: &str, login: &str) -> Option<(&'static str, Vec<u8>)> {
        if !host.eq_ignore_ascii_case("github.com") || !valid_github_login(login) {
            return None;
        }
        let key = login.to_ascii_lowercase();
        let known = self
            .inner
            .github_avatar_urls
            .lock()
            .ok()
            .and_then(|urls| urls.get(&key).cloned());
        let url = match known {
            Some(url) => url,
            None => {
                let mut request = self
                    .inner
                    .http
                    .get(format!("https://api.github.com/users/{login}"));
                if let Some(token) = github_token() {
                    request = request.bearer_auth(token);
                }
                let response = request.send().await.ok()?;
                if !response.status().is_success() {
                    return None;
                }
                let user = response.json::<serde_json::Value>().await.ok()?;
                let url = user["avatar_url"].as_str()?;
                // The field is data from the network: only GitHub's own image host is fetched.
                if !url.starts_with("https://avatars.githubusercontent.com/") {
                    return None;
                }
                let url = if url.contains('?') {
                    format!("{url}&s=80")
                } else {
                    format!("{url}?s=80")
                };
                if let Ok(mut urls) = self.inner.github_avatar_urls.lock() {
                    urls.insert(key, url.clone());
                }
                url
            }
        };
        let path = self.cache_github_avatar(&url).await?;
        let bytes = tokio::fs::read(path).await.ok()?;
        let mime = image_mime(&bytes)?;
        Some((mime, bytes))
    }

    /// Every checkout of the repository at `repo_path`, main one first.
    /// NUL-terminated so a `\n` in a worktree's path can't forge another entry.
    async fn worktree_paths(&self, repo_path: &Path) -> Result<Vec<PathBuf>, EngineError> {
        let out = match self
            .git(&["worktree", "list", "--porcelain", "-z"], Some(repo_path))
            .await
        {
            Ok(out) => out,
            // Git before 2.36 has no `-z`.
            Err(_) => self
                .git(&["worktree", "list", "--porcelain"], Some(repo_path))
                .await?
                .replace('\n', "\0"),
        };
        Ok(out
            .split('\0')
            .filter_map(|line| line.strip_prefix("worktree "))
            .map(PathBuf::from)
            .collect())
    }

    /// Whether `candidate` is the repository root or one of its linked
    /// worktrees. Filesystem resolution happens on a disposable thread because
    /// user-selected paths may be dead mounts.
    pub async fn workspace_checkout(&self, repo_path: &Path, candidate: &Path) -> Option<PathBuf> {
        let repo_path = repo_path.to_path_buf();
        let candidate = candidate.to_path_buf();
        let worktrees = self.worktree_paths(&repo_path).await.unwrap_or_default();
        disposable_worker("checkout-auth", move || {
            let candidate = std::fs::canonicalize(candidate).ok()?;
            std::iter::once(repo_path)
                .chain(worktrees)
                .filter_map(|path| std::fs::canonicalize(path).ok())
                .any(|path| path == candidate)
                .then_some(candidate)
        })
        .await
        .flatten()
    }

    /// Switch the checkout at `cwd` (a main folder OR a linked worktree) to
    /// `ref_name`: an existing local branch is
    /// checked out directly; a remote-only branch gets a local tracking
    /// branch (`checkout --track origin/<ref>`). A dirty tree or a branch
    /// already checked out in another worktree fails with git's own message.
    /// Returns the resulting current branch.
    pub async fn switch_ref(&self, cwd: &Path, ref_name: &str) -> Result<String, EngineError> {
        let local = self
            .git(
                &[
                    "show-ref",
                    "--verify",
                    "--quiet",
                    &format!("refs/heads/{ref_name}"),
                ],
                Some(cwd),
            )
            .await
            .is_ok();
        if local {
            self.git(&["checkout", ref_name], Some(cwd)).await?;
        } else {
            let remote = format!("origin/{ref_name}");
            let has_remote = self
                .git(
                    &[
                        "show-ref",
                        "--verify",
                        "--quiet",
                        &format!("refs/remotes/{remote}"),
                    ],
                    Some(cwd),
                )
                .await
                .is_ok();
            if has_remote {
                self.git(&["checkout", "--track", &remote], Some(cwd))
                    .await?;
            } else {
                // Unknown ref: let git produce the authoritative error.
                self.git(&["checkout", ref_name], Some(cwd)).await?;
            }
        }
        let out = self.git(&["branch", "--show-current"], Some(cwd)).await?;
        Ok(out.trim().to_string())
    }

    // ── worktrees ───────────────────────────────────────────────────────────

    /// `git worktree add` an isolated checkout under
    /// `{worktrees_root}/<repoName>/<generatedName>`, on a fresh `zuse/<name>`
    /// branch off `branch`.
    pub async fn create_worktree(
        &self,
        repo_path: &Path,
        branch: &str,
    ) -> Result<Worktree, EngineError> {
        self.create_worktree_with_progress(repo_path, branch, |_| {})
            .await
    }

    /// Restore a previously deleted worktree at its original `worktree_path`,
    /// re-attaching `branch` when that branch still exists in `repo_path`.
    pub async fn restore_worktree(
        &self,
        repo_path: &Path,
        worktree_path: &Path,
        branch: Option<&str>,
    ) -> Result<Worktree, EngineError> {
        let dir_name = worktree_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "restored".to_string());
        let path_str = worktree_path.to_string_lossy().to_string();
        if worktree_path.is_dir() {
            let checkout = self.checkout_identity(worktree_path).await.ok();
            let current_branch = self
                .git(&["rev-parse", "--abbrev-ref", "HEAD"], Some(worktree_path))
                .await
                .unwrap_or_else(|_| branch.unwrap_or("HEAD").to_string());
            return Ok(Worktree {
                repo_path: repo_path.to_string_lossy().to_string(),
                path: path_str,
                branch: current_branch,
                name: dir_name,
                checkout_id: checkout.map(|c| c.id),
            });
        }
        // Clear any stale git administrative record for the deleted worktree so
        // `git worktree add` can re-use the exact same path.
        let _ = self.git(&["worktree", "prune"], Some(repo_path)).await;
        if let Some(parent) = worktree_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let requested_branch = branch
            .map(str::trim)
            .filter(|b| !b.is_empty() && *b != "HEAD" && !b.starts_with('-'));

        let attached_branch = if let Some(b) = requested_branch {
            let local_ref = format!("refs/heads/{b}");
            if self.commit_of(repo_path, &local_ref).await.is_some() {
                match self
                    .git(&["worktree", "add", &path_str, b], Some(repo_path))
                    .await
                {
                    Ok(_) => b.to_string(),
                    Err(_) => {
                        self.git(
                            &["worktree", "add", "--detach", &path_str, &local_ref],
                            Some(repo_path),
                        )
                        .await?;
                        b.to_string()
                    }
                }
            } else if self
                .commit_of(repo_path, &format!("refs/remotes/origin/{b}"))
                .await
                .is_some()
            {
                let remote_ref = format!("refs/remotes/origin/{b}");
                self.git(
                    &["worktree", "add", "-b", b, &path_str, &remote_ref],
                    Some(repo_path),
                )
                .await?;
                b.to_string()
            } else {
                self.git(
                    &["worktree", "add", "-b", b, &path_str, "HEAD"],
                    Some(repo_path),
                )
                .await?;
                b.to_string()
            }
        } else {
            let fallback_branch = format!("zuse/{dir_name}");
            let local_ref = format!("refs/heads/{fallback_branch}");
            if self.commit_of(repo_path, &local_ref).await.is_some() {
                match self
                    .git(
                        &["worktree", "add", &path_str, &fallback_branch],
                        Some(repo_path),
                    )
                    .await
                {
                    Ok(_) => fallback_branch,
                    Err(_) => {
                        self.git(
                            &["worktree", "add", "--detach", &path_str, &local_ref],
                            Some(repo_path),
                        )
                        .await?;
                        fallback_branch
                    }
                }
            } else {
                self.git(
                    &["worktree", "add", "-b", &fallback_branch, &path_str, "HEAD"],
                    Some(repo_path),
                )
                .await?;
                fallback_branch
            }
        };

        let checkout = self.checkout_identity(worktree_path).await.ok();
        let _ = crate::archives::Archives::new(self.data_dir())
            .register_managed(repo_path, worktree_path)
            .await;
        Ok(Worktree {
            repo_path: repo_path.to_string_lossy().to_string(),
            path: path_str,
            branch: attached_branch,
            name: dir_name,
            checkout_id: checkout.map(|c| c.id),
        })
    }

    /// [`Self::create_worktree`], first bringing `branch` up to date with its
    /// remote (see [`Self::fresh_worktree_base`]) and reporting each phase.
    pub async fn create_worktree_with_progress(
        &self,
        repo_path: &Path,
        branch: &str,
        progress: impl Fn(zuse_protocol::WorktreeProgress),
    ) -> Result<Worktree, EngineError> {
        let base = self
            .fresh_worktree_base(repo_path, branch, &progress)
            .await?;
        progress(zuse_protocol::WorktreeProgress::Creating {
            branch: base.label.clone(),
            offline: base.offline,
        });
        self.add_worktree(repo_path, &base.start).await
    }

    /// Resolve an implicit `HEAD` base to the remote default. Remote-backed
    /// branches must refresh successfully; local-only branches, tags and commits
    /// remain usable without a remote. Preserve unpushed local branch work,
    /// except when a diverged default branch has been replaced upstream.
    async fn fresh_worktree_base(
        &self,
        repo_path: &Path,
        base: &str,
        progress: &impl Fn(zuse_protocol::WorktreeProgress),
    ) -> Result<WorktreeBase, EngineError> {
        let unchanged = || WorktreeBase {
            label: base.to_string(),
            start: base.to_string(),
            offline: false,
        };
        // Revision expressions are explicit local commit selections, even
        // when they begin with a remote name (for example origin/main~1).
        if base != "HEAD"
            && !base.starts_with('-')
            && self
                .git(&["check-ref-format", "--branch", base], Some(repo_path))
                .await
                .is_err()
            && let Some(start) = self.commit_of(repo_path, base).await
        {
            return Ok(WorktreeBase {
                label: base.to_string(),
                start,
                offline: false,
            });
        }
        let remotes: Vec<String> = self
            .git(&["remote"], Some(repo_path))
            .await?
            .lines()
            .map(str::to_string)
            .collect();
        let Some(target) = self.worktree_base_branch(repo_path, base, &remotes).await else {
            if base == "HEAD" && !remotes.is_empty() {
                return Err(EngineError::Other(
                    "Could not determine the remote default branch. Check remote access or explicitly select a base branch or commit. No worktree was created.".into(),
                ));
            }
            return Ok(unchanged());
        };
        let RemoteWorktreeBranch {
            remote,
            branch,
            local,
        } = target;
        if branch.starts_with('-')
            || self
                .git(&["check-ref-format", "--branch", &branch], Some(repo_path))
                .await
                .is_err()
        {
            return Err(EngineError::Other("Invalid worktree base branch".into()));
        }
        progress(zuse_protocol::WorktreeProgress::Fetching {
            branch: branch.clone(),
        });
        let destination = format!("refs/zuse/worktree-bases/{}", uuid::Uuid::new_v4());
        let fetched = fetch_branch(repo_path, &remote, &branch, &destination).await;
        let upstream = if fetched.is_ok() {
            self.commit_of(repo_path, &destination).await
        } else {
            None
        };
        // Always clean up this request's ref, including a partially failed fetch.
        let _ = self
            .git(&["update-ref", "-d", &destination], Some(repo_path))
            .await;
        fetched?;
        let upstream = upstream.ok_or_else(|| EngineError::Other(format!(
            "Could not resolve the fetched commit for {remote}/{branch}. Retry creating the worktree."
        )))?;
        let local = match local {
            Some(name) => {
                self.commit_of(repo_path, &format!("refs/heads/{name}"))
                    .await
            }
            None => None,
        };
        let start = if let Some(local) = local {
            if self.is_ancestor(repo_path, &local, &upstream).await {
                upstream
            } else if self.is_ancestor(repo_path, &upstream, &local).await {
                local
            } else if self
                .remote_default_branch(repo_path, &remote)
                .await
                .as_deref()
                == Some(branch.as_str())
            {
                upstream
            } else {
                local
            }
        } else {
            upstream
        };
        Ok(WorktreeBase {
            label: branch,
            start,
            offline: false,
        })
    }

    /// Identify a remote source separately from the optional local branch whose
    /// unpushed work should be preserved. Qualified remote refs never use locals.
    async fn worktree_base_branch(
        &self,
        repo_path: &Path,
        base: &str,
        remotes: &[String],
    ) -> Option<RemoteWorktreeBranch> {
        if base == "HEAD" {
            let mut ordered: Vec<_> = remotes.iter().collect();
            ordered.sort_by_key(|remote| *remote != "origin");
            for remote in ordered {
                if let Some(branch) = self.discover_remote_default_branch(repo_path, remote).await {
                    return Some(RemoteWorktreeBranch {
                        remote: remote.clone(),
                        local: None,
                        branch,
                    });
                }
            }
            return None;
        }
        let qualified = base.strip_prefix("refs/remotes/").unwrap_or(base);
        for remote in remotes.iter().filter(|_| !base.starts_with("refs/heads/")) {
            if let Some(branch) = qualified.strip_prefix(&format!("{remote}/")) {
                return Some(RemoteWorktreeBranch {
                    remote: remote.clone(),
                    branch: branch.to_string(),
                    local: None,
                });
            }
        }
        let local = base.strip_prefix("refs/heads/").unwrap_or(base);
        if self.branch_exists(repo_path, local).await {
            let remote = self.branch_remote(repo_path, local, remotes).await?;
            let branch = self
                .git(
                    &["config", "--get", &format!("branch.{local}.merge")],
                    Some(repo_path),
                )
                .await
                .ok()
                .and_then(|merge| merge.strip_prefix("refs/heads/").map(str::to_string))
                .unwrap_or_else(|| local.to_string());
            return Some(RemoteWorktreeBranch {
                remote,
                branch,
                local: Some(local.to_string()),
            });
        }
        if !base.starts_with("refs/")
            && self
                .commit_of(repo_path, &format!("refs/tags/{base}"))
                .await
                .is_none()
        {
            let remote = self.branch_remote(repo_path, base, remotes).await?;
            return Some(RemoteWorktreeBranch {
                remote,
                branch: base.to_string(),
                local: None,
            });
        }
        None
    }

    async fn is_ancestor(&self, repo_path: &Path, ancestor: &str, descendant: &str) -> bool {
        self.git(
            &["merge-base", "--is-ancestor", ancestor, descendant],
            Some(repo_path),
        )
        .await
        .is_ok()
    }

    /// Discover the current default at creation time, then cache it for local
    /// branch lists. A missing/stale clone-time HEAD never picks a feature base.
    async fn discover_remote_default_branch(
        &self,
        repo_path: &Path,
        remote: &str,
    ) -> Option<String> {
        let mut cmd = tokio::process::Command::new("git");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.as_std_mut().creation_flags(0x08000000);
        }
        cmd.args(["ls-remote", "--symref", "--", remote, "HEAD"])
            .current_dir(repo_path)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GCM_INTERACTIVE", "never")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        if let Ok(Ok(output)) = tokio::time::timeout(WORKTREE_FETCH_TIMEOUT, cmd.output()).await
            && output.status.success()
        {
            let branch = String::from_utf8_lossy(&output.stdout)
                .lines()
                .find_map(|line| {
                    line.strip_prefix("ref: refs/heads/")?
                        .strip_suffix("\tHEAD")
                        .map(str::to_string)
                })?;
            let _ = self
                .git(
                    &[
                        "symbolic-ref",
                        &format!("refs/remotes/{remote}/HEAD"),
                        &format!("refs/remotes/{remote}/{branch}"),
                    ],
                    Some(repo_path),
                )
                .await;
            return Some(branch);
        }
        self.remote_default_branch(repo_path, remote).await
    }

    /// Read clone-time or previously refreshed default metadata without network.
    async fn remote_default_branch(&self, repo_path: &Path, remote: &str) -> Option<String> {
        let default = self
            .git(
                &[
                    "symbolic-ref",
                    "--quiet",
                    "--short",
                    &format!("refs/remotes/{remote}/HEAD"),
                ],
                Some(repo_path),
            )
            .await
            .ok()?;
        default
            .strip_prefix(&format!("{remote}/"))
            .filter(|branch| !branch.is_empty())
            .map(str::to_string)
    }

    /// The remote a local branch follows: its configured upstream remote, or
    /// a remote that already has the branch. A never-pushed branch has none,
    /// so it is not fetched (and not reported as offline).
    async fn branch_remote(
        &self,
        repo_path: &Path,
        branch: &str,
        remotes: &[String],
    ) -> Option<String> {
        if let Ok(remote) = self
            .git(
                &["config", "--get", &format!("branch.{branch}.remote")],
                Some(repo_path),
            )
            .await
        {
            // `.` explicitly tracks another local branch, not a remote.
            if remote == "." {
                return None;
            }
            if remotes.contains(&remote) {
                return Some(remote);
            }
        }
        let mut ordered: Vec<&String> = remotes.iter().collect();
        ordered.sort_by_key(|remote| *remote != "origin");
        for remote in ordered {
            // This must be an exact branch ref, not a revision expression
            // such as main~1 that happens to resolve through a tracking ref.
            if self
                .git(
                    &[
                        "show-ref",
                        "--verify",
                        "--quiet",
                        &format!("refs/remotes/{remote}/{branch}"),
                    ],
                    Some(repo_path),
                )
                .await
                .is_ok()
                || self
                    .remote_default_branch(repo_path, remote)
                    .await
                    .as_deref()
                    == Some(branch)
            {
                return Some(remote.clone());
            }
        }
        None
    }

    async fn commit_of(&self, repo_path: &Path, reference: &str) -> Option<String> {
        self.git(
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{reference}^{{commit}}"),
            ],
            Some(repo_path),
        )
        .await
        .ok()
        .filter(|sha| !sha.is_empty())
    }

    async fn add_worktree(&self, repo_path: &Path, branch: &str) -> Result<Worktree, EngineError> {
        let repo_name = repo_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "repo".to_string());
        // Snapshot the destination once per creation. Changes never relocate
        // existing worktrees or alter the cwd already stored on a chat.
        let base = self.inner.worktrees.root().join(&repo_name);
        // A location that contains the repository (e.g. its parent folder)
        // would nest checkouts inside the primary one, where they show up as
        // untracked embedded repositories.
        let root = self.inner.worktrees.root();
        if let (Ok(root), Ok(repo)) = (
            std::fs::canonicalize(&root),
            std::fs::canonicalize(repo_path),
        ) && root.join(&repo_name).starts_with(&repo)
        {
            return Err(EngineError::Other(format!(
                "Worktrees for {repo_name} would be created inside the repository at {}. Choose a different worktree location in Settings.",
                repo_path.display()
            )));
        }
        // Auto-generate a name colliding with neither an existing dir nor branch.
        let existing: HashSet<String> = self
            .branch_names(repo_path)
            .await
            .unwrap_or_default()
            .into_iter()
            .collect();
        // An archived chat keeps its folder name: its files come back there.
        let archives = crate::archives::Archives::new(self.data_dir());
        let prefix =
            crate::git_defaults::usable_prefix(&self.git_defaults().branch_prefix, &existing);
        let mut name = None;
        for attempt in 0..200u64 {
            let seed = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.subsec_nanos() as u64)
                .unwrap_or(attempt)
                .wrapping_add(attempt.wrapping_mul(0x9E37_79B9));
            let mut candidate = format!(
                "{}-{}",
                ADJECTIVES[(seed % ADJECTIVES.len() as u64) as usize],
                NOUNS[((seed / 31) % NOUNS.len() as u64) as usize]
            );
            // Most pairs may be taken in a project with many archived chats.
            if attempt >= 25 {
                candidate = format!("{candidate}-{}", 2 + (seed / 7) % 9998);
            }
            if !base.join(&candidate).exists()
                && !existing.contains(&prefixed_branch(&prefix, &candidate))
                && !archives.holds(&base.join(&candidate))
            {
                name = Some(candidate);
                break;
            }
        }
        let name =
            name.ok_or_else(|| EngineError::Other("Could not allocate a worktree name".into()))?;
        let path = base.join(&name);
        #[cfg(windows)]
        validate_windows_worktree_path(&path.to_string_lossy())?;
        std::fs::create_dir_all(&base)?;
        let branch_name = prefixed_branch(&prefix, &name);
        #[cfg(windows)]
        self.add_worktree_in_two_steps(repo_path, &path, &branch_name, branch)
            .await?;
        #[cfg(not(windows))]
        self.git(
            &[
                "worktree",
                "add",
                "-b",
                &branch_name,
                &path.to_string_lossy(),
                branch,
            ],
            Some(repo_path),
        )
        .await?;
        // Git moves this with a rename and drops it with the branch, so Zuse
        // knows its own branches whatever prefix they carry. The checkout is
        // usable without it.
        if let Err(error) = self
            .git(
                &[
                    "config",
                    &format!("branch.{branch_name}.{CREATED_BRANCH_KEY}"),
                    &name,
                ],
                Some(repo_path),
            )
            .await
        {
            tracing::warn!(%error, "new branch could not be marked as made by Zuse");
        }
        let checkout = self.checkout_identity(&path).await?;
        crate::archives::Archives::new(self.data_dir())
            .register_managed(repo_path, &path)
            .await?;
        Ok(Worktree {
            repo_path: repo_path.to_string_lossy().to_string(),
            path: path.to_string_lossy().to_string(),
            branch: branch_name,
            name,
            checkout_id: Some(checkout.id),
        })
    }

    /// Git's built-in checkout passes `<destination>/.git` in GIT_DIR, whose
    /// separate PATH_MAX - 40 check rejects some launchable Windows paths even
    /// with core.longpaths enabled. Register first, then reset from the new
    /// checkout using a short, relative GIT_DIR. Keep native add's hook and
    /// failure semantics: incomplete checkouts are removed, hook failures
    /// retain the populated worktree (the hook may have written user data).
    #[cfg(any(windows, test))]
    async fn add_worktree_in_two_steps(
        &self,
        repo_path: &Path,
        path: &Path,
        branch_name: &str,
        base: &str,
    ) -> Result<(), EngineError> {
        #[cfg(windows)]
        let git_path = windows_git_worktree_path(&path.to_string_lossy());
        #[cfg(not(windows))]
        let git_path = path.to_string_lossy();
        self.git(
            &[
                "worktree",
                "add",
                "--no-checkout",
                "-b",
                branch_name,
                &git_path,
                base,
            ],
            Some(repo_path),
        )
        .await?;

        let checkout = async {
            let head = self
                .git(
                    &["--git-dir=.git", "rev-parse", "--verify", "HEAD"],
                    Some(path),
                )
                .await?;
            self.git(
                &[
                    "--git-dir=.git",
                    "reset",
                    "--hard",
                    "--no-recurse-submodules",
                ],
                Some(path),
            )
            .await?;
            Ok::<_, EngineError>(head)
        }
        .await;
        let head = match checkout {
            Ok(head) => head,
            Err(error) => {
                // Force is limited to the checkout this call just registered;
                // a failed reset may have left partially written files. Like
                // native worktree add, keep the new branch on failure.
                if let Err(cleanup) = self
                    .git(
                        &["worktree", "remove", "--force", &git_path],
                        Some(repo_path),
                    )
                    .await
                {
                    return Err(EngineError::Other(format!(
                        "{error}; could not remove incomplete worktree {}: {cleanup}",
                        path.display()
                    )));
                }
                return Err(error);
            }
        };

        // Match worktree add's null old OID, initial commit, and branch flag.
        // Let Git find the configured hook and run it from the checkout, with
        // no explicit GIT_DIR/GIT_WORK_TREE override in the hook environment.
        let null_oid = "0".repeat(head.len());
        self.git(
            &[
                "hook",
                "run",
                "--ignore-missing",
                "post-checkout",
                "--",
                &null_oid,
                &head,
                "1",
            ],
            Some(path),
        )
        .await?;
        Ok(())
    }

    async fn branch_exists(&self, path: &Path, branch: &str) -> bool {
        self.git(
            &[
                "show-ref",
                "--verify",
                "--quiet",
                &format!("refs/heads/{branch}"),
            ],
            Some(path),
        )
        .await
        .is_ok()
    }

    /// Rename a zuse-created worktree branch after its chat's generated title
    /// (port of zuse's `renameWorktreeBranch`). Guards:
    /// - respect an external checkout/rename: only act while the worktree is still
    ///   on `expected_branch` AND that branch is the original `zuse/<folderName>`;
    /// - a title-slug collision gets a stable 6-hex suffix (hash of the worktree
    ///   path); a collision on THAT too fails.
    ///
    /// Returns the branch the worktree ends up on (re-read after the rename so a
    /// concurrent external checkout always wins the metadata race).
    pub async fn rename_worktree_branch(
        &self,
        worktree_path: &Path,
        expected_branch: &str,
        title: &str,
    ) -> Result<String, EngineError> {
        let current = self.current_branch(worktree_path).await?;
        let folder = worktree_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        // Only a branch Zuse made, still under its first name.
        let Some(prefix) = current
            .strip_suffix(&folder)
            .filter(|prefix| prefix.is_empty() || prefix.ends_with('/'))
        else {
            return Ok(current);
        };
        if folder.is_empty()
            || current != expected_branch
            || !self.created_branch(worktree_path, &current, &folder).await
        {
            return Ok(current);
        }
        let preferred = format!("{prefix}{}", branch_name_from_title(title));
        if preferred == current {
            return Ok(current);
        }
        let mut hasher = Sha256::new();
        hasher.update(worktree_path.to_string_lossy().as_bytes());
        let suffix = &hex(&hasher.finalize())[..6];
        let target = if self.branch_exists(worktree_path, &preferred).await {
            format!("{preferred}-{suffix}")
        } else {
            preferred
        };
        if self.branch_exists(worktree_path, &target).await {
            return Err(EngineError::Other(format!(
                "Branch already exists: {target}"
            )));
        }
        self.git(
            &["branch", "-m", "--", &current, &target],
            Some(worktree_path),
        )
        .await?;
        self.current_branch(worktree_path).await
    }

    /// Whether Zuse made `branch` for the worktree in `folder`. Branches from
    /// before the prefix could be chosen carry no mark, only `zuse/`.
    async fn created_branch(&self, repo_path: &Path, branch: &str, folder: &str) -> bool {
        if branch.is_empty() || folder.is_empty() {
            return false;
        }
        let key = format!("branch.{branch}.{CREATED_BRANCH_KEY}");
        match self.git(&["config", "--get", &key], Some(repo_path)).await {
            Ok(made_for) if !made_for.is_empty() => made_for == folder,
            _ => branch.starts_with("zuse/"),
        }
    }

    /// Best-effort worktree removal (if it still exists), then prune stale refs.
    /// Deletes the worktree's branch ONLY when Zuse created it for this
    /// worktree — the user may have checked out another branch inside it.
    pub async fn delete_worktree(
        &self,
        repo_path: &Path,
        worktree_path: &Path,
    ) -> Result<(), EngineError> {
        let branch = if worktree_path.exists() {
            self.current_branch(worktree_path).await.unwrap_or_default()
        } else {
            String::new()
        };
        if worktree_path.exists() {
            let removed = self
                .git(
                    &[
                        "worktree",
                        "remove",
                        "--force",
                        &worktree_path.to_string_lossy(),
                    ],
                    Some(repo_path),
                )
                .await;
            if removed.is_err() {
                // git refused (or the dir is half-gone) — delete the folder directly.
                let _ = std::fs::remove_dir_all(worktree_path);
            }
        }
        let _ = self.git(&["worktree", "prune"], Some(repo_path)).await;
        let folder = worktree_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if self.created_branch(repo_path, &branch, &folder).await {
            let _ = self.git(&["branch", "-D", &branch], Some(repo_path)).await;
        }
        Ok(())
    }

    // ── ListFolders ─────────────────────────────────────────────────────────

    /// One directory level (home by default): dotfiles hidden, directories first,
    /// capped at [`FOLDER_LIST_MAX_ENTRIES`] with a `truncated` flag. The walk runs
    /// in a spawned blocking task under a 6s wall-clock ceiling — a wedged path
    /// (dead mount, permission-gated folder) fails this listing without blocking
    /// anything else; the abandoned task unwinds on its own thread.
    pub async fn list_folders(&self, path: Option<String>) -> Result<FolderListing, EngineError> {
        self.list_folders_with(path, FOLDER_LIST_TIMEOUT, false)
            .await
    }

    /// What `path` holds: empty, or a checkout of which repository. Linking
    /// a project to a folder or cloning into it starts here.
    pub async fn inspect_folder(&self, path: &str) -> Result<FolderInspection, EngineError> {
        let target = absolutize(Path::new(
            &expand_home(path.trim()).map_err(|error| EngineError::Other(error.into()))?,
        ));
        let listing = target.clone();
        let empty = tokio::task::spawn_blocking(move || {
            for entry in std::fs::read_dir(&listing)? {
                if entry?.file_name() != ".DS_Store" {
                    return Ok(false);
                }
            }
            Ok::<_, std::io::Error>(true)
        })
        .await
        .map_err(|e| EngineError::Other(e.to_string()))?
        .map_err(|e| EngineError::Other(format!("could not read that folder: {e}")))?;
        let git_root = if empty {
            None
        } else {
            self.git(&["rev-parse", "--show-toplevel"], Some(&target))
                .await
                .ok()
                .filter(|root| !root.is_empty())
        };
        let remote_repository = match &git_root {
            Some(_) => self.remote_repository(&target).await,
            None => None,
        };
        Ok(FolderInspection {
            path: folder_browser_path(&target),
            empty,
            git_root,
            remote_repository,
        })
    }

    // ── SearchHomeFolders ───────────────────────────────────────────────────

    /// Folders anywhere under home whose names match `query`, from the home
    /// workspace search index — the one projectless chats use, so it skips
    /// dot folders, dependency and cache folders, and each repository's
    /// ignored paths. An empty query only starts the index.
    pub async fn search_home_folders(
        &self,
        query: String,
        limit: usize,
    ) -> Result<HomeFolderSearchResult, EngineError> {
        let search = self.inner.workspace_search.clone();
        let worker = disposable_worker("home-folder-search", move || {
            search_home_folders_blocking(&search, &query, limit)
        });
        match tokio::time::timeout(FILE_SEARCH_TIMEOUT, worker).await {
            Ok(Some(result)) => result,
            Ok(None) => Err(EngineError::Other("folder search worker exited".into())),
            Err(_) => Err(EngineError::Other("folder search timed out".into())),
        }
    }

    /// The new-project picker is done with the home index: drop it now
    /// unless a projectless chat warmed it.
    pub fn release_home_folder_search(&self) {
        if let Ok(home) = home_search_root() {
            self.inner.workspace_search.release_unless_warmed(&home);
        }
    }

    /// Search a checkout's files and directories by fuzzy relative path,
    /// from the workspace search index (fff), which honors `.gitignore`,
    /// `.ignore`, and global git excludes. An empty query lists the chat's
    /// featured paths first, then recently changed files.
    pub async fn search_files(
        &self,
        root: PathBuf,
        query: String,
        featured_paths: Vec<String>,
    ) -> Result<Vec<FileSearchMatch>, EngineError> {
        let search = self.inner.workspace_search.clone();
        let worker = disposable_worker("file-search", move || {
            search_files_blocking(&search, &root, &query, &featured_paths)
        });
        match tokio::time::timeout(FILE_SEARCH_TIMEOUT, worker).await {
            Ok(Some(result)) => result,
            Ok(None) => Err(EngineError::Other("file search worker exited".into())),
            Err(_) => Err(EngineError::Other("file search timed out".into())),
        }
    }

    /// `hang_for_test` makes the worker never respond — exercises the timeout path.
    ///
    /// The walk runs on a DETACHED OS thread (not the tokio blocking pool): a
    /// readdir wedged in the kernel can't be cancelled, and a poisoned blocking
    /// pool — or a runtime shutdown waiting on it — must never be possible. On
    /// timeout the thread is simply abandoned (the zuse backend's disposable
    /// worker, minus the terminate()).
    #[doc(hidden)]
    pub async fn list_folders_with(
        &self,
        path: Option<String>,
        timeout: Duration,
        hang_for_test: bool,
    ) -> Result<FolderListing, EngineError> {
        let target = match path.filter(|p| !p.trim().is_empty()) {
            Some(p) => absolutize(Path::new(
                &expand_home(&p).map_err(|error| EngineError::Other(error.into()))?,
            )),
            None => session_home_dir().map_err(|error| EngineError::Other(error.to_string()))?,
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        let spawned = std::thread::Builder::new()
            .name("folder-list".into())
            .spawn(move || {
                if hang_for_test {
                    // Hold the sender without responding (detached thread; process
                    // exit reclaims it) — the caller must hit its timeout.
                    std::thread::sleep(Duration::from_secs(3600));
                }
                let _ = tx.send(list_folders_blocking(&target));
            });
        if let Err(err) = spawned {
            return Err(EngineError::Other(format!("folder listing failed: {err}")));
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(EngineError::Other("folder listing worker exited".into())),
            Err(_) => Err(EngineError::Other(
                "folder listing timed out on the device".into(),
            )),
        }
    }

    // ── CreateFolder ────────────────────────────────────────────────────────

    /// Make one empty folder named `name` inside the existing folder
    /// `parent`. The name is a single path segment; an existing entry fails
    /// rather than being reused. Same disposable worker + wall-clock ceiling
    /// as `ListFolders`, so a wedged mount fails the call, not the runtime.
    pub async fn create_folder(&self, parent: String, name: String) -> Result<String, EngineError> {
        validate_folder_name(&name)?;
        let parent = absolutize(Path::new(parent.trim()));
        let worker = disposable_worker("folder-create", move || {
            if !parent.is_dir() {
                return Err("The parent folder no longer exists".to_owned());
            }
            let target = parent.join(&name);
            std::fs::create_dir(&target).map_err(|error| match error.kind() {
                std::io::ErrorKind::AlreadyExists => format!("“{name}” already exists here"),
                std::io::ErrorKind::PermissionDenied => {
                    "You don't have permission to create a folder here".to_owned()
                }
                _ => format!("Could not create “{name}”: {error}"),
            })?;
            Ok(target.to_string_lossy().into_owned())
        });
        match tokio::time::timeout(FOLDER_LIST_TIMEOUT, worker).await {
            Ok(Some(result)) => result.map_err(EngineError::Other),
            Ok(None) => Err(EngineError::Other("folder creation worker exited".into())),
            Err(_) => Err(EngineError::Other(
                "folder creation timed out on the device".into(),
            )),
        }
    }

    // ── ListDrives ──────────────────────────────────────────────────────────

    /// Mounted drives/volumes — the browse roots beyond home. Same disposable
    /// worker + wall-clock ceiling as `ListFolders`: a dead network mount can
    /// wedge the probe (macOS `canonicalize` stats each volume), and that must
    /// fail this listing, not the runtime.
    pub async fn list_drives(&self) -> Result<Vec<DriveEntry>, EngineError> {
        let worker = disposable_worker("drive-list", list_drives_blocking);
        match tokio::time::timeout(FOLDER_LIST_TIMEOUT, worker).await {
            Ok(Some(drives)) => Ok(drives),
            Ok(None) => Err(EngineError::Other("drive listing worker exited".into())),
            Err(_) => Err(EngineError::Other(
                "drive listing timed out on the device".into(),
            )),
        }
    }
}

async fn disposable_worker<T: Send + 'static>(
    name: &'static str,
    work: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let _ = tx.send(work());
        })
        .ok()?;
    rx.await.ok()
}

/// The blocking walk: ONE readdir of the target; `is_repo` is a cheap `.git`
/// existence probe per directory entry.
fn list_folders_blocking(target: &Path) -> Result<FolderListing, EngineError> {
    let read = std::fs::read_dir(target).map_err(|e| match e.kind() {
        std::io::ErrorKind::PermissionDenied => {
            EngineError::Other("Zuse doesn't have access to this folder on the device.".into())
        }
        _ => EngineError::Other(format!("could not read that folder: {e}")),
    })?;
    let mut entries: Vec<FolderEntry> = Vec::new();
    for entry in read.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        let is_repo = is_dir && entry.path().join(".git").exists();
        entries.push(FolderEntry {
            name,
            is_dir,
            is_repo,
        });
    }
    // Directories first, each group name-sorted (case-insensitive).
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    let truncated = entries.len() > FOLDER_LIST_MAX_ENTRIES;
    entries.truncate(FOLDER_LIST_MAX_ENTRIES);
    Ok(FolderListing {
        path: folder_browser_path(target),
        entries,
        truncated,
    })
}

/// The blocking drive walk. Best-effort everywhere: the list is navigation
/// sugar for the folder browser, so an unreadable source means fewer rows,
/// never an error (home always remains reachable without it).
fn list_drives_blocking() -> Vec<DriveEntry> {
    #[cfg(target_os = "macos")]
    let drives = macos_drives();
    #[cfg(target_os = "linux")]
    let drives = linux_drives(&std::fs::read_to_string("/proc/mounts").unwrap_or_default());
    #[cfg(windows)]
    let drives = windows_drives();
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    let drives = Vec::new();
    finish_drives(drives)
}

/// `/Volumes` holds every mounted volume; the boot volume is a symlink to `/`,
/// which `canonicalize` resolves — so the system drive arrives under its real
/// name ("Macintosh HD") and the fallback "System" row never shows on macOS.
#[cfg(target_os = "macos")]
fn macos_drives() -> Vec<DriveEntry> {
    let mut drives: Vec<DriveEntry> = Vec::new();
    if let Ok(read) = std::fs::read_dir("/Volumes") {
        for entry in read.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            // Follows the symlink — a dangling one (mid-eject) drops out here.
            if !path.is_dir() {
                continue;
            }
            let resolved = std::fs::canonicalize(&path).unwrap_or(path);
            drives.push(DriveEntry {
                name,
                path: resolved.to_string_lossy().to_string(),
            });
        }
    }
    drives
}

/// Top-level directories the FHS (or its de-facto extensions) owns. A
/// depth-one mount point OUTSIDE this set is a user-created drive root
/// (`/disk2`, `/data`, `/tank`) — the system's own split partitions
/// (`/boot`, a separate `/var` or `/home`) are plumbing, not drives.
#[cfg(any(target_os = "linux", test))]
const FHS_TOP_LEVEL: &[&str] = &[
    "bin",
    "boot",
    "dev",
    "efi",
    "etc",
    "home",
    "lib",
    "lib32",
    "lib64",
    "libx32",
    "lost+found",
    "media",
    "mnt",
    "nix",
    "opt",
    "proc",
    "root",
    "run",
    "sbin",
    "snap",
    "srv",
    "sys",
    "tmp",
    "usr",
    "var",
];

/// Mounted drives from `/proc/mounts`: the conventional removable locations
/// (`/media`, `/run/media`, `/mnt` — udisks, WSL drive letters, manual
/// mounts, whatever the filesystem) plus block-device partitions mounted at
/// custom top-level paths like `/disk2` (PR #144 feedback) — `/dev/*`
/// sources at depth-one non-FHS points, minus squashfs/erofs images (snaps).
/// Plus "System" for `/`: anything mounted deeper stays reachable by
/// browsing from the root, and the palette accepts typed paths besides.
#[cfg(any(target_os = "linux", test))]
fn linux_drives(mounts: &str) -> Vec<DriveEntry> {
    let mut drives: Vec<DriveEntry> = Vec::new();
    for line in mounts.lines() {
        let mut fields = line.split_whitespace();
        let (Some(source), Some(point), fstype) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let point = unescape_mount_point(point);
        let conventional = point.starts_with("/media/")
            || point.starts_with("/run/media/")
            || point == "/mnt"
            || point.starts_with("/mnt/");
        let custom_block = source.starts_with("/dev/")
            && !matches!(fstype, Some("squashfs") | Some("erofs"))
            && point
                .strip_prefix('/')
                .is_some_and(|p| !p.is_empty() && !p.contains('/') && !FHS_TOP_LEVEL.contains(&p));
        if !conventional && !custom_block {
            continue;
        }
        let name = point
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("Drive")
            .to_string();
        drives.push(DriveEntry { name, path: point });
    }
    drives.push(DriveEntry {
        name: "System".into(),
        path: "/".into(),
    });
    drives
}

/// Probe the drive letters. `exists` on a wedged network letter can hang —
/// covered by the caller's disposable-worker timeout.
#[cfg(windows)]
fn windows_drives() -> Vec<DriveEntry> {
    ('A'..='Z')
        .filter_map(|letter| {
            let path = format!("{letter}:\\");
            std::path::Path::new(&path).exists().then(|| DriveEntry {
                name: format!("{letter}:"),
                path,
            })
        })
        .collect()
}

/// Dedupe by mount point (first mention wins — the named row beats a
/// late generic duplicate), system root first, then name order, capped.
fn finish_drives(mut drives: Vec<DriveEntry>) -> Vec<DriveEntry> {
    let mut seen = HashSet::new();
    drives.retain(|d| seen.insert(d.path.clone()));
    drives.sort_by(|a, b| {
        (a.path != "/")
            .cmp(&(b.path != "/"))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    drives.truncate(DRIVE_LIST_MAX_ENTRIES);
    drives
}

/// `/proc/mounts` octal-escapes whitespace in mount points (`\040` = space).
#[cfg(any(target_os = "linux", test))]
fn unescape_mount_point(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            let digits: String = chars.clone().take(3).collect();
            if digits.len() == 3
                && let Ok(code) = u8::from_str_radix(&digits, 8)
            {
                out.push(code as char);
                chars.nth(2);
                continue;
            }
        }
        out.push(c);
    }
    out
}

fn search_files_blocking(
    search: &WorkspaceSearch,
    root: &Path,
    query: &str,
    featured_paths: &[String],
) -> Result<Vec<FileSearchMatch>, EngineError> {
    let root = canonical_search_root(root)?;
    let mut matches: Vec<FileSearchMatch> = Vec::with_capacity(FILE_SEARCH_MAX_RESULTS);
    if query.trim().is_empty() {
        for path in featured_paths {
            if matches.len() == FILE_SEARCH_MAX_RESULTS {
                break;
            }
            let path = Path::new(path);
            let full = if path.is_absolute() {
                path.to_path_buf()
            } else {
                root.join(path)
            };
            let Ok(canonical) = std::fs::canonicalize(full) else {
                continue;
            };
            let Ok(relative) = canonical.strip_prefix(&root) else {
                continue;
            };
            let relative = relative.to_string_lossy().replace('\\', "/");
            if relative.is_empty()
                || is_git_metadata(&relative)
                || matches.iter().any(|found| found.path == relative)
            {
                continue;
            }
            matches.push(FileSearchMatch {
                is_dir: canonical.is_dir(),
                path: relative,
            });
        }
    }
    let found = search
        .search_names_within(
            &root,
            query,
            FILE_SEARCH_MAX_RESULTS + matches.len(),
            NameKinds::FilesAndDirectories,
            crate::workspace_search::NAME_SCAN_WAIT,
        )
        .map_err(|e| EngineError::Other(e.to_string()))?;
    for found in found.matches {
        if matches.len() == FILE_SEARCH_MAX_RESULTS {
            break;
        }
        if is_git_metadata(&found.path)
            || matches.iter().any(|known| known.path == found.path)
            || crate::workspace_search::escapes_through_symlink(&root, &found.path, true)
        {
            continue;
        }
        matches.push(FileSearchMatch {
            path: found.path,
            is_dir: found.is_dir,
        });
    }
    Ok(matches)
}

/// The home folder as the workspace search index keys it.
fn home_search_root() -> Result<PathBuf, EngineError> {
    let home = session_home_dir().map_err(|error| EngineError::Other(error.to_string()))?;
    canonical_search_root(&home)
}

fn search_home_folders_blocking(
    search: &WorkspaceSearch,
    query: &str,
    limit: usize,
) -> Result<HomeFolderSearchResult, EngineError> {
    let mut found = search_folders_under(search, &home_search_root()?, query, limit)?;
    // The index keys Home by its canonical path; clients compare results
    // with Home and existing projects as the folder browser spells them. A
    // symlinked Home (`/home/me` → `/data/home/me`) must not read as a
    // second copy of every folder.
    if let Ok(home) = session_home_dir() {
        for found in &mut found.matches {
            found.path = folder_browser_path(&home.join(&found.relative));
        }
    }
    Ok(found)
}

/// `SearchHomeFolders` against an already-resolved (canonical) root.
fn search_folders_under(
    search: &WorkspaceSearch,
    home: &Path,
    query: &str,
    limit: usize,
) -> Result<HomeFolderSearchResult, EngineError> {
    let query = normalize_name_query(query);
    let query = query.as_ref();
    // fff scores a `/` query against whole paths, where a folder loses to
    // its many descendants; ask for the last segment's folders instead and
    // let `rank_home_folders` check the leading segments.
    let (index_query, candidates) = match query.trim().trim_end_matches('/').rsplit_once('/') {
        Some((_, last)) if !last.is_empty() => (last, HOME_FOLDER_PATH_CANDIDATES),
        _ => (query, HOME_FOLDER_CANDIDATES),
    };
    let found = search
        .search_names(home, index_query, candidates, NameKinds::Directories)
        .map_err(|e| EngineError::Other(e.to_string()))?;
    // A `.git` probe per candidate (a few hundred stats) lets repositories
    // rank first.
    let candidates = found
        .matches
        .into_iter()
        .filter(|found| !is_git_metadata(&found.path))
        .map(|found| {
            let is_repo = home.join(&found.path).join(".git").exists();
            (found.path, is_repo)
        })
        .collect();
    let matches = rank_home_folders(query, candidates)
        .into_iter()
        .take(limit)
        .map(|(relative, is_repo)| HomeFolderMatch {
            path: folder_browser_path(&home.join(&relative)),
            relative,
            is_repo,
        })
        .collect();
    Ok(HomeFolderSearchResult {
        matches,
        indexing: found.indexing,
    })
}

/// Keep canonical index keys internal. Ordinary Windows paths are easier for
/// browser clients to compare with Home and existing spaces; retain extended
/// paths when their length or names require them, and for UNC shares.
fn folder_browser_path(path: &Path) -> String {
    #[cfg(windows)]
    let path = dunce::simplified(path);
    path.to_string_lossy().into_owned()
}

/// Re-rank fuzzy folder candidates `(relative path, is a repository)`, given
/// in index order, by how well the folder itself matches: an exact name,
/// then a name starting with the query, then one containing it. A query
/// with `/` matches the path's last segments instead, each query segment a
/// prefix of its path segment (`dev/com` → `…/development/components`). Within a
/// tier repositories go first, then shallower folders. Candidates matching
/// only through a typo or a parent's name are kept only when nothing better
/// matched, ordered the same way.
fn rank_home_folders(query: &str, candidates: Vec<(String, bool)>) -> Vec<(String, bool)> {
    let query = query.trim().to_lowercase();
    let segments: Vec<&str> = query.split('/').filter(|s| !s.is_empty()).collect();
    let tier = |relative: &str| -> u8 {
        let relative = relative.to_lowercase();
        let path: Vec<&str> = relative.split('/').collect();
        if query.contains('/') {
            if segments.is_empty() || segments.len() > path.len() {
                return 0;
            }
            let tail = &path[path.len() - segments.len()..];
            if !tail
                .iter()
                .zip(&segments)
                .all(|(seg, q)| seg.starts_with(q))
            {
                return 0;
            }
            return if tail.last() == segments.last() { 3 } else { 2 };
        }
        let name = path.last().copied().unwrap_or_default();
        if name == query {
            3
        } else if name.starts_with(&query) {
            2
        } else {
            u8::from(name.contains(&query))
        }
    };
    let mut ranked: Vec<(u8, usize, usize, (String, bool))> = candidates
        .into_iter()
        .enumerate()
        .map(|(order, (relative, is_repo))| {
            let depth = relative.matches('/').count();
            (tier(&relative), depth, order, (relative, is_repo))
        })
        .collect();
    if ranked.iter().any(|(tier, ..)| *tier > 0) {
        ranked.retain(|(tier, ..)| *tier > 0);
    }
    ranked.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(b.3.1.cmp(&a.3.1))
            .then(a.1.cmp(&b.1))
            .then(a.2.cmp(&b.2))
    });
    ranked.into_iter().map(|(.., found)| found).collect()
}

/// Repository metadata is never offered, even if an index surfaced it.
fn is_git_metadata(relative: &str) -> bool {
    relative.split('/').any(|component| component == ".git")
}

fn canonical_search_root(root: &Path) -> Result<PathBuf, EngineError> {
    std::fs::canonicalize(root)
        .map_err(|e| EngineError::Other(format!("could not search workspace: {e}")))
}

/// Turn a generated chat title into the semantic portion of a Zuse branch
/// (port of zuse's `worktreeBranchFromTitle`). Zuse NFKD-normalizes accented
/// letters first; native keeps it ASCII-only (generated titles are Title Case
/// English), so non-ASCII characters collapse into the `-` separator.
pub fn worktree_branch_from_title(title: &str) -> String {
    format!("zuse/{}", branch_name_from_title(title))
}

fn branch_name_from_title(title: &str) -> String {
    let mut slug = String::new();
    for c in title.trim().chars() {
        if matches!(c, '\'' | '"' | '`') {
            continue; // dropped entirely (cafe's → cafes), not a separator
        }
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.truncate(48);
    let slug = slug.trim_matches('-');
    if slug.is_empty() { "update" } else { slug }.to_owned()
}

fn bounded_field(value: &str, max_chars: usize) -> String {
    value.chars().take(max_chars).collect()
}

#[derive(serde::Deserialize)]
struct GitHubCommitAvatar {
    sha: String,
    author: Option<GitHubAvatarUser>,
    commit: GitHubCommitMetadata,
}

#[derive(serde::Deserialize)]
struct GitHubAvatarUser {
    avatar_url: String,
}

#[derive(serde::Deserialize)]
struct GitHubCommitMetadata {
    author: GitHubCommitAuthor,
}

#[derive(serde::Deserialize)]
struct GitHubCommitAuthor {
    email: String,
}

fn is_github_noreply(email: &str) -> bool {
    email
        .trim()
        .to_ascii_lowercase()
        .ends_with("@users.noreply.github.com")
}

/// Where GitHub serves the avatar for a commit author's `email`: the
/// account itself for a noreply address, otherwise GitHub's email lookup.
fn email_avatar_url(email: &str) -> Option<String> {
    let email = email.trim().to_ascii_lowercase();
    if let Some(local) = email.strip_suffix("@users.noreply.github.com") {
        return Some(match local.split_once('+') {
            Some((id, _)) if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) => {
                format!("https://avatars.githubusercontent.com/u/{id}?s=40")
            }
            Some((_, login)) => format!("https://github.com/{login}.png?size=40"),
            None => format!("https://github.com/{local}.png?size=40"),
        });
    }
    reqwest::Url::parse_with_params(
        "https://avatars.githubusercontent.com/u/e",
        &[("email", email.as_str()), ("s", "40")],
    )
    .ok()
    .map(String::from)
}

fn parse_github_remote(remote: &str) -> Option<(String, String)> {
    let remote = remote.trim();
    let path = remote
        .strip_prefix("https://github.com/")
        .or_else(|| remote.strip_prefix("http://github.com/"))
        .or_else(|| remote.strip_prefix("ssh://git@github.com/"))
        .or_else(|| remote.strip_prefix("git@github.com:"))?;
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let mut parts = path.split('/');
    let owner = parts.next()?;
    let repo = parts.next()?;
    if owner.is_empty()
        || repo.is_empty()
        || parts.next().is_some()
        || !owner
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
        || !repo.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.')
        })
    {
        return None;
    }
    Some((owner.to_string(), repo.to_string()))
}

fn parse_history_log(
    output: &str,
    refs_by_sha: &HashMap<String, Vec<GitHistoryRef>>,
) -> Vec<GitHistoryCommit> {
    let fields: Vec<&str> = output.split('\0').collect();
    fields
        .chunks(6)
        .filter_map(|record| {
            if record.len() != 6 {
                return None;
            }
            let sha = record[0].trim_start_matches(['\r', '\n']);
            if sha.is_empty() {
                return None;
            }
            Some(GitHistoryCommit {
                sha: sha.to_string(),
                parent_shas: record[1]
                    .split_ascii_whitespace()
                    .map(str::to_string)
                    .collect(),
                subject: bounded_field(record[2], 4_096),
                author_name: bounded_field(record[3], 512),
                author_email: bounded_field(record[4], 512),
                authored_at: bounded_field(record[5], 128),
                refs: refs_by_sha.get(sha).cloned().unwrap_or_default(),
            })
        })
        .collect()
}

fn parse_history_refs(output: &str) -> HashMap<String, Vec<GitHistoryRef>> {
    let fields: Vec<&str> = output.split('\0').collect();
    let mut refs_by_sha: HashMap<String, Vec<GitHistoryRef>> = HashMap::new();
    for record in fields.chunks(6) {
        if record.len() != 6 {
            continue;
        }
        let full_name = record[0].trim_start_matches(['\r', '\n']);
        let object_sha = record[1];
        let object_type = record[2];
        let peeled_sha = record[3];
        let peeled_type = record[4];
        let symbolic_target = record[5];
        if full_name.is_empty() || !symbolic_target.is_empty() {
            continue;
        }
        let Some((kind, label)) = (if let Some(label) = full_name.strip_prefix("refs/heads/") {
            Some((GitHistoryRefKind::Branch, label))
        } else if let Some(label) = full_name.strip_prefix("refs/remotes/") {
            Some((GitHistoryRefKind::Remote, label))
        } else {
            full_name
                .strip_prefix("refs/tags/")
                .map(|label| (GitHistoryRefKind::Tag, label))
        }) else {
            continue;
        };
        let target_sha = if object_type == "commit" {
            object_sha
        } else if object_type == "tag" && peeled_type == "commit" {
            peeled_sha
        } else {
            continue;
        };
        refs_by_sha
            .entry(target_sha.to_string())
            .or_default()
            .push(GitHistoryRef {
                kind,
                label: bounded_field(label, 1_024),
            });
    }
    for refs in refs_by_sha.values_mut() {
        refs.sort_by(|left, right| {
            let order = |kind| match kind {
                GitHistoryRefKind::Branch => 0,
                GitHistoryRefKind::Tag => 1,
                GitHistoryRefKind::Remote => 2,
            };
            order(left.kind)
                .cmp(&order(right.kind))
                .then_with(|| left.label.cmp(&right.label))
        });
    }
    refs_by_sha
}

/// A new folder's name: one visible path segment the common filesystems accept.
fn validate_folder_name(name: &str) -> Result<(), EngineError> {
    let invalid = |reason: &str| Err(EngineError::Other(reason.to_owned()));
    if name.trim().is_empty() {
        return invalid("Name the folder");
    }
    if name != name.trim() {
        return invalid("Folder names can't start or end with a space");
    }
    if name == "." || name == ".." || name.starts_with('.') {
        return invalid("Folder names can't start with a dot");
    }
    if name.len() > 255 {
        return invalid("That folder name is too long");
    }
    if name.chars().any(|c| {
        matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control()
    }) {
        return invalid("Folder names can't contain / \\ : * ? \" < > |");
    }
    Ok(())
}

/// Absolute form of a possibly-relative path (no filesystem access).
fn absolutize(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Win32 process working directories remain limited to MAX_PATH even when
/// file I/O supports extended paths. A usable worktree must be able to launch
/// Git, hooks, and agents, not merely be created on disk. Count UTF-16 units,
/// excluding the verbatim prefix and reserving the terminating NUL.
#[cfg(any(windows, test))]
pub(crate) fn validate_windows_worktree_path(path: &str) -> Result<(), EngineError> {
    if windows_git_worktree_path(path).encode_utf16().count() >= 260 {
        return Err(EngineError::Other(
            "This worktree path is too long to start tools on Windows. Choose a shorter location, such as C:\\worktrees.".into(),
        ));
    }
    Ok(())
}

/// Git's worktree command normalizes backslashes to slashes, which breaks
/// Win32 verbatim prefixes (`\\?\` becomes `//?/`). Keep native paths for
/// filesystem access, but pass drive/UNC paths without that prefix to Git.
#[cfg(any(windows, test))]
fn windows_git_worktree_path(path: &str) -> String {
    let path = path.replace('\\', "/");
    if let Some(unc) = path.strip_prefix("//?/UNC/") {
        return format!("//{unc}");
    }
    if let Some(drive) = path.strip_prefix("//?/") {
        let bytes = drive.as_bytes();
        if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1..3] == *b":/" {
            return drive.to_owned();
        }
    }
    path
}

#[cfg(test)]
mod tests {
    #[test]
    fn avatar_logins_are_account_names_and_nothing_that_changes_the_request_path() {
        use super::valid_github_login as valid;
        assert!(valid("octocat") && valid("dependabot[bot]") && valid("a_b-c"));
        assert!(!valid("") && !valid("../orgs") && !valid("a/b") && !valid("a?b") && !valid("a b"));
        assert!(!valid(&"a".repeat(65)));
    }

    #[test]
    fn avatar_bytes_are_served_only_as_raster_images() {
        use super::image_mime as mime;
        assert_eq!(mime(b"\x89PNG\r\n\x1a\nrest"), Some("image/png"));
        assert_eq!(mime(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("image/jpeg"));
        assert_eq!(mime(b"GIF89a"), Some("image/gif"));
        assert_eq!(mime(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(mime(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>"), None);
        assert_eq!(mime(b"<html></html>"), None);
    }

    use super::*;

    #[test]
    fn commit_emails_map_to_github_avatars() {
        assert_eq!(
            email_avatar_url("123+octo@users.noreply.github.com").as_deref(),
            Some("https://avatars.githubusercontent.com/u/123?s=40")
        );
        assert_eq!(
            email_avatar_url("octo@users.noreply.github.com").as_deref(),
            Some("https://github.com/octo.png?size=40")
        );
        assert_eq!(
            email_avatar_url(" Me+tag@Example.com ").as_deref(),
            Some("https://avatars.githubusercontent.com/u/e?email=me%2Btag%40example.com&s=40")
        );
        assert!(is_github_noreply("123+Octo@users.noreply.github.com"));
        assert!(!is_github_noreply("employee@internal.example"));
    }

    #[tokio::test]
    async fn worktree_location_containing_the_repository_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let code = tmp.path().join("code");
        let repo = code.join("zuse");
        std::fs::create_dir_all(&repo).unwrap();
        let repos = Repos::with_worktrees_root(&tmp.path().join("data"), "test", code.clone());
        repos
            .git(&["init", "-b", "main"], Some(&repo))
            .await
            .unwrap();
        repos
            .git(
                &[
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@example.com",
                    "commit",
                    "--allow-empty",
                    "-m",
                    "init",
                ],
                Some(&repo),
            )
            .await
            .unwrap();
        let error = repos.create_worktree(&repo, "main").await.unwrap_err();
        assert!(
            error.to_string().contains("inside the repository"),
            "{error}"
        );
        assert_eq!(std::fs::read_dir(&repo).unwrap().count(), 1, "only .git");
        assert!(
            repos
                .branches(&repo)
                .await
                .unwrap()
                .iter()
                .all(|b| !b.starts_with("zuse/"))
        );

        // A sibling location for the same parent is fine.
        let sibling =
            Repos::with_worktrees_root(&tmp.path().join("data2"), "test", code.join("wt"));
        let worktree = sibling.create_worktree(&repo, "main").await.unwrap();
        assert!(Path::new(&worktree.path).starts_with(code.join("wt").join("zuse")));
    }

    #[tokio::test]
    async fn workspace_checkout_rejects_sibling_paths() {
        let data = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let sibling = tempfile::tempdir().unwrap();
        let repos =
            Repos::with_worktrees_root(data.path(), "device", data.path().join("worktrees"));

        assert_eq!(
            repos.workspace_checkout(root.path(), root.path()).await,
            std::fs::canonicalize(root.path()).ok()
        );
        assert!(
            repos
                .workspace_checkout(root.path(), sibling.path())
                .await
                .is_none()
        );
    }
}

fn github_token() -> Option<String> {
    ["GITHUB_TOKEN", "GH_TOKEN"]
        .into_iter()
        .find_map(|name| std::env::var(name).ok().filter(|token| !token.is_empty()))
}

/// A GitHub login or app name, such as `octocat` or `dependabot[bot]`.
fn valid_github_login(login: &str) -> bool {
    !login.is_empty()
        && login.len() <= 64
        && login
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '[' | ']'))
}

/// Raster formats only: a cached file is never served under a type it does not carry.
fn image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF8") {
        Some("image/gif")
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}
