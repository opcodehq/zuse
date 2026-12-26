//! Every computer this app holds a connection to, with this computer pinned first.
//!
//! The window's one shell owns the one [`Computers`]. A computer here is a
//! connection (its routes, health and engine) and the data its engine keeps
//! current (devices, projects, chats, cached transcripts). It holds no UI: the
//! chat in front, tabs, panels and the composer exist once, on the shell, and
//! name a computer with a [`ChatRef`] where they need one.
//!
//! A computer's key is the stable recipe key it was connected with (`"local"` for
//! this computer). Its id is its verified device id once its engine has answered,
//! else that key. [`Computers::get`] accepts either.

use crate::shell::Shell;
use crate::state::{AppState, ComputerRoutes, ConnectionStatus, EngineHandle};
use gpui::{App, AppContext as _, Context, Entity, Subscription, WeakEntity};

pub(crate) mod run_on;
pub(crate) mod saved;
mod source;

pub(crate) use source::{ChatSource, HeldEvent, RemoteComputerSource};

/// This computer's key.
pub(crate) const LOCAL: &str = "local";

/// A chat and the computer it belongs to. Tabs, history, activity and the
/// saved front chat hold one, so opening it always reaches its own computer.
///
/// Saved as the bare chat id for this computer (what builds before computer
/// ids wrote, so an entry without one means this computer) and as
/// `{"computer", "chat"}` for any other.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ChatRef {
    /// The computer's key (see [`Computers::get`]); [`LOCAL`] for this one.
    pub(crate) computer: String,
    pub(crate) chat: String,
}

impl ChatRef {
    pub(crate) fn new(computer: impl Into<String>, chat: impl Into<String>) -> Self {
        Self {
            computer: computer.into(),
            chat: chat.into(),
        }
    }

    /// A chat on this computer.
    pub(crate) fn local(chat: impl Into<String>) -> Self {
        Self::new(LOCAL, chat)
    }

    pub(crate) fn is_local(&self) -> bool {
        self.computer == LOCAL
    }

    /// A string key for maps saved in settings: the bare chat id on this
    /// computer (as before), `chat@computer` on another. Chat ids never hold
    /// an `@`.
    pub(crate) fn storage_key(&self) -> String {
        if self.is_local() {
            self.chat.clone()
        } else {
            format!("{}@{}", self.chat, self.computer)
        }
    }

    /// Read [`Self::storage_key`]; a key without a computer is this computer's.
    #[cfg(test)]
    pub(crate) fn from_storage_key(key: &str) -> Self {
        match key.split_once('@') {
            Some((chat, computer)) if !computer.is_empty() => Self::new(computer, chat),
            _ => Self::local(key),
        }
    }
}

impl serde::Serialize for ChatRef {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        if self.is_local() {
            return serializer.serialize_str(&self.chat);
        }
        let mut chat = serializer.serialize_struct("ChatRef", 2)?;
        chat.serialize_field("computer", &self.computer)?;
        chat.serialize_field("chat", &self.chat)?;
        chat.end()
    }
}

impl<'de> serde::Deserialize<'de> for ChatRef {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(untagged)]
        enum Saved {
            Bare(String),
            Tagged {
                #[serde(default)]
                computer: Option<String>,
                chat: String,
            },
        }
        Ok(match Saved::deserialize(deserializer)? {
            Saved::Bare(chat) => Self::local(chat),
            Saved::Tagged { computer, chat } => {
                Self::new(computer.unwrap_or_else(|| LOCAL.to_owned()), chat)
            }
        })
    }
}

/// How a computer is reached, so it can be reconnected after a restart.
#[derive(Clone)]
pub(crate) enum Recipe {
    /// This computer's own engine.
    Local,
    /// Its routes, in the order they are tried (see [`ComputerRoutes`]).
    Routes(ComputerRoutes),
    /// A connection with nothing to reconnect from, never saved: a
    /// Intern's cloud computer (the account lists it again) or a fixture.
    Unsaved,
}

impl Recipe {
    /// Its routes; none for this computer and unsaved connections.
    pub(crate) fn routes(&self) -> Option<&ComputerRoutes> {
        match self {
            Self::Routes(routes) => Some(routes),
            Self::Local | Self::Unsaved => None,
        }
    }

    /// Whether it can be reached over a paired link.
    pub(crate) fn paired(&self) -> bool {
        self.routes().is_some_and(ComputerRoutes::paired)
    }

    /// The WSL distribution it is, if it is one.
    pub(crate) fn wsl(&self) -> Option<&str> {
        self.routes().and_then(ComputerRoutes::wsl)
    }

    /// Whether one of its routes is this account computer.
    pub(crate) fn has_account(&self, environment: &str, subject: &str) -> bool {
        self.routes()
            .and_then(ComputerRoutes::account)
            .is_some_and(|target| target.environment == environment && target.subject == subject)
    }
}

/// One computer: how it is reached and its engine client. This computer's
/// client is the window's one state; another computer's is the engine client
/// inside its [`RemoteComputerSource`].
pub(crate) struct ComputerConnection {
    pub(crate) key: String,
    pub(crate) label: String,
    pub(crate) client: Entity<AppState>,
    pub(crate) recipe: Recipe,
    /// Other keys it is known by: the keys of saved entries or connections
    /// that turned out to be this computer, and each route's own key. Chats
    /// saved with one of them still find it.
    pub(crate) aliases: Vec<String>,
    /// Saved routes not connected this session (their account is signed out
    /// or another one), saved again so they are tried next time.
    pub(crate) saved_routes: Vec<saved::SavedRecipe>,
    /// Its sidebar group is folded.
    pub(crate) collapsed: bool,
    /// Removed while it still held unsent work: hidden and no longer saved, but
    /// kept until that work is gone.
    pub(crate) removed: bool,
    /// How many times it has gone from connected to not answering (counting
    /// once for a saved snapshot taken while it was offline).
    pub(crate) offline_drops: u32,
    /// Whether it answered when its health was last noted.
    pub(crate) was_connected: bool,
}

impl ComputerConnection {
    fn new(key: String, label: String, client: Entity<AppState>, recipe: Recipe) -> Self {
        Self {
            key,
            label,
            client,
            recipe,
            aliases: Vec::new(),
            saved_routes: Vec::new(),
            collapsed: false,
            removed: false,
            offline_drops: 0,
            was_connected: false,
        }
    }

    /// Count a drop when it stops answering after answering. Called once a
    /// frame by the root shell.
    pub(crate) fn note_health(&mut self, cx: &App) {
        let connected = self.health(cx) == Health::Connected;
        if self.was_connected && !connected {
            self.offline_drops = self.offline_drops.saturating_add(1);
        }
        self.was_connected = connected;
    }

    /// It goes offline now and then (a laptop): new chats never pick it on
    /// their own while another computer can take them. This computer never is.
    pub(crate) fn often_offline(&self) -> bool {
        self.key != LOCAL && self.offline_drops >= 2
    }

    /// The device id its engine reported. A restored snapshot's id is only a
    /// guess until the engine is attached or the connection is ready.
    pub(crate) fn verified_device<'a>(&self, cx: &'a App) -> Option<&'a str> {
        verified_device(&self.client, cx)
    }

    /// Its verified device id, else its key.
    // Read by tests; chat references use the key, which survives until the
    // engine answers.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn id(&self, cx: &App) -> String {
        self.verified_device(cx)
            .map_or_else(|| self.key.clone(), str::to_owned)
    }

    pub(crate) fn health(&self, cx: &App) -> Health {
        Health::of(self.client.read(cx))
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn freshness(&self, cx: &App) -> Freshness {
        Freshness::of(self.client.read(cx))
    }

    /// Known by this key: its own, an alias or a route's.
    pub(crate) fn known_as(&self, key: &str) -> bool {
        self.key == key
            || self.aliases.iter().any(|alias| alias == key)
            || self
                .recipe
                .routes()
                .is_some_and(|routes| routes.keys().iter().any(|route| route == key))
    }

    fn matches(&self, id: &str, cx: &App) -> bool {
        self.known_as(id) || self.verified_device(cx) == Some(id)
    }

    /// Take over `other`, the same computer reached another way: its routes
    /// join this one's and its key becomes an alias.
    pub(crate) fn absorb(&mut self, other: &ComputerConnection) {
        if let (Recipe::Routes(routes), Some(theirs)) = (&mut self.recipe, other.recipe.routes()) {
            for route in &theirs.routes {
                *routes = std::mem::take(routes).with(route.clone());
            }
        }
        for alias in std::iter::once(&other.key).chain(&other.aliases) {
            if *alias != self.key && !self.aliases.contains(alias) {
                self.aliases.push(alias.clone());
            }
        }
    }
}

fn verified_device<'a>(state: &Entity<AppState>, cx: &'a App) -> Option<&'a str> {
    let state = state.read(cx);
    if state.engine().is_none() && !matches!(state.connection, ConnectionStatus::Ready) {
        return None;
    }
    state.local_device_id.as_deref()
}

/// Whether a computer answers right now. Separate from [`Freshness`]: an
/// offline computer still shows what it last sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Health {
    Connected,
    /// Its first connection this session is opening.
    Connecting,
    /// A cloud computer coming up (new, or woken) that is not up yet
    /// ([`AppState::computer_starting`]): it reads as starting, as a local
    /// Intern does, never as offline.
    Starting,
    /// Not answering; its connection owner keeps trying.
    Offline,
    /// Answering is refused until something changes (access ended, the
    /// computer changed, its account is signed out). Says why.
    Blocked(String),
    /// A cloud computer that went to sleep. Wake brings it back.
    Asleep,
}

impl Health {
    pub(crate) fn of(state: &AppState) -> Self {
        if state.computer_asleep() {
            return Self::Asleep;
        }
        if state.computer_starting() {
            return Self::Starting;
        }
        if state.computer_offline() {
            return match state.computer_refusal() {
                Some(reason) => Self::Blocked(reason.to_owned()),
                None => Self::Offline,
            };
        }
        match &state.connection {
            ConnectionStatus::Connecting => Self::Connecting,
            ConnectionStatus::Failed(_) => Self::Offline,
            ConnectionStatus::Ready => match state.auth {
                Some(zuse_protocol::AuthState::SignedOut)
                    if state.gate() == zuse_protocol::view::GatePhase::SignIn =>
                {
                    Self::Blocked("Signed out of its account".into())
                }
                Some(zuse_protocol::AuthState::NeedsOrganization { .. })
                    if state.gate() == zuse_protocol::view::GatePhase::OrgGate =>
                {
                    Self::Blocked("Its account needs a workspace".into())
                }
                _ => Self::Connected,
            },
        }
    }

    /// The short word its sidebar heading shows; empty while connected.
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::Connected => "",
            Self::Connecting => "Connecting…",
            Self::Starting => "Starting…",
            Self::Offline => "Offline",
            Self::Blocked(_) => "Unavailable",
            Self::Asleep => "Sleeping",
        }
    }
}

/// How current a computer's shown projects, chats and transcript are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Freshness {
    /// Kept current by its connection.
    Live,
    /// What it last sent, as of when its connection was last live (`None`:
    /// not known, e.g. never connected this session and nothing saved).
    Cached {
        as_of: Option<chrono::DateTime<chrono::Utc>>,
    },
}

impl Freshness {
    pub(crate) fn of(state: &AppState) -> Self {
        match Health::of(state) {
            Health::Connected => Self::Live,
            _ => Self::Cached {
                as_of: state.cached_as_of,
            },
        }
    }

    /// Says how old cached data is; `None` for live data, which needs no note.
    pub(crate) fn note(&self, now: chrono::DateTime<chrono::Utc>) -> Option<String> {
        match self {
            Self::Live => None,
            Self::Cached { as_of: Some(at) } => Some(format!(
                "Showing what it last sent, {}",
                crate::pull_requests::relative_time(*at, now)
            )),
            Self::Cached { as_of: None } => Some("Showing what it last sent".into()),
        }
    }
}

/// Another computer: its connection and its data source. Nothing else is
/// kept per computer; in particular no window state.
pub(crate) struct RemoteComputer {
    connection: ComputerConnection,
    source: Entity<RemoteComputerSource>,
    /// The window redraws (and notes its sessions' alerts) as its source
    /// changes.
    _observation: Subscription,
}

impl RemoteComputer {
    pub(crate) fn new(
        key: String,
        label: String,
        recipe: Recipe,
        client: Entity<AppState>,
        cx: &mut Context<Shell>,
    ) -> Self {
        let source = cx.new(|cx| RemoteComputerSource::new(key.clone(), client.clone(), cx));
        let observation = cx.observe(&source, {
            let key = key.clone();
            move |shell, _, cx| shell.on_computer_state_changed(&key, cx)
        });
        Self {
            connection: ComputerConnection::new(key, label, client, recipe),
            source,
            _observation: observation,
        }
    }
}

impl std::ops::Deref for RemoteComputer {
    type Target = ComputerConnection;
    fn deref(&self) -> &ComputerConnection {
        &self.connection
    }
}

impl std::ops::DerefMut for RemoteComputer {
    fn deref_mut(&mut self) -> &mut ComputerConnection {
        &mut self.connection
    }
}

/// A computer's key, label and data source, as listed across computers.
#[derive(Clone)]
pub(crate) struct ComputerSource {
    pub key: String,
    pub label: String,
    pub data: ChatSource,
}

pub(crate) struct Computers {
    local: ComputerConnection,
    remote: Vec<RemoteComputer>,
    /// Cloud computers an Intern lives on (its own, its threads'). Each is
    /// another computer read through its relayed engine, exactly like
    /// `remote`, so its Intern chats use the same views as this computer's.
    /// They are reached only through their Intern (never a sidebar heading
    /// of their own) and never saved: the account lists them again.
    cloud: Vec<RemoteComputer>,
    /// Saved connections and caches; see [`saved`].
    pub(crate) saved: saved::Registry,
}

impl Computers {
    pub(crate) fn new(local_state: Entity<AppState>) -> Self {
        Self {
            local: ComputerConnection::new(
                LOCAL.into(),
                "This computer".into(),
                local_state,
                Recipe::Local,
            ),
            remote: Vec::new(),
            cloud: Vec::new(),
            saved: Default::default(),
        }
    }

    /// Every computer in order: this computer first, then the others as connected.
    pub(crate) fn iter(&self) -> impl Iterator<Item = &ComputerConnection> {
        std::iter::once(&self.local).chain(self.remote.iter().map(|remote| &remote.connection))
    }

    /// The other computers, in order.
    pub(crate) fn remote(&self) -> &[RemoteComputer] {
        &self.remote
    }

    pub(crate) fn remote_mut(&mut self, index: usize) -> Option<&mut RemoteComputer> {
        self.remote.get_mut(index)
    }

    /// The other computer known by this key (its own, an alias or a route's).
    pub(crate) fn position(&self, key: &str) -> Option<usize> {
        self.remote
            .iter()
            .position(|remote| remote.key == key)
            .or_else(|| self.remote.iter().position(|remote| remote.known_as(key)))
    }

    /// The key of the computer known by `key`, which may be an alias.
    pub(crate) fn canonical_key(&self, key: &str) -> Option<String> {
        if key == LOCAL {
            return Some(LOCAL.into());
        }
        self.position(key)
            .map(|index| self.remote[index].key.clone())
            .or_else(|| self.cloud(key).map(|cloud| cloud.key.clone()))
    }

    /// The cloud computer with this key ([`cloud_key`]).
    fn cloud(&self, key: &str) -> Option<&RemoteComputer> {
        self.cloud.iter().find(|cloud| cloud.key == key)
    }

    /// Add a cloud computer an Intern lives on (see [`Self::cloud`]).
    pub(crate) fn add_cloud(&mut self, cloud: RemoteComputer) {
        self.cloud.retain(|known| known.key != cloud.key);
        self.cloud.push(cloud);
    }

    /// Every cloud computer's state (see [`Self::cloud`]).
    pub(crate) fn cloud_clients(&self) -> impl Iterator<Item = &Entity<AppState>> {
        self.cloud.iter().map(|cloud| &cloud.client)
    }

    /// Keep the cloud computers `keep` accepts, by key and state.
    pub(crate) fn retain_cloud(&mut self, mut keep: impl FnMut(&str, &Entity<AppState>) -> bool) {
        self.cloud.retain(|cloud| keep(&cloud.key, &cloud.client));
    }

    /// The data source of the computer known by `key` (an alias included):
    /// this computer's state, or another computer's source.
    pub(crate) fn source_of(&self, key: &str) -> Option<ChatSource> {
        if key == LOCAL {
            return Some(ChatSource::Local(self.local.client.clone()));
        }
        self.position(key)
            .map(|index| ChatSource::Remote(self.remote[index].source.clone()))
            .or_else(|| {
                self.cloud(key)
                    .map(|cloud| ChatSource::Remote(cloud.source.clone()))
            })
    }

    /// The source of the other computer known by `key` (an alias included).
    pub(crate) fn remote_source(&self, key: &str) -> Option<Entity<RemoteComputerSource>> {
        self.position(key)
            .map(|index| self.remote[index].source.clone())
            .or_else(|| self.cloud(key).map(|cloud| cloud.source.clone()))
    }

    /// The engine client of the computer known by `key`, for work on the
    /// computer itself (its settings, its connection).
    pub(crate) fn client_of(&self, key: &str) -> Option<Entity<AppState>> {
        if key == LOCAL {
            return Some(self.local.client.clone());
        }
        self.position(key)
            .map(|index| self.remote[index].client.clone())
            .or_else(|| self.cloud(key).map(|cloud| cloud.client.clone()))
    }

    /// The computer with this key or verified device id.
    pub(crate) fn get(&self, id: &str, cx: &App) -> Option<&ComputerConnection> {
        self.iter().find(|computer| computer.matches(id, cx))
    }

    /// This computer.
    pub(crate) fn local(&self) -> &ComputerConnection {
        &self.local
    }

    /// Each computer's key, label and data source, this computer first.
    pub(crate) fn sources(&self) -> Vec<ComputerSource> {
        std::iter::once(ComputerSource {
            key: self.local.key.clone(),
            label: self.local.label.clone(),
            data: ChatSource::Local(self.local.client.clone()),
        })
        .chain(self.remote.iter().map(|remote| ComputerSource {
            key: remote.key.clone(),
            label: remote.label.clone(),
            data: ChatSource::Remote(remote.source.clone()),
        }))
        .collect()
    }

    /// This computer's engine, whichever chat asks.
    pub(crate) fn local_engine(&self, cx: &App) -> Option<EngineHandle> {
        self.engine_for(LOCAL, cx)
    }

    /// The engine of the computer with this key or verified device id. `None`
    /// when it has none right now; never another computer's engine instead.
    pub(crate) fn engine_for(&self, id: &str, cx: &App) -> Option<EngineHandle> {
        self.get(id, cx)?.client.read(cx).engine().cloned()
    }

    /// Note each computer's health for [`ComputerConnection::often_offline`].
    pub(crate) fn note_health(&mut self, cx: &App) {
        self.local.note_health(cx);
        for remote in &mut self.remote {
            remote.connection.note_health(cx);
        }
    }

    /// Add another computer behind the rest. Returns its index.
    pub(crate) fn add(&mut self, remote: RemoteComputer) -> usize {
        self.remote.push(remote);
        self.saved.snapshot_dirty = true;
        self.remote.len() - 1
    }

    /// Keep the other computers `keep` accepts.
    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&mut RemoteComputer) -> bool) {
        let before = self.remote.len();
        self.remote.retain_mut(|remote| keep(remote));
        if self.remote.len() != before {
            self.saved.snapshot_dirty = true;
        }
    }

    /// Several pairing links or routes can resolve to the same computer. Once a
    /// device id is verified, drop later connections to a device already listed
    /// (this computer included), keeping the first one's data. A dropped
    /// connection's key becomes an alias of the kept one, so a chat in front on
    /// it still resolves (see [`Self::canonical_key`]). Returns whether any went.
    pub(crate) fn reconcile_identities(&mut self, cx: &App) -> bool {
        let mut seen: std::collections::HashMap<String, Option<usize>> =
            std::collections::HashMap::new();
        if let Some(local) = self.local.client.read(cx).local_device_id.clone() {
            seen.insert(local, None);
        }
        // (dropped index, the earlier one it is the same computer as)
        let mut merges = Vec::new();
        for (index, remote) in self.remote.iter().enumerate() {
            let Some(device) = remote.verified_device(cx).map(str::to_owned) else {
                continue;
            };
            match seen.get(&device) {
                Some(existing) => merges.push((index, *existing)),
                None => {
                    seen.insert(device, Some(index));
                }
            }
        }
        for (index, into) in &merges {
            if let Some(into) = into {
                let (head, tail) = self.remote.split_at_mut(*index);
                head[*into].connection.absorb(&tail[0].connection);
            }
        }
        let dropped: std::collections::HashSet<usize> =
            merges.iter().map(|(index, _)| *index).collect();
        let mut position = 0;
        self.remote.retain(|_| {
            let keep = !dropped.contains(&position);
            position += 1;
            keep
        });
        !merges.is_empty()
    }
}

/// The key of the cloud computer `workspace` in [`Computers`]: an Intern's
/// own computer, or one of its threads'.
pub(crate) fn cloud_key(workspace: &str) -> String {
    format!("{CLOUD_PREFIX}{workspace}")
}

/// What every [`cloud_key`] starts with.
pub(crate) const CLOUD_PREFIX: &str = "cloud:";

/// This computer's state, registered by the root shell so code without a
/// [`Computers`] at hand (settings pages, pickers, `AppState` itself) reaches
/// the same engine [`Computers::local_engine`] returns. Cloud work (cloud
/// chats, the cloud sidebar, billing, handoff) always goes through it.
pub(crate) struct ThisComputer(pub(crate) WeakEntity<AppState>);

impl gpui::Global for ThisComputer {}

pub(crate) fn this_computer_state(cx: &App) -> Option<Entity<AppState>> {
    cx.try_global::<ThisComputer>()?.0.upgrade()
}

/// Make `state` this computer's, unless another live state already is. The
/// first shell an app opens is this computer's; later shells (other
/// computers, cloud windows) open while it is alive and never take its place.
pub(crate) fn claim_this_computer(state: &Entity<AppState>, cx: &mut App) {
    if this_computer_state(cx).is_none() {
        cx.set_global(ThisComputer(state.downgrade()));
    }
}

/// Whether the state with this id is this computer's. With none registered
/// (a lone state in a test) every state is its own computer.
pub(crate) fn is_this_computer(state: gpui::EntityId, cx: &App) -> bool {
    this_computer_state(cx).is_none_or(|this| this.entity_id() == state)
}

/// Whether `state`'s selected device is the computer the app runs on, so
/// its folders can be picked with the system folder picker. The composer's
/// missing-project row and the shell's "Choose folder" share this check.
pub(crate) fn picks_folders_here(state: &Entity<AppState>, cx: &App) -> bool {
    let read = state.read(cx);
    is_this_computer(state.entity_id(), cx)
        && !read.opens_another_computer()
        && read
            .engine()
            .is_none_or(|engine| engine.wsl_only().is_none())
        && read.effective_device_id().is_some()
        && read.effective_device_id() == read.local_device_id
}

/// This computer's engine: the one engine every cloud path uses, whichever
/// computer's view asks. `None` while it has none; never another computer's.
pub(crate) fn local_engine(cx: &App) -> Option<EngineHandle> {
    this_computer_state(cx)?.read(cx).engine().cloned()
}

/// This computer as the controller of cloud work: what anything that outlives
/// one call holds, so a workspace switch never leaves it on the old engine.
pub(crate) fn local_controller(cx: &App) -> Option<crate::state::Controller> {
    this_computer_state(cx)?.read(cx).controller()
}

/// Ends once a workspace switch under way has attached this computer's
/// engine (at once without one, or if it fails). Until then its controller
/// still leads to the engine of the workspace before, which refuses the new
/// one's requests.
pub(crate) fn switch_settled(cx: &mut App) -> impl Future<Output = ()> + Send + use<> {
    let engine = this_computer_state(cx)
        .filter(|state| state.read(cx).replacing_foreground())
        .map(|state| state.update(cx, |state, _| state.engine_when_ready()));
    async move {
        if let Some(engine) = engine {
            let _ = engine.await;
        }
    }
}

/// The engine that serves a view's own computer work (imports, sources,
/// dictation, chat links): its computer's engine, except that a cloud
/// computer's view is served by this computer, which reaches the cloud.
pub(crate) fn serving_engine(state: &AppState, cx: &App) -> Option<EngineHandle> {
    let engine = state.engine()?;
    if engine.cloud_workspace().is_some() {
        local_engine(cx)
    } else {
        Some(engine.clone())
    }
}

/// This computer's own engine, for code that cannot reach the root shell's
/// [`Computers`] (pull request routes inside `AppState`). A thin alias of
/// [`Computers::local_engine`]'s role, kept until those callers are handed an
/// engine from `Computers`.
#[derive(Default)]
struct ThisComputerEngine(Option<EngineHandle>);

impl gpui::Global for ThisComputerEngine {}

pub(crate) fn this_computer_engine(cx: &App) -> Option<EngineHandle> {
    cx.try_global::<ThisComputerEngine>()
        .and_then(|global| global.0.clone())
}

pub(crate) fn set_this_computer_engine(engine: Option<EngineHandle>, cx: &mut App) {
    cx.set_global(ThisComputerEngine(engine));
}

/// Call `f` whenever [`this_computer_engine`] changes.
pub(crate) fn observe_this_computer_engine<T: 'static>(
    cx: &mut Context<T>,
    f: impl Fn(&mut T, &mut Context<T>) + 'static,
) -> Subscription {
    cx.observe_global::<ThisComputerEngine>(f)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::EngineBootConfig;
    use gpui::TestAppContext;

    struct Fixture {
        _dir: tempfile::TempDir,
        boot: EngineBootConfig,
        window: gpui::WindowHandle<Shell>,
        local: Entity<AppState>,
    }

    fn fixture(cx: &mut TestAppContext) -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_tokio::init(cx);
            crate::settings::init(crate::settings::UiSettings::default(), dir.path(), cx);
            crate::history::init(
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                cx,
            );
            gpui_base::init(cx);
            cx.set_global(crate::theme::Theme::default());
            crate::app_menus::init(cx);
        });
        let boot = EngineBootConfig {
            target: None,
            data_dir: dir.path().into(),
            ipc_port: 0,
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None,
            org_id: None,
            workos_client_id: None,
            default_harness: zuse_protocol::HarnessId::Mock,
        };
        let local = cx.new(|_| AppState::new());
        let window = cx.add_window({
            let (local, boot) = (local.clone(), boot.clone());
            move |_, cx| Shell::new(local, boot, cx)
        });
        Fixture {
            _dir: dir,
            boot,
            window,
            local,
        }
    }

    fn remote(
        key: &str,
        recipe: Recipe,
        boot: &EngineBootConfig,
        cx: &mut Context<Shell>,
    ) -> RemoteComputer {
        let _ = boot;
        let state = cx.new(|_| AppState::new());
        RemoteComputer::new(key.into(), key.into(), recipe, state, cx)
    }

    /// The engine answered with this device id.
    fn verify(state: &Entity<AppState>, device: &str, cx: &mut App) {
        state.update(cx, |state, _| {
            state.connection = ConnectionStatus::Ready;
            state.local_device_id = Some(device.into());
        });
    }

    fn engine() -> EngineHandle {
        let (send, _requests) = tokio::sync::mpsc::channel(1);
        let (_reply, receive) = tokio::sync::mpsc::channel(1);
        EngineHandle::from_test_client(zuse_rpc::RpcClient::new(send, receive))
    }

    fn keys(computers: &Computers) -> Vec<String> {
        computers
            .iter()
            .map(|computer| computer.key.clone())
            .collect()
    }

    #[gpui::test]
    fn this_computer_is_always_listed_first(cx: &mut TestAppContext) {
        let f = fixture(cx);
        f.window
            .update(cx, |_, _, cx| {
                let mut computers = Computers::new(f.local.clone());
                assert_eq!(keys(&computers), [LOCAL]);
                computers.add(remote("server", Recipe::Unsaved, &f.boot, cx));
                computers.add(remote("macbook", Recipe::Unsaved, &f.boot, cx));
                assert_eq!(keys(&computers), [LOCAL, "server", "macbook"]);
                let sources: Vec<_> = computers.sources().into_iter().map(|s| s.key).collect();
                assert_eq!(sources, [LOCAL, "server", "macbook"]);
                assert_eq!(
                    computers.sources()[0].data,
                    ChatSource::Local(f.local.clone())
                );

                computers.retain(|remote| remote.key != "server");
                assert_eq!(keys(&computers), [LOCAL, "macbook"]);
                assert_eq!(computers.client_of(LOCAL), Some(f.local.clone()));
                assert!(computers.source_of("server").is_none());
                computers.retain(|_| false);
                assert_eq!(keys(&computers), [LOCAL]);
            })
            .unwrap();
    }

    #[gpui::test]
    fn two_links_to_one_device_become_one_computer(cx: &mut TestAppContext) {
        let f = fixture(cx);
        f.window
            .update(cx, |_, _, cx| {
                let mut computers = Computers::new(f.local.clone());
                verify(&f.local, "laptop", cx);
                for key in ["paired-a", "paired-b", "unverified", "back-to-me"] {
                    computers.add(remote(key, Recipe::Unsaved, &f.boot, cx));
                }
                let state =
                    |index: usize, computers: &Computers| computers.remote()[index].client.clone();
                verify(&state(0, &computers), "macbook", cx);
                verify(&state(1, &computers), "macbook", cx);
                // A restored snapshot's device id is not verified yet.
                state(2, &computers).update(cx, |state, _| {
                    state.local_device_id = Some("macbook".into());
                });
                verify(&state(3, &computers), "laptop", cx);
                assert!(computers.reconcile_identities(cx));
                assert_eq!(keys(&computers), [LOCAL, "paired-a", "unverified"]);
                // A chat in front on the dropped duplicate resolves to the kept one.
                assert_eq!(
                    computers.canonical_key("paired-b").as_deref(),
                    Some("paired-a")
                );
                // One that turned out to be this computer is gone.
                assert_eq!(computers.canonical_key("back-to-me"), None);
                assert_eq!(computers.get("macbook", cx).unwrap().key, "paired-a");
                assert_eq!(computers.get("paired-a", cx).unwrap().id(cx), "macbook");
                assert_eq!(
                    computers.get("unverified", cx).unwrap().id(cx),
                    "unverified"
                );
                // Chats saved with the dropped key still reach the kept one.
                assert_eq!(computers.get("paired-b", cx).unwrap().key, "paired-a");
                assert_eq!(
                    computers.canonical_key("paired-b").as_deref(),
                    Some("paired-a")
                );
                assert_eq!(computers.canonical_key("gone"), None);
                assert!(!computers.reconcile_identities(cx));
            })
            .unwrap();
    }

    /// A paired link and the account route that reach one device become one
    /// computer with both routes: the link first, the account route last.
    #[gpui::test]
    fn a_link_and_the_account_route_to_one_device_merge_their_routes(cx: &mut TestAppContext) {
        use crate::state::{AccountTarget, RouteTarget};
        let f = fixture(cx);
        let authority = zuse_remote::authority::Authority::open(f.boot.data_dir.as_path()).unwrap();
        let (_, invitation) = authority.create("Saved computer").unwrap();
        let link = zuse_remote::PairedTarget::new("http://127.0.0.1:1", invitation).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _runtime = runtime.enter();
        let account = RouteTarget::Account(AccountTarget {
            controller: engine().into(),
            subject: "s".into(),
            environment: "desk".into(),
            label: "Desk".into(),
        });
        f.window
            .update(cx, |_, _, cx| {
                let mut computers = Computers::new(f.local.clone());
                let first = remote(
                    "account:s:desk",
                    Recipe::Routes(ComputerRoutes::single(account.clone())),
                    &f.boot,
                    cx,
                );
                let second = remote(
                    "paired-desk",
                    Recipe::Routes(ComputerRoutes::single(RouteTarget::Paired(link.clone()))),
                    &f.boot,
                    cx,
                );
                verify(&first.client, "desk", cx);
                verify(&second.client, "desk", cx);
                computers.add(first);
                computers.add(second);
                assert!(computers.reconcile_identities(cx));
                assert_eq!(keys(&computers), [LOCAL, "account:s:desk"]);
                let desk = &computers.remote()[0];
                let routes = desk.recipe.routes().unwrap();
                assert_eq!(
                    routes.keys(),
                    [RouteTarget::Paired(link.clone()).key(), account.key()],
                    "the paired link first, the account route last"
                );
                assert_eq!(desk.aliases, ["paired-desk"]);
                assert_eq!(computers.position("paired-desk"), Some(0));
                assert_eq!(
                    computers.position(&RouteTarget::Paired(link.clone()).key()),
                    Some(0),
                    "pairing the same link again finds the computer"
                );
                assert_eq!(routes.expected_device(), Some("desk"));
            })
            .unwrap();
    }

    #[gpui::test]
    fn removing_a_computer_forgets_its_snapshot_but_losing_it_keeps_it(cx: &mut TestAppContext) {
        let f = fixture(cx);
        let authority = zuse_remote::authority::Authority::open(f.boot.data_dir.as_path()).unwrap();
        let recipe = || {
            let (_, invitation) = authority.create("Saved computer").unwrap();
            Recipe::Routes(ComputerRoutes::single(crate::state::RouteTarget::Paired(
                zuse_remote::PairedTarget::new("http://127.0.0.1:1", invitation).unwrap(),
            )))
        };
        let root = f.boot.data_dir.clone();
        f.window
            .update(cx, |_, _, cx| {
                let mut computers = Computers::new(f.local.clone());
                computers.saved.loaded = true;
                for key in ["server", "macbook"] {
                    let remote = remote(key, recipe(), &f.boot, cx);
                    remote.client.update(cx, |state, _| {
                        state.local_device_id = Some(key.into());
                    });
                    computers.add(remote);
                }
                // The window's chat in front, on the server. A computer holds
                // no selection of its own; its snapshot names the window's.
                let front = ChatRef::new("server", "server-chat");
                let saved = |computers: &Computers, cx: &App| -> Vec<(String, Option<String>)> {
                    let saved: saved::Saved =
                        serde_json::from_slice(&computers.encode(Some(front.clone()), cx).unwrap())
                            .unwrap();
                    assert_eq!(saved.front.as_ref(), Some(&front));
                    assert_eq!(saved.active.as_deref(), Some("server"));
                    saved
                        .computers
                        .into_iter()
                        .map(|computer| (computer.key, computer.snapshot.selected))
                        .collect()
                };
                let both = vec![
                    ("server".to_owned(), Some("server-chat".to_owned())),
                    ("macbook".to_owned(), None),
                ];
                assert_eq!(saved(&computers, cx), both);

                // Losing the connection keeps the computer and what it showed.
                computers.remote()[0].client.update(cx, |state, _| {
                    state.connection = ConnectionStatus::Failed("offline".into());
                });
                assert_eq!(saved(&computers, cx), both);

                saved::write_transcript(
                    &root,
                    "server",
                    &saved::CachedChat {
                        chat: "server-chat".into(),
                        entries: Vec::new(),
                    },
                )
                .unwrap();
                computers.forget("server", &root);
                assert_eq!(keys(&computers), [LOCAL, "macbook"]);
                assert_eq!(
                    saved(&computers, cx),
                    [("macbook".to_owned(), None)],
                    "the removed computer is gone"
                );
                assert!(saved::read_transcript(&root, "server").is_none());
            })
            .unwrap();
    }

    #[gpui::test]
    fn each_computer_resolves_to_its_own_engine(cx: &mut TestAppContext) {
        let f = fixture(cx);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let (local, server) = (engine(), engine());
        f.window
            .update(cx, |_, _, cx| {
                let mut computers = Computers::new(f.local.clone());
                assert!(computers.local_engine(cx).is_none());
                f.local
                    .update(cx, |state, _| state.set_test_engine(local.clone()));
                verify(&f.local, "laptop", cx);
                for key in ["server", "asleep"] {
                    computers.add(remote(key, Recipe::Unsaved, &f.boot, cx));
                }
                let server_state = computers.remote()[0].client.clone();
                server_state.update(cx, |state, _| state.set_test_engine(server.clone()));
                verify(&server_state, "server-device", cx);

                let same = |engine: Option<EngineHandle>, expected: &EngineHandle| {
                    engine.is_some_and(|engine| engine.same_connection(expected))
                };
                assert!(
                    same(computers.local_engine(cx), &local),
                    "focus never moves it"
                );
                assert!(same(computers.engine_for(LOCAL, cx), &local));
                assert!(same(computers.engine_for("laptop", cx), &local));
                assert!(same(computers.engine_for("server", cx), &server));
                assert!(same(computers.engine_for("server-device", cx), &server));
                assert!(computers.engine_for("asleep", cx).is_none(), "no fallback");
                assert!(computers.engine_for("unknown", cx).is_none());
            })
            .unwrap();
    }

    #[test]
    fn chat_refs_read_entries_saved_without_a_computer() {
        let local: ChatRef = serde_json::from_str(r#""chat-1""#).unwrap();
        assert_eq!(local, ChatRef::local("chat-1"));
        assert_eq!(serde_json::to_string(&local).unwrap(), r#""chat-1""#);
        let tagged: ChatRef =
            serde_json::from_str(r#"{"computer":"paired:desk","chat":"chat-2"}"#).unwrap();
        assert_eq!(tagged, ChatRef::new("paired:desk", "chat-2"));
        assert_eq!(
            serde_json::from_str::<ChatRef>(&serde_json::to_string(&tagged).unwrap()).unwrap(),
            tagged
        );
        let untagged: ChatRef = serde_json::from_str(r#"{"chat":"chat-3"}"#).unwrap();
        assert!(untagged.is_local());
        let list: Vec<ChatRef> =
            serde_json::from_str(r#"["a",{"computer":"desk","chat":"b"}]"#).unwrap();
        assert_eq!(list, [ChatRef::local("a"), ChatRef::new("desk", "b")]);

        // Settings keys: this computer's stay the bare id they always were.
        assert_eq!(ChatRef::local("root").storage_key(), "root");
        let remote = ChatRef::new("paired:http://10.0.0.2:7000:abc", "root");
        assert_eq!(remote.storage_key(), "root@paired:http://10.0.0.2:7000:abc");
        assert_eq!(ChatRef::from_storage_key(&remote.storage_key()), remote);
        assert_eq!(ChatRef::from_storage_key("root"), ChatRef::local("root"));
    }

    /// A computer that keeps dropping off is often offline; this computer
    /// never is.
    #[gpui::test]
    fn a_computer_that_keeps_dropping_is_often_offline(cx: &mut TestAppContext) {
        let f = fixture(cx);
        f.window
            .update(cx, |_, _, cx| {
                let mut computers = Computers::new(f.local.clone());
                computers.add(remote("laptop", Recipe::Unsaved, &f.boot, cx));
                let laptop = computers.remote()[0].client.clone();
                for _ in 0..2 {
                    verify(&laptop, "laptop", cx);
                    computers.note_health(cx);
                    laptop.update(cx, |state, _| {
                        state.connection = ConnectionStatus::Failed("offline".into());
                    });
                    computers.note_health(cx);
                }
                assert_eq!(computers.remote()[0].offline_drops, 2);
                assert!(computers.remote()[0].often_offline());
                assert!(!computers.local().often_offline());
            })
            .unwrap();
    }

    #[gpui::test]
    fn cloud_work_always_resolves_to_this_computer(cx: &mut TestAppContext) {
        let f = fixture(cx);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let (local, server, replacement) = (engine(), engine(), engine());
        let same = |engine: Option<EngineHandle>, expected: &EngineHandle| {
            engine.is_some_and(|engine| engine.same_connection(expected))
        };
        f.window
            .update(cx, |_, _, cx| {
                let mut computers = Computers::new(f.local.clone());
                f.local
                    .update(cx, |state, _| state.set_test_engine(local.clone()));
                let remote = remote("server", Recipe::Unsaved, &f.boot, cx);
                let server_state = remote.client.clone();
                server_state.update(cx, |state, _| state.set_test_engine(server.clone()));
                computers.add(remote);

                // The first shell claimed this computer; another computer's
                // shell opening later does not take its place.
                assert!(is_this_computer(f.local.entity_id(), cx));
                assert!(!is_this_computer(server_state.entity_id(), cx));
                // Every cloud path asks for this computer's engine, with
                // another computer in front or not.
                assert!(same(local_engine(cx), &local));
                assert!(same(computers.local_engine(cx), &local));
                // The other computer's own work still runs on it.
                assert!(same(serving_engine(server_state.read(cx), cx), &server));
                assert!(same(serving_engine(f.local.read(cx), cx), &local));

                // Only this computer's state runs the account watches, on
                // its own engine; another computer's state runs none and
                // reads the app-wide account instead.
                server_state.update(cx, |state, cx| state.start_cloud_watches(cx));
                assert!(server_state.read(cx).cloud_watch_engine().is_none());
                f.local
                    .update(cx, |state, cx| state.start_cloud_watches(cx));
                assert!(same(f.local.read(cx).cloud_watch_engine().cloned(), &local));
                f.local
                    .update(cx, |state, _| state.set_test_engine(replacement.clone()));
            })
            .unwrap();
        cx.update(|cx| assert!(same(local_engine(cx), &replacement)));
    }

    /// An offline computer's snapshot says when it was last live, and a
    /// restored one reads as cached from then; a connected one's is live
    /// until the file was written. Only Remove drops a snapshot.
    #[gpui::test]
    fn an_offline_computer_saves_when_it_was_last_live(cx: &mut TestAppContext) {
        let f = fixture(cx);
        let authority = zuse_remote::authority::Authority::open(f.boot.data_dir.as_path()).unwrap();
        let recipe = || {
            let (_, invitation) = authority.create("Saved computer").unwrap();
            Recipe::Routes(ComputerRoutes::single(crate::state::RouteTarget::Paired(
                zuse_remote::PairedTarget::new("http://127.0.0.1:1", invitation).unwrap(),
            )))
        };
        let root = f.boot.data_dir.clone();
        let dropped = chrono::Utc::now() - chrono::TimeDelta::minutes(5);
        f.window
            .update(cx, |_, _, cx| {
                let mut computers = Computers::new(f.local.clone());
                computers.saved.loaded = true;
                for key in ["server", "macbook"] {
                    let remote = remote(key, recipe(), &f.boot, cx);
                    verify(&remote.client, key, cx);
                    computers.add(remote);
                }
                computers.remote()[0].client.update(cx, |state, _| {
                    state.connection = ConnectionStatus::Failed("offline".into());
                    state.cached_as_of = Some(dropped);
                });
                assert_eq!(computers.remote()[0].health(cx), Health::Offline);
                assert_eq!(
                    computers.remote()[0].freshness(cx),
                    Freshness::Cached {
                        as_of: Some(dropped)
                    }
                );
                assert_eq!(computers.remote()[1].health(cx), Health::Connected);
                assert_eq!(computers.remote()[1].freshness(cx), Freshness::Live);

                let saved: saved::Saved =
                    serde_json::from_slice(&computers.encode(None, cx).unwrap()).unwrap();
                let seen: Vec<_> = saved
                    .computers
                    .iter()
                    .map(|computer| (computer.key.as_str(), computer.snapshot.seen_at))
                    .collect();
                assert_eq!(seen, [("server", Some(dropped)), ("macbook", None)]);

                let written = chrono::Utc::now();
                computers.saved.saved_at = Some(written);
                assert_eq!(
                    computers.cached_as_of(&saved.computers[0].snapshot),
                    Some(dropped)
                );
                assert_eq!(
                    computers.cached_as_of(&saved.computers[1].snapshot),
                    Some(written),
                    "connected when saved: live until the file was written"
                );

                computers.forget("server", &root);
                assert_eq!(keys(&computers), [LOCAL, "macbook"]);
            })
            .unwrap();
    }
}
