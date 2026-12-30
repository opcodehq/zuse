//! A cloud chat's tab strip and the cloud new-chat canvas.
//!
//! The strip belongs to one cloud chat (one computer) and lists only its open
//! conversations, as a local thread's strip lists its own: plus adds a
//! conversation on the same computer. A new chat (New thread, the sidebar's
//! new-chat entries) is a standalone canvas without a strip, whose send
//! creates a new cloud chat on a new computer. A canvas whose chat is still
//! being created is set aside when the user moves on: the chat keeps being
//! created, keeps its sidebar row and reopens from it. An unsent canvas
//! stays as it was left (text, files, destination and choices) until it is
//! sent: New thread comes back to it from any chat or page.
use super::cloud_conversation::CloudConversation;
use super::*;

struct CloudDraft {
    key: String,
    project: Option<serde_json::Value>,
    choice: Option<crate::pickers::CloudCanvasChoices>,
    device: Option<String>,
    space: Option<String>,
}
impl Default for CloudDraft {
    fn default() -> Self {
        Self {
            key: format!("cloud-canvas:{}", uuid::Uuid::new_v4()),
            project: None,
            choice: None,
            device: None,
            space: None,
        }
    }
}
#[derive(Default)]
pub(super) struct CloudTabs {
    /// Open cloud conversations, each listed in its own chat's strip. A chat
    /// left with a single tab is forgotten once another chat opens (its row
    /// opens it again as it was); one with tabs added keeps them.
    views: Vec<Entity<CloudConversation>>,
    scope: Option<(String, Option<String>)>,
    /// The tab each retained chat last had in front.
    last_selected: super::conversation_strip::LastSelected,
    /// The cloud new-chat canvas, in front when no chat is.
    canvas: Option<CloudDraft>,
    /// Canvases whose new chat is still being created, set aside.
    launches: Vec<CloudDraft>,
    /// The unsent canvas, set aside while a set-aside launch is in front;
    /// New thread brings it back.
    parked: Option<CloudDraft>,
    /// Where the new-chat canvas was headed when the user last left it.
    left_on: Option<CanvasDestination>,
}
/// A new-chat canvas's destination: a local project or a Cloud repository.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum CanvasDestination {
    Local,
    Cloud(serde_json::Value),
}
impl CloudTabs {
    pub(super) fn retained(
        &self,
        target: &crate::state::CloudTarget,
        cx: &App,
    ) -> Option<Entity<CloudConversation>> {
        self.views
            .iter()
            .find(|view| view.read(cx).target.same_conversation(target))
            .cloned()
    }
    /// The tab reopening `workspace`'s chat returns to.
    pub(super) fn reopen_tab(
        &self,
        workspace: &str,
        cx: &App,
    ) -> Option<Entity<CloudConversation>> {
        let open = self.chat_sessions(workspace, cx);
        let policy = super::conversation_strip::Owner::Computer(workspace.to_owned()).policy();
        let session = self.last_selected.reopen(policy, workspace, &open)?;
        self.view(workspace, &session, cx)
    }
    pub(super) fn conversations(&self) -> &[Entity<CloudConversation>] {
        &self.views
    }
    pub(super) fn composer_for_session(&self, key: &str, cx: &App) -> Option<Entity<Composer>> {
        self.views.iter().find_map(|view| {
            let view = view.read(cx);
            (view.target.initial_session == key).then(|| view.composer.clone())
        })
    }
    fn foreign_scope(&self, scope: Option<&(String, Option<String>)>, cx: &App) -> bool {
        self.views.iter().any(|view| {
            let t = &view.read(cx).target;
            scope != Some(&(t.subject.clone(), t.organization.clone()))
        })
    }
    /// `workspace`'s open conversations, in tab order.
    fn chat_sessions(&self, workspace: &str, cx: &App) -> Vec<String> {
        self.views
            .iter()
            .map(|view| &view.read(cx).target)
            .filter(|target| target.workspace == workspace)
            .map(|target| target.initial_session.clone())
            .collect()
    }
    pub(super) fn view(
        &self,
        workspace: &str,
        session: &str,
        cx: &App,
    ) -> Option<Entity<CloudConversation>> {
        self.views
            .iter()
            .find(|view| {
                let target = &view.read(cx).target;
                target.workspace == workspace && target.initial_session == session
            })
            .cloned()
    }
    /// Forget every conversation on a computer `gone` names (its Intern or
    /// computer deleted, its chat archived), tabs and remembered tab alike.
    pub(super) fn forget_where(&mut self, gone: impl Fn(&str, &App) -> bool, cx: &App) {
        self.views
            .retain(|view| !gone(&view.read(cx).target.workspace, cx));
        self.last_selected.retain(|workspace| !gone(workspace, cx));
    }
    /// Another chat is opening: forget the chats left with a single tab.
    pub(super) fn forget_single_tab_chats(&mut self, opening: &str, cx: &App) {
        let mut counts = std::collections::HashMap::<String, usize>::new();
        for view in &self.views {
            *counts
                .entry(view.read(cx).target.workspace.clone())
                .or_default() += 1;
        }
        let keep = |workspace: &str| {
            workspace == opening || counts.get(workspace).copied().unwrap_or_default() > 1
        };
        self.views
            .retain(|view| keep(&view.read(cx).target.workspace));
        self.last_selected.retain(keep);
    }
}
impl ChatSurface {
    pub(super) fn cloud_tab_navigation_ready(&mut self, cx: &mut Context<Self>) -> bool {
        self.chat.composer().update(cx, |composer, cx| {
            composer.cloud_canvas_navigation_ready(cx)
        })
    }

    fn stash_cloud_canvas(&mut self, cx: &mut Context<Self>) {
        if self.chat.cloud_tabs.canvas.is_none() || !self.canvas_in_front(cx) {
            return;
        }
        let composer = self.chat.composer().clone();
        let canvas_key = composer.update(cx, |composer, cx| composer.ensure_cloud_canvas_key(cx));
        if let Some(draft) = self.chat.cloud_tabs.canvas.as_mut() {
            let state = self.local_state.read(cx);
            draft.project = state.cloud_project.clone();
            draft.device = state.selected_device.clone();
            draft.space = state.selected_space.clone();
            let cloud = state.cloud_project.is_some();
            let composer = composer.read(cx);
            draft.key = canvas_key;
            // On Local the pickers hold local choices; its Cloud ones stay.
            if cloud {
                draft.choice = Some(composer.pickers().read(cx).cloud_canvas_choices(cx));
            }
        }
    }

    pub(super) fn track_current_cloud_canvas(&mut self, cx: &mut Context<Self>) {
        if !self.canvas_in_front(cx) {
            return;
        }
        self.chat.cloud_tabs.left_on =
            Some(match self.local_state.read(cx).cloud_project.clone() {
                Some(project) => CanvasDestination::Cloud(project),
                None => CanvasDestination::Local,
            });
        // A canvas switched to Local keeps its key; it notes that too.
        if self.local_state.read(cx).cloud_project.is_none()
            && self.chat.cloud_tabs.canvas.is_none()
        {
            return;
        }
        let scope = {
            let state = self.local_state.read(cx);
            state.cloud_user_id().map(|id| {
                (
                    id.to_owned(),
                    state.cloud_organization_id().map(str::to_owned),
                )
            })
        };
        if scope.is_none() {
            return;
        }
        if self.chat.cloud_tabs.canvas.is_none() {
            self.chat.cloud_tabs.canvas = Some(CloudDraft::default());
        }
        self.chat.cloud_tabs.scope = scope;
        self.stash_cloud_canvas(cx);
    }

    pub(super) fn retains_cloud_canvas(&self, key: &str) -> bool {
        self.chat
            .cloud_tabs
            .canvas
            .iter()
            .chain(&self.chat.cloud_tabs.launches)
            .chain(&self.chat.cloud_tabs.parked)
            .any(|draft| draft.key == key)
    }

    /// The key the unsent new-chat canvas drafts under: its cloud canvas
    /// (in front or parked), or the local `""` draft.
    pub(super) fn unsent_canvas_key(&self, cx: &App) -> String {
        let composer = self.chat.composer().read(cx);
        self.chat
            .cloud_tabs
            .canvas
            .iter()
            .chain(&self.chat.cloud_tabs.parked)
            .find(|draft| !composer.has_cloud_launch(&draft.key))
            .map(|draft| draft.key.clone())
            .unwrap_or_default()
    }

    /// Where New thread goes back to: the destination the new-chat canvas
    /// was left on, while it still holds an unsent draft. Read once.
    pub(super) fn take_unsent_canvas_destination(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<CanvasDestination> {
        let key = self.unsent_canvas_key(cx);
        let destination = match self.chat.cloud_tabs.parked.as_ref() {
            // The unsent draft is the parked one: it has its own destination.
            Some(parked) if parked.key == key => {
                self.chat.cloud_tabs.left_on = None;
                match parked.project.clone() {
                    Some(project) => CanvasDestination::Cloud(project),
                    None => CanvasDestination::Local,
                }
            }
            _ => {
                // Leaving from the canvas itself (or a page over it) notes it now.
                self.track_current_cloud_canvas(cx);
                self.chat.cloud_tabs.left_on.take()?
            }
        };
        self.chat
            .composer()
            .read(cx)
            .key_has_draft(&key, cx)
            .then_some(destination)
    }

    /// The canvas makes way for another: a chat it is still creating goes on
    /// in the background (its sidebar row reopens it); an unsent draft is
    /// parked for New thread to bring back.
    fn set_cloud_canvas_aside(&mut self, cx: &mut Context<Self>) {
        // Only the choices are read here: the new canvas's project, device
        // and space may already be in the state.
        let choice = self.canvas_in_front(cx).then(|| {
            self.chat
                .composer()
                .read(cx)
                .pickers()
                .read(cx)
                .cloud_canvas_choices(cx)
        });
        let Some(mut draft) = self.chat.cloud_tabs.canvas.take() else {
            return;
        };
        if choice.is_some() {
            draft.choice = choice;
        }
        if self.chat.composer().read(cx).has_cloud_launch(&draft.key) {
            self.chat.cloud_tabs.launches.push(draft);
        } else if let Some(old) = self.chat.cloud_tabs.parked.replace(draft) {
            self.chat.composer().update(cx, |composer, cx| {
                composer.discard_cloud_canvas_keys(&[old.key], cx)
            });
        }
    }

    /// The new-chat canvas: the unsent one as it was left, or a fresh one
    /// once the last was sent. With Cloud as its destination, its send
    /// creates a new cloud chat on a new computer.
    pub(super) fn initialize_new_cloud_canvas(&mut self, cx: &mut Context<Self>) {
        // A canvas still creating its chat goes aside; an unsent one stays.
        let launching = self
            .chat
            .cloud_tabs
            .canvas
            .as_ref()
            .is_some_and(|draft| self.chat.composer().read(cx).has_cloud_launch(&draft.key));
        if launching {
            self.set_cloud_canvas_aside(cx);
        }
        if self.chat.cloud_tabs.canvas.is_none()
            && let Some(parked) = self.chat.cloud_tabs.parked.take()
        {
            // A launch reopened meanwhile set its own project and device.
            let (device, space) = (parked.device.clone(), parked.space.clone());
            self.local_state.update(cx, |state, cx| {
                if let Some(device) = device {
                    state.select_device(device, cx);
                }
                state.select_space(space, cx);
            });
            self.chat.cloud_tabs.canvas = Some(parked);
        }
        let state = self.local_state.read(cx);
        let Some(project) = state.cloud_project.clone() else {
            // Local: an unsent canvas keeps its key (and draft) while Local.
            let key = self
                .chat
                .cloud_tabs
                .canvas
                .as_ref()
                .map(|draft| draft.key.clone());
            self.chat
                .composer()
                .update(cx, |composer, cx| composer.set_cloud_canvas_key(key, cx));
            return;
        };
        let scope = state.cloud_user_id().map(|id| {
            (
                id.to_owned(),
                state.cloud_organization_id().map(str::to_owned),
            )
        });
        let device = state.selected_device.clone();
        let space = state.selected_space.clone();
        self.chat.cloud_tabs.scope = scope;
        let (key, choice) = match self.chat.cloud_tabs.canvas.as_mut() {
            Some(draft) => {
                // Its choices apply while it stays on the same repository.
                let same = draft.project.as_ref().is_some_and(|left| {
                    left["projectId"] == project["projectId"]
                        && left["accountId"] == project["accountId"]
                });
                let choice = draft.choice.clone().filter(|_| same);
                draft.project = Some(project.clone());
                draft.device = device;
                draft.space = space;
                (draft.key.clone(), choice)
            }
            None => {
                // A local draft typed on this canvas moves with it to Cloud.
                let key = if self.chat.composer().read(cx).cloud_canvas_key().is_none() {
                    self.chat
                        .composer()
                        .update(cx, |composer, cx| composer.adopt_new_chat_draft(cx))
                } else {
                    CloudDraft::default().key
                };
                self.chat.cloud_tabs.canvas = Some(CloudDraft {
                    key: key.clone(),
                    project: Some(project.clone()),
                    device,
                    space,
                    choice: None,
                });
                (key, None)
            }
        };
        self.chat.composer().update(cx, |composer, cx| {
            composer.set_cloud_canvas_key(Some(key), cx);
            composer.pickers().update(cx, |pickers, cx| match choice {
                Some(choice) => pickers.restore_cloud_canvas(Some(project), Some(choice), cx),
                None => pickers.start_cloud_canvas(Some(project), cx),
            });
        });
    }

    pub(super) fn sync_cloud_tab_scope(&mut self, cx: &mut Context<Self>) {
        let current = {
            let state = self.local_state.read(cx);
            state.cloud_user_id().map(|id| {
                (
                    id.to_owned(),
                    state.cloud_organization_id().map(str::to_owned),
                )
            })
        };
        let foreign = self
            .chat
            .cloud_tabs
            .scope
            .as_ref()
            .is_some_and(|scope| Some(scope) != current.as_ref())
            || self.chat.cloud_tabs.foreign_scope(current.as_ref(), cx)
            || self.chat.front.cloud().is_some_and(|view| {
                let target = &view.read(cx).target;
                current.as_ref() != Some(&(target.subject.clone(), target.organization.clone()))
            });
        if foreign {
            let keys = self
                .chat
                .cloud_tabs
                .canvas
                .iter()
                .chain(&self.chat.cloud_tabs.launches)
                .chain(&self.chat.cloud_tabs.parked)
                .map(|draft| draft.key.clone())
                .collect::<Vec<_>>();
            self.drop_cloud_front();
            self.chat.cloud_tabs = CloudTabs::default();
            self.chat.cloud_activity.clear();
            self.chat
                .composer()
                .update(cx, |composer, cx| composer.revoke_cloud_canvases(&keys, cx));
            self.local_state.update(cx, |state, cx| {
                state.cloud_project = None;
                cx.notify();
            });
            cx.notify();
        }
    }

    /// Plus. In a cloud chat it opens another conversation on the same
    /// computer (its checkout, branch and files), as plus does in a local
    /// thread; it never starts another computer. Elsewhere it is New chat.
    pub(super) fn open_new_conversation_tab(&mut self, cx: &mut Context<Self>) {
        self.sync_cloud_tab_scope(cx);
        if !self.cloud_tab_navigation_ready(cx) {
            return;
        }
        if let Some(view) = self.chat.front.cloud().cloned() {
            self.add_cloud_conversation(view, cx);
            return;
        }
        self.open_new_session(None, cx);
    }

    /// `view` is opening in front: it joins its own chat's strip, and a chat
    /// opened before with a single tab is forgotten.
    pub(super) fn retain_cloud_tab(
        &mut self,
        view: &Entity<CloudConversation>,
        cx: &mut Context<Self>,
    ) {
        self.stash_cloud_canvas(cx);
        let target = view.read(cx).target.clone();
        self.chat.cloud_tabs.scope = Some((target.subject.clone(), target.organization.clone()));
        self.chat
            .cloud_tabs
            .forget_single_tab_chats(&target.workspace, cx);
        if self.chat.cloud_tabs.retained(&target, cx).is_none() {
            self.chat.cloud_tabs.views.push(view.clone());
        }
        self.chat
            .cloud_tabs
            .last_selected
            .remember(&target.workspace, &target.initial_session);
    }

    /// Open a new conversation on `origin`'s computer as the active tab at
    /// once, from local state: it is the same running computer, so nothing
    /// is provisioned. The server records the conversation in the background
    /// (no computer wake, a few tens of milliseconds); the computer installs
    /// it in the same thread on its first message, which wakes a sleeping
    /// computer like any send.
    fn add_cloud_conversation(
        &mut self,
        origin: Entity<CloudConversation>,
        cx: &mut Context<Self>,
    ) {
        let opened_at = std::time::Instant::now();
        let (target, thread, template) = {
            let view = origin.read(cx);
            (
                view.target.clone(),
                view.thread_id(),
                view.template_chat(cx),
            )
        };
        let Some(thread) = thread else {
            let composer = origin.read(cx).composer.clone();
            composer.update(cx, |composer, cx| {
                composer.show_error(
                    "This cloud chat is still opening. Try again in a moment.",
                    cx,
                )
            });
            return;
        };
        let session = uuid::Uuid::new_v4().to_string();
        let mut chat = template.clone();
        if !chat.is_object() {
            chat = serde_json::json!({});
        }
        chat["id"] = serde_json::json!(session);
        chat["threadId"] = serde_json::json!(thread);
        chat["deviceId"] = serde_json::json!(format!("cloud:{}", target.workspace));
        chat["cwd"] = serde_json::json!(".");
        chat["archived"] = serde_json::json!(false);
        chat["createdAt"] = serde_json::json!(chrono::Utc::now());
        for key in [
            "title",
            "lastMessagePreview",
            "lastMessageAt",
            "harnessSessionId",
            "harnessSessionCwd",
            "parentChatId",
            "lastSeenAt",
        ] {
            chat[key] = serde_json::Value::Null;
        }
        let Ok(chat) = serde_json::from_value::<zuse_protocol::Chat>(chat) else {
            return;
        };
        origin.update(cx, |view, _| view.remember_conversation(chat.clone()));
        self.open_cloud_conversation_tab(&origin, session.clone(), true, cx);
        let mut opened = target.clone();
        opened.initial_session = session.clone();
        let Some(view) = self.chat.cloud_tabs.retained(&opened, cx) else {
            return;
        };
        tracing::info!(workspace = %target.workspace, ms = opened_at.elapsed().as_millis() as u64,
            "Cloud conversation tab ready");
        // One logical command for every attempt: a retry after a lost reply
        // replays the same conversation and never records a second one.
        let request = serde_json::json!({
            "workspaceId": target.workspace,
            "expectedAccountId": target.subject,
            "expectedOrganizationId": target.organization,
            "logicalCommandId": uuid::Uuid::new_v4().to_string(),
            "requestId": 0,
            "method": methods::CREATE_THREAD_SESSION,
            "params": {"chatId": session, "threadId": thread, "templateChat": template},
        });
        view.update(cx, |view, cx| view.start_registering(chat, request, cx));
    }

    /// Open `session`, a conversation on `origin`'s computer, in a tab of its
    /// own (or its existing tab), in front when `focus`.
    pub(super) fn open_cloud_conversation_tab(
        &mut self,
        origin: &Entity<CloudConversation>,
        session: String,
        focus: bool,
        cx: &mut Context<Self>,
    ) {
        let (mut target, row) = {
            let view = origin.read(cx);
            (view.target.clone(), view.sibling_row(&session, cx))
        };
        target.initial_session = session;
        let view = match self.chat.cloud_tabs.retained(&target, cx) {
            Some(view) => view,
            None => {
                // One still working in the background comes back as is.
                let view = match self.background_cloud_conversation(&target, cx) {
                    Some(view) => view,
                    None => {
                        self.new_cloud_conversation_view(target, row, serde_json::Value::Null, cx)
                    }
                };
                self.chat.cloud_tabs.views.push(view.clone());
                view
            }
        };
        if focus {
            self.select_cloud_view(view, cx);
        }
        cx.notify();
    }

    /// Bring a retained cloud conversation to the front.
    pub(super) fn select_cloud_view(
        &mut self,
        view: Entity<CloudConversation>,
        cx: &mut Context<Self>,
    ) {
        self.sync_cloud_tab_scope(cx);
        if !self.chat.cloud_tabs.views.contains(&view) || !self.cloud_tab_navigation_ready(cx) {
            return;
        }
        {
            let target = &view.read(cx).target;
            let state = self.local_state.read(cx);
            if state.cloud_user_id() != Some(target.subject.as_str())
                || state.cloud_organization_id() != target.organization.as_deref()
            {
                return;
            }
        }
        self.stash_cloud_canvas(cx);
        let target = &view.read(cx).target;
        self.chat
            .cloud_tabs
            .last_selected
            .remember(&target.workspace, &target.initial_session);
        self.show_front(super::front_conversation::Front::Cloud(view), cx);
        self.set_route(Route::Chat, cx);
        self.focus_composer(cx);
        cx.notify();
    }

    /// Bring back the new-chat canvas whose chat is being created under
    /// `key`, standing alone: the canvas in front (if another) makes way.
    pub(super) fn select_cloud_launch(&mut self, key: &str, cx: &mut Context<Self>) {
        self.sync_cloud_tab_scope(cx);
        let is_canvas = self
            .chat
            .cloud_tabs
            .canvas
            .as_ref()
            .is_some_and(|draft| draft.key == key);
        let set_aside = self
            .chat
            .cloud_tabs
            .launches
            .iter()
            .position(|draft| draft.key == key);
        if !is_canvas && set_aside.is_none() {
            return;
        }
        if is_canvas && matches!(self.chrome.route, Route::Chat) && self.canvas_in_front(cx) {
            return;
        }
        if !self.cloud_tab_navigation_ready(cx) {
            return;
        }
        if let Some(position) = set_aside {
            let draft = self.chat.cloud_tabs.launches.remove(position);
            self.set_cloud_canvas_aside(cx);
            self.chat.cloud_tabs.canvas = Some(draft);
        }
        let Some(draft) = self.chat.cloud_tabs.canvas.as_ref() else {
            return;
        };
        let project = draft.project.clone();
        let choice = draft.choice.clone();
        let key = draft.key.clone();
        let device = draft.device.clone();
        let space = draft.space.clone();
        self.show_front(super::front_conversation::Front::Launch, cx);
        self.local_state.update(cx, |state, cx| {
            state.cloud_project = project.clone();
            if let Some(device) = device {
                state.select_device(device, cx);
            }
            state.select_space(space, cx);
        });
        self.chat.composer().update(cx, |composer, cx| {
            composer.set_cloud_canvas_key(Some(key), cx);
            composer
                .pickers()
                .update(cx, |p, cx| p.restore_cloud_canvas(project, choice, cx));
            // Its pending chat creation locks its choices again.
            composer.refreeze_cloud_launch(cx);
        });
        self.set_route(Route::Chat, cx);
        self.focus_composer(cx);
        cx.notify();
    }

    /// The server admitted the chat drafted under `key`. Its canvas becomes
    /// the conversation when the user is on it; otherwise the sidebar lists
    /// the chat, without taking the user away from where they are.
    pub(super) fn open_admitted_cloud_chat(
        &mut self,
        key: &str,
        target: crate::state::CloudTarget,
        row: serde_json::Value,
        launch: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        self.chat
            .cloud_tabs
            .launches
            .retain(|draft| draft.key != key);
        let is_canvas = self
            .chat
            .cloud_tabs
            .canvas
            .as_ref()
            .is_some_and(|draft| draft.key == key);
        let in_front = self.canvas_in_front(cx) && self.chat.composer().read(cx).current_key == key;
        if is_canvas {
            // The chat replaces its canvas; its key stays for the composer.
            self.chat.cloud_tabs.canvas = None;
        }
        if !in_front {
            return;
        }
        if matches!(self.chrome.route, Route::Chat) {
            self.open_cloud_conversation(target, row, launch, cx);
            return;
        }
        // The user is elsewhere (Settings, say): the chat takes its canvas's
        // place behind, without bringing them back.
        let view = self.new_cloud_conversation_view(target, row, launch, cx);
        self.retain_cloud_tab(&view, cx);
        self.show_front(super::front_conversation::Front::Cloud(view), cx);
        cx.notify();
    }

    /// The cloud computer adapter: the strip of `front`'s computer, its
    /// open conversations in tab order.
    pub(super) fn computer_strip(
        &self,
        front: &Entity<CloudConversation>,
        cx: &App,
    ) -> Option<super::conversation_strip::FrontStrip> {
        use super::conversation_strip::{FrontStrip, Owner, Strip};
        let view = front.read(cx);
        let workspace = view.target.workspace.clone();
        let order = self.chat.cloud_tabs.chat_sessions(&workspace, cx);
        if order.is_empty() {
            return None;
        }
        let owner = Owner::Computer(workspace);
        let strip = Strip::new(
            order,
            |_| true,
            &view.target.initial_session,
            owner.policy(),
        );
        Some(FrontStrip { owner, strip })
    }

    /// How `workspace`'s open tabs draw: the chat's renamed title on its
    /// first conversation, the agent, and the turn's live activity.
    pub(super) fn computer_strip_tabs(
        &self,
        workspace: &str,
        open: &[String],
        cx: &App,
    ) -> Vec<super::conversation_strip::StripTab> {
        let row = self
            .local_state
            .read(cx)
            .cloud_sidebar_workspace(workspace, cx);
        open.iter()
            .filter_map(|session| self.chat.cloud_tabs.view(workspace, session, cx))
            .map(|view| {
                let view = view.read(cx);
                let title = row
                    .filter(|row| row["initialSessionId"] == view.target.initial_session)
                    .and_then(|row| row["renamedTitle"].as_str())
                    .map(str::to_owned)
                    .unwrap_or_else(|| view.tab_title(cx));
                // Background work the turn left running wears the quieter
                // mark once no turn runs or waits on the user.
                let live = view.live_activity(cx);
                super::conversation_strip::StripTab {
                    id: view.target.initial_session.clone(),
                    title: title.into(),
                    brand: view.tab_brand(row, cx),
                    model: view
                        .tab_model(cx)
                        .or_else(|| row.and_then(|row| row["model"].as_str()).map(str::to_owned)),
                    working: live.working,
                    background: if live.awaiting_input {
                        0
                    } else {
                        live.background
                    },
                }
            })
            .collect()
    }

    pub(super) fn select_computer_tab(
        &mut self,
        workspace: &str,
        session: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(view) = self.chat.cloud_tabs.view(workspace, session, cx) {
            self.select_cloud_view(view, cx);
        }
    }

    /// The tab leaves the strip; its conversation stays on the computer.
    pub(super) fn close_computer_tab(
        &mut self,
        workspace: &str,
        session: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(view) = self.chat.cloud_tabs.view(workspace, session, cx) {
            self.chat.cloud_tabs.views.retain(|open| *open != view);
        }
    }
}

impl ChatSurface {
    /// Whether an open conversation (in front or in a tab) for `workspace`
    /// has its agent mid-turn.
    #[allow(dead_code)]
    pub(super) fn cloud_workspace_working(&self, workspace: &str, cx: &App) -> bool {
        self.cloud_open_activity(workspace, cx)
            .is_some_and(|(working, _)| working)
    }

    /// Whether a cloud chat's computer is up, for its sidebar row's cloud:
    /// an open conversation's live state, else the listed row's. A message
    /// waiting for a computer that is still starting is not "up".
    pub(super) fn cloud_row_online(&self, workspace: &str, cx: &App) -> bool {
        match self.cloud_open_activity(workspace, cx) {
            Some((_, online)) => online,
            None => self
                .local_state
                .read(cx)
                .cloud_sidebar_workspace(workspace, cx)
                .is_some_and(|row| crate::state::Lifecycle::of_row(row).online()),
        }
    }

    /// `(agent working, computer online)` as the open conversations of
    /// `workspace` (in front, in a tab, or running in the background) report
    /// it; `None` when none is open.
    pub(super) fn cloud_open_activity(&self, workspace: &str, cx: &App) -> Option<(bool, bool)> {
        // A computer can show several conversations: the app state combines
        // their reports, working when any is and online when any sees it up.
        self.local_state
            .read(cx)
            .cloud_chat_activity(workspace, cx)
            .live
            .map(|live| (live.working, live.online))
    }
}

/// The window's calls into its chat area (see `Shell::with_chat`).
impl Shell {
    pub(super) fn cloud_row_online(&self, workspace: &str, cx: &App) -> bool {
        self.chat_surface.read(cx).cloud_row_online(workspace, cx)
    }

    pub(super) fn cloud_tab_navigation_ready(&mut self, cx: &mut Context<Self>) -> bool {
        self.with_chat(cx, |chat, cx| chat.cloud_tab_navigation_ready(cx))
    }

    pub(super) fn computer_strip_tabs(
        &self,
        workspace: &str,
        open: &[String],
        cx: &App,
    ) -> Vec<super::conversation_strip::StripTab> {
        self.chat_surface
            .read(cx)
            .computer_strip_tabs(workspace, open, cx)
    }

    pub(super) fn open_new_conversation_tab(&mut self, cx: &mut Context<Self>) {
        self.with_chat(cx, |chat, cx| chat.open_new_conversation_tab(cx))
    }

    pub(super) fn select_cloud_view(
        &mut self,
        view: Entity<CloudConversation>,
        cx: &mut Context<Self>,
    ) {
        self.with_chat(cx, |chat, cx| chat.select_cloud_view(view, cx))
    }

    pub(super) fn sync_cloud_tab_scope(&mut self, cx: &mut Context<Self>) {
        self.with_chat(cx, |chat, cx| chat.sync_cloud_tab_scope(cx))
    }

    pub(super) fn track_current_cloud_canvas(&mut self, cx: &mut Context<Self>) {
        self.with_chat(cx, |chat, cx| chat.track_current_cloud_canvas(cx))
    }
}

/// The window's calls into its chat area (see `Shell::with_chat`).
impl Shell {
    #[cfg(test)]
    pub(super) fn retain_cloud_tab(
        &mut self,
        view: &Entity<CloudConversation>,
        cx: &mut Context<Self>,
    ) {
        self.with_chat(cx, |chat, cx| chat.retain_cloud_tab(view, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};
    use serde_json::{Value, json};

    struct Pending;
    #[async_trait::async_trait]
    impl zuse_rpc::RpcService for Pending {
        async fn handle(
            &self,
            method: &str,
            _: Value,
        ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
            // The sidebar's plan and usage reads never answer either: an
            // answer would land from a runtime thread the test can't order.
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
    fn draft_context() -> Value {
        let mut caps = Vec::new();
        let mut catalogs = serde_json::Map::new();
        for (id, model) in [("boxd", "boxd-model"), ("e2b", "e2b-model")] {
            caps.push(json!({"id":id,"configured":true,"managedBaseReady":true,"commandAdmissionVersion":2,"preservesDisk":true,"preservesMemory":true,"supportsSnapshots":true,"supportsDocker":false,"sizes":[{"id":"default","label":"Standard","vcpus":2,"memoryMib":2048,"diskGib":8}],"unavailableReason":null}));
            catalogs.insert(id.into(),json!({"providers":[{"id":"codex","name":"Codex","defaultModel":model,"models":[{"id":model,"label":model}]}]}));
        }
        json!({"accountId":"owner","ownerId":"owner","organizationId":null,"commandAdmissionVersion":2,"computerCapabilities":{"providers":caps},"providerAgentCatalogs":catalogs})
    }
    fn draft_shell(cx: &mut TestAppContext, dir: &std::path::Path) -> gpui::WindowHandle<Shell> {
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
        });
        cx.add_window(|_,cx| {
            let state=cx.new(|cx| {let mut state=AppState::new();state.apply_cloud_account(json!({"user":{"id":"owner"},"orgId":null}));state.apply_cloud_sidebar_catalog(&json!({"accountId":"owner","organizationId":null,"ownerId":"owner","projects":[{"projectId":"p","accountId":"owner","providerId":"boxd","repositoryIdentity":"github.com/owner/p"},{"projectId":"q","accountId":"owner","providerId":"e2b","repositoryIdentity":"github.com/owner/q"}]}),&json!({"accountId":"owner","organizationId":null,"workspaces":[]}), cx);state});
            Shell::new(state,EngineBootConfig{target:None,data_dir:dir.into(),ipc_port:0,edge_url:"http://127.0.0.1:1".into(),edge_token:None,org_id:None,workos_client_id:None,default_harness:zuse_protocol::HarnessId::Mock},cx)
        })
    }
    #[gpui::test]
    fn canvas_plus_keeps_the_unsent_new_chat_and_scope_change_clears_its_draft(
        cx: &mut TestAppContext,
    ) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let dir = tempfile::tempdir().unwrap();
        let window = draft_shell(cx, dir.path());
        // Root actions the chat area asks for run once this update ends.
        window
            .update(cx, |shell, _, cx| shell.open_new_session(None, cx))
            .unwrap();
        window
            .update(cx, |shell, _, cx| {
                shell.chat(cx).composer().clone().update(cx, |c, cx| {
                    c.pickers().update(cx, |p, cx| {
                        p.seed_cloud_creation_for_test(
                            draft_context(),
                            json!({"projectId":"p","accountId":"owner","providerId":"boxd"}),
                            cx,
                        )
                    });
                    c.pickers().update(cx, |p, cx| {
                        p.seed_cloud_source_for_test(
                            zuse_protocol::creation_source::Resolution::CloudRef {
                                label: "First ref".into(),
                                base_ref: "refs/heads/first".into(),
                                branch: None,
                            },
                            cx,
                        )
                    });
                    c.input
                        .update(cx, |input, cx| input.set_text("First unsent draft", cx));
                    c.drafts.insert_files(
                        &c.current_key,
                        vec![crate::attachments::StagedAttachment::from_file(
                            "first.txt",
                            b"first".to_vec(),
                        )],
                    );
                    c.drafts
                        .insert_captures(&c.current_key, vec![crate::appshots::tests::shot()]);
                });
            })
            .unwrap();
        let first_key = window
            .update(cx, |shell, _, cx| {
                let first_key = shell.chat(cx).composer().read(cx).current_key.clone();
                shell.open_new_conversation_tab(cx);
                first_key
            })
            .unwrap();
        window
            .update(cx, |shell, _, cx| {
                let second_key = shell.chat(cx).composer().read(cx).current_key.clone();
                assert_eq!(first_key, second_key, "plus on the canvas keeps its draft");
                assert_eq!(
                    shell.chat(cx).composer().read(cx).input.read(cx).text(),
                    "First unsent draft"
                );
                shell.chat(cx).composer().clone().update(cx, |c, cx| {
                    c.pickers().update(cx, |p, cx| {
                        p.seed_cloud_creation_for_test(
                            draft_context(),
                            json!({"projectId":"q","accountId":"owner","providerId":"e2b"}),
                            cx,
                        )
                    });
                    c.pickers().update(cx, |p, cx| {
                        p.seed_cloud_source_for_test(
                            zuse_protocol::creation_source::Resolution::CloudRef {
                                label: "Second ref".into(),
                                base_ref: "refs/heads/second".into(),
                                branch: None,
                            },
                            cx,
                        )
                    });
                    c.input
                        .update(cx, |input, cx| input.set_text("Second unsent draft", cx));
                    c.drafts.insert_files(
                        &c.current_key,
                        vec![crate::attachments::StagedAttachment::from_file(
                            "second.txt",
                            b"second".to_vec(),
                        )],
                    );
                });
                assert!(
                    shell.chat(cx).cloud_tabs.views.is_empty()
                        && shell.render_conversation_strip(cx).is_none(),
                    "plus on the new-chat canvas starts another new chat, never a tab"
                );
                shell.chat(cx).composer().clone().update(cx, |c, cx| {
                    c.pickers().update(cx, |p, cx| {
                        p.seed_cloud_source_for_test(
                            zuse_protocol::creation_source::Resolution::Issue {
                                number: 23,
                                title: "Issue in second draft".into(),
                                attachment_path: "issue.md".into(),
                                markdown: "Scoped issue body".into(),
                                upload_id: None,
                            },
                            cx,
                        )
                    })
                });
                shell.state.update(cx, |state, _| {
                    state.apply_cloud_account(json!({"user":{"id":"other"},"orgId":null}));
                });
                shell.sync_cloud_tab_scope(cx);
                let c = shell.chat(cx).composer().read(cx);
                assert!(c.input.read(cx).text().is_empty());
                assert!(c.drafts.stages_nothing());
                assert!(
                    c.pickers().read(cx).source_issue(cx).is_none(),
                    "scope change drops retained issue content synchronously"
                );
                assert!(shell.chat(cx).cloud_tabs.views.is_empty());
                assert!(!shell.chat(cx).front.listening());
                assert!(shell.chat(cx).front.cloud().is_none());
            })
            .unwrap();
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
    }
    fn local_chat_row(id: &str) -> zuse_protocol::Chat {
        serde_json::from_value(json!({
            "id": id, "title": "Local chat", "deviceId": "local-device", "archived": false,
            "createdAt": "2026-11-24T00:00:00Z",
        }))
        .unwrap()
    }
    /// UI fault of 2026-12-24: the app started in a cloud Intern, and the
    /// first New thread opened this computer's latest chat, which the start
    /// had never landed on. What was typed next went there.
    #[gpui::test]
    fn the_first_new_thread_after_a_start_in_a_cloud_chat_is_empty(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let dir = tempfile::tempdir().unwrap();
        for cloud in [true, false] {
            let window = draft_shell(cx, dir.path());
            let controller = crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(
                std::sync::Arc::new(Pending),
            ));
            let mut step = |f: &mut dyn FnMut(&mut Shell, &mut Context<Shell>)| {
                window.update(cx, |shell, _, cx| f(shell, cx)).unwrap();
                cx.run_until_parked();
            };
            step(&mut |shell, cx| {
                if cloud {
                    shell.open_cloud_conversation(
                        crate::state::CloudTarget {
                            controller: controller.clone().into(),
                            subject: "owner".into(),
                            organization: None,
                            workspace: "intern".into(),
                            initial_session: "intern-session".into(),
                        },
                        json!({"workspaceId":"intern","projectId":"p"}),
                        json!({}),
                        cx,
                    );
                }
            });
            step(&mut |shell, cx| {
                shell.state.update(cx, |state, cx| {
                    state.apply_chats(vec![local_chat_row("local-a")]);
                    state.chats_synced = true;
                    cx.notify();
                });
            });
            step(&mut |shell, cx| {
                let landed = shell.state.read(cx).selected_chat.clone();
                assert_eq!(landed.as_deref(), (!cloud).then_some("local-a"));
                shell.open_new_session(None, cx);
            });
            step(&mut |shell, cx| {
                shell.state.update(cx, |_, cx| cx.notify());
            });
            step(&mut |shell, cx| {
                assert_eq!(shell.state.read(cx).selected_chat, None, "cloud: {cloud}");
            });
            window
                .update(cx, |_, window, _| window.remove_window())
                .unwrap();
        }
    }
    /// A new chat headed Local comes back Local with its text, though New
    /// thread would otherwise start on Cloud here.
    #[gpui::test]
    fn new_thread_brings_back_the_unsent_local_new_chat(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let dir = tempfile::tempdir().unwrap();
        for switched in [false, true] {
            let window = draft_shell(cx, dir.path());
            let mut step = |f: &mut dyn FnMut(&mut Shell, &mut Context<Shell>)| {
                window.update(cx, |shell, _, cx| f(shell, cx)).unwrap();
            };
            let mut key = String::new();
            step(&mut |shell, cx| {
                shell.state.update(cx, |state, _| {
                    // The canvas stays in front: no boot landing on the chat.
                    state.auto_selected = true;
                    state.apply_chats(vec![local_chat_row("local-a")]);
                });
                if switched {
                    // Opened on Cloud, then switched to Local.
                    shell.open_new_session(None, cx);
                }
            });
            step(&mut |shell, cx| {
                if switched {
                    assert!(shell.state.read(cx).cloud_project.is_some());
                    let pickers = shell.chat(cx).composer().read(cx).pickers().clone();
                    pickers.update(cx, |p, cx| p.leave_cloud_canvas(cx));
                }
            });
            step(&mut |shell, cx| {
                assert!(shell.state.read(cx).cloud_project.is_none());
                shell.chat(cx).composer().clone().update(cx, |c, cx| {
                    c.input
                        .update(cx, |input, cx| input.set_text("Unsent local chat", cx));
                    c.drafts.insert_files(
                        &c.current_key,
                        vec![crate::attachments::StagedAttachment::from_file(
                            "local.txt",
                            b"local".to_vec(),
                        )],
                    );
                });
                key = shell.chat(cx).composer().read(cx).current_key.clone();
                assert_eq!(key.is_empty(), !switched);
            });
            step(&mut |shell, cx| shell.open_chat("local-a".into(), cx));
            step(&mut |shell, cx| {
                assert!(
                    shell
                        .chat(cx)
                        .composer()
                        .read(cx)
                        .input
                        .read(cx)
                        .text()
                        .is_empty()
                );
            });
            step(&mut |shell, cx| shell.open_new_session(None, cx));
            step(&mut |shell, cx| {
                let c = shell.chat(cx).composer().read(cx);
                assert_eq!(c.current_key, key);
                assert_eq!(c.input.read(cx).text(), "Unsent local chat");
                assert_eq!(c.staged()[0].name, "local.txt");
                assert!(
                    shell.state.read(cx).cloud_project.is_none(),
                    "it stays Local"
                );
            });
            // An empty new chat opens where New thread starts it.
            step(&mut |shell, cx| {
                shell.chat(cx).composer().clone().update(cx, |c, cx| {
                    c.drafts.retain_files(&c.current_key, |_| false);
                    c.input.update(cx, |input, cx| input.set_text("", cx));
                });
            });
            step(&mut |shell, cx| shell.open_chat("local-a".into(), cx));
            step(&mut |shell, cx| shell.open_new_session(None, cx));
            step(&mut |shell, cx| assert!(shell.state.read(cx).cloud_project.is_some()));
            window
                .update(cx, |_, window, _| window.remove_window())
                .unwrap();
        }
    }
    /// "New chat" in the model menu of a cloud chat whose computer cannot run
    /// the account's own model: its project's new chat opens on that model.
    #[gpui::test]
    fn a_new_chat_on_the_accounts_model_opens_on_it(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let dir = tempfile::tempdir().unwrap();
        let window = draft_shell(cx, dir.path());
        window
            .update(cx, |shell, _, cx| {
                shell.state.update(cx, |state, cx| {
                    state.apply_cloud_sidebar_catalog(
                        &json!({"accountId":"owner","organizationId":null,"ownerId":"owner",
                            "projects":[
                                {"projectId":"p","accountId":"owner","providerId":"boxd",
                                 "repositoryIdentity":"github.com/owner/p"},
                                {"projectId":"q","accountId":"owner","providerId":"e2b",
                                 "repositoryIdentity":"github.com/owner/q"}]}),
                        &json!({"accountId":"owner","organizationId":null,"workspaces":[
                            {"workspaceId":"computer","projectId":"q","initialSessionId":"chat",
                             "state":"active"}]}),
                        cx,
                    );
                });
                // What a new chat can run was read before.
                let mut context = draft_context();
                for provider in ["boxd", "e2b"] {
                    context["providerAgentCatalogs"][provider]["providers"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"id":"claude-code","name":"Claude Code",
                            "defaultModel":"claude-opus-5-6","models":[
                                {"id":"claude-opus-5-6","label":"Opus 5.6"},
                                {"id":"claude-sonnet-5-6","label":"Sonnet 5.6"}]}));
                }
                let pickers = shell.chat(cx).composer().read(cx).pickers().clone();
                pickers.update(cx, |pickers, _| {
                    pickers.seed_cloud_context_for_test(context)
                });
                shell.open_new_chat_on_account(
                    crate::pickers::NewChatOnAccount {
                        workspace: "computer".into(),
                        harness: zuse_protocol::HarnessId::ClaudeCode,
                        model: "claude-sonnet-5-6".into(),
                        connection: "claude_a".into(),
                    },
                    cx,
                );
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                assert_eq!(
                    shell.state.read(cx).cloud_project.as_ref().unwrap()["projectId"],
                    "q"
                );
                let pickers = shell.chat(cx).composer().read(cx).pickers().clone();
                let run = pickers.read(cx).resolved(cx);
                assert_eq!(run.harness, Some(zuse_protocol::HarnessId::ClaudeCode));
                assert_eq!(run.model.as_deref(), Some("claude-sonnet-5-6"));
            })
            .unwrap();
    }

    #[gpui::test]
    fn sidebar_cloud_open_does_not_assign_a_selected_local_draft_to_cloud_scope(
        cx: &mut TestAppContext,
    ) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let dir = tempfile::tempdir().unwrap();
        let window = draft_shell(cx, dir.path());
        let controller = crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(
            std::sync::Arc::new(Pending),
        ));
        window
            .update(cx, |shell, _, cx| {
                shell.state.update(cx, |state, _| {
                    state.selected_chat = Some("local-session".into());
                    state.cloud_project = None;
                });
                shell.chat(cx).composer().clone().update(cx, |c, cx| {
                    c.set_cloud_canvas_key(None, cx);
                    c.input
                        .update(cx, |input, cx| input.set_text("Keep local draft", cx));
                    c.drafts.insert_files(
                        "local-session",
                        vec![crate::attachments::StagedAttachment::from_file(
                            "local.txt",
                            b"local file".to_vec(),
                        )],
                    );
                });
                shell.open_cloud_conversation(
                    crate::state::CloudTarget {
                        controller: controller.into(),
                        subject: "owner".into(),
                        organization: None,
                        workspace: "sidebar-task".into(),
                        initial_session: "sidebar-session".into(),
                    },
                    json!({"workspaceId":"sidebar-task","projectId":"p"}),
                    json!({}),
                    cx,
                );
                shell
                    .chat(cx)
                    .composer()
                    .clone()
                    .update(cx, |c, cx| c.set_cloud_canvas_key(None, cx));
                shell.state.update(cx, |state, _| {
                    state.apply_cloud_account(json!({"user":{"id":"other"},"orgId":null}));
                });
                shell.sync_cloud_tab_scope(cx);
                shell.state.update(cx, |state, _| {
                    state.selected_chat = Some("local-session".into())
                });
                shell
                    .chat(cx)
                    .composer()
                    .clone()
                    .update(cx, |c, cx| c.set_cloud_canvas_key(None, cx));
                let c = shell.chat(cx).composer().read(cx);
                assert_eq!(c.input.read(cx).text(), "Keep local draft");
                assert_eq!(c.drafts.files("local-session")[0].name, "local.txt");
            })
            .unwrap();
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
    }
    #[gpui::test]
    fn delayed_appshot_keeps_original_cloud_canvas_and_rejects_closed_or_revoked_destination(
        cx: &mut TestAppContext,
    ) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let dir = tempfile::tempdir().unwrap();
        let window = draft_shell(cx, dir.path());
        window
            .update(cx, |shell, window, cx| {
                shell.settings.appshot_destination = crate::appshots::AppshotDestination::Automatic;
                shell.open_new_session(None, cx);
            })
            .unwrap();
        let (identity, first) = window
            .update(cx, |shell, window, cx| {
                let identity = shell.appshot_capture_identity(cx);
                let first = identity.canvas.clone().unwrap();
                assert!(shell.receive_scoped_appshot(
                    identity.clone(),
                    crate::appshots::tests::shot(),
                    window,
                    cx
                ));
                assert_eq!(
                    shell
                        .chat(cx)
                        .composer()
                        .read(cx)
                        .drafts
                        .captures(&first)
                        .len(),
                    1
                );
                (identity, first)
            })
            .unwrap();
        window
            .update(cx, |shell, _, cx| {
                // New thread keeps the unsent canvas and its shot.
                shell.open_new_session(None, cx);
            })
            .unwrap();
        window
            .update(cx, |shell, _, cx| {
                assert_eq!(shell.chat(cx).composer().read(cx).current_key, first);
                assert_eq!(
                    shell
                        .chat(cx)
                        .composer()
                        .read(cx)
                        .drafts
                        .captures(&first)
                        .len(),
                    1
                );
                // Once that canvas is closed, a late shot for it is refused,
                // not staged on the new one.
                shell.chat(cx).composer().clone().update(cx, |c, cx| {
                    c.discard_cloud_canvas_keys(std::slice::from_ref(&first), cx)
                });
                shell
                    .chat_surface
                    .update(cx, |chat, _| chat.chat.cloud_tabs.canvas = None);
                shell.open_new_session(None, cx);
            })
            .unwrap();
        window
            .update(cx, |shell, window, cx| {
                let second = shell.chat(cx).composer().read(cx).current_key.clone();
                assert_ne!(first, second);
                assert!(!shell.receive_scoped_appshot(
                    identity,
                    crate::appshots::tests::shot(),
                    window,
                    cx
                ));
                assert!(
                    shell
                        .chat(cx)
                        .composer()
                        .read(cx)
                        .drafts
                        .captures(&second)
                        .is_empty()
                );
                let identity = shell.appshot_capture_identity(cx);
                shell.state.update(cx, |state, _| {
                    state.apply_cloud_account(json!({"user":{"id":"other"},"orgId":null}));
                });
                assert!(!shell.receive_scoped_appshot(
                    identity,
                    crate::appshots::tests::shot(),
                    window,
                    cx
                ));
                assert!(shell.chat(cx).composer().read(cx).drafts.stages_nothing());
            })
            .unwrap();
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
    }
    /// Answers a cloud chat's plus (`CreateThreadSession` through `CloudRpc`)
    /// as the server does, and records every request.
    #[derive(Default)]
    struct Computer {
        seen: std::sync::Mutex<Vec<(String, Value)>>,
        /// Refuse this many conversation registrations first.
        refuse: std::sync::atomic::AtomicUsize,
    }
    #[async_trait::async_trait]
    impl zuse_rpc::RpcService for Computer {
        async fn handle(
            &self,
            method: &str,
            params: Value,
        ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
            self.seen
                .lock()
                .unwrap()
                .push((method.to_owned(), params.clone()));
            if method == methods::CLOUD_RPC && params["method"] == methods::CREATE_THREAD_SESSION {
                use std::sync::atomic::Ordering;
                if self
                    .refuse
                    .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                    .is_ok()
                {
                    return Ok(zuse_rpc::RpcReply::Stream(Box::pin(futures::stream::once(
                        async { json!({"id":0,"err":"The cloud action was not confirmed."}) },
                    ))));
                }
                let inner = &params["params"];
                let chat = json!({"id":inner["chatId"],"threadId":inner["threadId"],
                    "deviceId":format!("cloud:{}",params["workspaceId"].as_str().unwrap()),
                    "archived":false,"cwd":".","createdAt":"2026-11-23T00:00:00Z"});
                return Ok(zuse_rpc::RpcReply::Stream(Box::pin(futures::stream::once(
                    async move { json!({"id":0,"ok":chat}) },
                ))));
            }
            Ok(zuse_rpc::RpcReply::Stream(Box::pin(
                futures::stream::pending(),
            )))
        }
    }
    /// A refused registration shows its reason, keeps sends held, and is
    /// retried with the same request, so the same conversation, until the
    /// server confirms it.
    #[gpui::test]
    fn a_refused_new_cloud_chat_is_retried_as_the_same_conversation(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let dir = tempfile::tempdir().unwrap();
        let window = draft_shell(cx, dir.path());
        cx.update(|cx| gpui_tokio::init_from_handle(cx, runtime.handle().clone()));
        let computer = std::sync::Arc::new(Computer {
            refuse: 1.into(),
            ..Default::default()
        });
        let controller =
            crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(computer.clone()));
        window
            .update(cx, |shell, _, cx| {
                shell.open_cloud_conversation(
                    crate::state::CloudTarget {
                        controller: controller.into(),
                        subject: "owner".into(),
                        organization: None,
                        workspace: "task1".into(),
                        initial_session: "session1".into(),
                    },
                    json!({"workspaceId":"task1","chatId":"thread1","initialSessionId":"session1"}),
                    Value::Null,
                    cx,
                );
                shell.open_new_conversation_tab(cx);
            })
            .unwrap();
        let attempts = || {
            computer
                .seen
                .lock()
                .unwrap()
                .iter()
                .filter(|(method, params)| {
                    method == methods::CLOUD_RPC
                        && params["method"] == methods::CREATE_THREAD_SESSION
                })
                .map(|(_, params)| params.clone())
                .collect::<Vec<_>>()
        };
        let settle = |cx: &mut TestAppContext| {
            for _ in 0..20 {
                cx.run_until_parked();
                runtime.block_on(tokio::task::yield_now());
            }
        };
        settle(cx);
        assert_eq!(attempts().len(), 1);
        window
            .update(cx, |shell, _, cx| {
                let front = shell.chat(cx).front.cloud().cloned().unwrap();
                assert!(front.read(cx).registering, "sends stay held");
                let composer = front.read(cx).composer.clone();
                composer.update(cx, |composer, cx| {
                    composer.send_for_test("Held".into(), false, cx);
                    assert!(
                        composer
                            .failure
                            .as_ref()
                            .is_some_and(|failure| failure.contains("not confirmed")),
                        "the refusal stays visible"
                    );
                });
            })
            .unwrap();
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(3));
        settle(cx);
        let attempts = attempts();
        assert_eq!(attempts.len(), 2);
        assert_eq!(
            attempts[0], attempts[1],
            "the same request, so the same conversation"
        );
        window
            .update(cx, |shell, _, cx| {
                let front = shell.chat(cx).front.cloud().cloned().unwrap();
                assert!(!front.read(cx).registering);
                assert!(front.read(cx).composer.read(cx).failure.is_none());
                assert_eq!(shell.chat(cx).cloud_tabs.views.len(), 2);
            })
            .unwrap();
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
    }
}
