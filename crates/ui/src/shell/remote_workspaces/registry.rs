//! The root shell's side of saved computers: restoring them, saving them and
//! removing them. The file format and bookkeeping live in [`crate::computers::saved`].
use super::*;
use crate::computers::saved::{self, CachedChat, SavedRecipe};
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
    pub(in crate::shell) fn restore_computers(&mut self, cx: &mut Context<Self>) {
        if self.sidebar_owner.is_some() {
            return;
        }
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
            let active = self.computers.focus();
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
                let cached = saved::read_transcript(&self.boot.data_dir, &saved.key)
                    .filter(|cached| saved.snapshot.selected.as_ref() == Some(&cached.chat));
                let as_of = self.computers.cached_as_of(&saved.snapshot);
                let state = self.computers.remote()[index.unwrap()].state.clone();
                state.update(cx, |state, cx| {
                    state.cached_as_of = as_of;
                    state.local_device_id = saved.snapshot.device;
                    state.spaces = saved.snapshot.spaces;
                    state.chats = saved.snapshot.chats;
                    state.selected_chat = saved.snapshot.selected;
                    if state.devices.is_empty() {
                        state.devices = saved.snapshot.devices;
                    }
                    if let Some(cached) = cached {
                        state.show_cached_transcript(cached.entries);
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
            if self.computers.saved.active.as_deref() != Some(saved.key.as_str()) {
                self.computers.set_focus(active);
            }
        }
    }

    /// A saved route as a route to connect over, once what it needs is there.
    fn saved_route(&self, recipe: &SavedRecipe, cx: &App) -> SavedRoute {
        match recipe {
            SavedRecipe::Paired { link } => zuse_remote::PairedTarget::parse_link(link)
                .map_or(SavedRoute::Unusable, |target| {
                    SavedRoute::Ready(crate::state::RouteTarget::Paired(target))
                }),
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
                    .map(|computer| computer.state.read(cx))
                else {
                    return SavedRoute::Unusable;
                };
                let Some(engine) = state.engine() else {
                    return SavedRoute::Waiting;
                };
                match state
                    .cloud_account
                    .as_ref()
                    .and_then(|account| account["user"]["id"].as_str())
                {
                    Some(account) if account == subject => SavedRoute::Ready(
                        crate::state::RouteTarget::Account(crate::state::AccountTarget {
                            controller: engine.clone(),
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
        if let Some(owner) = self
            .sidebar_owner
            .as_ref()
            .and_then(|owner| owner.upgrade())
        {
            cx.defer(move |cx| {
                owner.update(cx, |owner, cx| {
                    owner.request_remove_account_computer(page, computer, cx)
                })
            });
            return;
        }
        let shells = std::iter::once(&*self).chain(
            self.computers
                .remote()
                .iter()
                .map(|workspace| workspace.surface.read(cx)),
        );
        if let Some(message) = shells
            .filter(|shell| shell.is_account_computer(&computer.environment, &computer.subject, cx))
            .find_map(|shell| shell.unsent_work("removing this computer", cx))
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
        if let Some(owner) = self.sidebar_owner.clone() {
            let environment = environment.to_owned();
            let subject = subject.to_owned();
            cx.defer(move |cx| {
                let _ = owner.update(cx, |owner, cx| {
                    owner.account_computer_removed(&environment, &subject, cx)
                });
            });
            return;
        }
        self.computers.forget_pending_account(environment, subject);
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
            let shell = workspace.surface.read(cx);
            if !shell.is_account_computer(environment, subject, cx) {
                return true;
            }
            if shell.unsent_work("removing this computer", cx).is_some() {
                workspace.removed = true;
                return true;
            }
            false
        });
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
                            crate::computers::is_this_computer(source.state.entity_id(), cx)
                        })
                        .filter_map(|source| {
                            let state = source.state.read(cx);
                            Some((
                                source.state.clone(),
                                state.cloud_account.as_ref()?["user"]["id"]
                                    .as_str()?
                                    .to_owned(),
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
                        if current
                            .cloud_account
                            .as_ref()
                            .and_then(|account| account["user"]["id"].as_str())
                            != Some(subject.as_str())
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
                                        && target.controller.same_connection(&engine)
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
        if self.sidebar_owner.is_some() {
            return true;
        }
        self.persist_computers(cx);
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
            .map(|view| (self.state.clone(), view.read(cx).composer.clone()));
        std::iter::once((self.state.clone(), self.chat.composer.clone()))
            .chain(side_chats)
            .chain(cloud_chats)
            .find_map(|(state, composer)| Some((state, composer.read(cx).unsent_input_key(cx)?)))
    }
}

impl Shell {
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
                self.zapper_ui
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
                self.zapper_ui.page.is_some() || self.zapper_ui.dialog.is_some(),
                "A Zapper form",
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
        Some(
            match state.read(cx).chats.iter().find(|chat| chat.id == drafted) {
                Some(chat) => format!(
                    "\"{}\" has an unsent draft. Send or clear it before {action}.",
                    chat.title.as_deref().unwrap_or("New session")
                ),
                None => format!(
                    "A chat on this computer has an unsent draft. Send or clear it before {action}."
                ),
            },
        )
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
        let shell = workspace.surface.read(cx);
        if let Some(message) = shell.unsent_work("removing this computer", cx) {
            self.computers.focus_key(key);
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
            let state = workspace.state.clone();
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

    pub(in crate::shell) fn persist_computers(&mut self, cx: &mut Context<Self>) {
        if self.sidebar_owner.is_some() || !self.computers.saved.loaded {
            return;
        }
        self.cache_computer_chats(cx);
        let Some(bytes) = self.computers.encode(cx) else {
            return;
        };
        let digest = Sha256::digest(&bytes).into();
        if self.computers.saved.digest == Some(digest) {
            return;
        }
        self.computers.saved.digest = Some(digest);
        self.computers.saved.data = Some(bytes.clone());
        let root = self.boot.data_dir.clone();
        self.computers.saved.save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let outcome = cx
                .background_executor()
                .spawn(async move { saved::write(&root, &bytes) })
                .await;
            if outcome.is_err() {
                let _ = this.update(cx, |shell, cx| {
                    shell.computers.saved.digest = None;
                    crate::toast::error(cx, "Computer connections could not be saved.");
                });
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
