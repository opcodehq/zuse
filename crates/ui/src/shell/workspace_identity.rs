//! Foreground workspace identity and switching use the same scoped host protocol.
//!
//! A switch has one path, [`Shell::switch_workspace`]: the target shows from
//! its snapshot in the same update, then the engine is told, then the
//! foreground attaches once. The account status is the only other trigger
//! (another window or a sign-out moved the account), and it never fires for
//! a switch made here because the status already names the target.
use super::*;
use crate::state::Controller;

/// A switch made here, until the foreground is attached again.
pub(super) struct WorkspaceSwitch {
    /// The workspace on screen, as `SelectOrg` names it. The last pick wins.
    target: String,
    /// The connection the switch is asked over: the foreground's own is
    /// already retired from the views.
    controller: Controller,
    /// The account status the engine last agreed to, to return to if it
    /// refuses the target.
    confirmed: serde_json::Value,
    /// Tells the engine. Gone once it agreed and the foreground attaches.
    selecting: Option<Task<()>>,
}

const LEGACY_PERSONAL: &str = zuse_protocol::workspace_account::WorkspaceId::LEGACY_PERSONAL;

fn organization_named(id: &str) -> Option<&str> {
    (id != LEGACY_PERSONAL).then_some(id)
}

impl Shell {
    /// Open workspace `id` (`personal` or an organization id). Returns false
    /// when no account or engine is there to switch.
    pub(super) fn switch_workspace(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let state = self.state.clone();
        let Some(status) = state.read(cx).cloud_account() else {
            return false;
        };
        if status["user"]["id"].as_str().is_none() {
            return false;
        }
        let organization = organization_named(id);
        if status["orgId"].as_str() == organization {
            self.sync_workspace_owner(cx);
            return true;
        }
        let controller = state.read(cx).controller().or_else(|| {
            self.workspace_switch
                .as_ref()
                .map(|switch| switch.controller.clone())
        });
        let Some(controller) = controller.filter(|_| self.runtime_change_task.is_none()) else {
            return false;
        };
        let (confirmed, selecting) = match self.workspace_switch.take() {
            Some(switch) => (switch.confirmed, switch.selecting),
            None => ((*status).clone(), None),
        };
        self.workspace_switch = Some(WorkspaceSwitch {
            target: id.to_owned(),
            controller,
            confirmed,
            selecting,
        });
        self.show_workspace(crate::state::status_in(&status, organization), cx);
        self.select_workspace_on_engine(cx);
        true
    }

    /// Move everything on screen to the workspace `status` names, in this
    /// update: the next frame is that workspace and nothing in between.
    fn show_workspace(&mut self, status: serde_json::Value, cx: &mut Context<Self>) {
        self.state
            .update(cx, |state, cx| state.follow_workspace(status, cx));
        self.sync_workspace_selection(cx);
        self.replace_foreground(cx);
        self.sync_workspace_owner(cx);
        self.update_sidebar_controls(cx);
        cx.notify();
    }

    /// Paint the open workspace's snapshot and retire what belonged to the
    /// one before. The window's private panes are reset here, once: the
    /// engine attaching later names their profile and changes nothing else.
    fn replace_foreground(&mut self, cx: &mut Context<Self>) {
        self.space_boot_applied = self.workspace_switch_landing;
        self.state
            .update(cx, |state, cx| state.replace_foreground(cx));
        self.retire_private_panes(cx);
        self.private_pane_scope = self.current_panel_cache_prefix(cx);
        self.private_panes_replacing = true;
    }

    /// Replace the foreground for an account change the engine reported.
    pub(super) fn replace_runtime(&mut self, cx: &mut Context<Self>) {
        self.workspace_switch = None;
        self.replace_foreground(cx);
        AppState::bootstrap(self.state.clone(), self.boot.clone(), cx);
        cx.notify();
    }

    /// Ask the engine for the workspace on screen. One request at a time, so
    /// they land in order: picks made meanwhile only move the target, and
    /// the last one is asked for next.
    fn select_workspace_on_engine(&mut self, cx: &mut Context<Self>) {
        let Some(switch) = &mut self.workspace_switch else {
            return;
        };
        if switch.selecting.is_some() {
            return;
        }
        switch.selecting = Some(cx.spawn(async move |this, cx| {
            let started = std::time::Instant::now();
            loop {
                let Ok(Some((engine, target))) = this.read_with(cx, |shell, _| {
                    shell
                        .workspace_switch
                        .as_ref()
                        .map(|switch| (switch.controller.engine(), switch.target.clone()))
                }) else {
                    return;
                };
                let result = engine
                    .client()
                    .call_unstamped(
                        methods::SELECT_ORG,
                        serde_json::json!({"organizationId": target}),
                    )
                    .await;
                tracing::info!(
                    ms = started.elapsed().as_millis() as u64,
                    ok = result.is_ok(),
                    "workspace switch: selection replied"
                );
                let landed = this.update(cx, |shell, cx| {
                    shell.workspace_selected(&target, result.map_err(|e| e.to_string()), cx)
                });
                if !matches!(landed, Ok(false)) {
                    return;
                }
            }
        }));
    }

    /// The engine answered for `target`. False: another workspace was picked
    /// meanwhile and has to be asked for.
    fn workspace_selected(
        &mut self,
        target: &str,
        result: Result<serde_json::Value, String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(switch) = &mut self.workspace_switch else {
            return true;
        };
        if result.is_ok() {
            switch.confirmed =
                crate::state::status_in(&switch.confirmed, organization_named(target));
        }
        if switch.target != target {
            return false;
        }
        switch.selecting = None;
        let engine = switch.controller.engine();
        if let Err(error) = result {
            // Back to the workspace the engine still has open.
            let confirmed = switch.confirmed.clone();
            self.show_workspace(confirmed, cx);
            self.show_notice(crate::toast::ToastKind::Error, error, cx);
        }
        tracing::info!("workspace switch: attaching the foreground");
        if engine
            .engine_info()
            .supports(zuse_engine::runtime_host::CAPABILITY)
        {
            AppState::bootstrap(self.state.clone(), self.boot.clone(), cx);
        } else {
            self.start_local_runtime_transition(Some(engine), cx);
        }
        true
    }

    /// A chat's link is made by the computer that runs the chat; everything
    /// else about sharing is the workspace's.
    fn call_for_sharing(
        &self,
        request: &zuse_viewport::chat_sharing::Request,
        cx: &mut Context<Self>,
    ) -> futures::future::BoxFuture<'static, Result<serde_json::Value, String>> {
        use futures::FutureExt;
        let (method, params) = (request.method, request.params.clone());
        if !zuse_viewport::chat_sharing::link::handles(method) {
            return self.call_open_workspace(method, params, cx).boxed();
        }
        let source = self.chat_surface.read(cx).source();
        let engine = source.read(cx).engine().cloned();
        async move {
            let engine = engine.ok_or("This chat's computer is reconnecting.")?;
            engine
                .client()
                .call(method, params)
                .await
                .map_err(|error| error.to_string())
        }
        .boxed()
    }
    /// Call this computer's engine for the open workspace. While a switch
    /// attaches its foreground, the call waits for that connection.
    fn call_open_workspace(
        &self,
        method: &'static str,
        params: serde_json::Value,
        cx: &mut Context<Self>,
    ) -> impl Future<Output = Result<serde_json::Value, String>> + use<> {
        let home = crate::computers::this_computer_state(cx).unwrap_or_else(|| self.state.clone());
        let engine = home.update(cx, |state, _| state.engine_when_ready());
        async move {
            let engine = engine
                .await
                .map_err(|_| "Workspace is reconnecting.".to_owned())?;
            engine
                .client()
                .call(method, params)
                .await
                .map_err(|error| error.to_string())
        }
    }
}
impl Shell {
    pub(super) fn ensure_workspace_identity(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.workspace_card.is_none() {
            let card = cx.new(|cx| zuse_viewport::workspace_team::TeamCard::new(window, cx));
            self.workspace_card_events = Some(cx.subscribe(
                &card,
                |this, emitting_card, request: &zuse_viewport::workspace_team::Request, cx| {
                    if request.method == zuse_viewport::workspace_team::OPEN_SETTINGS {
                        this.open_settings(SettingsSection::Workspace, cx);
                        return;
                    }
                    if request.method == zuse_viewport::workspace_team::OPEN_CONNECTIONS {
                        this.open_settings(SettingsSection::CloudAgents, cx);
                        return;
                    }
                    if request.method == zuse_viewport::workspace_team::OPEN_SETUP {
                        // A new workspace continues in onboarding: invite
                        // the team, then connect its repositories.
                        this.onboarding.update(cx, |onboarding, cx| {
                            onboarding.open_at(Some(zuse_viewport::workspace_team::SETUP_STEP), cx)
                        });
                        return;
                    }
                    if request.method == methods::SELECT_ORG {
                        let id = request.params["organizationId"]
                            .as_str()
                            .unwrap_or_default();
                        if !this.switch_workspace(id, cx) {
                            emitting_card.update(cx, |card, cx| {
                                card.receive(
                                    request.id,
                                    Err("Workspace is reconnecting.".into()),
                                    cx,
                                )
                            });
                        }
                        return;
                    }
                    // A reply that never comes must not keep the card alive.
                    let card = emitting_card.downgrade();
                    let id = request.id;
                    let call = this.call_open_workspace(request.method, request.params.clone(), cx);
                    cx.spawn(async move |_, cx| {
                        let result = call.await;
                        if let Some(card) = card.upgrade() {
                            card.update(cx, |card, cx| card.receive(id, result, cx));
                        }
                    })
                    .detach();
                },
            ));
            self.sidebar_controls.update(cx, |controls, cx| {
                controls.set_workspace_switcher(Some(card.clone()), cx)
            });
            self.workspace_card = Some(card);
        }
        self.sync_workspace_owner(cx);
        self.ensure_chat_sharing(window, cx);
    }

    /// The card, the sidebar and the Interns pages name the open workspace.
    fn sync_workspace_owner(&mut self, cx: &mut Context<Self>) {
        // Workspace identity is this computer's account. Another computer's
        // surface shows the same card and never changes the app-wide viewer.
        let home = crate::computers::this_computer_state(cx).unwrap_or_else(|| self.state.clone());
        let owner = {
            let state = home.read(cx);
            (state.engine().is_some() || state.replacing_foreground())
                .then(|| state.cloud_user_id())
                .flatten()
                .map(|user| {
                    (
                        user.to_owned(),
                        state.cloud_organization_id().map(str::to_owned),
                    )
                })
        };
        let viewer = owner.as_ref().map(|(user, _)| user.clone());
        if home == self.state {
            let organization = owner.as_ref().and_then(|(_, org)| org.clone());
            if organization != self.foreground_organization {
                self.foreground_organization = organization;
                // It lists the computers of the workspace before.
                self.t3_import.update(cx, |import, cx| {
                    if import.is_open() {
                        import.close(cx);
                    }
                });
                self.clear_sidebar_resorts();
            }
        }
        if home == self.state
            && cx
                .try_global::<zuse_viewport::intern_issues::ViewerAccount>()
                .is_none_or(|current| current.0 != viewer)
        {
            cx.set_global(zuse_viewport::intern_issues::ViewerAccount(viewer));
        }
        let account_name = {
            let state = home.read(cx);
            state.cloud_account().and_then(|account| {
                account["user"]["name"]
                    .as_str()
                    .or(account["user"]["email"].as_str())
                    .map(str::to_owned)
            })
        };
        if let Some(card) = &self.workspace_card {
            let shortcuts = settings::keybindings::Command::WORKSPACES
                .into_iter()
                .map(|command| {
                    let combo = self.settings.keymap.get(ShortcutId::Desktop(command));
                    crate::settings::badge_combo(combo)
                })
                .collect();
            card.update(cx, |card, cx| {
                card.set_account_name(account_name, cx);
                card.set_shortcuts(shortcuts, cx);
                card.set_owner(owner, cx)
            });
        }
    }
    /// The conversation header's Share control follows the displayed chat.
    fn ensure_chat_sharing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use zuse_viewport::chat_sharing::{ChatSharing, Request, Subject, Target, link::LocalChat};
        if self.chat_sharing.is_none() {
            let card = cx.new(|cx| ChatSharing::new(window, cx));
            self.chat_sharing_events = Some(cx.subscribe(
                &card,
                |this, emitting_card, request: &Request, cx| {
                    let card = emitting_card.downgrade();
                    let id = request.id;
                    let call = this.call_for_sharing(request, cx);
                    cx.spawn(async move |this, cx| {
                        let result = call.await;
                        let _ = this.update(cx, |this, cx| {
                            let Some(card) = card.upgrade() else {
                                return;
                            };
                            let current = this
                                .chat_sharing
                                .as_ref()
                                .is_some_and(|current| current.entity_id() == card.entity_id());
                            if current {
                                card.update(cx, |card, cx| card.receive(id, result, cx));
                            }
                        });
                    })
                    .detach();
                },
            ));
            self.chat_sharing = Some(card);
        }
        let local = self.chat(cx).front.cloud().is_none().then(|| {
            let source = self.chat_surface.read(cx).source();
            let chat = source.read(cx).selected_chat_row()?;
            Some(Subject::Local(LocalChat {
                chat: chat.id.clone(),
                device: chat.device_id.clone(),
            }))
        });
        let subject = {
            let state = self.state.read(cx);
            match (state.cloud_user_id(), state.cloud_organization_id()) {
                (Some(account), Some(organization)) => {
                    if let Some(conversation) = self.chat(cx).front.cloud() {
                        let target = &conversation.read(cx).target;
                        if target.subject == account
                            && target.organization.as_deref() == Some(organization)
                        {
                            Subject::Cloud(Target {
                                account: account.to_owned(),
                                organization: organization.to_owned(),
                                workspace_id: target.workspace.clone(),
                                chat_id: target.initial_session.clone(),
                            })
                        } else {
                            Subject::Hidden
                        }
                    } else {
                        local.flatten().unwrap_or_default()
                    }
                }
                // A link belongs to the person, so it needs no team.
                (Some(_), None) => local.flatten().unwrap_or_default(),
                _ => Subject::Hidden,
            }
        };
        if let Some(card) = &self.chat_sharing {
            card.update(cx, |card, cx| card.set_subject(subject, cx));
        }
    }
    /// The setup page (Cloud overview: connect GitHub, then choose a plan)
    /// stays open for a team workspace that has no plan yet, even though
    /// the Cloud computer pages are otherwise for subscribers only.
    pub(super) fn workspace_setup_reachable(
        &self,
        section: SettingsSection,
        access: CloudAccess,
    ) -> bool {
        section == SettingsSection::Cloud
            && self.foreground_organization.is_some()
            && access.signed_in()
            && section.offered_by_build()
    }
}
