//! Saved computers: private connection recipes and each computer's last-seen
//! sidebar snapshot, kept apart from UI preferences. The file format is fixed;
//! renaming these types must not change it.
//!
//! Each saved computer lists its `routes` in the order they are tried, and
//! the older keys it was saved under (`aliases`). Files written before routes
//! existed have one `recipe` per entry, and the same computer may appear
//! twice (a paired link and the account route). [`migrate`] turns such a file
//! into one entry per computer the first time it loads, after a one-time
//! backup of the old file. `recipe` is still written (the first route) so a
//! build that predates routes reads the new file too, and an older file
//! always loads. An entry this build cannot read is kept as it is.
use super::{ChatRef, ComputerConnection, Computers, Recipe};
use crate::state::RouteTarget;
use gpui::{App, Task};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::time::Duration;

const MAX_BYTES: u64 = 16 * 1024 * 1024;
pub(crate) const FILE: &str = "computer-connections.json";
/// The file as it was before its first migration, kept once.
const BACKUP: &str = "computer-connections.before-routes.json";
/// A file that could not be read at all, kept before it is replaced.
const UNREADABLE: &str = "computer-connections.unreadable.json";
/// Each computer's open chat as last seen, so it reads offline after a restart.
const TRANSCRIPTS: &str = "computer-transcripts";
pub(crate) const CACHED_ENTRIES: usize = 200;
const MAX_TRANSCRIPT_BYTES: u64 = 4 * 1024 * 1024;
/// A chat is cached once it has been still this long, not on every frame.
pub(crate) const TRANSCRIPT_SETTLE: Duration = Duration::from_secs(2);

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum SavedRecipe {
    Paired {
        link: String,
    },
    Account {
        subject: String,
        environment: String,
        label: String,
        controller: String,
    },
    /// The engine in a WSL distribution on this computer. Older builds keep
    /// such an entry as one they cannot read.
    Wsl {
        distro: String,
    },
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Snapshot {
    pub(crate) device: Option<String>,
    pub(crate) spaces: Vec<zuse_protocol::Space>,
    pub(crate) chats: Vec<zuse_protocol::Chat>,
    /// The window's chat in front when it was on this computer, else none.
    /// Builds before the one chat area read it as the computer's selection;
    /// this build reads the window's `front` instead and ignores it.
    pub(crate) selected: Option<String>,
    /// The devices it knew, so an offline computer's rows keep their names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) devices: Vec<zuse_protocol::Device>,
    /// When this was last live, for a computer that was offline when saved.
    /// Absent for one that was connected: it was live until the file was
    /// written (see [`Registry::saved_at`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) seen_at: Option<chrono::DateTime<chrono::Utc>>,
}
impl SavedRecipe {
    /// The key a computer reached only this way was saved under.
    pub(crate) fn key(&self) -> String {
        match self {
            Self::Paired { link } => zuse_remote::PairedTarget::parse_link(link).map_or_else(
                |_| format!("paired-link:{:x}", Sha256::digest(link.as_bytes())),
                |target| {
                    format!(
                        "paired:{}:{}",
                        target.origin(),
                        target.invitation().id.as_str()
                    )
                },
            ),
            Self::Account {
                subject,
                environment,
                ..
            } => format!("account:{subject}:{environment}"),
            Self::Wsl { distro } => RouteTarget::Wsl(distro.clone()).key(),
        }
    }

    /// Paired links first, the account route last.
    fn rank(&self) -> u8 {
        match self {
            Self::Paired { .. } | Self::Wsl { .. } => 0,
            Self::Account { .. } => 1,
        }
    }

    /// An account route's environment is its computer's device id.
    fn device(&self) -> Option<&str> {
        match self {
            Self::Account { environment, .. } => Some(environment),
            Self::Paired { .. } | Self::Wsl { .. } => None,
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct SavedComputer {
    pub(crate) key: String,
    pub(crate) label: String,
    /// The first route, for builds that predate [`Self::routes`].
    pub(crate) recipe: SavedRecipe,
    pub(crate) snapshot: Snapshot,
    /// Every route, in the order they are tried. Empty in files written
    /// before routes: [`migrate`] fills it from `recipe`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) routes: Vec<SavedRecipe>,
    /// Keys this computer was saved under before entries for it merged, so
    /// chats saved with them still find it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) aliases: Vec<String>,
}

impl SavedComputer {
    /// Its device id: the snapshot's, else its account route's environment.
    pub(crate) fn device(&self) -> Option<&str> {
        self.snapshot
            .device
            .as_deref()
            .or_else(|| self.routes().iter().find_map(SavedRecipe::device))
    }

    /// Its routes in order; an entry from before routes has its one recipe.
    pub(crate) fn routes(&self) -> &[SavedRecipe] {
        if self.routes.is_empty() {
            std::slice::from_ref(&self.recipe)
        } else {
            &self.routes
        }
    }
}
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Saved {
    pub(crate) version: u32,
    /// The other computer in front, for builds that predate [`Self::front`].
    pub(crate) active: Option<String>,
    pub(crate) computers: Vec<SavedComputer>,
    /// The chat in front and its computer. Absent from files older builds
    /// wrote; [`Computers::load`] then reads it from `active`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) front: Option<ChatRef>,
    /// Entries this build cannot read, written back as they were.
    #[serde(skip)]
    pub(crate) unknown: Vec<serde_json::Value>,
}

/// The file as written: entries this build cannot read stay raw.
#[derive(Serialize, Deserialize)]
struct Written {
    version: u32,
    active: Option<String>,
    computers: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    front: Option<ChatRef>,
}

impl Saved {
    fn from_written(written: Written) -> Self {
        let mut saved = Saved {
            version: written.version,
            active: written.active,
            front: written.front,
            ..Default::default()
        };
        for value in written.computers {
            match serde_json::from_value::<SavedComputer>(value.clone()) {
                Ok(computer) if computer.readable() => saved.computers.push(computer),
                _ => saved.unknown.push(value),
            }
        }
        saved
    }

    pub(crate) fn to_bytes(&self) -> Option<Vec<u8>> {
        let mut computers = self
            .computers
            .iter()
            .map(serde_json::to_value)
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        computers.extend(self.unknown.iter().cloned());
        serde_json::to_vec(&Written {
            version: self.version,
            active: self.active.clone(),
            computers,
            front: self.front.clone(),
        })
        .ok()
    }
}

impl SavedComputer {
    /// Its keys and every paired link parse.
    fn readable(&self) -> bool {
        self.key.len() <= 1024
            && self.label.len() <= 1024
            && std::iter::once(&self.recipe)
                .chain(&self.routes)
                .all(|recipe| match recipe {
                    SavedRecipe::Paired { link } => {
                        zuse_remote::PairedTarget::parse_link(link).is_ok()
                    }
                    SavedRecipe::Account { .. } => true,
                    SavedRecipe::Wsl { distro } => zuse_wsl::valid_name(distro),
                })
    }
}

/// What [`migrate`] changed beyond the file itself.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Migration {
    /// Old key, and the key of the computer it merged into.
    pub(crate) aliases: Vec<(String, String)>,
    /// Cached transcripts to move: from the merged entry's key to the kept one.
    pub(crate) transcripts: Vec<(String, String)>,
    pub(crate) changed: bool,
}

/// Bring saved computers to the current format: every entry lists its
/// routes, and entries that are the same computer (same device id) become
/// one computer with all their routes (paired links first, the account
/// route last). The first entry's key stays the computer's key; the others
/// become its aliases, and the chat in front follows. The fresher snapshot
/// is kept with its cached transcript. Entries without a known device id
/// stay as they are.
pub(crate) fn migrate(saved: &mut Saved) -> Migration {
    let mut migration = Migration::default();
    for computer in &mut saved.computers {
        if computer.routes.is_empty() {
            computer.routes = vec![computer.recipe.clone()];
            migration.changed = true;
        }
    }
    let mut kept: Vec<SavedComputer> = Vec::new();
    for computer in std::mem::take(&mut saved.computers) {
        let same = computer
            .device()
            .and_then(|device| kept.iter().position(|kept| kept.device() == Some(device)));
        let Some(index) = same else {
            kept.push(computer);
            continue;
        };
        migration.changed = true;
        let into = &mut kept[index];
        for route in computer.routes {
            if !into.routes.iter().any(|known| known.key() == route.key()) {
                into.routes.push(route);
            }
        }
        into.routes.sort_by_key(SavedRecipe::rank);
        into.recipe = into.routes[0].clone();
        for alias in std::iter::once(computer.key.clone()).chain(computer.aliases) {
            if alias != into.key && !into.aliases.contains(&alias) {
                migration.aliases.push((alias.clone(), into.key.clone()));
                into.aliases.push(alias);
            }
        }
        let device = into
            .snapshot
            .device
            .clone()
            .or_else(|| computer.snapshot.device.clone());
        if fresher(&computer.snapshot, &into.snapshot) {
            migration
                .transcripts
                .push((computer.key.clone(), into.key.clone()));
            into.snapshot = computer.snapshot;
        }
        into.snapshot.device = device;
    }
    saved.computers = kept;
    // A key a computer is also known by (merged now or before) points at it.
    let computers = &saved.computers;
    let canonical = |key: &str| {
        computers
            .iter()
            .find(|computer| computer.aliases.iter().any(|alias| alias == key))
            .map(|computer| computer.key.clone())
    };
    if let Some(key) = saved.active.as_deref().and_then(canonical) {
        saved.active = Some(key);
    }
    if let Some(front) = &mut saved.front
        && let Some(key) = canonical(&front.computer)
    {
        front.computer = key;
    }
    migration
}

/// Whether snapshot `a` was live more recently than `b`. One saved while
/// connected (no `seen_at`) was live until the file was written.
fn fresher(a: &Snapshot, b: &Snapshot) -> bool {
    match (a.seen_at, b.seen_at) {
        (None, Some(_)) => true,
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// Rename keys saved as `chat@alias` to `chat@key` in a map keyed by
/// [`ChatRef::storage_key`], merging lists that meet. Returns whether any moved.
pub(crate) fn rename_chat_keys(
    map: &mut std::collections::HashMap<String, Vec<String>>,
    aliases: &[(String, String)],
) -> bool {
    let mut moved = false;
    for (alias, key) in aliases {
        let suffix = format!("@{alias}");
        let old: Vec<String> = map
            .keys()
            .filter(|stored| stored.ends_with(&suffix))
            .cloned()
            .collect();
        for stored in old {
            let Some(values) = map.remove(&stored) else {
                continue;
            };
            let chat = &stored[..stored.len() - suffix.len()];
            let target = map
                .entry(ChatRef::new(key.clone(), chat).storage_key())
                .or_default();
            for value in values {
                if !target.contains(&value) {
                    target.push(value);
                }
            }
            moved = true;
        }
    }
    moved
}

impl Saved {
    /// The chat in front: as saved, else the selected chat of the computer
    /// an older build saved in front.
    pub(crate) fn front(&self) -> Option<ChatRef> {
        self.front.clone().or_else(|| {
            let key = self.active.as_ref()?;
            let computer = self
                .computers
                .iter()
                .find(|computer| &computer.key == key)?;
            Some(ChatRef::new(
                key.clone(),
                computer.snapshot.selected.clone()?,
            ))
        })
    }
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CachedChat {
    pub(crate) chat: String,
    pub(crate) entries: Vec<zuse_doc::SessionMessageEntry>,
}
/// The owner's saved-computer bookkeeping. The tasks are spawned by the root
/// shell, which drives restoring, saving and the account catalog.
#[derive(Default)]
pub(crate) struct Registry {
    pub(crate) loaded: bool,
    /// Saved computers not reconnected yet (their recipe cannot be used yet).
    pub(crate) pending: Vec<SavedComputer>,
    /// The window's chat in front when saved, with its computer, until it is
    /// restored. Read from `active` and that computer's snapshot in files
    /// older builds wrote.
    pub(crate) front: Option<ChatRef>,
    /// When the saved file was last written: computers connected then were
    /// live at least until this moment.
    pub(crate) saved_at: Option<chrono::DateTime<chrono::Utc>>,
    pub(crate) digest: Option<[u8; 32]>,
    pub(crate) data: Option<Vec<u8>>,
    pub(crate) removing: std::collections::HashMap<String, Task<()>>,
    pub(crate) pending_snapshot: Option<Task<()>>,
    pub(crate) snapshot_dirty: bool,
    pub(crate) last_front: Option<ChatRef>,
    pub(crate) save: Option<Task<()>>,
    pub(crate) catalog: Option<Task<()>>,
    /// The chat and revision each computer last queued for its cache.
    pub(crate) cached_chats: std::collections::HashMap<String, (String, u64)>,
    pub(crate) chat_saves: std::collections::HashMap<String, Task<()>>,
    /// Saved entries this build cannot read, kept as they were.
    pub(crate) unknown: Vec<serde_json::Value>,
    /// Old keys that merged into another computer when the file was migrated,
    /// for the root shell to carry over in its own saved state.
    pub(crate) migrated_aliases: Vec<(String, String)>,
}

fn read(root: &Path) -> anyhow::Result<Saved> {
    use std::io::Read;
    let path = root.join(FILE);
    let metadata = match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Saved::default()),
        value => value?,
    };
    anyhow::ensure!(
        metadata.is_file() && metadata.len() <= MAX_BYTES,
        "Invalid saved computer registry"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        anyhow::ensure!(
            metadata.permissions().mode() & 0o077 == 0,
            "Saved computer registry must be private"
        );
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    anyhow::ensure!(
        bytes.len() as u64 <= MAX_BYTES,
        "Saved computer registry is too large"
    );
    let written: Written = serde_json::from_slice(&bytes)?;
    anyhow::ensure!(
        written.version == 1 && written.computers.len() <= 64,
        "Invalid saved computer registry"
    );
    Ok(Saved::from_written(written))
}
/// Read the saved file, bring it to the current format and, when that
/// changed it, keep a one-time backup of the old file and write the new one.
fn read_current(root: &Path) -> anyhow::Result<(Saved, Migration)> {
    let mut saved = match read(root) {
        Ok(saved) => saved,
        Err(error) => {
            // Keep what could not be read before anything replaces it.
            let path = root.join(FILE);
            let kept = root.join(UNREADABLE);
            if path.exists()
                && !kept.exists()
                && let Ok(bytes) = std::fs::read(&path)
            {
                let _ = write_private(root, UNREADABLE, &bytes);
            }
            return Err(error);
        }
    };
    let migration = migrate(&mut saved);
    if migration.changed {
        if !root.join(BACKUP).exists() {
            let old = std::fs::read(root.join(FILE))?;
            write_private(root, BACKUP, &old)?;
        }
        for (from, to) in &migration.transcripts {
            let directory = root.join(TRANSCRIPTS);
            let source = directory.join(transcript_name(from));
            if source.exists() {
                std::fs::rename(&source, directory.join(transcript_name(to)))?;
            }
        }
        if let Some(bytes) = saved.to_bytes() {
            write(root, &bytes)?;
        }
    }
    Ok((saved, migration))
}
pub(crate) fn write(root: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    anyhow::ensure!(
        bytes.len() as u64 <= MAX_BYTES,
        "Saved computer registry is too large"
    );
    Ok(write_private(root, FILE, bytes)?)
}
fn transcript_name(key: &str) -> String {
    format!("{:x}.json", Sha256::digest(key.as_bytes()))
}
pub(crate) fn read_transcript(root: &Path, key: &str) -> Option<CachedChat> {
    let path = root.join(TRANSCRIPTS).join(transcript_name(key));
    let metadata = std::fs::symlink_metadata(&path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_TRANSCRIPT_BYTES {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return None;
        }
    }
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}
pub(crate) fn write_transcript(root: &Path, key: &str, cached: &CachedChat) -> anyhow::Result<()> {
    let bytes = serde_json::to_vec(cached)?;
    anyhow::ensure!(
        bytes.len() as u64 <= MAX_TRANSCRIPT_BYTES,
        "Cached chat is too large"
    );
    Ok(write_private(
        &root.join(TRANSCRIPTS),
        &transcript_name(key),
        &bytes,
    )?)
}
pub(crate) fn remove_transcript(root: &Path, key: &str) {
    let _ = std::fs::remove_file(root.join(TRANSCRIPTS).join(transcript_name(key)));
}
pub(crate) fn write_private(root: &Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(root)?;
    let mut temporary = tempfile::NamedTempFile::new_in(root)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temporary
            .as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    temporary.persist(root.join(name))?;
    Ok(())
}

impl ComputerConnection {
    /// What the sidebar shows for this computer while it is offline.
    /// `front` is the window's chat in front.
    pub(crate) fn snapshot(&self, front: Option<&ChatRef>, cx: &App) -> Snapshot {
        let state = self.client.read(cx);
        Snapshot {
            device: state.local_device_id.clone(),
            spaces: state.spaces.clone(),
            chats: state.chats.clone(),
            selected: front
                .filter(|front| front.computer == self.key)
                .map(|front| front.chat.clone()),
            devices: state.devices.clone(),
            seen_at: match super::Freshness::of(state) {
                super::Freshness::Live => None,
                super::Freshness::Cached { as_of } => as_of,
            },
        }
    }
}

impl Computers {
    /// Read the saved computers once. They wait in `pending` until reconnected.
    pub(crate) fn load(&mut self, root: &Path) -> anyhow::Result<()> {
        if self.saved.loaded {
            return Ok(());
        }
        self.saved.loaded = true;
        self.saved.snapshot_dirty = true;
        let (saved, migration) = read_current(root)?;
        self.saved.migrated_aliases = migration.aliases;
        self.saved.saved_at = std::fs::metadata(root.join(FILE))
            .and_then(|metadata| metadata.modified())
            .ok()
            .map(chrono::DateTime::<chrono::Utc>::from);
        self.saved.front = saved.front();
        self.saved.pending = saved.computers;
        self.saved.unknown = saved.unknown;
        Ok(())
    }

    /// The saved file's bytes: every computer not yet reconnected, then each
    /// connected one with its snapshot. A computer that lost its connection keeps
    /// its snapshot; only [`Self::forget`] or an account removal drops it. `None`
    /// when there are too many to save. `front` is the window's chat in front.
    pub(crate) fn build_saved(&self, front: Option<ChatRef>, cx: &App) -> Option<Saved> {
        let mut computers = self.saved.pending.clone();
        for remote in &self.remote {
            if remote.removed {
                continue;
            }
            let snapshot = remote.snapshot(front.as_ref(), cx);
            // New invalid invitations never become a launch target.
            // A WSL distribution is a choice in Settings, kept whether or not
            // it has answered yet.
            let Recipe::Routes(routes) = &remote.recipe else {
                continue;
            };
            if snapshot.device.is_none() && routes.wsl().is_none() {
                continue;
            }
            let routes: Vec<SavedRecipe> = routes
                .routes
                .iter()
                .filter_map(|route| match route {
                    RouteTarget::Paired(target) => target
                        .export_link()
                        .ok()
                        .map(|link| SavedRecipe::Paired { link }),
                    RouteTarget::Wsl(distro) => Some(SavedRecipe::Wsl {
                        distro: distro.clone(),
                    }),
                    RouteTarget::Account(target) => {
                        let controller =
                            if self.local.client.read(cx).is_controller(&target.controller) {
                                super::LOCAL.into()
                            } else {
                                self.remote
                                    .iter()
                                    .find(|other| {
                                        other.client.read(cx).is_controller(&target.controller)
                                    })?
                                    .key
                                    .clone()
                            };
                        Some(SavedRecipe::Account {
                            subject: target.subject.clone(),
                            environment: target.environment.clone(),
                            label: target.label.clone(),
                            controller,
                        })
                    }
                })
                .collect();
            let mut routes = routes;
            for route in &remote.saved_routes {
                if !routes.iter().any(|known| known.key() == route.key()) {
                    routes.push(route.clone());
                }
            }
            routes.sort_by_key(SavedRecipe::rank);
            let Some(recipe) = routes.first().cloned() else {
                continue;
            };
            computers.push(SavedComputer {
                key: remote.key.clone(),
                label: remote.label.clone(),
                recipe,
                snapshot,
                routes,
                aliases: remote.aliases.clone(),
            });
        }
        if computers.len() + self.saved.unknown.len() > 64 {
            return None;
        }
        Some(Saved {
            version: 1,
            // Builds before `front` read the computer in front from here.
            active: front
                .as_ref()
                .filter(|front| !front.is_local())
                .map(|front| front.computer.clone()),
            computers,
            front,
            unknown: self.saved.unknown.clone(),
        })
    }

    pub(crate) fn encode(&self, front: Option<ChatRef>, cx: &App) -> Option<Vec<u8>> {
        self.build_saved(front, cx)?.to_bytes()
    }

    /// What a saved computer shows until it reconnects: its snapshot, as of
    /// when it was last live.
    pub(crate) fn cached_as_of(
        &self,
        snapshot: &Snapshot,
    ) -> Option<chrono::DateTime<chrono::Utc>> {
        snapshot.seen_at.or(self.saved.saved_at)
    }

    /// Explicitly remove the other computer with this key: its connection, its
    /// saved snapshot and its cached chat all go.
    pub(crate) fn forget(&mut self, key: &str, root: &Path) {
        self.retain(|remote| remote.key != key);
        self.saved.cached_chats.remove(key);
        self.saved.chat_saves.remove(key);
        remove_transcript(root, key);
        self.saved.pending.retain(|computer| computer.key != key);
    }

    /// Drop saved, not yet reconnected computers of this account environment.
    /// A computer with other routes keeps them; one with only that route goes.
    pub(crate) fn forget_pending_account(&mut self, environment: &str, subject: &str) {
        let account = |recipe: &SavedRecipe| matches!(recipe, SavedRecipe::Account { environment: id, subject: account, .. } if id == environment && account == subject);
        for computer in &mut self.saved.pending {
            if computer.routes.iter().any(account) && computer.routes.len() > 1 {
                computer.routes.retain(|route| !account(route));
                computer.recipe = computer.routes[0].clone();
            }
        }
        self.saved
            .pending
            .retain(|computer| !computer.routes().iter().all(account));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_saved_format_is_unchanged() {
        let saved = r#"{"version":1,"active":"account:s:e","computers":[{"key":"account:s:e","label":"Desk","recipe":{"kind":"account","subject":"s","environment":"e","label":"Desk","controller":"local"},"snapshot":{"device":"d","spaces":[],"chats":[],"selected":null}}]}"#;
        let parsed: Saved = serde_json::from_str(saved).unwrap();
        assert_eq!(serde_json::to_string(&parsed).unwrap(), saved);
    }

    /// A distribution is saved by name, and one whose name could pass for an
    /// option to `wsl.exe` is never started.
    #[test]
    fn a_wsl_computer_is_saved_by_its_distribution() {
        let recipe = SavedRecipe::Wsl {
            distro: "Ubuntu-24.04".into(),
        };
        let saved = serde_json::to_string(&recipe).unwrap();
        assert_eq!(saved, r#"{"kind":"wsl","distro":"Ubuntu-24.04"}"#);
        assert_eq!(recipe.key(), "wsl:Ubuntu-24.04");
        let entry = |distro: &str| -> SavedComputer {
            serde_json::from_value(serde_json::json!({
                "key": "wsl:x", "label": "WSL",
                "recipe": {"kind": "wsl", "distro": distro},
                "routes": [{"kind": "wsl", "distro": distro}],
                "snapshot": {"device": null, "spaces": [], "chats": [], "selected": null}
            }))
            .unwrap()
        };
        assert!(entry("Ubuntu").readable());
        assert!(!entry("--shutdown").readable());
    }

    /// A computer offline at launch keeps its device names: they are saved
    /// with its snapshot, so its rows never read "Unknown device".
    #[test]
    fn a_snapshot_keeps_its_device_names() {
        let saved = r#"{"version":1,"active":null,"computers":[{"key":"account:s:e","label":"Studio","recipe":{"kind":"account","subject":"s","environment":"e","label":"Studio","controller":"local"},"snapshot":{"device":"d","spaces":[],"chats":[],"selected":null,"devices":[{"id":"d","name":"Studio","platform":"macos","lastSeenAt":null}]}}]}"#;
        let parsed: Saved = serde_json::from_str(saved).unwrap();
        let snapshot = &parsed.computers[0].snapshot;
        assert_eq!(snapshot.devices.len(), 1);
        assert_eq!(snapshot.devices[0].name, "Studio");
        let again: Saved = serde_json::from_str(&serde_json::to_string(&parsed).unwrap()).unwrap();
        assert_eq!(again.computers[0].snapshot.devices[0].id, "d");
    }

    /// Files written before chats carried a computer id still say which chat
    /// was in front; new files keep `active` for builds that cannot read
    /// `front`.
    #[test]
    fn the_chat_in_front_reads_from_files_without_a_computer_id() {
        let old = r#"{"version":1,"active":"account:s:e","computers":[{"key":"account:s:e","label":"Desk","recipe":{"kind":"account","subject":"s","environment":"e","label":"Desk","controller":"local"},"snapshot":{"device":"d","spaces":[],"chats":[],"selected":"chat-1"}}]}"#;
        let parsed: Saved = serde_json::from_str(old).unwrap();
        assert_eq!(parsed.front, None);
        assert_eq!(
            parsed.front(),
            Some(ChatRef::new("account:s:e", "chat-1")),
            "the computer saved in front, at the chat it had selected"
        );
        let none = r#"{"version":1,"active":null,"computers":[]}"#;
        assert_eq!(serde_json::from_str::<Saved>(none).unwrap().front(), None);

        let mut saved: Saved = serde_json::from_str(old).unwrap();
        saved.front = Some(ChatRef::local("here"));
        let written = serde_json::to_string(&saved).unwrap();
        assert!(written.contains(r#""front":"here""#), "{written}");
        let reread: Saved = serde_json::from_str(&written).unwrap();
        assert_eq!(reread.front(), Some(ChatRef::local("here")));
        assert_eq!(reread.active.as_deref(), Some("account:s:e"));
    }

    #[test]
    fn private_registry_round_trips_and_rejects_corrupt_or_shared_files() {
        let root = tempfile::tempdir().unwrap();
        let authority = zuse_remote::authority::Authority::open(root.path()).unwrap();
        let (_, invitation) = authority.create("Saved computer").unwrap();
        let target = zuse_remote::PairedTarget::new("http://127.0.0.1:1234", invitation).unwrap();
        let saved = Saved {
            version: 1,
            front: None,
            active: Some("paired".into()),
            computers: vec![SavedComputer {
                key: "paired".into(),
                label: "MacBook".into(),
                recipe: SavedRecipe::Paired {
                    link: target.export_link().unwrap(),
                },
                snapshot: Snapshot::default(),
                routes: vec![],
                aliases: vec![],
            }],
            unknown: vec![],
        };
        write(root.path(), &serde_json::to_vec(&saved).unwrap()).unwrap();
        let restored = read(root.path()).unwrap();
        assert_eq!(restored.computers[0].label, "MacBook");
        assert_eq!(restored.active.as_deref(), Some("paired"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file = root.path().join(FILE);
            assert_eq!(
                std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
                0o600
            );
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(read(root.path()).is_err());
        }
        std::fs::write(root.path().join(FILE), "invalid").unwrap();
        assert!(read(root.path()).is_err());
    }

    fn link(root: &Path, origin: &str) -> String {
        let authority = zuse_remote::authority::Authority::open(root).unwrap();
        let (_, invitation) = authority.create("Saved computer").unwrap();
        zuse_remote::PairedTarget::new(origin, invitation)
            .unwrap()
            .export_link()
            .unwrap()
    }

    /// A file written before routes, with entries as raw JSON.
    fn old_file(root: &Path, active: &str, front: Option<&str>, computers: &[serde_json::Value]) {
        let mut file = serde_json::json!({"version": 1, "active": active, "computers": computers});
        if let Some(front) = front {
            file["front"] = serde_json::from_str(front).unwrap();
        }
        let bytes = serde_json::to_vec(&file).unwrap();
        write(root, &bytes).unwrap();
    }

    fn paired_entry(
        key: &str,
        link: &str,
        device: Option<&str>,
        seen: Option<&str>,
    ) -> serde_json::Value {
        let mut entry = serde_json::json!({"key": key, "label": "Desk", "recipe": {"kind": "paired", "link": link}, "snapshot": {"device": device, "spaces": [], "chats": [], "selected": "chat-p"}});
        if let Some(seen) = seen {
            entry["snapshot"]["seenAt"] = seen.into();
        }
        entry
    }

    fn account_entry(
        key: &str,
        environment: &str,
        device: Option<&str>,
        seen: Option<&str>,
    ) -> serde_json::Value {
        let mut entry = serde_json::json!({"key": key, "label": "Desk", "recipe": {"kind": "account", "subject": "s", "environment": environment, "label": "Desk", "controller": "local"}, "snapshot": {"device": device, "spaces": [], "chats": [], "selected": "chat-a"}});
        if let Some(seen) = seen {
            entry["snapshot"]["seenAt"] = seen.into();
        }
        entry
    }

    #[test]
    fn an_old_file_with_only_paired_links_gains_routes_and_keeps_a_backup() {
        let root = tempfile::tempdir().unwrap();
        let link = link(root.path(), "http://127.0.0.1:1");
        old_file(
            root.path(),
            "p",
            None,
            &[paired_entry("p", &link, Some("desk"), None)],
        );
        let before = std::fs::read(root.path().join(FILE)).unwrap();

        let (saved, migration) = read_current(root.path()).unwrap();
        assert!(migration.changed);
        assert!(migration.aliases.is_empty());
        assert_eq!(saved.computers.len(), 1);
        assert_eq!(saved.computers[0].key, "p");
        assert_eq!(saved.computers[0].routes.len(), 1);
        assert_eq!(
            std::fs::read(root.path().join(BACKUP)).unwrap(),
            before,
            "the old file is kept once"
        );
        // Written in the new format; a second load changes nothing more.
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(root.path().join(FILE)).unwrap()).unwrap();
        assert_eq!(written["computers"][0]["routes"][0]["kind"], "paired");
        assert_eq!(
            written["computers"][0]["recipe"]["kind"], "paired",
            "older builds still read it"
        );
        let (_, again) = read_current(root.path()).unwrap();
        assert!(!again.changed);
        assert_eq!(std::fs::read(root.path().join(BACKUP)).unwrap(), before);
    }

    #[test]
    fn an_old_file_with_only_an_account_computer_gains_its_route() {
        let root = tempfile::tempdir().unwrap();
        old_file(
            root.path(),
            "account:s:e",
            None,
            &[account_entry("account:s:e", "e", Some("e"), None)],
        );
        let (saved, migration) = read_current(root.path()).unwrap();
        assert!(migration.changed);
        assert_eq!(saved.computers.len(), 1);
        assert_eq!(saved.computers[0].key, "account:s:e");
        assert!(matches!(
            saved.computers[0].routes[..],
            [SavedRecipe::Account { .. }]
        ));
        assert_eq!(saved.active.as_deref(), Some("account:s:e"));
    }

    #[test]
    fn a_paired_link_and_an_account_entry_for_one_device_merge_into_one_computer() {
        let root = tempfile::tempdir().unwrap();
        let link = link(root.path(), "http://127.0.0.1:1");
        // Saved in account-first order; the account entry was live more recently.
        old_file(
            root.path(),
            "account:s:desk",
            Some(r#"{"computer":"account:s:desk","chat":"chat-a"}"#),
            &[
                account_entry("account:s:desk", "desk", None, Some("2026-12-08T10:00:00Z")),
                paired_entry("p", &link, Some("desk"), Some("2026-12-01T10:00:00Z")),
                account_entry("account:s:other", "other", Some("other"), None),
            ],
        );
        // Each entry cached its chat.
        let cached = |chat: &str| CachedChat {
            chat: chat.into(),
            entries: vec![],
        };
        write_transcript(root.path(), "account:s:desk", &cached("chat-a")).unwrap();
        write_transcript(root.path(), "p", &cached("chat-p")).unwrap();

        let (saved, migration) = read_current(root.path()).unwrap();
        let keys: Vec<_> = saved.computers.iter().map(|c| c.key.as_str()).collect();
        assert_eq!(
            keys,
            ["account:s:desk", "account:s:other"],
            "one computer per device"
        );
        let desk = &saved.computers[0];
        assert!(
            matches!(
                desk.routes[..],
                [SavedRecipe::Paired { .. }, SavedRecipe::Account { .. }]
            ),
            "the paired link first, the account route last"
        );
        assert!(matches!(desk.recipe, SavedRecipe::Paired { .. }));
        assert_eq!(desk.aliases, ["p"]);
        assert_eq!(
            desk.snapshot.selected.as_deref(),
            Some("chat-a"),
            "the fresher snapshot"
        );
        assert_eq!(desk.snapshot.device.as_deref(), Some("desk"));
        assert_eq!(
            migration.aliases,
            [("p".to_owned(), "account:s:desk".to_owned())]
        );
        assert_eq!(
            saved.front(),
            Some(ChatRef::new("account:s:desk", "chat-a"))
        );
        assert_eq!(
            read_transcript(root.path(), "account:s:desk").unwrap().chat,
            "chat-a",
            "the kept snapshot keeps its cached chat"
        );

        // The front chat follows a merged key too.
        let mut moved = Saved {
            version: 1,
            active: Some("p".into()),
            front: Some(ChatRef::new("p", "chat-p")),
            computers: saved.computers.clone(),
            unknown: vec![],
        };
        moved.computers.push(SavedComputer {
            key: "p".into(),
            ..saved.computers[0].clone()
        });
        moved.computers[1].aliases.clear();
        migrate(&mut moved);
        assert_eq!(moved.front, Some(ChatRef::new("account:s:desk", "chat-p")));
        assert_eq!(moved.active.as_deref(), Some("account:s:desk"));
    }

    #[test]
    fn unreadable_entries_are_kept_untouched_and_the_rest_still_loads() {
        let root = tempfile::tempdir().unwrap();
        let link = link(root.path(), "http://127.0.0.1:1");
        let future = serde_json::json!({"key": "x", "label": "Later", "recipe": {"kind": "somethingNew", "where": "?"}, "snapshot": {"device": null, "spaces": [], "chats": [], "selected": null}});
        let broken = paired_entry("broken", "not a link", Some("b"), None);
        old_file(
            root.path(),
            "p",
            None,
            &[
                future.clone(),
                paired_entry("p", &link, None, None),
                broken.clone(),
            ],
        );
        let (saved, _) = read_current(root.path()).unwrap();
        assert_eq!(saved.computers.len(), 1);
        assert_eq!(saved.computers[0].key, "p");
        assert_eq!(saved.unknown, [future.clone(), broken.clone()]);
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(root.path().join(FILE)).unwrap()).unwrap();
        let kept = written["computers"].as_array().unwrap();
        assert!(
            kept.contains(&future) && kept.contains(&broken),
            "written back as they were"
        );

        // A file that is not JSON at all still fails to load, and is kept
        // aside before anything replaces it.
        std::fs::write(root.path().join(FILE), "garbled").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                root.path().join(FILE),
                std::fs::Permissions::from_mode(0o600),
            )
            .unwrap();
        }
        assert!(read_current(root.path()).is_err());
        assert_eq!(
            std::fs::read(root.path().join(UNREADABLE)).unwrap(),
            b"garbled"
        );
    }

    #[test]
    fn closed_tabs_saved_under_a_merged_key_move_to_the_computer() {
        let mut closed = std::collections::HashMap::from([
            ("root@p".to_owned(), vec!["a".to_owned()]),
            ("root@account:s:desk".to_owned(), vec!["b".to_owned()]),
            ("here".to_owned(), vec!["c".to_owned()]),
        ]);
        let aliases = [("p".to_owned(), "account:s:desk".to_owned())];
        assert!(rename_chat_keys(&mut closed, &aliases));
        assert_eq!(closed.len(), 2);
        assert_eq!(closed["root@account:s:desk"], ["b", "a"]);
        assert_eq!(closed["here"], ["c"]);
        assert!(!rename_chat_keys(&mut closed, &aliases));
    }
}
