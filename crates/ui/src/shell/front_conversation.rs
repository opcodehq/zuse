//! The conversation in front of the chat area: a chat on this computer, a
//! chat on another computer (a remote conversation, see
//! `remote_conversation`), a cloud conversation, the new-chat canvas, or a
//! new cloud chat still being created. Every navigation goes through
//! [`Shell::show_front`], the one writer of the selection, the cloud view and
//! what the shell listens to on it, the active chat and its panel key, and
//! the history entry. Another computer's conversation is put in front first
//! with [`ChatSurface::show_remote`]; `Chat` and `Canvas` then act on the
//! computer in front, and only that computer streams a chat.
use super::cloud_conversation::{CloudConversation, CloudConversationEvent};
use super::*;
use crate::state::CloudTarget;

/// Where navigation takes the chat area.
pub(super) enum Front {
    /// The new-chat canvas, recorded in history.
    Canvas,
    /// The canvas of a new cloud chat still being created. The caller puts
    /// back its project, device and space.
    Launch,
    /// A chat on the computer in front, recorded in history.
    Chat(String),
    /// A cloud conversation.
    Cloud(Entity<CloudConversation>),
}

/// The conversation hosted elsewhere that is in front: a cloud
/// conversation (with the shell's subscriptions to it) or another
/// computer's remote conversation (by its computer's key). Neither: this
/// computer's own chat or canvas.
#[derive(Default)]
pub(super) struct FrontConversation {
    cloud: Option<Entity<CloudConversation>>,
    events: Option<Subscription>,
    transcript: Option<Subscription>,
    picker: Option<Subscription>,
    remote: Option<String>,
}

impl FrontConversation {
    pub(super) fn remote_conversation(key: String) -> Self {
        Self {
            remote: Some(key),
            ..Self::default()
        }
    }
    pub(super) fn cloud(&self) -> Option<&Entity<CloudConversation>> {
        self.cloud.as_ref()
    }
    /// The key of the computer whose remote conversation is in front.
    pub(super) fn remote(&self) -> Option<&str> {
        self.remote.as_deref()
    }
    pub(super) fn set_remote(&mut self, key: String) {
        self.remote = Some(key);
    }
    /// Whether the shell listens to the cloud view in front.
    #[cfg(test)]
    pub(super) fn listening(&self) -> bool {
        self.events.is_some() && self.transcript.is_some()
    }
}

/// The panel key every conversation on one cloud computer shares.
pub(super) fn cloud_panel_key(target: &CloudTarget) -> String {
    format!(
        "cloud-panel:{}:{}:{}",
        target.subject,
        target.organization.as_deref().unwrap_or_default(),
        target.workspace
    )
}

impl ChatSurface {
    /// Put `front` in front of the chat area.
    ///
    /// | to | cloud view | local selection | active chat | history |
    /// |---|---|---|---|---|
    /// | `Chat(id)` | none | `id` | follows the selection | `id` |
    /// | `Canvas` | none | none | follows the selection | canvas |
    /// | `Launch` | none | none | cleared | unchanged |
    /// | `Cloud(view)` | `view`, listened to | none | its session, panels restored | unchanged |
    ///
    /// A cloud conversation runs through this computer, so it brings this
    /// computer's conversation back in front first. `Chat` and `Canvas` act
    /// on the computer in front: a remote conversation stays in front.
    pub(super) fn show_front(&mut self, front: Front, cx: &mut Context<Self>) {
        if let Front::Chat(id) = &front
            && (self.source().read(cx).hides_lead_chat(id, cx)
                || !self.local_state.read(cx).interns_enabled(cx)
                    && self.source().read(cx).is_intern_chat(id))
        {
            return;
        }
        if matches!(front, Front::Cloud(_) | Front::Launch) {
            self.show_local(cx);
        }
        let remote = self.chat.front.remote.clone();
        let history = match &front {
            Front::Chat(id) => Some(self.nav_entry(id)),
            Front::Canvas => Some(NavEntry::Chat(String::new())),
            Front::Launch | Front::Cloud(_) => None,
        };
        if let Some(entry) = history {
            self.defer_root(cx, move |shell, _| shell.nav.push(entry));
        }
        let selection = match front {
            Front::Chat(id) => {
                self.chat.front = FrontConversation {
                    remote,
                    ..FrontConversation::default()
                };
                Some(id)
            }
            Front::Canvas => {
                self.chat.front = FrontConversation {
                    remote,
                    ..FrontConversation::default()
                };
                None
            }
            Front::Launch => {
                self.chat.front = FrontConversation::default();
                self.chat.active_chat.clear();
                None
            }
            Front::Cloud(view) => {
                let shown = self
                    .chat
                    .front
                    .cloud()
                    .is_some_and(|front| front.entity_id() == view.entity_id());
                if !shown {
                    self.chat.front = FrontConversation::default();
                    self.chat.active_chat = view.read(cx).target.initial_session.clone();
                    self.chat.front.cloud = Some(view.clone());
                    self.restore_thread_panels(cx);
                    self.listen_to_cloud_conversation(&view, cx);
                }
                None
            }
        };
        // Notified even when the selection stays (a cloud conversation
        // leaving for the canvas), so the active chat follows it.
        self.select_front_chat(selection, cx);
    }

    pub(super) fn select_front_chat(&self, selection: Option<String>, cx: &mut Context<Self>) {
        let source = self.source();
        if self.chrome.route == Route::Chat && source.read(cx).selected_chat != selection {
            self.chat
                .composer()
                .update(cx, |composer, cx| composer.leave_website_chat(cx));
        }
        source.select_chat(selection, cx);
    }

    /// The history entry for chat `id` on the computer in front (the canvas
    /// for an empty id).
    pub(super) fn nav_entry(&self, id: &str) -> NavEntry {
        match self.chat.front.remote() {
            Some(computer) if !id.is_empty() => {
                NavEntry::ComputerChat(crate::computers::ChatRef::new(computer, id))
            }
            _ => NavEntry::Chat(id.to_owned()),
        }
    }

    /// The account changed under the cloud conversation in front: it goes
    /// at once, leaving the canvas.
    pub(super) fn drop_cloud_front(&mut self) {
        if self.chat.front.cloud.is_some() {
            self.chat.active_chat.clear();
            self.chat.front = FrontConversation::default();
        }
    }

    /// Whether the new-chat canvas is in front (no chat is).
    pub(super) fn canvas_in_front(&self, cx: &App) -> bool {
        self.chat.front.cloud().is_none() && self.source().read(cx).selected_chat.is_none()
    }

    /// Cloud conversations keep their selected session in task state, not the
    /// navigation controller. Both kinds need the same chat chrome.
    pub(super) fn has_conversation(&self, cx: &App) -> bool {
        self.chat.front.cloud().is_some() || self.source().read(cx).selected_conversation_exists()
    }

    /// Focus and commands follow the displayed conversation: a cloud
    /// conversation's composer, another computer's remote conversation's,
    /// or this computer's.
    pub(super) fn conversation_composer(&self, cx: &App) -> Entity<Composer> {
        self.chat
            .front
            .cloud()
            .map(|view| view.read(cx).composer.clone())
            .unwrap_or_else(|| self.chat.composer().clone())
    }

    /// Task tools never inherit the local controller's execution target: a
    /// cloud conversation's state, another computer's data source, or this
    /// computer's state.
    pub(super) fn conversation_state(&self, cx: &App) -> Entity<AppState> {
        self.chat
            .front
            .cloud()
            .map(|view| view.read(cx).state.clone())
            .unwrap_or_else(|| self.source().client(cx))
    }

    /// Whether the conversation in front is an Intern's coordinator, wherever
    /// the Intern runs: this computer, another, or its cloud computer (read
    /// like another computer, see `Shell::cloud_intern_computer`).
    /// The one test for the Intern surface; never which transport is in front.
    pub(super) fn front_is_intern_coordinator(&self, cx: &App) -> bool {
        self.conversation_state(cx)
            .read(cx)
            .selected_chat_is_intern_coordinator()
    }

    /// Conversation tabs share their thread's panels and surface tabs: a
    /// local thread's by its root, a cloud computer's by its workspace. The
    /// new-chat canvas keeps its own per-space layout.
    pub(super) fn panel_key(&self, cx: &App) -> String {
        let raw = if self.chat.active_chat.is_empty() {
            crate::state::canvas_panel_key(self.source().read(cx).selected_space.as_deref())
        } else if let Some(view) = self.chat.front.cloud() {
            cloud_panel_key(&view.read(cx).target)
        } else {
            self.source()
                .read(cx)
                .chats
                .iter()
                .find(|chat| chat.id == self.chat.active_chat)
                .map(|chat| chat.thread_id().to_owned())
                .unwrap_or_else(|| self.chat.active_chat.clone())
        };
        self.panel_cache_key(&raw, cx)
    }

    /// Bring `active_panel_key` up to date with the conversation in front.
    /// Returns how often it has changed: the same number later means that
    /// conversation never left the front, not only that it is there again.
    pub(super) fn sync_panel_key(&mut self, cx: &App) -> u64 {
        let key = self.panel_key(cx);
        if self.chat.active_panel_key != key {
            self.chat.active_panel_key = key;
            self.chat.panel_key_changes += 1;
        }
        self.chat.panel_key_changes
    }

    pub(super) fn restore_thread_panels(&mut self, cx: &mut Context<Self>) {
        self.sync_panel_key(cx);
        let panels = self.chat.panels.get(&self.chat.active_panel_key);
        self.chat.right_pane_expanded = panels.changes_open && panels.right_expanded;
        self.clear_panel_transitions();
        self.fit_exits = [None; 3];
    }

    /// Boot landing: the most recently active visible chat once the first
    /// chats frame has synced (manual selection wins; no chats → the
    /// new-session canvas shows). It replaces the boot canvas in history.
    pub(super) fn boot_select_chat(&mut self, cx: &mut Context<Self>) {
        // The app landed on a chat hosted elsewhere: this computer's chats get
        // no landing of their own once that one is left.
        if self.chat.front.cloud().is_some() || self.chat.front.remote().is_some() {
            self.local_state
                .update(cx, |state, _| state.auto_selected = true);
        }
        if self.chat.front.cloud().is_some() {
            return;
        }
        let first = {
            let state = self.source().read(cx);
            if !state.chats_synced || state.selected_chat.is_some() || state.auto_selected {
                return;
            }
            let interns = self.local_state.read(cx).interns_enabled(cx);
            state
                .overview_chats(Utc::now())
                .into_iter()
                .find(|(_, chat)| {
                    (interns || !state.is_intern_row(chat)) && !state.hides_lead_chat(&chat.id, cx)
                })
                .map(|(_, c)| c.id.clone())
        };
        if let Some(first) = first {
            self.focus_composer(cx);
            self.source().select_chat(Some(first), cx);
        }
    }

    /// The selection changed: the active chat follows it, with its thread's
    /// panels (snap, no tween; tabs in one thread share them). The new-chat
    /// canvas always lands with the terminal hidden.
    pub(super) fn follow_selection(&mut self, cx: &mut Context<Self>) {
        let selected = self
            .conversation_state(cx)
            .read(cx)
            .selected_chat
            .clone()
            .unwrap_or_default();
        if selected == self.chat.active_chat {
            return;
        }
        if !selected.is_empty() {
            let selected = selected.clone();
            self.defer_root(cx, move |shell, _| shell.last_appshot_chat = Some(selected));
        }
        self.suspend_file_images(cx);
        self.chat.active_chat = selected;
        // Route history: a chat switch is a navigation. The very first
        // selection off the untouched boot canvas REPLACES that entry —
        // zuse's `/` route redirected into the last-used chat, leaving no
        // dead Back target. Walking history lands here too, but the
        // destination already equals `current()`, so the push dedups.
        let entry = self.nav_entry(&self.chat.active_chat);
        self.defer_root(cx, move |shell, _| {
            if matches!(shell.route, Route::Chat) {
                if shell.nav.len() == 1 && *shell.nav.current() == NavEntry::Chat(String::new()) {
                    shell.nav.replace(entry);
                } else {
                    shell.nav.push(entry);
                }
            }
            shell.fit_exits = [None; 3];
        });
        self.clear_panel_transitions();
        self.chat.terminal_tween = None;
        self.fit_exits = [None; 3];
        self.sync_panel_key(cx);
        let key = self.chat.active_panel_key.clone();
        // Entering the new-chat canvas always lands with the terminal
        // hidden (user request) — a previously opened canvas drawer must
        // not pop open on a fresh canvas. The source chat's flag stays in
        // the map, so returning restores it.
        if self.chat.active_chat.is_empty() {
            self.chat.panels.update(&key, |panels| {
                panels.terminal_open = false;
            });
        }
        let panels = self.chat.panels.get(&key);
        self.chat.right_pane_expanded =
            !self.chat.active_chat.is_empty() && panels.changes_open && panels.right_expanded;
        if let Some(panel) = self.chat.terminal().cloned() {
            panel.update(cx, |panel, cx| panel.set_open(panels.terminal_open, cx));
        }
        if panels.changes_open
            && let RightSurface::Diff(id) = self.resolved_right_active(cx)
            && let Some(changes) = self.chat.diffs.get(&id).cloned()
        {
            changes.update(cx, |changes, cx| changes.ensure_content(cx));
        }
    }

    fn listen_to_cloud_conversation(
        &mut self,
        view: &Entity<CloudConversation>,
        cx: &mut Context<Self>,
    ) {
        self.mark_cloud_conversation_seen(view, cx);
        let (session, state, transcript) = {
            let view = view.read(cx);
            (
                view.target.initial_session.clone(),
                view.state.clone(),
                view.transcript.clone(),
            )
        };
        self.rebind_cloud_file_tabs(&session, &state, cx);
        self.rebind_cloud_pr_tabs(&session, &state, cx);
        // Spawn chips and workflow rows open their agents in the right pane,
        // fed by this conversation's state: its engine reaches the computer.
        // Plugin cards' buttons (Connect, Manage…) act on the app's plugins.
        self.chat.front.transcript =
            Some(cx.subscribe(&transcript, |this, transcript, event, cx| {
                match event {
                    TranscriptEvent::OpenSubagent { .. }
                    | TranscriptEvent::OpenChildChat { .. }
                    | TranscriptEvent::OpenInternAutomation { .. }
                    | TranscriptEvent::OpenInternThread { .. }
                    | TranscriptEvent::OpenWorkflowAgent { .. }
                    | TranscriptEvent::UiBlockPlugin(_) => {
                        this.on_transcript_event(transcript, event, cx)
                    }
                    // Not built: a cloud chat's Fork menu does nothing.
                    TranscriptEvent::ForkChat { .. } => {}
                    // The conversation answered these itself.
                    TranscriptEvent::LoadEarlierHistory
                    | TranscriptEvent::StageContext(_)
                    | TranscriptEvent::FindClosed
                    | TranscriptEvent::SendUiBlockReply { .. }
                    | TranscriptEvent::FocusRefusedDraft
                    | TranscriptEvent::EditFromHere(_)
                    | TranscriptEvent::RetryMessage(_)
                    | TranscriptEvent::DismissMessage(_)
                    | TranscriptEvent::DiagnoseMessage(_) => {}
                }
            }));
        let pickers = view.read(cx).composer.read(cx).pickers().clone();
        self.chat.front.picker = Some(cx.subscribe(
            &pickers,
            |this, _, chat: &crate::pickers::NewChatOnAccount, cx| {
                this.open_new_chat_on_account(chat.clone(), cx)
            },
        ));
        let conversation = view.clone();
        self.chat.front.events = Some(cx.subscribe(
            view,
            move |this, view, event, cx| match event {
                CloudConversationEvent::DraftCleared {
                    key,
                    text,
                    revision,
                } => this.remember_sidebar_change(
                    super::sidebar_undo::Change::Draft {
                        composer: view.read(cx).composer.downgrade(),
                        key: key.clone(),
                        text: text.clone(),
                        revision: *revision,
                    },
                    "Draft cleared",
                    cx,
                ),
                CloudConversationEvent::Sleep => {
                    this.sleep_cloud_computer(conversation.clone(), cx)
                }
                CloudConversationEvent::Desktop => this.open_desktop_panel(cx),
                CloudConversationEvent::Terminal => this.add_terminal_surface(cx),
                CloudConversationEvent::Skills => this.open_skills_page(cx),
                CloudConversationEvent::Files => {
                    this.chat.pending_workspace_command =
                        Some(crate::composer::WorkspaceCommand::Files);
                    cx.notify();
                }
                CloudConversationEvent::OpenFile(path) => {
                    this.chat.pending_chip_file = Some(path.clone());
                    cx.notify();
                }
                CloudConversationEvent::OpenPathIn(target, path) => {
                    this.open_path_in(target.clone(), path.clone(), cx);
                }
                CloudConversationEvent::RefreshOpenTargets => this.refresh_open_targets(cx),
                // Recorded once for every surface; the shell's state
                // observer closes its tabs (`close_ended_conversations`).
                CloudConversationEvent::Ended(ended) => {
                    let workspace = view.read(cx).target.workspace.clone();
                    let ended = *ended;
                    this.local_state.update(cx, |state, cx| {
                        if state.end_cloud_conversation(&workspace, ended, cx) {
                            cx.notify();
                        }
                    });
                }
                CloudConversationEvent::OpenLocalChat(chat_id) => {
                    this.show_front(Front::Chat(chat_id.clone()), cx)
                }
                CloudConversationEvent::OpenSubagent {
                    chat_id,
                    doc_id,
                    title,
                } => this.add_subagent_surface_in(
                    state.clone(),
                    chat_id.clone(),
                    doc_id.clone(),
                    title.clone(),
                    false,
                    cx,
                ),
            },
        ));
    }
}

/// The window's calls into its chat area (see `Shell::with_chat`).
impl Shell {
    pub(super) fn boot_select_chat(&mut self, cx: &mut Context<Self>) {
        self.with_chat(cx, |chat, cx| chat.boot_select_chat(cx))
    }

    pub(super) fn canvas_in_front(&self, cx: &App) -> bool {
        self.chat_surface.read(cx).canvas_in_front(cx)
    }

    pub(super) fn conversation_composer(&self, cx: &App) -> Entity<Composer> {
        self.chat_surface.read(cx).conversation_composer(cx)
    }

    pub(super) fn conversation_state(&self, cx: &App) -> Entity<AppState> {
        self.chat_surface.read(cx).conversation_state(cx)
    }

    pub(super) fn follow_selection(&mut self, cx: &mut Context<Self>) {
        self.with_chat(cx, |chat, cx| chat.follow_selection(cx))
    }

    pub(super) fn has_conversation(&self, cx: &App) -> bool {
        self.chat_surface.read(cx).has_conversation(cx)
    }

    pub(super) fn panel_key(&self, cx: &App) -> String {
        self.chat_surface.read(cx).panel_key(cx)
    }

    pub(super) fn show_front(&mut self, front: Front, cx: &mut Context<Self>) {
        self.with_chat(cx, |chat, cx| chat.show_front(front, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};
    use serde_json::{Value, json};

    /// A controller that never answers, so nothing lands from a runtime
    /// thread the test can't order.
    struct Silent;
    #[async_trait::async_trait]
    impl zuse_rpc::RpcService for Silent {
        async fn handle(
            &self,
            method: &str,
            _: Value,
        ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
            if matches!(
                method,
                zuse_rpc::methods::CLOUD_BILLING_ENTITLEMENTS
                    | zuse_rpc::methods::LIST_AGENT_ACCOUNTS
            ) {
                futures::future::pending::<()>().await;
            }
            Ok(zuse_rpc::RpcReply::Stream(Box::pin(
                futures::stream::pending(),
            )))
        }
    }

    fn local(id: &str, thread: Option<&str>) -> zuse_protocol::Chat {
        serde_json::from_value(json!({
            "id": id, "title": id, "deviceId": "local-device", "archived": false,
            "threadId": thread, "createdAt": "2026-11-24T00:00:00Z",
        }))
        .unwrap()
    }

    fn row(workspace: &str, session: &str) -> Value {
        json!({"workspaceId":workspace,"initialSessionId":session,"projectId":"p",
            "title":workspace,"state":"ready","createdAt":1,"updatedAt":1})
    }

    struct Setup {
        window: gpui::WindowHandle<Shell>,
        controller: crate::state::EngineHandle,
        _dir: tempfile::TempDir,
    }

    fn setup(runtime: &tokio::runtime::Runtime, cx: &mut TestAppContext) -> Setup {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
            gpui_tokio::init_from_handle(cx, runtime.handle().clone());
        });
        let controller = crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(
            std::sync::Arc::new(Silent),
        ));
        let data_dir = dir.path().to_path_buf();
        let engine = controller.clone();
        let window = cx.add_window(move |_, cx| {
            let state = cx.new(|cx| {
                let mut state = AppState::new();
                state.set_test_engine(engine);
                state.apply_cloud_account(json!({"user":{"id":"owner"},"orgId":null}));
                assert!(state.apply_cloud_sidebar_catalog(
                    &json!({"accountId":"owner","organizationId":null,"ownerId":"owner",
                        "projects":[{"projectId":"p","accountId":"owner","providerId":"boxd",
                            "repositoryIdentity":"github.com/owner/p"}]}),
                    &json!({"accountId":"owner","organizationId":null,
                        "workspaces":[row("w", "s"), row("w2", "s2")]}),
                    cx,
                ));
                state.chats = vec![local("a", None), local("b", Some("a"))];
                state
            });
            Shell::new(
                state,
                EngineBootConfig {
                    target: None,
                    data_dir,
                    ipc_port: 0,
                    edge_url: "http://127.0.0.1:1".into(),
                    edge_token: None,
                    org_id: None,
                    workos_client_id: None,
                    default_harness: zuse_protocol::HarnessId::Mock,
                },
                cx,
            )
        });
        Setup {
            window,
            controller,
            _dir: dir,
        }
    }

    fn target(setup: &Setup, workspace: &str, session: &str) -> CloudTarget {
        CloudTarget {
            controller: setup.controller.clone().into(),
            subject: "owner".into(),
            organization: None,
            workspace: workspace.into(),
            initial_session: session.into(),
        }
    }

    /// What is in front, as every reader sees it.
    #[derive(Debug, PartialEq)]
    struct Seen {
        cloud: Option<String>,
        listening: bool,
        selected: Option<String>,
        active: String,
        panel: String,
        history: NavEntry,
    }

    fn seen(setup: &Setup, cx: &mut TestAppContext) -> Seen {
        setup
            .window
            .update(cx, |shell, _, cx| Seen {
                cloud: shell
                    .chat(cx)
                    .front
                    .cloud()
                    .map(|view| view.read(cx).target.initial_session.clone()),
                listening: shell.chat(cx).front.listening(),
                selected: shell.state.read(cx).selected_chat.clone(),
                active: shell.chat(cx).active_chat.clone(),
                panel: shell.chat(cx).active_panel_key.clone(),
                history: shell.nav.current().clone(),
            })
            .unwrap()
    }

    fn step(
        setup: &Setup,
        cx: &mut TestAppContext,
        go: impl FnOnce(&mut Shell, &mut Context<Shell>),
    ) {
        setup
            .window
            .update(cx, |shell, _, cx| go(shell, cx))
            .unwrap();
        cx.run_until_parked();
    }

    /// The rail's sections follow the conversation in front, and each icon
    /// goes back to the one its section last showed.
    #[gpui::test]
    fn the_rail_returns_to_each_sections_last_conversation(cx: &mut TestAppContext) {
        use super::super::navigation_rail::ListSection;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let setup = setup(&runtime, cx);
        let intern = format!("{}z", zuse_protocol::interns::COORDINATOR_CHAT_PREFIX);
        let mut settings = crate::settings::UiSettings::default();
        settings.experimental_interns.insert("user:owner".into());
        settings.experimental_navigation_rail = true;
        cx.update(|cx| crate::settings::init(settings, setup._dir.path(), cx));
        let id = intern.clone();
        step(&setup, cx, |shell, cx| {
            shell.settings.experimental_navigation_rail = true;
            shell.state.update(cx, |state, _| {
                let mut record = zuse_protocol::interns::launch_placeholder(&json!({
                    "internId": "z", "commandId": "intern-launch-z",
                    "action": {"type": "create", "config": {"name": "Z", "purpose": "",
                        "homeDeviceId": "local-device", "workerDeviceId": "local-device",
                        "repositories": [],
                        "coordinatorModel": {"harness": "mock", "model": "mock"},
                        "maxConcurrentWorkers": 4, "maxFollowups": 3}}
                }))
                .unwrap();
                record.coordinator_chat_id = id.clone();
                state.interns.push(record);
                state.chats.push(local(&id, None));
            })
        });
        // Each stop is rendered before the next, which is when it is noted.
        let go = |cx: &mut TestAppContext, go: &dyn Fn(&mut Shell, &mut Context<Shell>)| {
            step(&setup, cx, go);
            setup
                .window
                .update(cx, |shell, _, cx| {
                    shell.note_front_conversation(cx);
                    (shell.route, shell.list_section(cx), shell.list_hidden())
                })
                .unwrap()
        };
        let threads = (Route::Chat, ListSection::Threads, false);
        let interns = (Route::Chat, ListSection::Interns, false);

        assert_eq!(
            go(cx, &|shell, cx| shell.open_chat("a".into(), cx)),
            threads
        );
        let open = |shell: &mut Shell, cx: &mut Context<Shell>| shell.open_chat(intern.clone(), cx);
        assert_eq!(go(cx, &open), interns);
        assert_eq!(go(cx, &|shell, cx| shell.open_threads(cx)), threads);
        assert_eq!(seen(&setup, cx).active, "a");

        // A page without a list hides it and leaves the thread in front.
        assert_eq!(
            go(cx, &|shell, cx| shell.open_automations_page(None, cx)),
            (Route::Automations, ListSection::Threads, true),
        );
        go(cx, &|shell, cx| shell.toggle_sidebar(cx));
        assert_eq!(go(cx, &|shell, cx| shell.open_threads(cx)), threads);
        let back = seen(&setup, cx);
        assert_eq!(back.active, "a");
        assert_eq!(back.history, NavEntry::Chat("a".into()));

        // A cloud thread comes back too, though history never records it.
        go(cx, &|shell, cx| shell.open_cloud_workspace("w", cx));
        assert_eq!(go(cx, &open), interns);
        assert_eq!(go(cx, &|shell, cx| shell.open_threads(cx)), threads);
        assert_eq!(seen(&setup, cx).cloud.as_deref(), Some("s"));

        // An archived thread is not returned to: the new-thread canvas is.
        go(cx, &|shell, cx| shell.open_chat("a".into(), cx));
        go(cx, &open);
        step(&setup, cx, |shell, cx| {
            shell
                .state
                .update(cx, |state, _| state.chats[0].archived = true)
        });
        assert_eq!(go(cx, &|shell, cx| shell.open_threads(cx)), threads);
        assert_eq!(seen(&setup, cx).active, "");
    }

    /// One transition table: each way into the chat area leaves exactly one
    /// conversation in front, with its selection, subscriptions, active
    /// chat, panel key and history entry agreeing.
    #[gpui::test]
    fn each_navigation_leaves_one_conversation_in_front(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let setup = setup(&runtime, cx);
        let prefix = super::super::panel_cache_prefix(None);
        let cloud_panel = format!("{prefix}{}", cloud_panel_key(&target(&setup, "w", "s")));
        let chat = |id: &str| NavEntry::Chat(id.into());

        step(&setup, cx, |shell, cx| shell.open_chat("b".into(), cx));
        assert_eq!(
            seen(&setup, cx),
            Seen {
                cloud: None,
                listening: false,
                selected: Some("b".into()),
                active: "b".into(),
                panel: format!("{prefix}a"),
                history: chat("b"),
            },
            "a local chat shares its thread's panels"
        );

        let t = target(&setup, "w", "s");
        step(&setup, cx, |shell, cx| {
            shell.open_cloud_conversation(t, row("w", "s"), Value::Null, cx)
        });
        assert_eq!(
            seen(&setup, cx),
            Seen {
                cloud: Some("s".into()),
                listening: true,
                selected: None,
                active: "s".into(),
                panel: cloud_panel.clone(),
                history: chat("b"),
            },
            "a cloud row sets the panel key and subscriptions and clears the local selection"
        );

        step(&setup, cx, |shell, cx| shell.open_chat("a".into(), cx));
        assert_eq!(
            seen(&setup, cx),
            Seen {
                cloud: None,
                listening: false,
                selected: Some("a".into()),
                active: "a".into(),
                panel: format!("{prefix}a"),
                history: chat("a"),
            },
            "a local chat clears the cloud conversation"
        );

        step(&setup, cx, |shell, cx| {
            shell.open_cloud_workspace("w", cx);
        });
        assert_eq!(seen(&setup, cx).cloud.as_deref(), Some("s"));
        step(&setup, cx, |shell, cx| shell.show_front(Front::Canvas, cx));
        let canvas = seen(&setup, cx);
        assert_eq!(
            (
                canvas.cloud,
                canvas.listening,
                canvas.selected,
                canvas.active.as_str()
            ),
            (None, false, None, ""),
        );
        assert_eq!(canvas.history, chat(""));

        // Back walks history through the same transitions: from the canvas
        // to the local chat before it.
        step(&setup, cx, |shell, cx| shell.navigate_back(cx));
        let back = seen(&setup, cx);
        assert_eq!(
            (back.selected.as_deref(), back.active.as_str()),
            (Some("a"), "a")
        );

        step(&setup, cx, |shell, cx| shell.open_cloud_workspace("w", cx));
        step(&setup, cx, |shell, cx| shell.show_front(Front::Launch, cx));
        let launch = seen(&setup, cx);
        assert_eq!(
            (
                launch.cloud,
                launch.listening,
                launch.selected,
                launch.active.as_str()
            ),
            (None, false, None, ""),
        );

        // Another account: the cloud conversation in front goes at once.
        step(&setup, cx, |shell, cx| shell.open_cloud_workspace("w", cx));
        step(&setup, cx, |shell, cx| {
            shell.state.update(cx, |state, _| {
                state.apply_cloud_account(json!({"user":{"id":"other"},"orgId":null}))
            });
            shell.sync_cloud_tab_scope(cx);
        });
        let gone = seen(&setup, cx);
        assert_eq!(
            (gone.cloud, gone.listening, gone.active.as_str()),
            (None, false, "")
        );
        setup
            .window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
    }

    /// #548 shared one panel key across a computer's conversations, and a
    /// cloud chat reopened with a new conversation state left its file tabs
    /// on the old one (#552). Coming to the front rebinds them by owner.
    #[gpui::test]
    fn a_reopened_cloud_chat_rebinds_its_file_tabs(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let setup = setup(&runtime, cx);
        let first = target(&setup, "w", "s");
        let file = setup
            .window
            .update(cx, |shell, window, cx| {
                shell.reduced_motion = true;
                shell.open_cloud_conversation(first.clone(), row("w", "s"), Value::Null, cx);
                shell.add_file_surface("README.md".into(), window, cx);
                let Some(main_tabs::MainTab::File(id)) = shell.active_main_tab(cx) else {
                    panic!("the file is in front");
                };
                shell.chat(cx).file_surfaces[&id].clone()
            })
            .unwrap();
        let (old, new) = setup
            .window
            .update(cx, |shell, _, cx| {
                let old = shell.conversation_state(cx);
                // Another chat opens: the single-tab chat is forgotten, so
                // reopening it builds a new conversation state.
                shell.open_cloud_conversation(
                    target(&setup, "w2", "s2"),
                    row("w2", "s2"),
                    Value::Null,
                    cx,
                );
                shell.open_cloud_conversation(first, row("w", "s"), Value::Null, cx);
                (old, shell.conversation_state(cx))
            })
            .unwrap();
        assert_ne!(old, new);
        file.read_with(cx, |file, _| assert_eq!(file.state(), &new));
        setup
            .window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
    }

    /// What a subagent's tab beside a cloud chat hands to a composer goes to
    /// that chat's, not to the hidden one of this computer.
    #[gpui::test]
    fn a_tab_beside_a_cloud_chat_uses_the_cloud_chats_composer(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let setup = setup(&runtime, cx);
        let cloud = target(&setup, "w", "s");
        step(&setup, cx, |shell, cx| {
            shell.open_cloud_conversation(cloud, row("w", "s"), Value::Null, cx);
            let state = shell.conversation_state(cx);
            let tab = cx.new(|cx| Transcript::for_doc(state, "agent".into(), false, cx));
            let quoted = TranscriptEvent::StageContext(crate::context_items::ContextItem {
                id: "quote".into(),
                source_key: "quote".into(),
                label: "Quote".into(),
                body: "> its words".into(),
                browser_annotation: None,
            });
            shell.with_chat(cx, |chat, cx| chat.on_transcript_event(tab, &quoted, cx));
            let front = shell.conversation_composer(cx);
            assert_eq!(front.read(cx).staged_contexts(cx).len(), 1);
        });
        setup
            .window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
    }

    /// Visiting a chat on another computer and returning must keep a local
    /// chat's open pull request tab (sync_browser_profile reads this window's
    /// local_state, not the remote computer's AppState).
    #[gpui::test]
    fn switching_to_remote_computer_chat_preserves_open_pull_request_tab(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let setup = setup(&runtime, cx);

        step(&setup, cx, |shell, cx| {
            shell.reduced_motion = true;
            shell.state.update(cx, |state, _| {
                state.workspace_scope = Some(zuse_protocol::WorkspaceScope::Local);
                state.local_device_id = Some("local-device".into());
            });
            shell.sync_browser_profile(cx);
            shell.open_chat("a".into(), cx);
        });

        let pr_surface = setup
            .window
            .update(cx, |shell, window, cx| {
                shell.open_chat_pull_request(
                    "https://github.com/opcodehq/zuse/pull/921".into(),
                    None,
                    window,
                    cx,
                );
                shell.resolved_right_active(cx)
            })
            .unwrap();
        assert!(
            matches!(pr_surface, RightSurface::PullRequest(_)),
            "expected PR tab active, got {pr_surface:?}"
        );

        let remote_source = cx.new(|cx| {
            let client = cx.new(|_| {
                let mut state = AppState::new();
                state.local_device_id = Some("remote-device".into());
                state.chats = vec![local("remote-chat", None)];
                state
            });
            crate::computers::RemoteComputerSource::new("peer".into(), client, cx)
        });

        // Switch to a remote computer's chat and trigger the render-time
        // browser profile sync.
        step(&setup, cx, |shell, cx| {
            shell.with_chat(cx, |chat, cx| {
                chat.show_remote("peer".into(), remote_source, cx);
            });
            shell.open_chat("remote-chat".into(), cx);
            shell.sync_browser_profile(cx);
        });

        // Navigate back to the local chat.
        step(&setup, cx, |shell, cx| {
            shell.with_chat(cx, |chat, cx| chat.show_local(cx));
            shell.open_chat("a".into(), cx);
            shell.sync_browser_profile(cx);
        });

        let (active, has_pr_row) = setup
            .window
            .update(cx, |shell, _, cx| {
                let active = shell.resolved_right_active(cx);
                let has_pr_row = shell
                    .right_surface_rows(cx)
                    .iter()
                    .any(|(surface, _, _, _)| *surface == pr_surface);
                (active, has_pr_row)
            })
            .unwrap();
        assert_eq!(active, pr_surface);
        assert!(has_pr_row);

        setup
            .window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
    }
}
