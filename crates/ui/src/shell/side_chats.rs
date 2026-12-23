use super::*;

pub(super) struct SideChatTab {
    pub state: Entity<AppState>,
    transcript: Entity<Transcript>,
    pub(super) composer: Entity<Composer>,
    _events: Vec<Subscription>,
}

impl ChatSurface {
    /// Conversation shortcuts follow the pane that owns keyboard focus.
    pub(super) fn shortcut_conversation(
        &self,
        window: &Window,
        cx: &App,
    ) -> (Entity<AppState>, Entity<Transcript>, Entity<Composer>) {
        if matches!(self.chrome.route, Route::Chat)
            && self.right_pane_open(cx)
            && self.chrome.navigation_focus.in_right(window, cx)
            && let RightSurface::SideChat(id) = self.resolved_right_active(cx)
            && let Some(side) = self.chat.side_chats.get(&id)
        {
            return (
                side.state.clone(),
                side.transcript.clone(),
                side.composer.clone(),
            );
        }
        (
            self.source().client(cx),
            self.chat.transcript().clone(),
            self.chat.composer().clone(),
        )
    }

    pub(super) fn focus_transcript_composer(
        &mut self,
        transcript: &Entity<Transcript>,
        cx: &mut Context<Self>,
    ) {
        if let Some(side) = self
            .chat
            .side_chats
            .values()
            .find(|side| side.transcript == *transcript)
        {
            side.composer.update(cx, |composer, cx| {
                composer.focus_pending = true;
                cx.notify();
            });
        } else {
            self.focus_composer(cx);
        }
    }

    pub(super) fn stage_transcript_context(
        &mut self,
        transcript: &Entity<Transcript>,
        context: crate::context_items::ContextItem,
        cx: &mut Context<Self>,
    ) {
        let composer = self
            .chat
            .side_chats
            .values()
            .find(|side| side.transcript == *transcript)
            .map(|side| side.composer.clone())
            .unwrap_or_else(|| self.chat.composer().clone());
        composer.update(cx, |composer, cx| composer.stage_context(context, cx));
    }

    /// Send `text` through the composer that belongs to `transcript`, leaving
    /// its draft alone. False when that composer can't send it.
    pub(super) fn send_transcript_reply(
        &mut self,
        transcript: &Entity<Transcript>,
        text: String,
        cx: &mut Context<Self>,
    ) -> bool {
        let composer = match self
            .chat
            .side_chats
            .values()
            .find(|side| side.transcript == *transcript)
        {
            Some(side) => side.composer.clone(),
            None if transcript == self.chat.transcript() => self.chat.composer().clone(),
            None => return false,
        };
        composer.update(cx, |composer, cx| composer.send_reply(text, cx))
    }

    pub(super) fn close_empty_right_pane(&mut self, key: &str, cx: &mut Context<Self>) {
        let empty = if key == self.panel_key(cx) {
            self.right_surface_rows(cx).is_empty()
        } else {
            self.chat.right_tabs.get(key).is_none_or(Vec::is_empty)
        };
        if empty {
            if key == self.panel_key(cx) && self.right_pane_open(cx) {
                self.toggle_right_pane(cx);
            } else {
                self.chat.panels.update(key, |p| p.changes_open = false);
            }
        }
    }

    /// Side-chat creation failed (nothing to fork yet, an engine or remote
    /// device error): say why in the conversation's composer.
    fn show_side_chat_error(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        let message = message.into();
        self.chat
            .composer()
            .update(cx, |composer, cx| composer.show_error(message, cx));
    }

    /// Fork `source` through its latest completed response, or through the
    /// reply `through`, and open the copy. [`ForkTarget::Conversation`] lands
    /// as a new tab of the source's thread, in the same checkout.
    /// [`ForkTarget::Thread`] lands as a thread of its own: in a Git project
    /// the copy first gets a fresh worktree off the source's branch (created,
    /// and its setup action started, the way a new chat's "New worktree" is),
    /// elsewhere it stays in the source's folder.
    pub(super) fn fork_chat(
        &mut self,
        source: zuse_protocol::Chat,
        target: ForkTarget,
        through: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.chat.side_chat_creating {
            return;
        }
        // The fork is made on the source chat's computer, named once here:
        // the rest of the flow addresses it by key, whichever computer's chat
        // is in front when the engine answers.
        let computer = self.computer_key();
        let (engine, worktree, remote) = {
            let state = self.source().read(cx);
            let Some(engine) = state.engine().cloned() else {
                return;
            };
            let worktree = (target == ForkTarget::Thread)
                .then(|| {
                    source
                        .space_id
                        .as_deref()
                        .and_then(|id| state.space_row(id))
                })
                .flatten()
                .filter(|space| space.git_detected && space.device_id == source.device_id)
                .map(|space| (space.path.clone(), space.id.clone()));
            let remote = (state.local_device_id.as_deref() != Some(source.device_id.as_str()))
                .then(|| source.device_id.clone());
            (engine, worktree, remote)
        };
        let key = self.panel_key(cx);
        let device = source.device_id.clone();
        let base = source
            .branch
            .clone()
            .filter(|branch| !branch.trim().is_empty())
            .unwrap_or_else(|| "HEAD".to_owned());
        self.chat.side_chat_creating = true;
        cx.spawn(async move |this, cx| {
            let mut setup = None;
            let placement = match (target, worktree) {
                (ForkTarget::Conversation, _) => serde_json::json!({ "kind": "conversation" }),
                (ForkTarget::Thread, None) => serde_json::json!({ "kind": "thread" }),
                (ForkTarget::Thread, Some((repo_path, space_id))) => {
                    let created = engine
                        .client()
                        .call_as::<zuse_protocol::CreateWorktreeOutcome>(
                            methods::CREATE_WORKTREE,
                            serde_json::json!({
                                "repoPath": repo_path,
                                "branch": base,
                                "spaceId": space_id,
                                "targetDeviceId": device,
                            }),
                        )
                        .await;
                    match created {
                        Ok(outcome) => {
                            setup = Some((outcome.setup_action, outcome.setup_error));
                            serde_json::json!({
                                "kind": "thread",
                                "cwd": outcome.worktree.path,
                                "branch": outcome.worktree.branch,
                                "checkoutId": outcome.worktree.checkout_id,
                            })
                        }
                        Err(error) => {
                            let _ = this.update(cx, |this, cx| {
                                this.chat.side_chat_creating = false;
                                if !this.serves(&computer, &engine, cx) {
                                    return;
                                }
                                this.show_side_chat_error(
                                    format!("Couldn't create a worktree for the fork: {error}"),
                                    cx,
                                );
                                cx.notify();
                            });
                            return;
                        }
                    }
                }
            };
            let params = serde_json::json!({
                "chatId": uuid::Uuid::new_v4().to_string(),
                "sourceChatId": source.id,
                "placement": placement,
                "throughMessageId": through,
                "targetDeviceId": device,
            });
            let result = engine
                .client()
                .call_as::<zuse_protocol::Chat>(methods::FORK_SIDE_CHAT, params)
                .await;
            let _ = this.update(cx, |this, cx| {
                this.chat.side_chat_creating = false;
                if !this.serves(&computer, &engine, cx) {
                    return;
                }
                let Some(source) = this.source_for(&computer) else {
                    return;
                };
                match result {
                    // A host too old to place forks makes a side chat: show
                    // it where side chats open.
                    Ok(chat) if chat.parent_chat_id.is_some() => this.open_side_chat(chat, key, cx),
                    Ok(chat) => {
                        let id = chat.id.clone();
                        source.update(cx, |state, _| {
                            if !state.chats.iter().any(|row| row.id == id) {
                                state.chats.push(chat);
                            }
                        });
                        // Opened only while its computer is still in front;
                        // otherwise it waits in the sidebar.
                        if this.computer_key() == computer {
                            this.open_chat(id.clone(), cx);
                        }
                        if let Some((setup_action, setup_error)) = setup {
                            this.attach_worktree_setup(id, setup_action, setup_error, remote, cx);
                        }
                    }
                    Err(error) => this.show_side_chat_error(error.to_string(), cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Whether computer `computer` is still listed here, still on `engine`,
    /// and still allowed to show its content: a flow it started may finish.
    pub(super) fn serves(
        &self,
        computer: &str,
        engine: &crate::state::EngineHandle,
        cx: &App,
    ) -> bool {
        self.source_for(computer).is_some_and(|source| {
            let state = source.read(cx);
            !state.workspace_content_revoked
                && state
                    .engine()
                    .is_some_and(|current| current.same_connection(engine))
        })
    }

    /// A fresh, empty side chat under `parent_id` (the active chat when
    /// None), opened in the right pane ready for its first message. Nothing
    /// is written until that message: the first send mints it with the same
    /// shape the Zuse MCP server's `create_chat` does, so agent-spawned and
    /// hand-started side chats list together, and an abandoned one leaves
    /// no row behind.
    pub(super) fn create_child_chat(&mut self, parent_id: Option<String>, cx: &mut Context<Self>) {
        let state = self.source().read(cx);
        let parent = match parent_id {
            Some(id) => state.chats.iter().find(|c| c.id == id).cloned(),
            None => state.selected_chat_row().cloned(),
        };
        let Some(parent) = parent else {
            self.show_side_chat_error("Start a conversation before creating a side chat.", cx);
            return;
        };
        let key = self.panel_key(cx);
        let mut chat = parent.clone();
        chat.id = uuid::Uuid::new_v4().to_string();
        chat.parent_chat_id = Some(parent.id.clone());
        chat.title = None;
        chat.archived = false;
        chat.created_at = Utc::now();
        chat.last_message_at = None;
        chat.last_message_preview = None;
        chat.last_seen_at = None;
        chat.harness_session_id = None;
        chat.harness_session_cwd = None;
        chat.room_gen = Some(2);
        self.open_side_chat_tab(chat, key, true, cx);
    }

    /// Whether a pull request hand-off targets the selected chat's own pull
    /// request: the hand-off resolved that chat's checkout to it, and the
    /// chat is still selected, so a side chat sharing its checkout is
    /// already on the pull request's branch.
    pub(super) fn pull_request_is_selected_chats(
        &self,
        action: &crate::pull_request_detail::StartPullRequestSession,
        cx: &App,
    ) -> bool {
        matches!(self.chrome.route, Route::Chat)
            && action.own_chat.is_some()
            && self.source().read(cx).selected_chat.as_deref() == action.own_chat.as_deref()
    }

    /// Open a new side chat tab off the selected chat and return its
    /// composer, or `None` when none could be created.
    pub(super) fn open_side_chat_for_prompt(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<Entity<Composer>> {
        let before = self.chat.side_chat_seq;
        self.create_child_chat(None, cx);
        (self.chat.side_chat_seq != before)
            .then(|| self.chat.side_chats.get(&self.chat.side_chat_seq))
            .flatten()
            .map(|tab| tab.composer.clone())
    }

    /// Open an existing side chat (a footer row) in the right pane.
    pub(super) fn open_child_chat_tab(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        let Some(chat) = self
            .source()
            .read(cx)
            .chats
            .iter()
            .find(|c| c.id == chat_id)
            .cloned()
        else {
            return;
        };
        let key = self.panel_key(cx);
        self.open_side_chat(chat, key, cx);
    }

    /// Reveal the surface host of the pane keyed `key`: the live one through
    /// the user-visible path, a background conversation's by flag, so a
    /// fork that finishes after the user switched away opens ITS pane, not
    /// whichever is on screen.
    fn open_surfaces_for(&mut self, key: &str, cx: &mut Context<Self>) {
        if key == self.panel_key(cx) {
            // At narrow logical widths (including scaled Windows displays),
            // the fit hides the surface host even when it was just opened.
            // Give the requested conversation the main column's space so
            // clicking its tab always reveals it.
            if self.chrome.viewport_width < CHAT_PANEL_MIN + RIGHT_PANE_MIN {
                self.chat.right_pane_expanded = true;
            }
            // Programmatic, so an already-open pane is left alone.
            self.set_surfaces_open(true, cx);
        } else {
            // Rank the pane most recent, open or fit-hidden, so a narrow
            // window shows it on the next visit.
            self.chat.panels.update(key, |p| p.changes_open = true);
            self.record_panel_open(AuxiliaryPanel::Right, key, cx);
        }
    }

    pub(super) fn open_side_chat(
        &mut self,
        chat: zuse_protocol::Chat,
        key: String,
        cx: &mut Context<Self>,
    ) {
        self.open_side_chat_tab(chat, key, false, cx);
    }

    /// `unsaved`: `chat` is only minted here, and its first send creates it.
    fn open_side_chat_tab(
        &mut self,
        chat: zuse_protocol::Chat,
        key: String,
        unsaved: bool,
        cx: &mut Context<Self>,
    ) {
        if !key.starts_with(&self.current_panel_cache_prefix(cx)) {
            return;
        }
        // A footer row or header button may land while the surface host is
        // closed (explorer-only pane, or hidden with its tabs kept): open it
        // beside the explorer first, for an existing tab too.
        self.open_surfaces_for(&key, cx);
        if let Some((&id, _)) = self
            .chat
            .side_chats
            .iter()
            .find(|(_, tab)| tab.state.read(cx).selected_chat.as_deref() == Some(&chat.id))
        {
            // A closed tab kept for its draft is detached: re-attach it.
            let tabs = self.chat.right_tabs.entry(key.clone()).or_default();
            if !tabs.contains(&RightSurface::SideChat(id)) {
                tabs.push(RightSurface::SideChat(id));
            }
            if key == self.panel_key(cx) {
                self.set_right_active(RightSurface::SideChat(id), cx);
            } else {
                self.chat
                    .panels
                    .update(&key, |p| p.right_active = RightSurface::SideChat(id));
            }
            cx.notify();
            return;
        }
        let chat_id = chat.id.clone();
        let parent = self.source().client(cx);
        let state = cx.new(|cx| AppState::side_chat_state(&parent, chat, unsaved, cx));
        let transcript = cx.new(|cx| Transcript::new(state.clone(), cx));
        // Workspace file links open the editor and web links honor the
        // in-app preference, resolved in this side chat's context.
        let links = Self::session_links(Some(chat_id), cx);
        transcript.update(cx, |transcript, _| {
            transcript.set_workspace_link_handler(links)
        });
        let composer = cx.new(|cx| {
            let mut composer = Composer::new(state.clone(), cx);
            composer.set_side_chat(cx);
            composer
        });
        let events = vec![
            cx.subscribe(&transcript, Self::on_transcript_event),
            cx.subscribe(&composer, {
                let transcript = transcript.clone();
                move |this: &mut Self, composer, event, cx| {
                    match event {
                        ComposerEvent::DraftCleared {
                            key,
                            text,
                            revision,
                        } => this.remember_sidebar_change(
                            super::sidebar_undo::Change::Draft {
                                composer: composer.downgrade(),
                                key: key.clone(),
                                text: text.clone(),
                                revision: *revision,
                            },
                            "Draft cleared",
                            cx,
                        ),
                        ComposerEvent::WorkspaceCommand(command) => {
                            this.chat.pending_workspace_command = Some(*command);
                            cx.notify();
                        }
                        // A side chat is already selected before its composer
                        // mounts, and it inherits its parent's checkout, so it
                        // never runs worktree setup of its own.
                        ComposerEvent::CloudAdmitted { .. }
                        | ComposerEvent::CloudForegroundAdmitted
                        | ComposerEvent::CloudStatusRetry
                        | ComposerEvent::CloudStatusDelete
                        | ComposerEvent::CloudSleepRequested
                        | ComposerEvent::CloudWakeRequested
                        | ComposerEvent::CloudComputerRecreating { .. }
                        | ComposerEvent::CloudLaunchChanged
                        | ComposerEvent::ResumeCloud { .. }
                        | ComposerEvent::NewThreadTransitionStarted
                        | ComposerEvent::WorktreeSetup { .. }
                        | ComposerEvent::OpenFile(_)
                        | ComposerEvent::OpenInternThread { .. } => {}
                        ComposerEvent::OpenSubagent {
                            chat_id,
                            doc_id,
                            title,
                        } => this.add_subagent_surface(
                            chat_id.clone(),
                            doc_id.clone(),
                            title.clone(),
                            false,
                            cx,
                        ),
                        ComposerEvent::Sent {
                            chat_id,
                            message_id,
                        } => transcript.update(cx, |t, cx| {
                            t.on_own_send(chat_id.clone(), message_id.clone(), cx)
                        }),
                        ComposerEvent::Queued {
                            chat_id,
                            message_id,
                        } => transcript.update(cx, |t, cx| {
                            t.on_own_queued_send(chat_id.clone(), message_id.clone(), cx)
                        }),
                    }
                }
            }),
            {
                #[derive(PartialEq)]
                struct SideChatHeader {
                    selected_chat: Option<String>,
                    title: Option<String>,
                    config: Option<zuse_protocol::ChatConfig>,
                    working: bool,
                }
                let capture = |state: &AppState| {
                    let chat = state.selected_chat_row();
                    SideChatHeader {
                        selected_chat: state.selected_chat.clone(),
                        title: chat.and_then(|c| c.title.clone()),
                        config: chat.and_then(|c| c.config.clone()),
                        working: state.selected_chat.as_deref().is_some_and(|id| {
                            state.indicator_for(id, Utc::now()) == Indicator::Working
                        }),
                    }
                };
                let mut last_header = capture(state.read(cx));
                cx.observe(&state, move |this, state, cx| {
                    let next = capture(state.read(cx));
                    if next.selected_chat.is_none() {
                        this.remove_deleted_side_chats(cx);
                    }
                    if next != last_header {
                        last_header = next;
                        cx.notify();
                    }
                })
            },
        ];
        self.chat.side_chat_seq += 1;
        let id = self.chat.side_chat_seq;
        self.chat.side_chats.insert(
            id,
            SideChatTab {
                state,
                transcript,
                composer,
                _events: events,
            },
        );
        self.chat
            .right_tabs
            .entry(key.clone())
            .or_default()
            .push(RightSurface::SideChat(id));
        if key == self.panel_key(cx) {
            self.set_right_active(RightSurface::SideChat(id), cx);
        } else {
            self.chat
                .panels
                .update(&key, |p| p.right_active = RightSurface::SideChat(id));
            self.schedule_session_panels_save(cx);
        }
        cx.notify();
    }

    fn remove_deleted_side_chats(&mut self, cx: &mut Context<Self>) {
        let removed: Vec<_> = self
            .chat
            .side_chats
            .iter()
            .filter(|(_, tab)| tab.state.read(cx).selected_chat.is_none())
            .map(|(&id, _)| id)
            .collect();
        for id in removed {
            self.chat.side_chats.remove(&id);
            let surface = RightSurface::SideChat(id);
            let keys: Vec<_> = self
                .chat
                .right_tabs
                .iter_mut()
                .filter_map(|(key, tabs)| {
                    let contained = tabs.contains(&surface);
                    tabs.retain(|tab| *tab != surface);
                    contained.then(|| key.clone())
                })
                .collect();
            for key in keys {
                self.chat.panels.forget_right_surface(&key, surface);
                let fallback = self.chat.panels.right_surface_fallback(
                    &key,
                    self.chat
                        .right_tabs
                        .get(&key)
                        .into_iter()
                        .flatten()
                        .copied(),
                );
                self.chat.panels.update(&key, |panel| {
                    if panel.right_active == surface {
                        panel.right_active = fallback;
                    }
                });
                self.close_empty_right_pane(&key, cx);
            }
            self.schedule_session_panels_save(cx);
        }
    }

    pub(super) fn render_side_chat(&mut self, id: u64, cx: &mut Context<Self>) -> AnyElement {
        let Some(tab) = self
            .chat
            .side_chats
            .get(&id)
            .filter(|tab| tab.state.read(cx).selected_chat.is_some())
        else {
            return self.render_surface_picker(cx);
        };
        let transcript = tab.transcript.clone();
        let composer = tab.composer.clone();
        // Share the main chat's docked width cap and responsive padding. Size
        // from the width the pane lays out at, not its mask, which an open or
        // close animates.
        let width = composer_target_width(
            self.right_content_width(self.right_target(cx)),
            settings::transcript_width(cx),
            true,
        );
        composer.update(cx, |composer, cx| {
            composer.set_dock_frame(crate::composer_dock::DockFrame::settled(true), cx);
            composer.set_available_width(width, cx);
        });
        let pill = transcript.read(cx).jump_button_shown().then(|| {
            div()
                .absolute()
                .bottom(px(12.0))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(self.jump_pill(
                    "side-chat-jump",
                    "side-chat-jump-pill",
                    transcript.clone(),
                    cx,
                ))
        });
        self.chat_dropzone(("side-chat-dropzone", id), composer.clone(), cx)
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(
                        crate::edge_fade::edge_faded(
                            Theme::TRANSCRIPT_FADE_BAND,
                            true,
                            false,
                            div().size_full().child(transcript),
                        )
                        .inset_top(Theme::SESSION_TITLEBAR_HEIGHT),
                    )
                    .children(pill),
            )
            .child(div().flex_none().child(composer))
            .child(Self::mention_drop_overlay(Theme::of(cx)))
            .into_any_element()
    }
}

/// The window's calls into its chat area (see `Shell::with_chat`).
impl Shell {
    pub(super) fn open_side_chat_for_prompt(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<Entity<Composer>> {
        self.with_chat(cx, |chat, cx| chat.open_side_chat_for_prompt(cx))
    }

    pub(super) fn pull_request_is_selected_chats(
        &self,
        action: &crate::pull_request_detail::StartPullRequestSession,
        cx: &App,
    ) -> bool {
        self.chat_surface
            .read(cx)
            .pull_request_is_selected_chats(action, cx)
    }
}
