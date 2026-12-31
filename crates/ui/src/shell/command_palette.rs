//! Global search over actions, conversations and the focused chat's
//! workspace, using the sidebar's conversation rows. Results are grouped in
//! sections; tabs narrow them to one kind.
use super::*;
use crate::appearance::AppearanceMode;
use crate::files::client::{FilesClientError, FilesRequestContext, WorkspaceFilesClient};
use crate::transcript::MessageTarget;
use zuse_protocol::message_search::{
    MessageHit, SearchMessagesRequest, SearchMessagesResult, long_enough,
};
use zuse_protocol::{
    SearchWorkspaceContentRequest, SearchWorkspaceFilesRequest, WorkspaceContentMatch,
    WorkspaceEntryKind, WorkspaceFileSearchMatch, WorkspaceSearchIndexState, WorkspaceTarget,
};

/// Key context of the palette card: its mod-1…4 tab bindings live here.
pub(super) const KEY_CONTEXT: &str = "CommandPalette";
/// Rows a section shows under All; its own tab shows the long limit.
const ALL_TAB_LIMIT: usize = 5;
const THREADS_TAB_LIMIT: usize = 50;
const MESSAGES_TAB_LIMIT: usize = 50;
const FILES_TAB_LIMIT: usize = 50;
const CONTENT_TAB_LIMIT: usize = 100;
const CONTENT_MATCHES_PER_FILE: usize = 3;
/// Shorter workspace queries match nearly everything; they are not sent.
const MIN_WORKSPACE_QUERY_CHARS: usize = 2;
/// Content search waits for typing to pause; name search does not.
const CONTENT_DEBOUNCE: Duration = Duration::from_millis(80);
/// Refresh partial results until the host finishes its initial scan,
/// doubling the wait up to [`CONTENT_INDEX_RETRY_MAX`]: without a content
/// index every refresh is a full grep, and a large folder can scan for long.
const CONTENT_INDEX_RETRY: Duration = Duration::from_millis(500);
const CONTENT_INDEX_RETRY_MAX: Duration = Duration::from_secs(2);
const FILE_INDEX_RETRY: Duration = Duration::from_millis(500);
/// Message search waits this long for the other computers. One that is
/// slower, offline or older is left out without a word.
const OTHER_COMPUTERS_WAIT: Duration = Duration::from_millis(600);
/// "No results" waits for a pause in typing: the first letters of a query
/// match little, and messages are searched from the third on.
const NO_RESULTS_PAUSE: Duration = Duration::from_millis(300);
const RESULTS_FADE_BAND: f32 = 18.0;
/// The palette without its results: search field, tabs, footer and borders.
const PALETTE_CHROME_HEIGHT: f32 = 137.0;

pub(super) struct CommandPalette {
    search: Entity<ComposerInput>,
    focus: FocusHandle,
    previous_focus: Option<FocusHandle>,
    tab: Tab,
    /// The highlighted row, kept by identity so results arriving around it
    /// never move it; `active_index` is where it was, for when it vanishes.
    active: Option<RowKey>,
    active_index: usize,
    enter_press: EnterPress,
    /// Enter was pressed before the rows for the text it follows were there.
    enter_waits: bool,
    // Claim focus during mount so the shell does not restore the composer
    // while this input is still absent from the dispatch tree.
    focus_pending: bool,
    scroll: gpui::ScrollHandle,
    /// File-name matches in the focused chat's workspace.
    files: WorkspaceQuery<Vec<WorkspaceFileSearchMatch>>,
    /// The workspace whose index a probe found ready during this palette
    /// session: name searches there skip the readiness probe, saving a round
    /// trip per keystroke on remote hosts.
    files_ready: Option<WorkspaceTarget>,
    /// Content matches in the focused chat's workspace.
    content: WorkspaceQuery<Vec<WorkspaceContentMatch>>,
    /// Chats by what was said in them, on every connected computer.
    messages: WorkspaceQuery<Vec<FoundMessage>>,
    /// In Files as last shown under All. It stays as it was until the
    /// messages above it are there, so its rows change once and never get
    /// pushed down.
    below_messages: Option<PaletteSection>,
    /// A query no message matched. Adding to it matches none either, so "No
    /// results" can stay up instead of blinking with every letter.
    nothing_for: Option<String>,
    /// Runs while the query is still being typed.
    typing: Option<Task<()>>,
    _search_events: Subscription,
}

/// An asynchronous workspace section's request state. Rows from the last
/// answer stay up while a newer query runs.
#[derive(Default)]
struct WorkspaceQuery<T> {
    /// Bumped per request; an answer to an older one is dropped.
    generation: u64,
    loading: bool,
    /// The host's index was still scanning at the last answer.
    indexing: bool,
    error: Option<SharedString>,
    results: T,
    task: Option<Task<()>>,
}

impl<T: Default> WorkspaceQuery<T> {
    /// Forget everything, cancelling any request in flight.
    fn clear(&mut self) {
        self.generation += 1;
        *self = Self {
            generation: self.generation,
            ..Self::default()
        };
    }

    /// Start a request; the returned generation identifies its answer.
    fn begin(&mut self) -> u64 {
        self.generation += 1;
        self.loading = true;
        self.generation
    }

    /// [`Self::status`] without failures: a default list that a host can't
    /// serve (one that predates empty-query search) quietly shows nothing.
    fn progress(&self) -> Option<SharedString> {
        if self.indexing {
            Some("Indexing…".into())
        } else if self.loading {
            Some("Searching…".into())
        } else {
            None
        }
    }

    /// Header status while loading, while the host indexes, or after a
    /// failure.
    fn status(&self) -> Option<SharedString> {
        if self.loading && !self.indexing {
            Some("Searching…".into())
        } else {
            self.lasting_status()
        }
    }

    /// [`Self::status`] without "Searching…", which comes and goes with every
    /// letter and would push the sections below it around.
    fn lasting_status(&self) -> Option<SharedString> {
        if self.indexing {
            Some("Indexing…".into())
        } else {
            self.error.clone()
        }
    }

    /// Settle the request `generation` with its answer; `false` when a newer
    /// request superseded it.
    fn finish(
        &mut self,
        generation: u64,
        result: Result<(T, bool), FilesClientError>,
        what: &str,
    ) -> bool {
        if self.generation != generation {
            return false;
        }
        self.loading = false;
        match result {
            Ok((results, indexing)) => {
                self.error = None;
                self.indexing = indexing;
                self.results = results;
            }
            Err(error) => {
                tracing::warn!(%error, "palette {what} search failed");
                self.error = Some(search_error_message(&error, what));
                self.indexing = false;
                self.results = T::default();
            }
        }
        true
    }
}

/// A message search result and the key of the computer that holds its chat.
#[derive(Clone, Debug, PartialEq)]
struct FoundMessage {
    computer: String,
    hit: MessageHit,
}

/// Every computer's answer in one list. Their scores do not compare, so the
/// best of each comes first, then the second of each, and so on.
fn merge_messages(answers: Vec<(String, Vec<MessageHit>)>) -> Vec<FoundMessage> {
    let mut found: Vec<_> = answers
        .into_iter()
        .flat_map(|(computer, hits)| {
            hits.into_iter().enumerate().map(move |(place, hit)| {
                let computer = computer.clone();
                (place, FoundMessage { computer, hit })
            })
        })
        .collect();
    found.sort_by_key(|(place, found)| (*place, std::cmp::Reverse(found.hit.at)));
    found.into_iter().map(|(_, found)| found).collect()
}

async fn ask_for_messages(
    engine: &crate::state::EngineHandle,
    params: serde_json::Value,
) -> Result<SearchMessagesResult, FilesClientError> {
    // Scoped: a search nobody waits for any more stops on the engine too.
    let answer = engine
        .client()
        .call_scoped(methods::SEARCH_MESSAGES, params);
    match answer.await {
        Ok(value) => serde_json::from_value(value)
            .map_err(|error| FilesClientError::Decode(error.to_string())),
        // An engine from before message search has none.
        Err(zuse_rpc::RpcError::UnknownMethod(_)) => Ok(SearchMessagesResult::default()),
        Err(error) => Err(error.into()),
    }
}

/// The focused chat's workspace connection, when it has one.
fn palette_workspace(shell: &Shell, cx: &App) -> Option<WorkspaceFilesClient> {
    if shell.chat(cx).active_chat.is_empty() {
        return None;
    }
    let state = shell.state.read(cx);
    let context = FilesRequestContext::for_chat(state, &shell.chat(cx).active_chat)?;
    Some(WorkspaceFilesClient::new(state.engine()?.clone(), context))
}

/// `what` ("file" or "content") names the search in the message.
fn search_error_message(error: &FilesClientError, what: &str) -> SharedString {
    match error {
        FilesClientError::Unsupported(_) => {
            let subject = if what == "content" {
                "file contents"
            } else {
                "files"
            };
            format!("The session's device runs an older zuse — update it to search its {subject}")
                .into()
        }
        FilesClientError::Transport(_) => "The session's device is unreachable".into(),
        FilesClientError::Encode(_)
        | FilesClientError::Decode(_)
        | FilesClientError::Request(_) => "Search failed".into(),
    }
}

// X11 suppresses synthetic repeat releases but sends repeated keydowns with
// is_held=false. Keep our own latch until the physical key is released.
#[derive(Default)]
struct EnterPress {
    down: bool,
}

impl EnterPress {
    fn press(&mut self, is_held: bool) -> bool {
        let was_down = std::mem::replace(&mut self.down, true);
        !was_down && !is_held
    }

    fn release(&mut self) {
        self.down = false;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Tab {
    #[default]
    All,
    Threads,
    Commands,
    Files,
}

impl Tab {
    pub(super) const ALL: [Tab; 4] = [Tab::All, Tab::Threads, Tab::Commands, Tab::Files];

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Threads => "Threads",
            Self::Commands => "Commands",
            Self::Files => "Files",
        }
    }

    fn index(self) -> usize {
        Self::ALL.iter().position(|tab| *tab == self).unwrap_or(0)
    }

    /// The neighbouring tab, wrapping (tab / shift-tab).
    fn step(self, forward: bool) -> Self {
        let count = Self::ALL.len();
        let next = if forward {
            self.index() + 1
        } else {
            self.index() + count - 1
        };
        Self::ALL[next % count]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    RecentFiles,
    QuickActions,
    RecentThreads,
    Threads,
    Messages,
    Commands,
    Files,
    InFiles,
}

impl Section {
    fn title(self) -> &'static str {
        match self {
            Self::RecentFiles => "Recent Files",
            Self::QuickActions => "Quick Actions",
            Self::RecentThreads => "Recent Threads",
            Self::Threads => "Threads",
            Self::Messages => "Messages",
            Self::Commands => "Commands",
            Self::Files => "Files",
            Self::InFiles => "In Files",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Command {
    NewChat,
    NewProject,
    Settings,
    Theme(AppearanceMode),
    /// Hides sensitive text, or shows it again.
    HideSensitiveText(bool),
    ArchiveThread,
    /// Copies the draft in front as a link; `run` adds its project, agent
    /// and model.
    CopyPromptLink {
        run: bool,
    },
    /// Opens another workspace: its id, name and place in the switcher.
    Workspace {
        id: String,
        name: String,
        slot: usize,
    },
    NextWorkspace,
    PrevWorkspace,
    /// Replays the guided tour of the app.
    Tour,
    Wrapped(zuse_protocol::wrapped::Edition),
}

impl Command {
    fn label(&self) -> SharedString {
        match self {
            Self::Workspace { name, .. } => format!("Switch to workspace {name}").into(),
            Self::NextWorkspace => settings::keybindings::Command::NextWorkspace.label().into(),
            Self::PrevWorkspace => settings::keybindings::Command::PrevWorkspace.label().into(),
            Self::Wrapped(edition) => format!("Open Wrapped {}", edition.year).into(),
            other => other.fixed_label().into(),
        }
    }

    fn fixed_label(&self) -> &'static str {
        match self {
            Self::Workspace { .. }
            | Self::NextWorkspace
            | Self::PrevWorkspace
            | Self::Wrapped(_) => "",
            Self::NewChat => "New chat",
            Self::NewProject => "New project",
            Self::Settings => "Open settings",
            Self::Theme(AppearanceMode::System) => "Switch to system theme",
            Self::Theme(AppearanceMode::Light) => "Switch to light theme",
            Self::Theme(AppearanceMode::Dark) => "Switch to dark theme",
            Self::HideSensitiveText(true) => "Hide sensitive text",
            Self::HideSensitiveText(false) => "Show sensitive text",
            Self::ArchiveThread => "Archive thread",
            Self::CopyPromptLink { run: false } => "Copy prompt link",
            Self::CopyPromptLink { run: true } => "Copy prompt link with project and model",
            Self::Tour => "Take the tour",
        }
    }

    fn icon(&self) -> &'static str {
        match self {
            Self::NewChat => icons::PEN_NEW_SQUARE,
            Self::NewProject => icons::FOLDER,
            Self::Settings => icons::SETTINGS,
            Self::Theme(mode) => mode.icon(),
            Self::HideSensitiveText(true) => icons::EYE_CLOSED,
            Self::HideSensitiveText(false) => icons::EYE,
            Self::ArchiveThread => icons::ARCHIVE_MINIMALISTIC,
            Self::CopyPromptLink { .. } => icons::BROWSER_LINK,
            Self::Tour => icons::MAGIC_STICK_3,
            Self::Wrapped(_) => icons::CALENDAR,
            Self::Workspace { .. } | Self::NextWorkspace | Self::PrevWorkspace => icons::FOLDER,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum RowKind {
    Command(Command),
    Chat(String),
    ComputerChat(super::sidebar_model::ComputerRow),
    /// A path in the focused chat's workspace.
    File {
        path: String,
        is_dir: bool,
    },
    /// A line of a file in the focused chat's workspace.
    Content(WorkspaceContentMatch),
    /// Something said in a chat.
    Message(FoundMessage),
}

#[derive(Clone, Debug, PartialEq)]
struct PaletteRow {
    section: Section,
    kind: RowKind,
}

/// A row's identity across result refreshes.
#[derive(Clone, Debug, PartialEq, Eq)]
struct RowKey(Section, String);

impl PaletteRow {
    fn new(section: Section, kind: RowKind) -> Self {
        Self { section, kind }
    }

    fn key(&self) -> RowKey {
        let id = match &self.kind {
            RowKind::Command(command) => format!("command:{}", command.label()),
            RowKind::Chat(id) => format!("chat:{id}"),
            RowKind::ComputerChat(target) => {
                format!("computer-chat:{}:{}", target.computer, target.row.key())
            }
            RowKind::File { path, .. } => format!("file:{path}"),
            RowKind::Content(found) => {
                format!("content:{}:{}:{}", found.path, found.line, found.column)
            }
            RowKind::Message(found) => format!("message:{}:{}", found.computer, found.hit.chat_id),
        };
        RowKey(self.section, id)
    }
}

/// One titled group of rows, already limited for the tab.
#[derive(Clone, Debug, PartialEq)]
struct PaletteSection {
    section: Section,
    rows: Vec<PaletteRow>,
    /// Shown beside the title: "Searching…", or why the search failed.
    status: Option<SharedString>,
}

impl PaletteSection {
    fn new(section: Section, kinds: impl IntoIterator<Item = RowKind>) -> Self {
        Self {
            section,
            rows: kinds
                .into_iter()
                .map(|kind| PaletteRow::new(section, kind))
                .collect(),
            status: None,
        }
    }

    fn with_status(mut self, status: Option<SharedString>) -> Self {
        self.status = status;
        self
    }

    fn is_empty(&self) -> bool {
        self.rows.is_empty() && self.status.is_none()
    }
}

fn matches_query(query: &str, text: &str) -> bool {
    let text = text.to_lowercase();
    query.split_whitespace().all(|word| text.contains(word))
}

/// `can_archive`: a focused, unarchived chat exists for Archive thread.
/// `has_draft`: the message box holds text to share.
///
/// `workspaces`: the ones that can be switched to.
fn commands_for(
    query: &str,
    is_dark: bool,
    text_hidden: bool,
    can_archive: bool,
    has_draft: bool,
    workspaces: Vec<Command>,
    wrapped: zuse_protocol::wrapped::Edition,
) -> Vec<Command> {
    let step = !workspaces.is_empty() && !query.trim().is_empty();
    [
        Command::NewChat,
        Command::NewProject,
        Command::Settings,
        Command::Theme(if is_dark {
            AppearanceMode::Light
        } else {
            AppearanceMode::Dark
        }),
        Command::HideSensitiveText(!text_hidden),
    ]
    .into_iter()
    .chain(can_archive.then_some(Command::ArchiveThread))
    .chain(
        has_draft
            .then_some([false, true].map(|run| Command::CopyPromptLink { run }))
            .into_iter()
            .flatten(),
    )
    .chain(workspaces)
    .chain(
        step.then_some([Command::NextWorkspace, Command::PrevWorkspace])
            .into_iter()
            .flatten(),
    )
    // Found by searching ("tour"), never in the default list.
    .chain((!query.trim().is_empty()).then_some(Command::Tour))
    .chain((wrapped.announced || !query.trim().is_empty()).then_some(Command::Wrapped(wrapped)))
    .filter(|command| matches_query(query, &command.label()))
    .collect()
}

/// A path's last segment and the folder holding it (empty at the root).
fn split_path(path: &str) -> (&str, &str) {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rsplit_once('/') {
        Some((parent, name)) => (name, parent),
        None => (trimmed, ""),
    }
}

/// The scroll container's child index of flat row `row_ix`: each section
/// mounts a header before its rows.
fn child_index(sections: &[PaletteSection], row_ix: usize) -> usize {
    let mut rows_before = 0;
    for (section_ix, section) in sections.iter().enumerate() {
        if row_ix < rows_before + section.rows.len() {
            return row_ix + section_ix + 1;
        }
        rows_before += section.rows.len();
    }
    row_ix + sections.len()
}

/// The child to scroll into view for row `row_ix`: its section header when
/// it is the section's first row, so the header stays visible with it.
fn scroll_child_index(sections: &[PaletteSection], row_ix: usize) -> usize {
    let mut rows_before = 0;
    for (section_ix, section) in sections.iter().enumerate() {
        if row_ix < rows_before + section.rows.len() {
            let child = row_ix + section_ix + 1;
            return if row_ix == rows_before {
                child - 1
            } else {
                child
            };
        }
        rows_before += section.rows.len();
    }
    child_index(sections, row_ix)
}

/// Navigation order: every row of every section, headers skipped.
fn flat_rows(sections: &[PaletteSection]) -> Vec<&PaletteRow> {
    sections.iter().flat_map(|section| &section.rows).collect()
}

/// Where the row `active` sits in `rows`: found by identity when still
/// listed, else `fallback` clamped.
fn row_position(active: Option<&RowKey>, fallback: usize, rows: &[&PaletteRow]) -> usize {
    active
        .and_then(|key| rows.iter().position(|row| &row.key() == key))
        .unwrap_or_else(|| fallback.min(rows.len().saturating_sub(1)))
}

impl CommandPalette {
    fn active_position(&self, rows: &[&PaletteRow]) -> usize {
        row_position(self.active.as_ref(), self.active_index, rows)
    }

    fn set_active(&mut self, rows: &[&PaletteRow], index: usize) {
        self.active_index = index;
        self.active = rows.get(index).map(|row| row.key());
    }

    fn reset_active(&mut self) {
        self.active = None;
        self.active_index = 0;
        self.enter_waits = false;
    }

    /// Whether `row`, the highlighted one, is left from the text before, or is
    /// missing because nothing has answered yet.
    fn outdated(&self, row: Option<&PaletteRow>) -> bool {
        let messages = self.messages.loading;
        match row.map(|row| &row.kind) {
            Some(RowKind::Message(_)) => messages,
            Some(RowKind::File { .. }) => self.files.loading,
            // Under All they wait for the messages above them.
            Some(RowKind::Content(_)) => self.content.loading || (messages && self.tab == Tab::All),
            Some(_) => false,
            None => {
                // The next answer may bring the first message.
                let indexing =
                    self.messages.indexing && matches!(self.tab, Tab::All | Tab::Threads);
                messages || indexing || self.files.loading || self.content.loading
            }
        }
    }
}

impl Shell {
    pub(super) fn reset_command_palette_key_state(&mut self) {
        if let Some(palette) = self.command_palette.as_mut() {
            palette.enter_press.release();
        }
    }

    pub(super) fn toggle_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.command_palette.is_some() {
            self.close_command_palette(window, cx);
            return;
        }
        self.close_add_space(cx);
        let search = cx.new(|cx| {
            ComposerInput::with_context(
                "Search threads, messages, commands and files…",
                "PaletteSearch",
                cx,
            )
        });
        let events = cx.subscribe(&search, |this, _, event, cx| {
            if matches!(event, ComposerInputEvent::Edited) {
                if let Some(palette) = this.command_palette.as_mut() {
                    palette.reset_active();
                    palette.scroll.set_offset(gpui::point(px(0.0), px(0.0)));
                    palette.typing = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(NO_RESULTS_PAUSE).await;
                        this.update(cx, |shell, cx| {
                            if let Some(palette) = shell.command_palette.as_mut() {
                                palette.typing = None;
                                cx.notify();
                            }
                        })
                        .ok();
                    }));
                }
                this.search_palette_workspace(cx);
                this.search_palette_messages(cx);
                cx.notify();
            }
        });
        let previous_focus = window.focused(cx);
        self.command_palette = Some(CommandPalette {
            search,
            focus: cx.focus_handle(),
            previous_focus,
            tab: Tab::All,
            active: None,
            active_index: 0,
            enter_press: EnterPress::default(),
            enter_waits: false,
            focus_pending: true,
            scroll: gpui::ScrollHandle::new(),
            files: WorkspaceQuery::default(),
            files_ready: None,
            content: WorkspaceQuery::default(),
            messages: WorkspaceQuery::default(),
            below_messages: None,
            nothing_for: None,
            typing: None,
            _search_events: events,
        });
        self.desktop_event(zuse_analytics::desktop::Event::PaletteOpened, cx);
        // Load the default Files list (recently changed files) right away.
        self.search_palette_workspace(cx);
        cx.notify();
    }

    pub(super) fn select_palette_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        let Some(palette) = self.command_palette.as_mut() else {
            return;
        };
        if palette.tab != tab {
            palette.tab = tab;
            palette.reset_active();
            palette.scroll.set_offset(gpui::point(px(0.0), px(0.0)));
            let tab = match tab {
                Tab::All => zuse_analytics::desktop::PaletteTab::All,
                Tab::Threads => zuse_analytics::desktop::PaletteTab::Threads,
                Tab::Commands => zuse_analytics::desktop::PaletteTab::Commands,
                Tab::Files => zuse_analytics::desktop::PaletteTab::Files,
            };
            self.desktop_event(
                zuse_analytics::desktop::Event::PaletteTabChanged { tab },
                cx,
            );
            cx.notify();
        }
    }

    pub(super) fn close_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(palette) = self.command_palette.take() {
            if let Some(focus) = palette.previous_focus {
                window.focus(&focus, cx);
            }
            cx.notify();
        }
    }

    /// Look the query up in the focused workspace: file names at once,
    /// contents once typing pauses.
    fn search_palette_workspace(&mut self, cx: &mut Context<Self>) {
        let workspace = palette_workspace(self, cx);
        let Some(palette) = self.command_palette.as_mut() else {
            return;
        };
        let query = palette.search.read(cx).text().trim().to_owned();
        // An empty query lists the workspace's recent files (the default
        // Files list); a single character is too broad to search.
        let Some(client) = workspace
            .filter(|_| query.is_empty() || query.chars().count() >= MIN_WORKSPACE_QUERY_CHARS)
        else {
            palette.files.clear();
            palette.content.clear();
            return;
        };

        let generation = palette.files.begin();
        let request = SearchWorkspaceFilesRequest {
            target: client.target().clone(),
            query: query.clone(),
            include_ignored: false,
            limit: Some(FILES_TAB_LIMIT as u16),
        };
        let names = client.clone();
        let target = client.target().clone();
        // The default list is a plain request: readiness is probed for typed
        // queries, whose partial answers are worth retrying.
        let mut probe = !request.query.is_empty() && palette.files_ready.as_ref() != Some(&target);
        palette.files.task = Some(cx.spawn(async move |this, cx| {
            loop {
                let mut ready = false;
                let result = async {
                    // SearchWorkspaceFiles keeps its list-shaped wire response.
                    // Check readiness BEFORE searching: a scan finishing after
                    // a partial answer must still trigger one final search.
                    // Once ready, the index stays built while in use, so later
                    // keystrokes go straight to the search.
                    let indexing = if probe {
                        match names.warm_search().await {
                            Ok(warm) => warm.state == WorkspaceSearchIndexState::Building,
                            // Older hosts search without the new index/warm method.
                            Err(FilesClientError::Unsupported(_)) => false,
                            Err(error) => return Err(error),
                        }
                    } else {
                        false
                    };
                    ready = probe && !indexing;
                    names
                        .search(request.clone())
                        .await
                        .map(|found| (found, indexing))
                }
                .await;
                probe &= !ready;
                let target = target.clone();
                let retry = this
                    .update(cx, |shell, cx| {
                        let Some(palette) = shell.command_palette.as_mut() else {
                            return false;
                        };
                        if ready {
                            palette.files_ready = Some(target);
                        }
                        if !palette.files.finish(generation, result, "file") {
                            return false;
                        }
                        cx.notify();
                        palette.files.indexing
                    })
                    .unwrap_or(false);
                if !retry {
                    break;
                }
                // Keep partial rows and selection; replacing the query or
                // closing the palette drops this task and cancels retries.
                cx.background_executor().timer(FILE_INDEX_RETRY).await;
            }
        }));

        if query.is_empty() {
            palette.content.clear();
            return;
        }
        let generation = palette.content.begin();
        let request = SearchWorkspaceContentRequest {
            target: client.target().clone(),
            query,
            limit: Some(CONTENT_TAB_LIMIT as u16),
            per_file_limit: Some(CONTENT_MATCHES_PER_FILE as u16),
        };
        palette.content.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CONTENT_DEBOUNCE).await;
            let mut delay = CONTENT_INDEX_RETRY;
            loop {
                let result = client
                    .search_content(request.clone())
                    .await
                    .map(|found| (found.matches, found.indexing));
                let retry = this
                    .update(cx, |shell, cx| {
                        let Some(palette) = shell.command_palette.as_mut() else {
                            return false;
                        };
                        if !palette.content.finish(generation, result, "content") {
                            return false;
                        }
                        cx.notify();
                        palette.content.indexing
                    })
                    .unwrap_or(false);
                if !retry {
                    break;
                }
                // Keep partial rows and their selection visible. Replacing the
                // query or closing the palette drops this task, cancelling the
                // wait as well as any in-flight request.
                cx.background_executor().timer(delay).await;
                delay = (delay * 2).min(CONTENT_INDEX_RETRY_MAX);
            }
        }));
    }

    /// Look the query up in what was said in this computer's chats and those of
    /// the connected ones, once typing pauses. Each engine searches its own
    /// chats, and cuts and marks the matches.
    fn search_palette_messages(&mut self, cx: &mut Context<Self>) {
        let engine = self.state.read(cx).engine().cloned();
        let others: Vec<_> = self
            .computer_sources(cx)
            .into_iter()
            .filter(|source| source.key != crate::computers::LOCAL)
            .filter_map(|source| {
                let state = source.data.read(cx);
                let engine = state.engine().filter(|_| !state.computer_offline())?;
                Some((source.key, engine.clone()))
            })
            .collect();
        let Some(palette) = self.command_palette.as_mut() else {
            return;
        };
        let query = palette.search.read(cx).text().trim().to_owned();
        let Some(engine) = engine.filter(|_| long_enough(&query)) else {
            palette.messages.clear();
            return;
        };
        let generation = palette.messages.begin();
        let params = serde_json::json!(SearchMessagesRequest {
            query: query.clone(),
            limit: Some(MESSAGES_TAB_LIMIT as u16),
        });
        palette.messages.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CONTENT_DEBOUNCE).await;
            let mut delay = CONTENT_INDEX_RETRY;
            loop {
                let elsewhere = futures::future::join_all(others.iter().map(|(key, engine)| {
                    let wait = cx.background_executor().timer(OTHER_COMPUTERS_WAIT);
                    let answer = Box::pin(ask_for_messages(engine, params.clone()));
                    async move {
                        match futures::future::select(answer, wait).await {
                            futures::future::Either::Left((Ok(answer), _)) => {
                                Some((key.clone(), answer))
                            }
                            _ => None,
                        }
                    }
                }));
                let (here, elsewhere) =
                    futures::join!(ask_for_messages(&engine, params.clone()), elsewhere);
                let (here, failed) = match here {
                    Ok(here) => (Some((crate::computers::LOCAL.into(), here)), None),
                    Err(error) => (None, Some(error)),
                };
                let answers: Vec<_> = here
                    .into_iter()
                    .chain(elsewhere.into_iter().flatten())
                    .collect();
                let indexing = answers.iter().any(|(_, answer)| answer.indexing);
                let hits = answers.into_iter().map(|(key, answer)| (key, answer.hits));
                let hits = merge_messages(hits.collect());
                // This computer's failure takes nothing from the others' answers.
                let (result, error) = match failed {
                    Some(error) if hits.is_empty() && !indexing => (Err(error), None),
                    failed => (Ok((hits, indexing)), failed),
                };
                let retry = this
                    .update(cx, |shell, cx| {
                        let Some(palette) = shell.command_palette.as_mut() else {
                            return false;
                        };
                        if !palette.messages.finish(generation, result, "message") {
                            return false;
                        }
                        if let Some(error) = &error {
                            palette.messages.error = Some(search_error_message(error, "message"));
                        }
                        let messages = &palette.messages;
                        if messages.results.is_empty()
                            && messages.error.is_none()
                            && !messages.indexing
                        {
                            palette.nothing_for = Some(query.clone());
                        }
                        cx.notify();
                        palette.messages.indexing
                    })
                    .unwrap_or(false);
                if !retry {
                    break;
                }
                cx.background_executor().timer(delay).await;
                delay = (delay * 2).min(CONTENT_INDEX_RETRY_MAX);
            }
        }));
    }

    /// The chats listed under Messages, in order.
    #[cfg(test)]
    pub(super) fn palette_messages(&self, cx: &App) -> Vec<crate::computers::ChatRef> {
        flat_rows(&self.palette_sections(cx))
            .into_iter()
            .filter_map(|row| match &row.kind {
                RowKind::Message(found) => Some(crate::computers::ChatRef::new(
                    found.computer.clone(),
                    found.hit.chat_id.clone(),
                )),
                _ => None,
            })
            .collect()
    }

    /// The chat a message was found in, from its computer's list.
    fn found_chat<'a>(&self, found: &FoundMessage, cx: &'a App) -> Option<&'a zuse_protocol::Chat> {
        let source = self.computers.source_of(&found.computer)?;
        let chats = &source.read(cx).chats;
        chats.iter().find(|chat| chat.id == found.hit.chat_id)
    }

    /// The workspaces the palette can switch to: every one but this.
    fn palette_workspaces(&self, cx: &App) -> Vec<Command> {
        let Some(card) = &self.workspace_card else {
            return Vec::new();
        };
        let card = card.read(cx);
        let open = card
            .scope()
            .map(|(_, organization)| organization.unwrap_or_else(|| "personal".into()));
        card.choices()
            .into_iter()
            .enumerate()
            .filter(|(_, (id, _))| Some(id) != open.as_ref())
            .map(|(slot, (id, name))| Command::Workspace { id, name, slot })
            .collect()
    }

    /// The open palette's sections for its tab and query.
    fn palette_sections(&self, cx: &App) -> Vec<PaletteSection> {
        let Some(palette) = &self.command_palette else {
            return Vec::new();
        };
        let query = palette.search.read(cx).text().trim().to_lowercase();
        let can_archive = self.state.read(cx).archivable_selected_chat().is_some();
        let has_draft = self
            .conversation_composer(cx)
            .read(cx)
            .linkable_draft(cx)
            .is_some();
        let workspaces = self.palette_workspaces(cx);
        let commands = |section| {
            PaletteSection::new(
                section,
                commands_for(
                    &query,
                    Theme::of(cx).appearance.is_dark(),
                    zuse_viewport::privacy::is_hidden(cx),
                    can_archive,
                    has_draft,
                    workspaces.clone(),
                    Self::wrapped_edition(),
                )
                .into_iter()
                .map(RowKind::Command),
            )
        };
        let threads = |limit| {
            PaletteSection::new(
                Section::Threads,
                self.global_thread_matches(&query, limit, cx)
                    .map(|rows| {
                        rows.into_iter()
                            .map(RowKind::ComputerChat)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_else(|| {
                        self.thread_matches(&query, limit, cx)
                            .into_iter()
                            .map(RowKind::Chat)
                            .collect()
                    }),
            )
        };
        let recent_threads = |limit| {
            PaletteSection::new(
                Section::RecentThreads,
                self.global_thread_matches("", limit, cx)
                    .map(|rows| {
                        rows.into_iter()
                            .map(RowKind::ComputerChat)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_else(|| {
                        self.recent_threads(limit, cx)
                            .into_iter()
                            .map(RowKind::Chat)
                            .collect()
                    }),
            )
        };
        // Files opened here first, then the workspace's recently changed
        // files (the host's empty-query list), each path once.
        let recent_files = |limit| {
            let mut seen = std::collections::HashSet::new();
            let opened = self
                .recent_files(&self.chat(cx).active_chat, cx)
                .into_iter()
                .map(|path| (path, false));
            let changed = palette
                .files
                .results
                .iter()
                .filter(|found| found.kind != WorkspaceEntryKind::Directory)
                .map(|found| (found.path.clone(), false));
            PaletteSection::new(
                Section::RecentFiles,
                opened
                    .chain(changed)
                    .filter(|(path, _)| seen.insert(path.clone()))
                    .take(limit)
                    .map(|(path, is_dir)| RowKind::File { path, is_dir }),
            )
            .with_status(palette.files.progress())
        };
        let files = |limit| {
            PaletteSection::new(
                Section::Files,
                palette
                    .files
                    .results
                    .iter()
                    .take(limit)
                    .map(|found| RowKind::File {
                        path: found.path.clone(),
                        is_dir: found.kind == WorkspaceEntryKind::Directory,
                    }),
            )
            .with_status(palette.files.status())
        };
        let in_files = |limit| {
            PaletteSection::new(
                Section::InFiles,
                palette
                    .content
                    .results
                    .iter()
                    .take(limit)
                    .cloned()
                    .map(RowKind::Content),
            )
            .with_status(palette.content.status())
        };
        let messages = |limit| {
            PaletteSection::new(
                Section::Messages,
                palette
                    .messages
                    .results
                    .iter()
                    .filter(|found| self.found_chat(found, cx).is_some())
                    .take(limit)
                    .cloned()
                    .map(RowKind::Message),
            )
            .with_status(palette.messages.lasting_status())
        };
        // Names are there at once. What was said and what files contain
        // arrive after typing pauses, so they go below: nothing moves under
        // the highlight.
        let sections = match (palette.tab, query.is_empty()) {
            (Tab::All, true) => vec![
                recent_files(ALL_TAB_LIMIT),
                commands(Section::QuickActions),
                recent_threads(ALL_TAB_LIMIT),
            ],
            (Tab::All, false) => {
                let mut all = vec![
                    threads(ALL_TAB_LIMIT),
                    commands(Section::Commands),
                    files(ALL_TAB_LIMIT).with_status(palette.files.lasting_status()),
                    messages(ALL_TAB_LIMIT),
                ];
                if palette.messages.loading {
                    all.extend(palette.below_messages.clone());
                } else {
                    all.push(in_files(ALL_TAB_LIMIT));
                }
                all
            }
            (Tab::Threads, true) => vec![recent_threads(THREADS_TAB_LIMIT)],
            (Tab::Threads, false) => {
                vec![threads(THREADS_TAB_LIMIT), messages(MESSAGES_TAB_LIMIT)]
            }
            (Tab::Commands, true) => vec![commands(Section::QuickActions)],
            (Tab::Commands, false) => vec![commands(Section::Commands)],
            (Tab::Files, true) => vec![recent_files(FILES_TAB_LIMIT)],
            (Tab::Files, false) => vec![files(FILES_TAB_LIMIT), in_files(CONTENT_TAB_LIMIT)],
        };
        sections
            .into_iter()
            .filter(|section| !section.is_empty())
            .collect()
    }
}

impl ChatSurface {
    /// Unarchived top-level chats by latest activity, the focused one aside.
    fn recent_threads(&self, limit: usize, cx: &App) -> Vec<String> {
        let state = self.source().read(cx);
        let interns = self.local_state.read(cx).interns_enabled(cx);
        let now = Utc::now();
        // Snoozed and settled threads stay out of the unprompted list; typing
        // (or `is:quiet`) finds them.
        let mut chats: Vec<_> = state
            .chats
            .iter()
            .filter(|chat| {
                chat.is_top_level() && !chat.archived && chat.id != self.chat.active_chat
            })
            .filter(|chat| interns || !state.is_intern_row(chat))
            .filter(|chat| !state.hides_lead_chat(&chat.id, cx))
            .filter(|chat| {
                state
                    .conversation_gone(crate::state::Conversation::Chat(&chat.id))
                    .is_none()
            })
            .filter(|chat| !state.attention_quiet(&chat.id, now))
            .collect();
        chats
            .sort_by_key(|chat| std::cmp::Reverse(chat.last_message_at.unwrap_or(chat.created_at)));
        chats
            .into_iter()
            .take(limit)
            .map(|chat| chat.id.clone())
            .collect()
    }

    /// Top-level chats matching every word of `query`, best match first
    /// (see `thread_search`).
    fn thread_matches(&self, query: &str, limit: usize, cx: &App) -> Vec<String> {
        let state = self.source().read(cx);
        let interns = self.local_state.read(cx).interns_enabled(cx);
        let mut terms = thread_search::search_terms(query);
        let filter = thread_search::take_attention_filter(&mut terms);
        let now = Utc::now();
        let attention = state.attention_view();
        // Global history deliberately ignores the sidebar's project filter and
        // collapsed groups. Archived conversations remain searchable too.
        // Like the sidebar, only list top-level sessions, not side chats or MCP workers.
        let scored = state
            .chats
            .iter()
            .filter(|chat| chat.is_top_level())
            .filter(|chat| interns || !state.is_intern_row(chat))
            .filter(|chat| !state.hides_lead_chat(&chat.id, cx))
            .filter(|chat| {
                state
                    .conversation_gone(crate::state::Conversation::Chat(&chat.id))
                    .is_none()
            })
            .filter(|chat| {
                filter.is_none_or(|filter| {
                    let state = attention
                        .quiet_source(&chat.id, now)
                        .and_then(|source| {
                            zuse_protocol::attention::policy_for(attention.entries, &source)
                        })
                        .map_or(zuse_protocol::AttentionState::Active, |p| p.state(now));
                    filter.matches(state)
                })
            })
            .filter_map(|chat| {
                let pull_request = state
                    .change_request_for_chat(chat)
                    .map(|pr| {
                        format!(
                            "#{} {} {} {}",
                            pr.number, pr.title, pr.head_ref, pr.base_ref
                        )
                    })
                    .unwrap_or_default();
                let fields = thread_search::ThreadFields {
                    title: chat.title.as_deref().unwrap_or("New session"),
                    project: state
                        .space_for_chat(chat)
                        .map(|s| s.display_name())
                        .unwrap_or(""),
                    branch: crate::change_requests::conversation_branch(chat, &state.spaces)
                        .unwrap_or(""),
                    device: state.device_name(&chat.device_id).unwrap_or(""),
                    pull_request: &pull_request,
                    archived: chat.archived,
                };
                // A filter on its own lists every thread it matches.
                let score = if terms.is_empty() && filter.is_some() {
                    1
                } else {
                    thread_search::score_thread(&fields, &terms)?
                };
                let active = chat.last_message_at.unwrap_or(chat.created_at);
                Some((chat.id.clone(), score, active.timestamp_millis()))
            })
            .collect();
        thread_search::rank(scored, limit)
    }
}

impl Shell {
    /// Pointer motion moves the highlight, so hover and keyboard never light
    /// two rows. Motion only: rows scrolling under a resting pointer must not
    /// steal the keyboard's place.
    fn hover_command(&mut self, key: RowKey, ix: usize, cx: &mut Context<Self>) {
        if let Some(palette) = self.command_palette.as_mut()
            && palette.active.as_ref() != Some(&key)
        {
            // The top row is highlighted before any is chosen. Moving over it
            // chooses no other, so a waiting Enter still opens the top one.
            if palette.enter_waits && palette.active.is_none() && ix == palette.active_index {
                return;
            }
            palette.active = Some(key);
            palette.active_index = ix;
            palette.enter_waits = false;
            cx.notify();
        }
    }

    fn move_palette_selection(&mut self, down: bool, cx: &mut Context<Self>) {
        let sections = self.palette_sections(cx);
        let rows = flat_rows(&sections);
        let count = rows.len();
        let Some(palette) = self.command_palette.as_mut() else {
            return;
        };
        if count == 0 {
            return;
        }
        let current = palette.active_position(&rows);
        let next = if down {
            (current + 1) % count
        } else {
            (current + count - 1) % count
        };
        palette.set_active(&rows, next);
        palette.enter_waits = false;
        // A section's first row brings its header along, and the very first
        // row returns to the top, so a header never hides above the edge.
        if next == 0 {
            palette.scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        } else {
            palette
                .scroll
                .scroll_to_item(scroll_child_index(&sections, next));
        }
        cx.notify();
    }

    fn activate_palette_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sections = self.palette_sections(cx);
        let rows = flat_rows(&sections);
        let Some(palette) = self.command_palette.as_mut() else {
            return;
        };
        let row = rows.get(palette.active_position(&rows)).copied();
        palette.enter_waits = palette.outdated(row);
        if let Some(row) = row.filter(|_| !palette.enter_waits) {
            self.activate_palette_row(row.clone(), window, cx);
        }
    }

    /// Open what an early Enter was meant for, once it is listed.
    fn answer_palette_enter(
        &mut self,
        sections: &[PaletteSection],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(palette) = self.command_palette.as_mut().filter(|p| p.enter_waits) else {
            return;
        };
        let rows = flat_rows(sections);
        let row = rows.get(palette.active_position(&rows)).copied();
        if palette.outdated(row) {
            return;
        }
        palette.enter_waits = false;
        // A row chosen by hand may be gone: then none is.
        let chosen = palette.active.as_ref();
        let Some(row) = row.filter(|row| chosen.is_none_or(|key| *key == row.key())) else {
            return;
        };
        let row = row.clone();
        let shell = cx.weak_entity();
        window.defer(cx, move |window, cx| {
            shell
                .update(cx, |shell, cx| shell.activate_palette_row(row, window, cx))
                .ok();
        });
    }

    fn activate_palette_row(
        &mut self,
        row: PaletteRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use zuse_analytics::desktop::{Event, PaletteAction};
        let action = match &row.kind {
            RowKind::Command(Command::NewChat) => Some(PaletteAction::NewChat),
            RowKind::Command(Command::NewProject) => Some(PaletteAction::NewProject),
            RowKind::Command(Command::Settings) => Some(PaletteAction::Settings),
            RowKind::Command(Command::Theme(_)) => Some(PaletteAction::Theme),
            RowKind::Command(Command::ArchiveThread) => Some(PaletteAction::ArchiveThread),
            RowKind::Command(Command::Tour) => Some(PaletteAction::Tour),
            // Not in the analytics vocabulary.
            RowKind::Command(
                Command::Workspace { .. }
                | Command::NextWorkspace
                | Command::PrevWorkspace
                | Command::HideSensitiveText(_)
                | Command::Wrapped(_)
                | Command::CopyPromptLink { .. },
            ) => None,
            RowKind::Chat(_) | RowKind::ComputerChat(_) | RowKind::Message(_) => {
                Some(PaletteAction::Chat)
            }
            RowKind::File { is_dir: true, .. } => Some(PaletteAction::Folder),
            RowKind::File { .. } => Some(PaletteAction::File),
            RowKind::Content(_) => Some(PaletteAction::Content),
        };
        if let Some(action) = action {
            self.desktop_event(Event::PaletteActionInvoked { action }, cx);
        }
        if let RowKind::Command(Command::Theme(mode)) = row.kind {
            // Keep the palette open so this ordinary action updates to its next state.
            crate::appearance::set_mode(mode, cx);
            cx.notify();
            return;
        }
        self.close_command_palette(window, cx);
        match row.kind {
            RowKind::Command(Command::NewChat) => self.open_new_session(None, cx),
            RowKind::Command(Command::NewProject) => self.open_add_space(cx),
            RowKind::Command(Command::Settings) => self.open_last_settings(cx),
            RowKind::Command(Command::Theme(_)) => unreachable!(),
            RowKind::Command(Command::HideSensitiveText(hidden)) => {
                crate::sensitive_text::set_hidden(hidden, cx)
            }
            RowKind::Command(Command::ArchiveThread) => self.archive_selected_chat(cx),
            RowKind::Command(Command::Workspace { id, .. }) => {
                if let Some(card) = &self.workspace_card {
                    card.update(cx, |card, cx| card.select_workspace(id, cx));
                }
            }
            RowKind::Command(command @ (Command::NextWorkspace | Command::PrevWorkspace)) => {
                if let Some(card) = &self.workspace_card {
                    card.update(cx, |card, cx| {
                        card.step_workspace(command == Command::NextWorkspace, cx)
                    });
                }
            }
            RowKind::Command(Command::CopyPromptLink { run }) => self.copy_draft_link(run, cx),
            RowKind::Command(Command::Tour) => self.start_tour(false, cx),
            RowKind::Command(Command::Wrapped(_)) => self.open_wrapped(window, cx),
            RowKind::Chat(id) => self.open_chat(id, cx),
            RowKind::ComputerChat(target) => self.open_computer_chat(target, cx),
            RowKind::File { path, is_dir } => {
                self.open_palette_path(path, is_dir, None, window, cx)
            }
            RowKind::Content(found) => {
                let line = u32::try_from(found.line).unwrap_or(u32::MAX);
                let column = Some(FileColumn::Byte(found.column));
                self.open_palette_path(found.path, false, Some((line, column)), window, cx)
            }
            RowKind::Message(FoundMessage { computer, hit }) => {
                let target = super::sidebar_model::ComputerRow {
                    computer,
                    row: super::sidebar_model::RowId::Chat(hit.chat_id.clone()),
                };
                self.open_computer_chat(target, cx);
                let transcript = self.chat(cx).transcript().clone();
                transcript.update(cx, |transcript, cx| {
                    transcript.open_at_message(
                        MessageTarget {
                            chat_id: hit.chat_id,
                            message_id: hit.message_id,
                            part_id: hit.part_id,
                            find: hit.find,
                        },
                        window,
                        cx,
                    )
                });
                // Opening a chat gives its composer the focus. Here Enter goes on to the
                // next match, and Escape closes the bar and returns to the composer.
                let composer = self.chat(cx).composer().clone();
                window.defer(cx, move |window, cx| {
                    composer.update(cx, |composer, _| composer.focus_pending = false);
                    transcript.update(cx, |transcript, cx| transcript.focus_find(window, cx));
                });
            }
        }
    }
}

impl ChatSurface {
    /// Open a workspace path of the focused chat: a file in an editor tab
    /// (at `location`, when given), a folder revealed in the files tree.
    fn open_palette_path(
        &mut self,
        path: String,
        is_dir: bool,
        location: Option<(u32, Option<FileColumn>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.chat.active_chat.is_empty() {
            return;
        }
        if is_dir {
            self.add_files_surface(window, cx);
            if let Some(files) = self.chat.files.get(&self.panel_key(cx)).cloned() {
                files.update(cx, |files, cx| files.reveal_file_explicit(path, cx));
            }
            return;
        }
        let key = self.panel_key(cx);
        let was_open = self.chat.panels.get(&key).changes_open;
        let from = self.right_target(cx);
        self.chat
            .panels
            .update(&key, |panel| panel.changes_open = true);
        if !was_open {
            self.chat.right_tween = Some(WidthTween::new(from, self.right_target(cx)));
        }
        let owner = (self.chat.active_chat.clone(), self.source().client(cx));
        self.add_file_surface_at(owner, path, location, window, cx);
    }
}

impl Shell {
    fn command_shortcut(&self, command: &Command) -> Option<String> {
        let id = match command {
            Command::NewChat => ShortcutId::NewSession,
            Command::NewProject => ShortcutId::NewProject,
            Command::Settings => return Some(crate::settings::badge_combo("mod-,")),
            Command::ArchiveThread => ShortcutId::ArchiveSession,
            Command::Workspace { slot, .. } => {
                ShortcutId::Desktop(*settings::keybindings::Command::WORKSPACES.get(*slot)?)
            }
            Command::NextWorkspace => {
                ShortcutId::Desktop(settings::keybindings::Command::NextWorkspace)
            }
            Command::PrevWorkspace => {
                ShortcutId::Desktop(settings::keybindings::Command::PrevWorkspace)
            }
            Command::HideSensitiveText(_) => {
                ShortcutId::Desktop(settings::keybindings::Command::ToggleSensitiveText)
            }
            Command::Theme(_)
            | Command::Tour
            | Command::Wrapped(_)
            | Command::CopyPromptLink { .. } => return None,
        };
        let combo = self.settings.keymap.get(id);
        let valid = Keystroke::parse(&platform_combo(combo)).is_ok();
        Some(crate::settings::badge_combo(if valid {
            combo
        } else {
            id.default_combo()
        }))
    }

    fn render_palette_row(
        &mut self,
        row: &PaletteRow,
        ix: usize,
        active: bool,
        query: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        Some(match &row.kind {
            RowKind::Command(command) => {
                let label = command.label();
                let shortcut = self.command_shortcut(command);
                let target = row.clone();
                popover::menu_row(theme, active, format!("command-action-{ix}"))
                    .id(("command-action", ix))
                    .rounded(px(popover::PALETTE_ITEM_RADIUS))
                    .role(gpui::Role::Button)
                    .aria_label(label.clone())
                    .min_h(px(30.0))
                    .py(px(4.0))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.activate_palette_row(target.clone(), window, cx)
                    }))
                    .child(
                        icon(command.icon())
                            .size(px(16.0))
                            .flex_none()
                            .text_color(theme.text_muted),
                    )
                    .child(div().flex_1().min_w_0().child(popover::search_highlight(
                        label,
                        Some(query),
                        theme,
                    )))
                    .when_some(shortcut, |row, shortcut| {
                        row.child(popover::kbd_hint(theme, &shortcut))
                    })
                    .into_any_element()
            }
            RowKind::File { path, is_dir } => {
                let (name, parent) = split_path(path);
                let identity = if *is_dir {
                    crate::file_icons::FileIconIdentity::directory(path, false)
                } else {
                    crate::file_icons::FileIconIdentity::file(path)
                };
                let target = row.clone();
                popover::menu_row(theme, active, format!("command-file-{ix}"))
                    .id(("command-file", ix))
                    .rounded(px(popover::PALETTE_ITEM_RADIUS))
                    .role(gpui::Role::Button)
                    .aria_label(SharedString::from(path.clone()))
                    .min_h(px(30.0))
                    .py(px(4.0))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.activate_palette_row(target.clone(), window, cx)
                    }))
                    .child(crate::file_icons::icon(identity, theme.appearance).size(px(16.0)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .overflow_hidden()
                            .child(div().flex_none().child(popover::search_highlight(
                                SharedString::from(name.to_owned()),
                                Some(query),
                                theme,
                            )))
                            .when(!parent.is_empty(), |row| {
                                row.child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(theme.text_muted)
                                        .child(SensitiveText::new(parent.to_owned())),
                                )
                            }),
                    )
                    .into_any_element()
            }
            RowKind::Content(found) => {
                let target = row.clone();
                let ranges = found
                    .ranges
                    .iter()
                    .map(|(start, end)| *start as usize..*end as usize)
                    .collect();
                popover::menu_row(theme, active, format!("command-content-{ix}"))
                    .id(("command-content", ix))
                    .rounded(px(popover::PALETTE_ITEM_RADIUS))
                    .role(gpui::Role::Button)
                    .aria_label(SharedString::from(format!(
                        "{}:{} {}",
                        found.path, found.line, found.preview
                    )))
                    .min_h(px(30.0))
                    .py(px(4.0))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.activate_palette_row(target.clone(), window, cx)
                    }))
                    .child(
                        crate::file_icons::icon(
                            crate::file_icons::FileIconIdentity::file(&found.path),
                            theme.appearance,
                        )
                        .size(px(16.0)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(200.0))
                            .truncate()
                            .text_color(theme.text_muted)
                            .child(SensitiveText::new(format!("{}:{}", found.path, found.line))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .font_family(theme.font_mono.clone())
                            .child(popover::search_highlight_ranges(
                                SharedString::from(found.preview.clone()),
                                ranges,
                                theme,
                            )),
                    )
                    .into_any_element()
            }
            // A thread row whose second line is what was said there.
            RowKind::Message(found) => {
                let chat = self.found_chat(found, cx)?;
                let title: SharedString =
                    transcript::single_line(chat.title.as_deref().unwrap_or("New session")).into();
                // Rows of several computers' threads name no agent.
                let agent = (self.settings.sidebar_show_harness
                    && self.computer_sources(cx).len() == 1)
                    .then(|| chat.config.as_ref())
                    .flatten()
                    .map(|config| {
                        crate::pickers::agent_brand_icon(
                            crate::pickers::chat_provider(config),
                            config.model.as_deref(),
                        )
                    });
                let hit = &found.hit;
                let ranges = hit
                    .ranges
                    .iter()
                    .map(|(start, end)| *start as usize..*end as usize)
                    .collect();
                let target = row.clone();
                popover::menu_row(theme, active, format!("command-message-{ix}"))
                    .id(("command-message", ix))
                    .rounded(px(popover::PALETTE_ITEM_RADIUS))
                    .role(gpui::Role::Button)
                    .aria_label(SharedString::from(format!("{title}: {}", hit.snippet)))
                    .flex_col()
                    .items_stretch()
                    .gap(px(2.0))
                    .text_color(if active {
                        theme.text_strong
                    } else {
                        theme.text_muted
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.activate_palette_row(target.clone(), window, cx)
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SIDEBAR_ACTIVE_HARNESS_TITLE_GAP))
                            .children(agent.map(|(path, tint)| {
                                icons::brand_icon(
                                    path,
                                    SIDEBAR_ACTIVE_HARNESS_ICON_SIZE,
                                    tint.unwrap_or(theme.text_muted).opacity(0.8),
                                )
                            }))
                            .child(sidebar_faded_label(
                                format!("command-message-title-{ix}").into(),
                                true,
                                div().line_height(px(17.0)).child(SensitiveText::new(title)),
                            ))
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(crate::typography::text_xs())
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme.text_muted)
                                    .child(format_time_ago(hit.at, Utc::now())),
                            ),
                    )
                    .child(sidebar_faded_label(
                        format!("command-message-text-{ix}").into(),
                        false,
                        div()
                            .text_size(crate::typography::text_xs())
                            .line_height(px(14.0))
                            .text_color(theme.text_muted)
                            .child(popover::search_highlight_ranges(
                                hit.snippet.clone().into(),
                                ranges,
                                theme,
                            )),
                    ))
                    .into_any_element()
            }
            RowKind::ComputerChat(target) => {
                let source = self
                    .computer_sources(cx)
                    .into_iter()
                    .find(|source| source.key == target.computer)?;
                let state = source.data.read(cx);
                let chat = state
                    .chats
                    .iter()
                    .find(|chat| Some(chat.id.as_str()) == target.row.chat())?;
                let title = chat.title.as_deref().unwrap_or("New session").to_owned();
                let mut detail = format!(
                    "{} · {}",
                    source.label,
                    state
                        .space_for_chat(chat)
                        .map(|space| space.display_name())
                        .unwrap_or("No project")
                );
                // Quiet threads say so, from the owning computer's state.
                let attention_label = state.attention_label(&chat.id, Utc::now());
                if let Some(label) = &attention_label {
                    detail = format!("{detail} · {label}");
                }
                let row = row.clone();
                popover::menu_row(theme, active, format!("computer-palette-chat-{ix}"))
                    .id(("computer-palette-chat", ix))
                    .role(gpui::Role::Button)
                    .aria_label(title.clone())
                    .when_some(attention_label, |row, label| row.aria_description(label))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.activate_palette_row(row.clone(), window, cx)
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(popover::search_highlight(title.into(), Some(query), theme))
                            .child(
                                div()
                                    .text_size(crate::typography::text_xs())
                                    .text_color(theme.text_muted)
                                    .child(SensitiveText::new(detail)),
                            ),
                    )
                    .into_any_element()
            }
            RowKind::Chat(id) => {
                let state = self.state.read(cx);
                let chat = state.chats.iter().find(|chat| &chat.id == id)?;
                // Project-less sessions name only their device.
                let project = match (state.space_for_chat(chat), chat.space_id.as_deref()) {
                    (Some(space), _) => Some(space.display_name()),
                    (None, None) => None,
                    _ => Some("?"),
                };
                let mut folder = match (project, state.device_name(&chat.device_id)) {
                    (Some(project), Some(device)) => format!("{project} @ {device}"),
                    (Some(project), None) => project.to_string(),
                    (None, device) => device.unwrap_or_default().to_string(),
                };
                // Quiet threads say so; opening one never reopens it.
                if let Some(label) = state.attention_label(&chat.id, Utc::now()) {
                    folder = if folder.is_empty() {
                        label
                    } else {
                        format!("{folder} · {label}")
                    };
                }
                let branch = self
                    .settings
                    .sidebar_show_branch
                    .then(|| crate::change_requests::conversation_branch(chat, &state.spaces))
                    .flatten()
                    .map(str::trim)
                    .filter(|branch| !branch.is_empty())
                    .map(SharedString::from);
                let pr = self
                    .settings
                    .sidebar_show_pull_request
                    .then(|| state.change_request_for_chat(chat).cloned())
                    .flatten();
                let harness = self
                    .settings
                    .sidebar_show_harness
                    .then(|| chat.config.as_ref().map(crate::pickers::chat_provider))
                    .flatten();
                self.render_chat_row(
                    &self.own_rows(),
                    id.clone(),
                    transcript::single_line(chat.title.as_deref().unwrap_or("New session")).into(),
                    format_time_ago(chat.last_message_at.unwrap_or(chat.created_at), Utc::now())
                        .into(),
                    folder.into(),
                    branch,
                    pr,
                    harness,
                    state.display_status_for(chat, Utc::now()),
                    state.background_work_for(&chat.id, Utc::now()),
                    active,
                    chat.archived,
                    false,
                    None,
                    None,
                    false,
                    false,
                    Some(query),
                    None,
                    None,
                    theme,
                    cx,
                )
            }
        })
    }

    pub(super) fn render_command_palette(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let sections = self.palette_sections(cx);
        self.answer_palette_enter(&sections, window, cx);
        let palette = self.command_palette.as_mut()?;
        if std::mem::take(&mut palette.focus_pending) {
            window.focus(&palette.search.focus_handle(cx), cx);
        }
        let row_count = sections
            .iter()
            .map(|section| section.rows.len())
            .sum::<usize>();
        let active = palette.active_position(&flat_rows(&sections));
        let search = palette.search.clone();
        let query = search.read(cx).text().to_string();
        let focus = palette.focus.clone();
        let scroll = palette.scroll.clone();
        let current_tab = palette.tab;
        if current_tab == Tab::All && !palette.messages.loading {
            palette.below_messages = sections
                .iter()
                .find(|section| section.section == Section::InFiles)
                .cloned()
                .map(|section| section.with_status(None));
        }
        let unknown = matches!(current_tab, Tab::All | Tab::Threads)
            && (palette.messages.loading
                || palette.typing.is_some()
                || (current_tab == Tab::All && palette.files.loading))
            && !(palette.nothing_for.as_ref())
                .is_some_and(|nothing| query.trim_start().starts_with(nothing));
        let theme = Theme::of(cx).for_popup();
        let mut children = Vec::new();
        let mut ix = 0;
        for (section_ix, section) in sections.iter().enumerate() {
            // End spacing belongs to the content, so it scrolls out of the
            // fade instead of leaving a permanent gutter beside the chrome.
            let mut header = div()
                .flex_none()
                .when(section_ix == 0, |header| header.pt(px(8.0)))
                // A last section still without rows ends like one with them.
                .when(
                    section_ix + 1 == sections.len() && section.rows.is_empty(),
                    |header| header.pb(px(8.0)),
                );
            if section_ix > 0 {
                header = header.child(spaces::sidebar_separator(&theme).w_full().my(px(8.0)));
            }
            children.push(
                header
                    .child(palette_section_header(
                        &theme,
                        section.section.title(),
                        section.status.clone(),
                    ))
                    .into_any_element(),
            );
            for row in &section.rows {
                let key = row.key();
                let content = self.render_palette_row(row, ix, ix == active, &query, &theme, cx);
                let Some(content) = content else {
                    ix += 1;
                    continue;
                };
                children.push(
                    div()
                        .id(("command-result", ix))
                        .flex_none()
                        .on_mouse_move(cx.listener(move |this, _: &gpui::MouseMoveEvent, _, cx| {
                            this.hover_command(key.clone(), ix, cx)
                        }))
                        .when(ix + 1 == row_count, |row| row.pb(px(8.0)))
                        .child(div().px(px(8.0)).child(content))
                        .into_any_element(),
                );
                ix += 1;
            }
        }
        let body = div()
            .id("command-results")
            .min_h_0()
            .max_h(px(palette_results_height(viewport)))
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .flex()
            .flex_col()
            .gap(px(SIDEBAR_LIST_GAP))
            .children(children)
            .when(sections.is_empty(), |el| {
                el.child(
                    palette_empty(
                        &theme,
                        "No results",
                        "Try a command, chat title, message, project, or device.",
                    )
                    // Its place is kept, but it says so only once it is known.
                    .when(unknown, |empty| empty.invisible()),
                )
            });
        let body = palette_results_fade(body, &scroll);
        let tabs = div()
            .flex_none()
            .px(px(12.0))
            .py(px(6.0))
            .flex()
            .items_center()
            .gap(px(4.0))
            .border_b_1()
            .border_color(crate::theme::hairline(0.06))
            .children(Tab::ALL.into_iter().map(|tab| {
                let combo = crate::settings::badge_combo(&format!("mod-{}", tab.index() + 1));
                // The app's tab chip (right-pane surfaces, PR board), not a
                // menu row: its height, type and washes.
                crate::surface_chrome::tab(("command-tab", tab.index()), tab == current_tab, &theme)
                    .px(px(8.0))
                    .role(gpui::Role::Tab)
                    .aria_label(tab.label())
                    .gap(px(6.0))
                    .on_click(cx.listener(move |this, _, _, cx| this.select_palette_tab(tab, cx)))
                    .child(tab.label())
                    .child(popover::kbd_hint(&theme, &combo))
            }));
        let card = palette_card("command-palette", &focus, viewport, &theme)
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(|this, action: &SelectPaletteTab, _, cx| {
                if let Some(tab) = Tab::ALL.get(action.0) {
                    this.select_palette_tab(*tab, cx);
                }
            }))
            .capture_key_down(
                cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                    match event.keystroke.key.as_str() {
                        "up" | "down" => {
                            this.move_palette_selection(event.keystroke.key == "down", cx)
                        }
                        "enter" => {
                            let activate = this
                                .command_palette
                                .as_mut()
                                .is_some_and(|palette| palette.enter_press.press(event.is_held));
                            if !activate {
                                cx.stop_propagation();
                                return;
                            }
                            this.activate_palette_selection(window, cx);
                        }
                        "tab" => {
                            let forward = !event.keystroke.modifiers.shift;
                            if let Some(tab) = this
                                .command_palette
                                .as_ref()
                                .map(|palette| palette.tab.step(forward))
                            {
                                this.select_palette_tab(tab, cx);
                            }
                        }
                        "escape" => this.close_command_palette(window, cx),
                        _ => return,
                    }
                    cx.stop_propagation();
                }),
            )
            .on_key_up(cx.listener(|this, event: &gpui::KeyUpEvent, _, cx| {
                if event.keystroke.key == "enter" {
                    if let Some(palette) = this.command_palette.as_mut() {
                        palette.enter_press.release();
                    }
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down_out(
                cx.listener(|this, _, window, cx| this.close_command_palette(window, cx)),
            )
            .child(palette_header(
                &theme,
                search.into_any_element(),
                popover::kbd_hint(&theme, &crate::settings::badge_combo("mod-k")),
            ))
            .child(palette_panel(&theme).child(tabs).child(body))
            .child(
                palette_footer()
                    .child(command_key_hint(&theme, "↑ ↓", "Navigate"))
                    .child(command_key_hint(&theme, "↵", "Open"))
                    .child(command_key_hint(&theme, "Esc", "Close")),
            );
        Some(palette_overlay(viewport, card))
    }
}

/// A section's title, in the sidebar's secondary text style, with its
/// search status trailing.
fn palette_section_header(
    theme: &Theme,
    title: &'static str,
    status: Option<SharedString>,
) -> gpui::Div {
    div()
        .px(px(16.0))
        .pt(px(2.0))
        .pb(px(4.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .text_size(crate::typography::text_xs())
        .text_color(theme.text_muted)
        .child(title)
        .when_some(status, |header, status| {
            header.child(div().min_w_0().truncate().opacity(0.7).child(status))
        })
}

/// The results list's max height; shared so every palette sits at one size.
pub(super) fn palette_results_height(viewport: gpui::Size<Pixels>) -> f32 {
    (f32::from(viewport.height) - 180.0).clamp(100.0, 360.0)
}

/// Scroll fades at whichever list edge hides rows.
pub(super) fn palette_results_fade(
    body: impl IntoElement,
    scroll: &gpui::ScrollHandle,
) -> crate::edge_fade::EdgeFaded {
    crate::edge_fade::edge_faded(RESULTS_FADE_BAND, true, true, body).fade_overflow_y(scroll)
}

pub(super) fn palette_empty(
    theme: &Theme,
    title: impl Into<SharedString>,
    hint: impl Into<SharedString>,
) -> gpui::Div {
    div()
        .w_full()
        .py(px(24.0))
        .px(px(16.0))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(6.0))
        .text_size(crate::typography::text_sm())
        .child(title.into())
        .child(div().text_color(theme.text_muted).child(hint.into()))
}

/// The palette's glass card; callers add key handling and sections.
pub(super) fn palette_card(
    id: &'static str,
    focus: &FocusHandle,
    viewport: gpui::Size<Pixels>,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    cmd::card(id, focus, viewport, theme)
}

pub(super) fn palette_header(theme: &Theme, search: AnyElement, hint: gpui::Div) -> gpui::Div {
    div()
        .min_h(px(50.0))
        .flex_none()
        .px(px(16.0))
        .py(px(8.0))
        .flex()
        .items_center()
        .gap(px(10.0))
        .child(popover::palette_search_icon(theme))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(crate::typography::text_md())
                .child(search),
        )
        .child(hint)
}

pub(super) fn palette_footer() -> gpui::Div {
    div()
        .flex_none()
        .min_h(px(46.0))
        .px(px(16.0))
        .py(px(8.0))
        .border_t_1()
        .border_color(crate::theme::hairline(0.07))
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(14.0))
}

/// The inset results panel every palette lists into.
pub(super) fn palette_panel(theme: &Theme) -> gpui::Div {
    cmd::panel(theme)
}

/// Mount a palette card over the scrimmed window, frosted like the composer.
pub(super) fn palette_overlay(
    viewport: gpui::Size<Pixels>,
    card: gpui::Stateful<gpui::Div>,
) -> AnyElement {
    // Match the composer's 16px backdrop blur, including its opaque fallback.
    let card = crate::frost::floating_glass(16.0, crate::frost::MENU_BLUR, card);
    // Centered at its full height. A shorter one keeps that top edge, so rows
    // stay put when results arrive below them.
    let full = palette_results_height(viewport) + PALETTE_CHROME_HEIGHT;
    let top = ((f32::from(viewport.height) - full) / 2.0).max(0.0);
    gpui::deferred(
        gpui::anchored()
            .position(gpui::point(px(0.0), px(0.0)))
            .child(
                div()
                    .occlude()
                    .w(viewport.width)
                    .h(viewport.height)
                    // Match glass modals: quiet the background while
                    // preserving its color through the frosted palette.
                    .bg(popover::scrim_alpha(0.35))
                    .pt(px(top))
                    .flex()
                    .items_start()
                    .justify_center()
                    .child(card),
            ),
    )
    .priority(2)
    .into_any_element()
}

/// A footer legend: one cap per key, then the verb. Arrow and return keys
/// are icons, which sit optically centered on the cap where font glyphs
/// don't; other keys ("Esc") are text.
pub(super) fn command_key_hint(theme: &Theme, keys: &str, label: &'static str) -> gpui::Div {
    let caps: Vec<cmd::Key> = match keys {
        "↵" => vec![cmd::Key::Enter],
        "↑ ↓" => vec![cmd::Key::Up, cmd::Key::Down],
        "←" => vec![cmd::Key::Left],
        _ => vec![cmd::Key::Text(SharedString::from(keys.to_string()))],
    };
    cmd::hint(theme, &caps, label)
}

/// The command surface: a neutral card whose input and footer sit on a
/// faintly lifted layer around an inset results panel.
pub(super) mod cmd {
    use super::*;
    use crate::icons::{self, icon};
    use gpui::{Div, Stateful};

    pub(in crate::shell) fn dark(theme: &Theme) -> bool {
        theme.appearance.is_dark()
    }

    /// The card's outer layer, under the input and the footer.
    pub(in crate::shell) fn chrome(theme: &Theme) -> gpui::Hsla {
        if dark(theme) {
            gpui::hsla(0.0, 0.0, 0.122, 1.0)
        } else {
            gpui::hsla(0.0, 0.0, 0.975, 1.0)
        }
    }

    /// The inset results panel.
    pub(in crate::shell) fn surface(theme: &Theme) -> gpui::Hsla {
        if dark(theme) {
            gpui::hsla(0.0, 0.0, 0.098, 1.0)
        } else {
            gpui::white()
        }
    }

    pub(in crate::shell) fn border(theme: &Theme) -> gpui::Hsla {
        if dark(theme) {
            gpui::hsla(0.0, 0.0, 1.0, 0.07)
        } else {
            gpui::hsla(0.0, 0.0, 0.0, 0.08)
        }
    }

    /// The row highlight and key-cap fill.
    pub(in crate::shell) fn wash(theme: &Theme) -> gpui::Hsla {
        if dark(theme) {
            gpui::hsla(0.0, 0.0, 1.0, 0.05)
        } else {
            gpui::hsla(0.0, 0.0, 0.0, 0.045)
        }
    }

    pub(in crate::shell) fn card(
        id: &'static str,
        focus: &gpui::FocusHandle,
        viewport: gpui::Size<Pixels>,
        theme: &Theme,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .track_focus(focus)
            .w(px(576.0_f32.min(f32::from(viewport.width) - 32.0)))
            .flex()
            .flex_col()
            .rounded(px(16.0))
            .border_1()
            .border_color(border(theme))
            .bg(chrome(theme))
            .shadow_lg()
            .overflow_hidden()
            .text_color(theme.text)
    }

    /// The input row: a leading glyph or back button, then the input.
    pub(in crate::shell) fn header(theme: &Theme, leading: AnyElement, input: AnyElement) -> Div {
        div()
            .h(px(50.0))
            .flex_none()
            .px(px(16.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .text_color(theme.text)
            .child(leading)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(crate::typography::text_md())
                    .child(input),
            )
    }

    pub(in crate::shell) fn search_glyph(theme: &Theme) -> AnyElement {
        div()
            .size(px(22.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .child(
                icon(icons::MAGNIFER)
                    .size(px(16.0))
                    .text_color(theme.text_muted),
            )
            .into_any_element()
    }

    /// The results panel, inset into the card with its own top corners.
    pub(in crate::shell) fn panel(theme: &Theme) -> Div {
        div()
            .mx(px(-1.0))
            .min_h_0()
            .flex()
            .flex_col()
            .rounded_t(px(12.0))
            .border_1()
            .border_b_0()
            .border_color(border(theme))
            .bg(surface(theme))
    }

    pub(in crate::shell) fn list(
        id: &'static str,
        scroll: &gpui::ScrollHandle,
        viewport: gpui::Size<Pixels>,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .min_h_0()
            .max_h(px((f32::from(viewport.height) - 220.0).clamp(140.0, 360.0)))
            .overflow_y_scroll()
            .track_scroll(scroll)
            .p(px(8.0))
            .flex()
            .flex_col()
    }

    pub(in crate::shell) fn group_label(theme: &Theme, label: &str) -> Div {
        div()
            .px(px(8.0))
            .pt(px(6.0))
            .pb(px(4.0))
            .text_size(crate::typography::text_xs())
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text_muted)
            .child(SharedString::from(label.to_owned()))
    }

    /// One result: compact, with the highlight as a quiet wash.
    pub(in crate::shell) fn row(
        theme: &Theme,
        highlighted: bool,
        id: impl Into<gpui::ElementId>,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .min_h(px(32.0))
            .px(px(8.0))
            .py(px(4.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .rounded(px(8.0))
            .text_size(crate::typography::text_sm())
            .text_color(theme.text)
            .cursor_pointer()
            .when(highlighted, |el| el.bg(wash(theme)))
    }

    pub(in crate::shell) fn glyph(theme: &Theme, glyph: &'static str) -> gpui::Svg {
        icon(glyph)
            .size(px(16.0))
            .flex_none()
            .text_color(theme.text_muted)
    }

    pub(in crate::shell) fn detail(theme: &Theme, text: impl Into<SharedString>) -> Div {
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_size(crate::typography::text_xs())
            .text_color(theme.text_muted.opacity(0.8))
            .child(SensitiveText::new(text))
    }

    pub(in crate::shell) fn trailing(theme: &Theme, text: &'static str) -> Div {
        div()
            .flex_none()
            .text_size(crate::typography::text_xs())
            .text_color(theme.text_muted.opacity(0.8))
            .child(text)
    }

    pub(in crate::shell) fn empty(theme: &Theme, text: impl Into<SharedString>) -> Div {
        div()
            .py(px(20.0))
            .px(px(16.0))
            .flex()
            .justify_center()
            .text_size(crate::typography::text_sm())
            .text_color(theme.text_muted)
            .child(text.into())
    }

    pub(in crate::shell) fn footer(theme: &Theme) -> Div {
        div()
            .flex_none()
            .h(px(46.0))
            .px(px(16.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .border_t_1()
            .border_color(border(theme))
            .text_size(crate::typography::text_xs())
            .text_color(theme.text_muted)
    }

    pub(in crate::shell) fn hints() -> Div {
        div().flex().items_center().gap(px(14.0))
    }

    #[derive(Clone)]
    pub(in crate::shell) enum Key {
        Up,
        Down,
        Left,
        Enter,
        Mod,
        Text(SharedString),
    }

    fn cap(theme: &Theme, key: Key) -> Div {
        let cap = div()
            .h(px(20.0))
            .min_w(px(20.0))
            .px(px(4.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.0))
            .bg(wash(theme))
            .text_size(crate::typography::text_xs())
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text_muted);
        let glyph = |path: &'static str| icon(path).size(px(12.0)).text_color(theme.text_muted);
        match key {
            Key::Up => cap.child(glyph(icons::ARROW_UP)),
            Key::Down => cap.child(glyph(icons::ARROW_DOWN)),
            Key::Left => cap.child(glyph(icons::ARROW_LEFT)),
            Key::Enter => cap.child(glyph(icons::RETURN)),
            Key::Mod => {
                cap.font_family(popover::KEY_GLYPH_FONT)
                    .child(if cfg!(target_os = "macos") {
                        "⌘"
                    } else {
                        "Ctrl"
                    })
            }
            Key::Text(text) => cap.font_family(popover::KEY_GLYPH_FONT).child(text),
        }
    }

    pub(in crate::shell) fn keys(theme: &Theme, keys: &[Key]) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(3.0))
            .children(keys.iter().map(|key| cap(theme, key.clone())))
    }

    /// Key caps followed by what they do.
    pub(in crate::shell) fn hint(theme: &Theme, keys_: &[Key], label: &'static str) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_size(crate::typography::text_xs())
            .text_color(theme.text_muted)
            .child(keys(theme, keys_))
            .child(label)
    }
}

/// The window's calls into its chat area (see `Shell::with_chat`).
impl Shell {
    pub(super) fn open_palette_path(
        &mut self,
        path: String,
        is_dir: bool,
        location: Option<(u32, Option<FileColumn>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.with_chat(cx, |chat, cx| {
            chat.open_palette_path(path, is_dir, location, window, cx)
        })
    }

    pub(super) fn recent_threads(&self, limit: usize, cx: &App) -> Vec<String> {
        self.chat_surface.read(cx).recent_threads(limit, cx)
    }

    pub(super) fn thread_matches(&self, query: &str, limit: usize, cx: &App) -> Vec<String> {
        self.chat_surface.read(cx).thread_matches(query, limit, cx)
    }
}
