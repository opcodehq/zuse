//! Foreground workspace identity and switching use the same scoped host protocol.
use super::*;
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
                    let Some(engine) = crate::computers::local_engine(cx) else {
                        emitting_card.update(cx, |card, cx| {
                            card.receive(request.id, Err("Workspace is reconnecting.".into()), cx)
                        });
                        return;
                    };
                    // A reply that never comes must not keep the card alive.
                    let card = emitting_card.downgrade();
                    let id = request.id;
                    let method = request.method;
                    let params = request.params.clone();
                    cx.spawn(async move |this, cx| {
                        let started = std::time::Instant::now();
                        let result = engine
                            .client()
                            .call(method, params)
                            .await
                            .map_err(|error| error.to_string());
                        if method == methods::SELECT_ORG {
                            tracing::info!(
                                ms = started.elapsed().as_millis() as u64,
                                ok = result.is_ok(),
                                "workspace switch: selection replied"
                            );
                        }
                        let _ = this.update(cx, |this, cx| {
                            if let Some(card) = card.upgrade() {
                                this.receive_workspace_identity_reply(
                                    &card, id, method, result, cx,
                                );
                            }
                        });
                    })
                    .detach();
                },
            ));
            self.sidebar_controls.update(cx, |controls, cx| {
                controls.set_workspace_switcher(Some(card.clone()), cx)
            });
            self.workspace_card = Some(card);
        }
        // Workspace identity is this computer's account. Another computer's
        // surface shows the same card and never changes the app-wide viewer.
        let home = crate::computers::this_computer_state(cx).unwrap_or_else(|| self.state.clone());
        let owner = {
            let state = home.read(cx);
            state
                .engine()
                .and_then(|_| state.cloud_user_id())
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
            card.update(cx, |card, cx| {
                card.set_account_name(account_name, cx);
                card.set_owner(owner, cx)
            });
        }
        self.ensure_chat_sharing(window, cx);
    }
    /// The conversation header's Share control follows the displayed chat.
    fn ensure_chat_sharing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use zuse_viewport::chat_sharing::{ChatSharing, Request, Subject, Target};
        if self.chat_sharing.is_none() {
            let card = cx.new(|cx| ChatSharing::new(window, cx));
            self.chat_sharing_events = Some(cx.subscribe(
                &card,
                |_, emitting_card, request: &Request, cx| {
                    let Some(engine) = crate::computers::local_engine(cx) else {
                        emitting_card.update(cx, |card, cx| {
                            card.receive(request.id, Err("Workspace is reconnecting.".into()), cx)
                        });
                        return;
                    };
                    let card = emitting_card.downgrade();
                    let id = request.id;
                    let method = request.method;
                    let params = request.params.clone();
                    cx.spawn(async move |this, cx| {
                        let result = engine
                            .client()
                            .call(method, params)
                            .await
                            .map_err(|error| error.to_string());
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
                    } else if state.selected_chat_row().is_some() {
                        Subject::Local
                    } else {
                        Subject::Hidden
                    }
                }
                _ => Subject::Hidden,
            }
        };
        if let Some(card) = &self.chat_sharing {
            card.update(cx, |card, cx| card.set_subject(subject, cx));
        }
    }
    pub(super) fn receive_workspace_identity_reply(
        &mut self,
        emitting_card: &Entity<zuse_viewport::workspace_team::TeamCard>,
        id: u64,
        method: &str,
        result: Result<serde_json::Value, String>,
        cx: &mut Context<Self>,
    ) {
        if !self
            .workspace_card
            .as_ref()
            .is_some_and(|current| current.entity_id() == emitting_card.entity_id())
        {
            return;
        }
        if method == methods::SELECT_ORG
            && result.as_ref().is_ok_and(|value| {
                value["profileChanged"] == true || value["restartRequired"] == true
            })
        {
            self.state.update(cx, |state, cx| {
                state.workspace_switch_requested = true;
                cx.notify();
            });
        }
        emitting_card.update(cx, |card, cx| card.receive(id, result, cx));
        cx.notify();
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
