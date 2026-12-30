//! One live sidebar spans computer connections; each computer retains its execution state.
//! Activity lists chats across computers. Each account keeps its own attention policies and pins.
use super::activity::ActivityEntry;
use super::sidebar_model::{self, ComputerRow, SharedPart, SharedPlace};
use super::*;
use crate::computers::{ComputerSource, Recipe, RemoteComputer};
mod registry;

pub(crate) fn shared_project_key(space: &zuse_protocol::Space) -> String {
    match zuse_protocol::view::project_repository(space) {
        Some(repository) => format!("repo:{repository}"),
        None => format!("device:{}:space:{}", space.device_id, space.id),
    }
}

/// One computer's jump slots in the navigation across computers.
fn computer_slots(
    navigation: &[ComputerRow],
    computer: &str,
) -> std::collections::HashMap<RowId, usize> {
    navigation
        .iter()
        .enumerate()
        .filter(|(_, target)| target.computer == computer)
        .map(|(slot, target)| (target.row.clone(), slot))
        .collect()
}

/// The shared project key a cloud project joins across `spaces`, falling back
/// to `cloud-project:<project_id>` when no connected computer has a checkout.
pub(super) fn cloud_project_merged_key(
    project: &serde_json::Value,
    catalog: &[serde_json::Value],
    spaces: &[zuse_protocol::Space],
) -> Option<String> {
    let group = zuse_protocol::presentation::cloud_project_group(project, catalog, spaces)?;
    Some(
        group
            .local_space
            .as_deref()
            .and_then(|id| {
                spaces.iter().find(|space| {
                    space.id == id && zuse_protocol::view::project_key(space) == group.key
                })
            })
            .map(shared_project_key)
            .unwrap_or(group.key),
    )
}

/// The merged project a sidebar project group joins across computers.
/// Cloud-only groups (`cloud-project:<id>`) are matched against `all_spaces`
/// (every connected computer) so a cloud project merges with a checkout on a
/// remote computer even when this computer does not have one.
pub(super) fn merged_project_key_with(
    state: &AppState,
    group: &str,
    catalog: &[serde_json::Value],
    all_spaces: &[zuse_protocol::Space],
) -> String {
    if let Some(space) = state
        .spaces
        .iter()
        .find(|space| zuse_protocol::view::project_key(space) == group)
    {
        return shared_project_key(space);
    }
    if let Some(project_id) = group.strip_prefix("cloud-project:")
        && let Some(project) = catalog
            .iter()
            .find(|project| project["projectId"].as_str() == Some(project_id))
        && let Some(key) = cloud_project_merged_key(project, catalog, all_spaces)
    {
        return key;
    }
    group.to_owned()
}

/// One computer's drawn part of the multi-computer project layout.
struct SharedComputerRows {
    parts: Vec<SharedPart>,
    elements: std::collections::HashMap<SharedPlace, AnyElement>,
    /// Each merged project's title and heading, as this computer draws it.
    headers: std::collections::HashMap<String, (String, AnyElement)>,
    /// How many pinned rows its Pinned list holds, and their height.
    pinned: (usize, f32),
    keep: std::collections::HashSet<RowId>,
    moving: Option<AnyElement>,
}

/// How the sidebar lists chats from several computers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ComputerLayout {
    /// One list (Pinned, Active, Settled), whatever computer a chat is on.
    OneList,
    /// Projects, each listed once however many computers hold it.
    Projects,
    /// One group per computer, when the sidebar is organized by device.
    Groups,
}

pub(super) fn computer_layout(activity: bool, organization: SidebarOrganization) -> ComputerLayout {
    match organization {
        _ if activity => ComputerLayout::OneList,
        SidebarOrganization::ByProject => ComputerLayout::Projects,
        SidebarOrganization::ByDevice => ComputerLayout::Groups,
        SidebarOrganization::InOneList => ComputerLayout::OneList,
    }
}

/// A row names its computer only when the list holds chats from more than
/// one computer. `listed` is how many chats each computer lists.
pub(super) fn rows_name_computers(listed: impl IntoIterator<Item = usize>) -> bool {
    listed.into_iter().filter(|count| *count > 0).count() > 1
}

pub(super) fn project_filter_id(space: &zuse_protocol::Space) -> String {
    format!(
        "sidebar-project:{}",
        serde_json::to_string(&(&space.device_id, &space.id, shared_project_key(space))).unwrap()
    )
}

fn project_filter_target(filter: &str) -> Option<(String, String, Option<String>)> {
    let parts: Vec<String> = serde_json::from_str(filter.strip_prefix("sidebar-project:")?).ok()?;
    match parts.as_slice() {
        [device, space] => Some((device.clone(), space.clone(), None)),
        [device, space, project] => Some((device.clone(), space.clone(), Some(project.clone()))),
        _ => None,
    }
}

impl Shell {
    /// Every space across every connected computer (this computer first).
    pub(super) fn all_computer_spaces(&self, cx: &App) -> Vec<zuse_protocol::Space> {
        self.row_computers(cx)
            .into_iter()
            .flat_map(|computer| computer.source.read(cx).spaces.clone())
            .collect()
    }

    /// The merged project a sidebar project group joins across computers,
    /// matching cloud projects against every connected computer's checkouts.
    pub(super) fn merged_project_key(&self, state: &AppState, group: &str, cx: &App) -> String {
        if let Some(space) = state
            .spaces
            .iter()
            .find(|space| zuse_protocol::view::project_key(space) == group)
        {
            return shared_project_key(space);
        }
        if group.starts_with("cloud-project:") {
            let catalog = self.state.read(cx).cloud_sidebar_projects_slice(cx);
            let all_spaces = self.all_computer_spaces(cx);
            return merged_project_key_with(state, group, catalog, &all_spaces);
        }
        group.to_owned()
    }

    /// Publish the same verified computer identities to every new-chat picker.
    pub(super) fn sync_computer_choices(&self, cx: &mut Context<Self>) {
        let computers = self.computer_choices(cx);
        let pickers = self
            .chat_surface
            .read(cx)
            .computer_composers()
            .into_iter()
            .map(|(_, composer)| composer.read(cx).pickers().clone())
            .collect::<Vec<_>>();
        for picker in pickers {
            picker.update(cx, |picker, cx| picker.set_computers(computers.clone(), cx));
        }
    }

    fn computer_choices(&self, cx: &App) -> Vec<crate::pickers::ComputerChoice> {
        self.computer_sources(cx)
            .into_iter()
            .filter_map(|source| {
                let state = source.data.read(cx);
                let device = state.local_device_id.as_ref()?;
                if self
                    .computers
                    .remote()
                    .iter()
                    .any(|w| w.key == source.key && w.removed)
                {
                    return None;
                }
                let often_offline = self
                    .computers
                    .iter()
                    .find(|computer| computer.key == source.key)
                    .is_some_and(|computer| computer.often_offline());
                let project_names: Vec<(String, String)> = state
                    .spaces
                    .iter()
                    .filter(|space| &space.device_id == device)
                    .map(|space| (shared_project_key(space), space.display_name().to_string()))
                    .collect();
                let projects = project_names.iter().map(|(key, _)| key.clone()).collect();
                Some(crate::pickers::ComputerChoice {
                    key: source.key.clone(),
                    device_id: device.clone(),
                    label: if source.key == "local" {
                        "This computer".into()
                    } else {
                        state
                            .device_name(device)
                            .unwrap_or(&source.label)
                            .to_owned()
                    },
                    online: matches!(state.connection, ConnectionStatus::Ready),
                    often_offline,
                    projects,
                    project_names,
                })
            })
            .collect()
    }

    pub(crate) fn saved_computers(&self, cx: &App) -> Vec<crate::pickers::ComputerChoice> {
        self.computer_choices(cx)
            .into_iter()
            .filter(|computer| {
                self.computers
                    .remote()
                    .iter()
                    .any(|workspace| workspace.key == computer.key && workspace.recipe.paired())
            })
            .collect()
    }

    pub(super) fn open_computer_canvas(
        &mut self,
        key: String,
        project: crate::pickers::ComputerProject,
        from: Entity<crate::composer::Composer>,
        cx: &mut Context<Self>,
    ) {
        let listed = key == crate::computers::LOCAL
            || self
                .computers
                .remote()
                .iter()
                .any(|w| w.key == key && !w.removed);
        if listed && self.cloud_tab_navigation_ready(cx) && self.front_computer(&key, cx) {
            self.start_computer_canvas(project, from, cx);
        }
        cx.notify();
    }

    /// A shared filter is an explicit destination even without a checkout on this engine.
    pub(super) fn route_filtered_new_session(&mut self, cx: &mut Context<Self>) -> bool {
        self.route_filtered_project(false, cx)
    }

    pub(super) fn route_filtered_canvas(&mut self, cx: &mut Context<Self>) -> bool {
        self.route_filtered_project(true, cx)
    }

    /// The sidebar's project filter when only another computer holds it.
    pub(super) fn filtered_project_elsewhere(&self, cx: &App) -> Option<zuse_protocol::Space> {
        // Standalone engines already route their own synced checkouts and Cloud destinations.
        if self.computers.remote().is_empty() {
            return None;
        }
        let space = self
            .settings
            .space_filter
            .as_deref()
            .and_then(|id| self.sidebar_filter_space(id, cx))?;
        let key = shared_project_key(&space);
        let state = self.state.read(cx);
        if state.spaces.iter().any(|own| {
            Some(own.device_id.as_str()) == state.local_device_id.as_deref()
                && shared_project_key(own) == key
        }) {
            return None;
        }
        Some(space)
    }

    fn route_filtered_project(&mut self, carry_draft: bool, cx: &mut Context<Self>) -> bool {
        let Some(space) = self.filtered_project_elsewhere(cx) else {
            return false;
        };
        let from = carry_draft.then(|| self.chat(cx).composer().clone());
        self.open_shared_project_session(space, from, cx);
        true
    }

    pub(super) fn open_shared_project_session(
        &mut self,
        space: zuse_protocol::Space,
        from: Option<Entity<crate::composer::Composer>>,
        cx: &mut Context<Self>,
    ) {
        let project = shared_project_key(&space);
        // Every computer holding the project, this computer first; the new
        // chat goes to the project's default computer (see `run_on`).
        let holders: Vec<_> = self
            .computer_sources(cx)
            .into_iter()
            .filter_map(|source| {
                let state = source.data.read(cx);
                let own = state.spaces.iter().find(|own| {
                    Some(own.device_id.as_str()) == state.local_device_id.as_deref()
                        && shared_project_key(own) == project
                })?;
                let candidate = crate::computers::run_on::Candidate {
                    key: source.key.clone(),
                    device: state.local_device_id.clone(),
                    online: crate::computers::Health::of(state)
                        == crate::computers::Health::Connected,
                    often_offline: self
                        .computers
                        .iter()
                        .find(|computer| computer.key == source.key)
                        .is_some_and(|computer| computer.often_offline()),
                };
                Some((candidate, own.id.clone()))
            })
            .collect();
        let last = self
            .chat(cx)
            .composer()
            .read(cx)
            .pickers()
            .read(cx)
            .last_computer_for(&space);
        let candidates: Vec<_> = holders.iter().map(|(c, _)| c.clone()).collect();
        let destination = crate::computers::run_on::default_for(&candidates, last.as_deref())
            .and_then(|run_on| {
                holders
                    .iter()
                    .find(|(candidate, _)| candidate.key == run_on.key)
                    .map(|(candidate, space)| (candidate.key.clone(), space.clone()))
            });
        if let Some((key, space)) = destination {
            if let Some(from) = from {
                self.open_computer_canvas(
                    key,
                    crate::pickers::ComputerProject::Shared(project),
                    from,
                    cx,
                );
            } else if self.front_computer(&key, cx) {
                self.open_new_session_on_front(Some(space), cx);
            }
        } else {
            self.show_notice(
                crate::toast::ToastKind::Error,
                "Connect to this project's computer to start a new thread",
                cx,
            );
        }
    }

    /// Whether chats can be written now: no gate and no onboarding is up.
    pub(super) fn composer_on_screen(&self, cx: &App) -> bool {
        let gate = self
            .debug_gate
            .clone()
            .unwrap_or_else(|| self.state.read(cx).gate());
        gate == GatePhase::Ready && !self.onboarding.read(cx).visible()
    }

    fn start_computer_canvas(
        &mut self,
        project: crate::pickers::ComputerProject,
        from: Entity<crate::composer::Composer>,
        cx: &mut Context<Self>,
    ) {
        self.with_chat(cx, |chat, cx| chat.reset_computer_canvas(project, cx));
        if self.composer_on_screen(cx) {
            let to = self.chat(cx).composer().clone();
            if from == to {
                return;
            }
            cx.defer(move |cx| {
                let draft = from.update(cx, |from, cx| from.take_carried_draft(cx));
                if !draft.is_empty() {
                    to.update(cx, |to, cx| to.receive_carried_draft(draft, cx));
                }
            });
        }
    }

    pub(super) fn computer_sources(&self, _cx: &App) -> Vec<ComputerSource> {
        self.listed_sources()
    }

    /// The computers this shell offers. Paired computers belong to Personal,
    /// so while a team workspace is in front only this computer is listed.
    pub(super) fn listed_sources(&self) -> Vec<ComputerSource> {
        let mut sources = self.computers.sources();
        if self.foreground_organization.is_some() {
            sources.retain(|source| source.key == crate::computers::LOCAL);
        }
        sources
    }

    /// All checkouts remain available to the shared project filter, including remote-only projects.
    pub(super) fn sidebar_project_spaces(&self, cx: &App) -> Vec<zuse_protocol::Space> {
        self.computer_sources(cx)
            .into_iter()
            .flat_map(|source| source.data.read(cx).spaces.clone())
            .collect()
    }

    pub(super) fn sidebar_project_online(&self, space: &zuse_protocol::Space, cx: &App) -> bool {
        let key = shared_project_key(space);
        self.computer_sources(cx).iter().any(|source| {
            let state = source.data.read(cx);
            matches!(state.connection, ConnectionStatus::Ready)
                && state.spaces.iter().any(|member| {
                    shared_project_key(member) == key
                        && state.device_online(&member.device_id, Utc::now())
                })
        })
    }

    /// Keep every computer's Interns reachable regardless of the selected conversation.
    pub(super) fn render_computer_interns(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let choices = self.intern_computer_choices(cx);
        if choices.is_empty() {
            return Empty.into_any_element();
        }
        let mut sections: Vec<AnyElement> = self.render_lead_row(theme, cx).into_iter().collect();
        sections.push(self.intern_sidebar_heading(theme, cx));
        // Every computer's Intern rows, each drawn from its own state.
        for on in self.row_computers(cx) {
            sections.push(self.render_intern_sidebar_rows(&on, theme, cx));
        }
        div()
            .flex()
            .flex_col()
            .children(sections)
            .into_any_element()
    }

    pub(super) fn intern_computer_choices(&self, cx: &App) -> Vec<crate::pickers::ComputerChoice> {
        if !self.state.read(cx).interns_enabled(cx) {
            return Vec::new();
        }
        let sources = self.computer_sources(cx);
        self.computer_choices(cx)
            .into_iter()
            .filter(|choice| {
                sources
                    .iter()
                    .find(|source| source.key == choice.key)
                    .is_some_and(|source| {
                        source.data.read(cx).engine().is_some_and(|engine| {
                            engine
                                .engine_info()
                                .supports(zuse_protocol::interns::CAPABILITY)
                        })
                    })
            })
            .collect()
    }

    pub(super) fn pick_new_intern_computer(&mut self, cx: &mut Context<Self>) {
        let choices = self.intern_computer_choices(cx);
        let Some(choice) = choices
            .iter()
            .find(|c| c.online && c.key == self.intern_ui.computer)
            .or_else(|| choices.iter().find(|c| c.online))
            .or_else(|| choices.first())
        else {
            return;
        };
        self.intern_ui.computer = choice.key.clone();
        self.open_new_intern(cx);
    }

    pub(super) fn sidebar_filter_space(&self, id: &str, cx: &App) -> Option<zuse_protocol::Space> {
        let spaces = self.sidebar_project_spaces(cx);
        if let Some((device, id, project)) = project_filter_target(id) {
            spaces
                .iter()
                .find(|space| space.device_id == device && space.id == id)
                .cloned()
                .or_else(|| {
                    project.and_then(|key| {
                        spaces
                            .into_iter()
                            .find(|space| shared_project_key(space) == key)
                    })
                })
        } else {
            spaces.into_iter().find(|space| space.id == id)
        }
    }

    /// Only the selected computer's authoritative catalog can invalidate its checkout.
    pub(super) fn sidebar_filter_is_missing(&self, filter: &str, cx: &App) -> bool {
        if self.sidebar_filter_space(filter, cx).is_some() {
            return false;
        }
        let Some((device, _, _)) = project_filter_target(filter) else {
            return self.state.read(cx).spaces_synced;
        };
        let sources = self.computer_sources(cx);
        for source in &sources {
            let state = source.data.read(cx);
            if state.local_device_id.as_deref() == Some(&device) {
                return state.spaces_synced;
            }
        }
        // A not-yet-identified connection might still be the selected computer.
        !sources
            .iter()
            .any(|source| source.data.read(cx).local_device_id.is_none())
    }

    /// Resolve a shared filter to this engine's checkout, never another engine's raw space ID.
    pub(super) fn computer_project_filter(
        &self,
        on: &RowComputer,
        filter: Option<&str>,
        cx: &App,
    ) -> Option<String> {
        let id = filter?;
        let selected = self.sidebar_filter_space(id, cx);
        let state = on.source.read(cx);
        Some(match selected {
            Some(selected) => {
                let key = shared_project_key(&selected);
                state
                    .spaces
                    .iter()
                    .filter(|space| shared_project_key(space) == key)
                    .min_by_key(|space| {
                        Some(space.device_id.as_str()) != state.local_device_id.as_deref()
                    })
                    .map(|space| space.id.clone())
                    .unwrap_or_else(|| project_filter_id(&selected))
            }
            None => id.to_owned(),
        })
    }

    /// Open a row's chat: its computer comes in front of the one chat area
    /// and the chat opens there, read and written through that computer's
    /// engine. A chat saved under a key that merged into another computer
    /// (an alias) opens on that computer.
    pub(super) fn open_computer_chat(&mut self, target: ComputerRow, cx: &mut Context<Self>) {
        if let Some(chat) = target.row.chat()
            && !self.state.read(cx).interns_enabled(cx)
            && self
                .computers
                .client_of(&target.computer)
                .is_some_and(|source| source.read(cx).is_intern_chat(chat))
        {
            return;
        }
        // A cloud row runs through this computer whichever computer lists it.
        let key = if target.row.is_cloud() {
            crate::computers::LOCAL
        } else {
            target.computer.as_str()
        };
        if self.front_computer(key, cx) {
            self.computers.saved.snapshot_dirty = true;
            self.open_sidebar_row(target.row, cx);
            cx.notify();
        }
    }

    pub(super) fn navigate_computer_chat(
        &mut self,
        forward: bool,
        slot: Option<usize>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.computers.remote().is_empty() {
            return false;
        }
        let active = self.front_key(cx);
        let active = active.as_str();
        let selected = self.current_sidebar_thread(cx);
        let navigation = self.computer_navigation(cx);
        let current = navigation.iter().position(|target| {
            target.computer == active
                && selected
                    .as_deref()
                    .is_some_and(|thread| target.row == *thread)
        });
        let length = navigation.len();
        if length == 0 {
            return true;
        }
        let index = slot.unwrap_or_else(|| match current {
            Some(index) if forward => (index + 1) % length,
            Some(index) => (index + length - 1) % length,
            None if forward => 0,
            None => length - 1,
        });
        if let Some(target) = navigation.get(index).cloned() {
            self.open_computer_chat(target, cx);
        }
        true
    }

    pub(super) fn global_thread_matches(
        &self,
        query: &str,
        limit: usize,
        cx: &App,
    ) -> Option<Vec<ComputerRow>> {
        let sources = self.computer_sources(cx);
        if sources.len() <= 1 {
            return None;
        }
        let mut terms = thread_search::search_terms(query);
        let filter = thread_search::take_attention_filter(&mut terms);
        let now = Utc::now();
        let mut ranked = Vec::new();
        let interns = self.state.read(cx).interns_enabled(cx);
        for source in sources {
            let state = source.data.read(cx);
            let attention = state.attention_view();
            let device_label = format!(
                "{} {}",
                source.label,
                state
                    .local_device_id
                    .as_deref()
                    .and_then(|device| state.device_name(device))
                    .unwrap_or("")
            );
            for chat in state.chats.iter().filter(|chat| {
                chat.is_top_level()
                    && (interns || !state.is_intern_row(chat))
                    && state
                        .local_device_id
                        .as_deref()
                        .is_none_or(|device| device == chat.device_id)
            }) {
                if query.is_empty() && chat.archived {
                    continue;
                }
                if filter.is_some_and(|filter| {
                    let policy = attention
                        .quiet_source(&chat.id, now)
                        .and_then(|source| {
                            zuse_protocol::attention::policy_for(attention.entries, &source)
                        })
                        .map_or(zuse_protocol::AttentionState::Active, |p| p.state(now));
                    !filter.matches(policy)
                }) || (query.is_empty() && state.attention_quiet(&chat.id, now))
                {
                    continue;
                }
                let pull_request = state
                    .change_request_for_chat(chat)
                    .map(|pr| {
                        format!(
                            "#{} {} {} {}",
                            pr.number, pr.title, pr.head_ref, pr.base_ref
                        )
                    })
                    .unwrap_or_default();
                let score = if query.is_empty() {
                    Some(0)
                } else if terms.is_empty() && filter.is_some() {
                    Some(1)
                } else {
                    thread_search::score_thread(
                        &thread_search::ThreadFields {
                            title: chat.title.as_deref().unwrap_or("New session"),
                            project: state
                                .space_for_chat(chat)
                                .map(|space| space.display_name())
                                .unwrap_or(""),
                            branch: crate::change_requests::conversation_branch(
                                chat,
                                &state.spaces,
                            )
                            .unwrap_or(""),
                            device: &device_label,
                            pull_request: &pull_request,
                            archived: chat.archived,
                        },
                        &terms,
                    )
                };
                if let Some(score) = score {
                    ranked.push((
                        ComputerRow {
                            computer: source.key.clone(),
                            row: RowId::Chat(chat.id.clone()),
                        },
                        score,
                        chat.last_message_at
                            .unwrap_or(chat.created_at)
                            .timestamp_millis(),
                    ));
                }
            }
        }
        Some(thread_search::rank(ranked, limit))
    }

    /// How the sidebar lists chats once there is more than one computer.
    fn computer_layout(&self) -> ComputerLayout {
        computer_layout(self.sidebar_activity(), self.settings.sidebar_organization)
    }

    /// The multi-computer sidebar groups projects across computers.
    fn shared_project_layout(&self) -> bool {
        self.computer_layout() == ComputerLayout::Projects
    }

    /// Every computer's chats share one list.
    fn one_computer_list(&self) -> bool {
        self.computer_layout() == ComputerLayout::OneList
    }

    /// Every row a jump or cycle reaches across computers, top to bottom,
    /// read from each computer's sidebar model.
    pub(super) fn computer_navigation(&self, cx: &App) -> Vec<ComputerRow> {
        let computers = self.row_computers(cx);
        if self.shared_project_layout() {
            let view = SharedProjectView {
                collapsed: &self.sidebar_collapsed_groups,
                expanded: &self.sidebar_threads_expanded,
            };
            let mut parts = Vec::new();
            let mut keep = Vec::new();
            for on in &computers {
                let model = self.sidebar_listing(on, Some(view), cx).model;
                let state = on.source.read(cx);
                keep.extend(model.keep.iter().map(|row| ComputerRow {
                    computer: on.key.clone(),
                    row: row.clone(),
                }));
                parts.push((
                    on.key.clone(),
                    model.shared_parts(|group| self.merged_project_key(state, group, cx)),
                ));
            }
            return sidebar_model::shared_navigation(&sidebar_model::merge_shared(
                &parts,
                view.collapsed,
                view.expanded,
                &keep,
            ));
        }
        if self.one_computer_list() {
            let entries = computers
                .iter()
                .flat_map(|on| {
                    self.peek_activity_entries(on, None, cx)
                        .into_iter()
                        .map(move |entry| (on.clone(), entry))
                })
                .collect();
            return self.activity_navigation(&self.merge_activity(entries, cx));
        }
        computers
            .iter()
            .filter(|on| !self.computer_collapsed(&on.key))
            .flat_map(|on| {
                self.sidebar_visible_order(on, cx)
                    .into_iter()
                    .map(move |row| ComputerRow {
                        computer: on.key.clone(),
                        row,
                    })
            })
            .collect()
    }

    /// Whether `key`'s group is collapsed when the sidebar groups by computer.
    fn computer_collapsed(&self, key: &str) -> bool {
        if key == crate::computers::LOCAL {
            self.local_computer_collapsed
        } else {
            self.computers
                .remote()
                .iter()
                .any(|remote| remote.key == key && remote.collapsed)
        }
    }

    /// This computer's part of the multi-computer project layout: what its
    /// model lists, and the elements that draw it.
    fn collect_shared_project_rows(
        &mut self,
        on: &RowComputer,
        view: SharedProjectView<'_>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> SharedComputerRows {
        self.pull_settings(cx);
        let mut rows = self.render_active_rows_for_computer(on, theme, Some(view), cx);
        let moving = rows
            .moving_row
            .take()
            .map(|(row, height)| self.render_moving_sidebar_session(row, height, theme));
        let parts = {
            let state = on.source.read(cx);
            rows.model
                .shared_parts(|group| self.merged_project_key(state, group, cx))
        };
        let mut elements = std::collections::HashMap::new();
        let mut headers = std::collections::HashMap::new();
        let mut pinned = Vec::new();
        let mut pinned_height = 0.;
        for (index, (row_key, height, element)) in rows.rows.into_iter().enumerate() {
            if index < rows.pinned_count {
                pinned.push(element);
                pinned_height += height;
                continue;
            }
            if let Some(project) = rows.projects.remove(&row_key) {
                if project.rows.is_empty() {
                    elements.insert(SharedPlace::Project(project.key.clone(), None), element);
                }
                for (id, element) in project.rows {
                    elements.insert(SharedPlace::Project(project.key.clone(), Some(id)), element);
                }
                headers
                    .entry(project.key)
                    .or_insert((project.title, project.header));
            } else if let Some(section) = row_key.strip_prefix("custom:") {
                elements.insert(SharedPlace::Section(section.to_owned()), element);
            }
        }
        let pinned_count = pinned.len();
        if pinned_count > 0 {
            // Only the dragged row's own computer opens a gap for it.
            let extra = self
                .sidebar_session_transfer
                .as_ref()
                .or_else(|| {
                    self.sidebar_session_return
                        .as_ref()
                        .map(|returning| &returning.transfer)
                })
                .filter(|drag| drag.payload.computer == on.key)
                .map_or(0., |_| self.sidebar_transfer_extra_gap("pinned"));
            pinned_height += extra + SIDEBAR_LIST_GAP * (pinned_count - 1) as f32;
            elements.insert(
                SharedPlace::Pinned,
                Self::render_pinned_session_group(on.key.clone(), pinned, extra, cx),
            );
        }
        SharedComputerRows {
            parts,
            elements,
            headers,
            pinned: (pinned_count, pinned_height),
            keep: rows.model.keep,
            moving,
        }
    }

    fn render_shared_projects(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let computers = self.row_computers(cx);
        let hints = self.jump_hints && !self.overlay_owns_keyboard(cx);
        // Navigation builds a second full sidebar model. Only jump chips need it.
        let navigation = hints.then(|| self.computer_navigation(cx));
        let collapsed_groups = self.sidebar_collapsed_groups.clone();
        let expanded_groups = self.sidebar_threads_expanded.clone();
        let view = SharedProjectView {
            collapsed: &collapsed_groups,
            expanded: &expanded_groups,
        };
        let mut parts = Vec::new();
        let mut keep = Vec::new();
        let mut drawn = Vec::new();
        let mut moving_rows = Vec::new();
        self.jump_hints = hints;
        for mut on in computers {
            on.slots = navigation
                .as_ref()
                .map(|rows| computer_slots(rows, &on.key));
            let label = self.computer_label(&on, cx);
            let mut rows = self.collect_shared_project_rows(&on, view, theme, cx);
            moving_rows.extend(rows.moving.take());
            keep.extend(rows.keep.drain().map(|row| ComputerRow {
                computer: on.key.clone(),
                row,
            }));
            parts.push((on.key.clone(), std::mem::take(&mut rows.parts)));
            drawn.push((label, rows));
        }
        let groups =
            sidebar_model::merge_shared(&parts, &collapsed_groups, &expanded_groups, &keep);
        let mut elements = Vec::new();
        for group in groups {
            // Pinned draws its own heading, once over every computer's pins.
            if group.key == sidebar_model::PINNED_GROUP {
                let mut lists = Vec::new();
                let mut count = 0;
                let mut height = spaces::SIDEBAR_DISCLOSURE_BODY_INSET;
                for (computer, _) in &group.parts {
                    let rows = &mut drawn[*computer].1;
                    let Some(list) = rows.elements.remove(&SharedPlace::Pinned) else {
                        continue;
                    };
                    if !lists.is_empty() {
                        height += SIDEBAR_LIST_GAP;
                    }
                    count += rows.pinned.0;
                    height += rows.pinned.1;
                    lists.push(
                        div()
                            .id(format!("{}:{}", group.key, parts[*computer].0))
                            .child(list)
                            .into_any_element(),
                    );
                }
                if !lists.is_empty() {
                    let section = self.render_pinned_section(lists, count, height, theme, cx);
                    elements.push(
                        div()
                            .pb(px(SIDEBAR_THREADS_GAP))
                            .child(section)
                            .into_any_element(),
                    );
                }
                continue;
            }
            let Some(owner) = parts.iter().position(|(key, _)| *key == group.computer) else {
                continue;
            };
            let (label, header) = if group.project {
                match drawn[owner].1.headers.remove(&group.key) {
                    Some((title, header)) => (title, Some(header)),
                    None => (group.key.clone(), None),
                }
            } else {
                (drawn[owner].0.clone(), None)
            };
            let children: Vec<AnyElement> = group
                .parts
                .iter()
                .enumerate()
                .filter_map(|(row_index, (computer, part))| {
                    let place = &parts[*computer].1[*part].place;
                    let element = drawn[*computer].1.elements.remove(place)?;
                    Some(
                        div()
                            .id(format!("{}:{}:{row_index}", group.key, parts[*computer].0))
                            .child(element)
                            .into_any_element(),
                    )
                })
                .collect();
            // A section emptied by snoozed or settled members draws nothing.
            if children.is_empty() && !group.project {
                continue;
            }
            let key = group.key;
            let page_key = format!("shared:{key}");
            let expanded = group.expanded;
            let toggle = group.toggle;
            let collapse_key = format!("shared:{key}");
            let collapsed = group.collapsed;
            elements.push(
                div()
                    .id(format!("shared-project:{key}"))
                    .debug_selector({
                        let key = key.clone();
                        move || format!("shared-project:{key}")
                    })
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id(format!("shared-project-toggle:{key}"))
                            .role(gpui::Role::Button)
                            .tab_index(0)
                            .aria_expanded(!collapsed)
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .w_full()
                            .pt(px(spaces::SIDEBAR_PROJECT_GAP))
                            .text_size(crate::typography::text_sm())
                            .text_color(theme.text)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.sidebar_collapsed_groups.remove(&collapse_key) {
                                    this.sidebar_collapsed_groups.insert(collapse_key.clone());
                                }
                                cx.notify();
                            }))
                            .child(header.unwrap_or_else(|| div().child(label).into_any_element())),
                    )
                    .when(!collapsed, |group| {
                        group.child(
                            div()
                                .flex()
                                .flex_col()
                                .pt(px(spaces::SIDEBAR_DISCLOSURE_BODY_INSET))
                                .gap(px(SIDEBAR_LIST_GAP))
                                .children(children)
                                .when(toggle, |body| {
                                    body.child(
                                        self.render_sidebar_show_more(
                                            page_key, expanded, theme, cx,
                                        ),
                                    )
                                }),
                        )
                    })
                    .into_any_element(),
            );
        }
        let rail = self.rail_enabled();
        let header = (!rail).then(|| self.render_computer_sidebar_header(theme, cx));
        let status = rail
            .then(|| self.render_cloud_sidebar_status(theme, cx))
            .flatten();
        let interns = (!rail).then(|| self.render_computer_interns(theme, cx));
        let footer = (!rail).then(|| {
            div()
                .px(px(8.))
                .min_h(px(36.))
                .flex_none()
                .flex()
                .items_center()
                .child(self.render_sidebar_footer_row(theme, cx))
        });
        div()
            .w(px((self.sidebar_content_width(cx)
                - self.workspace_gutter())
            .max(0.)))
            .h_full()
            .flex()
            .flex_col()
            .children(header)
            .children(status)
            .child(
                div()
                    .id("multi-computer-sidebar-list")
                    .debug_selector(|| "multi-computer-sidebar-list".into())
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.sidebar_scroll)
                    .px(px(Theme::SPACE_SM))
                    .children(interns)
                    .child(self.render_sidebar_list_heading(theme, cx))
                    .children(elements)
                    // The source slot stays in its project; paint the carried
                    // row once above the list, including its return animation.
                    .children(moving_rows),
            )
            .children(footer)
            .into_any_element()
    }

    pub(super) fn sidebar_owns_device(&self, state: &AppState, device: &str) -> bool {
        self.computers.remote().is_empty()
            || state
                .local_device_id
                .as_deref()
                .is_none_or(|local| local == device)
    }

    pub(super) fn computer_sidebar_chats<'a>(
        &self,
        on: &RowComputer,
        state: &'a AppState,
        now: chrono::DateTime<Utc>,
        filter: Option<&str>,
        cx: &App,
    ) -> Vec<(zuse_protocol::ChatIndicator, &'a zuse_protocol::Chat)> {
        let filter = self.computer_project_filter(on, filter, cx);
        let interns = self.state.read(cx).interns_enabled(cx);
        state
            .sidebar_chats(now, filter.as_deref())
            .into_iter()
            .filter(|(_, chat)| interns || !state.is_intern_row(chat))
            .filter(|(_, chat)| self.sidebar_owns_device(state, &chat.device_id))
            .collect()
    }

    /// Several pairing links or routes can resolve to the same computer.
    /// Keep its existing view, including drafts, when the stable identity arrives.
    pub(super) fn reconcile_computer_identities(&mut self, cx: &mut Context<Self>) {
        if !self.computers.reconcile_identities(cx) {
            return;
        }
        // The computer in front merged into another: its chat stays in
        // front on the kept one (its key is now an alias), or this
        // computer's canvas comes back when it turned out to be this one.
        let keys: Vec<String> = self
            .chat_surface
            .read(cx)
            .chat
            .remote
            .keys()
            .cloned()
            .collect();
        for key in keys {
            match self.computers.canonical_key(&key) {
                Some(kept) if kept == crate::computers::LOCAL => {
                    self.with_chat(cx, |chat, cx| chat.forget_computer(&key, cx));
                }
                Some(kept) if kept != key => {
                    let source = self.computers.remote_source(&kept);
                    self.with_chat(cx, |chat, cx| chat.rekey_computer(&key, &kept, source, cx));
                }
                Some(_) => {}
                None => self.with_chat(cx, |chat, cx| chat.forget_computer(&key, cx)),
            }
        }
        cx.notify();
    }

    #[cfg(feature = "appshots-fixture")]
    pub fn fixture_connected_sidebar(&mut self, device: &str, name: &str, cx: &mut Context<Self>) {
        let (spaces, chats, devices) = {
            let state = self.state.read(cx);
            (
                state.spaces.clone(),
                state.chats.clone(),
                state.devices.clone(),
            )
        };
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.connection = ConnectionStatus::Ready;
            state.workspace_scope = Some(WorkspaceScope::Local);
            state.local_device_id = Some(device.into());
            state.spaces = spaces;
            state.chats = chats;
            state.devices = devices;
            state.chats_synced = true;
            state.spaces_synced = true;
            state
        });
        let remote = RemoteComputer::new(
            format!("fixture-{device}"),
            name.into(),
            Recipe::Unsaved,
            state,
            cx,
        );
        self.computers.add(remote);
        cx.notify();
    }

    pub(crate) fn open_remote_workspace(
        &mut self,
        target: crate::state::RemoteTarget,
        cx: &mut Context<Self>,
    ) {
        let Some(routes) = target.routes() else {
            return;
        };
        let Some(first) = routes.routes.first() else {
            return;
        };
        let (key, label) = (first.key(), first.label());
        self.open_remote_computer(key, label, routes, Vec::new(), cx);
    }

    /// Connect another computer over its routes, unless it is already
    /// listed under this key, an alias or one of the routes. Connecting adds
    /// its rows to the sidebar; the chat in front stays. Returns its index.
    pub(super) fn open_remote_computer(
        &mut self,
        key: String,
        label: String,
        routes: crate::state::ComputerRoutes,
        aliases: Vec<String>,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let known = std::iter::once(key.clone())
            .chain(aliases.iter().cloned())
            .chain(routes.keys())
            .find_map(|known| self.computers.position(&known));
        if let Some(index) = known {
            return Some(index);
        }
        let recipe = Recipe::Routes(routes.clone());
        let mut boot = self.boot.clone();
        boot.target = Some(crate::state::RemoteTarget::Routes(routes));
        let state = cx.new(|cx| {
            let mut state = AppState::new();
            state.sidebar_only = true;
            state.computer_label = Some(label.clone());
            state.watch_clock_transitions(cx);
            state
        });
        crate::desktop_analytics::register(&state, cx);
        AppState::bootstrap(state.clone(), boot.clone(), cx);
        let mut remote = RemoteComputer::new(key, label, recipe, state, cx);
        remote.aliases = aliases;
        let index = self.computers.add(remote);
        cx.notify();
        Some(index)
    }

    fn computer_heading(
        &self,
        on: &RowComputer,
        index: Option<usize>,
        label: String,
        collapsed: bool,
        (status, note): (&'static str, Option<String>),
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = on.front;
        let computer = on.key.clone();
        let id = index.map_or_else(
            || "local-computer".to_owned(),
            |index| format!("remote-computer-{index}"),
        );
        div()
            .id(format!("{id}-heading"))
            .debug_selector({
                let id = id.clone();
                move || format!("{id}-heading")
            })
            .flex()
            .items_center()
            .gap(px(6.))
            .py(px(7.))
            .px(px(4.))
            .child(
                div()
                    .id(format!("{id}-toggle"))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .role(gpui::Role::Button)
                    .tab_index(0)
                    .aria_label(format!(
                        "{} {label}",
                        if collapsed { "Expand" } else { "Collapse" }
                    ))
                    .aria_expanded(!collapsed)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(index) = index {
                            if let Some(remote) = this.computers.remote_mut(index) {
                                remote.collapsed = !collapsed;
                            }
                        } else {
                            this.local_computer_collapsed = !collapsed;
                        }
                        cx.notify();
                    }))
                    .child(
                        icon(if collapsed {
                            icons::ALT_ARROW_RIGHT
                        } else {
                            icons::ALT_ARROW_DOWN
                        })
                        .size(px(11.))
                        .text_color(theme.text_faint),
                    )
                    .child(
                        icon(icons::REMOTE_SERVER)
                            .size(px(13.))
                            .text_color(if active { theme.text } else { theme.text_muted }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::typography::text_xs())
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text_muted)
                            .child(label),
                    )
                    .when(!status.is_empty(), |el| {
                        el.child(
                            div()
                                .id(format!("{id}-status"))
                                .text_size(crate::typography::text_xs())
                                .text_color(theme.text_faint)
                                .child(status)
                                .when_some(note, |el, note| el.tip(note)),
                        )
                    }),
            )
            .child(
                div()
                    .id(format!("{id}-new-chat"))
                    .role(gpui::Role::Button)
                    .tab_index(0)
                    .aria_label("New thread on this computer")
                    .cursor_pointer()
                    .rounded(px(4.))
                    .p(px(3.))
                    .hover(|el| el.bg(theme.glass_hover()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.front_computer(&computer, cx) {
                            this.open_new_session_on_front(None, cx);
                        }
                    }))
                    .child(icon(icons::PLUS).size(px(12.)).text_color(theme.text_muted)),
            )
            .into_any_element()
    }

    /// The heading's word for this computer's health, and a note on how old
    /// what it shows is (and why it is blocked) while it is not connected.
    fn computer_status(&self, on: &RowComputer, cx: &App) -> (&'static str, Option<String>) {
        use crate::computers::{Freshness, Health};
        let state = on.source.read(cx);
        let health = Health::of(state);
        let freshness = Freshness::of(state).note(Utc::now());
        let note = match &health {
            Health::Blocked(reason) => Some(match freshness {
                Some(freshness) => format!("{reason}. {freshness}."),
                None => reason.clone(),
            }),
            Health::Connected | Health::Connecting | Health::Starting => None,
            Health::Offline | Health::Asleep => freshness.map(|freshness| format!("{freshness}.")),
        };
        (health.label(), note)
    }

    /// Layout is shared.
    pub(super) fn sync_computer_sidebar_layout(&mut self, cx: &mut Context<Self>) {
        self.pull_settings(cx);
        // Each computer's own sidebar upkeep: its pins and sections, snooze
        // deadlines and a custom snooze opened on a scope that changed.
        for on in self.row_computers(cx) {
            if !on.is_local() {
                self.reconcile_sidebar_pins(&on, cx);
                self.schedule_attention_wake(&on, cx);
                self.close_stale_snooze_dialog(&on, cx);
            }
        }
    }

    /// Activity across computers: `entries` from every computer as one list
    /// in display order, and whether each row shows.
    fn merge_activity(
        &self,
        mut entries: Vec<(RowComputer, ActivityEntry)>,
        cx: &App,
    ) -> Vec<(RowComputer, ActivityEntry, bool)> {
        // Match each checkout by repository identity. Space IDs differ between computers.
        if let Some(filter) = self.settings.space_filter.as_deref() {
            let project = self
                .sidebar_filter_space(filter, cx)
                .as_ref()
                .map(shared_project_key);
            entries.retain(|(_, entry)| project.is_some() && entry.project_key == project);
        }
        entries.sort_by(|(_, a), (_, b)| {
            a.shelf
                .cmp(&b.shelf)
                .then(b.rank.cmp(&a.rank))
                .then_with(|| a.id.key().cmp(&b.id.key()))
        });
        // Several computers can list the same cloud chat. Use the computer with that chat open
        // so its selection stays accurate.
        let open: std::collections::HashSet<RowId> = entries
            .iter()
            .filter(|(on, entry)| entry.id.is_cloud() && on.front && entry.selected(self, on, cx))
            .map(|(_, entry)| entry.id.clone())
            .collect();
        let mut seen = std::collections::HashSet::new();
        entries.retain(|(on, entry)| {
            !entry.id.is_cloud()
                || ((!open.contains(&entry.id) || on.front) && seen.insert(entry.id.clone()))
        });
        let shown = self.activity_shown(
            entries
                .iter()
                .map(|(on, entry)| (entry.shelf, entry.selected(self, on, cx))),
        );
        entries
            .into_iter()
            .zip(shown)
            .map(|((on, entry), shown)| (on, entry, shown))
            .collect()
    }

    /// The rows a jump or cycle reaches in [`Self::merge_activity`]'s list.
    fn activity_navigation(
        &self,
        entries: &[(RowComputer, ActivityEntry, bool)],
    ) -> Vec<ComputerRow> {
        entries
            .iter()
            .filter(|(_, _, shown)| *shown)
            .map(|(on, entry, _)| ComputerRow {
                computer: on.key.clone(),
                row: entry.id.clone(),
            })
            .collect()
    }

    fn render_shared_activity(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut entries = Vec::new();
        for on in self.row_computers(cx) {
            let listed = self.activity_entries_for_filter(&on, None, cx);
            self.schedule_activity_wake(&on, cx);
            entries.extend(listed.into_iter().map(|entry| (on.clone(), entry)));
        }
        let entries = self.merge_activity(entries, cx);
        let navigation = (self.jump_hints && !self.overlay_owns_keyboard(cx))
            .then(|| self.activity_navigation(&entries));
        let mut by_computer = std::collections::HashMap::new();
        let rows = entries
            .into_iter()
            .map(|(on, entry, shown)| {
                if !shown {
                    return (entry, false, Empty.into_any_element());
                }
                let slots = by_computer.entry(on.key.clone()).or_insert_with(|| {
                    navigation
                        .as_ref()
                        .map(|rows| computer_slots(rows, &on.key))
                        .unwrap_or_default()
                });
                let row = self.render_activity_entry(&on, &entry, slots, theme, cx);
                let row = div()
                    .id(SharedString::from(format!(
                        "activity-computer-{}-{}",
                        on.key,
                        entry.id.key()
                    )))
                    .child(row)
                    .into_any_element();
                (entry, shown, row)
            })
            .collect();
        let own = self.own_rows();
        let rows = self.render_activity_shelves(&own, rows, theme, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(SIDEBAR_LIST_GAP))
            .children(rows.rows.into_iter().map(|(_, _, row)| row))
            .into_any_element()
    }

    /// The name a row uses for its computer: the computer's own device name,
    /// else its connection's label.
    fn computer_row_name(&self, on: &RowComputer, cx: &App) -> String {
        let state = on.source.read(cx);
        state
            .local_device_id
            .as_deref()
            .and_then(|device| state.device_name(device))
            .map(str::to_owned)
            .unwrap_or_else(|| self.computer_label(on, cx))
    }

    /// A computer's heading: "This computer", or another computer's
    /// connection label.
    fn computer_label(&self, on: &RowComputer, _cx: &App) -> String {
        if on.is_local() {
            return "This computer".into();
        }
        self.computers
            .remote()
            .iter()
            .find(|remote| remote.key == on.key)
            .map(|remote| remote.label.clone())
            .unwrap_or_default()
    }

    /// Rows name their computer only while the list holds chats from more
    /// than one computer and does not already group them by computer.
    fn sync_row_computer_names(&mut self, cx: &mut Context<Self>) {
        let now = Utc::now();
        let filter = self.settings.space_filter.clone();
        let computers = self.row_computers(cx);
        let names = self.computer_layout() != ComputerLayout::Groups
            && rows_name_computers(computers.iter().map(|on| {
                let state = on.source.read(cx);
                self.computer_sidebar_chats(on, state, now, filter.as_deref(), cx)
                    .len()
            }));
        self.row_computer_names = if names {
            computers
                .iter()
                .map(|on| (on.key.clone(), self.computer_row_name(on, cx)))
                .collect()
        } else {
            Default::default()
        };
    }

    pub(super) fn render_multi_computer_sidebar(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.sync_computer_sidebar_layout(cx);
        self.sync_row_computer_names(cx);
        if self.shared_project_layout() {
            return self.render_shared_projects(theme, cx);
        }
        let groups = if self.one_computer_list() {
            vec![self.render_shared_activity(theme, cx)]
        } else {
            self.render_computer_groups(theme, cx)
        };
        let rail = self.rail_enabled();
        let header = (!rail).then(|| self.render_computer_sidebar_header(theme, cx));
        let status = rail
            .then(|| self.render_cloud_sidebar_status(theme, cx))
            .flatten();
        let interns = (!rail).then(|| self.render_computer_interns(theme, cx));
        let footer = (!rail).then(|| {
            div()
                .px(px(8.))
                .min_h(px(36.))
                .flex_none()
                .flex()
                .items_center()
                .child(self.render_sidebar_footer_row(theme, cx))
        });
        let list = div()
            .id("multi-computer-sidebar-list")
            .debug_selector(|| "multi-computer-sidebar-list".into())
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.sidebar_scroll)
            .px(px(Theme::SPACE_SM))
            .children(interns)
            .child(self.render_sidebar_list_heading(theme, cx))
            .children(groups);
        div()
            .w(px((self.sidebar_content_width(cx)
                - self.workspace_gutter())
            .max(0.)))
            .h_full()
            .flex()
            .flex_col()
            .children(header)
            .children(status)
            .child(
                crate::edge_fade::edge_faded(SIDEBAR_GLASS_FADE_BAND, true, true, list)
                    .fade_overflow_y(&self.sidebar_scroll),
            )
            .children(footer)
            .into_any_element()
    }

    /// One group per computer, each under its heading.
    fn render_computer_groups(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let navigation = (self.jump_hints && !self.overlay_owns_keyboard(cx))
            .then(|| self.computer_navigation(cx));
        let mut groups = Vec::new();
        for mut on in self.row_computers(cx) {
            on.slots = navigation
                .as_ref()
                .map(|rows| computer_slots(rows, &on.key));
            let index = self.computers.position(&on.key);
            let label = if on.is_local() {
                self.computer_label(&on, cx)
            } else {
                self.computer_row_name(&on, cx)
            };
            let collapsed = self.computer_collapsed(&on.key);
            let status = self.computer_status(&on, cx);
            let heading = self.computer_heading(&on, index, label, collapsed, status, theme, cx);
            let group = match index {
                None => div().id("computer-local-projects"),
                Some(index) => div()
                    .id(("computer-remote-projects", index))
                    .debug_selector(move || format!("computer-remote-projects-{index}")),
            };
            groups.push(
                group
                    .flex()
                    .flex_col()
                    .child(heading)
                    .when(!collapsed, |el| {
                        let items = self.render_sidebar_session_items(&on, theme, cx);
                        el.child(items.list).children(items.moving_row)
                    })
                    .into_any_element(),
            );
        }
        groups
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::computers::ChatRef;
    use gpui::TestAppContext;

    fn test_boot(dir: &std::path::Path) -> EngineBootConfig {
        EngineBootConfig {
            target: None,
            data_dir: dir.into(),
            ipc_port: 0,
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None,
            org_id: None,
            workos_client_id: None,
            default_harness: zuse_protocol::HarnessId::Mock,
        }
    }

    fn init_app(dir: &std::path::Path, cx: &mut TestAppContext) {
        cx.update(|cx| {
            settings::init(settings::UiSettings::default(), dir, cx);
            crate::history::init(
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                cx,
            );
            gpui_base::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
            crate::shell::apply_keymap(
                cx,
                &settings::KeymapConfig::default(),
                settings::ComposerSendBehavior::default(),
            );
        });
    }

    /// A computer's state as its engine reported it: its device, two
    /// projects and one chat.
    fn seed_state(state: &Entity<AppState>, name: &str, device: &str, cx: &mut App) {
        state.update(cx, |state, cx| {
            state.connection = ConnectionStatus::Ready;
            state.workspace_scope = Some(WorkspaceScope::Local);
            state.local_device_id = Some(name.into());
            state.spaces = ["project", "empty"].into_iter().map(|id| serde_json::from_value(serde_json::json!({
                "id": id, "deviceId": name, "path": format!("/{name}/{id}"), "createdAt": Utc::now()
            })).unwrap()).collect();
            state.chats = vec![serde_json::from_value(serde_json::json!({
                "id": format!("{name}-chat"), "title": format!("{name} thread"), "spaceId": "project",
                "deviceId": name, "archived": false, "createdAt": Utc::now(),
                "config": {"harness": "claude-code", "model": "claude-haiku-4-5",
                    "reasoning": null, "modelOptions": {}, "sandbox": "read-only"}
            })).unwrap()];
            state.devices = vec![
                serde_json::from_value(serde_json::json!({
                    "id": name, "name": device, "platform": "linux", "lastSeenAt": null
                }))
                .unwrap(),
            ];
            state.chats_synced = true;
            state.spaces_synced = true;
            cx.notify();
        });
    }

    fn seed_computer(shell: &mut Shell, name: &str, cx: &mut Context<Shell>) {
        shell.settings.sidebar_organization = SidebarOrganization::ByProject;
        shell.reduced_motion = true;
        let state = shell.state.clone();
        seed_state(&state, name, "Laptop", cx);
    }

    struct SidebarHost(Entity<Shell>, bool);
    impl Render for SidebarHost {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            if self.1 {
                div().size_full().child(self.0.clone())
            } else {
                div()
                    .w(px(300.))
                    .h(px(850.))
                    .child(self.0.read(cx).sidebar_pane.clone())
            }
        }
    }

    fn menu_redraw(cx: &mut gpui::VisualTestContext) {
        cx.run_until_parked();
        let exit = crate::motion::MENU_OUT
            .total()
            .mul_f32(crate::motion::speed_scale());
        std::thread::sleep(exit);
        cx.executor().advance_clock(exit);
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear();
        })
    }

    /// The text of the composer in front: the front computer's.
    fn prompt(shell: &Entity<Shell>, cx: &mut gpui::VisualTestContext) -> String {
        shell.read_with(cx, |shell, cx| {
            shell
                .chat(cx)
                .composer()
                .read(cx)
                .input
                .read(cx)
                .text()
                .to_owned()
        })
    }

    fn focus_prompt(shell: &Entity<Shell>, cx: &mut gpui::VisualTestContext) {
        let input = shell.read_with(cx, |shell, cx| {
            shell
                .chat(cx)
                .composer()
                .read(cx)
                .input
                .read(cx)
                .focus_handle(cx)
        });
        cx.update(|window, cx| window.focus(&input, cx));
    }

    /// This computer plus two others, `macbook` and `server`, each listed
    /// with its own state and no surface of its own. Returns the server's
    /// state.
    fn composer_menu_fixture(
        cx: &mut TestAppContext,
    ) -> (
        tempfile::TempDir,
        Entity<Shell>,
        Entity<AppState>,
        &mut gpui::VisualTestContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        init_app(dir.path(), cx);
        let boot = test_boot(dir.path());
        let (host, cx) = cx.add_window_view(|_, cx| {
            let root = cx.new(|cx| {
                let state = cx.new(|_| AppState::new());
                let mut shell = Shell::new(state, boot.clone(), cx);
                seed_computer(&mut shell, "local", cx);
                shell
            });
            root.update(cx, |root, cx| {
                for (name, device) in [("macbook", "MacBook"), ("server", "Server")] {
                    let state = cx.new(|_| {
                        let mut state = AppState::new();
                        state.sidebar_only = true;
                        state
                    });
                    seed_state(&state, name, device, cx);
                    let remote = RemoteComputer::new(
                        name.into(),
                        format!("http://{name}:27657"),
                        Recipe::Unsaved,
                        state,
                        cx,
                    );
                    root.computers.add(remote);
                }
            });
            SidebarHost(root, true)
        });
        let root = host.read_with(cx, |host, _| host.0.clone());
        let server = remote_state(&root, "server", cx);
        menu_redraw(cx);
        focus_prompt(&root, cx);
        cx.simulate_input("Carry this prompt");
        (dir, root, server, cx)
    }

    fn remote_state(
        root: &Entity<Shell>,
        key: &str,
        cx: &mut gpui::VisualTestContext,
    ) -> Entity<AppState> {
        root.read_with(cx, |root, _| root.computers.client_of(key).unwrap())
    }

    fn settings_redraw(cx: &mut gpui::VisualTestContext) {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear();
        })
    }

    /// Open chat `chat` on computer `computer` from its sidebar row.
    fn open_on(root: &Entity<Shell>, computer: &str, chat: &str, cx: &mut gpui::VisualTestContext) {
        cx.update(|_, cx| {
            root.update(cx, |root, cx| {
                root.open_computer_chat(
                    ComputerRow {
                        computer: computer.into(),
                        row: RowId::Chat(chat.into()),
                    },
                    cx,
                )
            })
        });
        settings_redraw(cx);
    }

    fn front(root: &Entity<Shell>, cx: &mut gpui::VisualTestContext) -> Option<ChatRef> {
        root.read_with(cx, |root, cx| root.front_chat(cx))
    }

    /// Which computers' states have a selected chat: only the one in front
    /// may.
    fn selections(root: &Entity<Shell>, cx: &mut gpui::VisualTestContext) -> Vec<String> {
        root.read_with(cx, |root, cx| {
            root.computers
                .iter()
                .filter(|computer| computer.client.read(cx).selected_chat.is_some())
                .map(|computer| computer.key.clone())
                .collect()
        })
    }

    /// This computer's engine as the cloud sees it: signed in, and an Intern's
    /// computer starting, or asleep when `paused`. Counts the wakes asked of
    /// it, and the non-interactive connections opened through it.
    #[derive(Default)]
    struct CloudController {
        paused: std::sync::atomic::AtomicBool,
        /// No network: no computer can be reached.
        offline: bool,
        wakes: std::sync::atomic::AtomicUsize,
        /// Messages handed to this computer's engine (`OutboxSend`).
        admitted: std::sync::Mutex<Vec<serde_json::Value>>,
        connections: std::sync::atomic::AtomicUsize,
        /// What `CloudHistory` answers (a computer's saved history and its
        /// row), and every read asked of it.
        history: std::sync::Mutex<Option<serde_json::Value>>,
        history_reads: std::sync::Mutex<Vec<serde_json::Value>>,
        /// What this disk saved for the computer (`CloudHistory` with
        /// `cacheOnly`), and how many times it was read.
        cached: std::sync::Mutex<Option<serde_json::Value>>,
        cached_reads: std::sync::atomic::AtomicUsize,
        /// Serve this computer's chats as an Intern turn that saved an
        /// automation ([`automation_turn`]).
        intern_transcript: bool,
        /// Every Intern automations call asked of this computer.
        automation_calls: std::sync::Mutex<Vec<serde_json::Value>>,
        /// Every runtime repair asked for; the first one never gets an answer.
        repairs: std::sync::Mutex<Vec<serde_json::Value>>,
        /// Every Intern command asked for, and what the next one answers.
        intern_commands: std::sync::Mutex<Vec<serde_json::Value>>,
        intern_answer: std::sync::Mutex<Option<Result<serde_json::Value, String>>>,
    }

    #[async_trait::async_trait]
    impl zuse_rpc::RpcService for CloudController {
        async fn handle(
            &self,
            method: &str,
            params: serde_json::Value,
        ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
            use futures::StreamExt as _;
            use serde_json::json;
            use zuse_protocol::methods;
            if method == zuse_protocol::control::INTERN_AUTOMATIONS {
                self.automation_calls.lock().unwrap().push(params);
                return Ok(zuse_rpc::RpcReply::Value(json!([])));
            }
            if method == methods::CLOUD_RUNTIME_REPAIR {
                let mut repairs = self.repairs.lock().unwrap();
                repairs.push(params.clone());
                if repairs.len() == 1 {
                    return Err(zuse_rpc::RpcError::Transport("connection lost".into()));
                }
                return Ok(zuse_rpc::RpcReply::Value(json!({
                    "accountId": "owner", "organizationId": null,
                    "workspaceId": params["workspaceId"],
                    "runtimeRepair": {"operationId": "repair-1", "state": "quiescing"}})));
            }
            if method == zuse_protocol::control::INTERN_COMMAND {
                self.intern_commands.lock().unwrap().push(params);
                return match self.intern_answer.lock().unwrap().take() {
                    Some(Ok(value)) => Ok(zuse_rpc::RpcReply::Value(value)),
                    Some(Err(why)) => Err(zuse_rpc::RpcError::Failed(why)),
                    None => Err(zuse_rpc::RpcError::UnknownMethod(method.to_owned())),
                };
            }
            if self.intern_transcript && method == methods::WATCH_DOC_MESSAGES {
                return Ok(automation_turn_stream());
            }
            if method == methods::CLOUD_HISTORY && params["cacheOnly"] == true {
                self.cached_reads
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                return Ok(zuse_rpc::RpcReply::Value(
                    self.cached.lock().unwrap().clone().unwrap_or_else(|| {
                        json!({"accountId": "owner", "organizationId": null,
                            "provisional": true, "head": null})
                    }),
                ));
            }
            if method == methods::CLOUD_HISTORY {
                self.history_reads.lock().unwrap().push(params);
                return self
                    .history
                    .lock()
                    .unwrap()
                    .clone()
                    .map(zuse_rpc::RpcReply::Value)
                    .ok_or_else(|| zuse_rpc::RpcError::UnknownMethod(method.to_owned()));
            }
            use std::sync::atomic::Ordering::SeqCst;
            // The server's admission of a message from a cloud computer's
            // composer (a cloud chat's or a cloud Intern's, one path): a
            // foreground run asks it to wake a sleeping computer.
            if method == methods::OUTBOX_SEND {
                // The server wakes a sleeping computer for a message that
                // runs now.
                if params["submit"]["intent"] == "run" && self.paused.load(SeqCst) {
                    self.wakes.fetch_add(1, SeqCst);
                }
                self.admitted.lock().unwrap().push(params.clone());
                return Ok(zuse_rpc::RpcReply::Value(
                    crate::composer::cloud::test_chat::taken(&params),
                ));
            }
            let initial = match method {
                methods::CLOUD_ACCOUNT_STATUS => json!({"user":{"id":"owner"}}),
                methods::CLOUD_ENVIRONMENT if self.offline => {
                    return Err(zuse_rpc::RpcError::Transport("no network".into()));
                }
                methods::CLOUD_ENVIRONMENT if params["interactiveResume"] == true => {
                    self.wakes.fetch_add(1, SeqCst);
                    json!({"state":"starting"})
                }
                methods::CLOUD_ENVIRONMENT => {
                    self.connections.fetch_add(1, SeqCst);
                    if self.paused.load(SeqCst) {
                        json!({
                            "state":"paused",
                            "message": zuse_engine::cloud::environment::PAUSED_MESSAGE
                        })
                    } else {
                        json!({"state":"starting"})
                    }
                }
                _ => return Err(zuse_rpc::RpcError::UnknownMethod(method.to_owned())),
            };
            Ok(zuse_rpc::RpcReply::Stream(Box::pin(
                futures::stream::once(async move { initial }).chain(futures::stream::pending()),
            )))
        }
    }

    /// An Intern's cloud computer's own engine, once its relayed connection is
    /// up: each doc's live transcript (one reply, `live-<doc>`), and the
    /// Intern's usage.
    struct InternComputer;

    #[async_trait::async_trait]
    impl zuse_rpc::RpcService for InternComputer {
        async fn handle(
            &self,
            method: &str,
            params: serde_json::Value,
        ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
            use futures::StreamExt as _;
            match method {
                zuse_protocol::methods::WATCH_DOC_MESSAGES => {
                    let doc = params["chatId"].as_str().unwrap_or_default();
                    let frame = serde_json::json!(zuse_doc::TranscriptUpdate {
                        frame: zuse_doc::TranscriptFrame::reset(&[reply(&format!("live-{doc}"))]),
                        context_usage: None,
                        thread_goal: None,
                        rewind: None,
                        replay_baseline: None,
                        rejected_sends: Vec::new(),
                    });
                    Ok(zuse_rpc::RpcReply::Stream(Box::pin(
                        futures::stream::once(async move { frame })
                            .chain(futures::stream::pending()),
                    )))
                }
                zuse_protocol::usage::INTERN_SUMMARY => Ok(zuse_rpc::RpcReply::Value(
                    serde_json::json!(zuse_protocol::usage::ScopedSummary {
                        generated_at: Utc::now(),
                        summary: zuse_protocol::usage::Summary {
                            cost_usd: Some(1.25),
                            record_count: 3,
                            ..Default::default()
                        },
                        partial: false,
                        by_day: Vec::new(),
                        by_model: Vec::new(),
                        by_funding: Vec::new(),
                        by_machine: Vec::new(),
                        by_chat: Vec::new(),
                        chat_machines: Default::default(),
                        compute: None,
                        team_minutes: None,
                    }),
                )),
                _ => Err(zuse_rpc::RpcError::UnknownMethod(method.to_owned())),
            }
        }
    }

    /// A cloud Intern's computer whose coordinator turn saved an automation;
    /// records the automations calls asked of it.
    #[derive(Default)]
    struct AutomationComputer {
        automation_calls: std::sync::Mutex<Vec<serde_json::Value>>,
    }

    #[async_trait::async_trait]
    impl zuse_rpc::RpcService for AutomationComputer {
        async fn handle(
            &self,
            method: &str,
            params: serde_json::Value,
        ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
            match method {
                zuse_protocol::methods::WATCH_DOC_MESSAGES => Ok(automation_turn_stream()),
                zuse_protocol::control::INTERN_AUTOMATIONS => {
                    self.automation_calls.lock().unwrap().push(params);
                    Ok(zuse_rpc::RpcReply::Value(serde_json::json!([])))
                }
                _ => InternComputer.handle(method, params).await,
            }
        }
    }

    /// A coordinator turn that saved "Hourly SEO check" with its
    /// `intern_automation` tool, folded from the agent's events and
    /// sanitized as the engine does, then said so.
    fn automation_turn() -> zuse_model::SessionMessageEntry {
        use zuse_protocol::{AgentEvent, ToolCall};
        let automation = serde_json::json!({
            "id": "auto-1", "revision": 1, "createdAt": 1, "updatedAt": 1,
            "nextRunAt": null, "needsApproval": true,
            "config": {"name": "Hourly SEO check", "enabled": false, "prompt": "Check rankings"}
        });
        let mut parts = Vec::new();
        for event in [
            AgentEvent::ToolCall {
                id: "save".into(),
                call: ToolCall::Mcp {
                    server: "zuse".into(),
                    tool: "intern_automation".into(),
                    input: Some(serde_json::json!({"internId": "z", "action": "save",
                        "automation": {"name": "Hourly SEO check", "prompt": "Check rankings",
                            "triggers": [{"_tag": "schedule", "cron": "0 * * * *"}]}})),
                },
            },
            AgentEvent::ToolResult {
                id: "save".into(),
                is_error: false,
                output: Some(automation.to_string()),
                diff: None,
            },
        ] {
            zuse_model::fold_event_into_parts(&mut parts, &event);
        }
        for part in &mut parts {
            if let zuse_model::MessagePart::Tool { call, .. } = part {
                *call = zuse_model::sanitize_tool_call(call);
            }
        }
        parts.push(zuse_model::MessagePart::Text {
            id: "said".into(),
            text: "Hourly automation created. Turn it on from my page.".into(),
        });
        zuse_model::SessionMessageEntry {
            parts,
            status: Some(zuse_model::MessageStatus::Complete),
            ..reply("saved")
        }
    }

    fn automation_turn_stream() -> zuse_rpc::RpcReply {
        use futures::StreamExt as _;
        let frame = serde_json::json!(zuse_doc::TranscriptUpdate {
            frame: zuse_doc::TranscriptFrame::reset(&[automation_turn()]),
            context_usage: None,
            thread_goal: None,
            rewind: None,
            replay_baseline: None,
            rejected_sends: Vec::new(),
        });
        zuse_rpc::RpcReply::Stream(Box::pin(
            futures::stream::once(async move { frame }).chain(futures::stream::pending()),
        ))
    }

    fn reply(id: &str) -> zuse_model::SessionMessageEntry {
        zuse_model::SessionMessageEntry {
            id: id.into(),
            role: zuse_model::MessageRole::Assistant,
            parts: vec![],
            created_at: 0,
            device_id: String::new(),
            status: None,
            continuation_of: None,
            duration_ms: None,
        }
    }

    /// The owner's new cloud Intern "seo agent" on computer `seo-computer`,
    /// with one thread on `thread-computer` (session `s-1` there).
    fn seo_intern() -> zuse_protocol::interns::Intern {
        let launch = serde_json::json!({"internId": "seo", "commandId": "intern-launch-seo",
            "action": {"type": "create", "config": {"name": "seo agent", "purpose": "",
                "homeDeviceId": "cloud-device", "workerDeviceId": "cloud-device",
                "repositories": [],
                "coordinatorModel": {"harness": "claude-code", "model": "claude-sonnet-5"},
                "maxConcurrentWorkers": 4, "maxFollowups": 3}}});
        let mut intern = zuse_protocol::interns::launch_placeholder(&launch).unwrap();
        intern.workers = serde_json::from_value(serde_json::json!([{"chatId": "intern-worker-1",
            "deviceId": "", "spaceId": "", "objective": "Keyword research", "followups": 0}]))
        .unwrap();
        intern
    }

    /// The account's list now names the Intern, its computer and its thread.
    fn list_seo_intern(state: &Entity<AppState>, cx: &mut gpui::VisualTestContext) {
        let intern = seo_intern();
        state.update(cx, |state, cx| {
            let snapshot: zuse_protocol::interns::InternSnapshot =
                serde_json::from_value(serde_json::json!({
                    "intern": intern, "files": [], "events": [],
                    "threads": {"intern-worker-1":
                        {"workspaceId": "thread-computer", "sessionId": "s-1"}}}))
                .unwrap();
            state
                .cloud_intern_workspaces
                .insert(intern.id.clone(), "seo-computer".into());
            state
                .cloud_intern_snapshots
                .insert(intern.id.clone(), snapshot);
            state.interns = vec![intern];
            cx.notify();
        });
    }

    fn pump_cloud(runtime: &tokio::runtime::Runtime, cx: &mut gpui::VisualTestContext) {
        for _ in 0..8 {
            cx.run_until_parked();
            runtime.block_on(tokio::task::yield_now());
        }
    }

    /// A window whose computer is signed in to the cloud, through
    /// `controller`, with Interns on; the account has not listed any yet.
    fn cloud_intern_window(
        cx: &mut TestAppContext,
        controller: std::sync::Arc<CloudController>,
    ) -> (
        tempfile::TempDir,
        tokio::runtime::Runtime,
        Entity<Shell>,
        Entity<AppState>,
        &mut gpui::VisualTestContext,
    ) {
        cloud_intern_window_for(cx, controller, "user:owner")
    }

    /// [`cloud_intern_window`], with Interns turned on for `scope`.
    fn cloud_intern_window_for<'a>(
        cx: &'a mut TestAppContext,
        controller: std::sync::Arc<CloudController>,
        scope: &str,
    ) -> (
        tempfile::TempDir,
        tokio::runtime::Runtime,
        Entity<Shell>,
        Entity<AppState>,
        &'a mut gpui::VisualTestContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let entered = runtime.enter();
        init_app(dir.path(), cx);
        cx.update(|cx| {
            gpui_tokio::init_from_handle(cx, runtime.handle().clone());
            settings::update(settings::SavePolicy::Immediate, cx, |settings| {
                settings.experimental_interns.insert(scope.into());
                // First-run onboarding covers the window and takes its clicks.
                settings
                    .onboarding_completed_workspaces
                    .insert("personal:owner".into());
            });
        });
        let state = cx.new(|_| AppState::new());
        state.update(cx, |state, _| {
            state.set_test_engine(crate::state::EngineHandle::from_test_client(
                zuse_rpc::memory_client(controller),
            ));
            state.apply_cloud_account(serde_json::json!({"user":{"id":"owner"}}));
        });
        let boot = test_boot(dir.path());
        let (root, cx) = cx.add_window_view(|_, cx| Shell::new(state.clone(), boot, cx));
        pump_cloud(&runtime, cx);
        drop(entered);
        (dir, runtime, root, state, cx)
    }

    /// The computer `key`'s state, connected to its relayed engine (the
    /// `InternComputer` fake), with its chat `chat` selected again so its
    /// transcript streams from that engine.
    fn connect_intern_computer(
        root: &Entity<Shell>,
        key: &str,
        chat: &str,
        cx: &mut gpui::VisualTestContext,
    ) -> Entity<AppState> {
        connect_intern_computer_to(root, key, chat, std::sync::Arc::new(InternComputer), cx)
    }

    /// [`connect_intern_computer`], with `engine` as that computer's engine.
    fn connect_intern_computer_to(
        root: &Entity<Shell>,
        key: &str,
        chat: &str,
        engine: std::sync::Arc<dyn zuse_rpc::RpcService>,
        cx: &mut gpui::VisualTestContext,
    ) -> Entity<AppState> {
        let client = root.read_with(cx, |shell, _| shell.computers.client_of(key).unwrap());
        client.update(cx, |state, cx| {
            state.set_test_engine(crate::state::EngineHandle::from_test_client(
                zuse_rpc::memory_client(engine),
            ));
            state.connection = ConnectionStatus::Ready;
            state.select_chat(None, cx);
            state.select_chat(Some(chat.to_owned()), cx);
        });
        client
    }

    /// A new cloud Intern's conversation is its computer's chat, opened in
    /// the same views as this computer's (another computer, read through its
    /// relayed engine). Fed the same session events, it reads exactly like a
    /// local Intern's state: the plain thinking line from the moment it opens
    /// on a computer still starting (never a starting banner or word), its question still up when the owner
    /// types instead of answering, and the Intern working line while a turn
    /// runs. (ZAP-9)
    #[gpui::test]
    fn a_new_cloud_intern_opens_on_its_computer_and_reads_starting(cx: &mut TestAppContext) {
        use crate::turn_activity::{Line, TurnActivity};
        let controller = std::sync::Arc::new(CloudController::default());
        let (_dir, runtime, root, state, cx) = cloud_intern_window(cx, controller);
        let _entered = runtime.enter();
        let intern = seo_intern();
        let coordinator = intern.coordinator_chat_id.clone();
        // What the Intern's creation does once the server answers.
        list_seo_intern(&state, cx);
        assert!(root.update(cx, |shell, cx| {
            shell.open_cloud_intern_chat(&coordinator, cx)
        }));
        pump_cloud(&runtime, cx);
        let key = crate::computers::cloud_key("seo-computer");
        let client = root.read_with(cx, |shell, cx| {
            assert_eq!(shell.front_key(cx), key, "its computer is in front");
            assert_eq!(shell.intern_ui.computer, key);
            assert!(
                shell.computers.remote().is_empty(),
                "never a sidebar computer"
            );
            shell
                .computers
                .client_of(&key)
                .expect("its computer is listed")
        });
        // A local Intern's state, fed the same session events.
        let local = cx.new(|_| {
            let mut local = AppState::new();
            local.interns = vec![intern.clone()];
            local.selected_chat = Some(coordinator.clone());
            local
        });
        let line = |state: &Entity<AppState>, cx: &mut gpui::VisualTestContext| {
            state.read_with(cx, |state, _| {
                TurnActivity::local(state, &coordinator, Utc::now()).line
            })
        };
        let question = |state: &Entity<AppState>, cx: &mut gpui::VisualTestContext| {
            state.read_with(cx, |state, _| {
                crate::composer::pending_input_request(&state.transcript).map(|(id, _)| id)
            })
        };
        client.read_with(cx, |client, _| {
            assert!(client.hosted_on_cloud_computer);
            assert_eq!(client.selected_chat.as_deref(), Some(coordinator.as_str()));
            assert!(client.selected_chat_is_intern_coordinator());
            assert!(client.transcript.is_empty(), "nothing said yet");
        });
        let starting = Line::Working {
            since: None,
            notice: None,
        };
        assert_eq!(line(&client, cx), starting, "never an empty chat");
        assert_eq!(
            line(&local, cx),
            line(&client, cx),
            "same as a local Intern"
        );

        // Its hello asks where to start, and the owner types instead of
        // answering: the question stays up on both, as it does locally.
        let mut hello = reply("hello");
        hello.parts = vec![zuse_model::MessagePart::Input {
            id: "ask".into(),
            request_id: "start".into(),
            questions: vec![
                serde_json::from_value(serde_json::json!({"id": "q", "header": "Start",
                    "question": "Where should we start?", "options": ["Keyword research"]}))
                .unwrap(),
            ],
            resolved: false,
            answers: Vec::new(),
        }];
        let mut hey = reply("hey");
        hey.role = zuse_model::MessageRole::User;
        for state in [&client, &local] {
            state.update(cx, |state, _| state.apply_transcript(vec![hello.clone()]));
        }
        assert_eq!(
            line(&client, cx),
            Line::None,
            "its first reply ends the thinking line"
        );
        assert_eq!(line(&local, cx), line(&client, cx));
        for state in [&client, &local] {
            state.update(cx, |state, _| {
                state.apply_transcript(vec![hello.clone(), hey.clone()])
            });
        }
        assert_eq!(
            question(&client, cx).as_deref(),
            Some("start"),
            "the card stays"
        );
        assert_eq!(question(&local, cx), question(&client, cx));

        // A turn runs: the Intern's working line on both, never a cloud
        // stage such as "Agent working…".
        let started = Utc::now() - chrono::Duration::seconds(5);
        for state in [&client, &local] {
            state.update(cx, |state, _| {
                state.apply_sessions(vec![zuse_protocol::Session {
                    last_completed_turn_automatic: false,
                    last_completed_turn_at: None,
                    last_urgent_at: None,
                    last_completed_turn: None,
                    running_subagents: 0,
                    awaiting_input: None,
                    background_tasks: Vec::new(),
                    notice: None,
                    prompt_suggestion: None,
                    chat_id: coordinator.clone(),
                    device_id: "cloud-device".into(),
                    status: zuse_protocol::SessionStatus::Working,
                    started_at: Some(started),
                    updated_at: Utc::now(),
                }]);
            });
        }
        let working = line(&client, cx);
        assert!(
            matches!(&working, Line::Working { since: Some(at), .. } if *at == started),
            "{working:?}"
        );
        assert_eq!(line(&local, cx), working);

        // The turn completes before its reply's transcript frame lands (the
        // computer is read through a relay): the line stays, never a blank
        // gap, until the reply is drawn. (ZAP-48, 2026-12-21)
        for state in [&client, &local] {
            state.update(cx, |state, _| {
                let mut session = state.session_for(&coordinator).unwrap().clone();
                session.status = zuse_protocol::SessionStatus::Idle;
                session.started_at = None;
                session.last_completed_turn = Some("turn-1".into());
                session.last_completed_turn_at = Some(Utc::now());
                session.updated_at = Utc::now();
                state.apply_sessions(vec![session]);
            });
        }
        let landing = Line::Working {
            since: None,
            notice: None,
        };
        assert_eq!(line(&client, cx), landing, "the reply is still on its way");
        assert_eq!(line(&local, cx), line(&client, cx));
        let mut answer = reply("answer");
        answer.parts = vec![zuse_model::MessagePart::Text {
            id: "answer-text".into(),
            text: "Done: keyword list is in the notes.".into(),
        }];
        answer.status = Some(zuse_model::MessageStatus::Complete);
        for state in [&client, &local] {
            state.update(cx, |state, _| {
                state.apply_transcript(vec![hello.clone(), hey.clone(), answer.clone()])
            });
        }
        assert_eq!(line(&client, cx), Line::None, "drawn: the line goes");
        assert_eq!(line(&local, cx), line(&client, cx));

        // The owner sends again: from the moment the message shows until
        // the computer says anything, the line and Stop show (the session
        // still reads the last turn), the same on both. (ZAP-48)
        let mut again = hey.clone();
        again.id = "again".into();
        again.created_at = Utc::now().timestamp_millis() + 1_000;
        for state in [&client, &local] {
            state.update(cx, |state, _| {
                state.apply_transcript(vec![
                    hello.clone(),
                    hey.clone(),
                    answer.clone(),
                    again.clone(),
                ])
            });
        }
        let activity = |state: &Entity<AppState>, cx: &mut gpui::VisualTestContext| {
            state.read_with(cx, |state, _| {
                TurnActivity::local(state, &coordinator, Utc::now())
            })
        };
        let sent = activity(&client, cx);
        assert_eq!(sent.line, landing, "never an empty pane after a send");
        assert!(sent.running(), "Stop shows at once");
        assert_eq!(activity(&local, cx), sent);
        // Opening it again reuses the one computer.
        assert!(root.update(cx, |shell, cx| {
            shell.open_cloud_intern_chat(&coordinator, cx)
        }));
        pump_cloud(&runtime, cx);
        root.read_with(cx, |shell, _| {
            let same = shell.computers.client_of(&key).unwrap();
            assert_eq!(same.entity_id(), client.entity_id());
        });
    }

    /// A desktop-sized window on this computer, with a project, motion off.
    fn new_intern_window(
        root: &Entity<Shell>,
        state: &Entity<AppState>,
        cx: &mut gpui::VisualTestContext,
    ) {
        cx.simulate_resize(gpui::size(px(1400.), px(1000.)));
        cx.update(|_, cx| seed_state(state, "local", "Laptop", cx));
        root.update(cx, |shell, _| shell.reduced_motion = true);
    }

    /// What a new Intern's pane shows before its computer has said anything
    /// (no chat row, no transcript, nothing connected): never a blank pane.
    /// `(name pill, thinking row, opening label, first reply)` on screen.
    fn new_intern_pane(cx: &mut gpui::VisualTestContext) -> (bool, bool, bool, bool) {
        settings_redraw(cx);
        (
            cx.debug_bounds("intern-identity").is_some(),
            cx.debug_bounds("intern-working-row").is_some(),
            cx.debug_bounds("intern-opening-label").is_some(),
            cx.debug_bounds("intern-reply-0").is_some(),
        )
    }

    /// A new cloud Intern opened on its computer still starting (no chat
    /// row, no transcript yet) shows its name pill and the Intern thinking
    /// row at once, never a blank pane or a starting banner; its first reply
    /// takes the thinking row's place under the same opening label. (ZAP-30)
    #[gpui::test]
    fn a_new_cloud_intern_shows_its_name_and_thinking_before_its_computer_answers(
        cx: &mut TestAppContext,
    ) {
        let controller = std::sync::Arc::new(CloudController::default());
        let (_dir, runtime, root, state, cx) = cloud_intern_window(cx, controller);
        let _entered = runtime.enter();
        new_intern_window(&root, &state, cx);
        let coordinator = seo_intern().coordinator_chat_id;
        list_seo_intern(&state, cx);
        assert!(root.update(cx, |shell, cx| {
            shell.open_cloud_intern_chat(&coordinator, cx)
        }));
        pump_cloud(&runtime, cx);
        let client = root.read_with(cx, |shell, cx| {
            shell
                .computers
                .client_of(&crate::computers::cloud_key("seo-computer"))
                .unwrap()
        });
        client.read_with(cx, |client, _| {
            assert!(client.selected_chat_row().is_none(), "no chat row yet");
            assert!(client.transcript.is_empty(), "nothing said yet");
        });
        assert_eq!(
            new_intern_pane(cx),
            (true, true, true, false),
            "its name and the thinking row, never a blank pane"
        );
        assert!(
            cx.debug_bounds("composer-tray").is_none(),
            "no starting or connecting row"
        );

        let mut hello = reply("hello");
        hello.created_at = Utc::now().timestamp_millis();
        hello.parts = vec![zuse_model::MessagePart::Text {
            id: "hello-text".into(),
            text: "Hi, I'm your seo agent.".into(),
        }];
        client.update(cx, |client, cx| {
            client.apply_transcript(vec![hello]);
            cx.notify();
        });
        assert_eq!(
            new_intern_pane(cx),
            (true, false, true, true),
            "the first reply replaces the thinking row"
        );
    }

    /// A new local Intern opened before this computer's engine lists its
    /// coordinator's chat reads exactly as a cloud one does: its name pill
    /// and the thinking row, never the new-chat canvas or a blank pane, and
    /// its first reply takes the thinking row's place. (ZAP-30)
    #[gpui::test]
    fn a_new_local_intern_shows_its_name_and_thinking_before_its_chat_is_listed(
        cx: &mut TestAppContext,
    ) {
        let controller = std::sync::Arc::new(CloudController::default());
        let (_dir, runtime, root, state, cx) = cloud_intern_window(cx, controller);
        let _entered = runtime.enter();
        new_intern_window(&root, &state, cx);
        let mut intern = seo_intern();
        intern.workers.clear();
        let coordinator = intern.coordinator_chat_id.clone();
        state.update(cx, |state, cx| {
            state.interns = vec![intern];
            cx.notify();
        });
        root.update(cx, |shell, cx| {
            shell.open_intern_chat_on(crate::computers::LOCAL, coordinator.clone(), cx)
        });
        pump_cloud(&runtime, cx);
        state.read_with(cx, |state, _| {
            assert_eq!(state.selected_chat.as_deref(), Some(coordinator.as_str()));
            assert!(state.selected_chat_row().is_none(), "no chat row yet");
        });
        assert_eq!(
            new_intern_pane(cx),
            (true, true, true, false),
            "its name and the thinking row, never a blank pane"
        );

        let mut hello = reply("hello");
        hello.created_at = Utc::now().timestamp_millis();
        hello.parts = vec![zuse_model::MessagePart::Text {
            id: "hello-text".into(),
            text: "Hi, I'm your seo agent.".into(),
        }];
        state.update(cx, |state, cx| {
            state.apply_transcript(vec![hello]);
            cx.notify();
        });
        assert_eq!(
            new_intern_pane(cx),
            (true, false, true, true),
            "the first reply replaces the thinking row"
        );
    }

    /// An Intern whose computer failed a set-up step says why on its page and
    /// offers Retry, instead of "Computer starting" for good. Retry starts the
    /// computer's one repair, also when pressed again after a lost answer. A
    /// teammate reads the reason without Retry. (TRANS-8)
    #[gpui::test]
    fn an_interns_page_says_why_its_computer_failed_and_retries(cx: &mut TestAppContext) {
        let controller = std::sync::Arc::new(CloudController::default());
        let (_dir, runtime, root, state, cx) = cloud_intern_window(cx, controller.clone());
        let _entered = runtime.enter();
        new_intern_window(&root, &state, cx);
        state.update(cx, |state, _| {
            state.set_test_engine(crate::state::EngineHandle::from_test_client(
                zuse_rpc::memory_client(controller.clone()),
            ));
        });
        let coordinator = seo_intern().coordinator_chat_id;
        list_seo_intern(&state, cx);
        assert!(root.update(cx, |shell, cx| {
            shell.open_cloud_intern_chat(&coordinator, cx)
        }));
        root.update(cx, |shell, cx| {
            // Its fade-out waits for a clock this test never moves, over the page.
            shell.splash = SplashPhase::Gone;
            shell.intern_ui.panel_chat = Some(coordinator.clone());
            cx.notify();
        });
        let row = |failed: bool, owned: bool| {
            let mut row = serde_json::json!({"workspaceId": "seo-computer", "owned": owned,
                "state": "setup", "desiredState": "ready", "statusCode": "repository-syncing",
                "runtimeRepairAvailable": failed,
                "preparation": {"repository": {"state": "running"}}});
            if failed {
                row["statusCode"] = "repository_preparation_failed".into();
                row["preparation"]["repository"] = serde_json::json!({"state": "failed",
                    "errorCode": "repository_preparation_failed"});
            }
            row
        };
        let shows = |row: Option<serde_json::Value>, cx: &mut gpui::VisualTestContext| {
            state.update(cx, |state, cx| {
                if let Some(row) = row {
                    state.cloud_intern_computers.insert("seo".into(), row);
                }
                cx.notify();
            });
            pump_cloud(&runtime, cx);
            settings_redraw(cx);
            // The panel slides open on the real clock: a click lands on Retry
            // only once it stands still.
            let mut stood = None;
            loop {
                let at = cx.debug_bounds("intern-overview-status");
                if at == stood {
                    break;
                }
                stood = at;
                std::thread::sleep(std::time::Duration::from_millis(30));
                settings_redraw(cx);
            }
            (
                cx.debug_bounds("intern-overview-status").is_some(),
                cx.debug_bounds("intern-setup-issue").is_some(),
                cx.debug_bounds("intern-setup-retry"),
            )
        };
        let seen = shows(Some(row(false, true)), cx);
        assert!(seen.0 && !seen.1 && seen.2.is_none(), "starting: {seen:?}");
        let seen = shows(Some(row(true, false)), cx);
        assert!(seen.1 && seen.2.is_none(), "a teammate: {seen:?}");
        let seen = shows(Some(row(true, true)), cx);
        assert!(seen.1, "the reason shows");
        let retry = seen.2.expect("Retry shows");
        // The first answer is lost: Retry stays, and asks for the same repair.
        cx.simulate_click(retry.center(), gpui::Modifiers::default());
        let seen = shows(None, cx);
        assert_eq!(controller.repairs.lock().unwrap().len(), 1);
        let retry = seen.2.expect("Retry stays after a lost answer");
        cx.simulate_click(retry.center(), gpui::Modifiers::default());
        let seen = shows(None, cx);
        assert!(seen.0 && !seen.1 && seen.2.is_none(), "retrying: {seen:?}");
        let repairs = controller.repairs.lock().unwrap().clone();
        assert_eq!(repairs.len(), 2);
        assert_eq!(repairs[0], repairs[1], "one repair, however often pressed");
        assert_eq!(repairs[0]["workspaceId"], "seo-computer");
        assert_eq!(repairs[0]["expectedAccountId"], "owner");
        assert_eq!(repairs[0]["action"], "start");
        state.read_with(cx, |state, _| {
            assert_eq!(
                state.cloud_intern_computer_status("seo"),
                Some(zuse_protocol::interns::ComputerStatus::Starting)
            );
        });
    }

    /// A cloud Intern the server refuses keeps New Intern open with the
    /// reason in it. Create again asks for the same Intern; once the server
    /// has it, the dialog closes and that Intern's chat opens, its computer
    /// still starting.
    #[gpui::test]
    fn new_intern_says_why_it_was_refused_and_opens_once_accepted(cx: &mut TestAppContext) {
        let controller = std::sync::Arc::new(CloudController::default());
        let (_dir, runtime, root, state, cx) = cloud_intern_window(cx, controller.clone());
        let _entered = runtime.enter();
        new_intern_window(&root, &state, cx);
        state.update(cx, |state, _| {
            state.set_test_engine(crate::state::EngineHandle::from_test_client(
                zuse_rpc::memory_client(controller.clone()),
            ));
        });
        root.update(cx, |shell, cx| {
            shell.fill_cloud_intern_for_test("Release", cx)
        });
        let create = |answer: Result<serde_json::Value, String>,
                      cx: &mut gpui::VisualTestContext| {
            *controller.intern_answer.lock().unwrap() = Some(answer);
            root.update(cx, |shell, cx| shell.submit_intern_form(false, cx));
            pump_cloud(&runtime, cx);
            settings_redraw(cx);
            (
                cx.debug_bounds("intern-page").is_some(),
                cx.debug_bounds("intern-create-refused").is_some(),
            )
        };
        let seen = create(Err("This account has no computers left.".into()), cx);
        let sent = controller.intern_commands.lock().unwrap().len();
        let notice = root.read_with(cx, |shell, _| shell.sidebar_notice.clone());
        assert_eq!(sent, 1, "asked of the server, {notice:?}");
        assert_eq!(seen, (true, true), "refused: the dialog stays, with why");
        let id = controller.intern_commands.lock().unwrap()[0]["internId"].clone();
        let mut accepted = serde_json::to_value(seo_intern()).unwrap();
        accepted["id"] = id.clone();
        accepted["coordinatorChatId"] = "new-intern-chat".into();
        accepted["cloudWorkspaceId"] = "new-computer".into();
        let seen = create(Ok(accepted), cx);
        assert_eq!(seen, (false, false), "accepted: the dialog closes");
        assert_eq!(
            front(&root, cx),
            Some(ChatRef::new(
                crate::computers::cloud_key("new-computer"),
                "new-intern-chat"
            ))
        );
        let commands = controller.intern_commands.lock().unwrap();
        assert_eq!(commands.len(), 2);
        assert_eq!(
            commands[1]["internId"], id,
            "one Intern, however often sent"
        );
    }

    /// The Interns icon with a teammate's cloud Intern known but not read
    /// yet shows the Interns list, never New Intern, and opens that Intern
    /// on its own computer once its record arrives. (ZAP-40)
    #[gpui::test]
    fn the_interns_icon_never_opens_new_intern_while_interns_load(cx: &mut TestAppContext) {
        use crate::shell::navigation_rail::ListSection;
        let controller = std::sync::Arc::new(CloudController::default());
        let (_dir, runtime, root, state, cx) = cloud_intern_window(cx, controller.clone());
        let _entered = runtime.enter();
        new_intern_window(&root, &state, cx);
        state.update(cx, |state, _| {
            state.set_test_engine(
                crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(controller))
                    .with_test_capabilities(&[zuse_protocol::interns::CAPABILITY]),
            );
            state.set_cloud_interns_listed(true);
            // A team Intern: its computer is listed, its record not read yet.
            state.cloud_intern_computers.insert(
                "seo".into(),
                serde_json::json!({"workspaceId": "seo-computer", "owned": false}),
            );
        });
        root.update(cx, |shell, cx| {
            shell.settings.experimental_navigation_rail = true;
            assert!(
                !shell.intern_computer_choices(cx).is_empty(),
                "New Intern could open here"
            );
            assert!(!shell.state.read(cx).intern_list_settled());
            shell.open_interns(cx);
            assert_ne!(shell.route, Route::Intern, "never New Intern while loading");
            assert_eq!(shell.list_section(cx), ListSection::Interns);
            assert!(shell.awaiting_intern(cx));
        });
        pump_cloud(&runtime, cx);
        root.read_with(cx, |shell, _| assert_ne!(shell.route, Route::Intern));

        // Its record arrives: the Intern opens, on its own computer.
        list_seo_intern(&state, cx);
        pump_cloud(&runtime, cx);
        let key = crate::computers::cloud_key("seo-computer");
        root.read_with(cx, |shell, cx| {
            assert_ne!(shell.route, Route::Intern);
            assert_eq!(shell.front_key(cx), key, "the Intern opened");
        });

        // Clicked again from Threads, with it listed: the Intern again.
        root.update(cx, |shell, cx| {
            shell.open_threads(cx);
            shell.open_interns(cx);
        });
        pump_cloud(&runtime, cx);
        root.read_with(cx, |shell, cx| {
            assert_ne!(shell.route, Route::Intern);
            assert_eq!(shell.front_key(cx), key);
        });
    }

    /// A cloud Intern's panels read its computer's own engine, as a local
    /// Intern's read this computer's: a background agent's live transcript
    /// (never the saved snapshot) and the Intern's usage (never $0.00 from
    /// this computer). (ZAP-16)
    #[gpui::test]
    fn a_cloud_interns_panels_read_its_own_computer(cx: &mut TestAppContext) {
        let controller = std::sync::Arc::new(CloudController::default());
        let (_dir, runtime, root, state, cx) = cloud_intern_window(cx, controller);
        let _entered = runtime.enter();
        let coordinator = seo_intern().coordinator_chat_id;
        list_seo_intern(&state, cx);
        assert!(root.update(cx, |shell, cx| {
            shell.open_cloud_intern_chat(&coordinator, cx)
        }));
        pump_cloud(&runtime, cx);
        let key = crate::computers::cloud_key("seo-computer");
        let client = connect_intern_computer(&root, &key, &coordinator, cx);
        pump_cloud(&runtime, cx);
        // The background agent's panel, opened from the composer's tray.
        let doc = format!("{coordinator}--sub--toolu_research");
        root.update(cx, |shell, cx| {
            assert!(
                shell.intern_computer_live(cx),
                "read live, not its snapshot"
            );
            shell.chat_surface.clone().update(cx, |surface, cx| {
                surface.add_subagent_surface(
                    coordinator.clone(),
                    doc.clone(),
                    "Keyword research".into(),
                    false,
                    cx,
                )
            });
        });
        pump_cloud(&runtime, cx);
        client.read_with(cx, |client, _| {
            let rows = client.sub_transcript(&doc);
            assert_eq!(rows.len(), 1, "the background agent's live transcript");
            assert_eq!(rows[0].id, format!("live-{doc}"));
        });
        // The header's Intern usage.
        root.update(cx, |shell, cx| {
            shell.render_agent_usage(&Theme::default(), cx);
        });
        pump_cloud(&runtime, cx);
        root.read_with(cx, |shell, _| {
            assert_eq!(shell.agent_usage_cost("intern"), Some(1.25));
        });
    }

    /// The "Created automation" row is on screen with its name and Off;
    /// open it as its click does (the click itself:
    /// `crate::transcript::tests::a_saved_automation_row_names_it_and_opens_it`).
    fn open_automation_from_row(
        root: &Entity<Shell>,
        runtime: &tokio::runtime::Runtime,
        cx: &mut gpui::VisualTestContext,
    ) {
        settings_redraw(cx);
        assert!(
            cx.debug_bounds("intern-automation-marker").is_some(),
            "the Created automation row is on screen"
        );
        assert!(cx.debug_bounds("intern-automation-marker-name").is_some());
        assert!(
            cx.debug_bounds("intern-automation-marker-off").is_some(),
            "an Intern's automation is saved off"
        );
        let transcript = root.read_with(cx, |shell, cx| {
            shell.chat_surface.read(cx).chat.transcript().clone()
        });
        transcript.update(cx, |_, cx| {
            cx.emit(crate::transcript::TranscriptEvent::OpenInternAutomation {
                automation_id: "auto-1".into(),
            })
        });
        pump_cloud(runtime, cx);
    }

    /// The transcript in front shows the saved automation as one row, by
    /// its name and Off state, from the tool's result.
    fn assert_automation_row(root: &Entity<Shell>, cx: &mut gpui::VisualTestContext) {
        let transcript = root.read_with(cx, |shell, cx| {
            shell.chat_surface.read(cx).chat.transcript().clone()
        });
        transcript.read_with(cx, |transcript, _| {
            let saved: Vec<_> = transcript
                .rows()
                .iter()
                .filter_map(|row| match row.kind.clone() {
                    crate::transcript::RowKind::AutomationSaved { id, name, enabled } => {
                        Some((id.to_string(), name.to_string(), enabled))
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(
                saved,
                [("auto-1".to_owned(), "Hourly SEO check".to_owned(), false)]
            );
        });
    }

    /// An Intern's saved automation reads as one "Created automation" row with
    /// its name and Off, and a click opens it on that Intern's page (its
    /// Overview, the automation expanded) read from the Intern's own engine:
    /// the same row and the same opening for a local and a cloud Intern.
    /// (ZAP-21)
    #[gpui::test]
    fn a_created_automation_row_opens_it_on_the_intern_page_local_and_cloud(
        cx: &mut TestAppContext,
    ) {
        use zuse_protocol::presentation::intern_panel::{InternPage, InternTab};
        let controller = std::sync::Arc::new(CloudController {
            intern_transcript: true,
            ..Default::default()
        });
        let (_dir, runtime, root, state, cx) = cloud_intern_window(cx, controller.clone());
        let _entered = runtime.enter();
        cx.simulate_resize(gpui::size(px(1400.), px(1000.)));
        let opened = |root: &Entity<Shell>, cx: &mut gpui::VisualTestContext| {
            root.read_with(cx, |shell, _| {
                (
                    shell.intern_ui.automations.open.clone(),
                    shell
                        .intern_ui
                        .tabs
                        .is_active(&InternPage::Section(InternTab::Overview)),
                )
            })
        };

        // A local Intern, on this computer.
        let local: zuse_protocol::interns::Intern = serde_json::from_value(serde_json::json!({
            "id": "local-seo", "revision": 1, "status": "active",
            "config": {"name": "local seo", "purpose": "", "homeDeviceId": "local",
                "repositories": [], "coordinatorModel": {"harness": "mock"},
                "workerDeviceId": "local", "maxConcurrentWorkers": 1, "maxFollowups": 1},
            "coordinatorChatId": "local-coordinator", "previousCoordinatorChats": [],
            "workers": [], "decisions": []
        }))
        .unwrap();
        cx.update(|_, cx| seed_state(&state, "local", "Laptop", cx));
        root.update(cx, |shell, _| shell.reduced_motion = true);
        state.update(cx, |state, cx| {
            state.interns = vec![local];
            state.chats.push(
                serde_json::from_value(serde_json::json!({
                    "id": "local-coordinator", "title": "local seo", "spaceId": "project",
                    "deviceId": "local", "archived": false, "createdAt": Utc::now(),
                    "config": {"harness": "mock", "model": null, "reasoning": null,
                        "modelOptions": {}, "sandbox": "read-only"}
                }))
                .unwrap(),
            );
            cx.notify();
        });
        root.update(cx, |shell, cx| {
            shell.open_chat("local-coordinator".into(), cx)
        });
        pump_cloud(&runtime, cx);
        state.update(cx, |state, cx| {
            if state.transcript.is_empty() {
                state.apply_transcript(vec![automation_turn()]);
            }
            cx.notify();
        });
        pump_cloud(&runtime, cx);
        assert_automation_row(&root, cx);
        open_automation_from_row(&root, &runtime, cx);
        assert_eq!(opened(&root, cx), (Some("auto-1".into()), true));
        {
            let calls = controller.automation_calls.lock().unwrap();
            let read = calls.last().expect("the list is read on open");
            assert_eq!(read["internId"], "local-seo");
            assert_eq!(read["action"], "list");
        }

        // A cloud Intern: its conversation comes from its computer's engine,
        // and so does the list.
        let coordinator = seo_intern().coordinator_chat_id;
        list_seo_intern(&state, cx);
        assert!(root.update(cx, |shell, cx| {
            shell.open_cloud_intern_chat(&coordinator, cx)
        }));
        pump_cloud(&runtime, cx);
        let key = crate::computers::cloud_key("seo-computer");
        let computer = std::sync::Arc::new(AutomationComputer::default());
        connect_intern_computer_to(&root, &key, &coordinator, computer.clone(), cx);
        pump_cloud(&runtime, cx);
        root.update(cx, |shell, _| shell.intern_ui.automations.open = None);
        assert_automation_row(&root, cx);
        open_automation_from_row(&root, &runtime, cx);
        assert_eq!(opened(&root, cx), (Some("auto-1".into()), true));
        let calls = computer.automation_calls.lock().unwrap();
        let read = calls
            .last()
            .expect("the list is read from the Intern's computer");
        assert_eq!(read["internId"], "seo");
        assert_eq!(read["action"], "list");
    }

    /// Owner, 2026-12-21: a cloud Intern's thread opened from the Intern
    /// (its Threads list, an issue, a report) replaced the Intern's chat
    /// with tabs named "[Delegated by cloud …". It opens beside the
    /// Intern's chat, read through the thread's own computer, under the name
    /// the Intern's lists give it, and the Intern stays in front.
    #[gpui::test]
    fn a_cloud_intern_thread_opens_beside_the_intern_on_its_own_computer(cx: &mut TestAppContext) {
        let controller = std::sync::Arc::new(CloudController::default());
        let (_dir, runtime, root, state, cx) = cloud_intern_window(cx, controller);
        let _entered = runtime.enter();
        let coordinator = seo_intern().coordinator_chat_id;
        list_seo_intern(&state, cx);
        assert!(root.update(cx, |shell, cx| {
            shell.open_cloud_intern_chat(&coordinator, cx)
        }));
        pump_cloud(&runtime, cx);
        let front = crate::computers::cloud_key("seo-computer");
        let intern_client =
            root.read_with(cx, |shell, _| shell.computers.client_of(&front).unwrap());
        // From the Intern's Threads list: its thread, on the computer in front.
        root.update(cx, |shell, cx| {
            shell.open_intern_chat_on(&front, "intern-worker-1".into(), cx)
        });
        pump_cloud(&runtime, cx);
        let key = crate::computers::cloud_key("thread-computer");
        root.read_with(cx, |shell, cx| {
            assert_eq!(shell.front_key(cx), front, "the Intern stays in front");
            let tab = shell
                .chat_surface
                .read(cx)
                .chat
                .subagent_tabs
                .values()
                .find(|tab| tab.doc_id == "s-1")
                .expect("the thread opened beside the chat");
            assert_eq!(
                tab.state.entity_id(),
                shell.computers.client_of(&key).unwrap().entity_id(),
                "read through its own computer"
            );
            assert_eq!(tab.title.to_string(), "Keyword research");
        });
        intern_client.read_with(cx, |client, _| {
            assert_eq!(client.selected_chat.as_deref(), Some(coordinator.as_str()));
        });
    }

    /// The cloud Intern chat in front when the app quit comes back in front
    /// once the account lists its Intern again, through its computer like
    /// any computer's saved chat in front.
    #[gpui::test]
    fn a_cloud_intern_in_front_comes_back_after_a_restart(cx: &mut TestAppContext) {
        let controller = std::sync::Arc::new(CloudController::default());
        let (_dir, runtime, root, state, cx) = cloud_intern_window(cx, controller);
        let _entered = runtime.enter();
        let coordinator = seo_intern().coordinator_chat_id;
        let key = crate::computers::cloud_key("seo-computer");
        root.update(cx, |shell, _| {
            shell.computers.saved.front = Some(ChatRef::new(key.clone(), coordinator.clone()));
        });
        list_seo_intern(&state, cx);
        pump_cloud(&runtime, cx);
        root.read_with(cx, |shell, cx| {
            assert_eq!(shell.front_key(cx), key);
            assert!(shell.computers.saved.front.is_none(), "restored once");
            let client = shell.computers.client_of(&key).unwrap();
            assert_eq!(
                client.read(cx).selected_chat.as_deref(),
                Some(coordinator.as_str())
            );
        });
    }

    /// The seo Intern's computer, asleep, with its saved history on the
    /// server.
    fn sleeping_computer() -> CloudController {
        CloudController {
            paused: true.into(),
            history: std::sync::Mutex::new(Some(saved_intern_history(
                &seo_intern().coordinator_chat_id,
                "paused",
                "Report posted",
            ))),
            ..Default::default()
        }
    }

    /// The same computer without a network: only the copy on this disk
    /// answers.
    fn unreachable_computer() -> CloudController {
        let mut saved = saved_intern_history(
            &seo_intern().coordinator_chat_id,
            "paused",
            "from this disk",
        );
        saved["provisional"] = serde_json::json!(true);
        CloudController {
            offline: true,
            cached: std::sync::Mutex::new(Some(saved)),
            ..Default::default()
        }
    }

    /// The app starts on the Intern that was in front when it quit.
    /// What this computer knows arrives in turn: the account, with the
    /// Interns it listed last, then the chats here, then who uses this
    /// computer (another name than the account's, and the one Interns are
    /// turned on for). `listed`: the account still has the Intern.
    fn start_on_an_intern(
        cx: &mut TestAppContext,
        controller: CloudController,
        listed: bool,
    ) -> (
        tempfile::TempDir,
        tokio::runtime::Runtime,
        Entity<Shell>,
        Entity<AppState>,
        &mut gpui::VisualTestContext,
    ) {
        let coordinator = seo_intern().coordinator_chat_id;
        let (dir, runtime, root, state, cx) =
            cloud_intern_window_for(cx, std::sync::Arc::new(controller), "user:this-computer");
        let entered = runtime.enter();
        state.update(cx, |state, _| state.connection = ConnectionStatus::Ready);
        root.update(cx, |shell, _| {
            shell.computers.saved.front = Some(ChatRef::new(
                crate::computers::cloud_key("seo-computer"),
                coordinator,
            ));
        });
        if listed {
            list_seo_intern(&state, cx);
            pump_cloud(&runtime, cx);
            settings_redraw(cx);
        }
        state.update(cx, |state, cx| {
            state.apply_chats(vec![started_chat("latest-chat-here")]);
            cx.notify();
        });
        pump_cloud(&runtime, cx);
        settings_redraw(cx);
        state.update(cx, |state, cx| {
            state.apply_auth(zuse_protocol::AuthState::SignedIn {
                user: zuse_protocol::UserProfile {
                    id: "this-computer".into(),
                    email: String::new(),
                    name: None,
                },
                org_id: None,
            });
            cx.notify();
        });
        pump_cloud(&runtime, cx);
        settings_redraw(cx);
        drop(entered);
        (dir, runtime, root, state, cx)
    }

    /// Staging, 2026-12-24: started on a sleeping Intern, the app showed an
    /// empty page and a "Sleeping / Wake" box. Its computer came in front
    /// before Interns were known to be on here, so its chat was refused. The
    /// start shows what a click shows: the chat, from its saved copy, and
    /// nothing about the computer.
    #[gpui::test]
    fn starting_on_a_sleeping_intern_shows_its_history(cx: &mut TestAppContext) {
        let (_dir, _runtime, root, state, cx) = start_on_an_intern(cx, sleeping_computer(), true);
        let key = crate::computers::cloud_key("seo-computer");
        let box_shown = cx
            .debug_bounds("tray-computer-asleep-title Sleeping")
            .is_some();
        let (front, chat, rows) = root.read_with(cx, |shell, cx| {
            let shown = shell.conversation_state(cx);
            let shown = shown.read(cx);
            (
                shell.front_key(cx),
                shown.selected_chat.clone(),
                shown
                    .transcript
                    .iter()
                    .map(|entry| entry.id.clone())
                    .collect::<Vec<_>>(),
            )
        });
        assert_eq!(
            (front, chat, box_shown),
            (key, Some(seo_intern().coordinator_chat_id), false),
            "its chat is in front, with nothing about its computer"
        );
        assert_eq!(rows, ["hello", "from discord", "Report posted"]);
        state.read_with(cx, |state, _| {
            assert_eq!(state.selected_chat, None, "one chat in front");
            assert_eq!(state.interns.len(), 1, "the Interns shown stay");
        });
    }

    /// The Intern that was in front is gone: the start opens the latest chat
    /// here, as with nothing saved in front.
    #[gpui::test]
    fn starting_on_an_intern_that_is_gone_opens_the_latest_chat(cx: &mut TestAppContext) {
        let (_dir, _runtime, root, state, cx) = start_on_an_intern(cx, sleeping_computer(), false);
        root.read_with(cx, |shell, cx| {
            assert_eq!(shell.front_key(cx), crate::computers::LOCAL);
        });
        state.read_with(cx, |state, _| {
            assert_eq!(state.selected_chat.as_deref(), Some("latest-chat-here"));
        });
    }

    /// A start without a network never waits for one: the Intern in front
    /// shows the copy saved on this disk, and an Intern this computer no
    /// longer knows gives way to the latest chat here. (Who is signed in is
    /// read from this disk too: `who_is_signed_in_is_known_without_a_network`
    /// in the engine.)
    #[gpui::test]
    fn starting_on_an_intern_without_a_network_shows_its_saved_copy(cx: &mut TestAppContext) {
        let (_dir, _runtime, root, _state, cx) =
            start_on_an_intern(cx, unreachable_computer(), true);
        root.read_with(cx, |shell, cx| {
            let shown = shell.conversation_state(cx);
            let shown = shown.read(cx);
            assert_eq!(
                shown.selected_chat,
                Some(seo_intern().coordinator_chat_id),
                "its chat is in front"
            );
            let rows: Vec<_> = shown.transcript.iter().map(|m| m.id.as_str()).collect();
            assert_eq!(rows, ["hello", "from discord", "from this disk"]);
        });
    }

    #[gpui::test]
    fn starting_without_a_network_or_its_intern_opens_the_latest_chat(cx: &mut TestAppContext) {
        let (_dir, _runtime, root, state, cx) =
            start_on_an_intern(cx, unreachable_computer(), false);
        root.read_with(cx, |shell, cx| {
            assert_eq!(shell.front_key(cx), crate::computers::LOCAL);
        });
        state.read_with(cx, |state, _| {
            assert_eq!(state.selected_chat.as_deref(), Some("latest-chat-here"));
        });
    }

    /// Interns turned off with a sleeping Intern in front: the new-chat page
    /// of this computer, never an empty one of the Intern's.
    #[gpui::test]
    fn turning_interns_off_leaves_the_interns_computer(cx: &mut TestAppContext) {
        let (_dir, runtime, root, _state, cx) = start_on_an_intern(cx, sleeping_computer(), true);
        let _entered = runtime.enter();
        cx.update(|_, cx| {
            settings::update(settings::SavePolicy::Immediate, cx, |settings| {
                settings.experimental_interns.clear();
            });
        });
        pump_cloud(&runtime, cx);
        settings_redraw(cx);
        settings_redraw(cx);
        assert!(
            cx.debug_bounds("tray-computer-asleep-title Sleeping")
                .is_none()
        );
        root.read_with(cx, |shell, cx| {
            assert_eq!(shell.front_key(cx), crate::computers::LOCAL);
        });
    }

    /// Prod 0.28.5: a cloud Intern on a sleeping computer read "Couldn't
    /// connect: Cloud workspace is paused" and held "yoo" as a draft. Sent
    /// from its composer now, the message is in the chat at once with the
    /// working line, its computer is woken, and the composer shows no row
    /// about the computer, as a regular chat. (ZAP-27)
    #[gpui::test]
    fn a_message_to_a_sleeping_cloud_intern_shows_and_wakes_its_computer(cx: &mut TestAppContext) {
        let controller = std::sync::Arc::new(CloudController {
            paused: true.into(),
            ..Default::default()
        });
        let (_dir, runtime, root, state, cx) = cloud_intern_window(cx, controller.clone());
        let _entered = runtime.enter();
        let coordinator = seo_intern().coordinator_chat_id;
        list_seo_intern(&state, cx);
        assert!(root.update(cx, |shell, cx| {
            shell.open_cloud_intern_chat(&coordinator, cx)
        }));
        pump_cloud(&runtime, cx);
        let key = crate::computers::cloud_key("seo-computer");
        let client = root.read_with(cx, |shell, _| shell.computers.client_of(&key).unwrap());
        assert!(client.read_with(cx, |c, _| c.computer_asleep()));
        let composer = root.read_with(cx, |root, cx| root.chat(cx).composer().clone());
        // (This fake computer serves no saved history: that read's own
        // failure may show; nothing about the computer does.)
        let computer_row = |c: &crate::composer::Composer, cx: &App| {
            c.connection_row(cx)
                .map(|row| row.debug_text())
                .filter(|row| !row.starts_with("tray-saved-history-failed"))
        };
        composer.read_with(cx, |c, cx| {
            assert_eq!(c.state_entity(), client, "its computer's composer");
            assert_eq!(computer_row(c, cx), None, "no Couldn't connect");
        });
        set_prompt(&composer, "yoo", cx);
        composer.update(cx, |composer, cx| composer.submit_for_test(cx));
        pump_cloud(&runtime, cx);
        composer.read_with(cx, |c, cx| {
            assert_eq!(c.input.read(cx).text(), "", "sent");
            assert!(c.pending_held_send(cx).is_none(), "never held as a draft");
            assert_eq!(computer_row(c, cx), None);
        });
        client.read_with(cx, |c, _| {
            assert!(
                c.pending_echoes()
                    .iter()
                    .any(|echo| format!("{:?}", echo.parts).contains("yoo")),
                "the message is in the chat"
            );
            // On its way while the computer wakes: the line (Sending, then
            // Working) and Stop show from the moment it does (ZAP-41).
            assert!(c.send_pending(&coordinator, Utc::now()), "working line");
            let activity = crate::turn_activity::TurnActivity::local(c, &coordinator, Utc::now());
            assert!(activity.running(), "Stop shows: {activity:?}");
        });
        assert!(
            controller.wakes.load(std::sync::atomic::Ordering::SeqCst) >= 1,
            "the message woke its computer"
        );
    }

    /// A cloud Intern on `seo-computer`, opened after a fresh start (no
    /// local copy of its chat) while its computer sleeps, its saved history
    /// ending with `saved` (`None`: the read fails): the controller, the
    /// window's state, the cloud computer's state and the coordinator's id.
    fn sleeping_cloud_intern<'a>(
        cx: &'a mut TestAppContext,
        saved: Option<&str>,
    ) -> (
        std::sync::Arc<CloudController>,
        tempfile::TempDir,
        tokio::runtime::Runtime,
        Entity<AppState>,
        Entity<AppState>,
        String,
        &'a mut gpui::VisualTestContext,
    ) {
        let controller = std::sync::Arc::new(CloudController {
            paused: true.into(),
            ..Default::default()
        });
        let coordinator = seo_intern().coordinator_chat_id;
        *controller.history.lock().unwrap() =
            saved.map(|last| saved_intern_history(&coordinator, "paused", last));
        let (dir, runtime, root, state, cx) = cloud_intern_window(cx, controller.clone());
        let entered = runtime.enter();
        list_seo_intern(&state, cx);
        assert!(root.update(cx, |shell, cx| {
            shell.open_cloud_intern_chat(&coordinator, cx)
        }));
        pump_cloud(&runtime, cx);
        let client = root.read_with(cx, |shell, _| {
            shell
                .computers
                .client_of(&crate::computers::cloud_key("seo-computer"))
                .unwrap()
        });
        client.read_with(cx, |client, _| {
            assert!(client.computer_asleep(), "{:?}", client.connection);
            assert_eq!(client.selected_chat.as_deref(), Some(coordinator.as_str()));
        });
        drop(entered);
        (controller, dir, runtime, state, client, coordinator, cx)
    }

    /// A cloud Intern opened after a restart paints at once from the copy
    /// this disk saved (`CloudHistory` with `cacheOnly`), the way a regular
    /// cloud chat opens, before its computer answers or its saved history is
    /// read fresh: never a blank chat or a loader. (ZAP-27)
    #[gpui::test]
    fn a_cloud_intern_opened_after_a_restart_paints_its_saved_copy_at_once(
        cx: &mut TestAppContext,
    ) {
        let controller = std::sync::Arc::new(CloudController {
            paused: true.into(),
            ..Default::default()
        });
        let coordinator = seo_intern().coordinator_chat_id;
        let mut cached = saved_intern_history(&coordinator, "paused", "from this disk");
        cached["provisional"] = serde_json::json!(true);
        *controller.cached.lock().unwrap() = Some(cached);
        // The fresh read never answers here: only the saved copy can paint.
        let (_dir, runtime, root, state, cx) = cloud_intern_window(cx, controller.clone());
        let _entered = runtime.enter();
        list_seo_intern(&state, cx);
        assert!(root.update(cx, |shell, cx| {
            shell.open_cloud_intern_chat(&coordinator, cx)
        }));
        pump_cloud(&runtime, cx);
        let client = root.read_with(cx, |shell, _| {
            shell
                .computers
                .client_of(&crate::computers::cloud_key("seo-computer"))
                .unwrap()
        });
        assert_eq!(
            controller
                .cached_reads
                .load(std::sync::atomic::Ordering::SeqCst),
            1,
            "read once"
        );
        client.read_with(cx, |client, _| {
            assert!(client.transcript_replayed, "no loader");
            assert!(
                client
                    .transcript
                    .iter()
                    .any(|entry| format!("{:?}", entry.parts).contains("from this disk")),
                "its saved copy is on screen"
            );
        });
    }

    /// What `CloudHistory` answers for the Intern's computer: its row in
    /// `state`, and the coordinator's saved turns ending with `last`.
    fn saved_intern_history(coordinator: &str, state: &str, last: &str) -> serde_json::Value {
        let turn = |id: &str, role: &str| {
            serde_json::json!({"id": id, "role": role, "createdAt": 1, "deviceId": "cloud-device",
                "parts": [{"id": format!("text:{id}"), "kind": "text", "text": id}]})
        };
        serde_json::json!({
            "accountId": "owner", "organizationId": null,
            "workspace": {"workspaceId": "seo-computer", "state": state},
            "head": {
                "schemaVersion": 1, "payloadFormat": "fixture",
                "workspaceId": "seo-computer", "sessionId": coordinator,
                "runtimeGeneration": 1, "cursor": {"epoch": "epoch", "version": 7},
                "chat": {"id": coordinator, "deviceId": "cloud-device", "archived": false,
                    "createdAt": "2026-12-18T00:00:00Z", "lastMessagePreview": last},
                "conversations": [],
                "transcript": {"reset": [turn("hello", "assistant"),
                    turn("from discord", "user"), turn(last, "assistant")]},
                "queue": [], "queuePaused": false, "olderMessageSequence": null
            }
        })
    }

    /// ZUSE-70: the server woke a sleeping cloud Intern's computer (a
    /// Discord message), the Intern ran its turns, they were saved, and the
    /// computer slept again, all while the app showed that Intern. The
    /// account's `conversation` event is the only signal: its transcript and
    /// chat row show the saved turns, as a local Intern's would, and the
    /// computer is neither woken nor reconnected.
    #[gpui::test]
    fn a_sleeping_cloud_intern_shows_turns_saved_while_it_slept(cx: &mut TestAppContext) {
        use std::sync::atomic::Ordering::SeqCst;
        let (controller, _dir, runtime, state, client, coordinator, cx) =
            sleeping_cloud_intern(cx, Some("Started"));
        let _entered = runtime.enter();
        let connections = controller.connections.load(SeqCst);
        let started = saved_intern_history(&coordinator, "paused", "Started");
        let mut later = saved_intern_history(&coordinator, "paused", "Report posted");
        let turn = started["head"]["transcript"]["reset"][2].clone();
        let rows = later["head"]["transcript"]["reset"].as_array_mut();
        rows.unwrap().insert(2, turn);
        *controller.history.lock().unwrap() = Some(later);
        state.update(cx, |_, cx| {
            cx.emit(crate::state::CloudComputersChanged::Named(vec![
                "seo-computer".into(),
            ]))
        });
        pump_cloud(&runtime, cx);
        let reads = controller.history_reads.lock().unwrap().clone();
        assert_eq!(
            reads.len(),
            2,
            "one on opening, one for the event: {reads:?}"
        );
        assert_eq!(reads[1]["workspaceId"], "seo-computer");
        assert_eq!(reads[1]["sessionId"], coordinator.as_str());
        assert_eq!(reads[1]["incremental"], true);
        client.read_with(cx, |client, _| {
            let ids: Vec<&str> = client.transcript.iter().map(|m| m.id.as_str()).collect();
            assert_eq!(ids, ["hello", "from discord", "Started", "Report posted"]);
            let row = client.chats.iter().find(|chat| chat.id == coordinator);
            assert_eq!(
                row.and_then(|chat| chat.last_message_preview.as_deref()),
                Some("Report posted"),
                "the sidebar's preview"
            );
            assert!(client.computer_asleep(), "still asleep, shown as such");
            assert!(!client.connecting_now());
            assert!(client.computer_wake_error().is_none());
        });
        assert_eq!(
            controller.wakes.load(SeqCst),
            0,
            "never woken to show history"
        );
        assert_eq!(
            controller.connections.load(SeqCst),
            connections,
            "nor reconnected while asleep"
        );
        // An event for another computer reads nothing here.
        state.update(cx, |_, cx| {
            cx.emit(crate::state::CloudComputersChanged::Named(vec![
                "someone-else".into(),
            ]))
        });
        pump_cloud(&runtime, cx);
        assert_eq!(controller.history_reads.lock().unwrap().len(), 2);
        // A copy from before the report never takes it off the screen.
        *controller.history.lock().unwrap() = Some(started);
        state.update(cx, |_, cx| {
            cx.emit(crate::state::CloudComputersChanged::All)
        });
        pump_cloud(&runtime, cx);
        assert_eq!(controller.history_reads.lock().unwrap().len(), 3);
        client.read_with(cx, |client, _| {
            let last = client.transcript.last().map(|row| row.id.as_str());
            assert_eq!(last, Some("Report posted"));
        });
    }

    /// The server woke the Intern's computer and it stays up: its
    /// `workspace` event reads its row as running, and the computer is
    /// connected again the way Retry does it (never a wake), still shown as
    /// it was until its live watches attach, with no error.
    #[gpui::test]
    fn a_cloud_intern_whose_computer_woke_by_itself_reconnects(cx: &mut TestAppContext) {
        use std::sync::atomic::Ordering::SeqCst;
        let (controller, _dir, runtime, state, client, coordinator, cx) =
            sleeping_cloud_intern(cx, Some("Started"));
        let _entered = runtime.enter();
        let connections = controller.connections.load(SeqCst);
        controller.paused.store(false, SeqCst);
        *controller.history.lock().unwrap() =
            Some(saved_intern_history(&coordinator, "ready", "Working on it"));
        state.update(cx, |_, cx| {
            cx.emit(crate::state::CloudComputersChanged::Named(vec![
                "seo-computer".into(),
            ]))
        });
        pump_cloud(&runtime, cx);
        assert_eq!(controller.wakes.load(SeqCst), 0, "never woken from here");
        assert_eq!(
            controller.connections.load(SeqCst),
            connections + 1,
            "its connection opens again"
        );
        client.read_with(cx, |client, _| {
            assert!(client.connecting_now(), "{:?}", client.connection);
            assert!(client.computer_wake_error().is_none());
        });
        // Its live watches bring the turns; another event meanwhile reads
        // nothing more.
        state.update(cx, |_, cx| {
            cx.emit(crate::state::CloudComputersChanged::All)
        });
        pump_cloud(&runtime, cx);
        assert_eq!(controller.history_reads.lock().unwrap().len(), 2);
    }

    /// A session row for `chat` on this computer, in `status`.
    fn thread_session(chat: &str, status: zuse_protocol::SessionStatus) -> zuse_protocol::Session {
        zuse_protocol::Session {
            last_completed_turn_automatic: false,
            last_completed_turn_at: None,
            last_urgent_at: None,
            last_completed_turn: None,
            running_subagents: 0,
            awaiting_input: None,
            background_tasks: Vec::new(),
            notice: None,
            prompt_suggestion: None,
            chat_id: chat.into(),
            device_id: "dev".into(),
            status,
            started_at: Some(Utc::now()),
            updated_at: Utc::now(),
        }
    }

    /// A chat row on this computer that has had a message.
    fn started_chat(id: &str) -> zuse_protocol::Chat {
        serde_json::from_value(serde_json::json!({"id": id, "deviceId": "dev",
            "archived": false, "createdAt": "2026-12-18T00:00:00Z",
            "lastMessageAt": "2026-12-18T00:01:00Z"}))
        .unwrap()
    }

    /// Owner, 2026-12-18 14:36Z: finished threads ("✓ ZAP-4 …") stayed
    /// above the Intern's composer forever. An Intern's threads show in the
    /// composer's Background work row, the one subagents use, only while
    /// they work; once all are done the row is gone. A click opens the
    /// thread beside the chat, as a subagent opens, never as a page.
    #[gpui::test]
    fn a_interns_threads_show_above_its_composer_only_while_they_work(cx: &mut TestAppContext) {
        let controller = std::sync::Arc::new(CloudController::default());
        let (_dir, runtime, root, state, cx) = cloud_intern_window(cx, controller);
        let _entered = runtime.enter();
        let intern = seo_intern();
        let coordinator = intern.coordinator_chat_id.clone();
        state.update(cx, |state, cx| {
            state.interns = vec![intern.clone()];
            state.apply_chats(vec![
                started_chat(&coordinator),
                started_chat("intern-worker-1"),
            ]);
            state.apply_sessions(vec![thread_session(
                "intern-worker-1",
                zuse_protocol::SessionStatus::Working,
            )]);
            state.select_chat(Some(coordinator.clone()), cx);
        });
        settings_redraw(cx);
        let composer = root.read_with(cx, |shell, cx| {
            shell.chat_surface.read(cx).chat.composer().clone()
        });
        let working = root.read_with(cx, |shell, cx| {
            shell.chat_surface.read(cx).working_intern_threads(cx)
        });
        assert_eq!(
            working
                .iter()
                .map(|t| t.chat_id.as_str())
                .collect::<Vec<_>>(),
            ["intern-worker-1"]
        );
        assert!(
            composer.update(cx, |composer, cx| composer
                .background_work_pill(cx)
                .is_some()),
            "a working thread shows in the Background work row"
        );

        // A click on its row opens it beside the chat, as a subagent opens.
        composer.update(cx, |_, cx| {
            cx.emit(crate::composer::ComposerEvent::OpenInternThread {
                thread: "intern-worker-1".into(),
                title: "Keyword research".into(),
            })
        });
        settings_redraw(cx);
        root.read_with(cx, |shell, cx| {
            let surface = shell.chat_surface.read(cx);
            assert!(
                surface
                    .chat
                    .subagent_tabs
                    .values()
                    .any(|tab| tab.doc_id == "intern-worker-1"),
                "opened in the side panel"
            );
        });
        state.read_with(cx, |state, _| {
            assert_eq!(
                state.selected_chat.as_deref(),
                Some(coordinator.as_str()),
                "the Intern's chat stays in front, never a thread page"
            );
        });

        // Done: it leaves the row, and the row goes.
        state.update(cx, |state, cx| {
            state.apply_sessions(vec![thread_session(
                "intern-worker-1",
                zuse_protocol::SessionStatus::Idle,
            )]);
            cx.notify();
        });
        settings_redraw(cx);
        assert!(
            root.read_with(cx, |shell, cx| shell
                .chat_surface
                .read(cx)
                .working_intern_threads(cx))
                .is_empty()
        );
        assert!(
            composer.update(cx, |composer, cx| composer
                .background_work_pill(cx)
                .is_none()),
            "no row once every thread is done"
        );
    }

    /// Staging, 2026-12-24: Retry under a message in an Intern's chat did
    /// nothing. The buttons there act on that message, however it ended, and
    /// a refusal says why.
    #[gpui::test]
    fn the_buttons_under_an_interns_message_act_on_it(cx: &mut TestAppContext) {
        use serde_json::json;
        use zuse_protocol::methods;
        let controller = std::sync::Arc::new(CloudController::default());
        let (_dir, runtime, root, state, cx) = cloud_intern_window(cx, controller);
        let _entered = runtime.enter();
        new_intern_window(&root, &state, cx);
        root.update(cx, |shell, _| shell.splash = SplashPhase::Gone);
        let intern = seo_intern();
        let coordinator = intern.coordinator_chat_id.clone();
        let (send, mut requests) = tokio::sync::mpsc::channel(256);
        let (replies, receive) = tokio::sync::mpsc::channel(256);
        let engine =
            crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(send, receive));
        state.update(cx, |state, cx| {
            let target = crate::state::CloudTarget {
                controller: engine.clone().into(),
                subject: "owner".into(),
                organization: None,
                workspace: "seo-computer".into(),
                initial_session: coordinator.clone(),
            };
            state.set_test_engine(engine.on_test_computer(target));
            state.interns = vec![intern.clone()];
            state.apply_chats(vec![started_chat(&coordinator)]);
            state.select_chat(Some(coordinator.clone()), cx);
        });
        let composer = root.read_with(cx, |shell, cx| {
            shell.chat_surface.read(cx).chat.composer().clone()
        });
        // What is asked for with `method`, once everything settled.
        let mut asked = |method: &str, cx: &mut gpui::VisualTestContext| {
            let mut all = Vec::new();
            for _ in 0..4 {
                pump_cloud(&runtime, cx);
                settings_redraw(cx);
                all.extend(drain(&mut requests));
            }
            all.retain(|request| request["method"] == method);
            all
        };
        let reply = |frame: serde_json::Value| replies.try_send(format!("{frame}\n")).unwrap();
        let watch = asked(methods::OUTBOX_WATCH, cx);
        let watch = watch.last().expect("the chat's messages are read")["id"].clone();
        reply(json!({"id": watch, "ok": {"stream": true}}));
        let presses = [("retry-message", "retry"), ("dismiss-message", "dismiss")];
        let endings = [("interrupted", "stopped"), ("failed", "not_started")];
        let mut at = 0;
        for (state, code) in endings {
            for (button, verb) in presses {
                at += 1;
                let id = format!("message-{at}");
                reply(json!({"id": watch, "item": {"sending": [], "records": [{
                    "messageId": id, "sessionId": coordinator, "state": state, "attempt": 1,
                    "revision": at, "acceptedAt": at, "noticeOpen": true, "canRetry": true,
                    "outcomeCode": code, "input": {"text": "Check the sitemap"}}]}}));
                asked("", cx);
                let place = cx.debug_bounds(button).expect("the button shows");
                cx.simulate_click(place.center(), gpui::Modifiers::default());
                let acts = asked(methods::ACT_ON_MESSAGE, cx);
                assert_eq!(acts.len(), 1, "{verb} on a {code} message");
                let params = &acts[0]["params"];
                assert_eq!(params["messageId"], id);
                assert_eq!(params["workspaceId"], "seo-computer");
                assert_eq!(params["act"]["verb"], verb);
                reply(json!({"id": acts[0]["id"], "ok":
                    {"refusal": {"reason": "invalid", "code": "cloud_workspace_deleted"}}}));
                asked("", cx);
                let said = composer.read_with(cx, |composer, _| composer.failure.clone());
                let said = said.expect("a refusal says why");
                assert!(
                    said.starts_with(&format!("Couldn't {verb} the message")),
                    "{said}"
                );
                assert!(said.contains("cloud_workspace_deleted"), "{said}");
            }
        }
    }

    /// Owner, 2026-12-21: a thread opened from the Intern's page (its
    /// Threads list or Overview), from a report or a "Delegated to a thread"
    /// row in its chat, or from anywhere a chat opens, replaced the Intern's
    /// chat. Every entry point opens it beside the Intern's chat, which
    /// comes to the front, and names it as the Intern's lists do, never by
    /// the prompt's delegation header.
    #[gpui::test]
    fn a_thread_opened_from_anywhere_opens_beside_its_intern(cx: &mut TestAppContext) {
        let controller = std::sync::Arc::new(CloudController::default());
        let (_dir, runtime, root, state, cx) = cloud_intern_window(cx, controller);
        let _entered = runtime.enter();
        let intern = seo_intern();
        let coordinator = intern.coordinator_chat_id.clone();
        let mut worker = started_chat("intern-worker-1");
        worker.title = Some("[Delegated by cloud workspace w1 session s1]".into());
        state.update(cx, |state, cx| {
            state.interns = vec![intern.clone()];
            state.apply_chats(vec![started_chat(&coordinator), worker]);
            state.select_chat(Some(coordinator.clone()), cx);
        });
        settings_redraw(cx);
        let opened_beside = |root: &Entity<Shell>, cx: &mut gpui::VisualTestContext| {
            root.read_with(cx, |shell, cx| {
                shell
                    .chat_surface
                    .read(cx)
                    .chat
                    .subagent_tabs
                    .values()
                    .filter(|tab| tab.doc_id == "intern-worker-1")
                    .map(|tab| tab.title.to_string())
                    .collect::<Vec<_>>()
            })
        };
        let close_beside = |root: &Entity<Shell>, cx: &mut gpui::VisualTestContext| {
            root.update(cx, |shell, cx| {
                shell.with_chat(cx, |surface, _| {
                    surface
                        .chat
                        .subagent_tabs
                        .retain(|_, tab| tab.doc_id != "intern-worker-1")
                })
            });
        };
        // The Intern's page, then its Threads list.
        root.update(cx, |shell, cx| {
            shell.set_route(Route::Intern, cx);
            shell.open_intern_chat_on(crate::computers::LOCAL, "intern-worker-1".into(), cx)
        });
        settings_redraw(cx);
        assert_eq!(opened_beside(&root, cx), ["Keyword research"]);
        root.read_with(cx, |shell, _| assert!(matches!(shell.route, Route::Chat)));
        state.read_with(cx, |state, _| {
            assert_eq!(
                state.selected_chat.as_deref(),
                Some(coordinator.as_str()),
                "the Intern's chat in front, never the thread's page"
            );
        });
        // Anywhere a chat opens (sidebar, search, a saved link).
        close_beside(&root, cx);
        root.update(cx, |shell, cx| {
            shell.open_chat("intern-worker-1".into(), cx)
        });
        settings_redraw(cx);
        assert_eq!(opened_beside(&root, cx), ["Keyword research"]);
        // A report or a "Delegated to a thread" row in the Intern's chat.
        close_beside(&root, cx);
        root.update(cx, |shell, cx| {
            shell.with_chat(cx, |surface, cx| {
                surface.open_intern_thread_beside("intern-worker-1", "Keyword research".into(), cx)
            })
        });
        settings_redraw(cx);
        assert_eq!(opened_beside(&root, cx), ["Keyword research"]);
        state.read_with(cx, |state, _| {
            assert_eq!(state.selected_chat.as_deref(), Some(coordinator.as_str()));
        });
    }

    /// A finished cloud Intern thread whose computer is asleep, opened from
    /// the Intern: it opens beside the Intern's chat and shows the thread's
    /// saved transcript through the one saved-history loader, never
    /// "Starting", and its computer is never woken.
    #[gpui::test]
    fn a_finished_asleep_cloud_thread_opens_beside_with_its_saved_transcript(
        cx: &mut TestAppContext,
    ) {
        use std::sync::atomic::Ordering::SeqCst;
        let (controller, _dir, runtime, _state, client, coordinator, cx) =
            sleeping_cloud_intern(cx, Some("Started"));
        let _entered = runtime.enter();
        let mut thread = saved_intern_history("s-1", "paused", "Keywords done");
        thread["workspace"]["workspaceId"] = "thread-computer".into();
        thread["head"]["workspaceId"] = "thread-computer".into();
        *controller.history.lock().unwrap() = Some(thread);
        let root = cx.update(|window, _| {
            window
                .root::<Shell>()
                .flatten()
                .expect("the window's shell")
        });
        root.update(cx, |shell, cx| {
            shell.open_intern_thread_beside("intern-worker-1", "Keyword research".into(), cx)
        });
        pump_cloud(&runtime, cx);
        let key = crate::computers::cloud_key("thread-computer");
        let thread_state = root.read_with(cx, |shell, cx| {
            assert_eq!(
                shell.front_key(cx),
                crate::computers::cloud_key("seo-computer"),
                "the Intern stays in front"
            );
            let tab = shell
                .chat_surface
                .read(cx)
                .chat
                .subagent_tabs
                .values()
                .find(|tab| tab.doc_id == "s-1")
                .map(|tab| tab.state.clone())
                .expect("the thread opened in the side panel");
            let state = shell.computers.client_of(&key).unwrap();
            assert_eq!(
                tab.entity_id(),
                state.entity_id(),
                "read through its computer"
            );
            state
        });
        thread_state.read_with(cx, |state, _| {
            assert!(state.computer_asleep());
            let ids: Vec<&str> = state
                .sub_transcript("s-1")
                .iter()
                .map(|m| m.id.as_str())
                .collect();
            assert_eq!(
                ids,
                ["hello", "from discord", "Keywords done"],
                "its saved turns"
            );
        });
        let reads = controller.history_reads.lock().unwrap().clone();
        assert!(
            reads
                .iter()
                .any(|read| read["workspaceId"] == "thread-computer" && read["sessionId"] == "s-1"),
            "{reads:?}"
        );
        assert_eq!(controller.wakes.load(SeqCst), 0, "never woken to show it");
        client.read_with(cx, |client, _| {
            assert_eq!(client.selected_chat.as_deref(), Some(coordinator.as_str()));
        });
    }

    /// ZUSE-314: a new thread's transcript showed 20-30 s late. The Intern's
    /// own computer lists a thread, and the account lists its computer, the
    /// moment it is delegated; this computer's copy of the Intern is only
    /// read every 15 s. A click before that read opened an empty chat on the
    /// Intern's computer instead of the thread on its own.
    #[gpui::test]
    fn a_just_delegated_cloud_thread_opens_on_its_computer_at_the_first_click(
        cx: &mut TestAppContext,
    ) {
        let (_controller, _dir, runtime, state, client, coordinator, cx) =
            sleeping_cloud_intern(cx, Some("Started"));
        let _entered = runtime.enter();
        client.update(cx, |client, _| client.interns = vec![seo_intern()]);
        state.update(cx, |state, cx| {
            // The copy from before the thread.
            let mut old = seo_intern();
            old.workers.clear();
            state.cloud_intern_snapshots.clear();
            let link = serde_json::to_value(zuse_protocol::cloud_orchestration::InternThread {
                intern_id: old.id.clone(),
                coordinator_chat_id: coordinator.clone(),
                worker_chat_id: "intern-worker-1".into(),
                name: "Keyword research".into(),
            })
            .unwrap();
            state.interns = vec![old];
            let scope = serde_json::json!({"accountId": "owner", "organizationId": null,
                "ownerId": "owner", "projects": []});
            let mut row = serde_json::json!({"workspaceId": "thread-computer",
                "initialSessionId": "s-1", "state": "ready", "desiredState": "ready"});
            row[zuse_protocol::interns::THREAD_FIELD] = link;
            assert!(state.apply_cloud_sidebar_catalog(
                &scope,
                &serde_json::json!({"accountId": "owner", "organizationId": null,
                    "workspaces": [row]}),
                cx,
            ));
        });
        let root = cx.update(|window, _| {
            window
                .root::<Shell>()
                .flatten()
                .expect("the window's shell")
        });
        root.update(cx, |shell, cx| {
            shell.open_intern_thread_beside("intern-worker-1", "Keyword research".into(), cx)
        });
        cx.run_until_parked();
        root.read_with(cx, |shell, cx| {
            let thread = shell
                .computers
                .client_of(&crate::computers::cloud_key("thread-computer"))
                .expect("the thread's own computer is opened");
            let tabs: Vec<_> = shell
                .chat_surface
                .read(cx)
                .chat
                .subagent_tabs
                .values()
                .map(|tab| (tab.doc_id.clone(), tab.state.entity_id()))
                .collect();
            assert_eq!(tabs, [("s-1".to_owned(), thread.entity_id())]);
        });
    }

    /// The saved turns' ids on screen for the chat in front of `client`.
    fn shown_ids(client: &Entity<AppState>, cx: &mut gpui::VisualTestContext) -> Vec<String> {
        client.read_with(cx, |client, _| {
            client.transcript.iter().map(|m| m.id.clone()).collect()
        })
    }

    /// Owner on prod, desktop 0.28.1, 2026-12-18 14:13Z: after a fresh app
    /// start (no local copy), opening a sleeping cloud Intern showed a blank
    /// chat. Its saved history is read the moment it opens, through the one
    /// loader, and shown like a live chat's, with the transcript's loading
    /// state while the read runs, never woken and never reconnected. Waking
    /// it afterwards hands over to the live transcript with nothing blanked
    /// or shown twice.
    #[gpui::test]
    fn a_sleeping_cloud_intern_opened_fresh_shows_its_saved_turns(cx: &mut TestAppContext) {
        use std::sync::atomic::Ordering::SeqCst;
        let controller = std::sync::Arc::new(CloudController {
            paused: true.into(),
            ..Default::default()
        });
        let coordinator = seo_intern().coordinator_chat_id;
        *controller.history.lock().unwrap() = Some(saved_intern_history(
            &coordinator,
            "paused",
            "Report posted",
        ));
        let (_dir, runtime, root, state, cx) = cloud_intern_window(cx, controller.clone());
        let _entered = runtime.enter();
        list_seo_intern(&state, cx);
        assert!(root.update(cx, |shell, cx| {
            shell.open_cloud_intern_chat(&coordinator, cx)
        }));
        let key = crate::computers::cloud_key("seo-computer");
        let client = root.read_with(cx, |shell, _| shell.computers.client_of(&key).unwrap());
        // Until the read lands, the chat reads as loading, never as empty.
        let mut saw_loading = false;
        for _ in 0..8 {
            cx.run_until_parked();
            let (pending, shown) = client.read_with(cx, |client, _| {
                (!client.transcript_replayed, !client.transcript.is_empty())
            });
            saw_loading |= pending;
            if shown {
                break;
            }
            assert!(
                pending || !client.read_with(cx, |c, _| c.computer_asleep()),
                "an asleep chat with nothing on screen is loading, not blank"
            );
            runtime.block_on(tokio::task::yield_now());
        }
        pump_cloud(&runtime, cx);
        assert!(saw_loading, "the transcript's loading state while reading");
        let reads = controller.history_reads.lock().unwrap().clone();
        assert_eq!(reads.len(), 1, "{reads:?}");
        assert_eq!(reads[0]["sessionId"], coordinator.as_str());
        assert_eq!(
            shown_ids(&client, cx),
            ["hello", "from discord", "Report posted"]
        );
        client.read_with(cx, |client, _| {
            assert!(client.transcript_replayed);
            assert!(client.computer_asleep(), "shown read-only, still asleep");
            assert!(client.saved_history_error().is_none());
            let row = client.chats.iter().find(|chat| chat.id == coordinator);
            assert_eq!(
                row.and_then(|chat| chat.last_message_preview.as_deref()),
                Some("Report posted")
            );
        });
        assert_eq!(controller.wakes.load(SeqCst), 0, "never woken to read");
        // Redraws and other changes read nothing more.
        client.update(cx, |_, cx| cx.notify());
        pump_cloud(&runtime, cx);
        assert_eq!(controller.history_reads.lock().unwrap().len(), 1);

        // It wakes: the live transcript opens with the same saved turns and
        // one more, and replaces what was shown.
        struct Woken;
        #[async_trait::async_trait]
        impl zuse_rpc::RpcService for Woken {
            async fn handle(
                &self,
                method: &str,
                params: serde_json::Value,
            ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
                use futures::StreamExt as _;
                if method != zuse_protocol::methods::WATCH_DOC_MESSAGES {
                    return InternComputer.handle(method, params).await;
                }
                let frame = serde_json::json!(zuse_doc::TranscriptUpdate {
                    frame: zuse_doc::TranscriptFrame::reset(&[
                        reply("hello"),
                        reply("from discord"),
                        reply("Report posted"),
                        reply("after wake"),
                    ]),
                    context_usage: None,
                    thread_goal: None,
                    rewind: None,
                    replay_baseline: None,
                    rejected_sends: Vec::new(),
                });
                Ok(zuse_rpc::RpcReply::Stream(Box::pin(
                    futures::stream::once(async move { frame }).chain(futures::stream::pending()),
                )))
            }
        }
        let client =
            connect_intern_computer_to(&root, &key, &coordinator, std::sync::Arc::new(Woken), cx);
        assert_eq!(
            shown_ids(&client, cx),
            ["hello", "from discord", "Report posted"],
            "the saved turns stay on screen while the live transcript opens"
        );
        pump_cloud(&runtime, cx);
        assert_eq!(
            shown_ids(&client, cx),
            ["hello", "from discord", "Report posted", "after wake"],
            "the live transcript takes over, nothing shown twice"
        );
        assert_eq!(
            controller.history_reads.lock().unwrap().len(),
            1,
            "a connected computer's live watches carry its chat"
        );
    }

    /// A saved history read that fails leaves the sleeping Intern's chat
    /// saying so with Try again, never blank; Try again reads it through
    /// the same loader and shows it.
    #[gpui::test]
    fn a_failed_saved_history_read_offers_try_again(cx: &mut TestAppContext) {
        let (controller, _dir, runtime, _state, client, coordinator, cx) =
            sleeping_cloud_intern(cx, None);
        let _entered = runtime.enter();
        assert_eq!(controller.history_reads.lock().unwrap().len(), 1);
        client.read_with(cx, |client, _| {
            assert!(client.transcript.is_empty());
            assert!(client.transcript_replayed, "no longer loading");
            assert!(client.saved_history_error().is_some(), "says it failed");
        });
        cx.update(|_, cx| {
            assert!(
                crate::composer::tray::saved_history_failed_row(&client, cx).is_some(),
                "a Try again row"
            );
        });
        // Not retried on its own in a loop.
        client.update(cx, |_, cx| cx.notify());
        pump_cloud(&runtime, cx);
        assert_eq!(controller.history_reads.lock().unwrap().len(), 1);
        *controller.history.lock().unwrap() = Some(saved_intern_history(
            &coordinator,
            "paused",
            "Report posted",
        ));
        cx.update(|_, cx| AppState::retry_saved_history(client.clone(), cx));
        pump_cloud(&runtime, cx);
        assert_eq!(controller.history_reads.lock().unwrap().len(), 2);
        assert_eq!(
            shown_ids(&client, cx),
            ["hello", "from discord", "Report posted"]
        );
        client.read_with(cx, |client, _| {
            assert!(client.saved_history_error().is_none());
        });
        cx.update(|_, cx| {
            assert!(crate::composer::tray::saved_history_failed_row(&client, cx).is_none());
        });
    }

    #[gpui::test]
    fn standalone_cloud_window_shows_wake_before_loading_a_project(cx: &mut TestAppContext) {
        use futures::StreamExt as _;
        use serde_json::{Value, json};
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        use zuse_protocol::methods;
        use zuse_rpc::{RpcError, RpcReply, RpcService};

        #[derive(Default)]
        struct PausedComputer {
            wakes: AtomicUsize,
        }

        #[async_trait::async_trait]
        impl RpcService for PausedComputer {
            async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
                let initial = match method {
                    methods::CLOUD_ACCOUNT_STATUS => json!({"user":{"id":"owner"}}),
                    methods::CLOUD_ENVIRONMENT if params["interactiveResume"] == true => {
                        self.wakes.fetch_add(1, Ordering::SeqCst);
                        json!({"state":"starting"})
                    }
                    methods::CLOUD_ENVIRONMENT => json!({
                        "state":"paused",
                        "message": zuse_engine::cloud::environment::PAUSED_MESSAGE
                    }),
                    _ => return Err(RpcError::UnknownMethod(method.to_owned())),
                };
                Ok(RpcReply::Stream(Box::pin(
                    futures::stream::once(async move { initial }).chain(futures::stream::pending()),
                )))
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        init_app(dir.path(), cx);
        cx.update(|cx| gpui_tokio::init_from_handle(cx, runtime.handle().clone()));
        let controller = Arc::new(PausedComputer::default());
        let mut boot = test_boot(dir.path());
        boot.target = Some(crate::state::RemoteTarget::Cloud(
            crate::state::CloudTarget {
                controller: crate::state::Controller::from_test_client(zuse_rpc::memory_client(
                    controller.clone(),
                )),
                subject: "owner".into(),
                organization: None,
                workspace: "run-workspace".into(),
                initial_session: "run-chat".into(),
            },
        ));
        let state = cx.new(|_| AppState::new());
        cx.update(|cx| AppState::bootstrap(state.clone(), boot.clone(), cx));
        let (root, cx) = cx.add_window_view(|_, cx| Shell::new(state.clone(), boot, cx));
        let pump = |cx: &mut gpui::VisualTestContext| {
            for _ in 0..8 {
                cx.run_until_parked();
                runtime.block_on(tokio::task::yield_now());
            }
            settings_redraw(cx);
        };
        pump(cx);
        root.read_with(cx, |shell, cx| {
            let state = shell.state.read(cx);
            assert!(state.computer_asleep());
            assert!(state.selected_chat.is_none());
            assert!(state.spaces.is_empty());
            assert!(state.cloud_sidebar_projects(cx).is_empty());
            assert!(!state.no_project);
        });
        assert!(
            cx.debug_bounds("tray-computer-asleep-title Sleeping")
                .is_some()
        );
        assert!(cx.debug_bounds("composer-tray").is_none());
        let wake = cx
            .debug_bounds("tray-computer-asleep-wake")
            .expect("standalone Wake button");
        cx.simulate_click(wake.center(), gpui::Modifiers::default());
        pump(cx);
        assert_eq!(controller.wakes.load(Ordering::SeqCst), 1);
        assert!(state.read_with(cx, |state, _| state.connecting_now()));
    }

    #[gpui::test]
    fn computer_connections_reuse_one_window_and_retain_workspace_drafts(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        // The connection it starts is never run: a runtime with its own
        // threads would refuse it at some moment of the test and wake this
        // window from one of them, which the test scheduler rejects.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        cx.update(|cx| gpui_tokio::init_from_handle(cx, runtime.handle().clone()));
        init_app(dir.path(), cx);
        let boot = test_boot(dir.path());
        let authority = zuse_remote::authority::Authority::open(dir.path()).unwrap();
        let (_, invitation) = authority.create("Remote test").unwrap();
        let target = crate::state::RemoteTarget::Paired(
            zuse_remote::PairedTarget::new("http://127.0.0.1:1", invitation).unwrap(),
        );
        let window = cx.add_window(|_, cx| {
            let state = cx.new(|_| AppState::new());
            Shell::new(state, boot, cx)
        });
        window
            .update(cx, |shell, _, cx| {
                let local_state = shell.state.clone();
                let local_composer = shell.chat(cx).composer().clone();
                local_composer.update(cx, |composer, cx| {
                    composer.suggest_prompt("Keep my local draft", cx)
                });
                shell.settings.sidebar_organization = SidebarOrganization::InOneList;
                shell.settings.sidebar_sort = SidebarSort::Created;
                shell.settings.space_filter = Some("keep-project".into());
                shell.schedule_save(cx);
                shell.open_remote_workspace(target.clone(), cx);
                assert_eq!(
                    shell.settings.sidebar_organization,
                    SidebarOrganization::InOneList
                );
                assert_eq!(shell.settings.sidebar_sort, SidebarSort::Created);
                assert_eq!(shell.settings.space_filter.as_deref(), Some("keep-project"));
                assert_eq!(cx.windows().len(), 1);
                assert_eq!(shell.computers.remote().len(), 1);
                // Connecting adds its rows; this computer stays in front.
                assert_eq!(shell.front_key(cx), crate::computers::LOCAL);
                let key = shell.computers.remote()[0].key.clone();
                let remote_state = shell.computers.remote()[0].client.clone();

                // A new chat on it: the one chat area binds to it.
                assert!(shell.front_computer(&key, cx));
                let remote_composer = shell.chat(cx).composer().clone();
                assert_ne!(remote_composer, local_composer);
                remote_composer.update(cx, |composer, cx| {
                    composer.suggest_prompt("Keep my remote draft", cx)
                });
                shell.with_chat(cx, |chat, cx| chat.show_local(cx));

                // Connecting it again finds it; nothing switches.
                shell.open_remote_workspace(target, cx);
                assert_eq!(shell.computers.remote().len(), 1);
                assert_eq!(shell.computers.remote()[0].client, remote_state);
                assert_eq!(shell.state, local_state);
                assert_eq!(shell.front_key(cx), crate::computers::LOCAL);
                assert_eq!(*shell.chat(cx).composer(), local_composer);
                assert!(local_composer.read(cx).has_draft(cx));
                assert!(remote_composer.read(cx).has_draft(cx));
                assert_eq!(cx.windows().len(), 1);

                // Another computer's spaces never invalidate this window's filter.
                remote_state.update(cx, |state, _| {
                    state.spaces.clear();
                    state.spaces_synced = true;
                    state.no_project = false;
                });
                shell.on_computer_state_changed(&key, cx);
                assert_eq!(shell.settings.space_filter.as_deref(), Some("keep-project"));
                remote_state.update(cx, |state, _| state.spaces_synced = false);

                // Deleting this computer's own filtered project still heals it.
                shell.state.update(cx, |state, _| {
                    state.spaces.clear();
                    state.spaces_synced = true;
                    state.no_project = false;
                });
                shell.on_state_changed(&shell.state.clone(), cx);
                assert!(shell.settings.space_filter.is_none());
                assert!(settings::current(cx).space_filter.is_none());
            })
            .unwrap();
    }

    #[gpui::test]
    fn the_palette_lists_every_computers_threads(cx: &mut TestAppContext) {
        let (_dir, root, _server, cx) = composer_menu_fixture(cx);
        open_on(&root, "server", "server-chat", cx);
        cx.update(|window, cx| {
            root.update(cx, |root, cx| {
                root.toggle_command_palette(window, cx);
                root.sync_computer_sidebar_layout(cx);
                let matches = root.global_thread_matches("", 100, cx).unwrap();
                assert!(matches.iter().any(|row| row.computer == "local"));
                assert!(matches.iter().any(|row| row.computer == "server"));
                assert!(
                    root.render_command_palette(window.viewport_size(), window, cx)
                        .is_some()
                );
            });
        });
    }

    /// Another computer's chat shows in this window's one chat area under
    /// its own sidebar and controls; history records it with its computer,
    /// Back returns to this computer, and settings open in this window.
    #[gpui::test]
    fn another_computers_chat_keeps_this_windows_chrome(cx: &mut TestAppContext) {
        let (_dir, root, server, cx) = composer_menu_fixture(cx);
        open_on(&root, "local", "local-chat", cx);
        open_on(&root, "server", "server-chat", cx);
        assert!(
            cx.debug_bounds("sidebar-column").is_some(),
            "this window's sidebar"
        );
        assert!(cx.debug_bounds("conversation-column").is_some(), "its chat");
        root.read_with(cx, |root, cx| {
            assert_eq!(
                *root.nav.current(),
                NavEntry::ComputerChat(ChatRef::new("server", "server-chat"))
            );
            assert_eq!(
                root.front_chat(cx),
                Some(ChatRef::new("server", "server-chat"))
            );
            // The chat in front is read through its own computer's state.
            assert_eq!(root.front_source(cx).client(cx), server);
            assert_eq!(root.chat(cx).composer().read(cx).state_entity(), server);
        });
        assert_eq!(selections(&root, cx), ["server"]);

        cx.update(|_, cx| {
            root.update(cx, |root, cx| {
                root.set_route(Route::Settings(SettingsSection::Harnesses), cx)
            })
        });
        settings_redraw(cx);
        root.read_with(cx, |root, cx| {
            assert_eq!(root.route, Route::Settings(SettingsSection::Harnesses));
            assert_eq!(
                root.front_chat(cx),
                Some(ChatRef::new("server", "server-chat")),
                "a page leaves the chat in front alone"
            );
        });
        assert!(
            cx.debug_bounds("settings-computer-picker").is_some(),
            "a computer's settings say which computer they edit"
        );
        cx.update(|_, cx| root.update(cx, |root, cx| root.close_settings(cx)));
        settings_redraw(cx);

        // Back crosses computers.
        cx.update(|_, cx| root.update(cx, |root, cx| root.navigate_back(cx)));
        settings_redraw(cx);
        root.read_with(cx, |root, _| {
            assert_eq!(*root.nav.current(), NavEntry::Chat("local-chat".into()));
        });
        assert_eq!(front(&root, cx), Some(ChatRef::local("local-chat")));
        assert_eq!(selections(&root, cx), ["local"]);
        cx.update(|_, cx| root.update(cx, |root, cx| root.navigate_forward(cx)));
        settings_redraw(cx);
        assert_eq!(
            front(&root, cx),
            Some(ChatRef::new("server", "server-chat"))
        );
    }

    /// Only one sidebar row is ever drawn selected, whichever computers'
    /// chats were opened before, and even when another computer's state
    /// still names a chat of its own (what an older build left behind).
    #[gpui::test]
    fn only_one_sidebar_row_is_ever_selected_across_computers(cx: &mut TestAppContext) {
        let (_dir, root, _server, cx) = composer_menu_fixture(cx);
        for organization in [
            SidebarOrganization::InOneList,
            SidebarOrganization::ByProject,
            SidebarOrganization::ByDevice,
        ] {
            root.update(cx, |root, _| {
                root.settings.sidebar_organization = organization
            });
            for (computer, chat) in [
                ("server", "server-chat"),
                ("local", "local-chat"),
                ("macbook", "macbook-chat"),
                ("server", "server-chat"),
            ] {
                open_on(&root, computer, chat, cx);
                crate::shell::selected_rows::take();
                settings_redraw(cx);
                assert_eq!(
                    crate::shell::selected_rows::take(),
                    [(computer.to_owned(), chat.to_owned())],
                    "{organization:?}: exactly the chat in front is selected"
                );
                assert_eq!(selections(&root, cx), [computer]);
            }
        }
        // A computer state that still holds a selection of its own never
        // draws a second highlight: rows read only the window's front chat.
        let macbook = remote_state(&root, "macbook", cx);
        macbook.update(cx, |state, cx| {
            state.selected_chat = Some("macbook-chat".into());
            cx.notify();
        });
        crate::shell::selected_rows::take();
        settings_redraw(cx);
        assert_eq!(
            crate::shell::selected_rows::take(),
            [("server".to_owned(), "server-chat".to_owned())]
        );
        root.read_with(cx, |root, cx| {
            let navigation = root.computer_navigation(cx);
            assert!(navigation.iter().any(|row| row.computer == "macbook"));
            assert_eq!(
                root.current_sidebar_thread(cx).as_deref(),
                Some("server-chat"),
                "keyboard navigation starts from the chat in front"
            );
        });
    }

    /// The window has one state across opening chats on every computer:
    /// another computer's chat comes in front as a remote conversation with
    /// its own views, and this computer's state, composer and transcript are
    /// never swapped out.
    #[gpui::test]
    fn one_app_state_across_remote_chat_opens(cx: &mut TestAppContext) {
        let (_dir, root, server, cx) = composer_menu_fixture(cx);
        let (local, own_composer, own_transcript) = root.read_with(cx, |root, cx| {
            let chat = root.chat(cx);
            (
                root.state.clone(),
                chat.own_composer.clone(),
                chat.own_transcript.clone(),
            )
        });
        for (computer, chat) in [
            ("server", "server-chat"),
            ("local", "local-chat"),
            ("macbook", "macbook-chat"),
            ("server", "server-chat"),
        ] {
            open_on(&root, computer, chat, cx);
            root.read_with(cx, |root, cx| {
                let surface = root.chat_surface.read(cx);
                for key in ["server", "macbook"] {
                    let remote = root.computers.client_of(key).unwrap();
                    assert_eq!(remote.read(cx).sidebar_only, key != computer);
                }
                assert_eq!(root.state, local, "the window's state never changes");
                assert_eq!(surface.local_state, local);
                assert_eq!(surface.chat.own_composer, own_composer);
                assert_eq!(surface.chat.own_transcript, own_transcript);
                assert_eq!(root.front_chat(cx), Some(ChatRef::new(computer, chat)));
                if computer == crate::computers::LOCAL {
                    assert!(surface.chat.front.remote().is_none());
                    assert_eq!(*root.chat(cx).composer(), own_composer);
                } else {
                    assert_eq!(surface.chat.front.remote(), Some(computer));
                    assert_ne!(*root.chat(cx).composer(), own_composer);
                    assert_ne!(*root.chat(cx).transcript(), own_transcript);
                    assert_ne!(
                        surface.source(),
                        crate::computers::ChatSource::Local(local.clone())
                    );
                }
            });
            assert_eq!(selections(&root, cx), [computer]);
        }
        // The server's conversation is the same one each time it comes back.
        root.read_with(cx, |root, cx| {
            let chat = root.chat(cx);
            assert_eq!(chat.remote.len(), 2, "one per other computer");
            assert_eq!(
                chat.remote["server"].views.composer.read(cx).state_entity(),
                server
            );
        });
    }

    /// Another computer's chat, then a cloud chat, then a chat here: exactly
    /// one chat is in front each time, and history walks back across them.
    #[gpui::test]
    fn another_computers_chat_then_cloud_then_local_leaves_one_front(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        cx.update(gpui_tokio::init);
        let (_dir, root, server, cx) = composer_menu_fixture(cx);
        open_on(&root, "server", "server-chat", cx);
        assert_eq!(selections(&root, cx), ["server"]);

        let view = root.update(cx, |root, cx| {
            // Signed in here as the cloud chat's owner.
            root.state.update(cx, |state, _| {
                state.apply_cloud_account(serde_json::json!({"user":{"id":"owner"},"orgId":null}))
            });
            root.state.update(cx, |state, _| {
                state.apply_cloud_account(serde_json::json!({"user":{"id":"owner"},"orgId":null}))
            });
            let target = crate::state::CloudTarget {
                controller: crate::state::Controller::from_test_client(zuse_rpc::memory_client(
                    std::sync::Arc::new(PendingCloud),
                )),
                subject: "owner".into(),
                organization: None,
                workspace: "task".into(),
                initial_session: "session".into(),
            };
            let boot = root.boot.clone();
            let view = cx.new(|cx| {
                crate::shell::cloud_conversation::CloudConversation::new(
                    target,
                    serde_json::json!({"workspaceId": "task", "state": "running"}),
                    serde_json::Value::Null,
                    boot,
                    cx,
                )
            });
            root.retain_cloud_tab(&view, cx);
            root.show_front(front_conversation::Front::Cloud(view.clone()), cx);
            view
        });
        settings_redraw(cx);
        root.read_with(cx, |root, cx| {
            assert_eq!(
                root.front_key(cx),
                crate::computers::LOCAL,
                "cloud runs here"
            );
            assert_eq!(root.front_chat(cx), None);
            assert_eq!(
                root.chat(cx).front.cloud().map(|front| front.entity_id()),
                Some(view.entity_id())
            );
        });
        assert!(
            selections(&root, cx).is_empty(),
            "no computer has a chat in front"
        );
        server.read_with(cx, |state, _| assert!(state.selected_chat.is_none()));

        open_on(&root, "local", "local-chat", cx);
        root.read_with(cx, |root, cx| {
            assert!(root.chat(cx).front.cloud().is_none());
            assert_eq!(root.front_chat(cx), Some(ChatRef::local("local-chat")));
            assert!(
                root.chat(cx)
                    .cloud_tabs
                    .conversations()
                    .iter()
                    .any(|tab| tab.entity_id() == view.entity_id()),
                "the cloud chat keeps its tab"
            );
        });
        assert_eq!(selections(&root, cx), ["local"]);
        crate::shell::selected_rows::take();
        settings_redraw(cx);
        assert_eq!(
            crate::shell::selected_rows::take(),
            [("local".to_owned(), "local-chat".to_owned())]
        );
        cx.update(|_, cx| root.update(cx, |root, cx| root.navigate_back(cx)));
        settings_redraw(cx);
        assert_eq!(
            front(&root, cx),
            Some(ChatRef::new("server", "server-chat"))
        );
        assert_eq!(selections(&root, cx), ["server"]);
    }

    /// One list across computers names each row's computer only once chats
    /// from more than one are listed; a project on several computers is one
    /// project, matched by repository identity.
    #[test]
    fn one_list_names_computers_and_merges_projects_by_repository() {
        assert_eq!(
            computer_layout(false, SidebarOrganization::InOneList),
            ComputerLayout::OneList
        );
        assert_eq!(
            computer_layout(true, SidebarOrganization::ByDevice),
            ComputerLayout::OneList
        );
        assert_eq!(
            computer_layout(false, SidebarOrganization::ByProject),
            ComputerLayout::Projects
        );
        assert_eq!(
            computer_layout(false, SidebarOrganization::ByDevice),
            ComputerLayout::Groups
        );
        assert!(!rows_name_computers([3, 0, 0]));
        assert!(rows_name_computers([3, 0, 1]));
        assert!(!rows_name_computers([]));

        let space = |device: &str, id: &str, repository: Option<&str>| -> zuse_protocol::Space {
            serde_json::from_value(serde_json::json!({
                "id": id, "deviceId": device, "path": format!("/{device}/{id}"),
                "createdAt": Utc::now(), "repositoryId": repository,
            }))
            .unwrap()
        };
        let here = space("laptop", "a", Some("github.com/acme/app"));
        let there = space("desk", "b", Some("github.com/acme/app"));
        let other = space("desk", "c", None);
        assert_eq!(shared_project_key(&here), shared_project_key(&there));
        assert_ne!(shared_project_key(&here), shared_project_key(&other));

        // One computer's clone is shallow, so only the remote matches.
        let mut full = space("laptop", "a", Some("commit:abc"));
        let mut shallow = space("desk", "b", Some("github.com/acme/app"));
        full.remote_repository = Some("github.com/Acme/app".into());
        shallow.remote_repository = Some("github.com/acme/app".into());
        assert_eq!(shared_project_key(&full), shared_project_key(&shallow));
    }

    /// A cloud project whose repository is only checked out on a remote
    /// computer must merge into that remote computer's project group rather
    /// than rendering as a separate `cloud-project:<id>` group.
    #[test]
    fn cloud_project_merges_with_remote_computer_checkout() {
        let remote_space: zuse_protocol::Space = serde_json::from_value(serde_json::json!({
            "id": "space-remote",
            "deviceId": "server",
            "path": "/home/user/delulu",
            "createdAt": Utc::now(),
            "gitDetected": true,
            "repositoryId": "commit:abc123",
            "remoteRepository": "github.com/opcodehq/delulu",
        }))
        .unwrap();
        let unrelated_local: zuse_protocol::Space = serde_json::from_value(serde_json::json!({
            "id": "space-local",
            "deviceId": "laptop",
            "path": "/Users/user/delulu",
            "createdAt": Utc::now(),
            "gitDetected": false,
        }))
        .unwrap();
        let cloud_project = serde_json::json!({
            "projectId": "proj_delulu",
            "displayName": "opcodehq/delulu",
            "repositoryIdentity": "github.com/opcodehq/delulu",
        });
        let unmatched_cloud = serde_json::json!({
            "projectId": "proj_other",
            "displayName": "opcodehq/other",
            "repositoryIdentity": "github.com/opcodehq/other",
        });
        let catalog = vec![cloud_project, unmatched_cloud];
        let all_spaces = vec![unrelated_local.clone(), remote_space.clone()];

        let mut local_state = AppState::default();
        local_state.spaces.push(unrelated_local.clone());
        let mut remote_state = AppState::default();
        remote_state.spaces.push(remote_space.clone());

        let cloud_key = merged_project_key_with(
            &local_state,
            "cloud-project:proj_delulu",
            &catalog,
            &all_spaces,
        );
        let remote_group = zuse_protocol::view::project_key(&remote_space);
        let remote_key =
            merged_project_key_with(&remote_state, &remote_group, &catalog, &all_spaces);
        assert_eq!(cloud_key, "repo:github.com/opcodehq/delulu");
        assert_eq!(cloud_key, remote_key);

        // Unmatched cloud projects keep their cloud-project key.
        assert_eq!(
            merged_project_key_with(
                &local_state,
                "cloud-project:proj_other",
                &catalog,
                &all_spaces,
            ),
            "cloud-project:proj_other"
        );

        // Remote space still resolves its GitHub avatar even when absent from local AppState.
        assert_eq!(
            super::project_icon::github_avatar_url(&local_state, &remote_space).as_deref(),
            Some("https://github.com/opcodehq.png?size=80")
        );
    }

    fn settings_click(selector: &'static str, cx: &mut gpui::VisualTestContext) {
        settings_redraw(cx);
        let point = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("Missing {selector}"))
            .center();
        cx.simulate_click(point, gpui::Modifiers::default());
        settings_redraw(cx);
    }

    fn workspace_keys(root: &Entity<Shell>, cx: &mut gpui::VisualTestContext) -> Vec<String> {
        root.read_with(cx, |root, _| {
            root.computers
                .remote()
                .iter()
                .map(|workspace| workspace.key.clone())
                .collect()
        })
    }

    fn saved_computers_fixture(
        cx: &mut TestAppContext,
    ) -> (
        tempfile::TempDir,
        tokio::runtime::Runtime,
        EngineBootConfig,
        Entity<Shell>,
        gpui::VisualTestContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        cx.update(|cx| gpui_tokio::init_from_handle(cx, runtime.handle().clone()));
        init_app(dir.path(), cx);
        let boot = test_boot(dir.path());
        let authority = zuse_remote::authority::Authority::open(dir.path()).unwrap();
        let window = cx.add_window(|_, cx| {
            let state = cx.new(|_| AppState::new());
            let mut shell = Shell::new(state, boot.clone(), cx);
            seed_computer(&mut shell, "local", cx);
            shell
        });
        let mut cx = gpui::VisualTestContext::from_window(window.into(), cx);
        let cx_ref = &mut cx;
        let root = window.root(cx_ref).unwrap();
        settings_redraw(cx_ref);
        root.update(cx_ref, |root, cx| {
            for (name, device) in [("macbook", "MacBook"), ("server", "Server")] {
                let (_, invitation) = authority.create(name).unwrap();
                let target = crate::state::RemoteTarget::Paired(
                    zuse_remote::PairedTarget::new("http://127.0.0.1:1", invitation).unwrap(),
                );
                root.open_remote_workspace(target, cx);
                let state = root.computers.remote().last().unwrap().client.clone();
                state.update(cx, |state, cx| {
                    state.local_device_id = Some(name.into());
                    state.devices = vec![
                        serde_json::from_value(serde_json::json!({
                            "id": name, "name": device, "platform": "linux", "lastSeenAt": null
                        }))
                        .unwrap(),
                    ];
                    cx.notify();
                });
            }
            root.open_settings(SettingsSection::Devices, cx);
        });
        settings_redraw(cx_ref);
        assert_eq!(workspace_keys(&root, cx_ref).len(), 2);
        (dir, runtime, boot, root, cx)
    }

    fn seed_cloud_catalog(
        state: &Entity<AppState>,
        (account, organization, origin): (&str, Option<&str>, &str),
        archived: bool,
        cx: &mut App,
    ) {
        let owner = organization
            .map(|org| format!("organization:{org}"))
            .unwrap_or_else(|| account.to_owned());
        state.update(cx, |state, cx| {
            state.apply_cloud_account(serde_json::json!({"user":{"id":account},"orgId":organization}));
            state.set_test_engine(crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(std::sync::Arc::new(PendingCloud))));
            assert!(state.apply_cloud_sidebar_catalog(
                &serde_json::json!({"accountId":account,"organizationId":organization,"ownerId":owner,"apiOrigin":origin,"projects":[{"projectId":"cloud-project","displayName":"Cloud project","repositoryIdentity":"github.com/owner/cloud-project"}]}),
                &serde_json::json!({"accountId":account,"organizationId":organization,"apiOrigin":origin,"workspaces":[{"workspaceId":"task","projectId":"cloud-project","title":"Cloud task","initialSessionId":"session","state":if archived {"archived"} else {"ready"},"desiredState":if archived {"archived"} else {"ready"},"updatedAt":1}]}), cx,
            ));
            cx.notify();
        });
    }

    fn cloud_rows(
        root: &Entity<Shell>,
        chat: &str,
        cx: &mut gpui::VisualTestContext,
    ) -> Vec<String> {
        root.read_with(cx, |root, cx| {
            root.computer_navigation(cx)
                .iter()
                .filter(|row| row.row == chat)
                .map(|row| row.computer.clone())
                .collect()
        })
    }

    /// Cloud chats are this computer's: another desktop never lists them,
    /// whatever account or API it reports, and they list once from this
    /// computer whichever computer fed the shared catalog.
    #[gpui::test]
    fn cloud_rows_list_once_from_this_computer(cx: &mut TestAppContext) {
        let (_dir, runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let _entered = runtime.enter();
        cx.update(|window, cx| {
            window.replace_root(cx, |_, _| SidebarHost(root.clone(), false));
        });
        let remote = remote_state(&root, &workspace_keys(&root, &mut cx)[0], &mut cx);
        root.update(&mut cx, |root, cx| {
            let state = root.state.clone();
            seed_cloud_catalog(&state, ("owner", None, "https://cloud.test"), true, cx)
        });
        for scope in [
            ("other-owner", None, "https://cloud.test"),
            ("owner", Some("team"), "https://cloud.test"),
            ("owner", None, "https://other-cloud.test"),
        ] {
            cx.update(|_, cx| seed_cloud_catalog(&remote, scope, false, cx));
            settings_redraw(&mut cx);
            assert!(
                cloud_rows(&root, "cloud:task", &mut cx).is_empty(),
                "another desktop's cloud scope lists nothing: {scope:?}"
            );
        }
        // The other desktop feeding this computer's catalog lists it here.
        cx.update(|_, cx| {
            seed_cloud_catalog(&remote, ("owner", None, "https://cloud.test"), false, cx)
        });
        settings_redraw(&mut cx);
        assert_eq!(cloud_rows(&root, "cloud:task", &mut cx), ["local"]);
        // Signed out here, no other desktop lists them instead.
        root.update(&mut cx, |root, cx| {
            root.state.update(cx, |state, _| {
                state.apply_cloud_account(serde_json::json!({"user":null,"orgId":null}));
            });
        });
        settings_redraw(&mut cx);
        assert!(cloud_rows(&root, "cloud:task", &mut cx).is_empty());
    }

    /// The server's chat, opened in the one chat area. Returns the server's
    /// key and state.
    fn seed_server_chat(
        root: &Entity<Shell>,
        cx: &mut gpui::VisualTestContext,
    ) -> (String, Entity<AppState>) {
        let key = root.read_with(cx, |root, _| {
            root.computers
                .remote()
                .iter()
                .find(|remote| remote.label.contains("server") || remote.key == "server")
                .or_else(|| root.computers.remote().last())
                .unwrap()
                .key
                .clone()
        });
        let server = remote_state(root, &key, cx);
        server.update(cx, |state, cx| {
            state.spaces = vec![
                serde_json::from_value(serde_json::json!({
                    "id": "project", "deviceId": "server", "path": "/server/project",
                    "createdAt": Utc::now()
                }))
                .unwrap(),
            ];
            state.chats = vec![
                serde_json::from_value(serde_json::json!({
                    "id": "server-chat", "title": "Server thread", "spaceId": "project",
                    "deviceId": "server", "archived": false, "createdAt": Utc::now()
                }))
                .unwrap(),
            ];
            cx.notify();
        });
        open_on(root, &key, "server-chat", cx);
        (key, server)
    }

    fn set_prompt(
        composer: &Entity<crate::composer::Composer>,
        text: &str,
        cx: &mut gpui::VisualTestContext,
    ) {
        composer.update(cx, |composer, cx| {
            composer
                .input
                .update(cx, |input, cx| input.set_text(text, cx))
        });
        settings_redraw(cx);
    }

    fn removing_server_is_blocked(
        root: &Entity<Shell>,
        cx: &mut gpui::VisualTestContext,
    ) -> Vec<SharedString> {
        root.update(cx, |root, cx| {
            root.open_settings(SettingsSection::Devices, cx)
        });
        settings_click("saved-computer-remove-Server", cx);
        assert_eq!(workspace_keys(root, cx).len(), 2, "Server was removed");
        cx.update(|_, cx| crate::toast::messages(cx))
    }

    fn removing_server_succeeds(root: &Entity<Shell>, cx: &mut gpui::VisualTestContext) {
        root.update(cx, |root, cx| {
            root.open_settings(SettingsSection::Devices, cx)
        });
        settings_click("saved-computer-remove-Server", cx);
        assert_eq!(workspace_keys(root, cx).len(), 1);
    }

    #[gpui::test]
    fn a_draft_behind_a_question_blocks_removing_its_computer(cx: &mut TestAppContext) {
        let (_dir, _runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let cx = &mut cx;
        let (_, server) = seed_server_chat(&root, cx);
        let composer = root.read_with(cx, |root, cx| root.chat(cx).composer().clone());
        assert_eq!(composer.read_with(cx, |c, _| c.state_entity()), server);
        set_prompt(&composer, "Follow-up", cx);
        let question = |resolved: bool| zuse_doc::SessionMessageEntry {
            duration_ms: None,
            id: "question-message".into(),
            role: zuse_doc::MessageRole::Assistant,
            created_at: 0,
            device_id: "server".into(),
            status: None,
            continuation_of: None,
            parts: vec![zuse_doc::MessagePart::Input {
                id: "input".into(),
                request_id: "request".into(),
                resolved,
                questions: vec![zuse_protocol::UserInputQuestion {
                    approval_prompt: None,
                    approval: None,
                    id: "q".into(),
                    header: "Choose".into(),
                    question: "Continue?".into(),
                    options: vec!["Yes".into()],
                    multi_select: false,
                    prefill: None,
                    multiline: false,
                    takes_files: false,
                }],
                answers: Vec::new(),
            }],
        };
        let deliver = |entry, cx: &mut gpui::VisualTestContext| {
            server.update(cx, |state, cx| {
                state.transcript = vec![entry];
                cx.notify();
            });
            settings_redraw(cx);
        };
        deliver(question(false), cx);
        assert_eq!(prompt(&root, cx), "");
        let toasts = removing_server_is_blocked(&root, cx);
        assert!(
            toasts
                .iter()
                .any(|message| message.contains("\"Server thread\" has an unsent draft")),
            "{toasts:?}"
        );
        deliver(question(true), cx);
        assert_eq!(prompt(&root, cx), "Follow-up");
        set_prompt(&composer, "", cx);
        removing_server_succeeds(&root, cx);
        root.read_with(cx, |root, cx| {
            assert_eq!(
                root.front_key(cx),
                crate::computers::LOCAL,
                "its chat left with it"
            );
        });
    }

    #[gpui::test]
    fn parked_files_screenshots_and_notes_block_removing_their_computer(cx: &mut TestAppContext) {
        let (_dir, _runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let cx = &mut cx;
        let (_, server) = seed_server_chat(&root, cx);
        let composer = root.read_with(cx, |root, cx| root.chat(cx).composer().clone());
        root.update(cx, |root, cx| root.open_new_session(None, cx));
        settings_redraw(cx);
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(1, 1)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let image = gpui::Image::from_bytes(gpui::ImageFormat::Png, png.into_inner());
        let blocked_by_parked = |cx: &mut gpui::VisualTestContext| {
            composer.read_with(cx, |composer, cx| assert!(!composer.has_draft(cx)));
            removing_server_is_blocked(&root, cx);
        };

        composer.update(cx, |composer, _| {
            composer.drafts.insert_files(
                "server-chat",
                vec![crate::attachments::stage_clipboard_image(image)],
            );
        });
        blocked_by_parked(cx);
        composer.update(cx, |composer, _| {
            composer.drafts.retain_files("server-chat", |_| false)
        });

        composer.update(cx, |composer, _| {
            composer
                .drafts
                .insert_captures("server-chat", vec![crate::appshots::tests::shot()]);
        });
        blocked_by_parked(cx);
        composer.update(cx, |composer, _| {
            composer.drafts.remove_capture("server-chat", "shot-1")
        });

        let comment = crate::comments::ReviewComment::new(
            "src/lib.rs",
            crate::comments::CommentSide::New,
            1,
            "Tighten this",
        );
        let comment_id = comment.id.clone();
        server.update(cx, |state, _| {
            state.add_review_comment("server-chat", comment)
        });
        blocked_by_parked(cx);
        server.update(cx, |state, _| {
            state.remove_review_comment("server-chat", &comment_id)
        });

        server.update(cx, |state, _| {
            state.add_context_item(
                "server-chat",
                crate::context_items::ContextItem {
                    id: "note".into(),
                    source_key: "note".into(),
                    label: "Note".into(),
                    body: "Keep this in mind".into(),
                    browser_annotation: None,
                },
            )
        });
        blocked_by_parked(cx);
        server.update(cx, |state, _| {
            state.remove_context_item("server-chat", "note")
        });
        removing_server_succeeds(&root, cx);
    }

    #[gpui::test]
    fn sidebar_undo_restores_a_cleared_composer_draft(cx: &mut TestAppContext) {
        let (_dir, root, _server, cx) = composer_menu_fixture(cx);
        assert_eq!(prompt(&root, cx), "Carry this prompt");
        cx.simulate_keystrokes("escape");
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("escape").unwrap(),
        });
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert_eq!(prompt(&root, cx), "");
        root.read_with(cx, |root, _| assert!(root.sidebar_undo.is_some()));
        cx.simulate_keystrokes(&settings::platform_combo("mod-z"));
        cx.run_until_parked();
        assert_eq!(prompt(&root, cx), "Carry this prompt");
        root.update(cx, |root, cx| assert!(!root.undo_sidebar_change(cx)));
    }

    /// Under one heading per computer, a computer's own chats get no second
    /// heading naming its device.
    #[gpui::test]
    fn computer_groups_name_each_computer_once(cx: &mut TestAppContext) {
        let (_dir, _runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let _guard = _runtime.enter();
        let cx = &mut cx;
        let (key, _) = seed_server_chat(&root, cx);
        root.update(cx, |root, cx| {
            root.settings.sidebar_organization = SidebarOrganization::ByDevice;
            let on = root.row_computer(&key, cx).unwrap();
            let state = on.source.read(cx);
            let chat = state
                .chats
                .iter()
                .find(|chat| chat.id == "server-chat")
                .unwrap();
            assert_eq!(root.sidebar_group(state, chat), None);
            // A chat of another device keeps its device heading.
            let mut elsewhere = chat.clone();
            elsewhere.device_id = "studio".into();
            assert!(root.sidebar_group(state, &elsewhere).is_some());
        });
    }

    /// Settings open on the front chat's computer only while it is connected.
    #[gpui::test]
    fn settings_open_on_an_offline_front_computer_start_on_this_one(cx: &mut TestAppContext) {
        let (_dir, _runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let _guard = _runtime.enter();
        let cx = &mut cx;
        root.update(cx, |root, cx| {
            let key = root.computers.remote()[1].key.clone();
            assert!(root.front_computer(&key, cx));
            // The fixture's computers never connect.
            root.reset_settings_target(cx);
            assert_eq!(
                root.settings_target,
                super::super::settings_computers::SettingsTarget::This
            );
        });
    }

    #[gpui::test]
    fn sidebar_undo_never_restores_a_previous_account(cx: &mut TestAppContext) {
        let (_dir, _runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let _guard = _runtime.enter();
        let cx = &mut cx;
        let (key, server) = seed_server_chat(&root, cx);
        let held = hold_engine(&server, cx);
        root.update(cx, |root, cx| {
            let on = root.row_computer(&key, cx).unwrap();
            root.set_chat_archived(&on, "server-chat".into(), true, cx)
        });
        cx.run_until_parked();
        server.update(cx, |state, _| state.runtime_generation += 1);
        root.update(cx, |root, cx| {
            root.undo_sidebar_change(cx);
        });
        server.read_with(cx, |state, _| {
            assert!(state.chat_is_archived("server-chat"))
        });
        drop(held);
        _runtime.block_on(tokio::time::sleep(Duration::from_millis(20)));
        cx.run_until_parked();
    }

    /// Give a computer's state an engine that records every request.
    fn hold_engine(
        state: &Entity<AppState>,
        cx: &mut gpui::VisualTestContext,
    ) -> (
        tokio::sync::mpsc::Receiver<String>,
        tokio::sync::mpsc::Sender<String>,
    ) {
        let (send, requests) = tokio::sync::mpsc::channel(256);
        let (reply, receive) = tokio::sync::mpsc::channel(256);
        let engine =
            crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(send, receive));
        state.update(cx, |state, cx| {
            state.set_test_engine(engine);
            state.connection = ConnectionStatus::Ready;
            state.workspace_scope = Some(WorkspaceScope::Local);
            cx.notify();
        });
        (requests, reply)
    }

    /// [`hold_engine`] for this computer, whose own runtime upkeep the test
    /// leaves out.
    fn hold_root_engine(
        root: &Entity<Shell>,
        cx: &mut gpui::VisualTestContext,
    ) -> (
        tokio::sync::mpsc::Receiver<String>,
        tokio::sync::mpsc::Sender<String>,
    ) {
        let state = root.update(cx, |root, cx| {
            root._state_observation = cx.observe(&root.state, |_, _, _| {});
            root.state.clone()
        });
        hold_engine(&state, cx)
    }

    struct PendingCloud;
    #[async_trait::async_trait]
    impl zuse_rpc::RpcService for PendingCloud {
        async fn handle(
            &self,
            _method: &str,
            _params: serde_json::Value,
        ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
            Ok(zuse_rpc::RpcReply::Stream(Box::pin(
                futures::stream::pending(),
            )))
        }
    }

    fn drain(requests: &mut tokio::sync::mpsc::Receiver<String>) -> Vec<serde_json::Value> {
        std::iter::from_fn(|| requests.try_recv().ok())
            .filter_map(|frame| serde_json::from_str(&frame).ok())
            .collect()
    }

    /// Run until settled, answering every `Mutate` (a new chat's
    /// `createChat` waits on it), and return every request sent.
    fn settle_answering(
        requests: &mut tokio::sync::mpsc::Receiver<String>,
        reply: &tokio::sync::mpsc::Sender<String>,
        runtime: &tokio::runtime::Runtime,
        cx: &mut gpui::VisualTestContext,
    ) -> Vec<serde_json::Value> {
        let mut all = Vec::new();
        for _ in 0..8 {
            runtime.block_on(tokio::time::sleep(Duration::from_millis(5)));
            settings_redraw(cx);
            let frames = drain(requests);
            for frame in &frames {
                if frame["method"] == "Mutate" {
                    let _ = reply
                        .try_send(serde_json::json!({"id": frame["id"], "ok": null}).to_string());
                }
            }
            all.extend(frames);
        }
        all
    }

    fn mentions(frames: &[serde_json::Value], text: &str) -> bool {
        frames.iter().any(|frame| frame.to_string().contains(text))
    }

    #[gpui::test]
    fn experimental_interns_gate_remote_routes_and_keep_saved_chats(cx: &mut TestAppContext) {
        let (_dir, root, server, cx) = composer_menu_fixture(cx);
        let chat = "intern-worker-staging";
        server.update(cx, |state, cx| {
            state.chats[0].id = chat.into();
            cx.notify();
        });
        open_on(&root, "server", chat, cx);
        assert_ne!(front(&root, cx), Some(ChatRef::new("server", chat)));
        root.update(cx, |root, cx| {
            root.open_new_intern(cx);
            assert_ne!(root.route, Route::Intern);
        });
        for enabled in [true, false] {
            root.update(cx, |root, cx| {
                root.open_settings(SettingsSection::Experimental, cx)
            });
            settings_click("experimental-interns-toggle", cx);
            root.update(cx, |root, cx| {
                assert_eq!(root.state.read(cx).interns_enabled(cx), enabled);
                root.close_settings(cx);
            });
            settings_redraw(cx);
            if enabled {
                open_on(&root, "server", chat, cx);
                assert_eq!(front(&root, cx), Some(ChatRef::new("server", chat)));
            } else {
                assert_ne!(front(&root, cx), Some(ChatRef::new("server", chat)));
                server.read_with(cx, |state, _| assert_eq!(state.chats[0].id, chat));
            }
        }
    }

    /// An Intern row the root draws for another computer opens its chat on
    /// that computer, never on this computer.
    #[gpui::test]
    fn intern_rows_act_on_their_own_computer(cx: &mut TestAppContext) {
        let (_dir, root, server, cx) = composer_menu_fixture(cx);
        root.update(cx, |root, cx| {
            root.open_intern_chat_on("server", "server-chat".into(), cx);
        });
        settings_redraw(cx);
        assert_eq!(
            front(&root, cx),
            Some(ChatRef::new("server", "server-chat"))
        );
        server.read_with(cx, |state, _| {
            assert_eq!(state.selected_chat.as_deref(), Some("server-chat"))
        });
        root.read_with(cx, |root, cx| {
            assert!(root.state.read(cx).selected_chat.is_none());
            assert_eq!(root.intern_state(cx), server);
        });
    }

    /// Row actions (open, rename, pin, archive) and a side panel on another
    /// computer's chat reach that computer's engine, never this computer's.
    #[gpui::test]
    fn row_and_panel_actions_reach_the_rows_own_computer(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        cx.update(gpui_tokio::init);
        let (_dir, root, server, cx) = composer_menu_fixture(cx);
        let (mut on_server, _server_replies) = hold_engine(&server, cx);
        let (mut on_root, _root_replies) = hold_root_engine(&root, cx);
        settings_redraw(cx);
        drain(&mut on_server);
        drain(&mut on_root);

        open_on(&root, "server", "server-chat", cx);
        assert_eq!(selections(&root, cx), ["server"]);

        // Rename, pin and archive, as the root's row and menu send them.
        server.update(cx, |state, _| state.sidebar_preferences.synced = true);
        root.update(cx, |root, cx| {
            let on = root.row_computer("server", cx).expect("the server's rows");
            assert!(!on.is_local());
            root.mutate(
                &on,
                serde_json::json!({"op": "renameChat", "chatId": "server-chat", "title": "Renamed"}),
                cx,
            );
            root.set_chat_pinned(&on, "server-chat".into(), true, cx);
            root.archive_chat(&on, "server-chat".into(), cx);
        });
        settings_redraw(cx);
        let sent = drain(&mut on_server);
        let ops: Vec<_> = sent
            .iter()
            .filter_map(|frame| frame["params"]["op"].as_str())
            .collect();
        assert!(ops.contains(&"renameChat"), "{sent:?}");
        assert!(ops.contains(&"setChatArchived"), "{sent:?}");
        assert!(mentions(&sent, "server-chat"));
        assert!(
            !mentions(&drain(&mut on_root), "server-chat"),
            "nothing about the other computer's chat reaches this computer"
        );
        root.read_with(cx, |root, cx| {
            let on = root.row_computer("server", cx).unwrap();
            let profile = root.active_sidebar_pin_profile_key(&on, cx).unwrap();
            assert_eq!(profile, "local:computer:server");
            assert!(
                root.raw_sidebar_pins(&on, cx)
                    .contains(&"server-chat".to_owned())
            );
            assert!(
                !root
                    .raw_sidebar_pins(&root.own_rows(), cx)
                    .contains(&"server-chat".to_owned())
            );
        });

        // A side panel on that chat reads through its computer too.
        open_on(&root, "server", "server-chat", cx);
        cx.update(|window, cx| root.update(cx, |root, cx| root.toggle_files_panel(window, cx)));
        settings_redraw(cx);
        let _ = drain(&mut on_server);
        assert!(!mentions(&drain(&mut on_root), "server-chat"));
    }

    /// Panels belong to the chat in front, in the one chat area: each chat
    /// (on whichever computer) keeps its own as the front moves between
    /// computers.
    #[gpui::test]
    fn each_chats_panels_stay_with_it_across_computers(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        cx.update(gpui_tokio::init);
        let (_dir, root, server, cx) = composer_menu_fixture(cx);
        let (_on_server, _server_replies) = hold_engine(&server, cx);
        open_on(&root, "local", "local-chat", cx);
        let shown = |cx: &mut gpui::VisualTestContext| {
            root.read_with(cx, |root, cx| root.files_tab_shown(cx))
        };
        let local_before = shown(cx);
        open_on(&root, "server", "server-chat", cx);
        cx.update(|window, cx| root.update(cx, |root, cx| root.toggle_files_panel(window, cx)));
        settings_redraw(cx);
        assert!(shown(cx));
        open_on(&root, "local", "local-chat", cx);
        assert_eq!(shown(cx), local_before);
        open_on(&root, "server", "server-chat", cx);
        assert!(shown(cx), "the server chat's panel is as it was");
        assert_eq!(selections(&root, cx), ["server"]);
    }

    /// A message written in another computer's chat is sent to that
    /// computer's engine, never this computer's.
    #[gpui::test]
    fn a_send_in_another_computers_chat_goes_to_that_computers_engine(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        cx.update(gpui_tokio::init);
        let (_dir, root, server, cx) = composer_menu_fixture(cx);
        let (mut on_server, _server_replies) = hold_engine(&server, cx);
        let (mut on_root, _root_replies) = hold_root_engine(&root, cx);
        open_on(&root, "server", "server-chat", cx);
        server.update(cx, |state, cx| {
            state.confirm_configuration_for_test();
            cx.notify();
        });
        settings_redraw(cx);
        drain(&mut on_server);
        drain(&mut on_root);
        let composer = root.read_with(cx, |root, cx| root.chat(cx).composer().clone());
        assert_eq!(composer.read_with(cx, |c, _| c.state_entity()), server);
        set_prompt(&composer, "relay this to the server", cx);
        composer.update(cx, |composer, cx| composer.submit_for_test(cx));
        settings_redraw(cx);
        let sent = drain(&mut on_server);
        assert!(mentions(&sent, "relay this to the server"), "{sent:?}");
        assert!(mentions(&sent, "server-chat"), "{sent:?}");
        assert!(
            !mentions(&drain(&mut on_root), "relay this to the server"),
            "this computer's engine never sees it"
        );
    }

    /// Another computer offline: its chat's transcript stays readable, Send
    /// holds the message, and it goes to that computer once it is back.
    #[gpui::test]
    fn a_held_send_in_an_offline_computers_chat_sends_when_it_is_back(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        cx.update(gpui_tokio::init);
        let (_dir, root, server, cx) = composer_menu_fixture(cx);
        let (mut on_server, _server_replies) = hold_engine(&server, cx);
        let (mut on_root, _root_replies) = hold_root_engine(&root, cx);
        open_on(&root, "server", "server-chat", cx);
        server.update(cx, |state, cx| {
            state.show_cached_transcript(vec![zuse_doc::SessionMessageEntry {
                duration_ms: None,
                id: "cached".into(),
                role: zuse_doc::MessageRole::Assistant,
                created_at: 0,
                device_id: "server".into(),
                status: None,
                continuation_of: None,
                parts: vec![zuse_doc::MessagePart::Text {
                    id: "t".into(),
                    text: "What it last said".into(),
                }],
            }]);
            state.reset_configuration_transport();
            state.remote_reconnecting = true;
            cx.notify();
        });
        settings_redraw(cx);
        drain(&mut on_server);
        let composer = root.read_with(cx, |root, cx| root.chat(cx).composer().clone());
        set_prompt(&composer, "send when you are back", cx);
        composer.update(cx, |composer, cx| composer.submit_for_test(cx));
        settings_redraw(cx);
        composer.read_with(cx, |composer, cx| {
            assert_eq!(
                composer
                    .pending_held_send(cx)
                    .as_ref()
                    .map(|held| held.text.as_str()),
                Some("send when you are back")
            );
        });
        server.read_with(cx, |state, _| {
            assert!(!state.transcript.is_empty(), "the cached transcript stays")
        });
        assert!(!mentions(&drain(&mut on_server), "send when you are back"));

        server.update(cx, |state, cx| {
            state.remote_reconnecting = false;
            state.confirm_configuration_for_test();
            cx.notify();
        });
        settings_redraw(cx);
        assert!(mentions(&drain(&mut on_server), "send when you are back"));
        assert!(!mentions(&drain(&mut on_root), "send when you are back"));
    }

    /// [`hold_engine`] whose engine and devices report `capabilities`.
    fn hold_engine_with(
        state: &Entity<AppState>,
        capabilities: &[&str],
        cx: &mut gpui::VisualTestContext,
    ) -> (
        tokio::sync::mpsc::Receiver<String>,
        tokio::sync::mpsc::Sender<String>,
    ) {
        let (send, requests) = tokio::sync::mpsc::channel(256);
        let (reply, receive) = tokio::sync::mpsc::channel(256);
        let engine =
            crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(send, receive))
                .with_test_capabilities(capabilities);
        state.update(cx, |state, cx| {
            state.set_test_engine(engine);
            state.connection = ConnectionStatus::Ready;
            state.workspace_scope = Some(WorkspaceScope::Local);
            for device in &mut state.devices {
                device.capabilities = capabilities.iter().map(|c| (*c).to_owned()).collect();
            }
            cx.notify();
        });
        (requests, reply)
    }

    /// The palette asks every connected computer what was said there and lists
    /// the answers together. An offline, older or slow computer is left out.
    #[gpui::test]
    fn message_search_covers_the_connected_computers(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        cx.update(gpui_tokio::init);
        let (_dir, root, server, cx) = composer_menu_fixture(cx);
        let macbook = remote_state(&root, "macbook", cx);
        let (mut on_local, local_replies) = hold_root_engine(&root, cx);
        let (mut on_server, server_replies) = hold_engine(&server, cx);
        let (mut on_macbook, _unanswered) = hold_engine(&macbook, cx);
        let settle = |cx: &mut gpui::VisualTestContext| {
            for _ in 0..4 {
                runtime.block_on(tokio::time::sleep(Duration::from_millis(5)));
                settings_redraw(cx);
            }
        };
        let asked = |requests: &mut tokio::sync::mpsc::Receiver<String>| -> Vec<_> {
            drain(requests)
                .into_iter()
                .filter(|frame| frame["method"] == "SearchMessages")
                .map(|frame| frame["id"].clone())
                .collect()
        };
        let hits = |id: &serde_json::Value, chat: &str| {
            serde_json::json!({"id": id, "ok": {"indexing": false, "hits": [{
                "chatId": chat, "messageId": "m", "partId": "p", "author": "agent",
                "at": Utc::now(), "snippet": "the backoff", "ranges": [[4, 11]],
                "find": "backoff",
            }]}})
            .to_string()
        };
        let found = |cx: &mut gpui::VisualTestContext| {
            root.read_with(cx, |root, cx| root.palette_messages(cx))
        };

        // The MacBook is offline and the server too old to search.
        macbook.update(cx, |state, _| state.remote_reconnecting = true);
        cx.update(|window, cx| {
            root.update(cx, |root, cx| root.toggle_command_palette(window, cx));
        });
        settle(cx);
        cx.simulate_input("backof");
        cx.executor().advance_clock(Duration::from_millis(80));
        settle(cx);
        let [here]: [_; 1] = asked(&mut on_local).try_into().unwrap();
        let [there]: [_; 1] = asked(&mut on_server).try_into().unwrap();
        assert!(asked(&mut on_macbook).is_empty(), "offline is not asked");
        local_replies.try_send(hits(&here, "local-chat")).unwrap();
        server_replies
            .try_send(
                serde_json::json!({"id": there, "err": "unknown method: SearchMessages"})
                    .to_string(),
            )
            .unwrap();
        settle(cx);
        assert_eq!(found(cx), [ChatRef::new("local", "local-chat")]);

        // The MacBook is back but does not answer in time.
        macbook.update(cx, |state, _| state.remote_reconnecting = false);
        cx.simulate_input("f");
        cx.executor().advance_clock(Duration::from_millis(80));
        settle(cx);
        let [here]: [_; 1] = asked(&mut on_local).try_into().unwrap();
        let [there]: [_; 1] = asked(&mut on_server).try_into().unwrap();
        assert_eq!(asked(&mut on_macbook).len(), 1);
        local_replies.try_send(hits(&here, "local-chat")).unwrap();
        server_replies
            .try_send(hits(&there, "server-chat"))
            .unwrap();
        settle(cx);
        assert_eq!(found(cx).len(), 1, "one change, once all have answered");
        cx.executor().advance_clock(Duration::from_millis(600));
        settle(cx);
        let mut both = found(cx);
        both.sort_by_key(|chat| chat.computer.clone());
        assert_eq!(
            both,
            [
                ChatRef::new("local", "local-chat"),
                ChatRef::new("server", "server-chat"),
            ]
        );

        // This computer's engine fails: the server's answer stays.
        cx.simulate_keystrokes("backspace");
        cx.executor().advance_clock(Duration::from_millis(80));
        settle(cx);
        let [here]: [_; 1] = asked(&mut on_local).try_into().unwrap();
        let [there]: [_; 1] = asked(&mut on_server).try_into().unwrap();
        local_replies
            .try_send(serde_json::json!({"id": here, "err": "disk error"}).to_string())
            .unwrap();
        server_replies
            .try_send(hits(&there, "server-chat"))
            .unwrap();
        settle(cx);
        cx.executor().advance_clock(Duration::from_millis(600));
        settle(cx);
        assert_eq!(found(cx), [ChatRef::new("server", "server-chat")]);

        // Choosing the server's opens it there.
        if found(cx)[0].computer == "local" {
            cx.simulate_keystrokes("down");
        }
        cx.simulate_keystrokes("enter");
        settle(cx);
        assert_eq!(
            front(&root, cx),
            Some(ChatRef::new("server", "server-chat"))
        );
    }

    /// Enter right after typing opens what was typed: not a row left from the
    /// text before, and not nothing while the list is still empty.
    #[gpui::test]
    fn an_early_enter_waits_for_the_messages(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        cx.update(gpui_tokio::init);
        let (_dir, root, server, cx) = composer_menu_fixture(cx);
        let macbook = remote_state(&root, "macbook", cx);
        macbook.update(cx, |state, _| state.remote_reconnecting = true);
        let (mut on_local, local_replies) = hold_root_engine(&root, cx);
        let (mut on_server, server_replies) = hold_engine(&server, cx);
        let settle = |cx: &mut gpui::VisualTestContext| {
            for _ in 0..4 {
                runtime.block_on(tokio::time::sleep(Duration::from_millis(5)));
                settings_redraw(cx);
            }
        };
        let answer = |requests: &mut tokio::sync::mpsc::Receiver<String>,
                      replies: &tokio::sync::mpsc::Sender<String>,
                      chat: Option<&str>| {
            let asked = drain(requests)
                .into_iter()
                .rfind(|frame| frame["method"] == "SearchMessages")
                .expect("a search");
            let hits: Vec<_> = chat
                .map(|chat| {
                    serde_json::json!({
                        "chatId": chat, "messageId": "m", "partId": "p", "author": "agent",
                        "at": Utc::now(), "snippet": "the backoff", "ranges": [],
                        "find": "backoff",
                    })
                })
                .into_iter()
                .collect();
            let ok = serde_json::json!({"indexing": false, "hits": hits});
            replies
                .try_send(serde_json::json!({"id": asked["id"], "ok": ok}).to_string())
                .unwrap();
        };
        let mut found = |local, there, cx: &mut gpui::VisualTestContext| {
            cx.executor().advance_clock(Duration::from_millis(80));
            settle(cx);
            answer(&mut on_local, &local_replies, local);
            answer(&mut on_server, &server_replies, there);
            settle(cx);
        };
        let toggle = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                root.update(cx, |root, cx| root.toggle_command_palette(window, cx));
            });
            settle(cx);
        };
        let open = |cx: &mut gpui::VisualTestContext| {
            root.read_with(cx, |root, _| root.command_palette.is_some())
        };

        // A row from the text before is highlighted.
        toggle(cx);
        cx.simulate_input("backof");
        found(Some("local-chat"), None, cx);
        cx.simulate_input("f");
        cx.simulate_keystrokes("enter");
        settle(cx);
        assert!(open(cx), "not the old row");
        found(None, Some("server-chat"), cx);
        assert!(!open(cx));
        assert_eq!(
            front(&root, cx),
            Some(ChatRef::new("server", "server-chat"))
        );

        // Nothing is listed yet.
        toggle(cx);
        cx.simulate_input("backoff");
        cx.simulate_keystrokes("enter");
        found(Some("local-chat"), None, cx);
        assert!(!open(cx));
        assert_eq!(front(&root, cx), Some(ChatRef::new("local", "local-chat")));

        // Typing on takes the key press back.
        toggle(cx);
        cx.simulate_input("backof");
        cx.simulate_keystrokes("enter");
        cx.simulate_input("f");
        found(None, Some("server-chat"), cx);
        assert!(open(cx));
        assert_eq!(front(&root, cx), Some(ChatRef::new("local", "local-chat")));
    }

    fn remote_source(
        root: &Entity<Shell>,
        key: &str,
        cx: &mut gpui::VisualTestContext,
    ) -> Entity<crate::computers::RemoteComputerSource> {
        root.read_with(cx, |root, _| root.computers.remote_source(key).unwrap())
    }

    /// Another computer is read through its source, never through a window
    /// state of its own: its rows, the chat in front and the registry name
    /// its `RemoteComputerSource`, the chat it streams is chosen by
    /// `ChatRef`, and leaving it stops the stream. The window's own state is
    /// this computer's and never changes.
    #[gpui::test]
    fn another_computer_is_read_through_its_source_not_a_window_state(cx: &mut TestAppContext) {
        let (_dir, root, _server, cx) = composer_menu_fixture(cx);
        let local = root.read_with(cx, |root, _| root.state.clone());
        let source = remote_source(&root, "server", cx);
        root.read_with(cx, |root, cx| {
            for listed in root.computers.sources() {
                match &listed.data {
                    crate::computers::ChatSource::Local(state) => {
                        assert_eq!(listed.key, crate::computers::LOCAL);
                        assert_eq!(*state, local);
                    }
                    crate::computers::ChatSource::Remote(remote) => {
                        assert_eq!(remote.read(cx).key(), listed.key);
                    }
                }
            }
            let on = root.row_computer("server", cx).unwrap();
            assert_eq!(
                on.source,
                crate::computers::ChatSource::Remote(source.clone())
            );
            assert!(on.source.remote().is_some());
            assert!(root.own_rows().source.remote().is_none());
        });

        open_on(&root, "server", "server-chat", cx);
        root.read_with(cx, |root, cx| {
            assert_eq!(
                root.front_source(cx),
                crate::computers::ChatSource::Remote(source.clone())
            );
            assert_eq!(
                source.read(cx).open_chat(),
                Some(ChatRef::new("server", "server-chat"))
            );
            assert_eq!(root.state, local, "the window's state never changes");
        });

        // A chat of another computer is never opened through this one.
        cx.update(|_, cx| {
            source.update(cx, |source, cx| {
                source.open(Some(&ChatRef::new("macbook", "macbook-chat")), cx)
            })
        });
        assert_eq!(
            source.read_with(cx, |source, _| source.open_chat()),
            Some(ChatRef::new("server", "server-chat"))
        );

        open_on(&root, "local", "local-chat", cx);
        assert_eq!(source.read_with(cx, |source, _| source.open_chat()), None);
        assert_eq!(selections(&root, cx), ["local"]);
    }

    /// A message held for an offline computer's chat goes once that
    /// computer is back, though the user has left the chat for another
    /// one: its source sends it to the chat's queue, and the chat's draft
    /// goes with it.
    #[gpui::test]
    fn a_held_send_goes_out_on_reconnect_while_another_chat_is_open(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        cx.update(gpui_tokio::init);
        let (_dir, root, server, cx) = composer_menu_fixture(cx);
        let (mut on_server, server_replies) = hold_engine_with(
            &server,
            &[zuse_protocol::capabilities::MESSAGE_QUEUE_V1],
            cx,
        );
        let (mut on_root, _root_replies) = hold_root_engine(&root, cx);
        let source = remote_source(&root, "server", cx);
        open_on(&root, "server", "server-chat", cx);
        server.update(cx, |state, cx| {
            state.reset_configuration_transport();
            state.remote_reconnecting = true;
            cx.notify();
        });
        settings_redraw(cx);
        let composer = root.read_with(cx, |root, cx| root.chat(cx).composer().clone());
        set_prompt(&composer, "send this once you are back", cx);
        composer.update(cx, |composer, cx| composer.submit_for_test(cx));
        settings_redraw(cx);
        assert_eq!(
            source.read_with(cx, |source, _| source
                .held("server-chat")
                .map(|held| held.text.clone())),
            Some("send this once you are back".to_owned()),
            "held per ChatRef by the computer's source"
        );

        // The user moves on to this computer's chat.
        open_on(&root, "local", "local-chat", cx);
        assert_eq!(
            front(&root, cx),
            Some(ChatRef::new(crate::computers::LOCAL, "local-chat"))
        );
        drain(&mut on_server);
        assert!(source.read_with(cx, |source, _| source.held("server-chat").is_some()));

        // It comes back while another chat is open.
        server.update(cx, |state, cx| {
            state.remote_reconnecting = false;
            cx.notify();
        });
        settings_redraw(cx);
        let sent = drain(&mut on_server);
        let queued = sent
            .iter()
            .find(|frame| frame["method"] == zuse_protocol::methods::QUEUE_MESSAGE)
            .unwrap_or_else(|| panic!("{sent:?}"));
        assert_eq!(queued["params"]["chatId"], "server-chat");
        assert_eq!(queued["params"]["text"], "send this once you are back");
        assert!(!mentions(
            &drain(&mut on_root),
            "send this once you are back"
        ));
        assert_eq!(
            front(&root, cx),
            Some(ChatRef::new(crate::computers::LOCAL, "local-chat")),
            "the chat in front stays"
        );

        server_replies
            .try_send(serde_json::json!({"id": queued["id"], "ok": {"id": "queued"}}).to_string())
            .unwrap();
        for _ in 0..4 {
            runtime.block_on(tokio::time::sleep(Duration::from_millis(5)));
            settings_redraw(cx);
        }
        assert!(source.read_with(cx, |source, _| source.held("server-chat").is_none()));
        let remote_composer = root.read_with(cx, |root, cx| {
            root.chat_surface.read(cx).chat.remote["server"]
                .views
                .composer
                .clone()
        });
        assert_eq!(
            remote_composer.read_with(cx, |composer, _| composer
                .saved_draft_text("server-chat")
                .to_owned()),
            "",
            "the sent message is no longer a draft"
        );
    }

    /// The `+` of a thread tab inside another computer's chat creates the
    /// conversation on that computer, and the answer lands in that
    /// computer's chats even after another computer's chat came in front.
    #[gpui::test]
    fn a_thread_tab_inside_another_computers_chat_addresses_that_computer(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        cx.update(gpui_tokio::init);
        let (_dir, root, server, cx) = composer_menu_fixture(cx);
        let (mut on_server, server_replies) = hold_engine(&server, cx);
        let (mut on_root, _root_replies) = hold_root_engine(&root, cx);
        open_on(&root, "server", "server-chat", cx);
        drain(&mut on_server);
        drain(&mut on_root);
        cx.update(|_, cx| {
            root.update(cx, |root, cx| {
                root.with_chat(cx, |chat, cx| chat.add_thread_conversation(cx))
            })
        });
        settings_redraw(cx);
        let sent = drain(&mut on_server);
        let create = sent
            .iter()
            .find(|frame| frame["method"] == zuse_protocol::methods::CREATE_THREAD_SESSION)
            .unwrap_or_else(|| panic!("{sent:?}"))
            .clone();
        assert_eq!(create["params"]["threadId"], "server-chat");
        assert!(
            !drain(&mut on_root)
                .iter()
                .any(|frame| frame["method"] == zuse_protocol::methods::CREATE_THREAD_SESSION),
            "this computer's engine never creates it"
        );

        // Another computer's chat comes in front before the answer.
        open_on(&root, "local", "local-chat", cx);
        let created = serde_json::json!({
            "id": "server-tab", "title": null, "spaceId": "project",
            "deviceId": "server", "threadId": "server-chat", "archived": false,
            "createdAt": Utc::now(),
        });
        server_replies
            .try_send(serde_json::json!({"id": create["id"], "ok": created}).to_string())
            .unwrap();
        for _ in 0..4 {
            runtime.block_on(tokio::time::sleep(Duration::from_millis(5)));
            settings_redraw(cx);
        }
        assert!(
            server.read_with(cx, |state, _| state.created_chat("server-tab").is_some()
                || state.chats.iter().any(|chat| chat.id == "server-tab")),
            "the new conversation joins the server's chats"
        );
        let local = root.read_with(cx, |root, _| root.state.clone());
        assert!(
            local.read_with(cx, |state, _| state.created_chat("server-tab").is_none()
                && !state.chats.iter().any(|chat| chat.id == "server-tab"))
        );
        assert_eq!(
            front(&root, cx),
            Some(ChatRef::new(crate::computers::LOCAL, "local-chat")),
            "it does not pull its computer back in front"
        );
    }

    /// A new chat on this computer, with another computer registered,
    /// starts on this computer's engine.
    #[gpui::test]
    fn a_new_local_chat_with_another_computer_registered_starts_here(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        cx.update(gpui_tokio::init);
        let (_dir, root, server, cx) = composer_menu_fixture(cx);
        let (mut on_server, _server_replies) = hold_engine(&server, cx);
        let (mut on_root, root_replies) = hold_root_engine(&root, cx);
        // A chat on the other computer was in front before; New thread
        // starts here all the same.
        open_on(&root, "server", "server-chat", cx);
        cx.update(|_, cx| {
            root.update(cx, |root, cx| {
                root.open_new_session(Some("project".into()), cx);
                assert_eq!(root.front_key(cx), crate::computers::LOCAL);
            })
        });
        settings_redraw(cx);
        drain(&mut on_server);
        drain(&mut on_root);
        let composer = root.read_with(cx, |root, cx| root.chat(cx).composer().clone());
        let local = root.read_with(cx, |root, _| root.state.clone());
        assert_eq!(composer.read_with(cx, |c, _| c.state_entity()), local);
        assert_eq!(
            local.read_with(cx, |state, _| state.effective_device_id()),
            Some("local".into())
        );
        local.update(cx, |state, cx| {
            state.confirm_configuration_for_test();
            cx.notify();
        });
        set_prompt(&composer, "start here please", cx);
        composer.update(cx, |composer, cx| composer.submit_for_test(cx));
        let sent = settle_answering(&mut on_root, &root_replies, &runtime, cx);
        assert!(
            sent.iter()
                .any(|frame| frame["params"]["op"] == "createChat"),
            "{sent:?}"
        );
        assert!(mentions(&sent, "start here please"), "{sent:?}");
        assert!(!mentions(&drain(&mut on_server), "start here please"));
    }

    #[gpui::test]
    fn missing_checkout_follows_the_canvas_and_setup_uses_its_engine(cx: &mut TestAppContext) {
        let (_dir, root, server, cx) = composer_menu_fixture(cx);
        let local = root.read_with(cx, |shell, _| shell.state.clone());
        let url = "https://git.example.test:8443/Acme/API.git";
        let repo =
            crate::state::MissingRepository::new("git.example.test/acme/api", Some(url)).unwrap();
        assert_eq!(repo.clone_url, url);
        local.update(cx, |state, cx| {
            state.select_space(None, cx);
            state.missing_repository = Some(repo.clone());
        });
        let picker = root.read_with(cx, |shell, cx| {
            shell.chat(cx).composer().read(cx).pickers().clone()
        });
        picker.update(cx, |picker, cx| {
            let target = picker.computer_project(cx);
            cx.emit(crate::pickers::ComputerPicked("server".into(), target));
        });
        cx.run_until_parked();
        root.update(cx, |shell, cx| {
            assert_eq!(server.read(cx).missing_repository.as_ref(), Some(&repo));
            assert!(server.read(cx).project_blocks_execution());
            shell.clone_missing_project(cx);
            assert!(shell.project_setup.is_some());
            assert_eq!(shell.project_owner(), &server);
            shell.close_add_space(cx);
            shell.land_in_owned_space(&shell.state.clone(), "empty".into(), cx);
            assert_eq!(shell.chat_surface.read(cx).computer_key(), "local");
            assert_eq!(local.read(cx).selected_space.as_deref(), Some("empty"));
            assert!(server.read(cx).selected_space.is_none());
        });
        server.update(cx, |state, _| {
            state.spaces[0].remote_repository = Some("git.example.test/Acme/API".into());
            state.spaces[0].git_detected = true;
        });
        root.update(cx, |shell, cx| {
            let from = shell.chat(cx).composer().clone();
            shell.open_computer_canvas(
                "server".into(),
                crate::pickers::ComputerProject::Repository(repo),
                from,
                cx,
            );
            assert_eq!(server.read(cx).selected_space.as_deref(), Some("project"));
            assert!(!server.read(cx).project_blocks_execution());
        });
    }

    #[gpui::test]
    fn selecting_an_offline_computer_leaves_the_new_chat_canvas_idle(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        cx.update(|cx| {
            gpui_tokio::init_from_handle(cx, runtime.handle().clone());
            cx.set_reduce_motion(true);
        });
        let (dir, root, server, cx) = composer_menu_fixture(cx);
        let (mut requests, _unanswered) = hold_engine(&server, cx);
        let local = root.read_with(cx, |root, _| root.state.clone());
        for state in [&local, &server] {
            state.update(cx, |state, cx| {
                state.spaces[0].git_detected = true;
                state.spaces[0].remote_repository = Some("github.com/example/project".into());
                cx.notify();
            });
        }
        // An existing remote picker can remember an older choice from
        // before the local picker explicitly switches this project to it.
        let space = server.read_with(cx, |state, _| state.spaces[0].clone());
        let project = shared_project_key(&space);
        crate::settings::composer::ComposerDefaults {
            computer_by_project: [(project.clone(), "local".into())].into(),
            ..Default::default()
        }
        .save(dir.path())
        .unwrap();
        server.update(cx, |state, _| state.data_dir = Some(dir.path().into()));
        let _reroute = cx.update(|_, cx| {
            let pickers = root.update(cx, |root, cx| {
                assert!(root.front_computer("server", cx));
                let pickers = root.chat(cx).composer().read(cx).pickers().clone();
                assert_eq!(
                    pickers.read(cx).last_computer_for(&space).as_deref(),
                    Some("local")
                );
                assert!(root.front_computer("local", cx));
                pickers
            });
            cx.subscribe(&pickers, |_, _: &crate::pickers::ComputerPicked, _| {
                panic!("applying an explicit destination emitted another computer pick");
            })
        });
        root.update(cx, |root, cx| {
            root.open_new_session(Some("project".into()), cx)
        });
        server.update(cx, |state, cx| {
            state.connection = ConnectionStatus::Failed("offline".into());
            state.remote_reconnecting = true;
            cx.notify();
        });
        let composer = root.read_with(cx, |root, cx| root.chat(cx).composer().clone());
        set_prompt(&composer, "Carry this prompt", cx);
        settings_redraw(cx);

        let picker = cx.debug_bounds("picker-device").expect("Run on picker");
        cx.simulate_click(picker.center(), gpui::Modifiers::default());
        settings_redraw(cx);
        // GPUI's test window does not deliver display ticks during setup.
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear();
        });
        cx.run_until_parked();
        let row = cx
            .debug_bounds("creation-computer-server")
            .expect("offline server destination");
        cx.simulate_click(row.center(), gpui::Modifiers::default());
        assert_eq!(root.read_with(cx, |root, cx| root.front_key(cx)), "server");
        let mut requested_frames = 0;
        for _ in 0..12 {
            requested_frames += cx.update(|window, cx| {
                let requests = window.simulate_next_frame(cx);
                window.draw(cx).clear();
                requests
            });
            cx.run_until_parked();
        }

        assert!(cx.debug_bounds("tray-device-offline-retry").is_some());
        assert_eq!(
            server
                .read_with(cx, |state, _| state.selected_space.clone())
                .as_deref(),
            Some("project"),
        );
        assert!(
            !drain(&mut requests).is_empty(),
            "the engine had pending calls"
        );
        assert_eq!(prompt(&root, cx), "Carry this prompt");
        assert!(requested_frames <= 4, "{requested_frames} frame requests");
    }

    #[gpui::test]
    fn picking_another_computer_carries_the_drafts_images(cx: &mut TestAppContext) {
        let (_dir, root, server, cx) = composer_menu_fixture(cx);
        let composer = |cx: &mut gpui::VisualTestContext| {
            root.read_with(cx, |root, cx| root.chat(cx).composer().clone())
        };
        let staged = |composer: &Entity<crate::composer::Composer>,
                      cx: &mut gpui::VisualTestContext| {
            composer.read_with(cx, |composer, _| {
                let files = composer.staged().iter();
                files.map(|file| file.id.clone()).collect::<Vec<_>>()
            })
        };
        let pick = |key: &str, cx: &mut gpui::VisualTestContext| {
            let from = composer(cx);
            root.update(cx, |root, cx| {
                root.open_computer_canvas(
                    key.into(),
                    crate::pickers::ComputerProject::None,
                    from,
                    cx,
                )
            });
            settings_redraw(cx);
        };
        root.update(cx, |root, cx| {
            root.open_new_session(Some("project".into()), cx)
        });
        settings_redraw(cx);
        let own = composer(cx);
        set_prompt(&own, "Carry this prompt", cx);
        let image = crate::attachments::stage_png_bytes("shot.png".into(), Vec::new());
        let id = image.id.clone();
        own.update(cx, |own, cx| {
            let key = own.current_key.clone();
            own.drafts.stage(&key, vec![image], Some(""));
            own.drafts
                .insert_captures(&key, vec![crate::appshots::tests::shot()]);
            cx.notify();
        });

        pick("server", cx);
        let remote = composer(cx);
        assert_eq!(remote.read_with(cx, |c, _| c.state_entity()), server);
        assert_eq!(prompt(&root, cx), "Carry this prompt");
        assert_eq!(staged(&remote, cx), [id.clone()]);
        assert_eq!(remote.read_with(cx, |c, _| c.staged_appshots().len()), 1);
        assert!(staged(&own, cx).is_empty());
        assert!(!own.read_with(cx, |own, cx| own.has_draft(cx)));

        // An image without any text goes along too, and back.
        set_prompt(&remote, "", cx);
        pick(crate::computers::LOCAL, cx);
        assert_eq!(composer(cx), own);
        assert_eq!(staged(&own, cx), [id]);
        assert!(staged(&remote, cx).is_empty());
        assert_eq!(prompt(&root, cx), "");
    }

    /// A new chat's target is always the computer it is created on: the
    /// saved new-chat picks (this computer's device and project) never
    /// carry over to another computer's canvas.
    #[gpui::test]
    fn a_new_chats_target_matches_its_computer(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        cx.update(gpui_tokio::init);
        let (dir, root, server, cx) = composer_menu_fixture(cx);
        crate::settings::composer::ComposerDefaults {
            device: Some("local".into()),
            project: Some("project".into()),
            ..Default::default()
        }
        .save(dir.path())
        .unwrap();
        let (mut on_server, server_replies) = hold_engine(&server, cx);
        let (mut on_root, _root_replies) = hold_root_engine(&root, cx);
        server.update(cx, |state, _| state.data_dir = Some(dir.path().into()));
        cx.update(|_, cx| {
            root.update(cx, |root, cx| {
                assert!(root.front_computer("server", cx));
                root.open_new_session_on_front(None, cx);
            })
        });
        settings_redraw(cx);
        server.read_with(cx, |state, _| {
            assert_eq!(state.effective_device_id(), Some("server".into()));
            assert!(
                state
                    .selected_space_row()
                    .is_none_or(|space| space.device_id == "server")
            );
        });
        drain(&mut on_server);
        drain(&mut on_root);
        let composer = root.read_with(cx, |root, cx| root.chat(cx).composer().clone());
        assert_eq!(composer.read_with(cx, |c, _| c.state_entity()), server);
        server.update(cx, |state, cx| {
            state.confirm_configuration_for_test();
            cx.notify();
        });
        set_prompt(&composer, "a new chat over there", cx);
        composer.update(cx, |composer, cx| composer.submit_for_test(cx));
        let sent = settle_answering(&mut on_server, &server_replies, &runtime, cx);
        assert!(!mentions(&drain(&mut on_root), "a new chat over there"));
        assert!(mentions(&sent, "a new chat over there"), "{sent:?}");
        assert!(
            sent.iter()
                .any(|frame| frame["params"]["op"] == "createChat"
                    && frame["params"]["deviceId"] == "server"),
            "the new chat is created on the server's own device: {sent:?}"
        );
        assert!(
            !sent.iter().any(|frame| {
                let text = frame.to_string();
                text.contains("a new chat over there") && text.contains("\"local\"")
            }),
            "never targets this computer's device: {sent:?}"
        );
    }

    /// The chat saved in front on another computer (by a build that saved
    /// it as `active` and that computer's selection) opens again in the one
    /// chat area, with its cached transcript while the computer is offline.
    #[gpui::test]
    fn a_saved_front_chat_on_another_computer_is_restored(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        cx.update(|cx| gpui_tokio::init_from_handle(cx, runtime.handle().clone()));
        init_app(dir.path(), cx);
        let authority = zuse_remote::authority::Authority::open(dir.path()).unwrap();
        let (_, invitation) = authority.create("Desk").unwrap();
        let link = zuse_remote::PairedTarget::new("http://127.0.0.1:1", invitation)
            .unwrap()
            .export_link()
            .unwrap();
        let chat = serde_json::json!({
            "id": "desk-chat", "title": "Desk thread", "deviceId": "desk",
            "archived": false, "createdAt": Utc::now()
        });
        // An older build's file: no `front`, the computer in front as
        // `active` and its own selection in its snapshot.
        let old = serde_json::json!({
            "version": 1,
            "active": "desk",
            "computers": [{
                "key": "desk",
                "label": "Desk",
                "recipe": {"kind": "paired", "link": link},
                "snapshot": {"device": "desk", "spaces": [], "chats": [chat], "selected": "desk-chat"}
            }]
        });
        crate::computers::saved::write(dir.path(), &serde_json::to_vec(&old).unwrap()).unwrap();
        let cached = zuse_doc::SessionMessageEntry {
            duration_ms: None,
            id: "cached".into(),
            role: zuse_doc::MessageRole::Assistant,
            created_at: 0,
            device_id: "desk".into(),
            status: None,
            continuation_of: None,
            parts: vec![zuse_doc::MessagePart::Text {
                id: "t".into(),
                text: "What it last said".into(),
            }],
        };
        crate::computers::saved::write_transcript(
            dir.path(),
            "desk",
            &crate::computers::saved::CachedChat {
                chat: "desk-chat".into(),
                entries: vec![cached],
            },
        )
        .unwrap();
        let boot = test_boot(dir.path());
        let window = cx.add_window(|_, cx| {
            let state = cx.new(|_| AppState::new());
            let mut shell = Shell::new(state, boot, cx);
            seed_computer(&mut shell, "local", cx);
            shell
        });
        let mut cx = gpui::VisualTestContext::from_window(window.into(), cx);
        let root = window.root(&mut cx).unwrap();
        settings_redraw(&mut cx);
        assert_eq!(workspace_keys(&root, &mut cx), ["desk"]);
        assert_eq!(
            front(&root, &mut cx),
            Some(ChatRef::new("desk", "desk-chat"))
        );
        assert_eq!(selections(&root, &mut cx), ["desk"]);
        let desk = remote_state(&root, "desk", &mut cx);
        desk.read_with(&cx, |state, _| {
            assert!(
                state.transcript.iter().any(|entry| entry.id == "cached"),
                "the cached transcript reads while it is offline"
            );
        });
        // Saved again, the window's front is written with its computer.
        root.update(&mut cx, |root, cx| {
            let front = root.front_chat(cx);
            let saved: crate::computers::saved::Saved =
                serde_json::from_slice(&root.computers.encode(front, cx).unwrap()).unwrap();
            assert_eq!(saved.front, Some(ChatRef::new("desk", "desk-chat")));
            assert_eq!(saved.active.as_deref(), Some("desk"));
        });
    }

    struct TwoShells(Entity<Shell>, Entity<Shell>);
    impl Render for TwoShells {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(self.0.clone())
                .child(self.1.clone())
        }
    }

    /// A window draws exactly one shell: with another computer connected
    /// it still draws one, and a second shell in the same window is caught.
    #[gpui::test]
    #[should_panic(expected = "a second Shell drew in one window")]
    fn a_window_draws_exactly_one_shell(cx: &mut TestAppContext) {
        let (_dir, _root, _server, cx) = composer_menu_fixture(cx);
        settings_redraw(cx);
        let dir = tempfile::tempdir().unwrap();
        let boot = test_boot(dir.path());
        cx.update(|window, cx| {
            window.replace_root(cx, |_, cx| {
                let shell = |cx: &mut Context<TwoShells>| {
                    cx.new(|cx| Shell::new(cx.new(|_| AppState::new()), boot.clone(), cx))
                };
                TwoShells(shell(cx), shell(cx))
            });
        });
        settings_redraw(cx);
    }

    /// Cloud chats run through this computer: a cloud chat's draft never
    /// keeps another computer from being removed.
    #[gpui::test]
    fn a_cloud_chat_draft_never_blocks_removing_another_computer(cx: &mut TestAppContext) {
        let (_dir, runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let cx = &mut cx;
        let _entered = runtime.enter();
        let view = root.update(cx, |root, cx| {
            let target = crate::state::CloudTarget {
                controller: crate::state::Controller::from_test_client(zuse_rpc::memory_client(
                    std::sync::Arc::new(PendingCloud),
                )),
                subject: "owner".into(),
                organization: None,
                workspace: "task".into(),
                initial_session: "session".into(),
            };
            let boot = root.boot.clone();
            let view = cx.new(|cx| {
                crate::shell::cloud_conversation::CloudConversation::new(
                    target,
                    serde_json::json!({"workspaceId": "task", "state": "running"}),
                    serde_json::Value::Null,
                    boot,
                    cx,
                )
            });
            root.retain_cloud_tab(&view, cx);
            view
        });
        let cloud_composer = view.read_with(cx, |view, _| view.composer.clone());
        set_prompt(&cloud_composer, "Cloud draft", cx);
        removing_server_succeeds(&root, cx);
    }
}
