//! The workspace on screen, and what each workspace looked like last.
//!
//! Every workspace this computer has shown keeps one [`Snapshot`]: the rows
//! its sidebar and Interns list are drawn from. A switch paints the target's
//! snapshot in the same frame, before the engine or the network answers, and
//! the live lists replace it row for row as they arrive. Snapshots are kept
//! in memory and on disk (private to the user), so a restart shows the
//! workspace the same way. They are presentation only: nothing is sent,
//! resumed or billed from one.
//!
//! See `internal-docs/foundation/workspace-switching.md`.
use super::cloud_account::Announcement;
use super::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use tokio::sync::oneshot;
use zuse_protocol::interns::{Intern, InternSnapshot};

const DIRECTORY: &str = "workspace-snapshots";
const MAX_BYTES: u64 = 16 * 1024 * 1024;
/// How often a changing workspace is saved. A switch saves it at once.
const SAVE_EVERY: std::time::Duration = std::time::Duration::from_secs(5);

/// An account's workspace; no organization is its legacy personal one.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct WorkspaceKey {
    user: String,
    organization: Option<String>,
}

impl WorkspaceKey {
    fn account_directory(root: &Path, user: &str) -> PathBuf {
        root.join(DIRECTORY)
            .join(format!("{:x}", Sha256::digest(user.as_bytes())))
    }
    fn file_name(&self) -> String {
        let name = workspace_name(self.organization.as_deref());
        format!("{:x}.json", Sha256::digest(name.as_bytes()))
    }
}

/// What a workspace's files on this computer are named after.
pub(crate) fn workspace_name(organization: Option<&str>) -> String {
    match organization {
        Some(organization) => format!("organization:{organization}"),
        None => "personal".into(),
    }
}

/// What the sidebar and main views show for one workspace.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct Snapshot {
    device: Option<String>,
    scope: Option<WorkspaceScope>,
    spaces: Vec<Space>,
    chats: Vec<Chat>,
    sessions: Vec<Session>,
    devices: Vec<Device>,
    sidebar: SidebarPreferencesState,
    interns: Vec<Intern>,
    /// Its Intern lists were complete once: an empty one means none.
    interns_seen: bool,
    cloud_intern_workspaces: HashMap<String, String>,
    cloud_intern_computers: HashMap<String, Value>,
    cloud_intern_snapshots: HashMap<String, InternSnapshot>,
    pub(super) cloud: Option<cloud_sidebar::SavedCatalog>,
    subscribed: Option<bool>,
}

#[derive(Serialize)]
struct Written<'a> {
    version: u32,
    workspace: &'a WorkspaceKey,
    snapshot: &'a Snapshot,
}
#[derive(Deserialize)]
struct Read {
    version: u32,
    workspace: WorkspaceKey,
    snapshot: Snapshot,
}

/// The foreground's workspace and every known workspace's last look.
#[derive(Default)]
pub(super) struct Foreground {
    /// The workspace whose rows are loaded. Only these rows are saved, and
    /// only under this key: `None` while an account change is landing.
    shown: Option<WorkspaceKey>,
    /// The first account status after launch was handled.
    adopted: bool,
    /// This workspace's Intern lists were complete before (now or in an
    /// earlier run): an empty list is what it looked like, not loading.
    interns_seen: bool,
    /// The foreground runtime is being replaced: the workspace is on screen
    /// from its snapshot and its engine connection is on its way.
    replacing: bool,
    /// Calls made meanwhile, waiting for that connection.
    waiters: Vec<oneshot::Sender<EngineHandle>>,
    known: HashMap<WorkspaceKey, Arc<Snapshot>>,
    written: HashMap<WorkspaceKey, [u8; 32]>,
    save: Option<Task<()>>,
    /// Bumped when an account's snapshots are forgotten, so a save or a
    /// load that was already running can't bring them back.
    epoch: Arc<std::sync::atomic::AtomicU64>,
}

fn read(path: &Path) -> Option<(WorkspaceKey, Snapshot)> {
    let metadata = std::fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_BYTES {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return None;
        }
    }
    let read: Read = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    (read.version == 1).then_some((read.workspace, read.snapshot))
}

fn encode(workspace: &WorkspaceKey, snapshot: &Snapshot) -> Option<Vec<u8>> {
    let mut snapshot = snapshot.clone();
    for record in snapshot.cloud_intern_snapshots.values_mut() {
        // The files page reads them again; the lists never show them.
        record.files.clear();
    }
    serde_json::to_vec(&Written {
        version: 1,
        workspace,
        snapshot: &snapshot,
    })
    .ok()
    .filter(|bytes| bytes.len() as u64 <= MAX_BYTES)
}

impl AppState {
    pub(super) fn workspace_key(&self) -> Option<WorkspaceKey> {
        Some(WorkspaceKey {
            user: self.cloud_user_id()?.to_owned(),
            organization: self.cloud_organization_id().map(str::to_owned),
        })
    }

    /// The foreground runtime is being replaced: the workspace shows from
    /// its snapshot, and its engine connection is on its way.
    pub(crate) fn replacing_foreground(&self) -> bool {
        self.foreground.replacing
    }

    /// Whether this workspace's Interns were listed before (now or in an
    /// earlier run), so its list is never "loading" again.
    pub(crate) fn interns_seen(&self) -> bool {
        self.foreground.interns_seen
    }

    /// This state's engine now, or as soon as the replacement under way
    /// attaches it. Ends without one when none is coming.
    pub(crate) fn engine_when_ready(&mut self) -> oneshot::Receiver<EngineHandle> {
        let (send, receive) = oneshot::channel();
        if let Some(engine) = self.engine.clone() {
            let _ = send.send(engine);
        } else if self.foreground.replacing {
            self.foreground.waiters.retain(|waiter| !waiter.is_closed());
            self.foreground.waiters.push(send);
        }
        receive
    }

    /// The replacement ended: `Some` attached, `None` failed.
    pub(super) fn foreground_replaced(&mut self, engine: Option<&EngineHandle>) {
        self.foreground.replacing = false;
        for waiter in self.foreground.waiters.drain(..) {
            if let Some(engine) = engine {
                let _ = waiter.send(engine.clone());
            }
        }
        // Rows from here on are this account's: a sign-in loads them fresh.
        if self.foreground.shown.is_none() && engine.is_some() {
            self.foreground.shown = self.workspace_key();
        }
    }

    /// The user picked another workspace: remember how this one looks, and
    /// have the whole app name the new one now. The engine is told after
    /// (`Shell::switch_workspace`); its status then says the same thing, so
    /// it replaces nothing a second time.
    pub(crate) fn follow_workspace(&mut self, status: Value, cx: &mut Context<Self>) {
        self.save_workspace(cx);
        self.foreground.shown = None;
        if self.apply_cloud_account(status) {
            cx.set_global(Announcement);
        }
    }

    /// Replace the foreground's data with the open workspace's snapshot, in
    /// one update: the next frame shows it. The engine attaches after.
    pub(crate) fn replace_foreground(&mut self, cx: &mut Context<Self>) {
        self.prepare_runtime_replacement(cx);
        self.foreground.replacing = true;
        self.foreground.interns_seen = false;
        self.show_snapshot(cx);
        cx.notify();
    }

    /// The account changed (called after every account status). At launch
    /// this is the workspace the app opened in: paint what it looked like.
    pub(super) fn account_reported(&mut self, cx: &mut Context<Self>) {
        if self.single_chat_only || !crate::computers::is_this_computer(cx.entity_id(), cx) {
            return;
        }
        // A status without `user` is not known yet, unlike a sign-out's null.
        if self
            .cloud_account()
            .is_none_or(|status| status.get("user").is_none())
        {
            return;
        }
        let user = self.cloud_user_id().map(str::to_owned);
        let gone: std::collections::HashSet<String> = self
            .foreground
            .known
            .keys()
            .filter(|key| Some(&key.user) != user.as_ref())
            .map(|key| key.user.clone())
            .collect();
        for user in gone {
            self.forget_account(&user, cx);
        }
        crate::composer::draft_disk::account_is(user.as_deref(), cx);
        if std::mem::replace(&mut self.foreground.adopted, true) || user.is_none() {
            return;
        }
        self.show_snapshot(cx);
        self.load_snapshots(cx);
    }

    /// Paint the open workspace from its snapshot. Lists that already
    /// arrived from the engine are newer and stay.
    fn show_snapshot(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.workspace_key() else {
            return;
        };
        self.foreground.shown = Some(key.clone());
        let known = self.foreground.known.get(&key).cloned().or_else(|| {
            let root = self.data_dir.as_deref()?;
            let path = WorkspaceKey::account_directory(root, &key.user).join(key.file_name());
            let (workspace, snapshot) = read(&path)?;
            (workspace == key).then(|| Arc::new(snapshot))
        });
        let Some(snapshot) = known else {
            return;
        };
        self.foreground.known.insert(key.clone(), snapshot.clone());
        self.foreground.interns_seen |= snapshot.interns_seen;
        if self.local_device_id.is_none() {
            self.local_device_id = snapshot.device.clone();
        }
        if self.workspace_scope.is_none() {
            self.workspace_scope = snapshot.scope;
        }
        if self.devices.is_empty() {
            self.devices = snapshot.devices.clone();
        }
        if !self.spaces_synced {
            self.spaces = snapshot.spaces.clone();
        }
        if !self.chats_synced {
            self.chats = snapshot.chats.clone();
        }
        if self.sessions.is_empty() {
            self.sessions = snapshot.sessions.clone();
        }
        if !self.attention_ready {
            self.sidebar_preferences = SidebarPreferencesState {
                // Counted per engine attachment: the next one starts over.
                revision: 0,
                ..snapshot.sidebar.clone()
            };
            self.refresh_attention_entries();
        }
        self.align_cloud_intern_scope();
        self.show_saved_cloud_interns();
        if self.interns_loaded.is_empty() {
            self.show_saved_interns(&snapshot, false);
        }
        zuse_viewport::intern_avatar::remember_interns(&self.interns);
        if let Some(subscribed) = snapshot.subscribed {
            self.apply_cloud_subscription(&(key.user, key.organization), Some(subscribed));
        }
        if let Some(cloud) = &snapshot.cloud {
            self.show_saved_cloud_sidebar(cloud, cx);
        }
        self.link_roots_revision = self.link_roots_revision.wrapping_add(1);
        cx.notify();
    }

    /// The open workspace's cloud Interns as they were last listed, until its
    /// list arrives.
    pub(super) fn show_saved_cloud_interns(&mut self) {
        let known = self.workspace_key();
        let known = known.and_then(|key| self.foreground.known.get(&key).cloned());
        let Some(snapshot) = known.filter(|_| !self.cloud_interns_listed) else {
            return;
        };
        self.cloud_intern_workspaces = snapshot.cloud_intern_workspaces.clone();
        self.cloud_intern_computers = snapshot.cloud_intern_computers.clone();
        self.cloud_intern_snapshots = snapshot.cloud_intern_snapshots.clone();
        self.show_saved_interns(&snapshot, true);
    }

    /// Add `snapshot`'s cloud Interns, or those on devices, to the list.
    fn show_saved_interns(&mut self, snapshot: &Snapshot, cloud: bool) {
        let mut interns = std::mem::take(&mut self.interns);
        for intern in &snapshot.interns {
            if snapshot.cloud_intern_workspaces.contains_key(&intern.id) == cloud
                && !interns.iter().any(|shown| shown.id == intern.id)
            {
                interns.push(intern.clone());
            }
        }
        self.order_interns(&mut interns);
        self.interns = interns;
    }

    fn snapshot(&self, cx: &App) -> Snapshot {
        Snapshot {
            device: self.local_device_id.clone(),
            scope: self.workspace_scope,
            spaces: self.spaces.clone(),
            chats: self.chats.clone(),
            sessions: self.sessions.clone(),
            devices: self.devices.clone(),
            sidebar: self.sidebar_preferences.clone(),
            interns: self.interns.clone(),
            interns_seen: self.foreground.interns_seen,
            cloud_intern_workspaces: self.cloud_intern_workspaces.clone(),
            cloud_intern_computers: self.cloud_intern_computers.clone(),
            cloud_intern_snapshots: self.cloud_intern_snapshots.clone(),
            cloud: self.saved_cloud_sidebar(cx),
            subscribed: match self.cloud_access() {
                CloudAccess::Subscribed => Some(true),
                CloudAccess::SignedIn => Some(false),
                _ => None,
            },
        }
    }

    /// Save the open workspace soon. Changes while a save waits go with it.
    pub(crate) fn save_workspace_soon(&mut self, cx: &mut Context<Self>) {
        if self.foreground.shown.is_none() || self.foreground.save.is_some() {
            return;
        }
        self.foreground.save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_EVERY).await;
            let _ = this.update(cx, |state, cx| {
                state.foreground.save = None;
                state.save_workspace(cx);
            });
        }));
    }

    /// Remember how the open workspace looks, and write it if it changed.
    fn save_workspace(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.foreground.shown.clone() else {
            return;
        };
        // Only rows this account's own runtime put there, all of them.
        if self.workspace_key().as_ref() != Some(&key)
            || self.workspace_content_revoked
            || !(self.chats_synced && self.spaces_synced)
        {
            return;
        }
        self.foreground.interns_seen |= self.intern_list_settled() || !self.interns.is_empty();
        let snapshot = Arc::new(self.snapshot(cx));
        self.foreground.known.insert(key.clone(), snapshot.clone());
        let Some(root) = self.data_dir.clone() else {
            return;
        };
        let written = self.foreground.written.get(&key).copied();
        let epoch = self.foreground.epoch.clone();
        let started = epoch.load(std::sync::atomic::Ordering::Acquire);
        let workspace = key.clone();
        let write = cx.background_executor().spawn(async move {
            let bytes = encode(&workspace, &snapshot)?;
            let digest: [u8; 32] = Sha256::digest(&bytes).into();
            if written == Some(digest)
                || epoch.load(std::sync::atomic::Ordering::Acquire) != started
            {
                return None;
            }
            let directory = WorkspaceKey::account_directory(&root, &workspace.user);
            match crate::computers::saved::write_private(&directory, &workspace.file_name(), &bytes)
            {
                Ok(()) => Some(digest),
                Err(error) => {
                    tracing::warn!(%error, "workspace snapshot not written");
                    None
                }
            }
        });
        cx.spawn(async move |this, cx| {
            if let Some(digest) = write.await {
                let _ = this.update(cx, |state, _| {
                    state.foreground.written.insert(key, digest);
                });
            }
        })
        .detach();
    }

    /// Read the account's other workspaces ahead of the first switch, so
    /// that switch reads nothing from disk.
    fn load_snapshots(&mut self, cx: &mut Context<Self>) {
        let (Some(root), Some(user)) = (self.data_dir.clone(), self.cloud_user_id()) else {
            return;
        };
        let directory = WorkspaceKey::account_directory(&root, user);
        let epoch = self.foreground.epoch.clone();
        let started = epoch.load(std::sync::atomic::Ordering::Acquire);
        let load = cx.background_executor().spawn(async move {
            std::fs::read_dir(directory)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|entry| read(&entry.path()))
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let loaded = load.await;
            let _ = this.update(cx, |state, _| {
                if epoch.load(std::sync::atomic::Ordering::Acquire) != started {
                    return;
                }
                for (key, snapshot) in loaded {
                    state
                        .foreground
                        .known
                        .entry(key)
                        .or_insert_with(|| Arc::new(snapshot));
                }
            });
        })
        .detach();
    }

    /// The account signed out here: its snapshots go with it.
    fn forget_account(&mut self, user: &str, cx: &mut Context<Self>) {
        self.foreground
            .epoch
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        self.foreground.known.retain(|key, _| key.user != user);
        self.foreground.written.retain(|key, _| key.user != user);
        if let Some(root) = &self.data_dir {
            let directory = WorkspaceKey::account_directory(root, user);
            cx.background_executor()
                .spawn(async move {
                    let _ = std::fs::remove_dir_all(directory);
                })
                .detach();
        }
    }

    /// The account lost access to the open workspace: so did its snapshot.
    pub(super) fn forget_open_workspace(&mut self) {
        let Some(key) = self.foreground.shown.clone() else {
            return;
        };
        self.foreground
            .epoch
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        self.foreground.known.remove(&key);
        self.foreground.written.remove(&key);
        self.foreground.interns_seen = false;
        if let Some(root) = &self.data_dir {
            let directory = WorkspaceKey::account_directory(root, &key.user);
            let _ = std::fs::remove_file(directory.join(key.file_name()));
        }
    }
}

/// `status` with `organization` (or the legacy personal workspace) open.
pub(crate) fn status_in(status: &Value, organization: Option<&str>) -> Value {
    let mut status = status.clone();
    status["orgId"] = json!(organization);
    status
}

#[cfg(test)]
mod tests;
