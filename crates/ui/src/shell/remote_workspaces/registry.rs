//! The root shell's side of saved computers: restoring them, saving them and
//! removing them. The file format and bookkeeping live in [`crate::computers::saved`].
use super::*;
use crate::computers::saved::{self, CachedChat, SavedRecipe};
use crate::settings::wsl::{ActiveWsl, WslUse};
use sha2::{Digest, Sha256};

/// A saved route, resolved against what is connected now.
enum SavedRoute {
    Ready(crate::state::RouteTarget),
    /// What grants it is still starting.
    Waiting,
    /// Not usable this session (another account, a broken link); kept saved.
    Unusable,
}

impl Shell {
    pub(crate) fn restore_computers(&mut self, cx: &mut Context<Self>) {
        if self.computers.load(&self.boot.data_dir).is_err() {
            crate::toast::error(cx, "Saved computer connections could not be read.");
        }
        self.watch_account_computers(cx);
        // Carry chats saved under keys that merged into another computer.
        let aliases = std::mem::take(&mut self.computers.saved.migrated_aliases);
        if saved::rename_chat_keys(&mut self.settings.closed_thread_conversations, &aliases) {
            self.schedule_save(cx);
        }
        let pending = std::mem::take(&mut self.computers.saved.pending);
        for saved in pending {
            if std::iter::once(&saved.key)
                .chain(&saved.aliases)
                .any(|key| self.computers.position(key).is_some())
            {
                continue;
            }
            let mut routes = crate::state::ComputerRoutes {
                device: saved.device().map(str::to_owned),
                routes: Vec::new(),
            };
            let mut unresolved = Vec::new();
            let mut waiting = false;
            for recipe in saved.routes() {
                match self.saved_route(recipe, cx) {
                    SavedRoute::Ready(route) => routes = routes.with(route),
                    SavedRoute::Waiting => {
                        waiting = true;
                        unresolved.push(recipe.clone());
                    }
                    SavedRoute::Unusable => unresolved.push(recipe.clone()),
                }
            }
            // Wait for the account that grants a route while it is still
            // starting, so the computer connects with all its routes.
            if routes.routes.is_empty() || waiting {
                self.computers.saved.pending.push(saved);
                continue;
            }
            let saved_offline = saved.snapshot.seen_at.is_some();
            let index = self.open_remote_computer(
                saved.key.clone(),
                saved.label.clone(),
                routes,
                saved.aliases.clone(),
                cx,
            );
            if let Some(remote) = index.and_then(|index| self.computers.remote_mut(index)) {
                remote.saved_routes = unresolved;
                let as_of = self.computers.cached_as_of(&saved.snapshot);
                let state = self.computers.remote()[index.unwrap()].client.clone();
                // A computer holds no selection: its snapshot's `selected`
                // (written by older builds) is not read back. The chat in
                // front is the window's (`saved.front`), restored below.
                state.update(cx, |state, cx| {
                    state.cached_as_of = as_of;
                    state.local_device_id = saved.snapshot.device;
                    state.spaces = saved.snapshot.spaces;
                    state.chats = saved.snapshot.chats;
                    if state.devices.is_empty() {
                        state.devices = saved.snapshot.devices;
                    }
                    cx.notify();
                });
            }
            if saved_offline
                && let Some(remote) = self
                    .computers
                    .position(&saved.key)
                    .and_then(|index| self.computers.remote_mut(index))
            {
                remote.offline_drops = remote.offline_drops.max(1);
            }
            self.restore_front_chat(&saved.key, cx);
        }
    }

    /// The chat saved in front was on computer `key`, which just came back:
    /// open it in the window's one chat area, with its cached transcript
    /// while that computer has not answered yet. Only once, and only while
    /// nothing else was opened meanwhile.
    fn restore_front_chat(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(front) = self.computers.saved.front.clone() else {
            return;
        };
        if self.computers.canonical_key(&front.computer).as_deref() != Some(key)
            || self.front_chat(cx).is_some()
            || self.chat(cx).front.cloud().is_some()
        {
            return;
        }
        self.computers.saved.front = None;
        let Some(state) = self.computers.client_of(key) else {
            return;
        };
        if !state
            .read(cx)
            .chats
            .iter()
            .any(|chat| chat.id == front.chat)
        {
            return;
        }
        let cached = saved::read_transcript(&self.boot.data_dir, key)
            .filter(|cached| cached.chat == front.chat);
        self.open_computer_chat(
            sidebar_model::ComputerRow {
                computer: key.to_owned(),
                row: RowId::Chat(front.chat.clone()),
            },
            cx,
        );
        if let Some(cached) = cached
            && state.read(cx).selected_chat.as_deref() == Some(front.chat.as_str())
            && state.read(cx).transcript.is_empty()
        {
            state.update(cx, |state, cx| {
                state.show_cached_transcript(cached.entries);
                cx.notify();
            });
        }
    }

    /// A saved route as a route to connect over, once what it needs is there.
    fn saved_route(&self, recipe: &SavedRecipe, cx: &App) -> SavedRoute {
        match recipe {
            SavedRecipe::Paired { link } => zuse_remote::PairedTarget::parse_link(link)
                .map_or(SavedRoute::Unusable, |target| {
                    SavedRoute::Ready(crate::state::RouteTarget::Paired(target))
                }),
            // This computer runs in it now; kept for when it doesn't.
            SavedRecipe::Wsl { .. } if self.boot.wsl_only_distro().is_some() => {
                SavedRoute::Unusable
            }
            SavedRecipe::Wsl { distro } => {
                SavedRoute::Ready(crate::state::RouteTarget::Wsl(distro.clone()))
            }
            SavedRecipe::Account {
                subject,
                environment,
                label,
                controller,
            } => {
                let Some(state) = self
                    .computers
                    .iter()
                    .find(|computer| &computer.key == controller)
                    .map(|computer| computer.client.read(cx))
                else {
                    return SavedRoute::Unusable;
                };
                let Some(controller) = state.controller() else {
                    return SavedRoute::Waiting;
                };
                match state.cloud_user_id() {
                    Some(account) if account == subject => SavedRoute::Ready(
                        crate::state::RouteTarget::Account(crate::state::AccountTarget {
                            controller,
                            subject: subject.clone(),
                            environment: environment.clone(),
                            label: label.clone(),
                        }),
                    ),
                    Some(_) => SavedRoute::Unusable,
                    // Still loading unless it is known to be signed out.
                    None if matches!(state.auth, Some(zuse_protocol::AuthState::SignedOut)) => {
                        SavedRoute::Unusable
                    }
                    None => SavedRoute::Waiting,
                }
            }
        }
    }

    fn is_account_computer(&self, environment: &str, subject: &str, cx: &App) -> bool {
        matches!(self.boot.target.as_ref(), Some(target) if target.routes().and_then(|routes| routes.account().cloned()).is_some_and(|target| target.environment == environment && target.subject == subject))
            || self.state.read(cx).local_device_id.as_deref() == Some(environment)
    }

    pub(in crate::shell) fn request_remove_account_computer(
        &mut self,
        page: Entity<crate::settings::devices::DevicesPage>,
        computer: crate::settings::devices::ComputerRemoved,
        cx: &mut Context<Self>,
    ) {
        let keys = std::iter::once(crate::computers::LOCAL.to_owned())
            .filter(|_| self.is_account_computer(&computer.environment, &computer.subject, cx))
            .chain(
                self.computers
                    .remote()
                    .iter()
                    .filter(|workspace| {
                        workspace
                            .recipe
                            .has_account(&computer.environment, &computer.subject)
                    })
                    .map(|workspace| workspace.key.clone()),
            )
            .collect::<Vec<_>>();
        if let Some(message) = keys
            .iter()
            .find_map(|key| self.unsent_work_on(key, "removing this computer", cx))
        {
            crate::toast::error(cx, message);
            cx.notify();
            return;
        }
        page.update(cx, |page, cx| page.remove_account_computer(&computer, cx));
    }

    pub(in crate::shell) fn account_computer_removed(
        &mut self,
        environment: &str,
        subject: &str,
        cx: &mut Context<Self>,
    ) {
        self.computers.forget_pending_account(environment, subject);
        // Unsent work keeps a removed computer (hidden) until it is gone.
        let busy: std::collections::HashSet<String> = self
            .computers
            .remote()
            .iter()
            .filter(|workspace| {
                self.unsent_work_on(&workspace.key, "removing this computer", cx)
                    .is_some()
            })
            .map(|workspace| workspace.key.clone())
            .collect();
        let mut gone = Vec::new();
        self.computers.retain(|workspace| {
            // The same computer reached another way keeps that way: only
            // its account route goes.
            if workspace.recipe.has_account(environment, subject)
                && let crate::computers::Recipe::Routes(routes) = &mut workspace.recipe
                && routes.routes.len() > 1
            {
                routes.routes.retain(|route| !matches!(route, crate::state::RouteTarget::Account(target) if target.environment == environment && target.subject == subject));
                return true;
            }
            if !workspace.recipe.has_account(environment, subject) {
                return true;
            }
            if busy.contains(&workspace.key) {
                workspace.removed = true;
                return true;
            }
            gone.push(workspace.key.clone());
            false
        });
        for key in gone {
            self.with_chat(cx, |chat, cx| chat.forget_computer(&key, cx));
        }
        self.persist_computers(cx);
        cx.notify();
    }

    fn watch_account_computers(&mut self, cx: &mut Context<Self>) {
        if self.computers.saved.catalog.is_some() || self.state.read(cx).engine().is_none() {
            return;
        }
        self.computers.saved.catalog = Some(cx.spawn(async move |this, cx| {
            loop {
                let controllers = this.update(cx, |shell, cx| {
                    shell
                        .computer_sources(cx)
                        .into_iter()
                        // The account is this computer's; other computers'
                        // states only mirror it, so their engines are not
                        // asked which account computers exist.
                        .filter(|source| {
                            crate::computers::is_this_computer(
                                source.data.client(cx).entity_id(),
                                cx,
                            )
                        })
                        .filter_map(|source| {
                            let state = source.data.read(cx);
                            Some((
                                source.data.client(cx),
                                state.cloud_user_id()?.to_owned(),
                                state.engine()?.clone(),
                            ))
                        })
                        .collect::<Vec<_>>()
                });
                let Ok(controllers) = controllers else {
                    return;
                };
                for (state, subject, engine) in controllers {
                    let request_engine = engine.clone();
                    let job = gpui_tokio::Tokio::spawn(cx, async move {
                        request_engine
                            .client()
                            .call(
                                zuse_rpc::methods::LIST_ACCOUNT_ENVIRONMENTS,
                                serde_json::json!({}),
                            )
                            .await
                    });
                    let Ok(Ok(value)) = job.await else {
                        continue;
                    };
                    let Some(environments) = value["environments"].as_array() else {
                        continue;
                    };
                    let environments: std::collections::HashSet<String> = environments
                        .iter()
                        .filter_map(|value| value["environmentId"].as_str().map(str::to_owned))
                        .collect();
                    let _ = this.update(cx, |shell, cx| {
                        let current = state.read(cx);
                        if current.cloud_user_id() != Some(subject.as_str())
                            || !current
                                .engine()
                                .is_some_and(|current| current.same_connection(&engine))
                        {
                            return;
                        }
                        let removed: Vec<String> = shell
                            .computers
                            .remote()
                            .iter()
                            .filter_map(|workspace| match &workspace.recipe {
                                crate::computers::Recipe::Routes(routes)
                                    if let Some(target) = routes.account()
                                        && target.subject == subject
                                        && current.is_controller(&target.controller)
                                        && !environments.contains(&target.environment) =>
                                {
                                    Some(target.environment.clone())
                                }
                                _ => None,
                            })
                            .chain(
                                shell
                                    .computers
                                    .saved
                                    .pending
                                    .iter()
                                    .flat_map(|computer| computer.routes().iter())
                                    .filter_map(|recipe| match recipe {
                                        SavedRecipe::Account {
                                            subject: account,
                                            environment,
                                            ..
                                        } if account == &subject
                                            && !environments.contains(environment) =>
                                        {
                                            Some(environment.clone())
                                        }
                                        _ => None,
                                    }),
                            )
                            .collect();
                        for environment in removed {
                            shell.account_computer_removed(&environment, &subject, cx);
                        }
                    });
                }
                cx.background_executor()
                    .timer(Duration::from_secs(15))
                    .await;
            }
        }));
    }

    pub(in crate::shell) fn flush_computers(&mut self, cx: &mut Context<Self>) -> bool {
        self.persist_computers_sync(cx);
        self.computers.saved.save = None;
        if let Some(bytes) = &self.computers.saved.data {
            if saved::write(&self.boot.data_dir, bytes).is_err() {
                crate::toast::error(cx, "Computer connections could not be saved.");
                return false;
            }
        }
        true
    }
}

impl ChatSurface {
    /// The first unsent draft the chat area holds for computer `key`: its
    /// composer's, and for this computer, its side chats' and cloud chats'.
    pub(in crate::shell) fn unsent_input_on(
        &self,
        key: &str,
        cx: &App,
    ) -> Option<(Entity<AppState>, String)> {
        let composer = self
            .computer_composers()
            .into_iter()
            .find(|(composer_key, _)| composer_key == key)
            .map(|(_, composer)| composer)?;
        let state = composer.read(cx).state_entity();
        if key != crate::computers::LOCAL {
            return composer
                .read(cx)
                .unsent_input_key(cx)
                .map(|drafted| (state, drafted));
        }
        self.unsent_input(cx)
    }

    pub(in crate::shell) fn unsent_input(&self, cx: &App) -> Option<(Entity<AppState>, String)> {
        let side_chats = self
            .chat
            .side_chats
            .values()
            .map(|side| (side.state.clone(), side.composer.clone()));
        let cloud_chats = self
            .chat
            .front
            .cloud()
            .into_iter()
            .chain(self.chat.cloud_tabs.conversations())
            .map(|view| (self.local_state.clone(), view.read(cx).composer.clone()));
        let local = self
            .computer_composers()
            .into_iter()
            .find(|(key, _)| key == crate::computers::LOCAL)
            .map(|(_, composer)| (self.local_state.clone(), composer));
        local
            .into_iter()
            .chain(side_chats)
            .chain(cloud_chats)
            .find_map(|(state, composer)| Some((state, composer.read(cx).unsent_input_key(cx)?)))
    }
}

impl Shell {
    /// What unsent work keeps computer `key` from going: this computer's
    /// whole window for this computer, another computer's drafts for it.
    pub(in crate::shell) fn unsent_work_on(
        &self,
        key: &str,
        action: &str,
        cx: &App,
    ) -> Option<String> {
        if key == crate::computers::LOCAL {
            return self.unsent_work(action, cx);
        }
        let (state, drafted) = self.chat_surface.read(cx).unsent_input_on(key, cx)?;
        Some(Self::draft_message(&state, &drafted, action, cx))
    }

    fn draft_message(state: &Entity<AppState>, drafted: &str, action: &str, cx: &App) -> String {
        match state.read(cx).chats.iter().find(|chat| chat.id == drafted) {
            Some(chat) => format!(
                "\"{}\" has an unsent draft. Send or clear it before {action}.",
                chat.title.as_deref().unwrap_or("New session")
            ),
            None => format!(
                "A chat on this computer has an unsent draft. Send or clear it before {action}."
            ),
        }
    }

    pub(in crate::shell) fn unsent_work(&self, action: &str, cx: &App) -> Option<String> {
        if !self.all_file_edits_flushed(cx) {
            return Some(format!("Save files and clear the draft before {action}."));
        }
        let mut pull_requests = self
            .chat(cx)
            .chat_pull_requests
            .values()
            .map(|tab| &tab.page)
            .chain(self.pull_request_pane.tabs.iter().map(|tab| &tab.page))
            .chain(
                self.intern_ui
                    .pull_request_page
                    .iter()
                    .map(|(_, page)| page),
            );
        let open_form = [
            (
                self.chat(cx)
                    .diffs
                    .values()
                    .any(|diff| diff.read(cx).has_comment_draft(cx)),
                "A diff comment",
            ),
            (
                pull_requests.any(|page| page.read(cx).has_unsent_edits(cx)),
                "A pull request form",
            ),
            (
                self.chat_rename.is_some()
                    || self.cloud_thread_rename.is_some()
                    || self.rename_space_dialog.is_some(),
                "A rename",
            ),
            (
                self.intern_ui.page.is_some() || self.intern_ui.dialog.is_some(),
                "An Intern form",
            ),
        ]
        .into_iter()
        .find_map(|(open, form)| open.then_some(form));
        if let Some(form) = open_form {
            return Some(format!(
                "{form} on this computer isn't finished. Save or cancel it before {action}."
            ));
        }
        let (state, drafted) = self.unsent_input(cx)?;
        Some(Self::draft_message(&state, &drafted, action, cx))
    }

    /// The WSL distribution this app runs, if one is on.
    pub(crate) fn wsl_computer(&self) -> Option<&crate::computers::RemoteComputer> {
        self.computers
            .remote()
            .iter()
            .find(|computer| !computer.removed && computer.recipe.wsl().is_some())
    }

    pub(crate) fn active_wsl(&self, cx: &App) -> Option<ActiveWsl> {
        if let Some(distro) = self.boot.wsl_only_distro() {
            return Some(ActiveWsl {
                distro: distro.to_owned(),
                connection: self.state.read(cx).connection.clone(),
                only: true,
                fell_back: None,
                unlisted: false,
            });
        }
        // Chosen, but this launch runs on Windows.
        let chosen = crate::settings::current(cx).wsl_only;
        let fell_back = self
            .boot
            .wsl_only()
            .filter(|_| chosen.is_some())
            .and_then(|engine| engine.fell_back())
            .map(|(reason, _)| reason);
        let computer = self.wsl_computer();
        Some(ActiveWsl {
            distro: computer
                .and_then(|computer| computer.recipe.wsl().map(str::to_owned))
                .or_else(|| chosen.clone())?,
            connection: computer.map_or(ConnectionStatus::Connecting, |computer| {
                computer.client.read(cx).connection.clone()
            }),
            only: chosen.is_some(),
            fell_back,
            unlisted: self.foreground_organization.is_some(),
        })
    }

    /// Change how WSL is used. Where this computer's own engine runs is
    /// settled when the app starts, so moving it opens the app again.
    pub(crate) fn use_wsl(&mut self, next: WslUse, cx: &mut Context<Self>) {
        match (&next, self.boot.wsl_only_distro()) {
            (WslUse::Only(distro), Some(own)) if distro == own => {}
            (WslUse::Off | WslUse::Beside(_), None) => {
                crate::settings::update(crate::settings::SavePolicy::Immediate, cx, |settings| {
                    settings.wsl_only = None;
                });
                self.set_wsl(next.distro().map(str::to_owned), cx);
            }
            _ => self.restart_with_wsl(next, cx),
        }
    }

    /// Quit, once everything unsaved is, and open again using WSL as `next`.
    pub(in crate::shell) fn restart_with_wsl(&mut self, next: WslUse, cx: &mut Context<Self>) {
        self.chat_surface
            .update(cx, |chat, cx| chat.flush_session_panels_now(cx));
        if !self.prepare_exit(PendingExit::UseWsl(next.clone()), cx) {
            cx.notify();
            return;
        }
        self.keep_wsl_computer(next.distro());
        if !self.flush_computers(cx) {
            return;
        }
        if let Err(error) = crate::app_update::reopen_after_quit(cx) {
            crate::toast::error(cx, format!("Zuse couldn't restart: {error}"));
            return;
        }
        crate::settings::update(crate::settings::SavePolicy::Immediate, cx, |settings| {
            settings.wsl_only = match next {
                WslUse::Only(distro) => Some(distro),
                WslUse::Off | WslUse::Beside(_) => None,
            };
        });
        crate::settings::flush(cx);
        crate::app_menus::quit_after_save(cx);
    }

    /// Have `distro` alone saved as the WSL computer beside this one. With
    /// WSL only on it isn't opened, and is there again once that is off.
    fn keep_wsl_computer(&mut self, distro: Option<&str>) {
        let other = |recipe: &SavedRecipe| matches!(recipe, SavedRecipe::Wsl { distro: own } if Some(own.as_str()) != distro);
        self.computers
            .saved
            .pending
            .retain(|computer| !computer.routes().iter().any(other));
        let Some(distro) = distro else {
            return;
        };
        let route = crate::state::RouteTarget::Wsl(distro.to_owned());
        let key = route.key();
        let open = self
            .wsl_computer()
            .is_some_and(|computer| computer.recipe.wsl() == Some(distro));
        if open || self.computers.saved.pending.iter().any(|c| c.key == key) {
            return;
        }
        let recipe = SavedRecipe::Wsl {
            distro: distro.to_owned(),
        };
        self.computers.saved.pending.push(saved::SavedComputer {
            key,
            label: route.label(),
            routes: vec![recipe.clone()],
            recipe,
            snapshot: Default::default(),
            aliases: Vec::new(),
        });
    }

    /// Run Zuse in this distribution beside this computer, or in none. Its
    /// computer goes with its engine; projects and chats stay inside it.
    fn set_wsl(&mut self, distro: Option<String>, cx: &mut Context<Self>) {
        if let Some(computer) = self.wsl_computer() {
            if computer.recipe.wsl() == distro.as_deref() {
                return;
            }
            let key = computer.key.clone();
            self.request_remove_computer(&key, cx);
            if !self.computers.saved.removing.contains_key(&key) {
                // Unsent work there keeps it; the reason is on screen.
                return;
            }
        }
        if let Some(distro) = distro {
            let route = crate::state::RouteTarget::Wsl(distro);
            self.open_remote_workspace(
                crate::state::RemoteTarget::Routes(crate::state::ComputerRoutes::single(route)),
                cx,
            );
            self.persist_computers(cx);
        }
        cx.notify();
    }

    pub(crate) fn retry_wsl(&mut self, cx: &mut Context<Self>) {
        if self.boot.wsl_only_distro().is_some() {
            self.retry_engine(cx);
            return;
        }
        if let Some(client) = self.wsl_computer().map(|wsl| wsl.client.clone()) {
            AppState::retry_computer(client, cx);
        }
    }

    pub(crate) fn request_remove_computer(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.computers.saved.removing.contains_key(key) {
            return;
        }
        let Some(workspace) = self
            .computers
            .remote()
            .iter()
            .find(|workspace| workspace.key == key)
        else {
            return;
        };
        if let Some(message) = self.unsent_work_on(&workspace.key, "removing this computer", cx) {
            crate::toast::error(cx, message);
            cx.notify();
            return;
        }
        let target = workspace
            .recipe
            .routes()
            .and_then(|routes| routes.account().cloned())
            .map(crate::state::RemoteTarget::Account);
        let key = key.to_owned();
        let task_key = key.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = if let Some(crate::state::RemoteTarget::Account(target)) = &target {
                let controller = target.controller.clone();
                let params = serde_json::json!({"environmentId": target.environment, "expectedSubject": target.subject});
                gpui_tokio::Tokio::spawn(cx, async move { controller.client().call(zuse_rpc::methods::REMOVE_ACCOUNT_COMPUTER, params).await }).await.map_err(|error| error.to_string()).and_then(|result| result.map_err(|error| error.to_string()))
            } else { Ok(serde_json::Value::Null) };
            let _ = this.update(cx, |shell, cx| {
                shell.computers.saved.removing.remove(&task_key);
                if let Err(error) = result { crate::toast::error(cx, error); return; }
                if let Some(crate::state::RemoteTarget::Account(target)) = target {
                    shell.account_computer_removed(&target.environment, &target.subject, cx);
                }
                // Remove drops the computer with every route it has.
                let root = shell.boot.data_dir.clone();
                shell.with_chat(cx, |chat, cx| chat.forget_computer(&task_key, cx));
                shell.computers.forget(&task_key, &root);
                shell.flush_computers(cx);
                cx.notify();
            });
        });
        self.computers.saved.removing.insert(key, task);
        cx.notify();
    }

    /// Cache each connected computer's open chat once it settles, so a
    /// restart while that computer is offline still shows it.
    fn cache_computer_chats(&mut self, cx: &mut Context<Self>) {
        let mut changed = Vec::new();
        for workspace in self.computers.remote() {
            if workspace.removed {
                continue;
            }
            let state = workspace.client.clone();
            let s = state.read(cx);
            if !matches!(s.connection, ConnectionStatus::Ready)
                || s.computer_offline()
                || !s.transcript_replayed
                || s.transcript.is_empty()
            {
                continue;
            }
            let Some(chat) = s.selected_chat.clone() else {
                continue;
            };
            let mark = (chat, s.transcript_revision);
            if self.computers.saved.cached_chats.get(&workspace.key) != Some(&mark) {
                changed.push((workspace.key.clone(), mark, state));
            }
        }
        for (key, mark, state) in changed {
            self.computers
                .saved
                .cached_chats
                .insert(key.clone(), mark.clone());
            let root = self.boot.data_dir.clone();
            let task_key = key.clone();
            let task = cx.spawn(async move |_, cx| {
                cx.background_executor()
                    .timer(saved::TRANSCRIPT_SETTLE)
                    .await;
                // Moved on meanwhile: the next render queues the newer one.
                let Some(cached) = state.read_with(cx, |s, _| {
                    (s.selected_chat.as_deref() == Some(mark.0.as_str())
                        && s.transcript_revision == mark.1)
                        .then(|| CachedChat {
                            chat: mark.0.clone(),
                            entries: s.transcript
                                [s.transcript.len().saturating_sub(saved::CACHED_ENTRIES)..]
                                .to_vec(),
                        })
                }) else {
                    return;
                };
                let outcome = cx
                    .background_executor()
                    .spawn(async move { saved::write_transcript(&root, &task_key, &cached) })
                    .await;
                if let Err(error) = outcome {
                    tracing::warn!(%error, "computer chat cache not written");
                }
            });
            self.computers.saved.chat_saves.insert(key, task);
        }
    }

    /// Coalesce redraws before cloning, encoding and hashing the sidebar lists.
    /// Don't restart the timer: continuous streaming must still make progress.
    pub(in crate::shell) fn schedule_computer_snapshot(&mut self, cx: &mut Context<Self>) {
        if !self.computers.saved.loaded || self.computers.saved.pending_snapshot.is_some() {
            return;
        }
        let front = self.front_chat(cx);
        if !self.computers.saved.snapshot_dirty && self.computers.saved.last_front == front {
            return;
        }
        self.computers.saved.pending_snapshot = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let _ = this.update(cx, |shell, cx| shell.persist_computers(cx));
        }));
    }

    fn persist_computers_sync(&mut self, cx: &mut Context<Self>) {
        // Explicit removal and flush need synchronous encoded bytes right now.
        self.computers.saved.pending_snapshot = None;
        if !self.computers.saved.loaded {
            return;
        }
        self.cache_computer_chats(cx);
        let front = self
            .front_chat(cx)
            .or_else(|| self.computers.saved.front.clone());
        self.computers.saved.snapshot_dirty = false;
        self.computers.saved.last_front = front.clone();
        let Some(bytes) = self.computers.encode(front, cx) else {
            return;
        };
        let digest = Sha256::digest(&bytes).into();
        if self.computers.saved.digest == Some(digest) {
            return;
        }
        self.computers.saved.digest = Some(digest);
        self.computers.saved.data = Some(bytes);
    }

    pub(in crate::shell) fn persist_computers(&mut self, cx: &mut Context<Self>) {
        self.computers.saved.pending_snapshot = None;
        if !self.computers.saved.loaded {
            return;
        }
        self.cache_computer_chats(cx);
        // Until the saved chat in front is restored, it stays the one saved.
        let front = self
            .front_chat(cx)
            .or_else(|| self.computers.saved.front.clone());
        self.computers.saved.snapshot_dirty = false;
        self.computers.saved.last_front = front.clone();
        let Some(saved) = self.computers.build_saved(front, cx) else {
            return;
        };
        let last_digest = self.computers.saved.digest;
        let root = self.boot.data_dir.clone();
        self.computers.saved.save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    let Some(bytes) = saved.to_bytes() else {
                        return anyhow::Ok(None);
                    };
                    let digest: [u8; 32] = Sha256::digest(&bytes).into();
                    if last_digest == Some(digest) {
                        return anyhow::Ok(None);
                    }
                    saved::write(&root, &bytes)?;
                    anyhow::Ok(Some((digest, bytes)))
                })
                .await;
            match outcome {
                Ok(Some((digest, bytes))) => {
                    let _ = this.update(cx, |shell, _| {
                        shell.computers.saved.digest = Some(digest);
                        shell.computers.saved.data = Some(bytes);
                    });
                }
                Ok(None) => {}
                Err(_) => {
                    let _ = this.update(cx, |shell, cx| {
                        shell.computers.saved.digest = None;
                        crate::toast::error(cx, "Computer connections could not be saved.");
                    });
                }
            }
        }));
    }
}

/// The window's calls into its chat area (see `Shell::with_chat`).
impl Shell {
    pub(in crate::shell) fn unsent_input(&self, cx: &App) -> Option<(Entity<AppState>, String)> {
        self.chat_surface.read(cx).unsent_input(cx)
    }
}
