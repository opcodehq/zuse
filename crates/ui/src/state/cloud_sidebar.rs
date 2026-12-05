//! Scoped read-only sidebar metadata. Saved rows are provisional, never compute authority.
//!
//! The app keeps one catalog per cloud scope (API origin, account and
//! organization). Every connected computer signed in to a scope reads and
//! feeds that one catalog, so an archive, a created chat or a fresh list
//! made through any of them is what all of them show.
use super::*;
use futures::StreamExt;
use serde_json::{Value, json};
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
fn read_catalogs(cx: &App) -> Option<&CloudCatalogs> {
    Some(cx.try_global::<SharedCatalogs>()?.0.read(cx))
}
/// One scope's catalog.
#[derive(Default)]
struct Catalog {
    projects: Vec<Value>,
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
    error: Option<String>,
    /// Bumped whenever a fresh workspace list lands (after a `workspace`
    /// account event) or a task is archived here, so views of archived
    /// tasks reload without polling.
    workspaces_revision: u64,
    /// Tasks archived from this sidebar, by workspace id. They stay out of
    /// every list (saved, fresh, or refreshed by a hint) until a fresh list
    /// shows the server recorded the archive, so a list read before the
    /// archive landed cannot put the row back.
    pending_archive: HashMap<String, PendingArchive>,
    /// Chats this app just created, by workspace id, until a fresh list has
    /// them. The account list is read on events; one read before the create
    /// landed (or no event at all) must not leave a new chat out of the
    /// sidebar after its pending row is gone.
    created: Vec<CreatedWorkspace>,
    /// The computers that fed this catalog, first one first.
    readers: Vec<gpui::WeakEntity<AppState>>,
}
/// What one computer's state needs to feed and read the shared catalogs.
#[derive(Default)]
pub(super) struct Feed {
    /// The API this computer's lists come from. With its account, it names
    /// the catalog the computer reads.
    origin: Option<String>,
    loading: bool,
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
/// A chat the server confirmed creating, shown until a fresh list has it.
struct CreatedWorkspace {
    row: Value,
    at: std::time::Instant,
}
/// How long a created chat stays listed while fresh lists still omit it.
/// Lists normally catch up within one read; past this the server's list
/// wins (the chat was deleted elsewhere, say).
const CREATED_CONFIRM_WINDOW: std::time::Duration = std::time::Duration::from_secs(120);
/// A task hidden while its archive is in flight or not yet listed.
struct PendingArchive {
    /// The row as it was listed, restored if the archive fails.
    row: Value,
    /// When the server acknowledged the archive. Until then the row is
    /// always hidden; afterwards for at most [`ARCHIVE_CONFIRM_WINDOW`].
    acknowledged: Option<std::time::Instant>,
}
/// How long an acknowledged archive keeps hiding a row that fresh lists still
/// show as active. Lists normally catch up within seconds; past this the
/// server's list wins.
const ARCHIVE_CONFIRM_WINDOW: std::time::Duration = std::time::Duration::from_secs(60);
fn archived_row(row: &Value) -> bool {
    matches!(
        row["state"].as_str(),
        Some("deleted" | "archived" | "archiving")
    ) || matches!(row["desiredState"].as_str(), Some("deleted" | "archived"))
}
fn access_denied(error: &RpcError) -> bool {
    matches!(error,RpcError::Capability(code) if code=="workspace_access_denied"||code=="workspace_not_found")
        || matches!(error,RpcError::Failed(message) if matches!(message.as_str(),"You do not have access to this workspace."|"Cloud could not verify your session. Reconnect in Settings → General."))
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
    /// Listed rows and the created chats no list has yet.
    fn workspaces(&self) -> Vec<Value> {
        let mut rows = self.workspaces.clone();
        rows.extend(self.unlisted_created().cloned());
        rows
    }
    fn workspace(&self, workspace: &str) -> Option<&Value> {
        self.workspaces
            .iter()
            .find(|row| row["workspaceId"].as_str() == Some(workspace))
            .or_else(|| {
                self.unlisted_created()
                    .find(|row| row["workspaceId"].as_str() == Some(workspace))
            })
    }
    /// Created chats the current list does not have yet.
    fn unlisted_created(&self) -> impl Iterator<Item = &Value> {
        self.created
            .iter()
            .map(|created| &created.row)
            .filter(|row| {
                !self
                    .workspaces
                    .iter()
                    .any(|listed| listed["workspaceId"] == row["workspaceId"])
                    && !row["workspaceId"]
                        .as_str()
                        .is_some_and(|id| self.pending_archive.contains_key(id))
            })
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
    /// A list of `part` for `scope`, asked for at `read`. Whichever computer
    /// fetched it, the newest read wins: a list asked for before the one
    /// already shown is dropped, so a slow or stale computer cannot bring
    /// back an archived row or drop a created one. False when it was refused.
    fn apply(&mut self, scope: &CloudSidebarScope, part: Part, value: &Value, read: Read) -> bool {
        let owner = scope.account.owner();
        let catalog = self.catalog_mut(scope);
        if catalog.denied_through.is_some_and(|denied| read <= denied) {
            return false;
        }
        let provisional = value["provisional"] == true;
        if provisional && catalog.fresh(part) {
            return false;
        }
        if !provisional && read < catalog.applied[part.index()] {
            return false;
        }
        if provisional && value["cacheMiss"] == true {
            return true;
        }
        let rows = match part {
            Part::Projects => value["data"]["projects"]
                .as_array()
                .or_else(|| value["projects"].as_array()),
            Part::Workspaces => value["workspaces"].as_array(),
        };
        let Some(rows) = rows else {
            return false;
        };
        if !provisional {
            catalog.applied[part.index()] = read;
        }
        match part {
            Part::Projects => {
                catalog.projects = rows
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
                catalog.projects_fresh = !provisional;
            }
            Part::Workspaces => {
                catalog.workspaces_loaded = true;
                // A fresh list confirms an acknowledged archive once it no
                // longer lists the task as active; one still unconfirmed past
                // its window yields to the server's list.
                if !provisional {
                    catalog.pending_archive.retain(|workspace, pending| {
                        let Some(acknowledged) = pending.acknowledged else {
                            return true;
                        };
                        let active = rows.iter().any(|row| {
                            row["workspaceId"].as_str() == Some(workspace.as_str())
                                && !archived_row(row)
                        });
                        active && acknowledged.elapsed() < ARCHIVE_CONFIRM_WINDOW
                    });
                }
                // A fresh list that has a created chat takes over its row;
                // one still missing it keeps the row for a while.
                if !provisional {
                    catalog.created.retain(|created| {
                        let listed = rows
                            .iter()
                            .any(|row| row["workspaceId"] == created.row["workspaceId"]);
                        !listed && created.at.elapsed() < CREATED_CONFIRM_WINDOW
                    });
                }
                let pending = &catalog.pending_archive;
                catalog.workspaces = rows
                    .iter()
                    .filter(|row| {
                        !archived_row(row)
                            && !row["workspaceId"]
                                .as_str()
                                .is_some_and(|id| pending.contains_key(id))
                    })
                    .cloned()
                    .collect();
                catalog.workspaces_fresh = !provisional;
                if !provisional {
                    catalog.bump();
                }
            }
        }
        if !provisional && catalog.projects_fresh && catalog.workspaces_fresh {
            catalog.error = None;
        }
        true
    }
    /// The read of `part` at `read` failed. A failure older than the list
    /// already shown changes nothing.
    fn fail(&mut self, scope: &CloudSidebarScope, part: Part, error: &RpcError, read: Read) {
        let catalog = self.catalog_mut(scope);
        if read < catalog.applied[part.index()] {
            return;
        }
        match part {
            Part::Projects => catalog.projects_fresh = false,
            Part::Workspaces => catalog.workspaces_fresh = false,
        }
        catalog.error = Some(
            if access_denied(error) {
                "Cloud access changed. Reconnect in Settings → General."
            } else {
                "Showing saved cloud items. Reconnecting…"
            }
            .into(),
        );
        if access_denied(error) {
            catalog.projects.clear();
            catalog.workspaces.clear();
            catalog.created.clear();
            catalog.denied_through = catalog.denied_through.max(Some(read));
            catalog.projects_fresh = false;
            catalog.workspaces_fresh = false;
        }
    }
    fn revoke(&mut self, scope: &CloudSidebarScope, revoked: &[Value]) {
        if let Some(catalog) = self.catalogs.get_mut(scope) {
            catalog
                .workspaces
                .retain(|row| !revoked.iter().any(|id| row["workspaceId"] == *id));
        }
    }
    fn note_created(&mut self, scope: &CloudSidebarScope, row: Value) {
        let catalog = self.catalog_mut(scope);
        catalog
            .created
            .retain(|created| created.row["workspaceId"] != row["workspaceId"]);
        catalog.created.push(CreatedWorkspace {
            row,
            at: std::time::Instant::now(),
        });
    }
    fn set_title(&mut self, scope: &CloudSidebarScope, workspace: &str, update: &Value) {
        let Some(catalog) = self.catalogs.get_mut(scope) else {
            return;
        };
        for row in catalog
            .workspaces
            .iter_mut()
            .chain(catalog.created.iter_mut().map(|created| &mut created.row))
        {
            if row["workspaceId"].as_str() == Some(workspace)
                && row["revision"].as_i64() <= update["revision"].as_i64()
            {
                row["title"] = update["title"].clone();
                row["renamedTitle"] = update["renamedTitle"].clone();
                row["revision"] = update["revision"].clone();
            }
        }
    }
    /// Archiving `workspace` starts: drop its row at once and keep it out of
    /// every list until the server confirms. False when it is not listed.
    fn begin_archive(&mut self, scope: &CloudSidebarScope, workspace: &str) -> bool {
        let Some(catalog) = self.catalogs.get_mut(scope) else {
            return false;
        };
        let listed = catalog
            .workspaces
            .iter()
            .position(|row| row["workspaceId"].as_str() == Some(workspace));
        let row = match listed {
            Some(index) => catalog.workspaces.remove(index),
            // A chat created here that no list has yet. Its created record
            // stays (hidden while the archive is pending), so a failed
            // archive brings it back with its original retention.
            None => {
                let Some(created) = catalog
                    .created
                    .iter()
                    .find(|created| created.row["workspaceId"].as_str() == Some(workspace))
                else {
                    return false;
                };
                created.row.clone()
            }
        };
        catalog.pending_archive.insert(
            workspace.to_owned(),
            PendingArchive {
                row,
                acknowledged: None,
            },
        );
        catalog.bump();
        true
    }
    /// The server accepted the archive. The row stays hidden until a fresh
    /// list no longer shows it active.
    fn acknowledge_archive(&mut self, scope: &CloudSidebarScope, workspace: &str) {
        let Some(catalog) = self.catalogs.get_mut(scope) else {
            return;
        };
        if let Some(pending) = catalog.pending_archive.get_mut(workspace) {
            pending.acknowledged = Some(std::time::Instant::now());
        }
        // Archived for good: a created record must not bring it back.
        catalog
            .created
            .retain(|created| created.row["workspaceId"].as_str() != Some(workspace));
        catalog.bump();
    }
    /// The archive failed: put the row back unless a list already has it.
    fn fail_archive(&mut self, scope: &CloudSidebarScope, workspace: &str) -> bool {
        let Some(catalog) = self.catalogs.get_mut(scope) else {
            return false;
        };
        let Some(pending) = catalog.pending_archive.remove(workspace) else {
            return false;
        };
        // A created chat no list has yet shows again from its created
        // record, which kept its retention.
        let created = catalog
            .created
            .iter()
            .any(|created| created.row["workspaceId"].as_str() == Some(workspace));
        if !created
            && !catalog
                .workspaces
                .iter()
                .any(|row| row["workspaceId"].as_str() == Some(workspace))
        {
            catalog.workspaces.push(pending.row);
        }
        catalog.bump();
        true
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

    /// Of the computers in this catalog's scope, the one that lists its
    /// chats: the first to have fed it.
    pub(crate) fn cloud_catalog_lister(&self, cx: &App) -> Option<gpui::EntityId> {
        let scope = self.cloud_sidebar_catalog_scope(cx)?;
        read_catalogs(cx)?
            .catalog(&scope)?
            .readers
            .iter()
            .filter_map(|reader| reader.upgrade())
            .find(|reader| reader.read(cx).cloud_sidebar_identity().as_ref() == Some(&scope))
            .map(|reader| reader.entity_id())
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
    pub(crate) fn cloud_sidebar_workspaces(&self, cx: &App) -> Vec<Value> {
        self.cloud_catalog(cx)
            .map(Catalog::workspaces)
            .unwrap_or_default()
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
        self.cloud_catalog(cx)?.workspace(workspace)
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
    /// Archiving `workspace` starts: drop its row at once and keep it out of
    /// every list until the server confirms. False when it is not listed.
    pub(crate) fn begin_cloud_sidebar_archive(
        &mut self,
        workspace: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        self.update_cloud_catalog(cx, |catalogs, scope| {
            catalogs.begin_archive(scope, workspace)
        })
        .unwrap_or(false)
    }
    /// The server accepted the archive. The row stays hidden until a fresh
    /// list no longer shows it active; a fresh list is asked for right away.
    pub(crate) fn acknowledge_cloud_sidebar_archive(
        &mut self,
        workspace: &str,
        cx: &mut Context<Self>,
    ) {
        self.update_cloud_catalog(cx, |catalogs, scope| {
            catalogs.acknowledge_archive(scope, workspace)
        });
        self.retry_cloud_sidebar(cx);
    }
    /// The archive failed: put the row back unless a list already has it.
    pub(crate) fn fail_cloud_sidebar_archive(
        &mut self,
        workspace: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        self.update_cloud_catalog(cx, |catalogs, scope| {
            catalogs.fail_archive(scope, workspace)
        })
        .unwrap_or(false)
    }
    #[cfg(test)]
    pub(crate) fn cloud_sidebar_archive_pending(&self, workspace: &str, cx: &App) -> bool {
        self.cloud_catalog(cx)
            .is_some_and(|catalog| catalog.pending_archive.contains_key(workspace))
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
        self.cloud_feed.loading = false;
    }
    fn begin_cloud_sidebar_read(&mut self, cx: &mut Context<Self>) -> Read {
        self.update_cloud_catalogs(cx, |catalogs, _| catalogs.begin_read())
    }
    fn sidebar_error(&mut self, part: Part, error: &RpcError, read: Read, cx: &mut Context<Self>) {
        self.update_cloud_catalog(cx, |catalogs, scope| {
            catalogs.fail(scope, part, error, read)
        });
    }
    fn apply_sidebar_part(
        &mut self,
        part: Part,
        value: &Value,
        read: Read,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(account) = self.cloud_account.as_ref().and_then(Scope::from_value) else {
            return false;
        };
        if !account.accepts(value) {
            return false;
        }
        let Some(origin) = value["apiOrigin"].as_str().filter(|v| !v.is_empty()) else {
            return false;
        };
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
            return false;
        }
        self.cloud_feed.origin = Some(origin.into());
        let scope = CloudSidebarScope {
            origin: origin.into(),
            account,
        };
        let reader = cx.weak_entity();
        self.update_cloud_catalogs(cx, |catalogs, cx| {
            catalogs.join(&scope, reader);
            let applied = catalogs.apply(&scope, part, value, read);
            if applied {
                cx.notify();
            }
            applied
        })
    }
    // Compatibility reducer for fixture/seed callers; the live pump uses independent parts.
    pub(crate) fn apply_cloud_sidebar_catalog(
        &mut self,
        context: &Value,
        list: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(scope) = self.cloud_account.as_ref().and_then(Scope::from_value) else {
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
/// What is left of the wait for the interval read due at `due`.
fn revalidate_wait(due: std::time::Instant, now: std::time::Instant) -> std::time::Duration {
    due.saturating_duration_since(now)
}
/// Account event kinds that can change the sidebar's projects or workspaces.
/// Project rows change through `environment` events; there is no separate
/// project or catalog kind.
fn refreshes_catalog(kind: &str) -> bool {
    matches!(
        kind,
        "workspace" | "environment" | "github" | "connection" | "authentication"
    )
}
pub(super) fn spawn(cx: &mut Context<AppState>, handle: EngineHandle) -> Task<()> {
    // Cloud computers are a beta; without it there is nothing to list.
    if !crate::cloud_beta() {
        return Task::ready(());
    }
    // A replacement controller must not inherit another API's visible catalog.
    cx.spawn(async move |this,cx| {
        if this.update(cx,|state,_|state.clear_cloud_sidebar()).is_err(){return;}
        'reconnect: loop {
            let mut auth=match handle.client().subscribe_scoped(methods::CLOUD_ACCOUNT_STATUS,json!({})).await{Ok(v)=>v,Err(_)=>{cx.background_executor().timer(std::time::Duration::from_secs(2)).await;continue;}};
            let mut pending=None;
            'account: loop {
                let value=match pending.take(){Some(v)=>v,None=>match auth.recv().await{Some(v)=>v,None=>continue 'reconnect}};
                let scope=Scope::from_value(&value);
                if this.update(cx,|state,cx|{state.apply_cloud_account(value);cx.notify();}).is_err(){return;}
                let Some(scope)=scope else{continue;};
                let mut events:Option<zuse_rpc::RpcSubscription>=None;
                let mut initial=true;let mut load_projects=true;let mut retry_seconds=2;
                loop {
                    let Ok(read)=this.update(cx,|state,cx|{let read=state.begin_cloud_sidebar_read(cx);if scope.matches(state){state.cloud_feed.loading=true;cx.notify();}read}) else{return;};
                    let mut reads=futures::stream::FuturesUnordered::new();
                    for part in [Part::Projects,Part::Workspaces]{
                        if part==Part::Projects&&!load_projects{continue;}
                        reads.push(request(handle.clone(),scope.clone(),part,false,cx.background_executor().clone()));
                        if initial{reads.push(request(handle.clone(),scope.clone(),part,true,cx.background_executor().clone()));}
                    }
                    initial=false;let mut retry=false;let mut retry_projects=false;
                    while !reads.is_empty(){
                        tokio::select!{biased;
                            value=auth.recv()=>{let Some(value)=value else{continue 'reconnect;};if Scope::from_value(&value).as_ref()!=Some(&scope){pending=Some(value);continue 'account;}},
                            value=reads.next()=>{if let Some((part,provisional,result))=value{
                                if let Err(ref error)=result{if !provisional&&!access_denied(error){retry=true;retry_projects|=part==Part::Projects;}}
                                if this.update(cx,|state,cx|{if !scope.matches(state){return;}match result{Ok(value)=>{if state.apply_sidebar_part(part,&value,read,cx){cx.notify();}},Err(error)if !provisional=>{state.sidebar_error(part,&error,read,cx);cx.notify();},_=>{}}}).is_err(){return;}
                            }}
                        }
                    }
                    if this.update(cx,|state,cx|{if scope.matches(state){state.cloud_feed.loading=false;cx.notify();}}).is_err(){return;}
                    let delay=retry_seconds;retry_seconds=if retry{(retry_seconds*2).min(30)}else{2};
                    // The interval read's deadline is set once per read: a
                    // failed or timed-out event connection, or an event that
                    // needs no read, never postpones it.
                    let revalidate_at=std::time::Instant::now()+SIDEBAR_REVALIDATE;
                    loop {
                        let manual=match this.update(cx,|state,_|state.cloud_feed.refresh.clone()){Ok(value)=>value,Err(_)=>return};
                        let executor=cx.background_executor().clone();
                        let needs_connect=events.is_none();
                        let connect_executor=executor.clone();
                        let connect=async{
                            if !needs_connect{futures::future::pending::<()>().await;}
                            connect_executor.timer(std::time::Duration::from_secs(2)).await;
                            let open=handle.client().subscribe_scoped(methods::CLOUD_EVENTS,scope.params());futures::pin_mut!(open);
                            tokio::select!{value=&mut open=>value.ok(),_=connect_executor.timer(std::time::Duration::from_secs(30))=>None}
                        };
                        let event=async{match &mut events{Some(v)=>v.recv().await,None=>futures::future::pending::<Option<Value>>().await}};
                        let retry_executor=cx.background_executor().clone();
                        let retry_wait=async{if retry{retry_executor.timer(std::time::Duration::from_secs(delay)).await;}else{futures::future::pending::<()>().await;}};
                        // A missed account event must not leave rows stale
                        // (a sleeping computer shown running, a new chat
                        // missing): the list is read again at an interval too.
                        let revalidate_executor=cx.background_executor().clone();
                        let revalidate=async{revalidate_executor.timer(revalidate_wait(revalidate_at,std::time::Instant::now())).await;};
                        tokio::select!{biased;
                            value=auth.recv()=>{let Some(value)=value else{continue 'reconnect;};if Scope::from_value(&value).as_ref()!=Some(&scope){pending=Some(value);continue 'account;}},
                            _=manual.notified()=>{load_projects=true;retry_seconds=2;break;},
                            _=retry_wait=>{load_projects=retry_projects;break;},
                            _=revalidate=>{load_projects=false;break;},
                            connection=connect=>{if let Some(connection)=connection{events=Some(connection);}continue;},
                            value=event=>{
                                let Some(value)=value else{events=None;continue;};
                                if !scope.accepts(&value){continue;}
                                let data=&value["data"];
                                let authority_denied=data["code"]=="cloud_event_access_denied"||(data["cacheRevoked"]==true && data["type"]!="reset");
                                let disconnected=matches!(data["type"].as_str(),Some("error"|"closed"));
                                if this.update(cx,|state,cx|{if !scope.matches(state){return;}if let Some(revoked)=data["revokedWorkspaceIds"].as_array(){state.update_cloud_catalog(cx,|catalogs,scope|catalogs.revoke(scope,revoked));}let error=if authority_denied{Some(RpcError::Capability("workspace_access_denied".into()))}else if disconnected{Some(RpcError::Transport("Cloud events disconnected".into()))}else{None};if let Some(error)=error{let read=state.begin_cloud_sidebar_read(cx);state.sidebar_error(Part::Projects,&error,read,cx);}cx.notify();}).is_err(){return;}
                                if disconnected&&!authority_denied{events=None;retry=true;retry_projects=true;continue;}
                                let refresh=matches!(data["type"].as_str(),Some("connected"|"reset"|"revalidate"))||data["events"].as_array().into_iter().flatten().any(|e|e["kind"].as_str().is_some_and(refreshes_catalog));
                                if refresh{load_projects=true;break;}
                            }
                        }
                    }
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext as _;
    /// Each pass of the event loop waits only for what is left until the
    /// interval read: passes that end without a read (a failed connection,
    /// an event needing none) never restart the 60 seconds.
    #[test]
    fn sidebar_interval_read_keeps_its_deadline_across_passes() {
        let start = std::time::Instant::now();
        let due = start + SIDEBAR_REVALIDATE;
        let mut now = start;
        let mut waited = std::time::Duration::ZERO;
        // An unrelated event every 5 s, or a failed connection every 2 s.
        for step in [5, 2, 5, 2, 5, 45] {
            let wait = revalidate_wait(due, now);
            assert!(wait <= SIDEBAR_REVALIDATE - waited);
            let step = std::time::Duration::from_secs(step);
            now += step;
            waited += step;
        }
        assert_eq!(
            revalidate_wait(due, start + SIDEBAR_REVALIDATE),
            std::time::Duration::ZERO
        );
        assert_eq!(
            revalidate_wait(due, now),
            std::time::Duration::ZERO,
            "past due: read now"
        );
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
    #[gpui::test]
    fn cloud_only_catalog_needs_no_local_chat_and_scope_changes_hide_it(
        cx: &mut gpui::TestAppContext,
    ) {
        let context = json!({"accountId":"owner","organizationId":null,"ownerId":"owner","projects":[{"projectId":"cloud-project","repositoryIdentity":"github.com/o/app"}]});
        let list = json!({"accountId":"owner","organizationId":null,"workspaces":[{"workspaceId":"task","projectId":"cloud-project","state":"paused"},{"workspaceId":"deleted","state":"deleted"}]});
        let state = cx.new(|_| AppState::new());
        state.update(cx, |state, cx| {
            state.apply_cloud_account(json!({"user":{"id":"owner"},"orgId":null}));
            assert!(state.apply_cloud_sidebar_catalog(&context, &list, cx));
            assert!(state.chats.is_empty() && state.spaces.is_empty());
            assert_eq!(state.cloud_sidebar_projects(cx).len(), 1);
            assert_eq!(state.cloud_sidebar_workspaces(cx).len(), 1);
            assert_eq!(state.cloud_sidebar_projects(cx)[0]["accountId"], "owner");
            state.apply_cloud_account(json!({"user":{"id":"owner"},"orgId":"another-org"}));
            assert!(state.cloud_sidebar_projects(cx).is_empty());
            assert!(state.cloud_sidebar_workspaces(cx).is_empty());
            assert!(!state.apply_cloud_sidebar_catalog(&context, &list, cx));
        });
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
            assert!(state.begin_cloud_sidebar_archive("fresh", cx));
            assert!(state.cloud_sidebar_workspace("fresh", cx).is_none());
            assert!(state.fail_cloud_sidebar_archive("fresh", cx));
            assert_eq!(state.cloud_sidebar_workspaces(cx).len(), 1);
            // ...so a list that doesn't have it yet still keeps it.
            assert!(state.apply_cloud_sidebar_catalog(&context, &empty, cx));
            assert!(
                state.cloud_sidebar_workspace("fresh", cx).is_some(),
                "a failed archive keeps the created row's retention"
            );
            // A successful archive does not bring it back.
            assert!(state.begin_cloud_sidebar_archive("fresh", cx));
            state.acknowledge_cloud_sidebar_archive("fresh", cx);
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
                &RpcError::Capability("workspace_access_denied".into()),
                read,
                cx,
            );
            assert!(state.cloud_sidebar_workspace("other", cx).is_none());
            assert!(state.cloud_sidebar_workspaces(cx).is_empty());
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
            assert!(state.begin_cloud_sidebar_archive("task", cx));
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
    fn pending(catalogs: &CloudCatalogs, workspace: &str) -> bool {
        catalogs
            .catalog(&owner())
            .unwrap()
            .pending_archive
            .contains_key(workspace)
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

    /// The bug behind "stale catalogs on connected computers restoring
    /// archived sidebar rows": once a fresh list confirms the archive, a
    /// list another computer asked for before it lands and still shows the
    /// task active. It must stay gone.
    #[test]
    fn a_stale_computer_list_cannot_restore_a_confirmed_archive() {
        let mut catalogs = CloudCatalogs::default();
        let first = catalogs.begin_read();
        catalogs.apply(
            &owner(),
            Part::Workspaces,
            &listed(false, active(&["kept", "gone"])),
            first,
        );
        let stale = catalogs.begin_read();
        assert!(catalogs.begin_archive(&owner(), "gone"));
        catalogs.acknowledge_archive(&owner(), "gone");
        let confirming = catalogs.begin_read();
        catalogs.apply(
            &owner(),
            Part::Workspaces,
            &listed(false, active(&["kept"])),
            confirming,
        );
        assert!(!pending(&catalogs, "gone"));
        assert!(!catalogs.apply(
            &owner(),
            Part::Workspaces,
            &listed(false, active(&["kept", "gone"])),
            stale
        ));
        assert_eq!(ids(&catalogs, &owner()), ["kept"]);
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

    /// Accounts, organizations and APIs each have their own catalog: an
    /// archive or a list in one never shows in another.
    #[test]
    fn scopes_keep_separate_catalogs() {
        let mut catalogs = CloudCatalogs::default();
        let scopes = [
            owner(),
            scope("other-owner", None, "https://cloud.test"),
            scope("owner", Some("team"), "https://cloud.test"),
            scope("owner", None, "https://other-cloud.test"),
        ];
        for scope in &scopes {
            let read = catalogs.begin_read();
            catalogs.apply(
                scope,
                Part::Workspaces,
                &listed(false, active(&["task"])),
                read,
            );
        }
        assert!(catalogs.begin_archive(&owner(), "task"));
        let newer = catalogs.begin_read();
        catalogs.apply(
            &scopes[1],
            Part::Workspaces,
            &listed(false, active(&["only-theirs"])),
            newer,
        );
        assert!(ids(&catalogs, &owner()).is_empty());
        assert_eq!(ids(&catalogs, &scopes[1]), ["only-theirs"]);
        assert_eq!(ids(&catalogs, &scopes[2]), ["task"]);
        assert_eq!(ids(&catalogs, &scopes[3]), ["task"]);
    }

    /// Access refused: the catalog empties, answers to reads already in
    /// flight (on any computer) cannot refill it, and a later read can.
    #[test]
    fn a_denial_drops_reads_in_flight_but_not_later_ones() {
        let mut catalogs = CloudCatalogs::default();
        let (other, denied) = (catalogs.begin_read(), catalogs.begin_read());
        catalogs.apply(&owner(), Part::Projects, &projects(true, "cached"), denied);
        catalogs.apply(&owner(), Part::Workspaces, &workspaces(true), denied);
        catalogs.fail(
            &owner(),
            Part::Projects,
            &RpcError::Failed("You do not have access to this workspace.".into()),
            denied,
        );
        let catalog = catalogs.catalog(&owner()).unwrap();
        assert!(catalog.projects.is_empty() && catalog.workspaces().is_empty());
        assert!(!catalogs.apply(&owner(), Part::Projects, &projects(true, "late"), denied));
        assert!(!catalogs.apply(&owner(), Part::Workspaces, &workspaces(false), other));
        let later = catalogs.begin_read();
        assert!(catalogs.apply(&owner(), Part::Projects, &projects(false, "back"), later));
    }

    #[test]
    fn cache_misses_do_not_load_a_catalog_but_empty_lists_do() {
        let mut catalogs = CloudCatalogs::default();
        let read = catalogs.begin_read();
        let loaded =
            |catalogs: &CloudCatalogs| catalogs.catalog(&owner()).unwrap().workspaces_loaded;
        assert!(catalogs.apply(
            &owner(),
            Part::Workspaces,
            &json!({"provisional":true,"cacheMiss":true}),
            read
        ));
        assert!(!loaded(&catalogs));
        assert!(catalogs.apply(&owner(), Part::Projects, &projects(false, "project"), read));
        assert!(!loaded(&catalogs));
        assert!(catalogs.apply(&owner(), Part::Workspaces, &listed(false, json!([])), read));
        assert!(loaded(&catalogs));
        let later = catalogs.begin_read();
        catalogs.fail(&owner(), Part::Workspaces, &offline(), later);
        assert!(
            loaded(&catalogs),
            "a failed refresh must not let stale archived rows return"
        );
        let saved = scope("owner", None, "https://saved.test");
        assert!(catalogs.apply(&saved, Part::Workspaces, &workspaces(true), later));
        assert!(
            catalogs.catalog(&saved).unwrap().workspaces_loaded,
            "a valid saved list can supply offline chats"
        );
    }

    #[test]
    fn independent_projects_survive_workspace_failure_and_late_cache_cannot_replace_fresh() {
        let mut catalogs = CloudCatalogs::default();
        let read = catalogs.begin_read();
        assert!(catalogs.apply(&owner(), Part::Projects, &projects(true, "cached"), read));
        let projects_of =
            |catalogs: &CloudCatalogs| catalogs.catalog(&owner()).unwrap().projects.clone();
        assert_eq!(projects_of(&catalogs)[0]["canCreate"], false);
        catalogs.fail(&owner(), Part::Workspaces, &offline(), read);
        assert_eq!(projects_of(&catalogs)[0]["projectId"], "cached");
        assert_eq!(projects_of(&catalogs)[0]["accountId"], "owner");
        assert!(catalogs.apply(&owner(), Part::Projects, &projects(false, "fresh"), read));
        assert!(!catalogs.apply(&owner(), Part::Projects, &projects(true, "old"), read));
        assert_eq!(projects_of(&catalogs)[0]["projectId"], "fresh");
        assert!(catalogs.catalog(&owner()).unwrap().stale());
    }

    #[test]
    fn archived_tasks_leave_the_list_and_fresh_lists_bump_the_revision() {
        let mut catalogs = CloudCatalogs::default();
        let read = catalogs.begin_read();
        // Saved (provisional) rows paint but do not count as a refresh.
        assert!(catalogs.apply(&owner(), Part::Workspaces, &workspaces(true), read));
        let revision =
            |catalogs: &CloudCatalogs| catalogs.catalog(&owner()).unwrap().workspaces_revision;
        let start = revision(&catalogs);
        let fresh = listed(
            false,
            json!([
            {"workspaceId":"saved","state":"paused","initialSessionId":"session"},
            {"workspaceId":"archiving","state":"archiving","desiredState":"archived","initialSessionId":"a"},
            {"workspaceId":"archived","state":"archived","desiredState":"archived","initialSessionId":"b"}]),
        );
        assert!(catalogs.apply(&owner(), Part::Workspaces, &fresh, read));
        assert_eq!(
            ids(&catalogs, &owner()),
            ["saved"],
            "archived tasks stay out of Threads"
        );
        let refreshed = revision(&catalogs);
        assert_ne!(refreshed, start);
        // Archiving from the sidebar hides the row before the event arrives.
        assert!(catalogs.begin_archive(&owner(), "saved"));
        assert!(ids(&catalogs, &owner()).is_empty());
        assert_ne!(revision(&catalogs), refreshed);
        assert!(!catalogs.begin_archive(&owner(), "saved"));
    }

    #[test]
    fn archived_rows_stay_hidden_through_stale_lists_until_the_server_confirms() {
        let mut catalogs = CloudCatalogs::default();
        let both = active(&["kept", "gone"]);
        let read = catalogs.begin_read();
        assert!(catalogs.apply(
            &owner(),
            Part::Workspaces,
            &listed(false, both.clone()),
            read
        ));
        assert!(catalogs.begin_archive(&owner(), "gone"));
        assert_eq!(ids(&catalogs, &owner()), ["kept"]);
        // While the archive is in flight, a list read before the server
        // recorded it still lists the task as active; it stays hidden.
        let read = catalogs.begin_read();
        assert!(catalogs.apply(
            &owner(),
            Part::Workspaces,
            &listed(false, both.clone()),
            read
        ));
        assert_eq!(ids(&catalogs, &owner()), ["kept"]);
        // Acknowledged, the next stale list (read replica, or a read that
        // raced the archive) still cannot bring it back.
        catalogs.acknowledge_archive(&owner(), "gone");
        let read = catalogs.begin_read();
        assert!(catalogs.apply(
            &owner(),
            Part::Workspaces,
            &listed(false, both.clone()),
            read
        ));
        assert_eq!(ids(&catalogs, &owner()), ["kept"]);
        assert!(pending(&catalogs, "gone"));
        // Nor can a saved list painted again after a failed refresh.
        let read = catalogs.begin_read();
        catalogs.fail(&owner(), Part::Workspaces, &offline(), read);
        assert!(catalogs.apply(&owner(), Part::Workspaces, &listed(true, both), read));
        assert_eq!(ids(&catalogs, &owner()), ["kept"]);
        // The server confirms: the task is listed as archiving.
        let confirmed = json!([
            {"workspaceId":"kept","state":"paused","initialSessionId":"k"},
            {"workspaceId":"gone","state":"archiving","desiredState":"archived","initialSessionId":"g"}]);
        let read = catalogs.begin_read();
        assert!(catalogs.apply(&owner(), Part::Workspaces, &listed(false, confirmed), read));
        assert_eq!(ids(&catalogs, &owner()), ["kept"]);
        assert!(!pending(&catalogs, "gone"));
    }

    #[test]
    fn a_task_absent_from_a_fresh_list_confirms_its_archive() {
        let mut catalogs = CloudCatalogs::default();
        let read = catalogs.begin_read();
        catalogs.apply(
            &owner(),
            Part::Workspaces,
            &listed(false, active(&["gone"])),
            read,
        );
        assert!(catalogs.begin_archive(&owner(), "gone"));
        // A list before the acknowledgement never clears the hold.
        let read = catalogs.begin_read();
        catalogs.apply(&owner(), Part::Workspaces, &listed(false, json!([])), read);
        assert!(pending(&catalogs, "gone"));
        catalogs.acknowledge_archive(&owner(), "gone");
        let read = catalogs.begin_read();
        catalogs.apply(&owner(), Part::Workspaces, &listed(false, json!([])), read);
        assert!(!pending(&catalogs, "gone"));
    }

    #[test]
    fn an_unconfirmed_archive_yields_to_the_server_after_its_window() {
        let mut catalogs = CloudCatalogs::default();
        let read = catalogs.begin_read();
        catalogs.apply(
            &owner(),
            Part::Workspaces,
            &listed(false, active(&["task"])),
            read,
        );
        assert!(catalogs.begin_archive(&owner(), "task"));
        catalogs.acknowledge_archive(&owner(), "task");
        let catalog = catalogs.catalogs.get_mut(&owner()).unwrap();
        catalog
            .pending_archive
            .get_mut("task")
            .unwrap()
            .acknowledged = Some(std::time::Instant::now() - ARCHIVE_CONFIRM_WINDOW);
        let read = catalogs.begin_read();
        catalogs.apply(
            &owner(),
            Part::Workspaces,
            &listed(false, active(&["task"])),
            read,
        );
        assert_eq!(ids(&catalogs, &owner()), ["task"]);
        assert!(!pending(&catalogs, "task"));
    }

    #[test]
    fn a_failed_archive_restores_the_row() {
        let mut catalogs = CloudCatalogs::default();
        let read = catalogs.begin_read();
        let rows = json!([
            {"workspaceId":"kept","state":"paused","initialSessionId":"k"},
            {"workspaceId":"task","state":"paused","initialSessionId":"s","title":"Fix login"}]);
        catalogs.apply(&owner(), Part::Workspaces, &listed(false, rows), read);
        assert!(catalogs.begin_archive(&owner(), "task"));
        assert_eq!(ids(&catalogs, &owner()), ["kept"]);
        let revision = catalogs.catalog(&owner()).unwrap().workspaces_revision;
        assert!(catalogs.fail_archive(&owner(), "task"));
        assert_eq!(ids(&catalogs, &owner()), ["kept", "task"]);
        let catalog = catalogs.catalog(&owner()).unwrap();
        assert_eq!(catalog.workspace("task").unwrap()["title"], "Fix login");
        assert_ne!(catalog.workspaces_revision, revision);
        assert!(!pending(&catalogs, "task"));
        assert!(!catalogs.fail_archive(&owner(), "task"));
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

    /// Background work left running after the turn: the turn ending out of
    /// sight is still unseen, the work ending out of sight is too, and in
    /// front neither is. Each conversation's work adds up.
    #[test]
    fn background_work_ending_out_of_sight_is_unseen() {
        let mut catalogs = CloudCatalogs::default();
        let work = |background| CloudLiveActivity {
            background,
            ..Default::default()
        };
        catalogs.report_activity("w", 1, Some(work(2)), true);
        catalogs.report_activity("w", 1, Some(work(0)), true);
        assert!(!catalogs.activity("w").unseen);
        catalogs.report_activity("w", 1, Some(work(1)), false);
        catalogs.report_activity("w", 2, Some(work(2)), false);
        assert_eq!(catalogs.activity("w").live.unwrap().background, 3);
        assert!(!catalogs.activity("w").unseen, "still running");
        catalogs.report_activity("w", 2, Some(work(0)), false);
        let activity = catalogs.activity("w");
        assert!(activity.unseen);
        assert_eq!(activity.live.unwrap().background, 1);
        assert!(work(1).busy() && !work(0).busy());
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;
    use gpui::AppContext;
    use std::sync::{Arc, Mutex};
    fn projects(provisional: bool, name: &str) -> Value {
        json!({"accountId":"owner","organizationId":null,"apiOrigin":"https://cloud.test","provisional":provisional,"data":{"projects":[{"projectId":name,"repositoryIdentity":"github.com/o/p","canCreate":true}]}})
    }
    fn workspaces(provisional: bool) -> Value {
        json!({"accountId":"owner","organizationId":null,"apiOrigin":"https://cloud.test","provisional":provisional,"workspaces":[{"workspaceId":"saved","state":"paused","initialSessionId":"session"}]})
    }
    struct Controller {
        calls: Mutex<Vec<(String, bool)>>,
        fresh: tokio::sync::Semaphore,
    }
    #[async_trait::async_trait]
    impl RpcService for Controller {
        async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
            self.calls
                .lock()
                .unwrap()
                .push((method.into(), params["cacheOnly"] == true));
            match method {
                methods::CLOUD_ACCOUNT_STATUS => Ok(RpcReply::Stream(Box::pin(
                    futures::stream::once(async { json!({"user":{"id":"owner"},"orgId":null}) })
                        .chain(futures::stream::pending()),
                ))),
                methods::CLOUD_EVENTS => futures::future::pending().await,
                methods::CLOUD_PROJECTS | methods::CLOUD_WORKSPACES => {
                    let cached = params["cacheOnly"] == true;
                    if !cached {
                        self.fresh.acquire().await.unwrap().forget();
                    }
                    Ok(RpcReply::Value(if method == methods::CLOUD_PROJECTS {
                        projects(
                            cached,
                            if cached {
                                "cached-project"
                            } else {
                                "fresh-project"
                            },
                        )
                    } else {
                        workspaces(cached)
                    }))
                }
                // A context failure must never block sidebar metadata.
                methods::CLOUD_CONTEXT => Err(RpcError::Failed("managed base unavailable".into())),
                _ => Err(RpcError::UnknownMethod(method.into())),
            }
        }
    }
    #[gpui::test]
    fn sidebar_paints_scoped_saved_catalog_while_fresh_reads_are_held(
        cx: &mut gpui::TestAppContext,
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let service = Arc::new(Controller {
            calls: Mutex::new(vec![]),
            fresh: tokio::sync::Semaphore::new(0),
        });
        let handle = EngineHandle::from_test_client(memory_client(service.clone()));
        let state = cx.new(|_| AppState::new());
        let task = state.update(cx, |_, cx| spawn(cx, handle));
        for _ in 0..24 {
            cx.run_until_parked();
            runtime.block_on(async {
                tokio::task::yield_now().await;
            });
        }
        state.read_with(cx, |s, cx| {
            assert_eq!(
                s.cloud_sidebar_projects(cx)[0]["projectId"],
                "cached-project"
            );
            assert_eq!(s.cloud_sidebar_workspaces(cx)[0]["state"], "paused");
            assert!(s.cloud_sidebar_loading() && s.cloud_sidebar_stale(cx));
            assert!(s.chats.is_empty() && s.spaces.is_empty());
        });
        assert!(
            !service
                .calls
                .lock()
                .unwrap()
                .iter()
                .any(|(m, _)| m == methods::CLOUD_CONTEXT
                    || m == methods::CLOUD_ENVIRONMENT
                    || m == methods::CLOUD_PAUSE
                    || m == "CloudResume"
                    || m == methods::CLOUD_CREATE)
        );
        service.fresh.add_permits(2);
        for _ in 0..24 {
            cx.run_until_parked();
            runtime.block_on(async {
                tokio::task::yield_now().await;
            });
        }
        state.read_with(cx, |s, cx| {
            assert_eq!(
                s.cloud_sidebar_projects(cx)[0]["projectId"],
                "fresh-project"
            );
            assert!(!s.cloud_sidebar_loading());
            assert!(!s.cloud_sidebar_stale(cx));
        });
        drop(task);
        drop(state);
        for _ in 0..4 {
            cx.run_until_parked();
            runtime.block_on(async {
                tokio::task::yield_now().await;
            });
        }
    }
}
