//! Scoped read-only sidebar metadata. Saved rows are provisional, never compute authority.
//!
//! The app keeps one catalog per cloud scope (API origin, account and
//! organization). Every connected computer signed in to a scope reads and
//! feeds that one catalog, so an archive, a created chat or a fresh list
//! made through any of them is what all of them show.
use super::overlay::{Overlay, Policy, Record, Write};
use super::*;
use futures::StreamExt;
use serde_json::{Value, json};
use zuse_protocol::cloud::{CATALOG_SCOPE_REFUSED, CATALOG_SESSION_REFUSED};
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Scope {
    account: String,
    organization: Option<String>,
}
/// Cloud catalogs belong to an API and account scope, independent of which
/// connected computer fetched them.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct CloudSidebarScope {
    origin: String,
    account: Scope,
}
impl Scope {
    fn from_value(value: &Value) -> Option<Self> {
        Some(Self {
            account: value["user"]["id"].as_str()?.to_owned(),
            organization: value["orgId"].as_str().map(str::to_owned),
        })
    }
    fn params(&self) -> Value {
        json!({"expectedAccountId":self.account,"expectedOrganizationId":self.organization})
    }
    fn matches(&self, state: &AppState) -> bool {
        state.cloud_user_id() == Some(self.account.as_str())
            && state.cloud_organization_id() == self.organization.as_deref()
    }
    fn accepts(&self, value: &Value) -> bool {
        value["accountId"].as_str() == Some(self.account.as_str())
            && value["organizationId"].as_str() == self.organization.as_deref()
    }
    fn owner(&self) -> String {
        self.organization
            .as_ref()
            .map(|v| format!("organization:{v}"))
            .unwrap_or_else(|| self.account.clone())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Projects,
    Workspaces,
}
impl Part {
    fn method(self) -> &'static str {
        match self {
            Self::Projects => methods::CLOUD_PROJECTS,
            Self::Workspaces => methods::CLOUD_WORKSPACES,
        }
    }
    fn index(self) -> usize {
        self as usize
    }
}
/// When a list was asked for, in order across every computer feeding the
/// app's catalogs. A list asked for earlier that lands later is stale.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Read(u64);
/// Every cloud catalog in the app, one per scope, and each cloud chat's live
/// activity. Held once for the app; computers reach it through their state.
#[derive(Default)]
pub(crate) struct CloudCatalogs {
    catalogs: HashMap<CloudSidebarScope, Catalog>,
    /// Each cloud chat's live activity, by workspace id: what its open
    /// conversations (in front, in a tab, or still running in the
    /// background) report, and whether a turn finished out of sight. The
    /// sidebar and tabs read it for every chat, whichever one is open.
    activity: HashMap<String, ChatActivity>,
    reads: u64,
}
struct SharedCatalogs(Entity<CloudCatalogs>);
impl gpui::Global for SharedCatalogs {}
fn shared_catalogs(cx: &mut App) -> Entity<CloudCatalogs> {
    use gpui::AppContext as _;
    if let Some(shared) = cx.try_global::<SharedCatalogs>() {
        return shared.0.clone();
    }
    let catalogs = cx.new(|_| CloudCatalogs::default());
    cx.set_global(SharedCatalogs(catalogs.clone()));
    catalogs
}
/// The newest list asked for so far: only one asked for later can know of
/// anything that happens from now on.
pub(super) fn newest_read(cx: &App) -> Read {
    read_catalogs(cx)
        .map(|catalogs| Read(catalogs.reads))
        .unwrap_or_default()
}
fn read_catalogs(cx: &App) -> Option<&CloudCatalogs> {
    Some(cx.try_global::<SharedCatalogs>()?.0.read(cx))
}
/// One scope's catalog.
#[derive(Default)]
struct Catalog {
    projects: Vec<Value>,
    /// The listed tasks with [`Self::changes`] written in, including rows
    /// shown archived ahead of the server, which reads leave out.
    workspaces: Vec<Value>,
    projects_fresh: bool,
    workspaces_fresh: bool,
    /// A valid workspace list has loaded, even if it was empty or later
    /// refreshes failed. A provisional cache miss is not a loaded catalog.
    workspaces_loaded: bool,
    /// The newest read each part has taken a fresh list from.
    applied: [Read; 2],
    /// Reads up to this one were refused access: their late answers must
    /// not bring the catalog back.
    denied_through: Option<Read>,
    /// Only a fresh list requested after a revocation can restore that ID.
    revoked_through: HashMap<String, Read>,
    error: Option<String>,
    /// Bumped whenever a fresh workspace list lands (after a `workspace`
    /// account event) or a task is archived here, so views of archived
    /// tasks reload without polling.
    workspaces_revision: u64,
    /// Tasks archived from this sidebar and chats this app just created,
    /// until a fresh list confirms them. A list read before the archive
    /// landed cannot put the row back, and one read before the create
    /// landed (or no event at all) cannot leave a new chat out.
    changes: Overlay<Value>,
    /// The computers that fed this catalog, first one first.
    readers: Vec<gpui::WeakEntity<AppState>>,
}
/// An archive sent from the sidebar. It names the catalog it started in, so
/// the server's answer lands there, whichever account its computer has
/// signed in to since and whether or not that computer is still connected.
#[must_use]
#[derive(Clone, Debug)]
pub(crate) struct CloudArchive {
    scope: CloudSidebarScope,
    workspace: String,
    write: Write,
}
impl CloudArchive {
    /// The server answered. Accepted, the row stays hidden until a fresh
    /// list no longer shows it active; refused, it is back.
    pub(crate) fn settle(self, succeeded: bool, cx: &mut App) {
        shared_catalogs(cx).update(cx, |catalogs, cx| {
            catalogs.settle_archive(&self.scope, &self.workspace, self.write, succeeded);
            cx.notify();
        });
    }
    /// The chat was restored: go back to what the server lists. A row a list
    /// already dropped returns with the next one.
    pub(crate) fn take_back(self, cx: &mut App) {
        shared_catalogs(cx).update(cx, |catalogs, cx| {
            catalogs.take_back_archive(&self.scope, &self.workspace);
            cx.notify();
        });
    }
}
/// A workspace's catalog as its snapshot keeps it.
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct SavedCatalog {
    origin: String,
    projects: Vec<Value>,
    workspaces: Vec<Value>,
}
/// What one computer's state needs to feed and read the shared catalogs.
#[derive(Default)]
pub(super) struct Feed {
    /// The API this computer's lists come from. With its account, it names
    /// the catalog the computer reads.
    origin: Option<String>,
    controller_origin: Option<String>,
    /// A refusal can arrive before a reply identifies the catalog's API.
    pending_denials: [Option<(Read, &'static str)>; 2],
    pending_revocations: HashMap<String, Read>,
    loading: bool,
    /// The catalog shown came with the workspace's snapshot: it stays until
    /// the attaching engine names its API.
    restored: bool,
    refresh: Arc<tokio::sync::Notify>,
    /// Changes another computer makes to the shared catalogs reach this
    /// state's observers too.
    observation: Option<gpui::Subscription>,
}
/// What the sidebar knows live about one cloud chat.
#[derive(Default)]
struct ChatActivity {
    /// Each open conversation's report, by its view.
    live: HashMap<u64, CloudLiveActivity>,
    /// A turn ended while none of its conversations was in front.
    unseen: bool,
}
/// One open cloud conversation's live report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CloudLiveActivity {
    /// Its agent is mid-turn.
    pub working: bool,
    /// Its agent is waiting on the user.
    pub awaiting_input: bool,
    /// It sees its computer up.
    pub online: bool,
    /// Background work its agent left running (subagents, shells, dev
    /// servers), what its Background work row lists.
    pub background: u32,
}
impl CloudLiveActivity {
    /// A turn is running or waiting on the user.
    fn turn(&self) -> bool {
        self.working || self.awaiting_input
    }
    /// Anything still running for the chat, turn or background work: the
    /// conversation stays alive and reporting while it is.
    pub(crate) fn busy(&self) -> bool {
        self.turn() || self.background > 0
    }
}
/// A cloud chat's status for its sidebar row and tab, across every open
/// conversation of it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CloudChatActivity {
    /// Live reports, combined; `None` when no conversation of it is open.
    pub live: Option<CloudLiveActivity>,
    /// A turn finished while it was not in front.
    pub unseen: bool,
}
/// A chat named from a delegated thread's prompt (before the server named it
/// for its task) shows the task.
fn readable_title(row: &mut Value) {
    let Some(title) = row["title"].as_str() else {
        return;
    };
    let read = zuse_protocol::presentation::intern_threads::without_delegation_header(title);
    if read != title {
        row["title"] = json!((!read.trim().is_empty()).then_some(read));
    }
}
fn archived_row(row: &Value) -> bool {
    matches!(
        row["state"].as_str(),
        Some("deleted" | "archived" | "archiving")
    ) || matches!(row["desiredState"].as_str(), Some("deleted" | "archived"))
}
/// A task row in an account's workspace list.
impl Record for Value {
    /// Lists normally catch up within a read or a few seconds. Past these
    /// the server's list wins: a created chat it still omits was deleted
    /// elsewhere, an archived one it still shows active was restored.
    const POLICY: Policy = Policy {
        created: Some(std::time::Duration::from_secs(120)),
        archived: Some(std::time::Duration::from_secs(60)),
    };
    fn key(&self) -> &str {
        self["workspaceId"].as_str().unwrap_or_default()
    }
    fn archived(&self) -> bool {
        archived_row(self)
    }
    fn set_archived(&mut self, archived: bool, server: &Self) {
        if archived {
            self["desiredState"] = json!("archived");
            return;
        }
        for field in ["state", "desiredState"] {
            match server.get(field) {
                Some(value) => self[field] = value.clone(),
                None => {
                    if let Some(row) = self.as_object_mut() {
                        row.remove(field);
                    }
                }
            }
        }
    }
}
/// Shown while the account API refuses this session. Retry reads again
/// (the engine refreshes its sign-in first); signing out and in from the
/// account menu starts a new session.
const SESSION_REFUSED_LABEL: &str =
    "Cloud couldn't verify your sign-in. Retry, or sign out and in again.";
const ACCESS_CHANGED_LABEL: &str = "Cloud access changed. Retry, or sign out and in again.";
const SAVED_LABEL: &str = "Showing saved cloud items. Reconnecting…";
/// Why the account API refused a list, when it did. Only the signed-in
/// account's own API refusing the session or the scope is a change of
/// access. A computer that is asleep, offline or reconnecting (the read
/// went through its connection and that connection closed), a missing
/// workspace or a timeout keeps the saved list.
fn refusal(error: &RpcError) -> Option<&'static str> {
    match error {
        RpcError::Capability(code) if code == CATALOG_SCOPE_REFUSED => Some(ACCESS_CHANGED_LABEL),
        RpcError::Capability(code) if code == CATALOG_SESSION_REFUSED => {
            Some(SESSION_REFUSED_LABEL)
        }
        _ => None,
    }
}
impl Catalog {
    fn fresh(&self, part: Part) -> bool {
        match part {
            Part::Projects => self.projects_fresh,
            Part::Workspaces => self.workspaces_fresh,
        }
    }
    fn stale(&self) -> bool {
        !self.projects_fresh || !self.workspaces_fresh
    }
    fn bump(&mut self) {
        self.workspaces_revision = self.workspaces_revision.wrapping_add(1);
    }
    /// The rows the sidebar lists: listed and created chats, less any
    /// archived ahead of the server.
    fn workspaces(&self) -> Vec<Value> {
        self.workspaces
            .iter()
            .filter(|row| !archived_row(row))
            .cloned()
            .collect()
    }
    fn workspace(&self, workspace: &str) -> Option<&Value> {
        self.workspaces
            .iter()
            .find(|row| row.key() == workspace && !archived_row(row))
    }
}
impl CloudCatalogs {
    /// Number the next list request, before it is sent.
    fn begin_read(&mut self) -> Read {
        self.reads += 1;
        Read(self.reads)
    }
    fn catalog(&self, scope: &CloudSidebarScope) -> Option<&Catalog> {
        self.catalogs.get(scope)
    }
    fn catalog_mut(&mut self, scope: &CloudSidebarScope) -> &mut Catalog {
        self.catalogs.entry(scope.clone()).or_default()
    }
    fn join(&mut self, scope: &CloudSidebarScope, reader: gpui::WeakEntity<AppState>) {
        let readers = &mut self.catalog_mut(scope).readers;
        readers.retain(|known| known.upgrade().is_some());
        if !readers
            .iter()
            .any(|known| known.entity_id() == reader.entity_id())
        {
            readers.push(reader);
        }
    }
    /// Same as [`Self::apply_checked`], discarding whether any displayed field changed.
    #[cfg(test)]
    fn apply(&mut self, scope: &CloudSidebarScope, part: Part, value: &Value, read: Read) -> bool {
        self.apply_checked(scope, part, value, read).0
    }

    /// A list of `part` for `scope`, asked for at `read`. Returns
    /// `(accepted, changed)`: `accepted` is false when refused; `changed`
    /// is true only when visible catalog state actually differs.
    fn apply_checked(
        &mut self,
        scope: &CloudSidebarScope,
        part: Part,
        value: &Value,
        read: Read,
    ) -> (bool, bool) {
        let owner = scope.account.owner();
        let catalog = self.catalog_mut(scope);
        if catalog.denied_through.is_some_and(|denied| read <= denied) {
            return (false, false);
        }
        let provisional = value["provisional"] == true;
        if provisional
            && (catalog.fresh(part)
                || catalog
                    .denied_through
                    .is_some_and(|denied| catalog.applied[part.index()] <= denied))
        {
            return (false, false);
        }
        if read < catalog.applied[part.index()] {
            return (false, false);
        }
        if provisional && value["cacheMiss"] == true {
            return (true, false);
        }
        let rows = match part {
            Part::Projects => value["data"]["projects"]
                .as_array()
                .or_else(|| value["projects"].as_array()),
            Part::Workspaces => value["workspaces"].as_array(),
        };
        let Some(rows) = rows else {
            return (false, false);
        };
        let prev_fresh = (
            catalog.projects_fresh,
            catalog.workspaces_fresh,
            catalog.workspaces_loaded,
        );
        let prev_error = catalog.error.clone();
        let mut data_changed = false;
        if !provisional {
            catalog.applied[part.index()] = read;
        }
        match part {
            Part::Projects => {
                let next_projects: Vec<Value> = rows
                    .iter()
                    .cloned()
                    .map(|mut row| {
                        row["accountId"] = json!(owner);
                        if row["providerId"].is_null() || row["providerId"] == "box" {
                            row["providerId"] = json!("boxd");
                        }
                        if provisional {
                            row["canCreate"] = json!(false);
                            row["provisional"] = json!(true);
                        }
                        row
                    })
                    .collect();
                if catalog.projects != next_projects {
                    catalog.projects = next_projects;
                    data_changed = true;
                }
                catalog.projects_fresh = !provisional;
            }
            Part::Workspaces => {
                if !provisional {
                    for row in rows {
                        if catalog
                            .revoked_through
                            .get(row.key())
                            .is_some_and(|fence| read > *fence)
                        {
                            catalog.revoked_through.remove(row.key());
                        }
                    }
                }
                catalog.workspaces_loaded = true;
                // An Intern's computer belongs to its Intern, never to the
                // chat list, whatever list or saved copy brought it.
                let mut rows: Vec<Value> = rows
                    .iter()
                    .filter(|row| {
                        !archived_row(row) && !zuse_protocol::interns::is_computer_row(row)
                    })
                    .cloned()
                    .map(|mut row| {
                        readable_title(&mut row);
                        // A saved copy's turn may be long over.
                        if provisional && let Some(row) = row.as_object_mut() {
                            row.remove("turn");
                        }
                        row
                    })
                    .collect();
                catalog.changes.merge(&mut rows, !provisional);
                rows.retain(|row| !catalog.revoked_through.contains_key(row.key()));
                if catalog.workspaces != rows {
                    catalog.workspaces = rows;
                    data_changed = true;
                }
                catalog.workspaces_fresh = !provisional;
                if !provisional {
                    catalog.bump();
                }
            }
        }
        if !provisional && catalog.projects_fresh && catalog.workspaces_fresh {
            catalog.error = None;
        }
        let changed = data_changed
            || prev_fresh
                != (
                    catalog.projects_fresh,
                    catalog.workspaces_fresh,
                    catalog.workspaces_loaded,
                )
            || prev_error != catalog.error;
        (true, changed)
    }
    /// For a refusal, the cutoff is the latest read issued when it arrived.
    /// A pending refusal may be applied later, after its origin is known.
    fn fail(&mut self, scope: &CloudSidebarScope, part: Part, denial: Option<&str>, read: Read) {
        let catalog = self.catalog_mut(scope);
        if read < catalog.applied[part.index()]
            || catalog.denied_through.is_some_and(|denied| read <= denied)
        {
            return;
        }
        match part {
            Part::Projects => catalog.projects_fresh = false,
            Part::Workspaces => catalog.workspaces_fresh = false,
        }
        catalog.error = Some(denial.unwrap_or(SAVED_LABEL).into());
        if denial.is_some() {
            catalog.projects.clear();
            catalog.workspaces.clear();
            catalog.changes.clear();
            catalog.denied_through = catalog.denied_through.max(Some(read));
            catalog.projects_fresh = false;
            catalog.workspaces_fresh = false;
            catalog.bump();
        }
    }
    fn revoke(&mut self, scope: &CloudSidebarScope, revoked: HashMap<String, Read>) {
        let catalog = self.catalog_mut(scope);
        let gone = |row: &Value| revoked.contains_key(row.key());
        catalog.changes.drop_created(gone);
        catalog.workspaces.retain(|row| !gone(row));
        for (workspace, read) in revoked {
            let fence = catalog.revoked_through.entry(workspace).or_default();
            *fence = (*fence).max(read);
        }
    }
    fn note_created(&mut self, scope: &CloudSidebarScope, mut row: Value) {
        readable_title(&mut row);
        let catalog = self.catalog_mut(scope);
        if !zuse_protocol::interns::is_computer_row(&row)
            && !catalog.revoked_through.contains_key(row.key())
            && catalog
                .denied_through
                .is_none_or(|denied| catalog.applied[Part::Workspaces.index()] > denied)
        {
            catalog.changes.create(&mut catalog.workspaces, row);
        }
    }
    fn set_title(&mut self, scope: &CloudSidebarScope, workspace: &str, update: &Value) {
        let Some(catalog) = self.catalogs.get_mut(scope) else {
            return;
        };
        catalog
            .changes
            .edit(&mut catalog.workspaces, workspace, |row| {
                if row["revision"].as_i64() <= update["revision"].as_i64() {
                    row["title"] = update["title"].clone();
                    row["renamedTitle"] = update["renamedTitle"].clone();
                    row["revision"] = update["revision"].clone();
                    readable_title(row);
                }
            });
    }
    /// Archiving `workspace` starts: its row leaves at once and stays out
    /// of every list until the server confirms. Returns the write to send;
    /// `None` when it is not listed or already archiving.
    fn begin_archive(&mut self, scope: &CloudSidebarScope, workspace: &str) -> Option<Write> {
        let catalog = self.catalogs.get_mut(scope)?;
        let write = catalog
            .changes
            .archive(&mut catalog.workspaces, workspace, true)?;
        catalog.bump();
        Some(write)
    }
    /// The server answered the archive. Accepted, the row stays hidden
    /// until a fresh list no longer shows it active; refused, it is back.
    fn settle_archive(
        &mut self,
        scope: &CloudSidebarScope,
        workspace: &str,
        write: Write,
        succeeded: bool,
    ) {
        let Some(catalog) = self.catalogs.get_mut(scope) else {
            return;
        };
        catalog
            .changes
            .settle(&mut catalog.workspaces, workspace, write, succeeded);
        catalog
            .workspaces
            .retain(|row| !catalog.revoked_through.contains_key(row.key()));
        catalog.bump();
    }
    fn take_back_archive(&mut self, scope: &CloudSidebarScope, workspace: &str) {
        let Some(catalog) = self.catalogs.get_mut(scope) else {
            return;
        };
        catalog
            .changes
            .take_back_archive(&mut catalog.workspaces, workspace);
        catalog
            .workspaces
            .retain(|row| !catalog.revoked_through.contains_key(row.key()));
        catalog.bump();
    }
    /// One open conversation (`view`) of `workspace` reports its activity,
    /// or `None` once it closes. A turn that ends while that conversation is
    /// not in front leaves the chat unseen. Returns whether the chat's
    /// status changed.
    fn report_activity(
        &mut self,
        workspace: &str,
        view: u64,
        report: Option<CloudLiveActivity>,
        in_front: bool,
    ) -> bool {
        let before = self.activity(workspace);
        let entry = self.activity.entry(workspace.to_owned()).or_default();
        let previous = match report {
            Some(report) => entry.live.insert(view, report),
            None => entry.live.remove(&view),
        };
        // A turn or the background work it left ending out of sight reads
        // as done until the chat is opened.
        let (was, now) = (previous.unwrap_or_default(), report.unwrap_or_default());
        let turn_ended = was.turn() && !now.turn();
        let background_ended = was.background > 0 && now.background == 0;
        if (turn_ended || background_ended) && !in_front {
            entry.unseen = true;
        }
        if entry.live.is_empty() && !entry.unseen {
            self.activity.remove(workspace);
        }
        self.activity(workspace) != before
    }
    /// The chat was opened in front: a finished turn is seen.
    fn mark_seen(&mut self, workspace: &str) -> bool {
        let Some(entry) = self.activity.get_mut(workspace) else {
            return false;
        };
        let changed = std::mem::take(&mut entry.unseen);
        if entry.live.is_empty() {
            self.activity.remove(workspace);
        }
        changed
    }
    fn activity(&self, workspace: &str) -> CloudChatActivity {
        let Some(entry) = self.activity.get(workspace) else {
            return CloudChatActivity::default();
        };
        CloudChatActivity {
            live: entry
                .live
                .values()
                .copied()
                .reduce(|all, one| CloudLiveActivity {
                    working: all.working || one.working,
                    awaiting_input: all.awaiting_input || one.awaiting_input,
                    online: all.online || one.online,
                    // Each conversation reports its own session's work.
                    background: all.background + one.background,
                }),
            unseen: entry.unseen,
        }
    }
}
/// What each project is called in the sidebar and the pickers.
#[derive(Default, Debug)]
pub(crate) struct ProjectLabels {
    /// By local project key (`view::project_key`).
    pub local: HashMap<String, String>,
    /// By cloud project id; a project linked to a local checkout shares
    /// that checkout's label.
    pub cloud: HashMap<String, String>,
}
impl AppState {
    /// The scope this computer's catalog is in, once a workspace list for it
    /// has loaded.
    pub(crate) fn cloud_sidebar_catalog_scope(&self, cx: &App) -> Option<CloudSidebarScope> {
        self.cloud_sidebar_identity()
            .filter(|_| self.cloud_catalog(cx).is_some_and(|c| c.workspaces_loaded))
    }

    /// Of the states in this catalog's scope, the one that lists its chats:
    /// this computer's when it reads the catalog, else the first to have fed
    /// it (a cloud window opened on its own).
    pub(crate) fn cloud_catalog_lister(&self, cx: &App) -> Option<gpui::EntityId> {
        let scope = self.cloud_sidebar_catalog_scope(cx)?;
        let readers: Vec<_> = read_catalogs(cx)?
            .catalog(&scope)?
            .readers
            .iter()
            .filter_map(|reader| reader.upgrade())
            .filter(|reader| reader.read(cx).cloud_sidebar_identity().as_ref() == Some(&scope))
            .map(|reader| reader.entity_id())
            .collect();
        readers
            .iter()
            .copied()
            .find(|reader| crate::computers::is_this_computer(*reader, cx))
            .or_else(|| readers.first().copied())
    }

    pub(crate) fn cloud_sidebar_identity(&self) -> Option<CloudSidebarScope> {
        Some(CloudSidebarScope {
            origin: self.cloud_feed.origin.clone()?,
            account: Scope {
                account: self.cloud_user_id()?.to_owned(),
                organization: self.cloud_organization_id().map(str::to_owned),
            },
        })
    }

    fn cloud_catalog<'a>(&self, cx: &'a App) -> Option<&'a Catalog> {
        read_catalogs(cx)?.catalog(&self.cloud_sidebar_identity()?)
    }

    /// Change the shared catalogs. This state observes them from then on,
    /// so what other computers change reaches its observers too. `f`
    /// notifies when what it changed is shown.
    fn update_cloud_catalogs<R>(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut CloudCatalogs, &mut Context<CloudCatalogs>) -> R,
    ) -> R {
        let shared = shared_catalogs(cx);
        if self.cloud_feed.observation.is_none() {
            self.cloud_feed.observation = Some(cx.observe(&shared, |_, _, cx| cx.notify()));
        }
        shared.update(cx, f)
    }

    /// Change this computer's scope's catalog, when it has one.
    fn update_cloud_catalog<R>(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut CloudCatalogs, &CloudSidebarScope) -> R,
    ) -> Option<R> {
        let scope = self.cloud_sidebar_identity()?;
        Some(self.update_cloud_catalogs(cx, |catalogs, cx| {
            let result = f(catalogs, &scope);
            cx.notify();
            result
        }))
    }

    /// Labels for every local project and `cloud_projects`: short names,
    /// with `owner/repo` only where two repositories share a name.
    pub(crate) fn project_labels(&self, cloud_projects: &[Value]) -> ProjectLabels {
        use zuse_protocol::presentation::{ProjectLabelInput, cloud_project_group, project_labels};
        enum Entry {
            Local(String),
            Cloud(String),
        }
        let mut entries = Vec::new();
        let mut inputs = Vec::new();
        let mut aliases = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for space in &self.spaces {
            let key = zuse_protocol::view::project_key(space);
            if !seen.insert(key.clone()) {
                continue;
            }
            let representative = self.representative_space(space);
            inputs.push(ProjectLabelInput {
                name: representative.display_name().to_owned(),
                repository: representative
                    .remote_repository
                    .clone()
                    .or_else(|| representative.repository_id.clone()),
            });
            entries.push(Entry::Local(key));
        }
        for project in cloud_projects {
            let Some(group) = cloud_project_group(project, cloud_projects, &self.spaces) else {
                continue;
            };
            if group.local_space.is_some() {
                aliases.push((group.project_id, group.key));
                continue;
            }
            inputs.push(ProjectLabelInput {
                name: group.name,
                repository: project["repositoryIdentity"].as_str().map(str::to_owned),
            });
            entries.push(Entry::Cloud(group.project_id));
        }
        let mut labels = ProjectLabels::default();
        for (entry, label) in entries.into_iter().zip(project_labels(&inputs)) {
            match entry {
                Entry::Local(key) => labels.local.insert(key, label),
                Entry::Cloud(id) => labels.cloud.insert(id, label),
            };
        }
        for (id, key) in aliases {
            if let Some(label) = labels.local.get(&key).cloned() {
                labels.cloud.insert(id, label);
            }
        }
        labels
    }
    pub(crate) fn cloud_sidebar_projects(&self, cx: &App) -> Vec<Value> {
        self.cloud_catalog(cx)
            .map(|catalog| catalog.projects.clone())
            .unwrap_or_default()
    }
    pub(crate) fn cloud_sidebar_projects_slice<'a>(&self, cx: &'a App) -> &'a [Value] {
        self.cloud_catalog(cx)
            .map(|catalog| catalog.projects.as_slice())
            .unwrap_or(&[])
    }
    pub(crate) fn has_cloud_sidebar_projects(&self, cx: &App) -> bool {
        self.cloud_catalog(cx)
            .is_some_and(|catalog| !catalog.projects.is_empty())
    }
    pub(crate) fn has_cloud_sidebar_workspaces(&self, cx: &App) -> bool {
        self.cloud_catalog(cx).is_some_and(|catalog| {
            catalog
                .workspaces
                .iter()
                .any(|row| !archived_row(row) && !self.intern_row(row) && !self.gone_row(row))
        })
    }
    /// A listed computer an Intern owns: its own, or one running a thread of
    /// it ([`AppState::intern_thread_owner`]). It is never a project chat.
    fn intern_row(&self, row: &Value) -> bool {
        zuse_protocol::interns::intern_owned_row(row)
            || row["workspaceId"].as_str().is_some_and(|workspace| {
                self.intern_thread_owner(
                    crate::state::ThreadConversation::Cloud {
                        workspace,
                        session: None,
                    },
                    Some(row),
                )
                .is_some()
            })
    }
    pub(crate) fn cloud_sidebar_workspace_project<'a>(
        &self,
        workspace: &str,
        cx: &'a App,
    ) -> Option<&'a Value> {
        let catalog = self.cloud_catalog(cx)?;
        let project_id = catalog.workspace(workspace)?["projectId"].as_str()?;
        catalog
            .projects
            .iter()
            .find(|project| project["projectId"].as_str() == Some(project_id))
    }
    /// The cloud chats the sidebar, Activity and attention list: never a
    /// Intern's computer or one of its threads, which its Intern shows.
    pub(crate) fn cloud_sidebar_workspaces(&self, cx: &App) -> Vec<Value> {
        let mut rows = self
            .cloud_catalog(cx)
            .map(Catalog::workspaces)
            .unwrap_or_default();
        rows.retain(|row| !self.intern_row(row) && !self.gone_row(row));
        rows
    }
    /// The listed computers running threads of Intern `intern`, with each
    /// thread's id among the Intern's `workers`.
    pub(crate) fn cloud_intern_thread_rows(
        &self,
        intern: &str,
        cx: &App,
    ) -> Vec<(crate::state::InternThreadOwner, Value)> {
        self.cloud_catalog(cx)
            .map(Catalog::workspaces)
            .unwrap_or_default()
            .into_iter()
            .filter(|row| !self.gone_row(row))
            .filter_map(|row| {
                let owner = self.cloud_row_thread_owner(&row)?;
                (owner.intern_id == intern).then_some((owner, row))
            })
            .collect()
    }
    fn cloud_row_thread_owner(&self, row: &Value) -> Option<crate::state::InternThreadOwner> {
        self.intern_thread_owner(
            crate::state::ThreadConversation::Cloud {
                workspace: row["workspaceId"].as_str()?,
                session: None,
            },
            Some(row),
        )
    }
    /// The turns a cloud Intern's computers have now, as the account's list
    /// and any open conversation tell them: its own computer's, then those
    /// of its threads. They are known whether or not this app is connected
    /// to any of those computers. Both are empty for an Intern on a computer
    /// of the person's own.
    pub(crate) fn cloud_intern_turns(
        &self,
        intern: &zuse_protocol::interns::Intern,
        cx: &App,
    ) -> (
        Option<zuse_protocol::ChatIndicator>,
        Vec<zuse_protocol::ChatIndicator>,
    ) {
        let (Some(home), Some(catalog)) = (
            self.cloud_intern_workspaces.get(&intern.id),
            self.cloud_catalog(cx),
        ) else {
            return (None, Vec::new());
        };
        let turn = |row: &Value| {
            use zuse_protocol::ChatIndicator as C;
            let live = self
                .cloud_chat_activity(row.key(), cx)
                .live
                .unwrap_or_default();
            match row["turn"].as_str() {
                _ if live.working => Some(C::Working),
                _ if live.awaiting_input => Some(C::AwaitingInput),
                Some("running") => Some(C::Working),
                Some("waiting-input") => Some(C::AwaitingInput),
                _ => None,
            }
        };
        let (mut own, mut threads) = (None, Vec::new());
        // Most computers are quiet, so whose one is comes last.
        for (row, turn) in catalog
            .workspaces
            .iter()
            .filter(|row| !archived_row(row) && !self.gone_row(row))
            .filter_map(|row| Some((row, turn(row)?)))
        {
            if row.key() == home {
                own = Some(turn);
            } else if self.cloud_row_thread_owner(row).is_some_and(|owner| {
                owner.intern_id == intern.id
                    && intern.workers.iter().any(|w| w.chat_id == owner.thread_id)
            }) {
                threads.push(turn);
            }
        }
        (own, threads)
    }
    /// The server confirmed creating a chat: list it now, from the create
    /// response and its launch request, and read the account list again so
    /// the server's own row replaces it. It stays until a fresh list has it.
    pub(crate) fn note_created_cloud_workspace(
        &mut self,
        workspace: &Value,
        launch: &Value,
        cx: &mut Context<Self>,
    ) {
        if workspace["workspaceId"]
            .as_str()
            .is_none_or(|id| id.is_empty())
        {
            return;
        }
        let now = chrono::Utc::now().timestamp_millis();
        let mut row = workspace.clone();
        let fill = |row: &mut Value, key: &str, value: Value| {
            if row[key].is_null() || row[key].as_str().is_some_and(|text| text.trim().is_empty()) {
                row[key] = value;
            }
        };
        fill(&mut row, "projectId", launch["projectId"].clone());
        fill(&mut row, "title", launch["firstMessage"].clone());
        fill(&mut row, "agent", launch["agent"].clone());
        fill(&mut row, "state", json!("provisioning"));
        // Marked at once: the server's own row says the same.
        if launch["purpose"] == zuse_protocol::machine_setup::PURPOSE {
            row[zuse_protocol::machine_setup::WORKSPACE_FIELD] = json!(true);
        }
        fill(&mut row, "createdAt", json!(now));
        fill(&mut row, "updatedAt", json!(now));
        if self
            .update_cloud_catalog(cx, |catalogs, scope| catalogs.note_created(scope, row))
            .is_some()
        {
            self.retry_cloud_sidebar(cx);
        }
    }
    /// The listed task row for `workspace`, without cloning the catalog.
    pub(crate) fn cloud_sidebar_workspace<'a>(
        &self,
        workspace: &str,
        cx: &'a App,
    ) -> Option<&'a Value> {
        self.cloud_catalog(cx)?
            .workspace(workspace)
            .filter(|_| !self.cloud_workspace_gone(workspace))
    }
    /// A listed computer whose conversations ended
    /// ([`AppState::conversation_gone`]): it leaves every list at once,
    /// before the account's list is read again.
    fn cloud_workspace_gone(&self, workspace: &str) -> bool {
        self.conversation_gone(crate::state::Conversation::Cloud(workspace))
            .is_some()
    }
    fn gone_row(&self, row: &Value) -> bool {
        row["workspaceId"]
            .as_str()
            .is_some_and(|workspace| self.cloud_workspace_gone(workspace))
    }
    pub(crate) fn set_cloud_sidebar_title(
        &mut self,
        target: &CloudTarget,
        workspace: &Value,
        cx: &mut Context<Self>,
    ) {
        if self.cloud_user_id() != Some(target.subject.as_str())
            || self.cloud_organization_id() != target.organization.as_deref()
        {
            return;
        }
        self.update_cloud_catalog(cx, |catalogs, scope| {
            catalogs.set_title(scope, &target.workspace, workspace)
        });
        cx.notify();
    }
    /// The sidebar refreshes silently; tests still observe its phases.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn cloud_sidebar_loading(&self) -> bool {
        self.cloud_feed.loading
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn cloud_sidebar_stale(&self, cx: &App) -> bool {
        self.cloud_catalog(cx).is_none_or(Catalog::stale)
    }
    pub(crate) fn cloud_sidebar_workspaces_revision(&self, cx: &App) -> u64 {
        self.cloud_catalog(cx)
            .map_or(0, |catalog| catalog.workspaces_revision)
    }
    pub(crate) fn cloud_sidebar_error<'a>(&self, cx: &'a App) -> Option<&'a str> {
        self.cloud_catalog(cx)?.error.as_deref()
    }
    pub(crate) fn retry_cloud_sidebar(&mut self, cx: &mut Context<Self>) {
        self.cloud_feed.refresh.notify_one();
        self.cloud_feed.loading = true;
        cx.notify();
    }
    /// Archiving `workspace` starts: its row leaves at once and stays out
    /// of every list until the server confirms. Returns the archive to send;
    /// `None` when it is not listed or already archiving.
    pub(crate) fn begin_cloud_sidebar_archive(
        &mut self,
        workspace: &str,
        cx: &mut Context<Self>,
    ) -> Option<CloudArchive> {
        self.update_cloud_catalog(cx, |catalogs, scope| {
            let write = catalogs.begin_archive(scope, workspace)?;
            Some(CloudArchive {
                scope: scope.clone(),
                workspace: workspace.to_owned(),
                write,
            })
        })
        .flatten()
    }
    #[cfg(test)]
    pub(crate) fn cloud_sidebar_archive_pending(&self, workspace: &str, cx: &App) -> bool {
        self.cloud_catalog(cx)
            .is_some_and(|catalog| catalog.changes.holds(workspace))
    }
    /// One open conversation (`view`) of `workspace` reports its activity,
    /// or `None` once it closes. Returns whether the chat's status changed.
    pub(crate) fn report_cloud_chat_activity(
        &mut self,
        workspace: &str,
        view: u64,
        report: Option<CloudLiveActivity>,
        in_front: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        self.update_cloud_catalogs(cx, |catalogs, cx| {
            let changed = catalogs.report_activity(workspace, view, report, in_front);
            if changed {
                cx.notify();
            }
            changed
        })
    }
    /// The chat was opened in front: a finished turn is seen.
    pub(crate) fn mark_cloud_chat_seen(&mut self, workspace: &str, cx: &mut Context<Self>) -> bool {
        self.update_cloud_catalogs(cx, |catalogs, cx| {
            let changed = catalogs.mark_seen(workspace);
            if changed {
                cx.notify();
            }
            changed
        })
    }
    /// The live status of `workspace`'s chat, for its sidebar row and tab.
    pub(crate) fn cloud_chat_activity(&self, workspace: &str, cx: &App) -> CloudChatActivity {
        read_catalogs(cx)
            .map(|catalogs| catalogs.activity(workspace))
            .unwrap_or_default()
    }
    /// This computer stops reading a catalog until a list names its API
    /// again. The catalog itself stays for other computers in its scope.
    pub(super) fn clear_cloud_sidebar(&mut self) {
        self.cloud_feed.origin = None;
        self.cloud_feed.controller_origin = None;
        self.cloud_feed.pending_denials = [None; 2];
        self.cloud_feed.pending_revocations.clear();
        self.cloud_feed.loading = false;
        self.cloud_feed.restored = false;
    }
    /// A (re)attached engine reads the catalog again. A catalog painted from
    /// the workspace's snapshot stays on screen meanwhile.
    pub(super) fn restart_cloud_sidebar(&mut self) {
        let shown = self
            .cloud_feed
            .restored
            .then(|| self.cloud_feed.origin.take())
            .flatten();
        self.clear_cloud_sidebar();
        self.cloud_feed.restored = shown.is_some();
        self.cloud_feed.origin = shown;
    }
    /// The open workspace's catalog, for its snapshot.
    pub(super) fn saved_cloud_sidebar(&self, cx: &App) -> Option<SavedCatalog> {
        let catalog = self.cloud_catalog(cx)?;
        catalog.workspaces_loaded.then(|| SavedCatalog {
            origin: self.cloud_feed.origin.clone().unwrap_or_default(),
            projects: catalog.projects.clone(),
            workspaces: catalog.workspaces(),
        })
    }
    /// Show a saved catalog until the engine lists it. One the app already
    /// holds for this workspace is newer and stays.
    pub(super) fn show_saved_cloud_sidebar(
        &mut self,
        saved: &SavedCatalog,
        cx: &mut Context<Self>,
    ) {
        let Some(scope) = self
            .cloud_account()
            .and_then(|status| Scope::from_value(&status))
        else {
            return;
        };
        let read = self.begin_cloud_sidebar_read(cx);
        for (part, rows) in [
            (Part::Projects, json!({"projects": saved.projects})),
            (Part::Workspaces, json!({"workspaces": saved.workspaces})),
        ] {
            let mut reply = rows;
            reply["accountId"] = json!(scope.account);
            reply["organizationId"] = json!(scope.organization);
            reply["apiOrigin"] = json!(saved.origin);
            reply["provisional"] = json!(true);
            self.apply_sidebar_part(part, &reply, read, cx);
        }
        self.cloud_feed.restored = true;
    }
    fn begin_cloud_sidebar_read(&mut self, cx: &mut Context<Self>) -> Read {
        self.update_cloud_catalogs(cx, |catalogs, _| catalogs.begin_read())
    }
    fn sidebar_error(&mut self, part: Part, error: &RpcError, read: Read, cx: &mut Context<Self>) {
        let denial = refusal(error);
        let read = if denial.is_some() {
            // Even reads from another controller were already in flight.
            self.update_cloud_catalogs(cx, |catalogs, _| Read(catalogs.reads))
        } else {
            read
        };
        if self.cloud_feed.origin.is_none() {
            let pending = &mut self.cloud_feed.pending_denials[part.index()];
            if let Some(label) = denial
                && pending.is_none_or(|(prior, _)| read >= prior)
            {
                *pending = Some((read, label));
            }
            return;
        }
        self.update_cloud_catalog(cx, |catalogs, scope| {
            catalogs.fail(scope, part, denial, read)
        });
    }
    fn revoke_sidebar_workspaces(&mut self, revoked: &[Value], cx: &mut Context<Self>) {
        let read = self.begin_cloud_sidebar_read(cx);
        let revoked = revoked
            .iter()
            .filter_map(|id| Some((id.as_str()?.to_owned(), read)));
        if let Some(scope) = self.cloud_sidebar_identity() {
            self.update_cloud_catalogs(cx, |catalogs, cx| {
                catalogs.revoke(&scope, revoked.collect());
                cx.notify();
            });
        } else {
            self.cloud_feed.pending_revocations.extend(revoked);
        }
    }
    fn apply_sidebar_part(
        &mut self,
        part: Part,
        value: &Value,
        read: Read,
        cx: &mut Context<Self>,
    ) -> bool {
        self.apply_sidebar_part_checked(part, value, read, cx).0
    }
    fn apply_sidebar_part_checked(
        &mut self,
        part: Part,
        value: &Value,
        read: Read,
        cx: &mut Context<Self>,
    ) -> (bool, bool) {
        let Some(account) = self
            .cloud_account()
            .and_then(|status| Scope::from_value(&status))
        else {
            return (false, false);
        };
        if !account.accepts(value) {
            return (false, false);
        }
        let Some(origin) = value["apiOrigin"].as_str().filter(|v| !v.is_empty()) else {
            return (false, false);
        };
        if self
            .cloud_feed
            .controller_origin
            .as_deref()
            .is_some_and(|expected| expected != origin)
        {
            return (false, false);
        }
        // A saved list from another API must not replace the fresh catalog
        // this computer shows.
        if value["provisional"] == true
            && self
                .cloud_feed
                .origin
                .as_deref()
                .is_some_and(|v| v != origin)
            && self
                .cloud_catalog(cx)
                .is_some_and(|c| c.projects_fresh || c.workspaces_fresh)
        {
            return (false, false);
        }
        self.cloud_feed.origin = Some(origin.into());
        let scope = CloudSidebarScope {
            origin: origin.into(),
            account,
        };
        let reader = cx.weak_entity();
        let pending_denials = std::mem::take(&mut self.cloud_feed.pending_denials);
        let pending_revocations = std::mem::take(&mut self.cloud_feed.pending_revocations);
        let (accepted, notified) = self.update_cloud_catalogs(cx, |catalogs, cx| {
            catalogs.join(&scope, reader);
            for part in [Part::Projects, Part::Workspaces] {
                if let Some((denied_read, label)) = pending_denials[part.index()] {
                    catalogs.fail(&scope, part, Some(label), denied_read);
                }
            }
            let revoked = !pending_revocations.is_empty();
            if revoked {
                catalogs.revoke(&scope, pending_revocations);
            }
            let (accepted, changed) = catalogs.apply_checked(&scope, part, value, read);
            let notified = changed || revoked || pending_denials.iter().any(Option::is_some);
            if notified {
                cx.notify();
            }
            (accepted, notified)
        });
        // An archived chat this list names active was restored, here or on
        // another device: it is back in every list.
        let mut restored = false;
        if accepted && part == Part::Workspaces && value["provisional"] != true {
            for row in value["workspaces"].as_array().into_iter().flatten() {
                restored |= !archived_row(row) && self.ended.listed_active(row.key(), read);
            }
        }
        if restored {
            cx.notify();
        }
        (accepted, notified || restored)
    }
    // Compatibility reducer for fixture/seed callers; the live pump uses independent parts.
    pub(crate) fn apply_cloud_sidebar_catalog(
        &mut self,
        context: &Value,
        list: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(scope) = self
            .cloud_account()
            .and_then(|status| Scope::from_value(&status))
        else {
            return false;
        };
        if !scope.accepts(context) || !scope.accepts(list) || context["ownerId"] != scope.owner() {
            return false;
        }
        let mut context = context.clone();
        let mut list = list.clone();
        let origin = context["apiOrigin"]
            .as_str()
            .or_else(|| list["apiOrigin"].as_str())
            .unwrap_or("fixture://cloud-sidebar")
            .to_owned();
        context["apiOrigin"] = json!(origin);
        list["apiOrigin"] = json!(origin);
        let read = self.begin_cloud_sidebar_read(cx);
        self.apply_sidebar_part(Part::Projects, &context, read, cx)
            | self.apply_sidebar_part(Part::Workspaces, &list, read, cx)
    }
}
async fn request(
    handle: EngineHandle,
    scope: Scope,
    part: Part,
    provisional: bool,
    executor: gpui::BackgroundExecutor,
) -> (Part, bool, Result<Value, RpcError>) {
    let mut params = scope.params();
    if provisional {
        params["cacheOnly"] = json!(true);
    }
    let read = handle.client().call_scoped(part.method(), params);
    futures::pin_mut!(read);
    let result = tokio::select! { result=&mut read=>result, _=executor.timer(std::time::Duration::from_secs(30))=>Err(RpcError::Failed("Cloud sidebar request timed out.".into())) };
    (part, provisional, result)
}
/// How often the sidebar's workspace list is read again without an event.
const SIDEBAR_REVALIDATE: std::time::Duration = std::time::Duration::from_secs(60);
/// Account event kinds that can change the sidebar's projects or workspaces.
/// Project rows change through `environment` events; there is no separate
/// project or catalog kind.
fn refreshes_catalog(kind: &str) -> bool {
    matches!(
        kind,
        "workspace" | "environment" | "github" | "connection" | "authentication"
    )
}
fn open_events(
    handle: &EngineHandle,
    scope: &Scope,
    executor: &gpui::BackgroundExecutor,
    retry_seconds: &mut u64,
) -> Task<Option<zuse_rpc::RpcSubscription>> {
    let handle = handle.clone();
    let params = scope.params();
    let delay = std::time::Duration::from_secs(*retry_seconds);
    *retry_seconds = (*retry_seconds * 2).min(30);
    let timer = executor.clone();
    executor.spawn(async move {
        timer.timer(delay).await;
        tokio::select! {
            result = handle.client().subscribe_scoped(methods::CLOUD_EVENTS, params) => result.ok(),
            _ = timer.timer(std::time::Duration::from_secs(30)) => None,
        }
    })
}

fn account_api_origin(value: &Value) -> Option<&str> {
    value["apiOrigin"]
        .as_str()
        .filter(|origin| !origin.is_empty())
}

pub(super) fn spawn(cx: &mut Context<AppState>, handle: EngineHandle) -> Task<()> {
    // Cloud computers are a beta; without it there is nothing to list.
    if !crate::cloud_beta() {
        return Task::ready(());
    }
    // A replacement controller must not inherit another API's visible catalog.
    cx.spawn(async move |this, cx| {
        if this.update(cx, |state, _| state.restart_cloud_sidebar()).is_err() {
            return;
        }
        let executor = cx.background_executor().clone();
        let mut backoff = WatchBackoff::default();
        loop {
            if let Ok(mut auth) = handle.client().subscribe_scoped(methods::CLOUD_ACCOUNT_STATUS, json!({})).await {
                let mut pending = None;
                'account: loop {
                    let value = match pending.take() {
                        Some(value) => value,
                        None => match auth.recv().await {
                            Some(value) => value,
                            None => break,
                        },
                    };
                    backoff.received_frame();
                    let scope = Scope::from_value(&value);
                    let origin = account_api_origin(&value).map(str::to_owned);
                    if this.update(cx, |state, cx| {
                        state.receive_cloud_account(value, cx);
                        if state.cloud_feed.controller_origin != origin {
                            state.clear_cloud_sidebar();
                            state.cloud_feed.origin = origin.clone();
                            state.cloud_feed.controller_origin = origin.clone();
                        }
                        cx.notify();
                    }).is_err() {
                        return;
                    }
                    let Some(scope) = scope else { continue; };
                    let mut events: Option<zuse_rpc::RpcSubscription> = None;
                    let mut event_retry_seconds = 2;
                    let mut opening = Some(open_events(&handle, &scope, &executor, &mut event_retry_seconds));
                    let mut initial = true;
                    let mut load_projects = true;
                    let mut retry_seconds = 2;
                    loop {
                        let Ok((read, noisy_load)) = this.update(cx, |state, cx| {
                            let noisy = state.cloud_feed.loading
                                || state
                                    .cloud_catalog(cx)
                                    .is_none_or(|c| c.stale() || c.error.is_some());
                            let read = state.begin_cloud_sidebar_read(cx);
                            if scope.matches(state) && !state.cloud_feed.loading {
                                state.cloud_feed.loading = true;
                                if noisy {
                                    cx.notify();
                                }
                            }
                            (read, noisy)
                        }) else { return; };
                        let mut reads = futures::stream::FuturesUnordered::new();
                        for part in [Part::Projects, Part::Workspaces] {
                            if part == Part::Projects && !load_projects {
                                continue;
                            }
                            reads.push(request(handle.clone(), scope.clone(), part, false, executor.clone()));
                            if initial {
                                reads.push(request(handle.clone(), scope.clone(), part, true, executor.clone()));
                            }
                        }
                        initial = false;
                        let mut retry = false;
                        let mut retry_projects = false;
                        let mut projects_pending = load_projects;
                        let mut refresh_pending = false;
                        let mut retry_timer = None;
                        let mut revalidate = None;
                        let delay = std::time::Duration::from_secs(retry_seconds);
                        let Ok(manual) = this.update(cx, |state, _| state.cloud_feed.refresh.clone()) else { return; };
                        loop {
                            if reads.is_empty() && revalidate.is_none() {
                                if this.update(cx, |state, cx| {
                                    let was_loading = std::mem::replace(&mut state.cloud_feed.loading, false);
                                    if was_loading && noisy_load {
                                        cx.notify();
                                    }
                                }).is_err() {
                                    return;
                                }
                                if retry {
                                    retry_timer.get_or_insert_with(|| executor.timer(delay));
                                    retry_seconds = (retry_seconds * 2).min(30);
                                } else {
                                    retry_seconds = 2;
                                    if refresh_pending {
                                        load_projects = true;
                                        break;
                                    }
                                }
                                revalidate = Some(executor.timer(SIDEBAR_REVALIDATE));
                            }
                            let event = async {
                                match &mut events {
                                    Some(events) => events.recv().await,
                                    None => futures::future::pending().await,
                                }
                            };
                            let connect = async {
                                match opening.as_mut() {
                                    Some(task) => task.await,
                                    None => futures::future::pending().await,
                                }
                            };
                            let retry_wait = async {
                                match retry_timer.as_mut() {
                                    Some(timer) => timer.await,
                                    None => futures::future::pending().await,
                                }
                            };
                            let revalidate_wait = async {
                                match revalidate.as_mut() {
                                    Some(timer) => timer.await,
                                    None => futures::future::pending().await,
                                }
                            };
                            tokio::select! { biased;
                                value = auth.recv() => {
                                    let Some(value) = value else { break 'account; };
                                    if Scope::from_value(&value).as_ref() != Some(&scope)
                                        || account_api_origin(&value) != origin.as_deref()
                                    {
                                        pending = Some(value);
                                        continue 'account;
                                    }
                                }
                                // The list retry and the event connection own separate timers.
                                _ = retry_wait => { load_projects = retry_projects; break; }
                                _ = revalidate_wait => { load_projects = retry_projects; break; }
                                value = event => {
                                    let Some(value) = value else {
                                        events = None;
                                        opening = Some(open_events(&handle, &scope, &executor, &mut event_retry_seconds));
                                        continue;
                                    };
                                    if !scope.accepts(&value) {
                                        continue;
                                    }
                                    let data = &value["data"];
                                    let kind = data["type"].as_str();
                                    let authority_denied = kind == Some("error") && (
                                        data["code"] == "cloud_event_access_denied"
                                        || (data["status"] == 403 && data["cacheRevoked"] == true)
                                    );
                                    let disconnected = matches!(kind, Some("error" | "closed"));
                                    if matches!(kind, Some("connected" | "events")) || data["live"] == true {
                                        event_retry_seconds = 2;
                                    }
                                    let revoked = data["revokedWorkspaceIds"].as_array().filter(|ids| !ids.is_empty());
                                    if this.update(cx, |state, cx| {
                                        if !scope.matches(state) || state.cloud_feed.controller_origin != origin {
                                            return;
                                        }
                                        // The one feed for every cloud computer
                                        // this app opens: the shell hands each
                                        // its own changes.
                                        if let Some(changed) = super::CloudComputersChanged::of_feed(data) {
                                            cx.emit(changed);
                                        }
                                        if let Some(revoked) = revoked {
                                            state.revoke_sidebar_workspaces(revoked, cx);
                                        }
                                        let error = if authority_denied {
                                            Some(RpcError::Capability(CATALOG_SCOPE_REFUSED.into()))
                                        } else if disconnected {
                                            Some(RpcError::Transport("Cloud events disconnected".into()))
                                        } else {
                                            None
                                        };
                                        let has_error = error.is_some();
                                        if let Some(error) = error {
                                            let read = state.begin_cloud_sidebar_read(cx);
                                            state.sidebar_error(Part::Projects, &error, read, cx);
                                            if authority_denied {
                                                // Both lists can have newer in-flight reads than this
                                                // feed. Record the refusal for each list until its API
                                                // origin is known, or a fresh reply supersedes it.
                                                state.sidebar_error(Part::Workspaces, &error, read, cx);
                                            }
                                        }
                                        if revoked.is_some() || has_error {
                                            cx.notify();
                                        }
                                    }).is_err() {
                                        return;
                                    }
                                    if disconnected {
                                        events = None;
                                        opening = Some(open_events(&handle, &scope, &executor, &mut event_retry_seconds));
                                        retry = true;
                                        retry_projects = true;
                                        if authority_denied || reads.is_empty() {
                                            retry_timer.get_or_insert_with(|| executor.timer(delay));
                                        }
                                        continue;
                                    }
                                    let refresh = matches!(kind, Some("connected" | "reset"))
                                        || (kind == Some("revalidate") && data["live"] != false)
                                        || data["events"].as_array().into_iter().flatten().any(|event| {
                                            event["kind"].as_str().is_some_and(refreshes_catalog)
                                        });
                                    if revoked.is_some() {
                                        load_projects = refresh || projects_pending || retry_projects || refresh_pending;
                                        break;
                                    }
                                    if refresh {
                                        retry_projects = true;
                                        if reads.is_empty() && retry_timer.is_none() {
                                            load_projects = true;
                                            break;
                                        }
                                        if !reads.is_empty() {
                                            refresh_pending = true;
                                        }
                                    }
                                }
                                value = reads.next(), if !reads.is_empty() => {
                                    let Some((part, provisional, result)) = value else { continue; };
                                    if !provisional && part == Part::Projects {
                                        projects_pending = false;
                                    }
                                    if let Err(error) = &result && !provisional {
                                        retry = true;
                                        retry_projects |= part == Part::Projects || refusal(error).is_some();
                                    }
                                    if this.update(cx, |state, cx| {
                                        if !scope.matches(state) || state.cloud_feed.controller_origin != origin {
                                            return;
                                        }
                                        match result {
                                            Ok(value) => {
                                                if state.apply_sidebar_part_checked(part, &value, read, cx).1 {
                                                    cx.notify();
                                                }
                                            }
                                            Err(error) if !provisional => {
                                                state.sidebar_error(part, &error, read, cx);
                                                cx.notify();
                                            }
                                            _ => {}
                                        }
                                    }).is_err() {
                                        return;
                                    }
                                }
                                _ = manual.notified(), if reads.is_empty() => {
                                    load_projects = true;
                                    retry_seconds = 2;
                                    break;
                                }
                                connection = connect => {
                                    opening = None;
                                    if let Some(connection) = connection {
                                        events = Some(connection);
                                    } else {
                                        opening = Some(open_events(&handle, &scope, &executor, &mut event_retry_seconds));
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if !backoff.retry(&handle, &executor).await {
                return;
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::super::watch_retry_tests::{ScriptedRpc, pump, runtime};
    use super::*;
    use gpui::AppContext as _;
    use gpui::TestAppContext;
    use std::time::Duration;
    use zuse_rpc::{ClientFrame, ServerFrame};

    fn sidebar_reply(part: Part, cached: bool) -> Value {
        match part {
            Part::Projects => {
                let mut value = projects(cached, "saved-project");
                value["ownerId"] = json!("owner");
                value
            }
            Part::Workspaces => listed(cached, active(&["saved-task"])),
        }
    }

    fn reply(rpc: &ScriptedRpc, request: &ClientFrame, value: Value) {
        rpc.reply(ServerFrame {
            id: request.id,
            ok: Some(value),
            ..Default::default()
        });
    }

    fn fail(rpc: &ScriptedRpc, request: &ClientFrame, message: &str) {
        rpc.reply(ServerFrame {
            id: request.id,
            err: Some(message.into()),
            ..Default::default()
        });
    }

    fn sidebar_request<'a>(
        requests: &'a [ClientFrame],
        method: &str,
        cached: bool,
    ) -> &'a ClientFrame {
        requests
            .iter()
            .find(|request| {
                request.method.as_deref() == Some(method)
                    && (request.params["cacheOnly"] == true) == cached
            })
            .unwrap_or_else(|| panic!("missing {method} request (cacheOnly {cached})"))
    }

    fn start_sidebar(cx: &mut TestAppContext, client: RpcClient) -> Entity<AppState> {
        cx.new(|cx| {
            let mut state = AppState::new();
            state
                .watch_tasks
                .push(spawn(cx, EngineHandle::from_test_client(client)));
            state
        })
    }

    #[gpui::test]
    fn account_refusal_before_cache_reply_clears_the_shared_sidebar(cx: &mut TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (mut rpc, client) = ScriptedRpc::new();
        let saved = cx.new(|_| AppState::new());
        saved.update(cx, |state, cx| {
            state.apply_cloud_account(json!({"user":{"id":"owner"}}));
            assert!(state.apply_cloud_sidebar_catalog(
                &sidebar_reply(Part::Projects, false),
                &sidebar_reply(Part::Workspaces, false),
                cx
            ));
            assert_eq!(state.cloud_sidebar_workspaces(cx).len(), 1);
        });
        let attached = start_sidebar(cx, client);
        pump(&runtime, cx);
        let auth = sidebar_request(&rpc.requests(), methods::CLOUD_ACCOUNT_STATUS, false).id;
        rpc.reply(ServerFrame {
            id: auth,
            item: Some(json!({"user":{"id":"owner"}})),
            ..Default::default()
        });
        pump(&runtime, cx);
        let requests = rpc.requests();
        let workspaces = sidebar_request(&requests, methods::CLOUD_WORKSPACES, false);
        fail(
            &rpc,
            workspaces,
            &format!("capability error: {CATALOG_SESSION_REFUSED}"),
        );
        pump(&runtime, cx);

        for part in [Part::Projects, Part::Workspaces] {
            reply(
                &rpc,
                sidebar_request(&requests, part.method(), true),
                sidebar_reply(part, true),
            );
        }
        reply(
            &rpc,
            sidebar_request(&requests, methods::CLOUD_PROJECTS, false),
            sidebar_reply(Part::Projects, false),
        );
        pump(&runtime, cx);
        for state in [&saved, &attached] {
            state.read_with(cx, |state, cx| {
                assert!(state.cloud_sidebar_workspaces(cx).is_empty());
                assert!(state.cloud_sidebar_projects(cx).is_empty());
                assert!(state.cloud_sidebar_error(cx).is_some());
            });
        }

        cx.background_executor.advance_clock(Duration::from_secs(2));
        pump(&runtime, cx);
        let requests = rpc.requests();
        for part in [Part::Projects, Part::Workspaces] {
            reply(
                &rpc,
                sidebar_request(&requests, part.method(), false),
                sidebar_reply(part, false),
            );
        }
        pump(&runtime, cx);
        attached.read_with(cx, |state, cx| {
            assert_eq!(state.cloud_sidebar_workspaces(cx).len(), 1);
            assert_eq!(state.cloud_sidebar_projects(cx).len(), 1);
            assert!(state.cloud_sidebar_error(cx).is_none());
        });
    }

    fn sign_in(rpc: &mut ScriptedRpc, runtime: &tokio::runtime::Runtime, cx: &mut TestAppContext) {
        pump(runtime, cx);
        let auth = sidebar_request(&rpc.requests(), methods::CLOUD_ACCOUNT_STATUS, false).id;
        rpc.reply(ServerFrame {
            id: auth,
            item: Some(json!({"user":{"id":"owner"}})),
            ..Default::default()
        });
        pump(runtime, cx);
    }

    fn account_event(rpc: &ScriptedRpc, id: u64, account: &str, data: Value) {
        rpc.reply(ServerFrame {
            id,
            item: Some(json!({"accountId":account,"data":data})),
            ..Default::default()
        });
    }

    fn reply_to_sidebar_reads(rpc: &ScriptedRpc, reads: &[ClientFrame], include_cache: bool) {
        for part in [Part::Projects, Part::Workspaces] {
            reply(
                rpc,
                sidebar_request(reads, part.method(), false),
                sidebar_reply(part, false),
            );
            if include_cache {
                reply(
                    rpc,
                    sidebar_request(reads, part.method(), true),
                    sidebar_reply(part, true),
                );
            }
        }
    }

    #[gpui::test]
    fn a_newer_workspace_read_does_not_hide_an_earlier_project_refusal(cx: &mut TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (mut rpc, client) = ScriptedRpc::new();
        let (mut other, other_client) = ScriptedRpc::new();
        let seeded = cx.new(|_| AppState::new());
        seeded.update(cx, |state, cx| {
            state.apply_cloud_account(json!({"user":{"id":"owner"}}));
            assert!(state.apply_cloud_sidebar_catalog(
                &sidebar_reply(Part::Projects, false),
                &sidebar_reply(Part::Workspaces, false),
                cx,
            ));
        });
        let attached = start_sidebar(cx, client);
        sign_in(&mut rpc, &runtime, cx);
        let reads = rpc.requests();
        for part in [Part::Projects, Part::Workspaces] {
            fail(
                &rpc,
                sidebar_request(&reads, part.method(), false),
                &format!("capability error: {CATALOG_SESSION_REFUSED}"),
            );
            pump(&runtime, cx);
        }

        seeded.update(cx, |state, cx| {
            state
                .watch_tasks
                .push(spawn(cx, EngineHandle::from_test_client(other_client)));
        });
        sign_in(&mut other, &runtime, cx);
        let newer = other.requests();
        reply(
            &other,
            sidebar_request(&newer, methods::CLOUD_WORKSPACES, false),
            sidebar_reply(Part::Workspaces, false),
        );
        pump(&runtime, cx);
        seeded.read_with(cx, |state, cx| {
            assert_eq!(state.cloud_sidebar_projects(cx).len(), 1);
            assert_eq!(state.cloud_sidebar_workspaces(cx).len(), 1);
        });

        reply(
            &rpc,
            sidebar_request(&reads, methods::CLOUD_WORKSPACES, true),
            sidebar_reply(Part::Workspaces, true),
        );
        pump(&runtime, cx);
        for state in [&seeded, &attached] {
            state.read_with(cx, |state, cx| {
                assert!(state.cloud_sidebar_projects(cx).is_empty());
                assert!(state.cloud_sidebar_workspaces(cx).is_empty());
            });
        }
    }

    #[gpui::test]
    fn a_list_refusal_fences_later_reads_already_in_flight(cx: &mut TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (mut first, first_client) = ScriptedRpc::new();
        let (mut second, second_client) = ScriptedRpc::new();

        let seed = |cx: &mut TestAppContext, origin: &str| {
            let state = cx.new(|_| AppState::new());
            state.update(cx, |state, cx| {
                state.apply_cloud_account(json!({"user":{"id":"owner"}}));
                let mut projects = sidebar_reply(Part::Projects, false);
                let mut workspaces = sidebar_reply(Part::Workspaces, false);
                projects["apiOrigin"] = json!(origin);
                workspaces["apiOrigin"] = json!(origin);
                assert!(state.apply_cloud_sidebar_catalog(&projects, &workspaces, cx));
            });
            state
        };
        let saved = seed(cx, "https://cloud.test");
        let elsewhere = seed(cx, "https://other.test");
        let sign_in = |rpc: &mut ScriptedRpc, cx: &mut TestAppContext| {
            pump(&runtime, cx);
            let auth = sidebar_request(&rpc.requests(), methods::CLOUD_ACCOUNT_STATUS, false).id;
            rpc.reply(ServerFrame {
                id: auth,
                item: Some(json!({"user":{"id":"owner"},"apiOrigin":"https://cloud.test"})),
                ..Default::default()
            });
            pump(&runtime, cx);
        };
        let first_state = start_sidebar(cx, first_client);
        sign_in(&mut first, cx);
        let first_reads = first.requests();
        let second_state = start_sidebar(cx, second_client);
        sign_in(&mut second, cx);
        let second_reads = second.requests();

        // Neither reader has received a list that identifies its origin yet.
        fail(
            &first,
            sidebar_request(&first_reads, methods::CLOUD_PROJECTS, false),
            &format!("capability error: {CATALOG_SCOPE_REFUSED}"),
        );
        pump(&runtime, cx);
        reply_to_sidebar_reads(&second, &second_reads, true);
        pump(&runtime, cx);
        for state in [&saved, &first_state, &second_state] {
            state.read_with(cx, |state, cx| {
                assert!(state.cloud_sidebar_projects(cx).is_empty());
                assert!(state.cloud_sidebar_workspaces(cx).is_empty());
            });
        }
        elsewhere.read_with(cx, |state, cx| {
            assert_eq!(state.cloud_sidebar_projects(cx).len(), 1);
            assert_eq!(state.cloud_sidebar_workspaces(cx).len(), 1);
        });

        second_state.update(cx, |state, cx| state.retry_cloud_sidebar(cx));
        pump(&runtime, cx);
        let recovery = second.requests();
        reply_to_sidebar_reads(&second, &recovery, false);
        pump(&runtime, cx);
        saved.read_with(cx, |state, cx| {
            assert_eq!(state.cloud_sidebar_projects(cx).len(), 1);
            assert_eq!(state.cloud_sidebar_workspaces(cx).len(), 1);
        });
    }

    #[gpui::test]
    fn a_revocation_only_event_refreshes_workspaces_and_fences_an_older_reply(
        cx: &mut TestAppContext,
    ) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (mut rpc, client) = ScriptedRpc::new();
        let (mut other, other_client) = ScriptedRpc::new();
        let state = start_sidebar(cx, client);
        sign_in(&mut rpc, &runtime, cx);
        let reads = rpc.requests();
        reply_to_sidebar_reads(&rpc, &reads, true);
        pump(&runtime, cx);

        cx.background_executor.advance_clock(Duration::from_secs(2));
        pump(&runtime, cx);
        let events = sidebar_request(&rpc.requests(), methods::CLOUD_EVENTS, false).id;

        let other_state = start_sidebar(cx, other_client);
        sign_in(&mut other, &runtime, cx);
        let outstanding = other.requests();
        let stale = sidebar_request(&outstanding, methods::CLOUD_WORKSPACES, false);
        // Bind the other reader to the same catalog, but leave its Workspaces read in flight.
        reply(
            &other,
            sidebar_request(&outstanding, methods::CLOUD_PROJECTS, true),
            sidebar_reply(Part::Projects, true),
        );
        pump(&runtime, cx);
        other_state.read_with(cx, |state, cx| {
            assert!(state.cloud_sidebar_workspace("saved-task", cx).is_some());
        });

        account_event(
            &rpc,
            events,
            "owner",
            json!({"type":"events","events":[],"revokedWorkspaceIds":["saved-task"]}),
        );
        pump(&runtime, cx);
        for reader in [&state, &other_state] {
            reader.read_with(cx, |state, cx| {
                assert!(state.cloud_sidebar_workspace("saved-task", cx).is_none());
            });
        }
        let refresh = rpc.requests();
        assert_eq!(refresh.len(), 1, "revocation alone refreshes Workspaces");
        let fresh = sidebar_request(&refresh, methods::CLOUD_WORKSPACES, false);

        reply(
            &other,
            stale,
            listed(false, active(&["saved-task", "kept"])),
        );
        pump(&runtime, cx);
        state.read_with(cx, |state, cx| {
            assert!(state.cloud_sidebar_workspace("saved-task", cx).is_none());
            assert!(state.cloud_sidebar_workspace("kept", cx).is_some());
        });

        // A later fresh list can confirm renewed access to the workspace.
        reply(&rpc, fresh, listed(false, active(&["saved-task", "kept"])));
        pump(&runtime, cx);
        state.read_with(cx, |state, cx| {
            assert!(state.cloud_sidebar_workspace("saved-task", cx).is_some());
        });
    }

    #[gpui::test]
    fn only_typed_list_refusals_clear_saved_rows_without_events(cx: &mut TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (mut rpc, client) = ScriptedRpc::new();
        let state = start_sidebar(cx, client);
        sign_in(&mut rpc, &runtime, cx);
        let reads = rpc.requests();
        for part in [Part::Projects, Part::Workspaces] {
            reply(
                &rpc,
                sidebar_request(&reads, part.method(), true),
                sidebar_reply(part, true),
            );
        }
        reply(
            &rpc,
            sidebar_request(&reads, methods::CLOUD_PROJECTS, false),
            sidebar_reply(Part::Projects, false),
        );
        fail(
            &rpc,
            sidebar_request(&reads, methods::CLOUD_WORKSPACES, false),
            "You do not have access to this workspace.",
        );
        pump(&runtime, cx);
        state.read_with(cx, |state, cx| {
            assert_eq!(state.cloud_sidebar_projects(cx).len(), 1);
            assert_eq!(state.cloud_sidebar_workspaces(cx).len(), 1);
            assert_eq!(state.cloud_sidebar_error(cx), Some(SAVED_LABEL));
        });

        cx.background_executor.advance_clock(Duration::from_secs(2));
        pump(&runtime, cx);
        let retry = rpc.requests();
        let workspaces = sidebar_request(&retry, methods::CLOUD_WORKSPACES, false);
        fail(
            &rpc,
            workspaces,
            &format!("capability error: {CATALOG_SCOPE_REFUSED}"),
        );
        pump(&runtime, cx);
        state.read_with(cx, |state, cx| {
            assert!(state.cloud_sidebar_projects(cx).is_empty());
            assert!(state.cloud_sidebar_workspaces(cx).is_empty());
            assert_eq!(state.cloud_sidebar_error(cx), Some(ACCESS_CHANGED_LABEL));
        });
    }

    #[gpui::test]
    fn a_scoped_event_denial_clears_both_lists_and_reopens_the_feed(cx: &mut TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (mut rpc, client) = ScriptedRpc::new();
        let state = start_sidebar(cx, client);
        sign_in(&mut rpc, &runtime, cx);
        let reads = rpc.requests();
        reply_to_sidebar_reads(&rpc, &reads, true);
        pump(&runtime, cx);
        cx.background_executor.advance_clock(Duration::from_secs(2));
        pump(&runtime, cx);
        let events = sidebar_request(&rpc.requests(), methods::CLOUD_EVENTS, false).id;
        account_event(&rpc, events, "owner", json!({"type":"events","events":[]}));
        state.update(cx, |state, cx| state.retry_cloud_sidebar(cx));
        pump(&runtime, cx);
        let outstanding = rpc.requests();
        sidebar_request(&outstanding, methods::CLOUD_WORKSPACES, false);
        sidebar_request(&outstanding, methods::CLOUD_PROJECTS, false);

        let denied = json!({"type":"error","status":403,"code":"organization_access_denied","cacheRevoked":true});
        account_event(&rpc, events, "other", denied.clone());
        pump(&runtime, cx);
        state.read_with(cx, |state, cx| {
            assert_eq!(state.cloud_sidebar_workspaces(cx).len(), 1)
        });
        account_event(&rpc, events, "owner", denied);
        pump(&runtime, cx);
        state.read_with(cx, |state, cx| {
            assert!(state.cloud_sidebar_workspaces(cx).is_empty());
            assert!(state.cloud_sidebar_projects(cx).is_empty());
            assert!(state.cloud_sidebar_error(cx).is_some());
        });
        cx.background_executor.advance_clock(Duration::from_secs(1));
        pump(&runtime, cx);
        assert!(rpc.requests().is_empty());
        cx.background_executor.advance_clock(Duration::from_secs(1));
        pump(&runtime, cx);
        let reads = rpc.requests();
        let replacement = sidebar_request(&reads, methods::CLOUD_EVENTS, false).id;
        assert_ne!(replacement, events);
        account_event(
            &rpc,
            replacement,
            "owner",
            json!({"type":"revalidate","live":false}),
        );
        reply_to_sidebar_reads(&rpc, &reads, false);
        pump(&runtime, cx);
        state.read_with(cx, |state, cx| {
            assert_eq!(state.cloud_sidebar_projects(cx).len(), 1);
            assert_eq!(state.cloud_sidebar_workspaces(cx).len(), 1);
            assert!(state.cloud_sidebar_error(cx).is_none());
        });
    }

    #[gpui::test]
    fn event_reconnect_does_not_postpone_the_sidebar_project_retry(cx: &mut TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (mut rpc, client) = ScriptedRpc::new();
        let state = start_sidebar(cx, client);
        sign_in(&mut rpc, &runtime, cx);
        let reads = rpc.requests();
        reply_to_sidebar_reads(&rpc, &reads, true);
        pump(&runtime, cx);
        cx.background_executor.advance_clock(Duration::from_secs(2));
        pump(&runtime, cx);
        let events = sidebar_request(&rpc.requests(), methods::CLOUD_EVENTS, false).id;
        account_event(&rpc, events, "owner", json!({"type":"events","events":[]}));
        state.update(cx, |state, cx| state.retry_cloud_sidebar(cx));
        pump(&runtime, cx);

        for wait in [2, 1] {
            let reads = rpc.requests();
            fail(
                &rpc,
                sidebar_request(&reads, methods::CLOUD_PROJECTS, false),
                "Cloud service is unavailable.",
            );
            reply(
                &rpc,
                sidebar_request(&reads, methods::CLOUD_WORKSPACES, false),
                sidebar_reply(Part::Workspaces, false),
            );
            pump(&runtime, cx);
            cx.background_executor
                .advance_clock(Duration::from_secs(wait));
            pump(&runtime, cx);
        }
        assert!(rpc.requests().is_empty());
        account_event(
            &rpc,
            events,
            "owner",
            json!({"type":"closed","cacheRevoked":true}),
        );
        pump(&runtime, cx);
        state.read_with(cx, |state, cx| {
            assert_eq!(state.cloud_sidebar_workspaces(cx).len(), 1);
        });
        cx.background_executor.advance_clock(Duration::from_secs(2));
        pump(&runtime, cx);
        let reconnect = rpc.requests();
        let replacement = sidebar_request(&reconnect, methods::CLOUD_EVENTS, false).id;
        assert_ne!(replacement, events);
        assert_eq!(
            reconnect.len(),
            1,
            "the list retry is still one second away"
        );
        account_event(
            &rpc,
            replacement,
            "owner",
            json!({"type":"revalidate","live":false}),
        );
        pump(&runtime, cx);
        assert!(rpc.requests().is_empty());
        cx.background_executor.advance_clock(Duration::from_secs(1));
        pump(&runtime, cx);
        sidebar_request(&rpc.requests(), methods::CLOUD_PROJECTS, false);
    }

    #[test]
    fn sidebar_refreshes_only_on_kinds_the_server_sends() {
        for kind in [
            "workspace",
            "environment",
            "github",
            "connection",
            "authentication",
        ] {
            assert!(refreshes_catalog(kind), "{kind}");
        }
        // Hints for other views, and kinds no server has ever sent.
        for kind in [
            "billing",
            "machine-image",
            "conversation",
            "task-command-progress",
            "project",
            "image-catalog",
            "project-catalog",
        ] {
            assert!(!refreshes_catalog(kind), "{kind}");
        }
    }
    /// A chat created here keeps its created-row retention through a failed
    /// archive, and leaves with everything else when access is denied.
    #[gpui::test]
    fn created_rows_survive_a_failed_archive_and_go_with_denied_access(
        cx: &mut gpui::TestAppContext,
    ) {
        let context = json!({"accountId":"owner","organizationId":null,"ownerId":"owner","projects":[{"projectId":"cloud-project","repositoryIdentity":"github.com/o/app"}]});
        let empty = json!({"accountId":"owner","organizationId":null,"workspaces":[]});
        let state = cx.new(|_| AppState::new());
        state.update(cx, |state, cx| {
            state.apply_cloud_account(json!({"user":{"id":"owner"},"orgId":null}));
            assert!(state.apply_cloud_sidebar_catalog(&context, &empty, cx));
            state.note_created_cloud_workspace(
                &json!({"workspaceId":"fresh","initialSessionId":"fresh-session"}),
                &json!({"projectId":"cloud-project","firstMessage":"hi"}),
                cx,
            );
            assert!(state.cloud_sidebar_workspace("fresh", cx).is_some());
            // Archive, then it fails: the row is back as a created row...
            let archive = state.begin_cloud_sidebar_archive("fresh", cx).unwrap();
            assert!(state.cloud_sidebar_workspace("fresh", cx).is_none());
            archive.settle(false, cx);
            assert_eq!(state.cloud_sidebar_workspaces(cx).len(), 1);
            // ...so a list that doesn't have it yet still keeps it.
            assert!(state.apply_cloud_sidebar_catalog(&context, &empty, cx));
            assert!(
                state.cloud_sidebar_workspace("fresh", cx).is_some(),
                "a failed archive keeps the created row's retention"
            );
            // A successful archive does not bring it back.
            let archive = state.begin_cloud_sidebar_archive("fresh", cx).unwrap();
            archive.settle(true, cx);
            assert!(state.apply_cloud_sidebar_catalog(&context, &empty, cx));
            assert!(state.cloud_sidebar_workspace("fresh", cx).is_none());
            // Access denied: a created row goes with the rest.
            state.note_created_cloud_workspace(
                &json!({"workspaceId":"other","initialSessionId":"other-session"}),
                &json!({"projectId":"cloud-project","firstMessage":"hi"}),
                cx,
            );
            assert!(state.cloud_sidebar_workspace("other", cx).is_some());
            let read = state.begin_cloud_sidebar_read(cx);
            state.sidebar_error(
                Part::Workspaces,
                &RpcError::Capability(CATALOG_SCOPE_REFUSED.into()),
                read,
                cx,
            );
            assert!(state.cloud_sidebar_workspace("other", cx).is_none());
            assert!(state.cloud_sidebar_workspaces(cx).is_empty());
        });
    }
    /// The answer to an archive lands in the account it was sent for, after
    /// the app moved on to another. Settled against whichever account is in
    /// front, a refused archive left the row hidden for the session.
    #[gpui::test]
    fn an_archive_answered_after_an_account_switch_settles_its_own_account(
        cx: &mut gpui::TestAppContext,
    ) {
        let context = |account: &str| json!({"accountId":account,"organizationId":null,"ownerId":account,"apiOrigin":"https://cloud.test","projects":[]});
        let list = |account: &str| json!({"accountId":account,"organizationId":null,"apiOrigin":"https://cloud.test","workspaces":[{"workspaceId":"task","state":"ready"}]});
        let state = cx.new(|_| AppState::new());
        let sign_in = |account: &str, state: &mut AppState, cx: &mut Context<AppState>| {
            state.apply_cloud_account(json!({"user":{"id":account},"orgId":null}));
            assert!(state.apply_cloud_sidebar_catalog(&context(account), &list(account), cx));
        };
        state.update(cx, |state, cx| {
            sign_in("owner", state, cx);
            let refused = state.begin_cloud_sidebar_archive("task", cx).unwrap();
            sign_in("other", state, cx);
            let other = state.begin_cloud_sidebar_archive("task", cx).unwrap();
            refused.settle(false, cx);
            assert!(
                state.cloud_sidebar_workspace("task", cx).is_none(),
                "the other account's archive still waits for its own answer"
            );
            sign_in("owner", state, cx);
            assert!(
                state.cloud_sidebar_workspace("task", cx).is_some(),
                "the refused archive is taken back"
            );
            // An accepted one taken back by Undo is listed again at once.
            other.settle(true, cx);
            let accepted = state.begin_cloud_sidebar_archive("task", cx).unwrap();
            accepted.clone().settle(true, cx);
            assert!(state.cloud_sidebar_workspace("task", cx).is_none());
            accepted.take_back(cx);
            assert!(state.cloud_sidebar_workspace("task", cx).is_some());
        });
    }
    /// REGRESSION GUARD (2026-12-31): a chat archived while it was open stayed
    /// out of every list after Unarchive in Settings, until the app restarted.
    #[gpui::test]
    fn a_restored_chat_is_listed_again(cx: &mut gpui::TestAppContext) {
        let list = json!({"accountId":"owner","organizationId":null,"apiOrigin":"https://cloud.test","workspaces":[{"workspaceId":"task","state":"ready"}]});
        let state = cx.new(|_| AppState::new());
        state.update(cx, |state, cx| {
            state.apply_cloud_account(json!({"user":{"id":"owner"},"orgId":null}));
            let read = state.begin_cloud_sidebar_read(cx);
            assert!(state.apply_sidebar_part(Part::Workspaces, &list, read, cx));
            // Asked for before the archive, answered after it.
            let early = state.begin_cloud_sidebar_read(cx);
            assert!(state.end_cloud_conversation("task", crate::state::Ended::Archived, cx));
            assert!(state.apply_sidebar_part(Part::Workspaces, &list, early, cx));
            assert!(state.cloud_sidebar_workspace("task", cx).is_none());
            // A saved copy proves nothing either.
            let mut saved = list.clone();
            saved["provisional"] = json!(true);
            let read = state.begin_cloud_sidebar_read(cx);
            state.apply_sidebar_part(Part::Workspaces, &saved, read, cx);
            assert!(state.cloud_sidebar_workspace("task", cx).is_none());
            // Restored in Settings or on another device: the next list says so.
            let read = state.begin_cloud_sidebar_read(cx);
            assert!(state.apply_sidebar_part(Part::Workspaces, &list, read, cx));
            assert!(state.cloud_sidebar_workspace("task", cx).is_some());
            // A deleted computer never comes back.
            assert!(state.end_cloud_conversation("task", crate::state::Ended::Deleted, cx));
            let read = state.begin_cloud_sidebar_read(cx);
            assert!(state.apply_sidebar_part(Part::Workspaces, &list, read, cx));
            assert!(state.cloud_sidebar_workspace("task", cx).is_none());
        });
    }
    /// Two computers signed in to one account read one catalog: what either
    /// changes, the other shows, and the other's observers hear about it.
    #[gpui::test]
    fn computers_in_one_scope_share_one_catalog(cx: &mut gpui::TestAppContext) {
        let context = json!({"accountId":"owner","organizationId":null,"ownerId":"owner","apiOrigin":"https://cloud.test","projects":[{"projectId":"p","repositoryIdentity":"github.com/o/p"}]});
        let list = json!({"accountId":"owner","organizationId":null,"apiOrigin":"https://cloud.test","workspaces":[{"workspaceId":"task","projectId":"p","state":"ready"}]});
        let seeded = |cx: &mut gpui::TestAppContext| {
            let state = cx.new(|_| AppState::new());
            state.update(cx, |state, cx| {
                state.apply_cloud_account(json!({"user":{"id":"owner"},"orgId":null}));
                assert!(state.apply_cloud_sidebar_catalog(&context, &list, cx));
            });
            state
        };
        let (first, second) = (seeded(cx), seeded(cx));
        let heard = std::rc::Rc::new(std::cell::Cell::new(0));
        let _watch = cx.update(|cx| {
            let heard = heard.clone();
            cx.observe(&second, move |_, _| heard.set(heard.get() + 1))
        });
        cx.run_until_parked();
        heard.set(0);
        first.update(cx, |state, cx| {
            assert!(state.begin_cloud_sidebar_archive("task", cx).is_some());
            state.note_created_cloud_workspace(
                &json!({"workspaceId":"new","initialSessionId":"s"}),
                &json!({"projectId":"p","firstMessage":"hi"}),
                cx,
            );
        });
        cx.run_until_parked();
        assert!(heard.get() > 0, "the other computer's observers are told");
        second.read_with(cx, |state, cx| {
            let ids: Vec<_> = state
                .cloud_sidebar_workspaces(cx)
                .iter()
                .map(|row| row["workspaceId"].clone())
                .collect();
            assert_eq!(ids, [json!("new")]);
            assert!(state.cloud_sidebar_archive_pending("task", cx));
        });
        // The other computer's own list, asked for before the archive was
        // confirmed, still cannot bring the row back.
        second.update(cx, |state, cx| {
            assert!(state.apply_cloud_sidebar_catalog(&context, &list, cx));
            assert!(state.cloud_sidebar_workspace("task", cx).is_none());
        });
    }
    /// Lists are taken only from this account and organization, and a saved
    /// list from another API does not replace a fresh one.
    #[gpui::test]
    fn lists_for_another_account_organization_or_api_are_refused(cx: &mut gpui::TestAppContext) {
        let state = cx.new(|_| AppState::new());
        state.update(cx, |state, cx| {
            state.apply_cloud_account(json!({"user":{"id":"another"},"orgId":null}));
            let read = state.begin_cloud_sidebar_read(cx);
            assert!(!state.apply_sidebar_part(
                Part::Projects,
                &projects(true, "wrong-account"),
                read,
                cx
            ));
            state.apply_cloud_account(json!({"user":{"id":"owner"},"orgId":null}));
            let read = state.begin_cloud_sidebar_read(cx);
            assert!(state.apply_sidebar_part(
                Part::Projects,
                &projects(false, "current"),
                read,
                cx
            ));
            let mut wrong = projects(true, "other-api");
            wrong["apiOrigin"] = json!("https://other.test");
            assert!(!state.apply_sidebar_part(Part::Projects, &wrong, read, cx));
            assert_eq!(state.cloud_sidebar_projects(cx)[0]["projectId"], "current");
            state.apply_cloud_account(json!({"user":{"id":"owner"},"orgId":"organization"}));
            assert!(state.cloud_sidebar_projects(cx).is_empty());
            assert!(!state.apply_sidebar_part(Part::Workspaces, &workspaces(true), read, cx));
        });
    }

    fn scope(account: &str, organization: Option<&str>, origin: &str) -> CloudSidebarScope {
        CloudSidebarScope {
            origin: origin.into(),
            account: Scope {
                account: account.into(),
                organization: organization.map(Into::into),
            },
        }
    }
    fn owner() -> CloudSidebarScope {
        scope("owner", None, "https://cloud.test")
    }
    fn projects(provisional: bool, name: &str) -> Value {
        json!({"accountId":"owner","organizationId":null,"apiOrigin":"https://cloud.test","provisional":provisional,"data":{"projects":[{"projectId":name,"repositoryIdentity":"github.com/o/p","canCreate":true}]}})
    }
    fn workspaces(provisional: bool) -> Value {
        json!({"accountId":"owner","organizationId":null,"apiOrigin":"https://cloud.test","provisional":provisional,"workspaces":[{"workspaceId":"saved","state":"paused","initialSessionId":"session"}]})
    }
    fn listed(provisional: bool, rows: Value) -> Value {
        json!({"accountId":"owner","organizationId":null,"apiOrigin":"https://cloud.test","provisional":provisional,"workspaces":rows})
    }
    fn active(ids: &[&str]) -> Value {
        Value::Array(
            ids.iter()
                .map(|id| json!({"workspaceId":id,"state":"paused","initialSessionId":id}))
                .collect(),
        )
    }
    fn ids(catalogs: &CloudCatalogs, scope: &CloudSidebarScope) -> Vec<String> {
        catalogs
            .catalog(scope)
            .map(Catalog::workspaces)
            .unwrap_or_default()
            .iter()
            .filter_map(|row| row["workspaceId"].as_str().map(str::to_owned))
            .collect()
    }
    fn offline() -> RpcError {
        RpcError::Transport("offline".into())
    }

    /// Two computers read the account list; the one asked for later lands
    /// first. The earlier one is older news and changes nothing, whatever
    /// it lists: it neither drops a chat nor brings one back.
    #[test]
    fn lists_from_two_computers_keep_the_newest_read_in_either_order() {
        let mut catalogs = CloudCatalogs::default();
        let (laptop, server) = (catalogs.begin_read(), catalogs.begin_read());
        assert!(catalogs.apply(
            &owner(),
            Part::Workspaces,
            &listed(false, active(&["a", "b"])),
            server
        ));
        assert!(!catalogs.apply(
            &owner(),
            Part::Workspaces,
            &listed(false, active(&["a"])),
            laptop
        ));
        assert_eq!(ids(&catalogs, &owner()), ["a", "b"]);
        let later = catalogs.begin_read();
        assert!(catalogs.apply(
            &owner(),
            Part::Workspaces,
            &listed(false, active(&["a"])),
            later
        ));
        assert_eq!(ids(&catalogs, &owner()), ["a"]);
        // Each part keeps its own order.
        assert!(catalogs.apply(&owner(), Part::Projects, &projects(false, "p"), laptop));
    }

    /// A cloud Intern's computer (its coordinator's home) is never a chat:
    /// not in Threads or a project's chats, whether a fresh list, a saved
    /// one or its own create brought it.
    #[test]
    fn a_intern_computer_never_lists_as_a_chat() {
        let intern = json!({"workspaceId":"intern-computer","state":"ready","initialSessionId":"s",
            "projectId":"p","title":"Release captain","computerPurpose":"intern","internId":"captain"});
        let mut rows = active(&["chat"]);
        rows.as_array_mut().unwrap().push(intern.clone());
        let mut catalogs = CloudCatalogs::default();
        let saved = catalogs.begin_read();
        catalogs.apply(
            &owner(),
            Part::Workspaces,
            &listed(true, rows.clone()),
            saved,
        );
        assert_eq!(ids(&catalogs, &owner()), ["chat"]);
        let fresh = catalogs.begin_read();
        catalogs.apply(&owner(), Part::Workspaces, &listed(false, rows), fresh);
        assert_eq!(ids(&catalogs, &owner()), ["chat"]);
        catalogs.note_created(&owner(), intern);
        assert_eq!(ids(&catalogs, &owner()), ["chat"]);
    }

    /// A created chat listed by a newer read is not dropped by an older one
    /// that never saw it.
    #[test]
    fn a_stale_computer_list_cannot_drop_a_created_chat() {
        let mut catalogs = CloudCatalogs::default();
        let stale = catalogs.begin_read();
        catalogs.note_created(
            &owner(),
            json!({"workspaceId":"new","state":"provisioning"}),
        );
        let fresh = catalogs.begin_read();
        catalogs.apply(
            &owner(),
            Part::Workspaces,
            &listed(false, active(&["new"])),
            fresh,
        );
        assert!(!catalogs.apply(
            &owner(),
            Part::Workspaces,
            &listed(false, active(&[])),
            stale
        ));
        assert_eq!(ids(&catalogs, &owner()), ["new"]);
    }

    /// Access refused: the catalog empties, answers to reads already in
    /// flight (on any computer) cannot refill it, and a later read can.
    #[test]
    fn a_denial_drops_reads_in_flight_but_not_later_ones() {
        let mut catalogs = CloudCatalogs::default();
        let (denied, other) = (catalogs.begin_read(), catalogs.begin_read());
        catalogs.apply(&owner(), Part::Projects, &projects(true, "cached"), denied);
        catalogs.apply(&owner(), Part::Workspaces, &workspaces(true), denied);
        catalogs.fail(&owner(), Part::Projects, Some(ACCESS_CHANGED_LABEL), other);
        let catalog = catalogs.catalog(&owner()).unwrap();
        assert!(catalog.projects.is_empty() && catalog.workspaces().is_empty());
        assert!(!catalogs.apply(&owner(), Part::Projects, &projects(true, "late"), denied));
        assert!(!catalogs.apply(&owner(), Part::Workspaces, &workspaces(false), other));
        let later = catalogs.begin_read();
        assert!(catalogs.apply(&owner(), Part::Projects, &projects(false, "back"), later));
    }

    #[test]
    fn an_archive_rollback_cannot_restore_a_row_after_a_scope_refusal() {
        let mut catalogs = CloudCatalogs::default();
        let scope = owner();
        let read = catalogs.begin_read();
        catalogs.apply(
            &scope,
            Part::Workspaces,
            &listed(false, active(&["saved"])),
            read,
        );
        let archive = catalogs.begin_archive(&scope, "saved").unwrap();
        let refusal = catalogs.begin_read();
        catalogs.fail(
            &scope,
            Part::Workspaces,
            Some(ACCESS_CHANGED_LABEL),
            refusal,
        );
        catalogs.settle_archive(&scope, "saved", archive, false);
        catalogs.note_created(
            &scope,
            json!({"workspaceId":"late-create","state":"paused"}),
        );
        assert!(ids(&catalogs, &scope).is_empty());
    }

    /// A read that failed because the computer it went through is asleep,
    /// offline or reconnecting keeps the saved list and says so. Only the
    /// account API refusing the session or scope reads as access changed.
    #[test]
    fn a_sleeping_or_unreachable_computer_is_not_a_change_of_access() {
        use zuse_engine::cloud::environment::{PAUSED_MESSAGE, PAUSING_MESSAGE};
        for error in [
            RpcError::Failed(PAUSED_MESSAGE.into()),
            RpcError::Failed(PAUSING_MESSAGE.into()),
            RpcError::Closed,
            RpcError::Transport("Reconnecting".into()),
            RpcError::Capability("workspace_not_found".into()),
            RpcError::Failed("Cloud sidebar request timed out.".into()),
        ] {
            assert!(refusal(&error).is_none(), "{error:?}");
            let mut catalogs = CloudCatalogs::default();
            let read = catalogs.begin_read();
            catalogs.apply(&owner(), Part::Projects, &projects(false, "saved"), read);
            catalogs.apply(&owner(), Part::Workspaces, &workspaces(false), read);
            let failed = catalogs.begin_read();
            catalogs.fail(&owner(), Part::Workspaces, refusal(&error), failed);
            let catalog = catalogs.catalog(&owner()).unwrap();
            assert_eq!(catalog.error.as_deref(), Some(SAVED_LABEL), "{error:?}");
            assert_eq!(catalog.projects[0]["projectId"], "saved");
            assert_eq!(catalog.workspaces()[0]["workspaceId"], "saved");
            assert!(catalog.denied_through.is_none());
            // The next read lands and clears the note.
            let next = catalogs.begin_read();
            assert!(catalogs.apply(&owner(), Part::Workspaces, &workspaces(false), next));
            assert!(catalogs.catalog(&owner()).unwrap().error.is_none());
        }
    }

    #[test]
    fn independent_projects_survive_workspace_failure_and_late_cache_cannot_replace_fresh() {
        let mut catalogs = CloudCatalogs::default();
        let read = catalogs.begin_read();
        assert!(catalogs.apply(&owner(), Part::Projects, &projects(true, "cached"), read));
        let projects_of =
            |catalogs: &CloudCatalogs| catalogs.catalog(&owner()).unwrap().projects.clone();
        assert_eq!(projects_of(&catalogs)[0]["canCreate"], false);
        catalogs.fail(&owner(), Part::Workspaces, refusal(&offline()), read);
        assert_eq!(projects_of(&catalogs)[0]["projectId"], "cached");
        assert_eq!(projects_of(&catalogs)[0]["accountId"], "owner");
        assert!(catalogs.apply(&owner(), Part::Projects, &projects(false, "fresh"), read));
        assert!(!catalogs.apply(&owner(), Part::Projects, &projects(true, "old"), read));
        assert_eq!(projects_of(&catalogs)[0]["projectId"], "fresh");
        assert!(catalogs.catalog(&owner()).unwrap().stale());
    }

    /// A turn that finishes while its chat is in front is seen as it ends;
    /// one that finishes out of sight stays unseen after its view closes.
    #[test]
    fn a_turn_is_unseen_only_when_it_finishes_out_of_sight() {
        let mut catalogs = CloudCatalogs::default();
        let working = CloudLiveActivity {
            working: true,
            ..Default::default()
        };
        assert!(catalogs.report_activity("w", 1, Some(working), true));
        assert!(catalogs.report_activity("w", 1, Some(Default::default()), true));
        assert!(!catalogs.activity("w").unseen);
        catalogs.report_activity("w", 1, Some(working), false);
        catalogs.report_activity("w", 1, Some(Default::default()), false);
        catalogs.report_activity("w", 1, None, false);
        let activity = catalogs.activity("w");
        assert!(activity.unseen && activity.live.is_none());
        assert!(catalogs.mark_seen("w"));
        assert_eq!(catalogs.activity("w"), Default::default());
        // Two conversations of one chat: working while either is.
        catalogs.report_activity("w", 1, Some(working), false);
        catalogs.report_activity("w", 2, Some(Default::default()), false);
        assert!(catalogs.activity("w").live.unwrap().working);
    }
}
