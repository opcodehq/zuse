//! Project entry point with native local selection and remote folder navigation.
use super::*;
use crate::localization::message as tr;
use gpui::{Div, Stateful};
use zuse_i18n::messages as msg;
use zuse_protocol::{Device, Space, project_creation::*};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Choose,
    Clone,
    Create,
}

pub(super) struct ProjectSetup {
    // Keep folder browsing, creation RPCs and the resulting checkout on
    // the same engine even if the user changes conversations.
    owner: Entity<AppState>,
    /// Opened for a chat on another computer: it stays on that engine.
    pinned: bool,
    generation: String,
    pub(super) device: Option<Device>,
    mode: Mode,
    /// Cloning: a repository or URL is chosen and the destination is next.
    clone_confirm: bool,
    active: usize,
    /// A row is highlighted by the keyboard or pointer; until then Enter
    /// completes the step.
    navigating: bool,
    query: Entity<ComposerInput>,
    pub(super) name: Entity<ComposerInput>,
    pub(super) parent: Entity<ComposerInput>,
    url: Entity<ComposerInput>,
    template: ProjectTemplate,
    publish: bool,
    github: Loadable<GithubProjectStatus>,
    repositories: Loadable<GithubProjectRepositories>,
    busy: bool,
    error: Option<String>,
    focus_pending: bool,
    focus: gpui::FocusHandle,
    scroll: gpui::ScrollHandle,
    _events: Vec<Subscription>,
    parent_task: Option<Task<()>>,
    folder_task: Option<Task<()>>,
    github_task: Option<Task<()>>,
}

impl Shell {
    pub(super) fn clone_missing_project(&mut self, cx: &mut Context<Self>) {
        let key = self.chat_surface.read(cx).computer_key();
        let Some(owner) = self.computers.client_of(&key) else {
            return;
        };
        let state = owner.read(cx);
        let Some(repository) = state.missing_repository.clone() else {
            return;
        };
        let device = state.effective_device_id();
        self.open_project_setup_on(owner, device, cx);
        self.project_mode(Mode::Clone, cx);
        self.project_continue_with_url(repository.clone_url, cx);
    }

    pub(super) fn open_project_setup(&mut self, device: Option<String>, cx: &mut Context<Self>) {
        let owner = device
            .as_deref()
            .map(|id| self.project_owner_for(id, cx))
            .unwrap_or_else(|| self.state.clone());
        self.open_project_setup_with_owner(owner, device, false, cx);
    }

    pub(super) fn project_owner(&self) -> &Entity<AppState> {
        self.project_setup
            .as_ref()
            .or(self.project_parent_setup.as_ref())
            .map(|setup| &setup.owner)
            .or(self.add_space.as_ref().and_then(|flow| flow.owner.as_ref()))
            .unwrap_or(&self.state)
    }

    pub(super) fn open_project_setup_on(
        &mut self,
        owner: Entity<AppState>,
        device: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let pinned = owner != self.state;
        self.open_project_setup_with_owner(owner, device, pinned, cx);
    }

    fn open_project_setup_with_owner(
        &mut self,
        owner: Entity<AppState>,
        device: Option<String>,
        pinned: bool,
        cx: &mut Context<Self>,
    ) {
        self.project_parent_setup = None;
        self.open_add_space_browser(cx);
        let state = owner.read(cx);
        let device_id = device.or_else(|| state.local_device_id.clone());
        let device = device_id.and_then(|id| {
            state
                .devices
                .iter()
                .find(|d| d.id == id)
                .cloned()
                .or_else(|| {
                    Some(Device {
                        id,
                        name: "Connected computer".into(),
                        platform: String::new(),
                        last_seen_at: None,
                        created_at: None,
                        version: None,
                        cursor_sdk_version: None,
                        capabilities: Vec::new(),
                    })
                })
        });
        let query = cx.new(|cx| {
            ComposerInput::with_context("Find a project or action…", "PaletteSearch", cx)
        });
        let name = cx.new(|cx| {
            ComposerInput::with_context("Project name", "ProjectForm", cx).with_single_line()
        });
        let parent = cx.new(|cx| {
            ComposerInput::with_context("Parent folder", "ProjectForm", cx).with_single_line()
        });
        let url = cx.new(|cx| {
            ComposerInput::with_context(
                "https://github.com/owner/repository.git",
                "ProjectForm",
                cx,
            )
            .with_single_line()
        });
        let events = [&query, &name, &parent, &url]
            .into_iter()
            .map(|input| {
                cx.subscribe(input, |this: &mut Shell, input, event, cx| {
                    if matches!(event, ComposerInputEvent::Edited) {
                        if let Some(setup) = &mut this.project_setup {
                            // Only typing in the header moves the highlight; a
                            // field reset by a computer pick must not.
                            if Self::project_header_input(setup) == &input {
                                setup.active = 0;
                                setup.navigating = false;
                            }
                            setup.error = None;
                        }
                        cx.notify();
                    }
                })
            })
            .collect();
        self.project_setup = Some(ProjectSetup {
            pinned,
            owner,
            generation: uuid::Uuid::new_v4().to_string(),
            device,
            mode: Mode::Choose,
            clone_confirm: false,
            active: 0,
            navigating: false,
            query,
            name,
            parent,
            url,
            template: ProjectTemplate::Empty,
            publish: false,
            github: Loadable::Idle,
            repositories: Loadable::Idle,
            busy: false,
            error: None,
            focus_pending: true,
            focus: cx.focus_handle(),
            scroll: gpui::ScrollHandle::new(),
            _events: events,
            parent_task: None,
            folder_task: None,
            github_task: None,
        });
        self.load_project_parent(cx);
        cx.notify();
    }

    fn project_setup_generation(&mut self, generation: &str) -> Option<&mut ProjectSetup> {
        if let Some(setup) = self
            .project_setup
            .as_mut()
            .filter(|s| s.generation == generation)
        {
            return Some(setup);
        }
        self.project_parent_setup
            .as_mut()
            .filter(|s| s.generation == generation)
    }

    pub(super) fn resume_project_setup(&mut self, mut setup: ProjectSetup, cx: &mut Context<Self>) {
        setup.focus_pending = true;
        self.project_setup = Some(setup);
        cx.notify();
    }

    fn project_params(&self, mut params: serde_json::Value, cx: &App) -> serde_json::Value {
        if let Some(device) = self.project_setup.as_ref().and_then(|s| s.device.as_ref())
            && self.project_owner().read(cx).local_device_id.as_deref() != Some(device.id.as_str())
        {
            params["targetDeviceId"] = device.id.clone().into();
        }
        params
    }

    fn load_project_parent(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.project_owner().read(cx).engine().cloned() else {
            return;
        };
        let params = self.project_params(serde_json::json!({}), cx);
        let Some(setup) = self.project_setup.as_ref() else {
            return;
        };
        let generation = setup.generation.clone();
        if let Some(device) = &setup.device {
            let id = device.id.clone();
            self.project_owner()
                .update(cx, |state, cx| state.watch_project_creations(id, cx));
        }
        let task = cx.spawn(async move |this, cx| {
            let result = engine.client().call_as::<String>(DEFAULT_PARENT, params).await;
            this.update(cx, |shell, cx| {
                let Some(setup) = shell.project_setup_generation(&generation) else { return; };
                match result {
                    Ok(parent) if setup.parent.read(cx).is_empty() => setup.parent.update(cx, |input, cx| input.set_text(parent, cx)),
                    Ok(_) => {},
                    Err(_) => setup.error = Some("Could not load the default folder. Enter a parent folder on the selected computer.".into()),
                }
                cx.notify();
            }).ok();
        });
        if let Some(setup) = self.project_setup.as_mut() {
            setup.parent_task = Some(task);
        }
    }

    pub(super) fn project_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if let Some(setup) = &mut self.project_setup {
            setup.folder_task = None;
            setup.mode = mode;
            setup.clone_confirm = false;
            setup.active = 0;
            setup.navigating = false;
            setup.error = None;
            setup.focus_pending = true;
            setup
                .name
                .update(cx, |input, cx| input.set_placeholder("Project name", cx));
            setup.query.update(cx, |input, cx| {
                input.set_text("", cx);
                input.set_placeholder(
                    if mode == Mode::Clone {
                        "Search your repositories or paste a Git URL…"
                    } else {
                        "Find a project or action…"
                    },
                    cx,
                );
            });
        }
        if mode != Mode::Choose {
            self.load_project_github(1, cx);
        }
        cx.notify();
    }

    fn load_project_github(&mut self, page: u32, cx: &mut Context<Self>) {
        let Some(engine) = self.project_owner().read(cx).engine().cloned() else {
            return;
        };
        let status_params = self.project_params(serde_json::json!({}), cx);
        let repo_params = self.project_params(serde_json::json!({"page": page}), cx);
        let Some(setup) = self.project_setup.as_mut() else {
            return;
        };
        let generation = setup.generation.clone();
        if page == 1 {
            setup.github = Loadable::Loading;
            setup.repositories = Loadable::Loading;
        }
        setup.github_task = Some(cx.spawn(async move |this, cx| {
            let status = engine
                .client()
                .call_as::<GithubProjectStatus>(GITHUB_STATUS, status_params)
                .await;
            let authenticated = status.as_ref().is_ok_and(|s| s.authenticated);
            if this
                .update(cx, |shell, cx| {
                    if let Some(setup) = shell.project_setup_generation(&generation) {
                        setup.github = match status {
                            Ok(s) => Loadable::Ready(s),
                            Err(_) => Loadable::Error(
                                "GitHub could not be reached on this computer.".into(),
                            ),
                        };
                        if !authenticated {
                            setup.repositories = Loadable::Idle;
                        }
                        cx.notify();
                    }
                })
                .is_err()
            {
                return;
            }
            if !authenticated {
                return;
            }
            let result = engine
                .client()
                .call_as::<GithubProjectRepositories>(GITHUB_REPOS, repo_params)
                .await;
            this.update(cx, |shell, cx| {
                let Some(setup) = shell.project_setup_generation(&generation) else {
                    return;
                };
                setup.repositories = match result {
                    Ok(mut result) => {
                        if page > 1 {
                            if let Loadable::Ready(previous) = &setup.repositories {
                                let mut repos = previous.repositories.clone();
                                repos.extend(result.repositories.into_iter().filter(|r| {
                                    !previous
                                        .repositories
                                        .iter()
                                        .any(|p| p.name_with_owner == r.name_with_owner)
                                }));
                                result.repositories = repos;
                            }
                        }
                        Loadable::Ready(result)
                    }
                    Err(_) => Loadable::Error(
                        "Could not load repositories. Check GitHub access and retry.".into(),
                    ),
                };
                cx.notify();
            })
            .ok();
        }));
    }

    /// The engine that adds projects on `device`: the connected computer whose
    /// own device it is, else this computer's (which reaches the others that
    /// share its workspace).
    pub(super) fn project_owner_for(&self, device: &str, cx: &App) -> Entity<AppState> {
        if self.state.read(cx).devices.iter().any(|d| d.id == device) {
            return self.state.clone();
        }
        self.project_other_computers(cx)
            .into_iter()
            .find(|(_, own)| own.id == device)
            .map_or_else(|| self.state.clone(), |(client, _)| client)
    }

    /// This computer, the ones its account reaches and the ones connected
    /// directly (WSL, paired), each once.
    pub(super) fn open_t3_import(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let now = Utc::now();
        let local = state.local_device_id.as_deref();
        let mut computers: Vec<_> = state
            .devices
            .iter()
            .filter(|d| Some(d.id.as_str()) == local || state.device_online(&d.id, now))
            .map(|d| (self.state.clone(), d.clone()))
            .collect();
        computers.sort_by_key(|(_, d)| Some(d.id.as_str()) != local);
        for (client, device) in self.project_other_computers(cx) {
            match computers.iter_mut().find(|(_, d)| d.id == device.id) {
                // Its own connection does not depend on the account.
                Some(known) if known.0 == self.state && Some(device.id.as_str()) != local => {
                    *known = (client, device)
                }
                Some(_) => {}
                None => computers.push((client, device)),
            }
        }
        // A team workspace leaves the others out, so the dialog names them.
        let team = self.foreground_organization.is_some() && !self.elsewhere();
        let personal = team.then(|| {
            self.connected_routed_computers(cx)
                .into_iter()
                .filter(|device| !computers.iter().any(|(_, shown)| shown.id == device.id))
                .map(|device| device.name)
                .collect()
        });
        let computers = computers
            .into_iter()
            .map(|(state, device)| crate::t3_import::Computer {
                name: if device.name.is_empty() {
                    "This computer".into()
                } else {
                    device.name
                },
                device: device.id,
                state,
            })
            .collect();
        self.t3_import
            .update(cx, |import, cx| import.open(computers, personal, cx));
    }

    /// This window shows another computer.
    fn elsewhere(&self) -> bool {
        self.boot.target.is_some() && self.boot.wsl_only().is_none()
    }

    /// Computers with an engine of their own (WSL, paired) that are connected
    /// now, each with its own device. Empty for a window that is itself
    /// another computer's.
    pub(super) fn project_other_computers(&self, cx: &App) -> Vec<(Entity<AppState>, Device)> {
        if self.elsewhere() || self.foreground_organization.is_some() {
            return Vec::new();
        }
        self.computers
            .remote()
            .iter()
            .filter_map(|computer| self.connected_remote(computer, cx))
            .collect()
    }

    /// The user's other computers (WSL, paired, account) that are connected
    /// now. An Intern's cloud computer has no routes and is not one of them.
    fn connected_routed_computers(&self, cx: &App) -> Vec<Device> {
        self.computers
            .remote()
            .iter()
            .filter(|computer| computer.recipe.routes().is_some())
            .filter_map(|computer| {
                self.connected_remote(computer, cx)
                    .map(|(_, device)| device)
            })
            .collect()
    }

    /// One remote computer's client and device, if it is connected.
    fn connected_remote(
        &self,
        computer: &crate::computers::RemoteComputer,
        cx: &App,
    ) -> Option<(Entity<AppState>, Device)> {
        if computer.removed || computer.health(cx) != crate::computers::Health::Connected {
            return None;
        }
        let state = computer.client.read(cx);
        let id = state.local_device_id.clone()?;
        let known = state.devices.iter().find(|device| device.id == id);
        let mut device = known.cloned().unwrap_or_else(|| Device {
            id,
            name: String::new(),
            platform: String::new(),
            last_seen_at: None,
            created_at: None,
            version: None,
            cursor_sdk_version: None,
            capabilities: Vec::new(),
        });
        // A distribution reports Windows' host name; say which it is.
        if device.name.is_empty() || computer.recipe.wsl().is_some() {
            device.name = computer.label.clone();
        }
        Some((computer.client.clone(), device))
    }

    /// Open a folder the system picker returned. One inside a WSL
    /// distribution belongs to that distribution's engine, under its Linux
    /// path. `Err`: why it cannot open now.
    fn open_picked_folder(
        &mut self,
        device: Device,
        path: String,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let Some(inside) = zuse_wsl::parse_unc(&path) else {
            self.open_native_project_folder(device, path, cx);
            return Ok(());
        };
        let (owner, device) = self.wsl_folder_owner(&inside.distro, cx)?;
        if let Some(flow) = self.add_space.as_mut() {
            flow.owner = Some(owner);
        }
        self.open_native_project_folder(device, inside.path, cx);
        Ok(())
    }

    fn wsl_folder_owner(
        &self,
        distro: &str,
        cx: &App,
    ) -> Result<(Entity<AppState>, Device), String> {
        if self.foreground_organization.is_some() {
            return Err("WSL belongs to your personal workspace. Switch to it first.".into());
        }
        if self
            .boot
            .wsl_only_distro()
            .is_some_and(|own| own.eq_ignore_ascii_case(distro))
        {
            let state = self.state.read(cx);
            return state
                .devices
                .iter()
                .find(|device| Some(&device.id) == state.local_device_id.as_ref())
                .map(|device| (self.state.clone(), device.clone()))
                .ok_or_else(|| {
                    format!("{distro} is still starting. Open the folder again in a moment.")
                });
        }
        let computer = self
            .computers
            .remote()
            .iter()
            .filter(|computer| !computer.removed)
            .find(|computer| {
                computer
                    .recipe
                    .wsl()
                    .is_some_and(|own| own.eq_ignore_ascii_case(distro))
            })
            .ok_or_else(|| {
                format!(
                    "That folder is inside {distro}. Turn on WSL with {distro} in Settings, \
                     Remote access, then open it again."
                )
            })?;
        let client = &computer.client;
        self.project_other_computers(cx)
            .into_iter()
            .find(|(other, _)| other == client)
            .ok_or_else(|| {
                format!("{distro} is still starting. Open the folder again in a moment.")
            })
    }

    fn project_uses_native_folders(&self, cx: &App) -> bool {
        self.boot.shares_this_disk()
            && self.project_owner() == &self.state
            && self
                .project_setup
                .as_ref()
                .and_then(|s| s.device.as_ref())
                .is_some_and(|device| {
                    self.project_owner().read(cx).local_device_id.as_deref()
                        == Some(device.id.as_str())
                })
    }

    fn project_choose_local_folder(&mut self, parent: bool, cx: &mut Context<Self>) {
        let Some(setup) = self.project_setup.as_mut() else {
            return;
        };
        if setup.busy || setup.folder_task.is_some() {
            return;
        }
        let generation = setup.generation.clone();
        let device = setup.device.clone();
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(
                if parent {
                    "Choose Project Location"
                } else {
                    "Open Project Folder"
                }
                .into(),
            ),
        });
        setup.folder_task = Some(cx.spawn(async move |this, cx| {
            let result = receiver.await;
            let _ = this.update(cx, |shell, cx| {
                let Some(setup) = shell.project_setup.as_mut().filter(|s| {
                    s.generation == generation
                        && s.device.as_ref().map(|d| &d.id) == device.as_ref().map(|d| &d.id)
                }) else {
                    return;
                };
                setup.folder_task = None;
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.into_iter().next() {
                            let path = path.to_string_lossy().into_owned();
                            if parent && zuse_wsl::parse_unc(&path).is_some() {
                                // git and the new project run on the chosen
                                // computer; choose the distribution instead.
                                setup.error = Some(
                                    "That folder is inside WSL. Choose WSL as the computer first."
                                        .into(),
                                );
                                setup.focus_pending = true;
                            } else if parent {
                                setup
                                    .parent
                                    .update(cx, |input, cx| input.set_text(path, cx));
                                setup.error = None;
                                setup.focus_pending = true;
                            } else if let Some(device) = device {
                                let setup = shell.project_setup.take();
                                if let Err(error) = shell.open_picked_folder(device, path, cx) {
                                    shell.project_setup = setup;
                                    if let Some(setup) = &mut shell.project_setup {
                                        setup.error = Some(error);
                                        setup.focus_pending = true;
                                    }
                                }
                            }
                        }
                    }
                    Ok(Err(error)) => setup.error = Some(error.to_string()),
                    Ok(Ok(None)) | Err(_) => setup.focus_pending = true,
                }
                cx.notify();
            });
        }));
    }

    /// Onboarding's "Add a folder on this computer": the system folder
    /// picker, then the same project creation as Open Project Folder.
    /// Cancelling leaves nothing open behind onboarding.
    pub(super) fn add_folder_from_onboarding(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open Project Folder".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let path = path.to_string_lossy().into_owned();
            let _ = this.update(cx, |shell, cx| {
                shell.open_project_setup(None, cx);
                let device = shell.project_setup.take().and_then(|setup| setup.device);
                match device {
                    Some(device) => {
                        if let Err(error) = shell.open_picked_folder(device, path, cx) {
                            shell.add_space = None;
                            crate::toast::error(cx, error);
                        }
                    }
                    None => shell.add_space = None,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn project_browse_parent(&mut self, cx: &mut Context<Self>) {
        if self.project_uses_native_folders(cx) {
            self.project_choose_local_folder(true, cx);
            return;
        }
        if self.project_setup.as_ref().is_some_and(|s| s.busy) {
            return;
        }
        let Some(setup) = self.project_setup.take() else {
            return;
        };
        let device = setup.device.clone();
        let path = setup.parent.read(cx).text().trim().to_owned();
        self.project_parent_setup = Some(setup);
        if let Some(device) = device {
            self.add_space_pick_device(device, cx);
            self.add_space_goto_location("Projects".into(), (!path.is_empty()).then_some(path), cx);
        }
        cx.notify();
    }

    fn project_open_folder(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        if self.project_uses_native_folders(cx) {
            self.project_choose_local_folder(false, cx);
            return;
        }
        let setup = self.project_setup.take();
        let owner = setup.as_ref().map(|setup| setup.owner.clone());
        if let Some(flow) = self.add_space.as_mut() {
            flow.owner = owner;
        }
        if let Some(device) = setup.and_then(|setup| setup.device) {
            self.add_space_pick_device(device, cx);
            self.add_space_goto_location(
                if path.is_some() { "Projects" } else { "Home" }.into(),
                path,
                cx,
            );
        }
    }

    fn project_choose_repository(
        &mut self,
        repository: GithubProjectRepository,
        cx: &mut Context<Self>,
    ) {
        if let Some(setup) = &mut self.project_setup {
            setup
                .url
                .update(cx, |input, cx| input.set_text(repository.https_url, cx));
            let name = repository
                .name_with_owner
                .rsplit('/')
                .next()
                .unwrap_or("project")
                .to_owned();
            setup.name.update(cx, |input, cx| input.set_text(name, cx));
            setup.error = None;
        }
        self.project_enter_clone_confirm(cx);
    }

    pub(super) fn submit_project_creation(&mut self, cx: &mut Context<Self>) {
        let owner = self.project_owner().clone();
        let Some(engine) = owner.read(cx).engine().cloned() else {
            return;
        };
        let Some(setup) = self.project_setup.as_ref().filter(|s| !s.busy) else {
            return;
        };
        let name = setup.name.read(cx).text().trim().to_owned();
        let url = setup.clone_url(cx);
        let name = if name.is_empty() && setup.mode == Mode::Clone {
            clone_name(&url)
        } else {
            name
        };
        let request = StartProjectCreation {
            id: setup.generation.clone(),
            name,
            parent: setup.parent.read(cx).text().trim().into(),
            source: if setup.mode == Mode::Clone {
                ProjectSource::Clone { url }
            } else {
                ProjectSource::Create {
                    template: setup.template,
                    publish: setup.publish,
                }
            },
        };
        let generation = setup.generation.clone();
        let params = self.project_params(serde_json::to_value(request).unwrap(), cx);
        if let Some(setup) = &mut self.project_setup {
            setup.busy = true;
            setup.error = None;
        }
        cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call_as::<ProjectCreation>(START, params)
                .await;
            this.update(cx, |shell, cx| {
                match result {
                    Ok(operation) => {
                        owner.update(cx, |state, cx| {
                            let ops = state
                                .project_creations
                                .entry(operation.device_id.clone())
                                .or_default();
                            if !ops.iter().any(|op| op.id == operation.id) {
                                ops.push(operation.clone());
                            }
                            if !state.spaces.iter().any(|s| s.id == operation.id) {
                                state.spaces.push(Space {
                                    id: operation.id.clone(),
                                    device_id: operation.device_id.clone(),
                                    path: operation.destination.clone(),
                                    name: Some(operation.request.name.clone()),
                                    git_detected: true,
                                    git_checked_at: None,
                                    checkout_id: None,
                                    repository_id: None,
                                    remote_repository: None,
                                    created_at: chrono::Utc::now(),
                                });
                            }
                            AppState::apply_clone_remotes(
                                &mut state.spaces,
                                &state.project_creations,
                            );
                            cx.notify();
                        });
                        if shell
                            .project_setup
                            .as_ref()
                            .is_some_and(|s| s.generation == generation)
                        {
                            shell.close_add_space(cx);
                            shell.land_in_owned_space(&owner, operation.id, cx);
                        }
                    }
                    Err(error) => {
                        if let Some(setup) = shell.project_setup_generation(&generation) {
                            setup.busy = false;
                            setup.error = Some(error.to_string());
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn project_action_rows(&self, cx: &App) -> Vec<SetupRow> {
        let Some(setup) = &self.project_setup else {
            return Vec::new();
        };
        let query = setup.query.read(cx).text().to_lowercase();
        let matches = |text: &str| {
            let text = text.to_lowercase();
            query.split_whitespace().all(|q| text.contains(q))
        };
        let mut rows: Vec<SetupRow> = [SetupRow::Open, SetupRow::Clone, SetupRow::Create]
            .into_iter()
            .filter(|row| {
                let (_, title, hint) = row.action();
                matches(&format!("{title} {hint}"))
            })
            .collect();
        // Opening, cloning and the project list all follow the chosen computer.
        // Keep computers above the project list so switching machines is
        // visible without scrolling past existing projects.
        let local = self.state.read(cx).local_device_id.clone();
        rows.extend(
            self.project_computers(cx)
                .into_iter()
                .filter(|d| {
                    let label = if local.as_deref() == Some(d.id.as_str()) {
                        "This computer"
                    } else {
                        d.name.as_str()
                    };
                    matches(label)
                })
                .map(SetupRow::Computer),
        );
        let mut spaces: Vec<_> = setup
            .owner
            .read(cx)
            .spaces
            .iter()
            .filter(|s| Some(s.device_id.as_str()) == setup.device.as_ref().map(|d| d.id.as_str()))
            .filter(|s| matches(&format!("{} {}", s.display_name(), s.path)))
            .collect();
        spaces.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        rows.extend(spaces.into_iter().take(12).map(|s| SetupRow::Project {
            id: s.id.clone(),
            name: s.display_name().to_string(),
            path: s.path.clone(),
        }));
        rows
    }

    fn project_setup_hover(&mut self, active: usize, cx: &mut Context<Self>) {
        if let Some(setup) = &mut self.project_setup
            && (setup.active != active || !setup.navigating)
        {
            setup.active = active;
            setup.navigating = true;
            cx.notify();
        }
    }

    fn project_pick_action(&mut self, row: SetupRow, cx: &mut Context<Self>) {
        match row {
            SetupRow::Project { id, .. } => {
                let owner = self.project_owner().clone();
                self.close_add_space(cx);
                self.land_in_owned_space(&owner, id, cx);
            }
            SetupRow::Open => self.project_open_folder(None, cx),
            SetupRow::Clone => self.project_mode(Mode::Clone, cx),
            SetupRow::Create => self.project_mode(Mode::Create, cx),
            SetupRow::Computer(device) => self.project_pick_host(device, cx),
        }
    }

    /// Moves the setup to another computer, keeping the step and the name.
    fn project_pick_host(&mut self, device: Device, cx: &mut Context<Self>) {
        let owner = self.project_owner_for(&device.id, cx);
        let Some(setup) = &mut self.project_setup else {
            return;
        };
        let owner = if setup.pinned {
            setup.owner.clone()
        } else {
            owner
        };
        if setup.device.as_ref().is_some_and(|d| d.id == device.id) {
            return;
        }
        let id = device.id.clone();
        setup.folder_task = None;
        setup.owner = owner;
        setup.device = Some(device);
        setup.generation = uuid::Uuid::new_v4().to_string();
        setup.github = Loadable::Idle;
        setup.repositories = Loadable::Idle;
        setup.error = None;
        let mode = setup.mode;
        setup.parent.update(cx, |input, cx| input.set_text("", cx));
        self.load_project_parent(cx);
        if mode == Mode::Choose {
            // The project list changed under the highlight; keep it on the computer.
            let index = self
                .project_action_rows(cx)
                .iter()
                .position(|row| matches!(row, SetupRow::Computer(d) if d.id == id));
            if let (Some(setup), Some(index)) = (&mut self.project_setup, index) {
                setup.active = index;
            }
        } else {
            self.load_project_github(1, cx);
        }
        cx.notify();
    }

    /// Steps back: from the clone destination to the repository search, else
    /// to the project actions.
    fn project_back(&mut self, cx: &mut Context<Self>) {
        let Some(setup) = &mut self.project_setup else {
            return;
        };
        if setup.mode == Mode::Clone && setup.clone_confirm {
            setup.clone_confirm = false;
            setup.active = 0;
            setup.navigating = false;
            setup.error = None;
            setup.focus_pending = true;
            cx.notify();
        } else if setup.pinned {
            // The general project palette belongs to the local shell.
            self.close_add_space(cx);
        } else {
            self.project_mode(Mode::Choose, cx);
        }
    }

    /// The input the current step types into.
    fn project_header_input(setup: &ProjectSetup) -> &Entity<ComposerInput> {
        match setup.mode {
            Mode::Create => &setup.name,
            Mode::Clone if setup.clone_confirm => &setup.name,
            _ => &setup.query,
        }
    }

    /// Other computers that are online; the computer choice only appears with them.
    fn project_computers(&self, cx: &App) -> Vec<Device> {
        let Some(setup) = &self.project_setup else {
            return Vec::new();
        };
        let (base, others) = if setup.pinned {
            (&setup.owner, Vec::new())
        } else {
            (&self.state, self.project_other_computers(cx))
        };
        let state = base.read(cx);
        let now = Utc::now();
        let current = setup.device.as_ref().map(|d| d.id.as_str());
        let local = state.local_device_id.as_deref();
        let mut devices: Vec<Device> = state
            .devices
            .iter()
            .filter(|d| {
                Some(d.id.as_str()) == local
                    || Some(d.id.as_str()) == current
                    || state.device_online(&d.id, now)
            })
            .cloned()
            .collect();
        for (_, device) in others {
            if !devices.iter().any(|known| known.id == device.id) {
                devices.push(device);
            }
        }
        if devices.iter().all(|d| Some(d.id.as_str()) == local) {
            return Vec::new();
        }
        devices
    }

    /// The selectable rows under the header, in keyboard order.
    fn project_form_rows(&self, cx: &App) -> Vec<FormRow> {
        let Some(setup) = &self.project_setup else {
            return Vec::new();
        };
        let mut rows = Vec::new();
        match setup.mode {
            Mode::Choose => return rows,
            Mode::Clone if !setup.clone_confirm => {
                let query = setup.query.read(cx).text().trim().to_owned();
                if looks_like_git_url(&query) {
                    rows.push(FormRow::Url(query));
                } else {
                    rows.extend(
                        setup
                            .matching_repositories(cx)
                            .into_iter()
                            .map(FormRow::Repo),
                    );
                    if let Some(page) = setup.repositories.ready().and_then(|r| r.next_page) {
                        rows.push(FormRow::More(page));
                    }
                }
                return rows;
            }
            Mode::Create => {
                rows.extend(TEMPLATES.iter().map(|(t, ..)| FormRow::Template(*t)));
                rows.push(FormRow::Publish);
            }
            Mode::Clone => {}
        }
        rows.push(FormRow::Location);
        rows.extend(
            self.project_computers(cx)
                .into_iter()
                .map(FormRow::Computer),
        );
        rows
    }

    fn project_activate_row(&mut self, row: FormRow, cx: &mut Context<Self>) {
        match row {
            FormRow::Template(template) => {
                if let Some(setup) = &mut self.project_setup {
                    setup.template = template;
                }
            }
            FormRow::Publish => {
                let Some(setup) = &mut self.project_setup else {
                    return;
                };
                match &setup.github {
                    Loadable::Ready(s) if s.authenticated => setup.publish = !setup.publish,
                    Loadable::Loading => {}
                    _ => self.load_project_github(1, cx),
                }
            }
            FormRow::Location => self.project_browse_parent(cx),
            FormRow::Computer(device) => self.project_pick_host(device, cx),
            FormRow::Repo(repo) => self.project_choose_repository(repo, cx),
            FormRow::Url(url) => self.project_continue_with_url(url, cx),
            FormRow::More(page) => self.load_project_github(page, cx),
        }
        cx.notify();
    }

    pub(super) fn project_continue_with_url(&mut self, url: String, cx: &mut Context<Self>) {
        let Some(setup) = &mut self.project_setup else {
            return;
        };
        let name = clone_name(&url);
        setup.url.update(cx, |input, cx| input.set_text(url, cx));
        setup.name.update(cx, |input, cx| input.set_text(name, cx));
        self.project_enter_clone_confirm(cx);
    }

    fn project_enter_clone_confirm(&mut self, cx: &mut Context<Self>) {
        if let Some(setup) = &mut self.project_setup {
            setup.clone_confirm = true;
            setup.active = 0;
            setup.navigating = false;
            setup.error = None;
            setup.focus_pending = true;
            setup
                .name
                .update(cx, |input, cx| input.set_placeholder("Folder name", cx));
        }
        cx.notify();
    }

    /// Enter without a highlighted row: create, clone, or continue to the
    /// clone destination with the pasted URL or the first repository.
    fn project_primary(&mut self, cx: &mut Context<Self>) {
        let Some(setup) = &self.project_setup else {
            return;
        };
        if setup.mode == Mode::Clone && !setup.clone_confirm {
            let first = self
                .project_form_rows(cx)
                .into_iter()
                .find(|row| matches!(row, FormRow::Repo(_) | FormRow::Url(_)));
            if let Some(row) = first {
                self.project_activate_row(row, cx);
            }
            return;
        }
        self.submit_project_creation(cx);
    }

    pub(super) fn render_project_setup(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        let setup = self.project_setup.as_mut()?;
        if std::mem::take(&mut setup.focus_pending) {
            let input = Self::project_header_input(setup);
            window.focus(&input.focus_handle(cx), cx);
        }
        let mode = setup.mode;
        let focus = setup.focus.clone();
        let card = command_palette::cmd::card("project-setup", &focus, viewport, &theme)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_add_space(cx)))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                this.project_setup_key(event, window, cx)
            }));
        let (header, panel, footer) = if mode == Mode::Choose {
            self.render_project_picker(viewport, cx)
        } else {
            self.render_project_form(viewport, cx)
        };
        let card = card
            .child(header)
            .child(command_palette::cmd::panel(&theme).child(panel))
            .child(footer);
        Some(command_palette::palette_overlay(viewport, card))
    }

    /// The first step: actions and existing projects.
    fn render_project_picker(
        &mut self,
        viewport: gpui::Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> (Div, Stateful<Div>, Div) {
        let theme = Theme::of(cx).for_popup();
        let empty = || (div(), div().id("project-setup-results"), div());
        let Some(setup) = self.project_setup.as_ref() else {
            return empty();
        };
        let active = setup.active;
        let query = setup.query.clone();
        let scroll = setup.scroll.clone();
        let current_device = setup.device.as_ref().map(|d| d.id.clone());
        let current_device_name = setup.device.as_ref().map(|d| d.name.clone());
        let local_id = self.state.read(cx).local_device_id.clone();
        let start_heading = match (&current_device, &current_device_name) {
            (Some(id), Some(name))
                if local_id.as_deref() != Some(id.as_str()) && !name.is_empty() =>
            {
                format!("Start on {name}")
            }
            _ => "Start".to_owned(),
        };
        let filter = query.read(cx).text().to_string();
        let creations = current_device
            .as_ref()
            .and_then(|id| self.project_owner().read(cx).project_creations.get(id))
            .cloned()
            .unwrap_or_default();
        let mut items: Vec<AnyElement> = Vec::new();
        let mut first_project = true;
        let mut first_computer = true;
        for (ix, entry) in self.project_action_rows(cx).into_iter().enumerate() {
            if ix == 0 && !matches!(entry, SetupRow::Project { .. } | SetupRow::Computer(_)) {
                items.push(
                    command_palette::cmd::group_label(&theme, &start_heading).into_any_element(),
                );
            }
            let row = command_palette::cmd::row(&theme, ix == active, ("project-setup-row", ix))
                .on_mouse_move(cx.listener(move |this, _: &gpui::MouseMoveEvent, _, cx| {
                    this.project_setup_hover(ix, cx)
                }));
            let row =
                match &entry {
                    SetupRow::Project { id, name, path } => {
                        if std::mem::take(&mut first_project) {
                            items.push(
                                command_palette::cmd::group_label(&theme, "Projects")
                                    .when(ix > 0, |el| el.mt(px(6.0)))
                                    .into_any_element(),
                            );
                        }
                        let op = creations.iter().find(|op| &op.destination == path);
                        row.child(command_palette::cmd::glyph(&theme, icons::PROJECT_DEFAULT))
                            .child(div().flex_none().max_w(px(220.0)).truncate().child(
                                popover::search_highlight(
                                    name.clone().into(),
                                    Some(&filter),
                                    &theme,
                                ),
                            ))
                            .child(command_palette::cmd::detail(&theme, path.clone()))
                            .children(op.and_then(|op| {
                                creation_badge(op, &theme, format!("setup-op-{id}"))
                            }))
                    }
                    SetupRow::Computer(d) => {
                        if std::mem::take(&mut first_computer) {
                            items.push(
                                command_palette::cmd::group_label(&theme, "Computer")
                                    .when(ix > 0, |el| el.mt(px(6.0)))
                                    .into_any_element(),
                            );
                        }
                        let current = current_device.as_deref() == Some(d.id.as_str());
                        let label = if local_id.as_deref() == Some(d.id.as_str()) {
                            "This computer".to_owned()
                        } else {
                            d.name.clone()
                        };
                        row.child(command_palette::cmd::glyph(
                            &theme,
                            spaces::device_glyph(&d.platform),
                        ))
                        .child(div().flex_1().min_w_0().truncate().child(
                            popover::search_highlight(label.into(), Some(&filter), &theme),
                        ))
                        .child(popover::radio_dot(&theme, current))
                    }
                    action => {
                        let (glyph, title, hint) = action.action();
                        row.child(command_palette::cmd::glyph(&theme, glyph))
                            .child(div().flex_none().child(popover::search_highlight(
                                title.into(),
                                Some(&filter),
                                &theme,
                            )))
                            .child(command_palette::cmd::detail(&theme, hint))
                    }
                };
            items.push(
                row.on_click(
                    cx.listener(move |this, _, _, cx| this.project_pick_action(entry.clone(), cx)),
                )
                .into_any_element(),
            );
        }
        if items.is_empty() {
            items.push(command_palette::cmd::empty(&theme, "Nothing matches").into_any_element());
        }
        let header = command_palette::cmd::header(
            &theme,
            command_palette::cmd::search_glyph(&theme),
            query.into_any_element(),
        );
        let panel =
            command_palette::cmd::list("project-setup-results", &scroll, viewport).children(items);
        let footer = command_palette::cmd::footer(&theme)
            .child(
                command_palette::cmd::hints()
                    .child(command_palette::cmd::hint(
                        &theme,
                        &[
                            command_palette::cmd::Key::Up,
                            command_palette::cmd::Key::Down,
                        ],
                        "Navigate",
                    ))
                    .child(command_palette::cmd::hint(
                        &theme,
                        &[command_palette::cmd::Key::Enter],
                        "Open",
                    )),
            )
            .child(command_palette::cmd::hint(
                &theme,
                &[command_palette::cmd::Key::Text("Esc".into())],
                "Close",
            ));
        (header, panel, footer)
    }

    /// Create, and both clone steps: the input names the project or
    /// searches repositories; a summary and options sit in the panel; every
    /// action and shortcut is in the footer.
    fn render_project_form(
        &mut self,
        viewport: gpui::Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> (Div, Stateful<Div>, Div) {
        let theme = Theme::of(cx).for_popup();
        let rows = self.project_form_rows(cx);
        let local_id = self.state.read(cx).local_device_id.clone();
        let Some(setup) = self.project_setup.as_ref() else {
            return (div(), div().id("project-form-results"), div());
        };
        let mode = setup.mode;
        let confirm = mode == Mode::Clone && setup.clone_confirm;
        let searching = mode == Mode::Clone && !confirm;
        let active = setup.active;
        let navigating = setup.navigating;
        let busy = setup.busy;
        let template = setup.template;
        let publish = setup.publish;
        let error = setup.error.clone();
        let scroll = setup.scroll.clone();
        let github = setup.github.clone();
        let github_ok = github.ready().is_some_and(|s| s.authenticated);
        let repos_loading = matches!(setup.repositories, Loadable::Loading);
        let repo_error = setup.repositories.error().map(str::to_owned);
        let input = Self::project_header_input(setup).clone();
        let device = setup.device.clone();
        let url = setup.clone_url(cx);
        let name_text = setup.name.read(cx).text().trim().to_owned();
        let parent_text = setup.parent.read(cx).text().trim().to_owned();
        let destination = (!parent_text.is_empty() && !name_text.is_empty()).then(|| {
            format!(
                "{}/{}",
                parent_text.trim_end_matches(['/', '\\']),
                name_text
            )
        });
        let on_device = device
            .as_ref()
            .filter(|d| local_id.as_deref() != Some(d.id.as_str()))
            .map(|d| format!(" on {}", d.name))
            .unwrap_or_default();
        let has_target = rows
            .iter()
            .any(|row| matches!(row, FormRow::Repo(_) | FormRow::Url(_)));
        let can_submit = !busy
            && if searching {
                has_target
            } else {
                destination.is_some() && (mode != Mode::Clone || !url.is_empty())
            };

        let mut items: Vec<AnyElement> = Vec::new();
        if !searching {
            let (glyph, title, detail) = if confirm {
                (
                    if url.contains("github.com") {
                        icons::SITE_GITHUB
                    } else {
                        icons::GLOBAL
                    },
                    repository_label(&url),
                    match &destination {
                        Some(path) => format!("Clones into {path}{on_device}"),
                        None => "Name the folder to clone into".into(),
                    },
                )
            } else {
                (
                    icons::FOLDER_ADD,
                    if name_text.is_empty() {
                        "New project".to_owned()
                    } else {
                        name_text.clone()
                    },
                    match &destination {
                        Some(path) => format!("Creates {path}{on_device}"),
                        None if parent_text.is_empty() => "Choose a location below".into(),
                        None => format!("Goes in {parent_text}{on_device}"),
                    },
                )
            };
            items.push(
                command_palette::cmd::group_label(
                    &theme,
                    if confirm { "Repository" } else { "Project" },
                )
                .into_any_element(),
            );
            items.push(
                div()
                    .min_h(px(40.0))
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .text_size(crate::typography::text_sm())
                    .child(command_palette::cmd::glyph(&theme, glyph))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().truncate().text_color(theme.text).child(title))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(crate::typography::text_xs())
                                    .text_color(theme.text_muted)
                                    .child(SensitiveText::new(detail)),
                            ),
                    )
                    .into_any_element(),
            );
            if let Some(error) = error.clone() {
                items.push(
                    div()
                        .mx(px(8.0))
                        .mb(px(4.0))
                        .flex()
                        .items_start()
                        .gap(px(8.0))
                        .text_size(crate::typography::text_xs())
                        .line_height(px(17.0))
                        .text_color(theme.danger)
                        .child(
                            icon(icons::DANGER_TRIANGLE)
                                .size(px(13.0))
                                .mt(px(2.0))
                                .flex_none()
                                .text_color(theme.danger),
                        )
                        .child(div().flex_1().min_w_0().child(SensitiveText::new(error)))
                        .into_any_element(),
                );
            }
        }

        let mut group: Option<&'static str> = None;
        for (ix, entry) in rows.iter().cloned().enumerate() {
            let heading = entry.group();
            if heading.is_some() && heading != group {
                items.push(
                    command_palette::cmd::group_label(&theme, heading.unwrap_or_default())
                        .when(!items.is_empty(), |el| el.mt(px(6.0)))
                        .into_any_element(),
                );
            }
            group = heading;
            let row = command_palette::cmd::row(
                &theme,
                navigating && ix == active,
                ("project-form-row", ix),
            )
            .on_mouse_move(cx.listener(
                move |this, _: &gpui::MouseMoveEvent, _, cx| this.project_setup_hover(ix, cx),
            ));
            let row = match &entry {
                FormRow::Template(choice) => {
                    let (_, label, hint) = TEMPLATES
                        .iter()
                        .copied()
                        .find(|(t, ..)| t == choice)
                        .unwrap_or(TEMPLATES[0]);
                    row.child(command_palette::cmd::glyph(&theme, template_glyph(*choice)))
                        .child(div().flex_none().child(label))
                        .child(command_palette::cmd::detail(&theme, hint))
                        .child(popover::radio_dot(&theme, template == *choice))
                }
                FormRow::Publish => {
                    let detail: SharedString = match &github {
                        _ if github_ok => "Pushes the first commit".into(),
                        Loadable::Loading => "Checking GitHub…".into(),
                        Loadable::Ready(s) if !s.installed => {
                            "Install the GitHub CLI to enable".into()
                        }
                        Loadable::Ready(_) => "Run gh auth login to enable".into(),
                        _ => "GitHub is unavailable here".into(),
                    };
                    let on = publish && github_ok;
                    row.child(command_palette::cmd::glyph(&theme, icons::SITE_GITHUB))
                        .child(
                            div()
                                .flex_none()
                                .text_color(if github_ok {
                                    theme.text
                                } else {
                                    theme.text_muted
                                })
                                .child(tr(cx, msg::native::create_private_github_repository)),
                        )
                        .child(command_palette::cmd::detail(&theme, detail))
                        .child(
                            crate::settings::widgets::toggle_switch(&theme, on, "project-publish")
                                .rounded_full()
                                .bg(crate::theme::ink(0.16))
                                .when(!github_ok, |el| el.opacity(0.4)),
                        )
                }
                FormRow::Location => {
                    row.child(command_palette::cmd::glyph(&theme, icons::FOLDER))
                        .child(div().flex_1().min_w_0().truncate().child(
                            if parent_text.is_empty() {
                                crate::localization::text("onboarding-project_choose_a_folder", cx)
                                    .to_owned()
                            } else {
                                (parent_text.clone()).to_string()
                            },
                        ))
                        .child(command_palette::cmd::trailing(&theme, "Change"))
                }
                FormRow::Computer(d) => {
                    let current = device.as_ref().is_some_and(|c| c.id == d.id);
                    let label = if local_id.as_deref() == Some(d.id.as_str()) {
                        "This computer".to_owned()
                    } else {
                        d.name.clone()
                    };
                    row.child(command_palette::cmd::glyph(
                        &theme,
                        spaces::device_glyph(&d.platform),
                    ))
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .child(popover::radio_dot(&theme, current))
                }
                FormRow::Repo(repo) => {
                    let (owner, repo_name) = repo
                        .name_with_owner
                        .split_once('/')
                        .map(|(o, n)| (o.to_owned(), n.to_owned()))
                        .unwrap_or_else(|| (String::new(), repo.name_with_owner.clone()));
                    row.child(command_palette::cmd::glyph(&theme, icons::SITE_GITHUB))
                        .child(div().flex_none().child(repo_name))
                        .child(command_palette::cmd::detail(&theme, owner))
                        .when(repo.private, |el| {
                            el.child(command_palette::cmd::trailing(&theme, "Private"))
                        })
                }
                FormRow::Url(url) => row
                    .child(command_palette::cmd::glyph(&theme, icons::GLOBAL))
                    .child(div().flex_none().child(tr(cx, msg::native::clone_from_url)))
                    .child(command_palette::cmd::detail(&theme, url.clone())),
                FormRow::More(_) => row
                    .child(command_palette::cmd::glyph(&theme, icons::REFRESH))
                    .child(
                        div()
                            .flex_1()
                            .text_color(theme.text_muted)
                            .child(tr(cx, msg::native::load_more_repositories)),
                    ),
            };
            items.push(
                row.on_click(
                    cx.listener(move |this, _, _, cx| this.project_activate_row(entry.clone(), cx)),
                )
                .into_any_element(),
            );
        }
        if searching && !has_target {
            let note: SharedString = match &github {
                _ if repos_loading => "Loading your repositories…".into(),
                _ if repo_error.is_some() => repo_error.clone().unwrap_or_default().into(),
                Loadable::Loading => "Checking GitHub on this computer…".into(),
                Loadable::Ready(s) if !s.installed => {
                    "Install the GitHub CLI to browse your repositories, or paste a Git URL.".into()
                }
                Loadable::Ready(s) if !s.authenticated => {
                    "Run gh auth login to browse your repositories, or paste a Git URL.".into()
                }
                Loadable::Ready(_) => {
                    "No repositories match. Paste a Git URL to clone anything else.".into()
                }
                _ => "GitHub is unavailable here. Paste a Git URL to clone.".into(),
            };
            items.push(if repos_loading {
                popover::skeleton_rows("project-repos-loading", &theme, 4, cx.entity_id(), cx)
            } else {
                command_palette::cmd::empty(&theme, note).into_any_element()
            });
        }

        let back = div()
            .id("project-form-back")
            .group("project-form-back")
            .size(px(22.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .cursor_pointer()
            .role(gpui::Role::Button)
            .aria_label(tr(cx, msg::projects::masters_back))
            .hover(|s| s.bg(crate::theme::ink(0.06)))
            .on_click(cx.listener(|this, _, _, cx| this.project_back(cx)))
            .child(
                icon(icons::ARROW_LEFT)
                    .size(px(16.0))
                    .text_color(theme.text_muted)
                    .group_hover("project-form-back", |s| s.text_color(theme.text)),
            )
            .into_any_element();
        let header = command_palette::cmd::header(&theme, back, input.into_any_element());
        let panel =
            command_palette::cmd::list("project-form-results", &scroll, viewport).children(items);

        let highlighted = navigating.then(|| rows.get(active)).flatten();
        let enter_label = match highlighted {
            Some(FormRow::Publish) => "Toggle",
            Some(FormRow::Location) => "Change",
            Some(FormRow::More(_)) => "Load more",
            Some(_) => "Select",
            None if searching => "Continue",
            None if confirm => "Clone",
            None => "Create",
        };
        let (action, keys): (&str, &[command_palette::cmd::Key]) = match (mode, confirm, busy) {
            (_, _, true) => (
                "Starting…",
                &[
                    command_palette::cmd::Key::Mod,
                    command_palette::cmd::Key::Enter,
                ],
            ),
            (Mode::Clone, false, _) => ("Continue", &[command_palette::cmd::Key::Enter]),
            (Mode::Clone, true, _) => (
                "Clone",
                &[
                    command_palette::cmd::Key::Mod,
                    command_palette::cmd::Key::Enter,
                ],
            ),
            _ => (
                "Create",
                &[
                    command_palette::cmd::Key::Mod,
                    command_palette::cmd::Key::Enter,
                ],
            ),
        };
        let footer = command_palette::cmd::footer(&theme)
            .child(
                command_palette::cmd::hints()
                    .child(command_palette::cmd::hint(
                        &theme,
                        &[
                            command_palette::cmd::Key::Up,
                            command_palette::cmd::Key::Down,
                        ],
                        "Navigate",
                    ))
                    .child(command_palette::cmd::hint(
                        &theme,
                        &[command_palette::cmd::Key::Enter],
                        enter_label,
                    ))
                    .child(command_palette::cmd::hint(
                        &theme,
                        &[command_palette::cmd::Key::Text("⌫".into())],
                        "Back",
                    )),
            )
            .child(
                div()
                    .id("project-submit")
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .h(px(26.0))
                    .pl(px(8.0))
                    .pr(px(4.0))
                    .mr(px(-4.0))
                    .rounded(px(7.0))
                    .role(gpui::Role::Button)
                    .aria_label(action)
                    .text_color(theme.text)
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .when(can_submit, |el| {
                        el.cursor_pointer()
                            .hover(|s| s.bg(crate::theme::ink(0.06)))
                            .active(|s| s.opacity(0.8))
                            .on_click(cx.listener(|this, _, _, cx| this.project_primary(cx)))
                    })
                    .when(!can_submit, |el| el.opacity(0.4))
                    .child(action)
                    .child(command_palette::cmd::keys(&theme, keys)),
            );
        (header, panel, footer)
    }

    fn project_setup_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(setup) = self.project_setup.as_ref() else {
            return;
        };
        let mode = setup.mode;
        let active = setup.active;
        let navigating = setup.navigating;
        let key = match (
            event.keystroke.key.as_str(),
            event.keystroke.modifiers.control,
        ) {
            ("n", true) => "down",
            ("p", true) => "up",
            (key, _) => key,
        };
        if key == "escape" {
            self.close_add_space(cx);
            cx.stop_propagation();
            return;
        }
        if key == "backspace"
            && mode != Mode::Choose
            && Self::project_header_input(setup).read(cx).is_empty()
        {
            self.project_back(cx);
            cx.stop_propagation();
            return;
        }
        if key == "tab" {
            cx.stop_propagation();
            return;
        }
        if mode == Mode::Choose {
            let rows = self.project_action_rows(cx);
            if key == "up" || key == "down" {
                if let Some(setup) = &mut self.project_setup {
                    setup.active = popover::menu_step(
                        Some(active),
                        rows.len(),
                        if key == "up" { -1 } else { 1 },
                    )
                    .unwrap_or(0);
                    setup.scroll.scroll_to_item(setup.active);
                }
                cx.notify();
                cx.stop_propagation();
            } else if key == "enter" {
                if let Some(row) = rows.get(active).cloned() {
                    self.project_pick_action(row, cx);
                }
                cx.stop_propagation();
            }
            return;
        }
        let rows = self.project_form_rows(cx);
        if key == "up" || key == "down" {
            if let Some(setup) = &mut self.project_setup {
                let from = navigating.then_some(active);
                setup.active =
                    popover::menu_step(from, rows.len(), if key == "up" { -1 } else { 1 })
                        .unwrap_or(0);
                setup.navigating = !rows.is_empty();
                setup.scroll.scroll_to_item(setup.active);
            }
            cx.notify();
            cx.stop_propagation();
            return;
        }
        if key == "enter" {
            let submit = event.keystroke.modifiers.platform || event.keystroke.modifiers.control;
            match rows.get(active).cloned() {
                Some(row) if navigating && !submit => self.project_activate_row(row, cx),
                _ => self.project_primary(cx),
            }
            let _ = window;
            cx.stop_propagation();
        }
    }
}

/// A selectable row in the create and clone steps.
#[derive(Clone, Debug)]
enum FormRow {
    Template(ProjectTemplate),
    Publish,
    Location,
    Computer(Device),
    Repo(GithubProjectRepository),
    Url(String),
    More(u32),
}

impl FormRow {
    fn group(&self) -> Option<&'static str> {
        match self {
            FormRow::Template(_) => Some("Template"),
            FormRow::Publish => Some("Options"),
            FormRow::Location => Some("Location"),
            FormRow::Computer(_) => Some("Computer"),
            FormRow::Repo(_) | FormRow::More(_) => Some("Your repositories"),
            FormRow::Url(_) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum SetupRow {
    Open,
    Clone,
    Create,
    Project {
        id: String,
        name: String,
        path: String,
    },
    Computer(Device),
}

impl SetupRow {
    fn action(&self) -> (&'static str, &'static str, &'static str) {
        match self {
            SetupRow::Open => (icons::FOLDER_OPEN, "Open folder", "Add an existing folder"),
            SetupRow::Clone => (
                icons::GIT_BRANCH,
                "Clone repository",
                "From GitHub or any Git URL",
            ),
            SetupRow::Create => (
                icons::FOLDER_ADD,
                "Create project",
                "Start fresh from a template",
            ),
            SetupRow::Project { .. } | SetupRow::Computer(_) => (icons::PROJECT_DEFAULT, "", ""),
        }
    }
}

const TEMPLATES: [(ProjectTemplate, &str, &str); 3] = [
    (
        ProjectTemplate::Empty,
        "Empty",
        "A README and a Git repository",
    ),
    (
        ProjectTemplate::Nextjs,
        "Next.js",
        "TypeScript, Tailwind and the App Router",
    ),
    (
        ProjectTemplate::Turborepo,
        "Turborepo",
        "A Bun monorepo with apps and packages",
    ),
];

/// A row's trailing creation state: progress while running, the failure otherwise.
fn creation_badge(op: &ProjectCreation, theme: &Theme, key: String) -> Option<AnyElement> {
    let failed = op.error.is_some() || op.publish_error.is_some();
    let running = op.status == ProjectCreationStatus::Running;
    if !running && !failed {
        return None;
    }
    let label = if running {
        match op.percent {
            Some(p) => format!("{} · {p}%", op.stage),
            None => op.stage.clone(),
        }
    } else if op.publish_error.is_some() {
        "Publishing failed".into()
    } else {
        "Failed".into()
    };
    Some(
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_size(crate::typography::text_xs())
            .text_color(if running {
                theme.text_muted
            } else {
                theme.danger
            })
            .child(if running {
                loaders::retro_loader(SharedString::from(key), 12.0, theme.loader_glyph())
            } else {
                icon(icons::DANGER_TRIANGLE)
                    .size(px(13.0))
                    .text_color(theme.danger)
                    .into_any_element()
            })
            .child(div().max_w(px(160.0)).truncate().child(label))
            .into_any_element(),
    )
}

fn template_glyph(template: ProjectTemplate) -> &'static str {
    match template {
        ProjectTemplate::Empty => icons::DOCUMENT,
        ProjectTemplate::Nextjs => icons::GLOBAL,
        ProjectTemplate::Turborepo => icons::WIDGET,
    }
}

fn looks_like_git_url(text: &str) -> bool {
    let text = text.trim();
    !text.contains(char::is_whitespace)
        && (text.contains("://") || (text.starts_with("git@") && text.contains(':')))
}

impl ProjectSetup {
    /// Repositories matching the search, unless the search is a pasted URL.
    fn matching_repositories(&self, cx: &App) -> Vec<GithubProjectRepository> {
        let filter = self.query.read(cx).text().to_lowercase();
        if looks_like_git_url(&filter) {
            return Vec::new();
        }
        self.repositories
            .ready()
            .into_iter()
            .flat_map(|r| &r.repositories)
            .filter(|r| {
                filter
                    .split_whitespace()
                    .all(|q| r.name_with_owner.to_lowercase().contains(q))
            })
            .cloned()
            .collect()
    }

    /// A URL pasted into the search wins over the picked repository.
    fn clone_url(&self, cx: &App) -> String {
        let query = self.query.read(cx).text().trim();
        if looks_like_git_url(query) {
            query.to_owned()
        } else {
            self.url.read(cx).text().trim().to_owned()
        }
    }
}

pub(super) fn clone_name(url: &str) -> String {
    url.trim()
        .trim_end_matches('/')
        .rsplit(['/', ':'])
        .next()
        .unwrap_or("")
        .trim_end_matches(".git")
        .to_owned()
}

/// `owner/name` from a clone URL.
fn repository_label(url: &str) -> String {
    let mut parts = url
        .trim_end_matches('/')
        .trim_end_matches(".git")
        .rsplit(['/', ':'])
        .take(2)
        .collect::<Vec<_>>();
    parts.reverse();
    parts.join("/")
}

#[cfg(feature = "project-palette-fixture")]
impl Shell {
    /// Deterministic project surfaces for the isolated native fixture.
    pub fn fixture_open_project_setup(&mut self, mode: &str, cx: &mut Context<Self>) {
        if matches!(
            mode,
            "missing"
                | "missing-remote"
                | "missing-confirm"
                | "missing-here"
                | "missing-empty"
                | "missing-other"
        ) {
            let folder = mode
                .strip_prefix("missing-")
                .filter(|case| matches!(*case, "here" | "empty" | "other"));
            let remote = mode != "missing" && folder.is_none();
            self.show_front(super::front_conversation::Front::Canvas, cx);
            self.state.update(cx, |state, cx| {
                state.select_space(None, cx);
                state.select_device(if remote { "remote" } else { "local" }.into(), cx);
                state.missing_repository = crate::state::MissingRepository::new(
                    "git.example.test/acme/api",
                    Some("https://git.example.test:8443/Acme/API.git"),
                );
                cx.notify();
            });
            if let Some(case) = folder {
                self.fixture_missing_folder(case, cx);
            }
            if mode == "missing-confirm" {
                self.clone_missing_project(cx);
                if let Some(setup) = &self.project_setup {
                    setup
                        .parent
                        .update(cx, |input, cx| input.set_text("/srv/projects", cx));
                }
            }
            return;
        }
        if mode.starts_with("computer") {
            // Another computer is online with its own projects.
            self.state.update(cx, |state, cx| {
                if let Some(device) = state.devices.iter_mut().find(|d| d.id == "remote") {
                    device.last_seen_at = Some(Utc::now());
                }
                for (id, path) in [("api", "/srv/acme/api"), ("website", "/srv/acme/website")] {
                    let mut space = state.spaces[0].clone();
                    space.id = id.into();
                    space.device_id = "remote".into();
                    space.path = path.into();
                    space.name = None;
                    state.spaces.push(space);
                }
                cx.notify();
            });
            self.open_project_setup(None, cx);
            let remote = self
                .state
                .read(cx)
                .devices
                .iter()
                .find(|d| d.id == "remote")
                .cloned();
            if let (Some(remote), "computer-remote") = (remote, mode) {
                self.project_pick_host(remote, cx);
            }
            cx.notify();
            return;
        }
        if mode == "folder" {
            self.open_project_setup(None, cx);
            self.project_open_folder(None, cx);
            cx.notify();
            return;
        }
        self.open_project_setup(None, cx);
        if mode == "create" {
            self.project_mode(Mode::Create, cx);
        }
        if mode.starts_with("clone") {
            self.project_mode(Mode::Clone, cx);
        }
        if let Some(setup) = &mut self.project_setup {
            setup
                .parent
                .update(cx, |input, cx| input.set_text("/home/alex/Developer", cx));
            if mode == "create" {
                setup
                    .name
                    .update(cx, |input, cx| input.set_text("fieldnotes", cx));
                setup.template = ProjectTemplate::Nextjs;
            }
            setup.github = Loadable::Ready(GithubProjectStatus {
                installed: true,
                authenticated: true,
            });
            setup.repositories = Loadable::Ready(GithubProjectRepositories {
                next_page: None,
                repositories: ["fieldnotes", "api", "website"]
                    .into_iter()
                    .map(|name| GithubProjectRepository {
                        name_with_owner: format!("acme/{name}"),
                        description: None,
                        ssh_url: format!("git@github.com:acme/{name}.git"),
                        https_url: format!("https://github.com/acme/{name}.git"),
                        private: true,
                    })
                    .collect(),
            });
        }
        if mode == "clone-confirm"
            && let Some(repo) = self
                .project_setup
                .as_ref()
                .and_then(|s| s.repositories.ready())
                .and_then(|r| r.repositories.first().cloned())
        {
            self.project_choose_repository(repo, cx);
        }
        if mode == "progress" || mode == "failed" {
            let failed = mode == "failed";
            self.close_add_space(cx);
            let operation = ProjectCreation {
                id: "project".into(),
                device_id: "local".into(),
                destination: "/tmp/fieldnotes".into(),
                request: StartProjectCreation {
                    id: "project".into(),
                    name: "fieldnotes".into(),
                    parent: "/tmp".into(),
                    source: ProjectSource::Clone {
                        url: "https://github.com/acme/fieldnotes.git".into(),
                    },
                },
                stage: "Cloning".into(),
                status: if failed {
                    ProjectCreationStatus::Failed
                } else {
                    ProjectCreationStatus::Running
                },
                percent: Some(42),
                files_ready: false,
                error: failed
                    .then(|| "Repository not found. Check the URL and your access.".into()),
                warning: None,
                publish_error: None,
            };
            self.state.update(cx, |state, cx| {
                state
                    .project_creations
                    .insert("local".into(), vec![operation]);
                cx.notify();
            });
            self.land_in_owned_space(&self.state.clone(), "project".into(), cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{AppState, EngineBootConfig};

    fn device(id: &str, name: &str) -> Device {
        Device {
            id: id.into(),
            name: name.into(),
            platform: "linux".into(),
            last_seen_at: Some(Utc::now()),
            created_at: None,
            version: None,
            cursor_sdk_version: None,
            capabilities: Vec::new(),
        }
    }

    fn space(id: &str, device_id: &str, path: &str) -> Space {
        Space {
            id: id.into(),
            device_id: device_id.into(),
            path: path.into(),
            name: None,
            git_detected: false,
            git_checked_at: None,
            checkout_id: None,
            repository_id: None,
            remote_repository: None,
            created_at: Utc::now(),
        }
    }

    #[test]
    fn clone_joins_cloud_group_before_git_detection_even_with_a_custom_name() {
        let mut state = AppState::new();
        let project =
            serde_json::json!({"projectId":"p","repositoryIdentity":"github.com/acme/api"});
        let checkout = space("clone", "desk", "/work/custom");
        state.project_creations.insert(
            "desk".into(),
            vec![ProjectCreation {
                id: checkout.id.clone(),
                device_id: checkout.device_id.clone(),
                destination: checkout.path.clone(),
                request: StartProjectCreation {
                    id: checkout.id.clone(),
                    name: "custom".into(),
                    parent: "/work".into(),
                    source: ProjectSource::Clone {
                        url: "https://github.com/Acme/API.git".into(),
                    },
                },
                stage: "Cloning".into(),
                status: ProjectCreationStatus::Running,
                percent: None,
                files_ready: false,
                error: None,
                warning: None,
                publish_error: None,
            }],
        );
        let mut frame = checkout;
        frame.git_detected = true;
        for _ in 0..2 {
            state.apply_spaces(vec![frame.clone()]);
            let group =
                zuse_protocol::presentation::cloud_project_group(&project, &[], &state.spaces)
                    .unwrap();
            assert_eq!(group.local_space.as_deref(), Some("clone"));
        }
        frame.git_detected = false;
        frame.git_checked_at = Some(Utc::now());
        state.project_creations.get_mut("desk").unwrap()[0].status = ProjectCreationStatus::Ready;
        state.apply_spaces(vec![frame.clone()]);
        assert!(state.spaces[0].remote_repository.is_none());
        assert!(
            zuse_protocol::presentation::repository_checkout(
                &state.spaces,
                "desk",
                "github.com/acme/api"
            )
            .is_none()
        );
        frame.remote_repository = Some("github.com/new/origin".into());
        state.apply_spaces(vec![frame]);
        assert_eq!(
            state.spaces[0].remote_repository.as_deref(),
            Some("github.com/new/origin")
        );
    }

    fn projects(rows: &[SetupRow]) -> Vec<String> {
        rows.iter()
            .filter_map(|row| match row {
                SetupRow::Project { id, .. } => Some(id.clone()),
                _ => None,
            })
            .collect()
    }

    fn setup_window(
        cx: &mut gpui::TestAppContext,
        directory: &tempfile::TempDir,
    ) -> gpui::WindowHandle<Shell> {
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
            crate::history::init(
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                cx,
            );
        });
        cx.add_window(|_, cx| {
            let state = cx.new(|_| {
                let mut state = AppState::new();
                state.local_device_id = Some("here".into());
                state.devices = vec![device("here", "Laptop"), device("there", "Build box")];
                state.spaces = vec![
                    space("local-project", "here", "/home/me/local"),
                    space("remote-project", "there", "/srv/remote"),
                ];
                state
            });
            Shell::new(
                state,
                EngineBootConfig {
                    target: None,
                    data_dir: directory.path().into(),
                    ipc_port: 0,
                    edge_url: "http://127.0.0.1:1".into(),
                    edge_token: None,
                    org_id: None,
                    workos_client_id: None,
                    default_harness: zuse_protocol::HarnessId::Mock,
                },
                cx,
            )
        })
    }

    #[gpui::test]
    fn missing_checkout_opens_destination_for_the_selected_repository(
        cx: &mut gpui::TestAppContext,
    ) {
        let directory = tempfile::tempdir().unwrap();
        let window = setup_window(cx, &directory);
        window
            .update(cx, |shell, _, cx| {
                shell.state.update(cx, |state, cx| {
                    state.select_space(None, cx);
                    state.select_device("here".into(), cx);
                    state.missing_repository =
                        crate::state::MissingRepository::new("github.com/acme/api", None);
                });
                shell.clone_missing_project(cx);
                let setup = shell.project_setup.as_ref().unwrap();
                assert!(setup.mode == Mode::Clone && setup.clone_confirm);
                assert_eq!(setup.device.as_ref().unwrap().id, "here");
                assert_eq!(setup.clone_url(cx), "https://github.com/acme/api.git");
                assert_eq!(setup.name.read(cx).text(), "api");
                shell.close_add_space(cx);
                assert!(shell.state.read(cx).project_blocks_execution());
                let url = "https://git.example.test:8443/Acme/API.git";
                shell.state.update(cx, |state, cx| {
                    state.select_device("there".into(), cx);
                    state.missing_repository = crate::state::MissingRepository::new(url, None);
                });
                shell.clone_missing_project(cx);
                let setup = shell.project_setup.as_ref().unwrap();
                assert_eq!(setup.clone_url(cx), url);
                assert_eq!(setup.device.as_ref().unwrap().id, "there");
                assert_eq!(setup.name.read(cx).text(), "API");
                assert!(!shell.project_uses_native_folders(cx));
                shell.close_add_space(cx);
                shell.land_in_owned_space(&shell.state.clone(), "local-project".into(), cx);
                assert!(!shell.state.read(cx).project_blocks_execution());
            })
            .unwrap();
    }

    /// The first step offers other online computers, and choosing one
    /// moves the project list and Open/Clone/Create onto it.
    #[gpui::test]
    fn the_first_step_picks_projects_on_another_computer(cx: &mut gpui::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let window = setup_window(cx, &directory);
        window
            .update(cx, |shell, _, cx| {
                shell.open_project_setup(None, cx);
                let rows = shell.project_action_rows(cx);
                assert_eq!(projects(&rows), ["local-project"]);
                let remote = rows
                    .iter()
                    .find_map(|row| match row {
                        SetupRow::Computer(d) if d.id == "there" => Some(row.clone()),
                        _ => None,
                    })
                    .expect("another online computer is offered");
                assert!(
                    rows.iter()
                        .any(|row| matches!(row, SetupRow::Computer(d) if d.id == "here"))
                );

                shell.project_pick_action(remote, cx);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                let setup = shell.project_setup.as_ref().unwrap();
                assert_eq!(setup.device.as_ref().unwrap().id, "there");
                let rows = shell.project_action_rows(cx);
                assert_eq!(projects(&rows), ["remote-project"]);
                assert!(
                    matches!(&rows[setup.active], SetupRow::Computer(d) if d.id == "there"),
                    "the highlight stays on the chosen computer"
                );
            })
            .unwrap();
    }

    /// A folder picked inside a WSL distribution is a project of that
    /// distribution's engine, with its Linux path; one on Windows stays here.
    #[gpui::test]
    fn a_folder_in_wsl_belongs_to_its_distribution(cx: &mut gpui::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let window = setup_window(cx, &directory);
        window
            .update(cx, |shell, _, cx| {
                let error = shell.wsl_folder_owner("Ubuntu", cx).unwrap_err();
                assert!(error.contains("Turn on WSL"), "{error}");

                let state = cx.new(|_| {
                    let mut state = AppState::new();
                    state.local_device_id = Some("linux".into());
                    state.devices = vec![device("linux", "DESKTOP-1")];
                    state
                });
                let route = crate::state::RouteTarget::Wsl("Ubuntu".into());
                let computer = crate::computers::RemoteComputer::new(
                    route.key(),
                    route.label(),
                    crate::computers::Recipe::Routes(crate::state::ComputerRoutes::single(route)),
                    state.clone(),
                    cx,
                );
                shell.computers.add(computer);
                let error = shell.wsl_folder_owner("Ubuntu", cx).unwrap_err();
                assert!(error.contains("still starting"), "{error}");

                state.update(cx, |state, _| {
                    state.connection = crate::state::ConnectionStatus::Ready;
                    state.workspace_scope = Some(zuse_protocol::WorkspaceScope::Local);
                });
                // Windows matches distribution names whatever their case.
                let (owner, own) = shell.wsl_folder_owner("ubuntu", cx).unwrap();
                assert_eq!(owner, state);
                assert_eq!(
                    (own.id.as_str(), own.name.as_str()),
                    ("linux", "WSL (Ubuntu)")
                );
                assert!(shell.wsl_folder_owner("Debian", cx).is_err());

                assert_eq!(shell.project_owner_for("linux", cx), state);
                assert_eq!(shell.project_owner_for("there", cx), shell.state);
                shell.open_project_setup(None, cx);
                assert!(
                    shell
                        .project_action_rows(cx)
                        .iter()
                        .any(|row| matches!(row, SetupRow::Computer(d) if d.id == "linux")),
                    "the distribution is offered beside the other computers"
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn t3_import_names_connected_computers_left_out_of_a_team_workspace(
        cx: &mut gpui::TestAppContext,
    ) {
        let directory = tempfile::tempdir().unwrap();
        let window = setup_window(cx, &directory);
        window
            .update(cx, |shell, _, cx| {
                let state = cx.new(|_| {
                    let mut state = AppState::new();
                    state.local_device_id = Some("linux".into());
                    state.devices = vec![device("linux", "DESKTOP-1")];
                    state
                });
                let route = crate::state::RouteTarget::Wsl("Ubuntu".into());
                let computer = crate::computers::RemoteComputer::new(
                    route.key(),
                    route.label(),
                    crate::computers::Recipe::Routes(crate::state::ComputerRoutes::single(route)),
                    state.clone(),
                    cx,
                );
                shell.computers.add(computer);
                state.update(cx, |state, _| {
                    state.connection = crate::state::ConnectionStatus::Ready;
                    state.workspace_scope = Some(zuse_protocol::WorkspaceScope::Local);
                });
                let offline_state = cx.new(|_| {
                    let mut state = AppState::new();
                    state.local_device_id = Some("debian".into());
                    state.devices = vec![device("debian", "DESKTOP-1")];
                    state
                });
                let offline_route = crate::state::RouteTarget::Wsl("Debian".into());
                let offline = crate::computers::RemoteComputer::new(
                    offline_route.key(),
                    offline_route.label(),
                    crate::computers::Recipe::Routes(crate::state::ComputerRoutes::single(
                        offline_route,
                    )),
                    offline_state,
                    cx,
                );
                shell.computers.add(offline);
                let intern_state = cx.new(|_| {
                    let mut state = AppState::new();
                    state.local_device_id = Some("intern".into());
                    state.devices = vec![device("intern", "Team Intern")];
                    state.connection = crate::state::ConnectionStatus::Ready;
                    state.workspace_scope = Some(zuse_protocol::WorkspaceScope::Local);
                    state
                });
                let intern = crate::computers::RemoteComputer::new(
                    "intern".into(),
                    "Team Intern".into(),
                    crate::computers::Recipe::Unsaved,
                    intern_state,
                    cx,
                );
                shell.computers.add(intern);

                shell.open_t3_import(cx);
                {
                    let import = shell.t3_import.read(cx);
                    assert!(
                        import.shown_computers().iter().any(|(id, name)| {
                            id.as_str() == "linux" && name.as_str() == "WSL (Ubuntu)"
                        }),
                        "the distribution is offered in the personal workspace"
                    );
                    assert_eq!(import.personal_names(), None);
                }

                shell.foreground_organization = Some("org".into());
                shell.open_t3_import(cx);
                {
                    let import = shell.t3_import.read(cx);
                    assert!(
                        !import
                            .shown_computers()
                            .iter()
                            .any(|(id, _)| id.as_str() == "linux"),
                        "a team workspace does not offer the distribution"
                    );
                    assert_eq!(
                        import.personal_names(),
                        Some(vec!["WSL (Ubuntu)".to_owned()]),
                        "the connected one, not the one offline or the team's Intern"
                    );
                }

                shell.foreground_organization = None;
                shell.open_t3_import(cx);
                {
                    let import = shell.t3_import.read(cx);
                    assert!(
                        import.shown_computers().iter().any(|(id, name)| {
                            id.as_str() == "linux" && name.as_str() == "WSL (Ubuntu)"
                        }),
                        "the distribution is back in the personal workspace"
                    );
                    assert_eq!(import.personal_names(), None);
                }
            })
            .unwrap();
    }

    #[gpui::test]
    fn computers_appear_before_projects_and_remote_device_uses_its_owner(
        cx: &mut gpui::TestAppContext,
    ) {
        let directory = tempfile::tempdir().unwrap();
        let window = setup_window(cx, &directory);
        window
            .update(cx, |shell, _, cx| {
                let remote_state = cx.new(|_| {
                    let mut state = AppState::new();
                    state.local_device_id = Some("whizzy".into());
                    state.devices = vec![device("whizzy", "whizzy")];
                    state.spaces = vec![space("whizzy-proj", "whizzy", "/home/me/editroom")];
                    state.connection = crate::state::ConnectionStatus::Ready;
                    state.workspace_scope = Some(zuse_protocol::WorkspaceScope::Local);
                    state
                });
                let route = crate::state::RouteTarget::Wsl("whizzy".into());
                let computer = crate::computers::RemoteComputer::new(
                    route.key(),
                    route.label(),
                    crate::computers::Recipe::Routes(crate::state::ComputerRoutes::single(route)),
                    remote_state.clone(),
                    cx,
                );
                shell.computers.add(computer);

                shell.open_project_setup(None, cx);
                let rows = shell.project_action_rows(cx);
                let first_computer = rows
                    .iter()
                    .position(|r| matches!(r, SetupRow::Computer(_)))
                    .expect("computers are listed");
                let first_project = rows
                    .iter()
                    .position(|r| matches!(r, SetupRow::Project { .. }))
                    .expect("projects are listed");
                assert!(
                    first_computer < first_project,
                    "computer picker appears before projects so it is not buried below the fold"
                );

                // Opening New Project directly for a paired computer targets
                // its engine without hiding other computers.
                shell.open_project_setup(Some("whizzy".into()), cx);
                assert_eq!(shell.project_owner(), &remote_state);
                let setup = shell.project_setup.as_ref().unwrap();
                assert!(!setup.pinned);
                assert_eq!(setup.device.as_ref().unwrap().id, "whizzy");
                assert!(!shell.project_uses_native_folders(cx));
                let rows = shell.project_action_rows(cx);
                assert_eq!(projects(&rows), ["whizzy-proj"]);
                assert!(
                    rows.iter()
                        .any(|r| matches!(r, SetupRow::Computer(d) if d.id == "here")),
                    "local computer remains selectable"
                );

                // Opening folder browser on the remote computer enables inline new-folder draft.
                shell.project_open_folder(Some("/home/me/Developer".into()), cx);
                assert!(shell.project_setup.is_none());
                assert!(shell.add_space.is_some());
                shell.add_space.as_mut().unwrap().browser =
                    Loadable::Ready(zuse_protocol::FolderListing {
                        path: "/home/me/Developer".into(),
                        entries: Vec::new(),
                        truncated: false,
                    });
                shell.start_add_space_new_folder(cx);
                assert!(shell.add_space.as_ref().unwrap().new_folder.is_some());

                // Validation rejects slashes and empty names.
                let input = shell
                    .add_space
                    .as_ref()
                    .unwrap()
                    .new_folder
                    .as_ref()
                    .unwrap()
                    .input
                    .clone();
                input.update(cx, |input, cx| input.set_text("a/b", cx));
                shell.submit_add_space_new_folder(cx);
                assert!(
                    shell
                        .add_space
                        .as_ref()
                        .unwrap()
                        .new_folder
                        .as_ref()
                        .unwrap()
                        .error
                        .is_some()
                );

                shell.cancel_add_space_new_folder(cx);
                assert!(shell.add_space.as_ref().unwrap().new_folder.is_none());
            })
            .unwrap();
    }
}
