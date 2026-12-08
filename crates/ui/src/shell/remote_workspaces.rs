//! One live sidebar spans computer connections; each computer retains its execution state.
//! Activity lists chats across computers. Each account keeps its own attention policies and pins.
use super::*;
use std::collections::HashSet;
mod registry;
pub(super) use registry::Registry;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ComputerChat {
    pub computer: String,
    pub chat: String,
}
#[derive(Clone)]
pub(super) struct ComputerSource {
    pub key: String,
    pub label: String,
    pub state: Entity<AppState>,
}

pub(super) fn shared_project_key(space: &zuse_protocol::Space) -> String {
    if let Some(repository) = &space.repository_id {
        format!("repo:{repository}")
    } else if let Some(remote) = &space.remote_repository {
        format!("remote:{remote}")
    } else {
        format!("device:{}:space:{}", space.device_id, space.id)
    }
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

pub(super) struct Workspace {
    pub(super) key: String,
    label: String,
    collapsed: bool,
    removed: bool,
    pub shell: Entity<Shell>,
    _observation: Subscription,
}

impl Shell {
    /// Publish the same verified computer identities to every new-chat picker.
    pub(super) fn sync_computer_choices(&self, cx: &mut Context<Self>) {
        if self.sidebar_owner.is_some() {
            return;
        }
        let computers = self.computer_choices(cx);
        let pickers = std::iter::once(self.composer.read(cx).pickers().clone())
            .chain(
                self.remote_workspaces
                    .iter()
                    .map(|workspace| workspace.shell.read(cx).composer.read(cx).pickers().clone()),
            )
            .collect::<Vec<_>>();
        for picker in pickers {
            picker.update(cx, |picker, cx| picker.set_computers(computers.clone(), cx));
        }
    }

    fn computer_choices(&self, cx: &App) -> Vec<crate::pickers::ComputerChoice> {
        self.computer_sources(cx)
            .into_iter()
            .filter_map(|source| {
                let state = source.state.read(cx);
                let device = state.local_device_id.as_ref()?;
                if self
                    .remote_workspaces
                    .iter()
                    .any(|w| w.key == source.key && w.removed)
                {
                    return None;
                }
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
                })
            })
            .collect()
    }

    pub(crate) fn saved_computers(&self, cx: &App) -> Vec<crate::pickers::ComputerChoice> {
        self.computer_choices(cx)
            .into_iter()
            .filter(|computer| {
                self.remote_workspaces.iter().any(|workspace| {
                    workspace.key == computer.key
                        && matches!(
                            workspace.shell.read(cx).boot.target,
                            Some(crate::state::RemoteTarget::Paired(_))
                        )
                })
            })
            .collect()
    }

    pub(super) fn open_computer_canvas(
        &mut self,
        key: String,
        project: Option<String>,
        from: Entity<crate::composer::Composer>,
        cx: &mut Context<Self>,
    ) {
        if let Some(owner) = self.sidebar_owner.clone() {
            cx.defer(move |cx| {
                let _ = owner.update(cx, |owner, cx| {
                    owner.open_computer_canvas(key, project, from, cx)
                });
            });
            return;
        }
        if key == "local" {
            if self.start_computer_canvas(project, from, cx) {
                self.active_remote_workspace = None;
            }
        } else if let Some(index) = self
            .remote_workspaces
            .iter()
            .position(|w| w.key == key && !w.removed)
        {
            let shell = self.remote_workspaces[index].shell.clone();
            if shell.update(cx, |shell, cx| {
                shell.start_computer_canvas(project, from, cx)
            }) {
                self.active_remote_workspace = Some(index);
            }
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

    fn route_filtered_project(&mut self, carry_draft: bool, cx: &mut Context<Self>) -> bool {
        // Standalone engines already route their own synced checkouts and Cloud destinations.
        if self.sidebar_owner.is_none() && self.remote_workspaces.is_empty() {
            return false;
        }
        let Some(space) = self
            .settings
            .space_filter
            .as_deref()
            .and_then(|id| self.sidebar_filter_space(id, cx))
        else {
            return false;
        };
        let key = shared_project_key(&space);
        let state = self.state.read(cx);
        if state.spaces.iter().any(|own| {
            Some(own.device_id.as_str()) == state.local_device_id.as_deref()
                && shared_project_key(own) == key
        }) {
            return false;
        }
        let from = carry_draft.then(|| self.composer.clone());
        if let Some(owner) = self.sidebar_owner.clone() {
            cx.defer(move |cx| {
                let _ = owner.update(cx, |owner, cx| {
                    owner.open_shared_project_session(space, from, cx)
                });
            });
        } else {
            self.open_shared_project_session(space, from, cx);
        }
        true
    }

    fn open_shared_project_session(
        &mut self,
        space: zuse_protocol::Space,
        from: Option<Entity<crate::composer::Composer>>,
        cx: &mut Context<Self>,
    ) {
        let project = shared_project_key(&space);
        let mut sources = self.computer_sources(cx);
        sources.sort_by_key(|source| {
            source.state.read(cx).local_device_id.as_deref() != Some(space.device_id.as_str())
        });
        let destination = sources.into_iter().find_map(|source| {
            let state = source.state.read(cx);
            state
                .spaces
                .iter()
                .find(|own| {
                    Some(own.device_id.as_str()) == state.local_device_id.as_deref()
                        && shared_project_key(own) == project
                })
                .map(|own| (source.key.clone(), own.id.clone()))
        });
        if let Some((key, space)) = destination {
            if let Some(from) = from {
                self.open_computer_canvas(key, Some(project), from, cx);
            } else if key == "local" {
                self.open_new_session(Some(space), cx);
            } else if let Some(workspace) = self
                .remote_workspaces
                .iter()
                .find(|workspace| workspace.key == key)
            {
                workspace
                    .shell
                    .clone()
                    .update(cx, |shell, cx| shell.open_new_session(Some(space), cx));
            }
        } else {
            self.show_notice(
                crate::toast::ToastKind::Error,
                "Connect to this project's computer to start a new thread",
                cx,
            );
        }
    }

    fn start_computer_canvas(
        &mut self,
        project: Option<String>,
        from: Entity<crate::composer::Composer>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.cloud_tab_navigation_ready(cx) {
            return false;
        }
        let space = {
            let state = self.state.read(cx);
            state
                .spaces
                .iter()
                .find(|space| {
                    Some(space.device_id.as_str()) == state.local_device_id.as_deref()
                        && project.as_deref() == Some(shared_project_key(space).as_str())
                })
                .map(|space| space.id.clone())
        };
        // Reset the owning engine's surface, then apply the explicit computer
        // destination after restored canvas/sidebar defaults have been read.
        let pickers = self.composer.read(cx).pickers().clone();
        pickers.update(cx, |pickers, cx| pickers.leave_cloud_canvas(cx));
        self.reset_new_session_canvas(space.clone(), cx);
        pickers.update(cx, |pickers, cx| pickers.select_computer_canvas(space, cx));
        let composer_on_screen = {
            let state = self.state.read(cx);
            self.debug_gate.clone().unwrap_or_else(|| state.gate()) == GatePhase::Ready
                && sync_flow_after_auth(self.sync_flow, state.workspace_scope, state.auth.as_ref())
                    != SyncFlow::SignedOutRestartRequired
                && !self.onboarding.read(cx).visible()
        };
        if composer_on_screen {
            let to = self.composer.clone();
            cx.defer(move |cx| {
                let prompt = from.update(cx, |from, cx| from.take_prompt(cx));
                if !prompt.is_empty() {
                    to.update(cx, |to, cx| to.receive_prompt(&prompt, cx));
                }
            });
        }
        true
    }

    pub(super) fn computer_sources(&self, cx: &App) -> Vec<ComputerSource> {
        if let Some(owner) = self
            .sidebar_owner
            .as_ref()
            .and_then(|owner| owner.upgrade())
        {
            return owner.read(cx).computer_sources(cx);
        }
        let mut sources = vec![ComputerSource {
            key: "local".into(),
            label: "This computer".into(),
            state: self.state.clone(),
        }];
        sources.extend(
            self.remote_workspaces
                .iter()
                .map(|workspace| ComputerSource {
                    key: workspace.key.clone(),
                    label: workspace.label.clone(),
                    state: workspace.shell.read(cx).state.clone(),
                }),
        );
        sources
    }

    /// All checkouts remain available to the shared project filter, including remote-only projects.
    pub(super) fn sidebar_project_spaces(&self, cx: &App) -> Vec<zuse_protocol::Space> {
        if self.sidebar_owner.is_some() {
            return self.sidebar_project_catalog.clone();
        }
        self.computer_sources(cx)
            .into_iter()
            .flat_map(|source| source.state.read(cx).spaces.clone())
            .collect()
    }

    pub(super) fn sidebar_project_online(&self, space: &zuse_protocol::Space, cx: &App) -> bool {
        let key = shared_project_key(space);
        self.computer_sources(cx).iter().any(|source| {
            let state = source.state.read(cx);
            matches!(state.connection, ConnectionStatus::Ready)
                && state.spaces.iter().any(|member| {
                    shared_project_key(member) == key
                        && state.device_online(&member.device_id, Utc::now())
                })
        })
    }

    /// Keep every computer's Zappers reachable regardless of the selected conversation.
    pub(super) fn render_computer_zappers(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let choices = self.zapper_computer_choices(cx);
        if choices.is_empty() {
            return Empty.into_any_element();
        }
        let mut sections = vec![self.zapper_sidebar_heading(theme, cx)];
        if self.zapper_ui.choosing_computer {
            sections.push(
                div()
                    .px(px(14.))
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.text_muted)
                    .child("Run the new Zapper on")
                    .into_any_element(),
            );
            for computer in choices {
                let key = computer.key;
                let selector = format!("new-zapper-computer-{key}");
                sections.push(
                    div()
                        .id(SharedString::from(selector.clone()))
                        .debug_selector(move || selector.clone())
                        .role(gpui::Role::Button)
                        .aria_label(SharedString::from(computer.label.clone()))
                        .px(px(14.))
                        .py(px(6.))
                        .text_size(crate::typography::text_sm())
                        .text_color(theme.text)
                        .cursor_pointer()
                        .hover(|d| d.bg(theme.element_hover))
                        .child(computer.label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.start_zapper_on_computer(&key, cx);
                        }))
                        .into_any_element(),
                );
            }
        }
        sections.push(self.render_zapper_sidebar_rows(theme, cx));
        let shells: Vec<_> = self
            .remote_workspaces
            .iter()
            .filter(|workspace| !workspace.removed)
            .map(|workspace| workspace.shell.clone())
            .collect();
        for shell in shells {
            sections
                .push(shell.update(cx, |shell, cx| shell.render_zapper_sidebar_rows(theme, cx)));
        }
        div()
            .flex()
            .flex_col()
            .children(sections)
            .into_any_element()
    }

    fn zapper_computer_choices(&self, cx: &App) -> Vec<crate::pickers::ComputerChoice> {
        let sources = self.computer_sources(cx);
        self.computer_choices(cx)
            .into_iter()
            .filter(|choice| {
                sources
                    .iter()
                    .find(|source| source.key == choice.key)
                    .is_some_and(|source| {
                        source.state.read(cx).engine().is_some_and(|engine| {
                            engine
                                .engine_info()
                                .supports(zuse_protocol::zappers::CAPABILITY)
                        })
                    })
            })
            .collect()
    }

    pub(super) fn pick_new_zapper_computer(&mut self, cx: &mut Context<Self>) {
        let choices = self.zapper_computer_choices(cx);
        if choices.len() == 1 {
            self.start_zapper_on_computer(&choices[0].key, cx);
        } else {
            self.zapper_ui.choosing_computer = !self.zapper_ui.choosing_computer;
            cx.notify();
        }
    }

    fn start_zapper_on_computer(&mut self, key: &str, cx: &mut Context<Self>) {
        self.zapper_ui.choosing_computer = false;
        if key == "local" {
            self.active_remote_workspace = None;
            self.open_new_zapper(cx);
        } else if let Some(index) = self
            .remote_workspaces
            .iter()
            .position(|workspace| workspace.key == key)
        {
            self.active_remote_workspace = Some(index);
            let shell = self.remote_workspaces[index].shell.clone();
            shell.update(cx, |shell, cx| shell.open_new_zapper(cx));
        }
        cx.notify();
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
            let state = source.state.read(cx);
            if state.local_device_id.as_deref() == Some(&device) {
                return state.spaces_synced;
            }
        }
        // A not-yet-identified connection might still be the selected computer.
        !sources
            .iter()
            .any(|source| source.state.read(cx).local_device_id.is_none())
    }

    /// Resolve a shared filter to this engine's checkout, never another engine's raw space ID.
    pub(super) fn computer_project_filter(&self, filter: Option<&str>, cx: &App) -> Option<String> {
        let id = filter?;
        let selected = self.sidebar_filter_space(id, cx);
        let state = self.state.read(cx);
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

    pub(super) fn open_computer_chat(&mut self, target: ComputerChat, cx: &mut Context<Self>) {
        if let Some(owner) = self.sidebar_owner.clone() {
            cx.defer(move |cx| {
                let _ = owner.update(cx, |owner, cx| owner.open_computer_chat(target, cx));
            });
            return;
        }
        if target.computer == "local" {
            self.open_chat(target.chat, cx);
        } else if let Some(index) = self
            .remote_workspaces
            .iter()
            .position(|workspace| workspace.key == target.computer)
        {
            self.active_remote_workspace = Some(index);
            self.remote_workspaces[index]
                .shell
                .clone()
                .update(cx, |shell, cx| shell.open_chat(target.chat, cx));
            cx.notify();
        }
    }

    pub(super) fn navigate_computer_chat(
        &mut self,
        forward: bool,
        slot: Option<usize>,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(owner) = self.sidebar_owner.clone() {
            cx.defer(move |cx| {
                let _ = owner.update(cx, |owner, cx| {
                    owner.navigate_computer_chat(forward, slot, cx);
                });
            });
            return true;
        }
        if self.remote_workspaces.is_empty() {
            return false;
        }
        let active = self
            .active_remote_workspace
            .and_then(|index| self.remote_workspaces.get(index))
            .map(|workspace| workspace.key.as_str())
            .unwrap_or("local");
        let selected = if let Some(index) = self.active_remote_workspace {
            self.remote_workspaces[index]
                .shell
                .read(cx)
                .current_sidebar_thread(cx)
        } else {
            self.current_sidebar_thread(cx)
        };
        let current = self.computer_navigation.iter().position(|target| {
            target.computer == active && Some(target.chat.as_str()) == selected.as_deref()
        });
        let length = self.computer_navigation.len();
        if length == 0 {
            return true;
        }
        let index = slot.unwrap_or_else(|| match current {
            Some(index) if forward => (index + 1) % length,
            Some(index) => (index + length - 1) % length,
            None if forward => 0,
            None => length - 1,
        });
        if let Some(target) = self.computer_navigation.get(index).cloned() {
            self.open_computer_chat(target, cx);
        }
        true
    }

    pub(super) fn global_thread_matches(
        &self,
        query: &str,
        limit: usize,
        cx: &App,
    ) -> Option<Vec<ComputerChat>> {
        let sources = self.computer_sources(cx);
        if sources.len() <= 1 {
            return None;
        }
        let mut terms = thread_search::search_terms(query);
        let filter = thread_search::take_attention_filter(&mut terms);
        let now = Utc::now();
        let mut ranked = Vec::new();
        for source in sources {
            let state = source.state.read(cx);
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
                        ComputerChat {
                            computer: source.key.clone(),
                            chat: chat.id.clone(),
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

    fn shared_project_kept_chats(&self, computer: &str, cx: &App) -> Vec<ComputerChat> {
        let mut chats: Vec<_> = self.state.read(cx).selected_chat.iter().cloned().collect();
        chats.extend(
            self.chat_rename
                .as_ref()
                .map(|rename| rename.chat_id.clone()),
        );
        chats.extend(
            self.sidebar_session_transfer
                .as_ref()
                .map(|drag| drag.payload.chat_id.clone()),
        );
        for group in self.cloud_sidebar_groups(cx) {
            for row in group.rows {
                if self.cloud_row_selected(&row, cx) {
                    if let Some(workspace) = row["workspaceId"].as_str() {
                        chats.push(format!("{CLOUD_ROW_PREFIX}{workspace}"));
                    }
                }
            }
        }
        chats
            .into_iter()
            .map(|chat| ComputerChat {
                computer: computer.into(),
                chat,
            })
            .collect()
    }

    fn collect_shared_project_rows(
        &mut self,
        label: &str,
        key: &str,
        collapsed: &HashSet<String>,
        expanded: &HashSet<String>,
        seen_clouds: &mut HashSet<String>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> (
        Vec<(
            String,
            String,
            Option<AnyElement>,
            i64,
            bool,
            AnyElement,
            Vec<ComputerChat>,
        )>,
        Option<AnyElement>,
    ) {
        self.pull_settings(cx);
        let mut rows = self.render_active_rows_for_computer(
            theme,
            Some(SharedProjectView {
                collapsed,
                expanded,
            }),
            cx,
        );
        let moving = rows
            .moving_row
            .take()
            .map(|(row, height)| self.render_moving_sidebar_session(row, height, theme));
        let visible = self.sidebar_visible_order_for_projects(true, cx);
        let pins = self.active_sidebar_pins(cx);
        let custom_sections = self.active_sidebar_sections(cx);
        let state = self.state.read(cx);
        let mut output = Vec::new();
        let mut pinned = Vec::new();
        let mut pinned_height = 0.;
        for (index, (row_key, height, element)) in rows.rows.into_iter().enumerate() {
            if index < rows.pinned_count {
                pinned.push(element);
                pinned_height += height;
                continue;
            }
            if let Some(project) = rows.projects.remove(&row_key) {
                let mut header = Some(project.header);
                if project.rows.is_empty() {
                    output.push((
                        project.key,
                        project.title,
                        header,
                        i64::MIN,
                        false,
                        element,
                        Vec::new(),
                    ));
                } else {
                    for (time, (id, _, element)) in project.rows {
                        if id.starts_with(CLOUD_ROW_PREFIX) && !seen_clouds.insert(id.clone()) {
                            continue;
                        }
                        let chat = id.strip_prefix("c:").unwrap_or(&id);
                        let navigation = (id.starts_with("c:") || id.starts_with(CLOUD_ROW_PREFIX))
                            .then(|| ComputerChat {
                                computer: key.into(),
                                chat: chat.to_owned(),
                            })
                            .into_iter()
                            .collect();
                        output.push((
                            project.key.clone(),
                            project.title.clone(),
                            header.take(),
                            time,
                            id.starts_with("more:"),
                            element,
                            navigation,
                        ));
                    }
                }
                continue;
            }
            let (group, title) = (format!("{key}:{row_key}"), label.to_owned());
            let custom = row_key
                .strip_prefix("custom:")
                .and_then(|id| custom_sections.iter().find(|section| section.id == id));
            let navigation = visible
                .iter()
                .filter(|id| {
                    if pins.contains(id) {
                        return false;
                    }
                    if let Some(section) = custom {
                        return section.session_ids.contains(id);
                    }
                    if let Some(chat_id) = row_key.strip_prefix("c:") {
                        return id.as_str() == chat_id;
                    }
                    let Some(group_key) = row_key.strip_prefix("g:") else {
                        return false;
                    };
                    !custom_sections
                        .iter()
                        .any(|section| section.session_ids.contains(id))
                        && state
                            .chats
                            .iter()
                            .find(|chat| chat.id == **id)
                            .is_some_and(|chat| {
                                self.sidebar_group_key(state, chat).is_some_and(|group| {
                                    self.sidebar_group_collapse_key(&group) == group_key
                                })
                            })
                })
                .map(|chat| ComputerChat {
                    computer: key.into(),
                    chat: chat.clone(),
                })
                .collect();
            output.push((group, title, None, i64::MIN, false, element, navigation));
        }
        if !pinned.is_empty() {
            let navigation = visible
                .iter()
                .filter(|id| pins.contains(id))
                .map(|chat| ComputerChat {
                    computer: key.into(),
                    chat: chat.clone(),
                })
                .collect();
            output.insert(
                0,
                (
                    "pinned".into(),
                    "Pinned".into(),
                    None,
                    i64::MIN,
                    false,
                    self.render_pinned_section(pinned, pinned_height, theme, cx),
                    navigation,
                ),
            );
        }
        (output, moving)
    }

    fn render_shared_projects(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut groups: Vec<(
            String,
            String,
            Option<AnyElement>,
            Vec<(i64, bool, AnyElement, Vec<ComputerChat>)>,
        )> = Vec::new();
        let mut moving_rows = Vec::new();
        let computers: Vec<_> =
            std::iter::once((None, "local".to_owned(), "This computer".to_owned(), None))
                .chain(
                    self.remote_workspaces
                        .iter()
                        .enumerate()
                        .map(|(index, workspace)| {
                            (
                                Some(index),
                                workspace.key.clone(),
                                workspace.label.clone(),
                                Some(workspace.shell.clone()),
                            )
                        }),
                )
                .collect();
        let previous_navigation = self.computer_navigation.clone();
        let overlay = self
            .active_remote_workspace
            .map(|index| {
                self.remote_workspaces[index]
                    .shell
                    .read(cx)
                    .overlay_owns_keyboard(cx)
            })
            .unwrap_or_else(|| self.overlay_owns_keyboard(cx));
        let hints = self.computer_jump_hints && !overlay;
        self.computer_navigation.clear();
        let mut keep = Vec::new();
        let collapsed_groups = self.sidebar_collapsed_groups.clone();
        let expanded_groups = self.sidebar_threads_expanded.clone();
        let mut seen_clouds = HashSet::new();
        for (index, key, label, shell) in computers {
            let slots = previous_navigation
                .iter()
                .enumerate()
                .filter(|(_, target)| target.computer == key)
                .map(|(index, target)| (target.chat.clone(), index))
                .collect();
            let (rows, moving) = if let Some(shell) = shell {
                shell.update(cx, |shell, cx| {
                    shell.sidebar_is_active = self.active_remote_workspace == index;
                    shell.computer_jump_slots = Some(slots);
                    shell.jump_hints = hints;
                    keep.extend(shell.shared_project_kept_chats(&key, cx));
                    shell.collect_shared_project_rows(
                        &label,
                        &key,
                        &collapsed_groups,
                        &expanded_groups,
                        &mut seen_clouds,
                        theme,
                        cx,
                    )
                })
            } else {
                self.sidebar_is_active = self.active_remote_workspace.is_none();
                self.computer_jump_slots = Some(slots);
                self.jump_hints = hints;
                keep.extend(self.shared_project_kept_chats(&key, cx));
                self.collect_shared_project_rows(
                    &label,
                    &key,
                    &collapsed_groups,
                    &expanded_groups,
                    &mut seen_clouds,
                    theme,
                    cx,
                )
            };
            moving_rows.extend(moving);
            for (row_index, (group, title, header, time, toggle, element, navigation)) in
                rows.into_iter().enumerate()
            {
                let part = div()
                    .id(format!("{group}:{key}:{row_index}"))
                    .child(element)
                    .into_any_element();
                if let Some(existing) = groups.iter_mut().find(|existing| existing.0 == group) {
                    existing.3.push((time, toggle, part, navigation));
                } else {
                    groups.push((group, title, header, vec![(time, toggle, part, navigation)]));
                }
            }
        }
        let mut elements = Vec::new();
        for (key, label, header, mut parts) in groups {
            let page_key = format!("shared:{key}");
            let expanded = self.sidebar_threads_expanded.contains(&page_key);
            let mut toggle = false;
            if header.is_some() {
                toggle = parts.iter().any(|(_, toggle, _, _)| *toggle);
                parts.retain(|(_, toggle, _, _)| !toggle);
                parts.sort_by_key(|(time, _, _, _)| std::cmp::Reverse(*time));
                let limit = parts
                    .iter()
                    .rposition(|(_, _, _, navigation)| {
                        navigation.iter().any(|target| {
                            keep.iter().any(|kept| {
                                kept == target
                                    || (target.chat.starts_with(CLOUD_ROW_PREFIX)
                                        && kept.chat == target.chat)
                            })
                        })
                    })
                    .map_or(spaces::PROJECT_THREAD_PREVIEW, |index| {
                        spaces::PROJECT_THREAD_PREVIEW.max(index + 1)
                    });
                toggle |= parts.len()
                    > if expanded {
                        spaces::PROJECT_THREAD_PREVIEW
                    } else {
                        limit
                    };
                if !expanded {
                    parts.truncate(limit);
                }
            }
            let navigation = parts
                .iter()
                .flat_map(|(_, _, _, navigation)| navigation.iter().cloned());
            let collapse_key = format!("shared:{key}");
            let collapsed = self.sidebar_collapsed_groups.contains(&collapse_key);
            if !collapsed {
                for target in navigation {
                    if !self.computer_navigation.contains(&target) {
                        self.computer_navigation.push(target);
                    }
                }
            }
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
                                .children(parts.into_iter().map(|(_, _, part, _)| part))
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
        let header = self.render_computer_sidebar_header(theme, cx);
        div()
            .w(px(
                (self.sidebar_content_width() - self.workspace_gutter()).max(0.)
            ))
            .h_full()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .id("multi-computer-sidebar-list")
                    .debug_selector(|| "multi-computer-sidebar-list".into())
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.sidebar_scroll)
                    .child(self.render_computer_zappers(theme, cx))
                    .child(self.render_sidebar_list_heading(theme, cx))
                    .children(elements)
                    // The source slot stays in its project; paint the carried
                    // row once above the list, including its return animation.
                    .children(moving_rows),
            )
            .child(
                div()
                    .px(px(8.))
                    .h(px(36.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .child(self.render_sidebar_footer_row(theme, cx)),
            )
            .into_any_element()
    }

    pub(super) fn sidebar_owns_device(&self, state: &AppState, device: &str) -> bool {
        (self.sidebar_owner.is_none() && self.remote_workspaces.is_empty())
            || state
                .local_device_id
                .as_deref()
                .is_none_or(|local| local == device)
    }

    pub(super) fn computer_sidebar_chats<'a>(
        &self,
        state: &'a AppState,
        now: chrono::DateTime<Utc>,
        filter: Option<&str>,
        cx: &App,
    ) -> Vec<(zuse_protocol::ChatIndicator, &'a zuse_protocol::Chat)> {
        let filter = self.computer_project_filter(filter, cx);
        state
            .sidebar_chats(now, filter.as_deref())
            .into_iter()
            .filter(|(_, chat)| self.sidebar_owns_device(state, &chat.device_id))
            .collect()
    }

    /// Several pairing links or routes can resolve to the same computer.
    /// Keep its existing view, including drafts, when the stable identity arrives.
    pub(super) fn reconcile_computer_identities(&mut self, cx: &mut Context<Self>) {
        let mut seen = std::collections::HashMap::new();
        if let Some(local) = self.state.read(cx).local_device_id.clone() {
            seen.insert(local, None);
        }
        let mut selected = self
            .active_remote_workspace
            .and_then(|index| self.remote_workspaces.get(index))
            .map(|workspace| workspace.shell.clone());
        let previous = self.remote_workspaces.len();
        self.remote_workspaces.retain(|workspace| {
            let state = workspace.shell.read(cx).state.read(cx);
            if state.engine().is_none() && !matches!(state.connection, ConnectionStatus::Ready) {
                return true;
            }
            let Some(device) = state.local_device_id.clone() else {
                return true;
            };
            if let Some(existing) = seen.get(&device) {
                if selected.as_ref() == Some(&workspace.shell) {
                    selected = existing.clone();
                }
                return false;
            }
            seen.insert(device, Some(workspace.shell.clone()));
            true
        });
        self.active_remote_workspace = selected.and_then(|selected| {
            self.remote_workspaces
                .iter()
                .position(|workspace| workspace.shell == selected)
        });
        if self.remote_workspaces.is_empty() {
            self.sidebar_is_active = true;
        }
        if self.remote_workspaces.len() != previous {
            cx.notify();
        }
    }

    /// Route a navigation action to its computer without replacing the shared sidebar.
    pub(super) fn activate_sidebar_computer(&mut self, cx: &mut Context<Self>) {
        if let Some(owner) = self.sidebar_owner.clone() {
            let shell = cx.entity();
            cx.defer(move |cx| {
                let _ = owner.update(cx, |owner, cx| {
                    if let Some(index) = owner
                        .remote_workspaces
                        .iter()
                        .position(|workspace| workspace.shell == shell)
                    {
                        owner.active_remote_workspace = Some(index);
                        cx.notify();
                    }
                });
            });
        } else if self.active_remote_workspace.take().is_some() {
            cx.notify();
        }
    }

    #[cfg(feature = "appshots-fixture")]
    pub fn fixture_connected_sidebar(&mut self, cx: &mut Context<Self>) {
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
            state.local_device_id = Some("remote".into());
            state.spaces = spaces;
            state.chats = chats;
            state.devices = devices;
            state.chats_synced = true;
            state.spaces_synced = true;
            state
        });
        let owner = cx.entity().downgrade();
        let shell = cx.new(|cx| {
            let mut shell = Shell::new(state, self.boot.clone(), cx);
            shell.sidebar_owner = Some(owner);
            shell.sidebar_pane = self.sidebar_pane.clone();
            shell.sidebar_scroll = self.sidebar_scroll.clone();
            shell
        });
        let observation = cx.observe(&shell, |_, _, cx| cx.notify());
        self.remote_workspaces.push(Workspace {
            key: "fixture-remote".into(),
            label: "Build server".into(),
            collapsed: false,
            removed: false,
            shell,
            _observation: observation,
        });
        cx.notify();
    }

    pub(crate) fn open_remote_workspace(
        &mut self,
        target: crate::state::RemoteTarget,
        cx: &mut Context<Self>,
    ) {
        let (key, label) = match &target {
            crate::state::RemoteTarget::Paired(target) => (
                format!(
                    "paired:{}:{}",
                    target.origin(),
                    target.invitation().id.as_str()
                ),
                target.origin().to_owned(),
            ),
            crate::state::RemoteTarget::Account(target) => (
                format!("account:{}:{}", target.subject, target.environment),
                target.label.clone(),
            ),
            crate::state::RemoteTarget::Cloud(_) => return,
        };
        if let Some(index) = self
            .remote_workspaces
            .iter()
            .position(|workspace| workspace.key == key)
        {
            self.active_remote_workspace = Some(index);
            cx.notify();
            return;
        }
        let mut boot = self.boot.clone();
        boot.target = Some(target);
        let state = cx.new(|cx| {
            let mut state = AppState::new();
            state.watch_clock_transitions(cx);
            state
        });
        crate::desktop_analytics::register(&state, cx);
        AppState::bootstrap(state.clone(), boot.clone(), cx);
        let owner = cx.entity().downgrade();
        let shared_sidebar = self.sidebar_pane.clone();
        let shared_scroll = self.sidebar_scroll.clone();
        let shell = cx.new(|cx| {
            let mut shell = Shell::new(state, boot, cx);
            shell.sidebar_owner = Some(owner);
            shell.sidebar_pane = shared_sidebar;
            shell.sidebar_scroll = shared_scroll;
            shell
        });
        let observation = cx.observe(&shell, |_, _, cx| cx.notify());
        self.remote_workspaces.push(Workspace {
            key,
            label,
            collapsed: false,
            removed: false,
            shell,
            _observation: observation,
        });
        self.active_remote_workspace = Some(self.remote_workspaces.len() - 1);
        cx.notify();
    }

    fn computer_heading(
        &self,
        index: Option<usize>,
        label: String,
        collapsed: bool,
        status: &'static str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = self.active_remote_workspace == index;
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
                            this.remote_workspaces[index].collapsed = !collapsed;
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
                                .text_size(crate::typography::text_xs())
                                .text_color(theme.text_faint)
                                .child(status),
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
                        if let Some(index) = index {
                            this.remote_workspaces[index]
                                .shell
                                .clone()
                                .update(cx, |shell, cx| shell.open_new_session(None, cx));
                        } else {
                            this.open_new_session(None, cx);
                        }
                    }))
                    .child(icon(icons::PLUS).size(px(12.)).text_color(theme.text_muted)),
            )
            .into_any_element()
    }

    fn computer_status(&self, cx: &App) -> &'static str {
        match self.state.read(cx).connection {
            ConnectionStatus::Ready => "",
            ConnectionStatus::Connecting => "Connecting…",
            ConnectionStatus::Failed(_) => "Offline",
        }
    }

    /// Only a new server admission is shared with other connections. Their
    /// independently cached lists never populate the owning catalog.
    pub(super) fn note_admitted_cloud_workspace(
        &mut self,
        workspace: &serde_json::Value,
        launch: &serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        let scope = self.state.read(cx).cloud_sidebar_identity();
        self.state.update(cx, |state, cx| {
            state.note_created_cloud_workspace(workspace, launch, cx);
            cx.notify();
        });
        let Some(scope) = scope else {
            return;
        };
        let source = self.state.entity_id();
        if let Some(owner) = self.sidebar_owner.clone() {
            let workspace = workspace.clone();
            let launch = launch.clone();
            cx.defer(move |cx| {
                let _ = owner.update(cx, |owner, cx| {
                    owner.share_admitted_cloud_workspace(scope, source, &workspace, &launch, cx);
                });
            });
        } else {
            self.share_admitted_cloud_workspace(scope, source, workspace, launch, cx);
        }
    }

    fn share_admitted_cloud_workspace(
        &self,
        scope: crate::state::CloudSidebarScope,
        source: gpui::EntityId,
        workspace: &serde_json::Value,
        launch: &serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        for computer in self.computer_sources(cx) {
            if computer.state.entity_id() != source
                && computer.state.read(cx).cloud_sidebar_identity().as_ref() == Some(&scope)
            {
                computer.state.update(cx, |state, cx| {
                    state.note_created_cloud_workspace(workspace, launch, cx);
                    cx.notify();
                });
            }
        }
    }

    /// Layout is shared. Each cloud account has one catalog source even when
    /// several computers are connected to it; merging their independently
    /// refreshed copies could bring archived rows back from a stale computer.
    pub(super) fn sync_computer_sidebar_layout(&mut self, cx: &mut Context<Self>) {
        self.pull_settings(cx);
        let layout = self.settings.sidebar_layout;
        let catalog = self.sidebar_project_spaces(cx);
        self.sidebar_project_catalog = catalog.clone();
        let mut cloud_scopes = HashSet::new();
        if let Some(scope) = self.state.read(cx).cloud_sidebar_catalog_scope() {
            cloud_scopes.insert(scope);
        }
        for workspace in &self.remote_workspaces {
            workspace.shell.update(cx, |shell, cx| {
                shell.sidebar_project_catalog = catalog.clone();
                shell.sidebar_cloud_catalog_owner = shell
                    .state
                    .read(cx)
                    .cloud_sidebar_catalog_scope()
                    .filter(|scope| !cloud_scopes.insert(scope.clone()));
                if shell.settings.sidebar_layout != layout {
                    shell.cancel_sidebar_session_transfer(cx);
                    shell.sidebar_prev_order.clear();
                }
                shell.pull_settings(cx);
                shell.settings.sidebar_layout = layout;
                shell.settings.sidebar_show_working = self.settings.sidebar_show_working;
                if self.sidebar_activity() {
                    shell.settings.sidebar_collapsed_shelves =
                        self.settings.sidebar_collapsed_shelves.clone();
                    shell.pinned_open = self.pinned_open;
                }
            });
        }
    }

    fn render_shared_activity(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        self.sidebar_is_active = self.active_remote_workspace.is_none();
        let mut entries: Vec<_> = self
            .activity_entries_for_filter(None, cx)
            .into_iter()
            .map(|entry| (None, entry))
            .collect();
        self.schedule_activity_wake(cx);
        let computers: Vec<_> = self
            .remote_workspaces
            .iter()
            .enumerate()
            .map(|(index, workspace)| (index, workspace.key.clone(), workspace.shell.clone()))
            .collect();
        for (index, _, shell) in &computers {
            entries.extend(shell.update(cx, |shell, cx| {
                shell.sidebar_is_active = self.active_remote_workspace == Some(*index);
                let entries = shell.activity_entries_for_filter(None, cx);
                shell.schedule_activity_wake(cx);
                entries
                    .into_iter()
                    .map(|entry| (Some(*index), entry))
                    .collect::<Vec<_>>()
            }));
        }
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
                .then_with(|| a.id.cmp(&b.id))
        });
        // Several computers can list the same cloud chat. Use the computer with that chat open
        // so its selection and status stay accurate.
        let preferred_clouds: std::collections::HashMap<String, Option<usize>> = entries
            .iter()
            .filter_map(|(index, entry)| {
                if !entry.id.starts_with(CLOUD_ROW_PREFIX) || *index != self.active_remote_workspace
                {
                    return None;
                }
                let source =
                    index.map_or(&*self, |index| self.remote_workspaces[index].shell.read(cx));
                entry
                    .selected(source, cx)
                    .then(|| (entry.id.clone(), *index))
            })
            .collect();
        let mut seen = HashSet::new();
        entries.retain(|(index, entry)| {
            !entry.id.starts_with(CLOUD_ROW_PREFIX)
                || (preferred_clouds
                    .get(&entry.id)
                    .is_none_or(|preferred| preferred == index)
                    && seen.insert(entry.id.clone()))
        });
        self.computer_navigation.clear();
        let mut visible = HashSet::new();
        let mut settled = 0;
        for (index, entry) in &entries {
            if entry.shelf == zuse_protocol::activity::ActivityShelf::Settled {
                settled += 1;
            }
            let selected = if let Some(index) = index {
                entry.selected(self.remote_workspaces[*index].shell.read(cx), cx)
            } else {
                entry.selected(self, cx)
            };
            if (entry.shelf != zuse_protocol::activity::ActivityShelf::Active && selected)
                || (!self.shelf_collapsed(entry.shelf)
                    && (entry.shelf != zuse_protocol::activity::ActivityShelf::Settled
                        || settled <= self.activity_settled_limit))
            {
                visible.insert((*index, entry.id.clone()));
                self.computer_navigation.push(ComputerChat {
                    computer: index.map_or_else(
                        || "local".into(),
                        |index| self.remote_workspaces[index].key.clone(),
                    ),
                    chat: entry.id.clone(),
                });
            }
        }
        self.computer_jump_slots = Some(
            self.computer_navigation
                .iter()
                .enumerate()
                .filter(|(_, target)| target.computer == "local")
                .map(|(slot, target)| (target.chat.clone(), slot))
                .collect(),
        );
        self.jump_hints = self.computer_jump_hints;
        for (_, key, shell) in &computers {
            shell.update(cx, |shell, _| {
                shell.computer_jump_slots = Some(
                    self.computer_navigation
                        .iter()
                        .enumerate()
                        .filter(|(_, target)| &target.computer == key)
                        .map(|(slot, target)| (target.chat.clone(), slot))
                        .collect(),
                );
                shell.jump_hints = self.computer_jump_hints;
            });
        }
        let rows = entries
            .into_iter()
            .map(|(index, entry)| {
                let row = if let Some(index) = index {
                    self.remote_workspaces[index]
                        .shell
                        .clone()
                        .update(cx, |shell, cx| {
                            shell.render_activity_entry(&entry, &[], theme, cx)
                        })
                } else {
                    self.render_activity_entry(&entry, &[], theme, cx)
                };
                let visible = visible.contains(&(index, entry.id.clone()));
                let row = div()
                    .id(SharedString::from(format!(
                        "activity-computer-{}-{}",
                        index.map_or_else(|| "local".into(), |index| index.to_string()),
                        entry.id
                    )))
                    .child(row)
                    .into_any_element();
                (entry, visible, row)
            })
            .collect();
        let rows = self.render_activity_shelves(rows, theme, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(SIDEBAR_LIST_GAP))
            .children(rows.rows.into_iter().map(|(_, _, row)| row))
            .into_any_element()
    }

    pub(super) fn render_multi_computer_sidebar(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.sync_computer_sidebar_layout(cx);
        if !self.sidebar_activity()
            && self.settings.sidebar_organization == SidebarOrganization::ByProject
        {
            return self.render_shared_projects(theme, cx);
        }
        let groups = if self.sidebar_activity() {
            vec![self.render_shared_activity(theme, cx)]
        } else {
            self.sidebar_is_active = self.active_remote_workspace.is_none();
            self.computer_navigation.clear();
            if !self.local_computer_collapsed {
                self.computer_navigation
                    .extend(
                        self.sidebar_visible_order(cx)
                            .into_iter()
                            .map(|chat| ComputerChat {
                                computer: "local".into(),
                                chat,
                            }),
                    );
            }
            self.computer_jump_slots = Some(
                self.computer_navigation
                    .iter()
                    .enumerate()
                    .map(|(slot, target)| (target.chat.clone(), slot))
                    .collect(),
            );
            self.jump_hints = self.computer_jump_hints;
            let SidebarSessionItems {
                list: local,
                moving_row: moving,
            } = self.render_sidebar_session_items(theme, cx);
            let mut groups = vec![
                div()
                    .id("computer-local-projects")
                    .flex()
                    .flex_col()
                    .child(self.computer_heading(
                        None,
                        "This computer".into(),
                        self.local_computer_collapsed,
                        self.computer_status(cx),
                        theme,
                        cx,
                    ))
                    .when(!self.local_computer_collapsed, |el| {
                        el.child(local).children(moving)
                    })
                    .into_any_element(),
            ];
            // Clone handles first: every row still dispatches to the computer that owns it.
            let computers: Vec<_> = self
                .remote_workspaces
                .iter()
                .enumerate()
                .map(|(index, workspace)| {
                    (
                        index,
                        workspace.label.clone(),
                        workspace.collapsed,
                        workspace.shell.clone(),
                    )
                })
                .collect();
            for (index, label, collapsed, shell) in computers {
                let key = self.remote_workspaces[index].key.clone();
                let (label, status, items, moving) = shell.update(cx, |shell, cx| {
                    shell.pull_settings(cx);
                    let label = {
                        let state = shell.state.read(cx);
                        state
                            .devices
                            .iter()
                            .find(|device| {
                                Some(device.id.as_str()) == state.local_device_id.as_deref()
                            })
                            .map(|device| device.name.clone())
                            .unwrap_or(label)
                    };
                    shell.sidebar_is_active = self.active_remote_workspace == Some(index);
                    let status = shell.computer_status(cx);
                    let offset = self.computer_navigation.len();
                    let order = if collapsed {
                        Vec::new()
                    } else {
                        shell.sidebar_visible_order(cx)
                    };
                    shell.computer_jump_slots = Some(
                        order
                            .iter()
                            .enumerate()
                            .map(|(slot, chat)| (chat.clone(), offset + slot))
                            .collect(),
                    );
                    shell.jump_hints = self.computer_jump_hints;
                    let SidebarSessionItems {
                        list: items,
                        moving_row: moving,
                    } = shell.render_sidebar_session_items(theme, cx);
                    if !collapsed {
                        self.computer_navigation
                            .extend(order.into_iter().map(|chat| ComputerChat {
                                computer: key.clone(),
                                chat,
                            }));
                    }
                    (label, status, items, moving)
                });
                groups.push(
                    div()
                        .id(("computer-remote-projects", index))
                        .debug_selector(move || format!("computer-remote-projects-{index}"))
                        .flex()
                        .flex_col()
                        .child(self.computer_heading(
                            Some(index),
                            label,
                            collapsed,
                            status,
                            theme,
                            cx,
                        ))
                        .when(!collapsed, |el| el.child(items).children(moving))
                        .into_any_element(),
                );
            }
            groups
        };
        let header = self.render_computer_sidebar_header(theme, cx);
        let list = div()
            .id("multi-computer-sidebar-list")
            .debug_selector(|| "multi-computer-sidebar-list".into())
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.sidebar_scroll)
            .px(px(Theme::SPACE_SM))
            .child(self.render_computer_zappers(theme, cx))
            .child(self.render_sidebar_list_heading(theme, cx))
            .children(groups);
        div()
            .w(px(
                (self.sidebar_content_width() - self.workspace_gutter()).max(0.)
            ))
            .h_full()
            .flex()
            .flex_col()
            .child(header)
            .child(
                crate::edge_fade::edge_faded(SIDEBAR_GLASS_FADE_BAND, true, true, list)
                    .fade_overflow_y(&self.sidebar_scroll),
            )
            .child(
                div()
                    .px(px(8.))
                    .h(px(36.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .child(self.render_sidebar_footer_row(theme, cx)),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn computer_connections_reuse_one_window_and_retain_workspace_drafts(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_tokio::init(cx);
            settings::init(settings::UiSettings::default(), dir.path(), cx);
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
        });
        let boot = EngineBootConfig {
            target: None,
            data_dir: dir.path().into(),
            ipc_port: 0,
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None,
            org_id: None,
            workos_client_id: None,
            default_harness: zuse_protocol::HarnessId::Mock,
        };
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
                let local_composer = shell.composer.clone();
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
                assert_eq!(shell.remote_workspaces.len(), 1);
                let remote = shell.remote_workspaces[0].shell.clone();
                remote.update(cx, |shell, cx| {
                    shell.composer.update(cx, |composer, cx| {
                        composer.suggest_prompt("Keep my remote draft", cx)
                    });
                });
                shell.active_remote_workspace = None;
                shell.open_remote_workspace(target, cx);
                assert_eq!(shell.active_remote_workspace, Some(0));
                assert_eq!(shell.remote_workspaces.len(), 1);
                assert_eq!(shell.remote_workspaces[0].shell, remote);
                assert_eq!(shell.state, local_state);
                assert_eq!(shell.composer, local_composer);
                assert!(local_composer.read(cx).has_draft(cx));
                assert!(remote.read(cx).composer.read(cx).has_draft(cx));
                assert_eq!(cx.windows().len(), 1);

                // Remote sync cannot validate a filter belonging to the owner.
                remote.update(cx, |remote, cx| {
                    remote.state.update(cx, |state, _| {
                        state.spaces.clear();
                        state.spaces_synced = true;
                        state.no_project = false;
                    });
                    remote.on_state_changed(&remote.state.clone(), cx);
                    assert_eq!(
                        remote.settings.space_filter.as_deref(),
                        Some("keep-project")
                    );
                });
                assert_eq!(
                    settings::current(cx).space_filter.as_deref(),
                    Some("keep-project")
                );
                shell.pull_settings(cx);
                assert_eq!(shell.settings.space_filter.as_deref(), Some("keep-project"));

                // Deleting the owner's own filtered project still heals it.
                remote.update(cx, |remote, cx| {
                    remote
                        .state
                        .update(cx, |state, _| state.spaces_synced = false)
                });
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

    fn finish_sidebar_view_menu_exit(root: &Entity<Shell>, cx: &mut gpui::VisualTestContext) {
        root.update(cx, |root, cx| {
            // Finish only the visual exit. The test executor does not advance
            // the popup's reap timer between clicks, and closing rows retain
            // debug bounds while intentionally rejecting input.
            assert!(!root.sidebar_view_menu.is_open());
            assert!(root.sidebar_view_menu.is_closing());
            root.sidebar_view_menu = Default::default();
            cx.notify();
        });
    }

    fn seed_computer(shell: &mut Shell, name: &str, cx: &mut Context<Shell>) {
        shell.settings.sidebar_organization = SidebarOrganization::ByProject;
        shell.reduced_motion = true;
        shell.state.update(cx, |state, cx| {
            state.connection = ConnectionStatus::Ready;
            state.workspace_scope = Some(WorkspaceScope::Local);
            state.local_device_id = Some(name.into());
            state.spaces = ["project", "empty"].into_iter().map(|id| serde_json::from_value(serde_json::json!({
                "id": id, "deviceId": name, "path": format!("/{name}/{id}"), "createdAt": Utc::now()
            })).unwrap()).collect();
            state.chats = vec![serde_json::from_value(serde_json::json!({
                "id": format!("{name}-chat"), "title": format!("{name} thread"), "spaceId": "project",
                "deviceId": name, "archived": false, "createdAt": Utc::now()
            })).unwrap()];
            cx.notify();
        });
    }

    #[gpui::test]
    fn computer_picker_opens_a_new_canvas_on_the_owning_engine(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            settings::init(settings::UiSettings::default(), dir.path(), cx);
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
        });
        let window = cx.add_window(|_, cx| {
            let state = cx.new(|_| AppState::new());
            Shell::new(
                state,
                EngineBootConfig {
                    target: None,
                    data_dir: dir.path().into(),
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
        window
            .update(cx, |root, _, cx| {
                seed_computer(root, "local", cx);
                root.state.update(cx, |state, cx| {
                    state.spaces[0].remote_repository = Some("github.com/example/project".into());
                    state.select_space(Some("project".into()), cx);
                });
                root.composer.update(cx, |composer, cx| {
                    composer.suggest_prompt("Keep my local draft", cx)
                });
                let owner = cx.entity().downgrade();
                let boot = root.boot.clone();
                // Like a real paired computer, the remote draws the owner's sidebar.
                let sidebar = root.sidebar_pane.clone();
                let scroll = root.sidebar_scroll.clone();
                let remote = cx.new(|cx| {
                    let state = cx.new(|_| AppState::new());
                    let mut shell = Shell::new(state, boot, cx);
                    shell.sidebar_owner = Some(owner);
                    shell.sidebar_pane = sidebar;
                    shell.sidebar_scroll = scroll;
                    seed_computer(&mut shell, "studio", cx);
                    shell.state.update(cx, |state, cx| {
                        state.spaces[0].remote_repository =
                            Some("github.com/example/project".into());
                        state.select_chat(Some("studio-chat".into()), cx);
                    });
                    shell
                });
                let observation = cx.observe(&remote, |_, _, cx| cx.notify());
                root.remote_workspaces.push(Workspace {
                    key: "paired-studio".into(),
                    label: "Studio".into(),
                    collapsed: false,
                    removed: false,
                    shell: remote,
                    _observation: observation,
                });
                root.sync_computer_choices(cx);
                let picker = root.composer.read(cx).pickers().clone();
                picker.update(cx, |_, cx| {
                    cx.emit(crate::pickers::ComputerPicked("paired-studio".into()))
                });
            })
            .unwrap();
        window
            .update(cx, |root, _, cx| {
                assert_eq!(root.active_remote_workspace, Some(0));
                assert!(!root.composer.read(cx).has_draft(cx));
                let remote = root.remote_workspaces[0].shell.clone();
                assert!(remote.read(cx).composer.read(cx).has_draft(cx));
                remote.read_with(cx, |remote, cx| {
                    let state = remote.state.read(cx);
                    assert!(
                        state.selected_chat.is_none(),
                        "selecting a computer must open a fresh chat"
                    );
                    assert_eq!(state.effective_device_id().as_deref(), Some("studio"));
                    assert_eq!(state.selected_space.as_deref(), Some("project"));
                    assert_eq!(state.chats.len(), 1, "existing chats stay intact");
                    assert!(state.cloud_project.is_none());
                });
                // With no matching checkout, never reuse a coincidentally equal
                // space ID from another engine. An empty computer is still usable.
                remote.update(cx, |remote, cx| {
                    remote.state.update(cx, |state, cx| {
                        state.spaces[0].remote_repository = None;
                        state.chats.clear();
                        cx.notify();
                    });
                });
                let from = remote.read(cx).composer.clone();
                root.open_computer_canvas(
                    "paired-studio".into(),
                    Some("remote:github.com/example/project".into()),
                    from,
                    cx,
                );
                remote.read_with(cx, |remote, cx| {
                    let state = remote.state.read(cx);
                    assert!(state.selected_space.is_none());
                    assert!(state.selected_chat.is_none());
                    assert_eq!(state.effective_device_id().as_deref(), Some("studio"));
                });
                // The remote picker's event returns to the local engine through
                // the shared owner, rather than changing a remote targetDeviceId.
                remote.update(cx, |remote, cx| {
                    let picker = remote.composer.read(cx).pickers().clone();
                    picker.update(cx, |_, cx| {
                        cx.emit(crate::pickers::ComputerPicked("local".into()))
                    });
                });
            })
            .unwrap();
        window
            .update(cx, |root, _, cx| {
                assert_eq!(root.active_remote_workspace, None);
                assert_eq!(
                    root.state.read(cx).effective_device_id().as_deref(),
                    Some("local")
                );
                assert!(root.state.read(cx).selected_chat.is_none());
                assert!(root.composer.read(cx).has_draft(cx));
                assert_eq!(root.state.read(cx).chats.len(), 1);
            })
            .unwrap();
    }

    fn seed_zapper_computer(shell: &mut Shell, name: &str, cx: &mut Context<Shell>) {
        seed_computer(shell, name, cx);
        shell.state.update(cx, |state, _| {
            let (out, _) = tokio::sync::mpsc::channel(16);
            let (_, inbound) = tokio::sync::mpsc::channel(16);
            state.set_test_engine(
                crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(
                    out, inbound,
                ))
                .with_test_capabilities(&[zuse_protocol::zappers::CAPABILITY]),
            );
        });
    }

    #[gpui::test]
    fn only_the_computer_on_screen_captures_its_preview(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_tokio::init_from_handle(cx, runtime.handle().clone());
            settings::init(settings::UiSettings::default(), dir.path(), cx);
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
        });
        let boot = EngineBootConfig {
            target: None,
            data_dir: dir.path().into(),
            ipc_port: 0,
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None,
            org_id: None,
            workos_client_id: None,
            default_harness: zuse_protocol::HarnessId::Mock,
        };
        let watch = |shell: &mut Shell, name: &str, cx: &mut Context<Shell>| {
            seed_zapper_computer(shell, name, cx);
            let chat = format!("{name}-chat");
            shell.active_chat = chat.clone();
            shell
                .state
                .update(cx, |state, _| state.selected_chat = Some(chat));
            let observed = zuse_protocol::desktop::State {
                pid: Some(10),
                window_id: Some(7),
                ..Default::default()
            };
            shell.apply_computer_activity(observed, cx);
        };
        let (host, cx) = cx.add_window_view(|_, cx| {
            let root = cx.new(|cx| {
                let state = cx.new(|_| AppState::new());
                let mut root = Shell::new(state, boot.clone(), cx);
                watch(&mut root, "local", cx);
                for name in ["macbook", "server"] {
                    let owner = cx.entity().downgrade();
                    let sidebar = root.sidebar_pane.clone();
                    let scroll = root.sidebar_scroll.clone();
                    let shell = cx.new(|cx| {
                        let state = cx.new(|_| AppState::new());
                        let mut shell = Shell::new(state, boot.clone(), cx);
                        shell.sidebar_owner = Some(owner);
                        shell.sidebar_pane = sidebar;
                        shell.sidebar_scroll = scroll;
                        watch(&mut shell, name, cx);
                        shell
                    });
                    let observation = cx.observe(&shell, |_, _, cx| cx.notify());
                    root.remote_workspaces.push(Workspace {
                        key: name.into(),
                        label: name.into(),
                        collapsed: false,
                        removed: false,
                        shell,
                        _observation: observation,
                    });
                }
                root
            });
            SidebarHost(root, true)
        });
        let root = host.read_with(cx, |host, _| host.0.clone());
        for on_screen in [None, Some(0), Some(1), None] {
            root.update(cx, |root, cx| {
                root.active_remote_workspace = on_screen;
                cx.notify();
            });
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear();
            });
            let capturing = root.read_with(cx, |root, cx| {
                std::iter::once(root)
                    .chain(root.remote_workspaces.iter().map(|w| w.shell.read(cx)))
                    .map(|shell| {
                        let mut players = shell.computers.values();
                        players.next().unwrap().pane.read(cx).is_active()
                    })
                    .collect::<Vec<_>>()
            });
            let shown = on_screen.map_or(0, |index| index + 1);
            assert_eq!(capturing, [0, 1, 2].map(|shell| shell == shown));
        }
        // The player and its chip both go when the agent's turn ends. A closed
        // player stays closed for that turn only, its end seen or not.
        root.update(cx, |root, cx| {
            use crate::shell::computer::PlayerAction;
            use zuse_protocol::desktop::State;
            let key = root.panel_key(cx);
            let turn = |turn| State {
                turn,
                pid: Some(10),
                window_id: Some(7),
                ..State::default()
            };
            let pane = root.computers[&key].pane.clone();
            root.apply_computer_activity(State::default(), cx);
            assert!(root.computers.is_empty(), "neither a player nor a chip");
            assert!(!pane.read(cx).is_active(), "capture stops");
            for (seen, next) in [(true, 2), (false, 3), (true, 4)] {
                root.apply_computer_activity(turn(next - 1), cx);
                root.computer_action(&key, PlayerAction::Close, cx);
                // Looking at a sibling chat without a window drops the player.
                root.apply_computer_activity(State::default(), cx);
                root.apply_computer_activity(turn(next - 1), cx);
                assert!(!root.computers[&key].visible, "turn {next}");
                if seen {
                    root.apply_computer_activity(State::default(), cx);
                }
                root.apply_computer_activity(turn(next), cx);
                assert!(root.computers[&key].visible, "turn {next}");
            }
        });
    }

    #[gpui::test]
    fn one_sidebar_shows_every_computer_and_routes_chat_selection_to_its_owner(
        cx: &mut TestAppContext,
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_tokio::init_from_handle(cx, runtime.handle().clone());
            settings::init(settings::UiSettings::default(), dir.path(), cx);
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
        });
        let boot = EngineBootConfig {
            target: None,
            data_dir: dir.path().into(),
            ipc_port: 0,
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None,
            org_id: None,
            workos_client_id: None,
            default_harness: zuse_protocol::HarnessId::Mock,
        };
        let (host, cx) = cx.add_window_view(|_, cx| {
            let root = cx.new(|cx| {
                let state = cx.new(|_| AppState::new());
                let mut shell = Shell::new(state, boot.clone(), cx);
                seed_zapper_computer(&mut shell, "local", cx);
                shell
            });
            root.update(cx, |root, cx| {
                for name in ["macbook", "server"] {
                    let owner = cx.entity().downgrade();
                    let sidebar = root.sidebar_pane.clone();
                    let scroll = root.sidebar_scroll.clone();
                    let shell = cx.new(|cx| {
                        let state = cx.new(|_| AppState::new());
                        let mut shell = Shell::new(state, boot.clone(), cx);
                        shell.sidebar_owner = Some(owner);
                        shell.sidebar_pane = sidebar;
                        shell.sidebar_scroll = scroll;
                        seed_zapper_computer(&mut shell, name, cx);
                        shell
                    });
                    let observation = cx.observe(&shell, |_, _, cx| cx.notify());
                    root.remote_workspaces.push(Workspace {
                        key: name.into(),
                        label: name.into(),
                        collapsed: false,
                        removed: false,
                        shell,
                        _observation: observation,
                    });
                }
                root.active_remote_workspace = Some(0);
                cx.notify();
            });
            SidebarHost(root, false)
        });
        let root = host.read_with(cx, |host, _| host.0.clone());
        let redraw = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear();
            })
        };
        redraw(cx);
        for selector in [
            "shared-project:device:local:space:project",
            "shared-project:device:macbook:space:project",
            "shared-project:device:server:space:project",
            "chat-local-chat",
            "chat-macbook-chat",
            "chat-server-chat",
        ] {
            assert!(
                cx.debug_bounds(selector).is_some(),
                "Missing {selector} from the shared sidebar"
            );
        }
        for selector in [
            "computer-checkout-This computer-project",
            "computer-checkout-macbook-project",
            "computer-checkout-server-project",
        ] {
            assert!(cx.debug_bounds(selector).is_none());
        }
        assert!(cx.debug_bounds("sidebar-zappers-label").is_some());
        assert!(cx.debug_bounds("new-zapper").is_some());
        assert!(cx.debug_bounds("sidebar-view-label").is_some());
        let options = cx.debug_bounds("sidebar-view-options").unwrap().center();
        cx.simulate_click(options, gpui::Modifiers::default());
        redraw(cx);
        assert!(cx.debug_bounds("sidebar-view-projects").is_some());
        cx.simulate_click(options, gpui::Modifiers::default());
        redraw(cx);
        finish_sidebar_view_menu_exit(&root, cx);
        redraw(cx);
        for selector in [
            "shared-project:device:local:space:empty",
            "shared-project:device:macbook:space:empty",
            "shared-project:device:server:space:empty",
        ] {
            assert!(
                cx.debug_bounds(selector).is_none(),
                "Empty project: {selector}"
            );
        }
        assert!(cx.debug_bounds("multi-computer-sidebar-list").is_some());
        assert!(cx.debug_bounds("computer-connection-list").is_none());
        assert!(cx.debug_bounds("select-computer-local").is_none());
        let list = cx.debug_bounds("multi-computer-sidebar-list").unwrap();
        let footer = cx.debug_bounds("sidebar-footer-row").unwrap();
        assert!(
            footer.top() - list.bottom() <= px(12.),
            "The list must reach the standard footer without a computer switcher between them"
        );
        assert!(
            cx.debug_bounds("computer-workspaces").is_none(),
            "The bottom switcher must be gone"
        );
        let remote = root.read_with(cx, |root, _| root.remote_workspaces[0].shell.clone());
        // The shared header changes the layout immediately, without
        // changing the saved Standard organization or any computer's state scope.
        let standard = root.read_with(cx, |root, _| {
            (
                root.settings.sidebar_organization,
                root.settings.sidebar_sort,
                root.settings.sidebar_sections_by_profile.clone(),
            )
        });
        root.update(cx, |root, cx| {
            let foreign = remote.read(cx).state.read(cx).chats[0].clone();
            root.state.update(cx, |state, cx| {
                state.chats.push(foreign);
                cx.notify();
            });
        });
        root.update(cx, |root, cx| {
            let now = Utc::now();
            root.state
                .update(cx, |state, _| state.chats[0].last_message_at = Some(now));
            for (index, workspace) in root.remote_workspaces.iter().enumerate() {
                workspace.shell.update(cx, |shell, cx| {
                    shell.state.update(cx, |state, _| {
                        state.chats[0].last_message_at =
                            Some(now - chrono::Duration::hours((index + 1) as i64))
                    });
                });
            }
        });
        let point = cx
            .debug_bounds("sidebar-view-options")
            .expect("shared layout chooser")
            .center();
        cx.simulate_click(point, gpui::Modifiers::default());
        redraw(cx);
        let point = cx
            .debug_bounds("sidebar-layout-activity")
            .expect("Activity choice")
            .center();
        root.read_with(cx, |root, _| {
            assert!(root.sidebar_view_menu.is_open());
        });
        cx.simulate_click(point, gpui::Modifiers::default());
        redraw(cx);
        assert!(
            cx.debug_bounds("shared-project:device:local:space:project")
                .is_none()
        );
        for selector in [
            "activity-row-active-local-chat",
            "activity-row-active-macbook-chat",
            "activity-row-active-server-chat",
        ] {
            assert!(cx.debug_bounds(selector).is_some());
        }
        root.read_with(cx, |root, cx| {
            assert!(root.sidebar_activity());
            assert_eq!(
                settings::current(cx).sidebar_layout,
                root.settings.sidebar_layout
            );
            assert_eq!(
                root.computer_navigation
                    .iter()
                    .map(|target| target.chat.as_str())
                    .collect::<Vec<_>>(),
                vec!["local-chat", "macbook-chat", "server-chat"]
            );
            for (index, workspace) in root.remote_workspaces.iter().enumerate() {
                let child = workspace.shell.read(cx);
                assert!(child.sidebar_activity());
                assert_eq!(
                    child.settings.sidebar_organization,
                    SidebarOrganization::ByProject
                );
                assert_eq!(
                    child
                        .computer_jump_slots
                        .as_ref()
                        .unwrap()
                        .get(&format!("{}-chat", workspace.key)),
                    Some(&(index + 1))
                );
                assert_ne!(child.state, root.state);
                assert_ne!(
                    child.active_sidebar_pin_profile_key(cx),
                    root.active_sidebar_pin_profile_key(cx)
                );
            }
        });
        // A quiet child row moves to the shared lower shelf; the default
        // collapsed shelf excludes it from the shared keyboard projection.
        remote.update(cx, |shell, cx| {
            shell.state.update(cx, |state, cx| {
                state.apply_sidebar_preferences(zuse_protocol::SidebarPreferencesState {
                    initialized: true,
                    attention: vec![zuse_protocol::AttentionEntry {
                        target: zuse_protocol::AttentionTarget::thread("macbook-chat"),
                        policy: zuse_protocol::AttentionPolicy::Settled {
                            change_id: "shelf-test".into(),
                        },
                    }],
                    ..Default::default()
                });
                cx.notify();
            });
        });
        redraw(cx);
        assert!(
            cx.debug_bounds("activity-row-settled-macbook-chat")
                .is_none()
        );
        root.read_with(cx, |root, _| {
            assert_eq!(
                root.computer_navigation
                    .iter()
                    .map(|target| target.chat.as_str())
                    .collect::<Vec<_>>(),
                vec!["local-chat", "server-chat"]
            )
        });
        remote.update(cx, |shell, cx| {
            shell.toggle_activity_shelf(zuse_protocol::activity::ActivityShelf::Settled, cx);
        });
        redraw(cx);
        assert!(
            cx.debug_bounds("activity-row-settled-macbook-chat")
                .is_some()
        );
        root.read_with(cx, |root, cx| {
            assert_eq!(root.computer_navigation.last().unwrap().computer, "macbook");
            assert!(
                root.state
                    .read(cx)
                    .attention_view()
                    .own_state("macbook-chat", Utc::now())
                    != remote
                        .read(cx)
                        .state
                        .read(cx)
                        .attention_view()
                        .own_state("macbook-chat", Utc::now())
            );
        });
        remote.update(cx, |shell, cx| {
            shell.toggle_activity_shelf(zuse_protocol::activity::ActivityShelf::Settled, cx);
            shell.state.update(cx, |state, cx| {
                state.apply_sidebar_preferences(zuse_protocol::SidebarPreferencesState {
                    ..Default::default()
                });
                cx.notify();
            });
        });
        redraw(cx);
        // Keyboard slots use the shared shelves and still open
        // the owning shell, even while a different computer is active.
        root.update(cx, |root, cx| {
            assert!(root.navigate_computer_chat(true, Some(2), cx));
        });
        redraw(cx);
        root.read_with(cx, |root, cx| {
            assert_eq!(root.active_remote_workspace, Some(1));
            assert_eq!(
                root.remote_workspaces[1]
                    .shell
                    .read(cx)
                    .state
                    .read(cx)
                    .selected_chat
                    .as_deref(),
                Some("server-chat")
            );
            assert_ne!(
                root.state.read(cx).selected_chat.as_deref(),
                Some("server-chat")
            );
        });
        // Saved computer collapse state cannot hide rows in the unified Activity list.
        root.update(cx, |root, cx| {
            root.local_computer_collapsed = true;
            root.remote_workspaces[0].collapsed = true;
            cx.notify();
        });
        redraw(cx);
        assert!(
            cx.debug_bounds("activity-row-active-macbook-chat")
                .is_some()
        );
        assert!(cx.debug_bounds("activity-row-active-local-chat").is_some());
        for selector in [
            "local-computer-heading",
            "remote-computer-0-heading",
            "remote-computer-1-heading",
        ] {
            assert!(
                cx.debug_bounds(selector).is_none(),
                "Activity must not group by computer"
            );
        }
        let local = cx.debug_bounds("activity-row-active-local-chat").unwrap();
        let macbook = cx.debug_bounds("activity-row-active-macbook-chat").unwrap();
        let server = cx.debug_bounds("activity-row-active-server-chat").unwrap();
        assert!(local.top() < macbook.top() && macbook.top() < server.top());
        root.read_with(cx, |root, _| {
            assert_eq!(
                root.computer_navigation
                    .iter()
                    .map(|target| target.chat.as_str())
                    .collect::<Vec<_>>(),
                vec!["local-chat", "macbook-chat", "server-chat"]
            );
        });
        // A newer remote thread moves ahead of the local thread in both display and shortcuts.
        root.update(cx, |root, cx| {
            root.remote_workspaces[1].shell.update(cx, |shell, cx| {
                shell.state.update(cx, |state, cx| {
                    state.chats[0].last_message_at = Some(Utc::now() + chrono::Duration::hours(1));
                    cx.notify();
                });
            });
        });
        redraw(cx);
        assert!(
            cx.debug_bounds("activity-row-active-server-chat")
                .unwrap()
                .top()
                < cx.debug_bounds("activity-row-active-local-chat")
                    .unwrap()
                    .top()
        );
        root.read_with(cx, |root, _| {
            assert_eq!(root.computer_navigation[0].computer, "server")
        });
        // One repository filter must include checkouts on every computer, even with different space ids.
        root.update(cx, |root, cx| {
            root.state.update(cx, |state, _| {
                state.spaces[0].repository_id = Some("activity-filter-repo".into())
            });
            for (index, workspace) in root.remote_workspaces.iter().enumerate() {
                workspace.shell.update(cx, |shell, cx| {
                    shell.state.update(cx, |state, _| {
                        let id = format!("activity-checkout-{index}");
                        state.spaces[0].id = id.clone();
                        state.spaces[0].repository_id = Some(
                            if index == 0 {
                                "activity-filter-repo"
                            } else {
                                "other-repo"
                            }
                            .into(),
                        );
                        state.chats[0].space_id = Some(id);
                    });
                });
            }
            root.set_space_filter(Some("project".into()), cx);
        });
        redraw(cx);
        root.read_with(cx, |root, _| {
            assert_eq!(
                root.computer_navigation
                    .iter()
                    .map(|target| target.chat.as_str())
                    .collect::<Vec<_>>(),
                vec!["local-chat", "macbook-chat"],
                "A project filter must span matching remote checkouts"
            );
        });
        root.update(cx, |root, cx| {
            root.set_space_filter(None, cx);
            for workspace in &root.remote_workspaces {
                workspace.shell.update(cx, |shell, cx| {
                    shell.state.update(cx, |state, _| {
                        state.spaces[0].id = "project".into();
                        state.spaces[0].repository_id = None;
                        state.chats[0].space_id = Some("project".into());
                    });
                });
            }
            root.state
                .update(cx, |state, _| state.spaces[0].repository_id = None);
        });
        finish_sidebar_view_menu_exit(&root, cx);
        redraw(cx);
        let point = cx
            .debug_bounds("sidebar-view-options")
            .expect("Activity layout chooser")
            .center();
        cx.simulate_click(point, gpui::Modifiers::default());
        redraw(cx);
        let point = cx
            .debug_bounds("sidebar-layout-standard")
            .expect("Standard choice")
            .center();
        root.read_with(cx, |root, _| {
            assert!(root.sidebar_view_menu.is_open());
        });
        cx.simulate_click(point, gpui::Modifiers::default());
        redraw(cx);
        assert!(
            cx.debug_bounds("shared-project:device:local:space:project")
                .is_some()
        );
        assert!(cx.debug_bounds("chat-macbook-chat").is_some());
        root.update(cx, |root, cx| {
            assert!(!root.sidebar_activity());
            assert_eq!(
                (
                    root.settings.sidebar_organization,
                    root.settings.sidebar_sort,
                    root.settings.sidebar_sections_by_profile.clone()
                ),
                standard
            );
            for workspace in &root.remote_workspaces {
                assert!(!workspace.shell.read(cx).sidebar_activity());
            }
            root.remote_workspaces[0].collapsed = false;
            root.active_remote_workspace = Some(0);
            cx.notify();
        });
        root.update(cx, |root, cx| {
            assert_eq!(root.sidebar_pane, remote.read(cx).sidebar_pane);
            assert_ne!(
                root.active_sidebar_pin_profile_key(cx),
                remote.read(cx).active_sidebar_pin_profile_key(cx)
            );
            let rows = root.render_active_rows(&Theme::default(), cx);
            assert!(
                rows.rows.iter().all(|(key, _, _)| key != "g:project:empty"),
                "Projects without chats must stay hidden"
            );
            // Synced registries can already contain another computer's chats.
            // Each computer section must show only that computer's rows.
            let foreign = remote.read(cx).state.read(cx).chats[0].clone();
            root.state.update(cx, |state, cx| {
                state.chats.push(foreign);
                cx.notify();
            });
            let state = root.state.read(cx);
            let visible = root.computer_sidebar_chats(state, Utc::now(), None, cx);
            assert_eq!(visible.len(), 1);
            assert_eq!(visible[0].1.id, "local-chat");
        });
        root.update(cx, |root, cx| {
            root.state.update(cx, |state, cx| {
                state.spaces[0].repository_id = Some("shared-fixture".into());
                cx.notify();
            });
            let shared = root.remote_workspaces[0].shell.clone();
            shared.update(cx, |shell, cx| {
                shell.state.update(cx, |state, cx| {
                    state.spaces[0].repository_id = Some("shared-fixture".into());
                    state.chats[0].last_message_at = Some(Utc::now() + chrono::Duration::hours(1));
                    cx.notify();
                })
            });
            // Stale computer/check-out collapse settings must not hide unified rows.
            root.local_computer_collapsed = true;
            root.remote_workspaces[0].collapsed = true;
            root.sidebar_collapsed_groups
                .insert("project:repo:shared-fixture".into());
            shared.update(cx, |shell, cx| {
                shell
                    .sidebar_collapsed_groups
                    .insert("project:repo:shared-fixture".into());
                let peek = shell.chat_peek("macbook-chat", None, "now", cx).unwrap();
                assert!(matches!(
                    peek.place,
                    super::super::chat_peek::PeekPlace::Local { device: Some(_) }
                ));
            });
            shared.update(cx, |shell, cx| {
                shell.state.update(cx, |state, _| {
                    state.apply_sidebar_preferences(zuse_protocol::SidebarPreferencesState {
                        initialized: true,
                        attention: vec![zuse_protocol::AttentionEntry {
                            target: zuse_protocol::AttentionTarget::thread("macbook-chat"),
                            policy: zuse_protocol::AttentionPolicy::Settled {
                                change_id: "quiet".into(),
                            },
                        }],
                        ..Default::default()
                    });
                });
            });
            let quiet = root.global_thread_matches("is:quiet", 20, cx).unwrap();
            assert_eq!(
                quiet,
                vec![ComputerChat {
                    computer: "macbook".into(),
                    chat: "macbook-chat".into()
                }]
            );
            assert_eq!(root.global_thread_matches("", 20, cx).unwrap().len(), 2);
            assert_eq!(
                root.global_thread_matches("is:active", 20, cx)
                    .unwrap()
                    .len(),
                2
            );
            shared.update(cx, |shell, cx| {
                shell.state.update(cx, |state, _| {
                    state.apply_sidebar_preferences(zuse_protocol::SidebarPreferencesState {
                        revision: 1,
                        ..Default::default()
                    });
                });
            });
            let matches = root.global_thread_matches("macbook", 20, cx).unwrap();
            assert_eq!(matches.len(), 1);
            assert_eq!(matches[0].computer, "macbook");
            assert_eq!(
                root.global_thread_matches("thread", 20, cx).unwrap().len(),
                3
            );
        });
        redraw(cx);
        assert!(
            cx.debug_bounds("shared-project:repo:shared-fixture")
                .is_some()
        );
        root.read_with(cx, |root, _| {
            assert_eq!(
                root.computer_navigation
                    .iter()
                    .map(|target| target.chat.as_str())
                    .collect::<Vec<_>>(),
                vec!["macbook-chat", "local-chat", "server-chat"]
            );
        });
        assert!(
            cx.debug_bounds("chat-macbook-chat").unwrap().top()
                < cx.debug_bounds("chat-local-chat").unwrap().top()
        );
        // Pagination belongs to the merged project, not each checkout.
        root.update(cx, |root, cx| {
            for source in root.computer_sources(cx).into_iter().take(2) {
                source.state.update(cx, |state, cx| {
                    let original = state
                        .chats
                        .iter()
                        .find(|chat| {
                            Some(chat.device_id.as_str()) == state.local_device_id.as_deref()
                        })
                        .unwrap()
                        .clone();
                    for index in 0..3 {
                        let mut chat = original.clone();
                        chat.id = format!("{}-extra-{index}", source.key);
                        chat.last_message_at =
                            Some(Utc::now() + chrono::Duration::hours(index + 2));
                        state.chats.push(chat);
                    }
                    cx.notify();
                });
            }
        });
        redraw(cx);
        root.read_with(cx, |root, _| assert_eq!(root.computer_navigation.len(), 5)); // Four project rows + server.
        assert!(
            cx.debug_bounds("sidebar-show-more:shared-preview")
                .is_none()
        );
        let more = cx
            .debug_bounds("sidebar-show-more:shared:repo:shared-fixture")
            .unwrap()
            .center();
        cx.simulate_click(more, gpui::Modifiers::default());
        redraw(cx);
        root.read_with(cx, |root, _| assert_eq!(root.computer_navigation.len(), 9));
        // Zappers share the scroll area now; expanding the project can put its footer
        // below the viewport. Bring the actual control into view before clicking it.
        let less_bounds = cx
            .debug_bounds("sidebar-show-more:shared:repo:shared-fixture")
            .unwrap();
        root.update(cx, |root, cx| {
            let viewport = root.sidebar_scroll.bounds();
            let offset = root.sidebar_scroll.offset();
            let delta = (less_bounds.bottom() - viewport.bottom() + px(8.)).max(px(0.));
            root.sidebar_scroll
                .set_offset(gpui::point(offset.x, offset.y - delta));
            cx.notify();
        });
        redraw(cx);
        let less = cx
            .debug_bounds("sidebar-show-more:shared:repo:shared-fixture")
            .unwrap()
            .center();
        root.read_with(cx, |root, _| {
            assert!(root.sidebar_scroll.bounds().contains(&less))
        });
        cx.simulate_click(less, gpui::Modifiers::default());
        redraw(cx);
        root.read_with(cx, |root, _| assert_eq!(root.computer_navigation.len(), 5));
        root.update(cx, |root, cx| {
            root.sidebar_scroll.set_offset(gpui::point(px(0.), px(0.)));
            cx.notify();
        });
        root.update(cx, |root, cx| {
            for source in root.computer_sources(cx).into_iter().take(2) {
                source.state.update(cx, |state, cx| {
                    state.chats.retain(|chat| !chat.id.contains("-extra-"));
                    cx.notify();
                });
            }
        });
        redraw(cx);
        let point = cx.debug_bounds("chat-server-chat").unwrap().center();
        cx.simulate_click(point, gpui::Modifiers::default());
        root.read_with(cx, |root, cx| {
            assert_eq!(root.active_remote_workspace, Some(1));
            assert_eq!(
                root.remote_workspaces[1]
                    .shell
                    .read(cx)
                    .state
                    .read(cx)
                    .selected_chat
                    .as_deref(),
                Some("server-chat")
            );
            assert_ne!(
                root.state.read(cx).selected_chat.as_deref(),
                Some("server-chat")
            );
        });
        redraw(cx);
        let point = cx.debug_bounds("chat-local-chat").unwrap().center();
        cx.simulate_click(point, gpui::Modifiers::default());
        root.read_with(cx, |root, cx| {
            assert_eq!(root.active_remote_workspace, None);
            assert_eq!(
                root.state.read(cx).selected_chat.as_deref(),
                Some("local-chat")
            );
            assert_eq!(
                root.remote_workspaces[1]
                    .shell
                    .read(cx)
                    .state
                    .read(cx)
                    .selected_chat
                    .as_deref(),
                Some("server-chat")
            );
        });
        // A computer going offline retains its cached projects and chats beside the others.
        remote.update(cx, |remote, cx| {
            remote.state.update(cx, |state, cx| {
                state.connection = ConnectionStatus::Failed("Disconnected".into());
                cx.notify();
            })
        });
        redraw(cx);
        assert!(cx.debug_bounds("chat-macbook-chat").is_some());
        let heading = cx
            .debug_bounds("shared-project:repo:shared-fixture")
            .unwrap();
        cx.simulate_click(
            gpui::point(heading.left() + px(80.), heading.top() + px(12.)),
            gpui::Modifiers::default(),
        );
        redraw(cx);
        root.read_with(cx, |root, _| {
            assert!(
                root.sidebar_collapsed_groups
                    .contains("shared:repo:shared-fixture")
            );
        });
        root.read_with(cx, |root, _| {
            assert!(
                !root
                    .computer_navigation
                    .iter()
                    .any(|target| target.chat == "macbook-chat")
            )
        });
        assert!(cx.debug_bounds("chat-local-chat").is_none());
        assert!(cx.debug_bounds("chat-macbook-chat").is_none());
        assert!(cx.debug_bounds("chat-server-chat").is_some());
        cx.simulate_click(
            gpui::point(heading.left() + px(80.), heading.top() + px(12.)),
            gpui::Modifiers::default(),
        );
        redraw(cx);
        assert!(cx.debug_bounds("chat-local-chat").is_some());
        assert!(cx.debug_bounds("chat-macbook-chat").is_some());
        // Exercise the production Shell renderer too: an offline selected
        // computer must never replace the shared sidebar with its error gate.
        root.update(cx, |root, cx| {
            root.active_remote_workspace = Some(0);
            cx.notify();
        });
        host.update(cx, |host, cx| {
            host.1 = true;
            cx.notify();
        });
        redraw(cx);
        assert!(cx.debug_bounds("multi-computer-sidebar-list").is_some());
        assert!(cx.debug_bounds("chat-local-chat").is_some());
        assert!(cx.debug_bounds("chat-server-chat").is_some());
        // The same controls must survive the device and flat list layouts too.
        for organization in [
            SidebarOrganization::ByDevice,
            SidebarOrganization::InOneList,
        ] {
            root.update(cx, |root, cx| {
                root.settings.sidebar_organization = organization;
                root.schedule_save(cx);
                cx.notify();
            });
            redraw(cx);
            assert!(cx.debug_bounds("sidebar-view-label").is_some());
            assert!(cx.debug_bounds("sidebar-view-options").is_some());
            assert!(cx.debug_bounds("sidebar-zappers-label").is_some());
            root.read_with(cx, |root, cx| {
                for workspace in &root.remote_workspaces {
                    assert_eq!(
                        workspace.shell.read(cx).settings.sidebar_organization,
                        organization
                    );
                }
            });
        }
        root.update(cx, |root, cx| {
            root.settings.sidebar_organization = SidebarOrganization::ByProject;
            root.schedule_save(cx);
            cx.notify();
        });
        redraw(cx);
        let reveal_chat = |selector, cx: &mut gpui::VisualTestContext| {
            // The full shell has a shorter viewport than the sidebar-only host.
            // A debug selector also reports rows clipped below its scroll area.
            let row = cx.debug_bounds(selector).unwrap();
            root.update(cx, |root, cx| {
                let viewport = root.sidebar_scroll.bounds();
                let offset = root.sidebar_scroll.offset();
                let delta = row.center().y - viewport.center().y;
                let y = (offset.y - delta).clamp(-root.sidebar_scroll.max_offset().y, px(0.));
                root.sidebar_scroll.set_offset(gpui::point(offset.x, y));
                cx.notify();
            });
            redraw(cx);
            let point = cx.debug_bounds(selector).unwrap().center();
            root.read_with(cx, |root, _| {
                assert!(root.sidebar_scroll.bounds().contains(&point));
            });
            point
        };
        let point = reveal_chat("chat-local-chat", cx);
        cx.simulate_click(point, gpui::Modifiers::default());
        redraw(cx);
        root.read_with(cx, |root, _| assert_eq!(root.active_remote_workspace, None));
        assert!(cx.debug_bounds("multi-computer-sidebar-list").is_some());
        let point = reveal_chat("chat-server-chat", cx);
        cx.simulate_click(point, gpui::Modifiers::default());
        redraw(cx);
        root.read_with(cx, |root, _| {
            assert_eq!(root.active_remote_workspace, Some(1))
        });
        assert!(cx.debug_bounds("multi-computer-sidebar-list").is_some());
        assert!(cx.debug_bounds("chat-local-chat").is_some());
        // Alternate routes and fresh pairing links cannot duplicate this
        // computer or replace an already-open remote computer's draft.
        root.update(cx, |root, cx| {
            let original_server = root.remote_workspaces[1].shell.clone();
            original_server.update(cx, |server, cx| {
                server.composer.update(cx, |composer, cx| {
                    composer.suggest_prompt("Keep this remote draft", cx)
                })
            });
            for (name, expected) in [("local", None), ("server", Some(1))] {
                let boot = root.boot.clone();
                let duplicate = cx.new(|cx| {
                    let state = cx.new(|_| AppState::new());
                    let mut shell = Shell::new(state, boot, cx);
                    seed_zapper_computer(&mut shell, name, cx);
                    shell
                });
                let observation = cx.observe(&duplicate, |_, _, cx| cx.notify());
                root.remote_workspaces.push(Workspace {
                    key: format!("alternate-{name}"),
                    label: name.into(),
                    collapsed: false,
                    removed: false,
                    shell: duplicate,
                    _observation: observation,
                });
                root.active_remote_workspace = Some(2);
                root.reconcile_computer_identities(cx);
                assert_eq!(root.remote_workspaces.len(), 2);
                assert_eq!(root.active_remote_workspace, expected);
                assert_eq!(root.remote_workspaces[1].shell, original_server);
            }
            assert!(original_server.read(cx).composer.read(cx).has_draft(cx));
            assert!(root.navigate_computer_chat(true, None, cx));
            assert_eq!(root.active_remote_workspace, Some(0));
            assert!(root.navigate_computer_chat(true, Some(2), cx));
            assert_eq!(root.active_remote_workspace, Some(1));
            assert!(original_server.read(cx).composer.read(cx).has_draft(cx));
        });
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

    fn menu_click(selector: &'static str, cx: &mut gpui::VisualTestContext) {
        menu_redraw(cx);
        let point = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("Missing {selector}"))
            .center();
        cx.simulate_click(point, gpui::Modifiers::default());
        menu_redraw(cx);
    }

    fn prompt(shell: &Entity<Shell>, cx: &mut gpui::VisualTestContext) -> String {
        shell.read_with(cx, |shell, cx| {
            shell.composer.read(cx).input.read(cx).text().to_owned()
        })
    }

    fn rendered_chips(shell: &Entity<Shell>, cx: &mut gpui::VisualTestContext) -> Vec<String> {
        shell.read_with(cx, |shell, cx| {
            shell.composer.read(cx).input.read(cx).chips_for_test()
        })
    }

    fn focus_prompt(shell: &Entity<Shell>, cx: &mut gpui::VisualTestContext) {
        let input = shell.read_with(cx, |shell, cx| {
            shell.composer.read(cx).input.read(cx).focus_handle(cx)
        });
        cx.update(|window, cx| window.focus(&input, cx));
    }

    fn composer_menu_fixture(
        cx: &mut TestAppContext,
    ) -> (
        tempfile::TempDir,
        Entity<Shell>,
        Entity<Shell>,
        &mut gpui::VisualTestContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            settings::init(settings::UiSettings::default(), dir.path(), cx);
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
        let boot = EngineBootConfig {
            target: None,
            data_dir: dir.path().into(),
            ipc_port: 0,
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None,
            org_id: None,
            workos_client_id: None,
            default_harness: zuse_protocol::HarnessId::Mock,
        };
        let seed = |shell: &mut Shell, name: &str, device: &str, cx: &mut Context<Shell>| {
            seed_computer(shell, name, cx);
            shell.state.update(cx, |state, _| {
                state.devices = vec![
                    serde_json::from_value(serde_json::json!({
                        "id": name, "name": device, "platform": "linux", "lastSeenAt": null
                    }))
                    .unwrap(),
                ];
            });
        };
        let (host, cx) = cx.add_window_view(|_, cx| {
            let root = cx.new(|cx| {
                let state = cx.new(|_| AppState::new());
                let mut shell = Shell::new(state, boot.clone(), cx);
                seed(&mut shell, "local", "Laptop", cx);
                shell
            });
            root.update(cx, |root, cx| {
                for (name, device) in [("macbook", "MacBook"), ("server", "Server")] {
                    let owner = cx.entity().downgrade();
                    let sidebar = root.sidebar_pane.clone();
                    let scroll = root.sidebar_scroll.clone();
                    let shell = cx.new(|cx| {
                        let state = cx.new(|_| AppState::new());
                        let mut shell = Shell::new(state, boot.clone(), cx);
                        shell.sidebar_owner = Some(owner);
                        shell.sidebar_pane = sidebar;
                        shell.sidebar_scroll = scroll;
                        seed(&mut shell, name, device, cx);
                        shell
                    });
                    let observation = cx.observe(&shell, |_, _, cx| cx.notify());
                    root.remote_workspaces.push(Workspace {
                        key: name.into(),
                        label: format!("http://{name}:27657"),
                        collapsed: false,
                        removed: false,
                        shell,
                        _observation: observation,
                    });
                }
            });
            SidebarHost(root, true)
        });
        let root = host.read_with(cx, |host, _| host.0.clone());
        let server = root.read_with(cx, |root, _| root.remote_workspaces[1].shell.clone());
        menu_redraw(cx);
        focus_prompt(&root, cx);
        cx.simulate_input("Carry this prompt");
        (dir, root, server, cx)
    }

    #[gpui::test]
    fn shared_sidebar_filters_and_counts_all_computers(cx: &mut TestAppContext) {
        let (_dir, root, server, cx) = composer_menu_fixture(cx);
        root.update(cx, |root, cx| {
            root.state.update(cx, |state, _| {
                state.spaces[0].repository_id = Some("shared-repository".into());
            });
            server.update(cx, |server, cx| {
                server.state.update(cx, |state, _| {
                    state.spaces[0].id = "server-checkout".into();
                    state.spaces[0].repository_id = Some("shared-repository".into());
                    state.chats[0].space_id = Some("server-checkout".into());
                    state.sessions = vec![
                        serde_json::from_value(serde_json::json!({
                            "chatId": "server-chat", "deviceId": "server", "status": "working",
                            "startedAt": Utc::now(), "updatedAt": Utc::now()
                        }))
                        .unwrap(),
                    ];
                });
            });
            let filter = project_filter_id(&root.state.read(cx).spaces[0]);
            root.set_space_filter(Some(filter), cx);
            root.sync_computer_sidebar_layout(cx);
            root.sidebar_project_catalog.clear();
            assert!(
                !root.sidebar_filter_is_missing(root.settings.space_filter.as_deref().unwrap(), cx),
                "The owner's live spaces must win over an unrefreshed catalog"
            );
            root.sync_computer_sidebar_layout(cx);
            assert_eq!(
                root.sidebar_working_count(cx),
                1,
                "The footer includes a remote agent"
            );
            let workspaces = std::mem::take(&mut root.remote_workspaces);
            let remote_chat = server.read(cx).state.read(cx).chats[0].clone();
            let remote_session = server.read(cx).state.read(cx).sessions[0].clone();
            let remote_space = server.read(cx).state.read(cx).spaces[0].clone();
            root.state.update(cx, |state, _| {
                state.chats.push(remote_chat);
                state.sessions.push(remote_session);
                state.spaces.push(remote_space);
            });
            assert_eq!(
                root.sidebar_working_count(cx),
                1,
                "A standalone sidebar counts its synced remote rows"
            );
            root.state.update(cx, |state, _| {
                state.chats.retain(|c| c.id != "server-chat");
                state.sessions.clear();
                state.spaces.retain(|s| s.id != "server-checkout");
            });
            root.remote_workspaces = workspaces;

            let ids = root
                .computer_sidebar_chats(
                    root.state.read(cx),
                    Utc::now(),
                    root.settings.space_filter.as_deref(),
                    cx,
                )
                .iter()
                .map(|(_, chat)| chat.id.as_str())
                .collect::<Vec<_>>();
            assert_eq!(ids, ["local-chat"]);
            server.read_with(cx, |server, cx| {
                let ids = server
                    .computer_sidebar_chats(
                        server.state.read(cx),
                        Utc::now(),
                        root.settings.space_filter.as_deref(),
                        cx,
                    )
                    .iter()
                    .map(|(_, chat)| chat.id.as_str())
                    .collect::<Vec<_>>();
                assert_eq!(
                    ids,
                    ["server-chat"],
                    "A repository filter matches a different checkout ID"
                );
            });
            // The same space ID can exist on different computers without identifying the same project.
            let remote_only = project_filter_id(&server.read(cx).state.read(cx).spaces[1]);
            assert_eq!(
                root.sidebar_filter_space(&remote_only, cx)
                    .unwrap()
                    .device_id,
                "server"
            );
            assert!(
                root.computer_sidebar_chats(
                    root.state.read(cx),
                    Utc::now(),
                    Some(&remote_only),
                    cx
                )
                .is_empty()
            );
            root.set_space_filter(None, cx);
            root.settings.sidebar_organization = SidebarOrganization::InOneList;
            root.schedule_save(cx);
            server.update(cx, |server, cx| {
                server.state.update(cx, |state, _| {
                    state.spaces[1].name = Some("Remote only".into())
                });
            });
        });
        menu_redraw(cx);
        menu_click("spaces-filter-button", cx);
        cx.simulate_input("Remote only");
        menu_redraw(cx);
        menu_click("spaces-menu-row-0", cx);
        root.read_with(cx, |root, cx| {
            let selected = root
                .sidebar_filter_space(root.settings.space_filter.as_deref().unwrap(), cx)
                .unwrap();
            assert_eq!(
                (selected.device_id.as_str(), selected.id.as_str()),
                ("server", "empty"),
                "The project picker must include projects that exist only on another computer"
            );
            assert_eq!(
                root.active_remote_workspace,
                Some(1),
                "Selecting a filter on a canvas must change the destination before Send"
            );
            assert_eq!(
                server.read(cx).state.read(cx).selected_space.as_deref(),
                Some("empty")
            );
        });
        root.update(cx, |root, cx| root.open_new_session(None, cx));
        menu_redraw(cx);
        root.read_with(cx, |root, cx| {
            assert_eq!(root.active_remote_workspace, Some(1));
            assert_eq!(
                server.read(cx).state.read(cx).selected_space.as_deref(),
                Some("empty")
            );
            assert!(
                server.read(cx).composer.read(cx).has_draft(cx),
                "The selected computer preserves the canvas draft"
            );
        });
        // Changing a filter while a chat is open must keep that chat in front.
        server.update(cx, |server, cx| {
            server.state.update(cx, |state, _| {
                state.selected_chat = Some("server-chat".into())
            })
        });
        let local_filter = root.read_with(cx, |root, cx| {
            project_filter_id(&root.state.read(cx).spaces[1])
        });
        root.update(cx, |root, cx| {
            root.set_space_filter(Some(local_filter.clone()), cx)
        });
        menu_redraw(cx);
        root.read_with(cx, |root, _| {
            assert_eq!(root.active_remote_workspace, Some(1))
        });
        // On a canvas the same selection must change the destination before Send.
        server.update(cx, |server, cx| {
            server
                .state
                .update(cx, |state, _| state.selected_chat = None)
        });
        root.update(cx, |root, cx| root.set_space_filter(Some(local_filter), cx));
        menu_redraw(cx);
        root.read_with(cx, |root, cx| {
            assert_eq!(root.active_remote_workspace, None);
            assert_eq!(root.state.read(cx).selected_space.as_deref(), Some("empty"));
            assert!(root.composer.read(cx).has_draft(cx));
        });
        server.update(cx, |server, cx| server.land_in_space("empty".into(), cx));
        menu_redraw(cx);
        root.read_with(cx, |root, cx| {
            let chosen = root
                .sidebar_filter_space(root.settings.space_filter.as_deref().unwrap(), cx)
                .unwrap();
            assert_eq!(
                chosen.device_id, "server",
                "Raw space producers must preserve their originating computer"
            );
        });
    }

    #[gpui::test]
    fn zappers_remain_reachable_across_computers_and_archived_rows_leave(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        cx.update(|cx| gpui_tokio::init_from_handle(cx, runtime.handle().clone()));
        let (_dir, root, server, cx) = composer_menu_fixture(cx);
        for (shell, name) in [(&root, "local"), (&server, "server")] {
            shell.update(cx, |shell, cx| {
                seed_zapper_computer(shell, name, cx);
                shell.state.update(cx, |state, _| {
                    let zapper: zuse_protocol::zappers::Zapper = serde_json::from_value(serde_json::json!({
                        "id": name, "revision": 1, "status": "active",
                        "coordinatorChatId": format!("zapper-{name}-0"), "previousCoordinatorChats": [],
                        "workers": [], "decisions": [{"id": "decision", "question": "Continue?", "answer": null}],
                        "config": {"name": name, "purpose": "", "homeDeviceId": name,
                            "repositories": [], "workerDeviceId": name,
                            "coordinatorModel": {"harness": "mock", "model": null},
                            "maxConcurrentWorkers": 1, "maxFollowups": 3}
                    })).unwrap();
                    let mut coordinator = state.chats[0].clone();
                    coordinator.id = zapper.coordinator_chat_id.clone();
                    state.chats.push(coordinator);
                    let mut archived = zapper.clone();
                    archived.id = format!("archived-{name}");
                    archived.status = zuse_protocol::zappers::ZapperStatus::Archived;
                    state.sessions = vec![serde_json::from_value(serde_json::json!({
                        "chatId": zapper.coordinator_chat_id, "deviceId": name, "status": "working",
                        "startedAt": Utc::now(), "updatedAt": Utc::now()
                    })).unwrap()];
                    state.zappers = vec![zapper, archived];
                });
            });
        }
        for active in [None, Some(1)] {
            root.update(cx, |root, cx| {
                root.active_remote_workspace = active;
                cx.notify();
            });
            menu_redraw(cx);
            for selector in [
                "sidebar-zapper-local",
                "sidebar-zapper-server",
                "sidebar-zapper-attention-server",
            ] {
                assert!(cx.debug_bounds(selector).is_some(), "Missing {selector}");
            }
            assert!(cx.debug_bounds("sidebar-zapper-archived-local").is_none());
            assert!(cx.debug_bounds("sidebar-zapper-archived-server").is_none());
            let heading = cx.debug_bounds("sidebar-zappers-label").unwrap();
            let local = cx.debug_bounds("sidebar-zapper-local").unwrap();
            assert!(
                heading.origin.y < local.origin.y,
                "One shared heading precedes all Zappers"
            );
        }
        // Choosing where to create is independent of the currently open conversation.
        menu_click("new-zapper", cx);
        assert!(cx.debug_bounds("new-zapper-computer-local").is_some());
        assert!(cx.debug_bounds("new-zapper-computer-server").is_some());
        assert!(
            cx.debug_bounds("new-zapper-computer-macbook").is_none(),
            "Unsupported engines cannot host Zappers"
        );
        menu_click("new-zapper-computer-server", cx);
        root.read_with(cx, |root, cx| {
            assert_eq!(root.active_remote_workspace, Some(1));
            assert!(!root.creating_zapper());
            assert!(
                root.new_zapper_selected(cx),
                "Remote creation highlights the shared button"
            );
        });
        server.read_with(cx, |server, _| assert!(server.creating_zapper()));
        assert!(cx.debug_bounds("new-zapper-computer-server").is_none());
        menu_click("new-zapper", cx);
        // The same button closes the chooser without changing the destination.
        menu_click("new-zapper", cx);
        assert!(cx.debug_bounds("new-zapper-computer-local").is_none());
        root.read_with(cx, |root, _| {
            assert_eq!(root.active_remote_workspace, Some(1))
        });
        menu_click("new-zapper", cx);
        menu_click("new-zapper-computer-local", cx);
        root.read_with(cx, |root, _| {
            assert_eq!(root.active_remote_workspace, None);
            assert!(root.creating_zapper());
        });
        // With a single available destination, creation skips the chooser.
        root.update(cx, |root, cx| {
            root.state
                .update(cx, |state, _| state.local_device_id = None);
            cx.notify();
        });
        menu_redraw(cx);
        menu_click("new-zapper", cx);
        server.read_with(cx, |server, _| assert!(server.creating_zapper()));
        root.read_with(cx, |root, _| {
            assert_eq!(root.active_remote_workspace, Some(1))
        });
        assert!(cx.debug_bounds("new-zapper-computer-server").is_none());
        server.update(cx, |server, _| server.route = Route::Chat);
        root.update(cx, |root, cx| {
            assert!(
                root.creating_zapper(),
                "The local creation page is retained"
            );
            assert!(
                !root.new_zapper_selected(cx),
                "A remote conversation must not highlight a retained local creation page"
            );
            root.zapper_ui.choosing_computer = true;
            assert!(
                root.new_zapper_selected(cx),
                "The chooser highlights the button independently of the active route"
            );
            root.zapper_ui.choosing_computer = false;
            root.active_remote_workspace = None;
            assert!(
                root.new_zapper_selected(cx),
                "Returning to local creation restores the highlight"
            );
        });
    }

    #[gpui::test]
    fn composer_computer_menu_carries_the_typed_prompt(cx: &mut TestAppContext) {
        let (_dir, root, server, cx) = composer_menu_fixture(cx);
        server.update(cx, |server, cx| {
            server.route = Route::Settings(SettingsSection::Devices);
            server.composer.update(cx, |composer, cx| {
                composer.suggest_prompt("Server draft", cx)
            })
        });

        menu_click("picker-device", cx);
        menu_click("creation-computer-server", cx);
        root.read_with(cx, |root, _| {
            assert_eq!(root.active_remote_workspace, Some(1))
        });
        server.read_with(cx, |server, _| assert_eq!(server.route, Route::Chat));
        assert_eq!(prompt(&server, cx), "Server draft\nCarry this prompt");
        assert_eq!(prompt(&root, cx), "");

        root.update(cx, |root, cx| {
            root.state.update(cx, |state, _| {
                state.cloud_project = Some(serde_json::json!({"projectId": "p", "accountId": "a"}))
            })
        });
        menu_click("picker-device", cx);
        menu_click("creation-computer-local", cx);
        root.read_with(cx, |root, cx| {
            assert_eq!(root.active_remote_workspace, None);
            assert!(root.state.read(cx).cloud_project.is_none());
        });
        assert_eq!(prompt(&root, cx), "Server draft\nCarry this prompt");
        assert_eq!(prompt(&server, cx), "");
    }

    #[gpui::test]
    fn composer_computer_menu_keeps_the_prompt_until_that_computer_shows_it(
        cx: &mut TestAppContext,
    ) {
        let (_dir, root, server, cx) = composer_menu_fixture(cx);
        let pick_server_keeps_the_prompt = |cx: &mut gpui::VisualTestContext| {
            menu_click("picker-device", cx);
            menu_click("creation-computer-server", cx);
            root.read_with(cx, |root, _| {
                assert_eq!(root.active_remote_workspace, Some(1))
            });
            assert_eq!(prompt(&root, cx), "Carry this prompt");
            assert_eq!(prompt(&server, cx), "");
            root.update(cx, |root, cx| {
                root.active_remote_workspace = None;
                cx.notify();
            });
        };
        let user = zuse_protocol::UserProfile {
            id: "u".into(),
            email: "u@example.com".into(),
            name: None,
        };
        for (flow, scope, auth, connection) in [
            (
                SyncFlow::Idle,
                WorkspaceScope::Local,
                None,
                ConnectionStatus::Failed("Disconnected".into()),
            ),
            (
                SyncFlow::Idle,
                WorkspaceScope::Synced,
                Some(AuthState::SignedOut),
                ConnectionStatus::Ready,
            ),
            (
                SyncFlow::SignedOutRestartRequired,
                WorkspaceScope::Synced,
                Some(AuthState::SignedIn { user, org_id: None }),
                ConnectionStatus::Ready,
            ),
        ] {
            server.update(cx, |server, cx| {
                server.sync_flow = flow;
                server.state.update(cx, |state, cx| {
                    state.workspace_scope = Some(scope);
                    state.auth = auth;
                    state.connection = connection;
                    cx.notify();
                })
            });
            pick_server_keeps_the_prompt(cx);
        }
        server.update(cx, |server, cx| {
            server.sync_flow = SyncFlow::Idle;
            server.state.update(cx, |state, cx| {
                state.workspace_scope = Some(WorkspaceScope::Local);
                state.auth = None;
                cx.notify();
            });
            server
                .onboarding
                .update(cx, |onboarding, _| onboarding.show_for_test());
        });
        pick_server_keeps_the_prompt(cx);

        let macbook = root.read_with(cx, |root, _| root.remote_workspaces[0].shell.clone());
        menu_click("picker-device", cx);
        menu_click("creation-computer-macbook", cx);
        root.read_with(cx, |root, _| {
            assert_eq!(root.active_remote_workspace, Some(0))
        });
        assert_eq!(prompt(&macbook, cx), "Carry this prompt");
        assert_eq!(prompt(&root, cx), "");
    }

    #[gpui::test]
    fn composer_computer_menu_leaves_attachments_and_chips_behind(cx: &mut TestAppContext) {
        let (_dir, root, server, cx) = composer_menu_fixture(cx);
        server.update(cx, |server, cx| {
            server.composer.update(cx, |composer, cx| {
                composer.suggest_prompt("Server draft", cx)
            })
        });
        let staged = |shell: &Entity<Shell>, cx: &mut gpui::VisualTestContext| {
            shell.read_with(cx, |shell, cx| {
                let composer = shell.composer.read(cx);
                composer
                    .staged()
                    .iter()
                    .map(|att| att.name.clone())
                    .collect::<Vec<_>>()
            })
        };
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(1, 1)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        cx.write_to_clipboard(gpui::ClipboardItem::new_image(&gpui::Image::from_bytes(
            gpui::ImageFormat::Png,
            png.into_inner(),
        )));
        cx.dispatch_action(crate::composer::Paste);
        menu_redraw(cx);
        assert_eq!(staged(&root, cx), ["Image 1.png"]);
        let chips = [
            zuse_protocol::attachment_mentions::attachment_mention_link(1, None),
            zuse_protocol::file_mentions::local_file_link("src/main.rs", false),
            zuse_protocol::chat_mentions::chat_mention_link("local-chat", "local thread").unwrap(),
            zuse_protocol::plugin_mentions::plugin_mention_link("github", "GitHub").unwrap(),
        ];
        root.update(cx, |root, cx| {
            root.composer.update(cx, |composer, cx| {
                composer.input.update(cx, |input, cx| {
                    for chip in &chips {
                        assert!(input.insert_reference(chip, cx));
                    }
                })
            })
        });
        cx.simulate_input("please");
        let source_chips = rendered_chips(&root, cx);
        assert_eq!(source_chips, chips);

        menu_click("picker-device", cx);
        menu_click("creation-computer-server", cx);
        root.read_with(cx, |root, _| {
            assert_eq!(root.active_remote_workspace, Some(1))
        });
        assert_eq!(
            prompt(&server, cx),
            format!("Server draft\nCarry this prompt{}please", " ".repeat(5))
        );
        assert!(staged(&server, cx).is_empty());
        assert_eq!(prompt(&root, cx), chips.join(" "));
        assert_eq!(rendered_chips(&root, cx), source_chips);
        assert_eq!(staged(&root, cx), ["Image 1.png"]);
    }

    #[gpui::test]
    fn composer_computer_menu_carries_the_typed_text_exactly(cx: &mut TestAppContext) {
        let (_dir, root, server, cx) = composer_menu_fixture(cx);
        root.update(cx, |root, cx| {
            root.composer.update(cx, |composer, cx| {
                composer
                    .input
                    .update(cx, |input, cx| input.set_text("", cx))
            })
        });
        cx.simulate_input("    /skills");
        assert_eq!(prompt(&root, cx), "    /skills");
        menu_click("picker-device", cx);
        menu_click("creation-computer-server", cx);
        assert_eq!(prompt(&server, cx), "    /skills");
        assert_eq!(prompt(&root, cx), "");

        root.update(cx, |root, cx| {
            root.active_remote_workspace = None;
            root.composer.update(cx, |composer, cx| {
                composer.suggest_prompt("    if ready:\n        run()  \n", cx)
            });
            cx.notify();
        });
        menu_click("picker-device", cx);
        menu_click("creation-computer-server", cx);
        assert_eq!(
            prompt(&server, cx),
            "    /skills\n    if ready:\n        run()  \n"
        );

        let restart = |write: &dyn Fn(
            &mut crate::composer::Composer,
            &mut Context<crate::composer::Composer>,
        ),
                       cx: &mut gpui::VisualTestContext| {
            server.update(cx, |server, cx| {
                server.composer.update(cx, |composer, cx| {
                    composer
                        .input
                        .update(cx, |input, cx| input.set_text("", cx))
                })
            });
            root.update(cx, |root, cx| {
                root.active_remote_workspace = None;
                root.composer.update(cx, |composer, cx| write(composer, cx));
                cx.notify();
            });
            menu_click("picker-device", cx);
            menu_click("creation-computer-server", cx);
        };
        let file = |path: &str| zuse_protocol::file_mentions::local_file_link(path, false);
        restart(
            &|composer, cx| {
                composer.input.update(cx, |input, cx| {
                    input.set_text("@main    /skills", cx);
                    input.replace_mention(0..5, "src/main.rs", false, cx);
                })
            },
            cx,
        );
        assert_eq!(prompt(&server, cx), "    /skills");
        assert_eq!(prompt(&root, cx), file("src/main.rs"));

        let (a, b, c) = (file("src/a.rs"), file("src/b.rs"), file("src/c.rs"));
        let mixed = format!("{a} Fix {b} now\n{c}\n    indented()  \nend {a}");
        restart(&|composer, cx| composer.suggest_prompt(&mixed, cx), cx);
        assert_eq!(prompt(&server, cx), " Fix  now\n\n    indented()  \nend ");
        assert_eq!(prompt(&root, cx), format!("{a} {b}\n{c}\n\n{a}"));
    }

    #[gpui::test]
    fn composer_computer_menu_carries_the_draft_set_aside_by_history(cx: &mut TestAppContext) {
        use crate::settings::keybindings::Command;
        let (_dir, root, server, cx) = composer_menu_fixture(cx);
        let search = settings::platform_combo(
            settings::ShortcutId::Desktop(Command::ComposerSearchHistory).default_combo(),
        );
        let select_all = settings::platform_combo("mod-a");
        cx.simulate_keystrokes("escape");
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("escape").unwrap(),
        });
        cx.simulate_keystrokes("escape");
        assert_eq!(prompt(&root, cx), "");
        cx.simulate_input("Unsent draft");
        cx.simulate_keystrokes("home up");
        assert_eq!(prompt(&root, cx), "Carry this prompt");

        menu_click("picker-device", cx);
        menu_click("creation-computer-server", cx);
        assert_eq!(prompt(&server, cx), "Unsent draft");
        assert_eq!(prompt(&root, cx), "");

        focus_prompt(&server, cx);
        cx.simulate_keystrokes(&search);
        cx.simulate_keystrokes(&select_all);
        cx.simulate_input("server query");
        assert_eq!(prompt(&server, cx), "server query");
        root.update(cx, |root, cx| {
            root.active_remote_workspace = None;
            cx.notify();
        });
        menu_redraw(cx);
        focus_prompt(&root, cx);
        cx.simulate_input("Second prompt");

        menu_click("picker-device", cx);
        menu_click("creation-computer-server", cx);
        assert_eq!(prompt(&server, cx), "Unsent draft\nSecond prompt");
        assert_eq!(prompt(&root, cx), "");
        focus_prompt(&server, cx);
        cx.simulate_keystrokes("escape");
        assert_eq!(prompt(&server, cx), "Unsent draft\nSecond prompt");
    }

    #[gpui::test]
    fn composer_computer_menu_hand_off_is_one_undo_step(cx: &mut TestAppContext) {
        use gpui::EntityInputHandler as _;
        let (_dir, root, server, cx) = composer_menu_fixture(cx);
        let undo = settings::platform_combo("mod-z");
        let show = |index: Option<usize>, cx: &mut gpui::VisualTestContext| {
            root.update(cx, |root, cx| {
                root.active_remote_workspace = index;
                cx.notify();
            });
            menu_redraw(cx);
        };
        show(Some(1), cx);
        focus_prompt(&server, cx);
        cx.simulate_input("Server draft");
        show(None, cx);
        focus_prompt(&root, cx);

        menu_click("picker-device", cx);
        menu_click("creation-computer-server", cx);
        assert_eq!(prompt(&server, cx), "Server draft\nCarry this prompt");
        focus_prompt(&server, cx);
        cx.simulate_keystrokes(&undo);
        assert_eq!(prompt(&server, cx), "Server draft");
        cx.simulate_keystrokes(&undo);
        assert_eq!(prompt(&server, cx), "Server");

        show(None, cx);
        focus_prompt(&root, cx);
        assert_eq!(prompt(&root, cx), "");
        cx.simulate_keystrokes(&undo);
        assert_eq!(prompt(&root, cx), "Carry this prompt");

        let compose = |text: &str, cx: &mut gpui::VisualTestContext| {
            let input = root.read_with(cx, |root, cx| root.composer.read(cx).input.clone());
            cx.update(|window, cx| {
                input.update(cx, |input, cx| {
                    input.replace_and_mark_text_in_range(None, text, None, window, cx)
                })
            });
        };
        compose("か", cx);
        menu_click("picker-device", cx);
        menu_click("creation-computer-server", cx);
        assert_eq!(prompt(&server, cx), "Server\nCarry this promptか");
        show(None, cx);
        focus_prompt(&root, cx);
        compose("かな", cx);
        assert_eq!(prompt(&root, cx), "かな");
    }

    #[gpui::test]
    fn composer_computer_menu_carries_plain_label_text_and_keeps_real_chips(
        cx: &mut TestAppContext,
    ) {
        let (_dir, root, server, cx) = composer_menu_fixture(cx);
        let select_all = settings::platform_combo("mod-a");
        cx.simulate_keystrokes(&select_all);
        cx.simulate_keystrokes("backspace");
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(1, 1)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        cx.write_to_clipboard(gpui::ClipboardItem::new_image(&gpui::Image::from_bytes(
            gpui::ImageFormat::Png,
            png.into_inner(),
        )));
        cx.dispatch_action(crate::composer::Paste);
        menu_redraw(cx);
        let image = zuse_protocol::attachment_mentions::attachment_mention_link(1, None);
        root.update(cx, |root, cx| {
            root.composer.update(cx, |composer, cx| {
                composer
                    .input
                    .update(cx, |input, cx| assert!(input.insert_reference(&image, cx)))
            })
        });
        let root_text = prompt(&root, cx);
        cx.simulate_keystrokes(&select_all);
        cx.dispatch_action(crate::composer::Copy);

        menu_click("picker-device", cx);
        menu_click("creation-computer-server", cx);
        assert_eq!(prompt(&server, cx), "");
        assert_eq!(prompt(&root, cx), root_text);
        focus_prompt(&server, cx);
        cx.simulate_input("See ");
        cx.dispatch_action(crate::composer::Paste);
        menu_redraw(cx);
        let file = zuse_protocol::file_mentions::local_file_link("src/main.rs", false);
        server.update(cx, |server, cx| {
            server.composer.update(cx, |composer, cx| {
                assert!(composer.staged().is_empty());
                composer
                    .input
                    .update(cx, |input, cx| assert!(input.insert_reference(&file, cx)))
            })
        });
        cx.simulate_input("now");
        let typed = prompt(&server, cx);
        assert!(typed.contains(&image) && typed.contains(&file));

        menu_click("picker-device", cx);
        menu_click("creation-computer-macbook", cx);
        let macbook = root.read_with(cx, |root, _| root.remote_workspaces[0].shell.clone());
        assert_eq!(
            prompt(&macbook, cx),
            typed.replacen(&file, "", 1).replace(&image, "Image 1")
        );
        assert_eq!(prompt(&server, cx), file);
    }

    fn clear_prompt(cx: &mut gpui::VisualTestContext) {
        cx.simulate_keystrokes(&settings::platform_combo("mod-a"));
        cx.simulate_keystrokes("backspace");
        menu_redraw(cx);
    }

    fn stage_image(shell: &Entity<Shell>, cx: &mut gpui::VisualTestContext) {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(1, 1)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        cx.write_to_clipboard(gpui::ClipboardItem::new_image(&gpui::Image::from_bytes(
            gpui::ImageFormat::Png,
            png.into_inner(),
        )));
        cx.dispatch_action(crate::composer::Paste);
        menu_redraw(cx);
        let image = zuse_protocol::attachment_mentions::attachment_mention_link(1, None);
        shell.update(cx, |shell, cx| {
            shell.composer.update(cx, |composer, cx| {
                composer
                    .input
                    .update(cx, |input, cx| assert!(input.insert_reference(&image, cx)))
            })
        });
    }

    fn staged_count(shell: &Entity<Shell>, cx: &mut gpui::VisualTestContext) -> usize {
        shell.read_with(cx, |shell, cx| shell.composer.read(cx).staged().len())
    }

    fn plain_labels_fixture(
        cx: &mut TestAppContext,
        write_target: impl FnOnce(&Entity<Shell>, &mut gpui::VisualTestContext),
    ) -> (
        tempfile::TempDir,
        Entity<Shell>,
        String,
        String,
        &mut gpui::VisualTestContext,
    ) {
        let (dir, root, server, cx) = composer_menu_fixture(cx);
        let macbook = root.read_with(cx, |root, _| root.remote_workspaces[0].shell.clone());
        clear_prompt(cx);
        root.update(cx, |root, cx| {
            root.active_remote_workspace = Some(0);
            cx.notify();
        });
        menu_redraw(cx);
        focus_prompt(&macbook, cx);
        stage_image(&macbook, cx);
        clear_prompt(cx);
        assert_eq!(staged_count(&macbook, cx), 0);
        write_target(&macbook, cx);
        let before = prompt(&macbook, cx);

        root.update(cx, |root, cx| {
            root.active_remote_workspace = None;
            cx.notify();
        });
        menu_redraw(cx);
        focus_prompt(&root, cx);
        stage_image(&root, cx);
        cx.simulate_keystrokes(&settings::platform_combo("mod-a"));
        cx.dispatch_action(crate::composer::Copy);
        menu_click("picker-device", cx);
        menu_click("creation-computer-server", cx);
        focus_prompt(&server, cx);
        cx.simulate_input("See ");
        cx.dispatch_action(crate::composer::Paste);
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
            zuse_protocol::attachment_mentions::attachment_mention_link(2, Some("notes.md")),
        ));
        cx.dispatch_action(crate::composer::Paste);
        menu_redraw(cx);
        let typed = prompt(&server, cx);
        assert_eq!(staged_count(&server, cx), 0);
        menu_click("picker-device", cx);
        menu_click("creation-computer-macbook", cx);
        assert_eq!(prompt(&server, cx), "");
        let plain = typed
            .replace(
                &zuse_protocol::attachment_mentions::attachment_mention_link(1, None),
                "Image 1",
            )
            .replace(
                &zuse_protocol::attachment_mentions::attachment_mention_link(2, Some("notes.md")),
                "notes.md",
            );
        assert_ne!(plain, typed);
        (dir, macbook, before, plain, cx)
    }

    #[gpui::test]
    fn composer_computer_menu_keeps_carried_labels_plain(cx: &mut TestAppContext) {
        let lib = zuse_protocol::file_mentions::local_file_link("src/lib.rs", false);
        let (_dir, macbook, before, plain, cx) = plain_labels_fixture(cx, |macbook, cx| {
            cx.simulate_input("MacBook draft");
            macbook.update(cx, |macbook, cx| {
                macbook.composer.update(cx, |composer, cx| {
                    composer
                        .input
                        .update(cx, |input, cx| assert!(input.insert_reference(&lib, cx)))
                })
            });
        });
        assert_eq!(staged_count(&macbook, cx), 0);
        assert!(before.contains(&lib));
        assert_eq!(prompt(&macbook, cx), format!("{before}\n{plain}"));
    }

    #[gpui::test]
    fn composer_computer_menu_keeps_carried_labels_plain_under_a_code_fence(
        cx: &mut TestAppContext,
    ) {
        let (_dir, macbook, before, plain, cx) =
            plain_labels_fixture(cx, |_, cx| cx.simulate_input("```"));
        assert_eq!(prompt(&macbook, cx), format!("{before}\n{plain}"));
        focus_prompt(&macbook, cx);
        cx.simulate_keystrokes("home up home delete delete delete");
        menu_redraw(cx);
        assert_eq!(prompt(&macbook, cx), format!("\n{plain}"));
        assert_eq!(staged_count(&macbook, cx), 0);
    }

    #[gpui::test]
    fn composer_computer_menu_keeps_the_source_chips_apart(cx: &mut TestAppContext) {
        let (_dir, root, server, cx) = composer_menu_fixture(cx);
        clear_prompt(cx);
        stage_image(&root, cx);
        let legacy = |name: &str| {
            zuse_protocol::file_mentions::local_file_link(name, false).replace("\\`", "`")
        };
        let (a, b) = (legacy("a`.txt"), legacy("b`.txt"));
        let image = zuse_protocol::attachment_mentions::attachment_mention_link(1, None);
        let mut carried = Vec::new();
        for (draft, kept, prose) in [
            (
                format!("{a}\n\n{image}\n\nLook at this {b}"),
                format!("{a}\n\n{image}\n\n{b}"),
                "\n\n\n\nLook at this ",
            ),
            (
                format!("- {a} one\n- {image} two\n- {b} three"),
                format!("{a}\n\n{image}\n\n{b}"),
                "-  one\n-  two\n-  three",
            ),
            (
                format!("{a}\r\r{image}\r\rLook at this {b}"),
                format!("{a}\r\r{image}\r\r{b}"),
                "\r\r\r\rLook at this ",
            ),
        ] {
            root.update(cx, |root, cx| {
                root.active_remote_workspace = None;
                cx.notify();
            });
            menu_redraw(cx);
            focus_prompt(&root, cx);
            cx.simulate_keystrokes(&settings::platform_combo("mod-a"));
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(draft.clone()));
            cx.dispatch_action(crate::composer::Paste);
            menu_redraw(cx);
            assert_eq!(prompt(&root, cx), draft);
            let chips = rendered_chips(&root, cx);
            assert_eq!(chips, [a.clone(), image.clone(), b.clone()]);
            assert_eq!(staged_count(&root, cx), 1);

            menu_click("picker-device", cx);
            menu_click("creation-computer-server", cx);
            carried.push(prose);
            assert_eq!(prompt(&server, cx), carried.join("\n"));
            assert_eq!(rendered_chips(&root, cx), chips);
            assert_eq!(staged_count(&root, cx), 1);
            assert_eq!(prompt(&root, cx), kept);
        }
    }

    fn settings_redraw(cx: &mut gpui::VisualTestContext) {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear();
        })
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
            root.remote_workspaces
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
        cx.update(|cx| {
            gpui_tokio::init_from_handle(cx, runtime.handle().clone());
            settings::init(settings::UiSettings::default(), dir.path(), cx);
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
        });
        let boot = EngineBootConfig {
            target: None,
            data_dir: dir.path().into(),
            ipc_port: 0,
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None,
            org_id: None,
            workos_client_id: None,
            default_harness: zuse_protocol::HarnessId::Mock,
        };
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
                let remote = root.remote_workspaces.last().unwrap().shell.clone();
                remote.update(cx, |remote, cx| {
                    remote.state.update(cx, |state, cx| {
                        state.local_device_id = Some(name.into());
                        state.devices = vec![
                            serde_json::from_value(serde_json::json!({
                                "id": name, "name": device, "platform": "linux", "lastSeenAt": null
                            }))
                            .unwrap(),
                        ];
                        cx.notify();
                    })
                });
            }
            root.active_remote_workspace = None;
            root.open_settings(SettingsSection::Devices, cx);
        });
        settings_redraw(cx_ref);
        assert_eq!(workspace_keys(&root, cx_ref).len(), 2);
        (dir, runtime, boot, root, cx)
    }

    fn seed_cloud_catalog(
        shell: &mut Shell,
        (account, organization, origin): (&str, Option<&str>, &str),
        archived: bool,
        cx: &mut Context<Shell>,
    ) {
        let owner = organization
            .map(|org| format!("organization:{org}"))
            .unwrap_or_else(|| account.to_owned());
        shell.state.update(cx, |state, cx| {
            state.apply_cloud_account(serde_json::json!({"user":{"id":account},"orgId":organization}));
            state.set_test_engine(crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(std::sync::Arc::new(PendingCloud))));
            assert!(state.apply_cloud_sidebar_catalog(
                &serde_json::json!({"accountId":account,"organizationId":organization,"ownerId":owner,"apiOrigin":origin,"projects":[{"projectId":"cloud-project","displayName":"Cloud project","repositoryIdentity":"github.com/owner/cloud-project"}]}),
                &serde_json::json!({"accountId":account,"organizationId":organization,"apiOrigin":origin,"workspaces":[{"workspaceId":"task","projectId":"cloud-project","title":"Cloud task","initialSessionId":"session","state":if archived {"archived"} else {"ready"},"desiredState":if archived {"archived"} else {"ready"},"updatedAt":1}]}),
            ));
            cx.notify();
        });
    }

    #[gpui::test]
    fn admitted_cloud_chats_reach_the_catalog_owner_without_a_list_refresh(
        cx: &mut TestAppContext,
    ) {
        let (_dir, runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let _entered = runtime.enter();
        cx.update(|window, cx| {
            window.replace_root(cx, |_, _| SidebarHost(root.clone(), false));
        });
        let (remote, other) = root.read_with(&mut cx, |root, _| {
            (
                root.remote_workspaces[0].shell.clone(),
                root.remote_workspaces[1].shell.clone(),
            )
        });
        root.update(&mut cx, |root, cx| {
            seed_cloud_catalog(root, ("owner", None, "https://cloud.test"), true, cx)
        });
        remote.update(&mut cx, |remote, cx| {
            seed_cloud_catalog(remote, ("owner", None, "https://cloud.test"), true, cx)
        });
        other.update(&mut cx, |other, cx| {
            seed_cloud_catalog(other, ("other-owner", None, "https://cloud.test"), true, cx)
        });
        settings_redraw(&mut cx);
        remote.update(&mut cx, |remote, cx| remote.note_admitted_cloud_workspace(
            &serde_json::json!({"workspaceId":"admitted","initialSessionId":"new-session","projectId":"cloud-project"}),
            &serde_json::json!({"firstMessage":"New chat","projectId":"cloud-project","agent":"codex"}), cx));
        settings_redraw(&mut cx);
        assert!(cx.debug_bounds("chat-cloud:admitted").is_some());
        root.read_with(&mut cx, |root, cx| {
            assert!(
                root.state
                    .read(cx)
                    .cloud_sidebar_workspace("admitted")
                    .is_some()
            );
            assert!(
                root.computer_navigation
                    .iter()
                    .any(|row| row.chat == "cloud:admitted" && row.computer == "local")
            );
            assert!(
                root.computer_navigation
                    .iter()
                    .all(|row| row.chat != "cloud:task")
            );
        });
        other.read_with(&mut cx, |other, cx| {
            assert!(
                other
                    .state
                    .read(cx)
                    .cloud_sidebar_workspace("admitted")
                    .is_none()
            )
        });
    }

    #[gpui::test]
    fn cloud_catalog_ownership_keeps_accounts_organizations_and_apis_separate(
        cx: &mut TestAppContext,
    ) {
        let (_dir, runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let _entered = runtime.enter();
        cx.update(|window, cx| {
            window.replace_root(cx, |_, _| SidebarHost(root.clone(), false));
        });
        let remote = root.read_with(&mut cx, |root, _| root.remote_workspaces[0].shell.clone());
        root.update(&mut cx, |root, cx| {
            seed_cloud_catalog(root, ("owner", None, "https://cloud.test"), true, cx)
        });
        for scope in [
            ("other-owner", None, "https://cloud.test"),
            ("owner", Some("team"), "https://cloud.test"),
            ("owner", None, "https://other-cloud.test"),
        ] {
            remote.update(&mut cx, |remote, cx| {
                seed_cloud_catalog(remote, scope, false, cx)
            });
            settings_redraw(&mut cx);
            root.read_with(&mut cx, |root, _| {
                assert!(
                    root.computer_navigation
                        .iter()
                        .any(|row| row.chat == "cloud:task"),
                    "a distinct cloud scope must still contribute its own chats: {scope:?}"
                );
            });
        }
        // The first remote owns the account catalog when this computer is signed out.
        root.update(&mut cx, |root, cx| {
            root.state.update(cx, |state, _| {
                state.apply_cloud_account(serde_json::json!({"user":null,"orgId":null}));
            });
        });
        settings_redraw(&mut cx);
        root.read_with(&mut cx, |root, _| {
            assert!(
                root.computer_navigation
                    .iter()
                    .any(|row| row.chat == "cloud:task")
            );
        });
        settings_redraw(&mut cx);
    }

    #[gpui::test]
    fn stale_computer_catalog_cannot_restore_archived_cloud_row(cx: &mut TestAppContext) {
        let (_dir, runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let _entered = runtime.enter();
        cx.update(|window, cx| {
            window.replace_root(cx, |_, _| SidebarHost(root.clone(), false));
        });
        let remote = root.read_with(&mut cx, |root, _| root.remote_workspaces[0].shell.clone());
        let seed = |shell: &mut Shell, archived: bool, cx: &mut Context<Shell>| {
            seed_cloud_catalog(shell, ("owner", None, "https://cloud.test"), archived, cx);
        };
        root.update(&mut cx, |root, cx| seed(root, false, cx));
        remote.update(&mut cx, |remote, cx| seed(remote, false, cx));
        settings_redraw(&mut cx);
        assert!(cx.debug_bounds("chat-cloud:task").is_some());
        root.read_with(&mut cx, |root, _| {
            assert_eq!(
                root.computer_navigation
                    .iter()
                    .filter(|row| row.chat == "cloud:task")
                    .count(),
                1
            );
        });
        root.update(&mut cx, |root, cx| {
            seed(root, true, cx);
        });
        settings_redraw(&mut cx);
        assert!(cx.debug_bounds("chat-cloud:task").is_none());
        root.read_with(&mut cx, |root, _| {
            assert!(
                root.computer_navigation
                    .iter()
                    .all(|row| row.chat != "cloud:task"),
                "another computer's stale catalog must not restore the archived row"
            );
        });
        remote.read_with(&mut cx, |remote, cx| {
            assert_eq!(
                remote.state.read(cx).cloud_sidebar_workspaces().len(),
                1,
                "the other computer still has its stale active copy"
            );
        });
        root.update(&mut cx, |root, cx| {
            seed(root, false, cx);
        });
        settings_redraw(&mut cx);
        assert!(cx.debug_bounds("chat-cloud:task").is_some());
        root.read_with(&mut cx, |root, _| {
            let row = root
                .computer_navigation
                .iter()
                .find(|row| row.chat == "cloud:task")
                .expect("restoring the chat lists it again");
            assert_eq!(row.computer, "local");
        });
        settings_redraw(&mut cx);
    }

    fn seed_server_chat(server: &Entity<Shell>, cx: &mut gpui::VisualTestContext) {
        server.update(cx, |server, cx| {
            server.state.update(cx, |state, cx| {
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
            })
        });
        server.update(cx, |server, cx| server.open_chat("server-chat".into(), cx));
        settings_redraw(cx);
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
            root.active_remote_workspace = None;
            root.open_settings(SettingsSection::Devices, cx);
        });
        settings_click("saved-computer-remove-Server", cx);
        assert_eq!(workspace_keys(root, cx).len(), 2, "Server was removed");
        root.read_with(cx, |root, _| {
            assert_eq!(root.active_remote_workspace, Some(1))
        });
        cx.update(|_, cx| crate::toast::messages(cx))
    }

    fn removing_server_succeeds(root: &Entity<Shell>, cx: &mut gpui::VisualTestContext) {
        root.update(cx, |root, cx| {
            root.active_remote_workspace = None;
            root.open_settings(SettingsSection::Devices, cx);
        });
        settings_click("saved-computer-remove-Server", cx);
        assert_eq!(workspace_keys(root, cx).len(), 1);
    }

    #[gpui::test]
    fn a_prompt_carried_to_a_computer_blocks_removing_it(cx: &mut TestAppContext) {
        let (_dir, runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let cx = &mut cx;
        let _entered = runtime.enter();
        runtime.block_on(tokio::time::sleep(std::time::Duration::from_millis(50)));
        settings_redraw(cx);
        let server = root.read_with(cx, |root, _| root.remote_workspaces[1].shell.clone());
        let _held = hold_server_engine(&server, cx);
        root.update(cx, |root, cx| {
            root.active_remote_workspace = None;
            root.open_new_session(None, cx);
        });
        menu_redraw(cx);
        focus_prompt(&root, cx);
        cx.simulate_input("Carry this prompt");
        menu_click("picker-device", cx);
        menu_click("creation-computer-server", cx);
        assert_eq!(prompt(&server, cx), "Carry this prompt");
        assert_eq!(prompt(&root, cx), "");

        let toasts = removing_server_is_blocked(&root, cx);
        assert!(
            toasts
                .last()
                .is_some_and(|toast| toast.contains("unsent draft")),
            "{toasts:?}"
        );
        let composer = server.read_with(cx, |server, _| server.composer.clone());
        set_prompt(&composer, "", cx);
        removing_server_succeeds(&root, cx);
    }

    #[gpui::test]
    fn unfinished_forms_block_removing_their_computer(cx: &mut TestAppContext) {
        let (_dir, _runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let cx = &mut cx;
        let server = root.read_with(cx, |root, _| root.remote_workspaces[1].shell.clone());
        seed_server_chat(&server, cx);
        let blocked_by = |form: &str, cx: &mut gpui::VisualTestContext| {
            let toasts = removing_server_is_blocked(&root, cx);
            assert!(
                toasts.last().is_some_and(|toast| toast.starts_with(form)),
                "{toasts:?}"
            );
        };

        let comment = server.update_in(cx, |server, window, cx| {
            let changes = cx.new(|cx| crate::changes::Changes::new(server.state.clone(), cx));
            let input = changes.update(cx, |changes, cx| {
                changes.open_comment_draft_for_test(window, cx)
            });
            server.diffs.insert(0, changes);
            input
        });
        comment.update(cx, |input, cx| input.set_text("Rename this", cx));
        blocked_by("A diff comment", cx);
        comment.update(cx, |input, cx| input.set_text("", cx));

        let page = server.update_in(cx, |server, window, cx| {
            let url = "https://github.com/opcodehq/zuse/pull/1".to_owned();
            let page = cx.new(|cx| {
                crate::pull_request_detail::PullRequestDetailPage::new(
                    server.state.clone(),
                    url.clone(),
                    None,
                    server.pull_request_cache.clone(),
                    None,
                    window,
                    cx,
                )
            });
            server.zapper_ui.pull_request_page = Some((url, page.clone()));
            page
        });
        let review = page.read_with(cx, |page, _| page.comment_input_for_test());
        review.update(cx, |input, cx| input.set_text("Looks good", cx));
        blocked_by("A pull request form", cx);
        review.update(cx, |input, cx| input.set_text("", cx));

        server.update(cx, |server, cx| {
            server.open_rename_space("project".into(), cx)
        });
        blocked_by("A rename", cx);
        server.update(cx, |server, cx| {
            server.rename_space_dialog = None;
            cx.notify();
        });

        server.update(cx, |server, cx| server.open_new_zapper(cx));
        blocked_by("A Zapper form", cx);
        server.update(cx, |server, cx| server.leave_zapper_page(cx));

        removing_server_succeeds(&root, cx);
    }

    struct AccountService(std::sync::Mutex<Vec<String>>, serde_json::Value);

    #[async_trait::async_trait]
    impl zuse_rpc::RpcService for AccountService {
        async fn handle(
            &self,
            method: &str,
            _params: serde_json::Value,
        ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
            use futures::StreamExt as _;
            use zuse_rpc::methods;
            self.0.lock().unwrap().push(method.to_owned());
            let value = |value| Ok(zuse_rpc::RpcReply::Value(value));
            match method {
                methods::CLOUD_ACCOUNT_STATUS => Ok(zuse_rpc::RpcReply::Stream(Box::pin(
                    futures::stream::once(async { serde_json::json!({"user": {"id": "owner"}}) })
                        .chain(futures::stream::pending()),
                ))),
                methods::LIST_ACCOUNT_ROUTES => value(serde_json::json!({"computers": self.1})),
                methods::LIST_ACCOUNT_ENVIRONMENTS => {
                    value(serde_json::json!({"environments": []}))
                }
                methods::LIST_ACCOUNT_DEVICES => value(serde_json::json!({"devices": []})),
                methods::REMOVE_ACCOUNT_COMPUTER => value(serde_json::json!({"computers": []})),
                _ => Ok(zuse_rpc::RpcReply::Stream(Box::pin(
                    futures::stream::pending(),
                ))),
            }
        }
    }

    #[gpui::test]
    fn account_computers_removed_from_another_computers_settings_check_their_drafts(
        cx: &mut TestAppContext,
    ) {
        let (_dir, runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let cx = &mut cx;
        let _entered = runtime.enter();
        runtime.block_on(tokio::time::sleep(std::time::Duration::from_millis(50)));
        settings_redraw(cx);
        let (macbook, server) = root.read_with(cx, |root, _| {
            (
                root.remote_workspaces[0].shell.clone(),
                root.remote_workspaces[1].shell.clone(),
            )
        });
        seed_server_chat(&server, cx);
        let service = std::sync::Arc::new(AccountService(
            Default::default(),
            serde_json::json!([
                {"environmentId": "ghost", "label": "Ghost"},
                {"environmentId": "server", "label": "Server"},
                {"environmentId": "laptop", "label": "Laptop"},
            ]),
        ));
        macbook.update(cx, |macbook, cx| {
            macbook.state.update(cx, |state, cx| {
                state.set_test_engine(crate::state::EngineHandle::from_test_client(
                    zuse_rpc::memory_client(service.clone()),
                ));
                state.connection = ConnectionStatus::Ready;
                state.workspace_scope = Some(WorkspaceScope::Local);
                cx.notify();
            })
        });
        root.update(cx, |root, cx| {
            root.state.update(cx, |state, cx| {
                state.local_device_id = Some("laptop".into());
                cx.notify();
            })
        });
        let unlinks = |cx: &mut gpui::VisualTestContext| {
            for _ in 0..4 {
                runtime.block_on(tokio::time::sleep(std::time::Duration::from_millis(10)));
                settings_redraw(cx);
            }
            service
                .0
                .lock()
                .unwrap()
                .iter()
                .filter(|method| *method == zuse_rpc::methods::REMOVE_ACCOUNT_COMPUTER)
                .count()
        };
        let remove = |selector: &'static str, cx: &mut gpui::VisualTestContext| {
            root.update(cx, |root, cx| {
                root.active_remote_workspace = Some(0);
                cx.notify();
            });
            macbook.update(cx, |macbook, cx| {
                macbook.open_settings(SettingsSection::Devices, cx)
            });
            unlinks(cx);
            let point = cx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("Missing {selector}"))
                .center();
            cx.simulate_click(point, gpui::Modifiers::default());
            unlinks(cx)
        };
        let last_toast =
            |cx: &mut gpui::VisualTestContext| cx.update(|_, cx| crate::toast::messages(cx)).pop();
        unlinks(cx);

        assert_eq!(remove("account-computer-remove-Ghost", cx), 1);

        let server_composer = server.read_with(cx, |server, _| server.composer.clone());
        set_prompt(&server_composer, "Keep this computer linked", cx);
        assert_eq!(remove("account-computer-remove-Server", cx), 1);
        assert_eq!(workspace_keys(&root, cx).len(), 2);
        assert!(last_toast(cx).is_some_and(|toast| toast.contains("Server thread")));
        set_prompt(&server_composer, "", cx);
        assert_eq!(remove("account-computer-remove-Server", cx), 2);
        assert_eq!(workspace_keys(&root, cx).len(), 1);

        let root_composer = root.read_with(cx, |root, _| root.composer.clone());
        set_prompt(&root_composer, "Draft on this computer", cx);
        assert_eq!(remove("account-computer-remove-Laptop", cx), 2);
        assert!(last_toast(cx).is_some_and(|toast| toast.contains("unsent draft")));
        set_prompt(&root_composer, "", cx);
        assert_eq!(remove("account-computer-remove-Laptop", cx), 3);
    }

    #[gpui::test]
    fn a_draft_keeps_an_account_computer_linked(cx: &mut TestAppContext) {
        let (_dir, runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let cx = &mut cx;
        let _entered = runtime.enter();
        let server = root.read_with(cx, |root, _| root.remote_workspaces[1].shell.clone());
        let composer = server.read_with(cx, |server, _| server.composer.clone());
        seed_server_chat(&server, cx);
        let service = std::sync::Arc::new(AccountService(
            Default::default(),
            serde_json::json!([{"environmentId": "server", "label": "Server"}]),
        ));
        root.update(cx, |root, cx| {
            root.state.update(cx, |state, cx| {
                state.set_test_engine(crate::state::EngineHandle::from_test_client(
                    zuse_rpc::memory_client(service.clone()),
                ));
                state.connection = ConnectionStatus::Ready;
                state.workspace_scope = Some(WorkspaceScope::Local);
                cx.notify();
            })
        });
        let unlinks = |cx: &mut gpui::VisualTestContext| {
            for _ in 0..4 {
                runtime.block_on(tokio::time::sleep(std::time::Duration::from_millis(10)));
                settings_redraw(cx);
            }
            service
                .0
                .lock()
                .unwrap()
                .iter()
                .filter(|method| *method == zuse_rpc::methods::REMOVE_ACCOUNT_COMPUTER)
                .count()
        };
        unlinks(cx);

        let show_settings = |cx: &mut gpui::VisualTestContext| {
            root.update(cx, |root, cx| {
                root.active_remote_workspace = None;
                root.open_settings(SettingsSection::Devices, cx);
            })
        };
        set_prompt(&composer, "Keep this computer linked", cx);
        show_settings(cx);
        settings_click("account-computer-remove-Server", cx);
        assert_eq!(unlinks(cx), 0);
        assert_eq!(workspace_keys(&root, cx).len(), 2);
        assert!(
            cx.update(|_, cx| crate::toast::messages(cx))
                .last()
                .is_some_and(|toast| toast.contains("Server thread")),
        );

        set_prompt(&composer, "", cx);
        show_settings(cx);
        settings_click("account-computer-remove-Server", cx);
        assert_eq!(unlinks(cx), 1);
        assert_eq!(workspace_keys(&root, cx).len(), 1);
    }

    #[gpui::test]
    fn a_draft_behind_a_question_blocks_removing_its_computer(cx: &mut TestAppContext) {
        let (_dir, _runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let cx = &mut cx;
        let server = root.read_with(cx, |root, _| root.remote_workspaces[1].shell.clone());
        let composer = server.read_with(cx, |server, _| server.composer.clone());
        seed_server_chat(&server, cx);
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
                }],
            }],
        };
        let deliver = |entry, cx: &mut gpui::VisualTestContext| {
            server.update(cx, |server, cx| {
                server.state.update(cx, |state, cx| {
                    state.transcript = vec![entry];
                    cx.notify();
                })
            });
            settings_redraw(cx);
        };
        deliver(question(false), cx);
        assert_eq!(prompt(&server, cx), "");
        let toasts = removing_server_is_blocked(&root, cx);
        assert!(
            toasts
                .iter()
                .any(|message| message.contains("\"Server thread\" has an unsent draft")),
            "{toasts:?}"
        );
        deliver(question(true), cx);
        assert_eq!(prompt(&server, cx), "Follow-up");
        set_prompt(&composer, "", cx);
        removing_server_succeeds(&root, cx);
    }

    #[gpui::test]
    fn a_draft_behind_a_queue_edit_blocks_removing_its_computer(cx: &mut TestAppContext) {
        let (_dir, _runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let cx = &mut cx;
        let server = root.read_with(cx, |root, _| root.remote_workspaces[1].shell.clone());
        let composer = server.read_with(cx, |server, _| server.composer.clone());
        seed_server_chat(&server, cx);
        set_prompt(&composer, "Follow-up", cx);
        composer.update(cx, |composer, cx| {
            composer.swap_in_queued_draft("Queued message".into(), Vec::new(), Vec::new(), cx)
        });
        set_prompt(&composer, "", cx);
        composer.read_with(cx, |composer, _| {
            assert_eq!(
                composer
                    .queue_edit_draft
                    .as_ref()
                    .map(|draft| draft.0.as_str()),
                Some("Follow-up")
            )
        });
        removing_server_is_blocked(&root, cx);
        composer.update(cx, |composer, cx| composer.clear_queue_edit_local(cx));
        settings_redraw(cx);
        assert_eq!(prompt(&server, cx), "Follow-up");
        set_prompt(&composer, "", cx);
        removing_server_succeeds(&root, cx);
    }

    #[gpui::test]
    fn a_side_chat_draft_blocks_removing_its_computer(cx: &mut TestAppContext) {
        let (_dir, _runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let cx = &mut cx;
        let server = root.read_with(cx, |root, _| root.remote_workspaces[1].shell.clone());
        seed_server_chat(&server, cx);
        let side = server.update(cx, |server, cx| {
            server._state_observation = cx.observe(&server.state, |_, _, _| {});
            let chat = serde_json::from_value(serde_json::json!({
                "id": "server-side", "parentChatId": "server-chat", "deviceId": "server",
                "archived": false, "createdAt": Utc::now()
            }))
            .unwrap();
            server.open_side_chat(chat, server.panel_key(cx), cx);
            server.side_chats[&server.side_chat_seq].composer.clone()
        });
        set_prompt(&side, "Side draft", cx);
        assert_eq!(prompt(&server, cx), "");
        let toasts = removing_server_is_blocked(&root, cx);
        assert!(
            toasts
                .iter()
                .any(|message| message.contains("has an unsent draft")),
            "{toasts:?}"
        );
        set_prompt(&side, "", cx);
        removing_server_succeeds(&root, cx);
    }

    #[gpui::test]
    fn unanswered_question_pages_block_removing_their_computer(cx: &mut TestAppContext) {
        let (_dir, _runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let cx = &mut cx;
        let server = root.read_with(cx, |root, _| root.remote_workspaces[1].shell.clone());
        let composer = server.read_with(cx, |server, _| server.composer.clone());
        seed_server_chat(&server, cx);
        let page = |id: &str, header: &str| zuse_protocol::UserInputQuestion {
            approval_prompt: None,
            approval: None,
            id: id.into(),
            header: header.into(),
            question: format!("{header}?"),
            options: vec!["Yes".into(), "No".into()],
            multi_select: false,
            prefill: None,
            multiline: false,
        };
        let ask = |request: &str, resolved: bool, cx: &mut gpui::VisualTestContext| {
            server.update(cx, |server, cx| {
                server.state.update(cx, |state, cx| {
                    state.transcript = vec![zuse_doc::SessionMessageEntry {
                        duration_ms: None,
                        id: format!("{request}-message"),
                        role: zuse_doc::MessageRole::Assistant,
                        created_at: 0,
                        device_id: "server".into(),
                        status: None,
                        continuation_of: None,
                        parts: vec![zuse_doc::MessagePart::Input {
                            id: format!("{request}-input"),
                            request_id: request.into(),
                            resolved,
                            questions: vec![page("first", "First"), page("second", "Second")],
                        }],
                    }];
                    cx.notify();
                })
            });
            settings_redraw(cx);
        };
        let show_server = |cx: &mut gpui::VisualTestContext| {
            server.update(cx, |server, cx| {
                server.state.update(cx, |state, cx| {
                    state.connection = ConnectionStatus::Ready;
                    state.workspace_scope = Some(WorkspaceScope::Local);
                    cx.notify();
                })
            });
            root.update(cx, |root, cx| {
                root.active_remote_workspace = Some(1);
                cx.notify();
            });
            settings_redraw(cx);
        };

        ask("typed", false, cx);
        show_server(cx);
        let input = composer.read_with(cx, |composer, cx| composer.input.read(cx).focus_handle(cx));
        cx.update(|window, cx| window.focus(&input, cx));
        cx.simulate_input("First answer");
        assert_eq!(prompt(&server, cx), "First answer");
        settings_click("question-send", cx);
        assert_eq!(prompt(&server, cx), "");
        removing_server_is_blocked(&root, cx);
        ask("typed", true, cx);

        ask("picked", false, cx);
        show_server(cx);
        settings_click("question-option-0", cx);
        assert_eq!(prompt(&server, cx), "");
        removing_server_is_blocked(&root, cx);
        ask("picked", true, cx);
        removing_server_succeeds(&root, cx);
    }

    #[gpui::test]
    fn parked_files_screenshots_and_notes_block_removing_their_computer(cx: &mut TestAppContext) {
        let (_dir, _runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let cx = &mut cx;
        let server = root.read_with(cx, |root, _| root.remote_workspaces[1].shell.clone());
        let composer = server.read_with(cx, |server, _| server.composer.clone());
        seed_server_chat(&server, cx);
        server.update(cx, |server, cx| server.open_new_session(None, cx));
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
            composer.attachments.insert(
                "server-chat".into(),
                vec![crate::attachments::stage_clipboard_image(image)],
            );
        });
        blocked_by_parked(cx);
        composer.update(cx, |composer, _| composer.attachments.clear());

        composer.update(cx, |composer, _| {
            composer
                .appshots
                .insert("server-chat".into(), vec![crate::appshots::tests::shot()]);
        });
        blocked_by_parked(cx);
        composer.update(cx, |composer, _| composer.appshots.clear());

        let comment = crate::comments::ReviewComment::new(
            "src/lib.rs",
            crate::comments::CommentSide::New,
            1,
            "Tighten this",
        );
        let comment_id = comment.id.clone();
        server.update(cx, |server, cx| {
            server.state.update(cx, |state, _| {
                state.add_review_comment("server-chat", comment)
            })
        });
        blocked_by_parked(cx);
        server.update(cx, |server, cx| {
            server.state.update(cx, |state, _| {
                state.remove_review_comment("server-chat", &comment_id)
            })
        });

        server.update(cx, |server, cx| {
            server.state.update(cx, |state, _| {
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
            })
        });
        blocked_by_parked(cx);
        server.update(cx, |server, cx| {
            server.state.update(cx, |state, _| {
                state.remove_context_item("server-chat", "note")
            })
        });
        removing_server_succeeds(&root, cx);
    }

    #[gpui::test]
    fn an_attachment_still_loading_blocks_removing_its_computer(cx: &mut TestAppContext) {
        let (dir, _runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let cx = &mut cx;
        let server = root.read_with(cx, |root, _| root.remote_workspaces[1].shell.clone());
        let composer = server.read_with(cx, |server, _| server.composer.clone());
        let path = dir.path().join("attachment.bmp");
        image::RgbImage::new(32, 32).save(&path).unwrap();
        let remove = cx
            .debug_bounds("saved-computer-remove-Server")
            .expect("Remove button")
            .center();
        cx.update(|window, cx| {
            composer.update(cx, |composer, cx| {
                composer.add_paths(vec![path], cx);
                assert!(!composer.has_draft(cx));
            });
            window.dispatch_event(
                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    button: gpui::MouseButton::Left,
                    position: remove,
                    modifiers: gpui::Modifiers::default(),
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            window.dispatch_event(
                gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                    button: gpui::MouseButton::Left,
                    position: remove,
                    modifiers: gpui::Modifiers::default(),
                    click_count: 1,
                }),
                cx,
            );
        });
        settings_redraw(cx);
        assert_eq!(
            composer.read_with(cx, |composer, _| composer.staged().len()),
            1
        );
        assert_eq!(workspace_keys(&root, cx).len(), 2, "Server was removed");
        composer.update(cx, |composer, _| composer.attachments.clear());
        removing_server_succeeds(&root, cx);
    }

    #[gpui::test]
    fn activity_lower_shelves_stay_inside_the_shared_scroll_viewport(cx: &mut TestAppContext) {
        let (_dir, root, _server, cx) = composer_menu_fixture(cx);
        root.update(cx, |root, cx| {
            root.set_sidebar_layout(zuse_protocol::activity::SidebarLayout::Activity, cx)
        });
        for _ in 0..4 {
            menu_redraw(cx);
            cx.run_until_parked();
        }
        let settled = cx
            .debug_bounds("activity-shelf-settled")
            .expect("Settled remains visible");
        root.read_with(cx, |root, _| {
            let viewport = root.sidebar_scroll.bounds();
            assert!(settled.top() >= viewport.top());
            assert!(
                settled.bottom() <= viewport.bottom(),
                "The heading above Activity must not push Settled below the scroll viewport"
            );
        });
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

    #[gpui::test]
    fn sidebar_undo_restores_a_regular_remote_archive_before_the_reply(cx: &mut TestAppContext) {
        let (_dir, _runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let _guard = _runtime.enter();
        let cx = &mut cx;
        let server = root.read_with(cx, |root, _| root.remote_workspaces[1].shell.clone());
        seed_server_chat(&server, cx);
        let held = hold_server_engine(&server, cx);
        server.update(cx, |server, cx| {
            assert!(!server.sidebar_activity());
            server.set_chat_archived("server-chat".into(), true, cx);
            assert!(server.state.read(cx).chat_is_archived("server-chat"));
        });
        cx.run_until_parked();
        cx.simulate_keystrokes(&settings::platform_combo("mod-z"));
        cx.run_until_parked();
        server.read_with(cx, |server, cx| {
            assert!(!server.state.read(cx).chat_is_archived("server-chat"))
        });
        root.update(cx, |root, cx| {
            assert!(!root.undo_sidebar_change(cx), "Undo is consumed once")
        });
        drop(held);
        _runtime.block_on(tokio::time::sleep(Duration::from_millis(20)));
        cx.run_until_parked();
    }

    #[gpui::test]
    fn sidebar_undo_never_restores_a_previous_account(cx: &mut TestAppContext) {
        let (_dir, _runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let _guard = _runtime.enter();
        let cx = &mut cx;
        let server = root.read_with(cx, |root, _| root.remote_workspaces[1].shell.clone());
        seed_server_chat(&server, cx);
        let held = hold_server_engine(&server, cx);
        server.update(cx, |server, cx| {
            server.set_chat_archived("server-chat".into(), true, cx)
        });
        cx.run_until_parked();
        server.update(cx, |server, cx| {
            server
                .state
                .update(cx, |state, _| state.runtime_generation += 1)
        });
        root.update(cx, |root, cx| {
            root.undo_sidebar_change(cx);
        });
        server.read_with(cx, |server, cx| {
            assert!(server.state.read(cx).chat_is_archived("server-chat"))
        });
        drop(held);
        _runtime.block_on(tokio::time::sleep(Duration::from_millis(20)));
        cx.run_until_parked();
    }

    #[gpui::test]
    fn sidebar_undo_waits_for_attention_confirmation_and_preserves_snooze_deadline(
        cx: &mut TestAppContext,
    ) {
        use zuse_protocol::{AttentionEntry, AttentionPolicy, AttentionRequest, AttentionTarget};
        let (_dir, _runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let _guard = _runtime.enter();
        let cx = &mut cx;
        let server = root.read_with(cx, |root, _| root.remote_workspaces[1].shell.clone());
        seed_server_chat(&server, cx);
        let (out, _requests) = tokio::sync::mpsc::channel(256);
        let (_reply, input) = tokio::sync::mpsc::channel(256);
        let until = Utc::now() + chrono::Duration::hours(2);
        let since = Some(Utc::now() - chrono::Duration::hours(1));
        let target = AttentionTarget::thread("server-chat");
        server.update(cx, |server, cx| {
            server._state_observation = cx.observe(&server.state, |_, _, _| {});
            server.state.update(cx, |state, _| {
                state.set_test_engine(
                    crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(
                        out, input,
                    ))
                    .with_test_capabilities(&[zuse_protocol::capabilities::THREAD_ATTENTION_V1]),
                );
                state.apply_sidebar_preferences(zuse_protocol::SidebarPreferencesState {
                    initialized: true,
                    attention: vec![AttentionEntry {
                        target: target.clone(),
                        policy: AttentionPolicy::Snoozed {
                            change_id: "before".into(),
                            until,
                            since,
                        },
                    }],
                    ..Default::default()
                });
            });
            server.change_attention(target.clone(), AttentionRequest::Settled, cx);
        });
        cx.run_until_parked();
        let after = server.read_with(cx, |server, cx| {
            server
                .state
                .read(cx)
                .attention_policy(&target)
                .unwrap()
                .clone()
        });
        root.update(cx, |root, cx| {
            assert!(root.undo_sidebar_change(cx));
        });
        cx.run_until_parked();
        server.read_with(cx, |server, cx| {
            assert_eq!(
                server.state.read(cx).attention_policy(&target),
                Some(&after),
                "The inverse waits for the first write"
            )
        });
        server.update(cx, |server, cx| {
            server.state.update(cx, |state, _| {
                state.resolve_attention_change(
                    &after.change_id().to_owned(),
                    false,
                    Some(zuse_protocol::SidebarPreferencesState {
                        initialized: true,
                        attention: vec![AttentionEntry {
                            target: target.clone(),
                            policy: after,
                        }],
                        ..Default::default()
                    }),
                );
            })
        });
        cx.executor().advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
        server.read_with(cx, |server, cx| assert!(matches!(server.state.read(cx).attention_policy(&target), Some(AttentionPolicy::Snoozed { until: restored, since: restored_since, .. }) if *restored == until && *restored_since == since)));
    }

    #[gpui::test]
    fn sidebar_undo_expires_after_five_seconds(cx: &mut TestAppContext) {
        let (_dir, _runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let _guard = _runtime.enter();
        let cx = &mut cx;
        root.update(cx, |root, cx| {
            root.remember_sidebar_change(
                super::super::sidebar_undo::Change::Archive {
                    chat: "missing".into(),
                    before: false,
                    after: true,
                },
                "Thread archived",
                cx,
            )
        });
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_secs(5));
        cx.run_until_parked();
        root.update(cx, |root, cx| assert!(!root.undo_sidebar_change(cx)));
    }

    fn hold_server_engine(
        server: &Entity<Shell>,
        cx: &mut gpui::VisualTestContext,
    ) -> (
        tokio::sync::mpsc::Receiver<String>,
        tokio::sync::mpsc::Sender<String>,
    ) {
        let (send, requests) = tokio::sync::mpsc::channel(256);
        let (reply, receive) = tokio::sync::mpsc::channel(256);
        let engine =
            crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(send, receive));
        server.update(cx, |server, cx| {
            server._state_observation = cx.observe(&server.state, |_, _, _| {});
            server.state.update(cx, |state, cx| {
                state.set_test_engine(engine);
                state.connection = ConnectionStatus::Ready;
                state.workspace_scope = Some(WorkspaceScope::Local);
                cx.notify();
            });
        });
        (requests, reply)
    }

    fn ask_server(
        server: &Entity<Shell>,
        question: &str,
        cx: &mut gpui::VisualTestContext,
    ) -> (
        tokio::sync::mpsc::Receiver<String>,
        tokio::sync::mpsc::Sender<String>,
    ) {
        let held = hold_server_engine(server, cx);
        server.update(cx, |server, cx| {
            server.state.update(cx, |state, cx| {
                state.transcript = vec![zuse_doc::SessionMessageEntry {
                    duration_ms: None,
                    id: "question-message".into(),
                    role: zuse_doc::MessageRole::Assistant,
                    created_at: 0,
                    device_id: "server".into(),
                    status: None,
                    continuation_of: None,
                    parts: vec![zuse_doc::MessagePart::Input {
                        id: "question-input".into(),
                        request_id: "question-request".into(),
                        resolved: false,
                        questions: vec![zuse_protocol::UserInputQuestion {
                            approval_prompt: None,
                            approval: None,
                            id: question.into(),
                            header: "Question".into(),
                            question: "What should the agent do?".into(),
                            options: vec![],
                            multi_select: false,
                            prefill: None,
                            multiline: false,
                        }],
                    }],
                }];
                cx.notify();
            });
        });
        settings_redraw(cx);
        held
    }

    fn reply_to(
        text: &str,
        requests: &mut tokio::sync::mpsc::Receiver<String>,
        reply: &tokio::sync::mpsc::Sender<String>,
        runtime: &tokio::runtime::Runtime,
        cx: &mut gpui::VisualTestContext,
    ) {
        let request = std::iter::from_fn(|| requests.try_recv().ok())
            .find(|request| request.contains(text))
            .expect("answer sent to the computer");
        acknowledge(&request, reply, runtime, cx);
    }

    fn acknowledge(
        request: &str,
        reply: &tokio::sync::mpsc::Sender<String>,
        runtime: &tokio::runtime::Runtime,
        cx: &mut gpui::VisualTestContext,
    ) {
        let request: serde_json::Value = serde_json::from_str(request).unwrap();
        runtime.block_on(async {
            reply
                .send(serde_json::json!({"id": request["id"], "ok": null}).to_string())
                .await
                .unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        });
        settings_redraw(cx);
    }

    #[gpui::test]
    fn an_answer_awaiting_its_reply_blocks_removing_its_computer(cx: &mut TestAppContext) {
        let (_dir, runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let cx = &mut cx;
        let server = root.read_with(cx, |root, _| root.remote_workspaces[1].shell.clone());
        let composer = server.read_with(cx, |server, _| server.composer.clone());
        seed_server_chat(&server, cx);
        let _entered = runtime.enter();
        let (mut requests, reply) = ask_server(&server, "question", cx);
        root.update(cx, |root, cx| {
            root.active_remote_workspace = Some(1);
            cx.notify();
        });
        settings_redraw(cx);
        let input = composer.read_with(cx, |composer, cx| composer.input.read(cx).focus_handle(cx));
        cx.update(|window, cx| window.focus(&input, cx));
        cx.simulate_input("Send this answer");
        settings_click("question-send", cx);
        assert_eq!(prompt(&server, cx), "");
        let toasts = removing_server_is_blocked(&root, cx);
        assert!(toasts.iter().any(|toast| toast.contains("Server thread")));
        reply_to("Send this answer", &mut requests, &reply, &runtime, cx);
        removing_server_succeeds(&root, cx);
    }

    fn two_answers_awaiting_replies(first_reply_lands_first: bool, cx: &mut TestAppContext) {
        let (_dir, runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let cx = &mut cx;
        let server = root.read_with(cx, |root, _| root.remote_workspaces[1].shell.clone());
        let composer = server.read_with(cx, |server, _| server.composer.clone());
        seed_server_chat(&server, cx);
        let _entered = runtime.enter();
        let (mut requests, reply) = ask_server(&server, "question", cx);
        root.update(cx, |root, cx| {
            root.active_remote_workspace = Some(1);
            cx.notify();
        });
        settings_redraw(cx);
        let input = composer.read_with(cx, |composer, cx| composer.input.read(cx).focus_handle(cx));
        cx.update(|window, cx| window.focus(&input, cx));
        cx.simulate_input("First answer");
        settings_click("question-send", cx);
        let mut question =
            server.read_with(cx, |server, cx| server.state.read(cx).transcript[0].clone());
        let zuse_doc::MessagePart::Input { request_id, .. } = &mut question.parts[0] else {
            panic!("fixture needs a question");
        };
        *request_id = "second-request".into();
        server.update(cx, |server, cx| {
            server.state.update(cx, |state, cx| {
                let mut chat = state.chats[0].clone();
                chat.id = "second-chat".into();
                chat.title = Some("Second thread".into());
                state.chats.push(chat);
                cx.notify();
            });
            server.open_chat("second-chat".into(), cx);
            server.state.update(cx, |state, cx| {
                state.transcript = vec![question];
                cx.notify();
            });
        });
        settings_redraw(cx);
        cx.update(|window, cx| window.focus(&input, cx));
        cx.simulate_input("Second answer");
        settings_click("question-send", cx);
        assert_eq!(prompt(&server, cx), "");
        let frames: Vec<String> = std::iter::from_fn(|| requests.try_recv().ok()).collect();
        let frame = |text: &str| {
            frames
                .iter()
                .find(|frame| frame.contains(text))
                .unwrap_or_else(|| panic!("{text} sent to the computer"))
                .clone()
        };
        let (early, late) = if first_reply_lands_first {
            (frame("First answer"), frame("Second answer"))
        } else {
            (frame("Second answer"), frame("First answer"))
        };
        acknowledge(&early, &reply, &runtime, cx);
        removing_server_is_blocked(&root, cx);
        acknowledge(&late, &reply, &runtime, cx);
        removing_server_succeeds(&root, cx);
    }

    #[gpui::test]
    fn two_answers_block_removing_until_both_replies_land(cx: &mut TestAppContext) {
        two_answers_awaiting_replies(true, cx);
    }

    #[gpui::test]
    fn two_answers_block_removing_until_both_replies_land_in_reverse(cx: &mut TestAppContext) {
        two_answers_awaiting_replies(false, cx);
    }

    #[gpui::test]
    fn deleted_chats_take_their_unsent_input_with_them(cx: &mut TestAppContext) {
        let (_dir, runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let cx = &mut cx;
        let server = root.read_with(cx, |root, _| root.remote_workspaces[1].shell.clone());
        let composer = server.read_with(cx, |server, _| server.composer.clone());
        seed_server_chat(&server, cx);
        let _entered = runtime.enter();
        let (mut requests, reply) = hold_server_engine(&server, cx);
        server.update(cx, |server, cx| {
            server.state.update(cx, |state, cx| {
                for (id, title) in [
                    ("open-chat", "Open thread"),
                    ("remote-chat", "Remote thread"),
                ] {
                    let mut chat = state.chats[0].clone();
                    chat.id = id.into();
                    chat.title = Some(title.into());
                    state.chats.push(chat);
                }
                cx.notify();
            })
        });
        let keep_chats = |ids: &[&str], cx: &mut gpui::VisualTestContext| {
            server.update(cx, |server, cx| {
                server.state.update(cx, |state, cx| {
                    let chats = state
                        .chats
                        .iter()
                        .filter(|chat| ids.contains(&chat.id.as_str()))
                        .cloned()
                        .collect();
                    state.apply_chats(chats);
                    cx.notify();
                })
            });
            settings_redraw(cx);
        };
        let no_unsent_input = |cx: &mut gpui::VisualTestContext| {
            server.read_with(cx, |server, cx| {
                assert_eq!(server.unsent_input(cx).map(|(_, chat)| chat), None)
            })
        };

        set_prompt(&composer, "Parked in a chat I delete", cx);
        server.update(cx, |server, cx| server.open_new_session(None, cx));
        settings_redraw(cx);
        server.update(cx, |server, cx| {
            server.delete_chat("server-chat".into(), cx)
        });
        settings_redraw(cx);
        reply_to("forceDeleteChat", &mut requests, &reply, &runtime, cx);
        no_unsent_input(cx);

        server.update(cx, |server, cx| server.open_chat("open-chat".into(), cx));
        settings_redraw(cx);
        set_prompt(&composer, "On screen in a chat I delete", cx);
        server.update(cx, |server, cx| server.delete_chat("open-chat".into(), cx));
        settings_redraw(cx);
        reply_to("forceDeleteChat", &mut requests, &reply, &runtime, cx);
        keep_chats(&["remote-chat"], cx);
        no_unsent_input(cx);

        server.update(cx, |server, cx| server.open_chat("remote-chat".into(), cx));
        settings_redraw(cx);
        set_prompt(&composer, "Parked in a chat deleted elsewhere", cx);
        server.update(cx, |server, cx| server.open_new_session(None, cx));
        settings_redraw(cx);
        composer.update(cx, |composer, _| {
            composer
                .appshots
                .insert("remote-chat".into(), vec![crate::appshots::tests::shot()]);
        });
        server.update(cx, |server, cx| {
            server.state.update(cx, |state, _| {
                state.add_review_comment(
                    "remote-chat",
                    crate::comments::ReviewComment::new(
                        "src/lib.rs",
                        crate::comments::CommentSide::New,
                        1,
                        "Tighten this",
                    ),
                );
                state.add_context_item(
                    "remote-chat",
                    crate::context_items::ContextItem {
                        id: "note".into(),
                        source_key: "note".into(),
                        label: "Note".into(),
                        body: "Keep this in mind".into(),
                        browser_annotation: None,
                    },
                );
            })
        });
        removing_server_is_blocked(&root, cx);
        keep_chats(&[], cx);
        no_unsent_input(cx);
        removing_server_succeeds(&root, cx);
    }

    fn delete_server_chats(server: &Entity<Shell>, cx: &mut gpui::VisualTestContext) {
        server.update(cx, |server, cx| {
            server.state.update(cx, |state, cx| {
                state.apply_chats(Vec::new());
                cx.notify();
            })
        });
    }

    #[gpui::test]
    fn an_attachment_finishing_after_its_chat_is_deleted_is_dropped(cx: &mut TestAppContext) {
        let (dir, _runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let cx = &mut cx;
        let server = root.read_with(cx, |root, _| root.remote_workspaces[1].shell.clone());
        let composer = server.read_with(cx, |server, _| server.composer.clone());
        seed_server_chat(&server, cx);
        let path = dir.path().join("late.bmp");
        image::RgbImage::new(32, 32).save(&path).unwrap();
        composer.update(cx, |composer, cx| {
            composer.add_paths(vec![path], cx);
            assert!(composer.unsent_input_key(cx).is_some());
        });
        delete_server_chats(&server, cx);
        settings_redraw(cx);
        server.read_with(cx, |server, cx| {
            assert!(server.state.read(cx).vanished_chats.contains("server-chat"));
            assert!(!server.composer.read(cx).key_has_draft("server-chat", cx));
            assert_eq!(server.unsent_input(cx).map(|(_, chat)| chat), None);
        });
        removing_server_succeeds(&root, cx);
    }

    #[gpui::test]
    fn files_picked_after_their_chat_is_deleted_are_dropped(cx: &mut TestAppContext) {
        let (dir, _runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let cx = &mut cx;
        let server = root.read_with(cx, |root, _| root.remote_workspaces[1].shell.clone());
        let composer = server.read_with(cx, |server, _| server.composer.clone());
        seed_server_chat(&server, cx);
        let path = dir.path().join("picked.bmp");
        image::RgbImage::new(32, 32).save(&path).unwrap();
        server.update(cx, |server, cx| {
            server.state.update(cx, |state, cx| {
                state.connection = ConnectionStatus::Ready;
                state.workspace_scope = Some(WorkspaceScope::Local);
                cx.notify();
            })
        });
        root.update(cx, |root, cx| {
            root.active_remote_workspace = Some(1);
            cx.notify();
        });
        settings_click("composer-attach", cx);
        let menu = cx.debug_bounds("composer-add-menu").expect("add menu");
        cx.simulate_click(
            gpui::point(menu.center().x, menu.top() + menu.size.height / 4.),
            gpui::Modifiers::default(),
        );
        settings_redraw(cx);
        assert!(cx.did_prompt_for_paths());
        assert!(composer.read_with(cx, |composer, cx| composer.unsent_input_key(cx).is_some()));
        delete_server_chats(&server, cx);
        settings_redraw(cx);
        cx.simulate_path_prompt_response(move |_| Some(vec![path]));
        settings_redraw(cx);
        server.read_with(cx, |server, cx| {
            assert!(!server.composer.read(cx).key_has_draft("server-chat", cx));
            assert_eq!(server.unsent_input(cx).map(|(_, chat)| chat), None);
        });
        removing_server_succeeds(&root, cx);
    }

    #[gpui::test]
    fn a_secret_awaiting_its_reply_blocks_removing_its_computer(cx: &mut TestAppContext) {
        let (_dir, runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let cx = &mut cx;
        let server = root.read_with(cx, |root, _| root.remote_workspaces[1].shell.clone());
        let composer = server.read_with(cx, |server, _| server.composer.clone());
        seed_server_chat(&server, cx);
        let _entered = runtime.enter();
        let (mut requests, reply) = ask_server(&server, "private-secret:token", cx);
        root.update(cx, |root, cx| {
            root.active_remote_workspace = Some(1);
            cx.notify();
        });
        settings_redraw(cx);
        composer.update(cx, |composer, cx| {
            let (_, secret) = composer.private_input.clone().expect("secret field");
            secret.update(cx, |secret, cx| secret.set_value("hunter2".into(), cx));
        });
        settings_click("question-send", cx);
        composer.read_with(cx, |composer, _| assert!(composer.private_input.is_none()));
        let toasts = removing_server_is_blocked(&root, cx);
        assert!(toasts.iter().any(|toast| toast.contains("Server thread")));
        reply_to("hunter2", &mut requests, &reply, &runtime, cx);
        removing_server_succeeds(&root, cx);
    }

    #[gpui::test]
    fn a_saving_cloud_queue_edit_blocks_removing_its_computer(cx: &mut TestAppContext) {
        let (_dir, runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let cx = &mut cx;
        let server = root.read_with(cx, |root, _| root.remote_workspaces[1].shell.clone());
        let _entered = runtime.enter();
        let view = server.update(cx, |server, cx| {
            let target = crate::state::CloudTarget {
                controller: crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(
                    std::sync::Arc::new(PendingCloud),
                )),
                subject: "owner".into(),
                organization: None,
                workspace: "task".into(),
                initial_session: "session".into(),
            };
            let boot = server.boot.clone();
            let view = cx.new(|cx| {
                crate::shell::cloud_conversation::CloudConversation::new(
                    target,
                    serde_json::json!({"workspaceId": "task", "state": "running"}),
                    serde_json::Value::Null,
                    boot,
                    cx,
                )
            });
            server.retain_cloud_tab(&view, cx);
            view
        });
        let composer = view.read_with(cx, |view, _| view.composer.clone());
        composer.update(cx, |composer, cx| {
            composer.editing_queued = Some("row".into());
            composer.queue_edit_lease_id = Some("lease".into());
            composer.queue_edit_base_text_hash = Some("hash".into());
            composer.queue_edit_revision = Some(3);
            composer.queue_edit_chat_id = Some("session".into());
            composer.queue_edit_host_device_id = Some("cloud:task".into());
            composer.swap_in_queued_draft(
                "Edited queued message".into(),
                vec![crate::attachments::StagedAttachment::from_file(
                    "note.txt",
                    b"an added file".to_vec(),
                )],
                Vec::new(),
                cx,
            );
            assert!(composer.commit_queue_edit(cx));
            assert!(composer.queue_edit_saving.is_some());
            assert!(!composer.has_draft(cx));
        });
        removing_server_is_blocked(&root, cx);
        composer.update(cx, |composer, _| composer.queue_edit_saving = None);
        removing_server_succeeds(&root, cx);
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

    #[gpui::test]
    fn a_cloud_chat_draft_blocks_removing_its_computer(cx: &mut TestAppContext) {
        let (_dir, runtime, _, root, mut cx) = saved_computers_fixture(cx);
        let cx = &mut cx;
        let server = root.read_with(cx, |root, _| root.remote_workspaces[1].shell.clone());
        let _entered = runtime.enter();
        let view = server.update(cx, |server, cx| {
            let target = crate::state::CloudTarget {
                controller: crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(
                    std::sync::Arc::new(PendingCloud),
                )),
                subject: "owner".into(),
                organization: None,
                workspace: "task".into(),
                initial_session: "session".into(),
            };
            let boot = server.boot.clone();
            let view = cx.new(|cx| {
                crate::shell::cloud_conversation::CloudConversation::new(
                    target,
                    serde_json::json!({"workspaceId": "task", "state": "running"}),
                    serde_json::Value::Null,
                    boot,
                    cx,
                )
            });
            server.retain_cloud_tab(&view, cx);
            view
        });
        let cloud_composer = view.read_with(cx, |view, _| view.composer.clone());
        set_prompt(&cloud_composer, "Cloud draft", cx);
        assert_eq!(prompt(&server, cx), "");
        removing_server_is_blocked(&root, cx);
        set_prompt(&cloud_composer, "", cx);
        removing_server_succeeds(&root, cx);
    }

    #[gpui::test]
    fn saved_computers_are_removed_from_settings(cx: &mut TestAppContext) {
        let (_dir, _runtime, boot, root, mut cx) = saved_computers_fixture(cx);
        let cx = &mut cx;
        let redraw = settings_redraw;
        let click = settings_click;
        let keys = workspace_keys;
        let saved = keys(&root, cx);
        root.update(cx, |root, cx| {
            root.remote_workspaces[0].shell.update(cx, |macbook, cx| {
                macbook.state.update(cx, |state, cx| {
                    state.connection = ConnectionStatus::Failed("Disconnected".into());
                    cx.notify();
                })
            })
        });
        redraw(cx);
        let offline = cx
            .debug_bounds("saved-computer-offline-MacBook")
            .expect("MacBook shows Offline");
        assert!(offline.size.width > px(20.), "Offline is drawn");

        let server = root.read_with(cx, |root, _| root.remote_workspaces[1].shell.clone());
        let composer = server.read_with(cx, |server, _| server.composer.clone());
        seed_server_chat(&server, cx);
        set_prompt(&composer, "Unsent", cx);
        server.update(cx, |server, cx| server.open_new_session(None, cx));
        redraw(cx);
        composer.read_with(cx, |composer, cx| {
            assert!(!composer.has_draft(cx));
            assert!(composer.key_has_draft("server-chat", cx));
        });
        let toasts = removing_server_is_blocked(&root, cx);
        assert!(
            toasts
                .iter()
                .any(|message| message.contains("\"Server thread\" has an unsent draft")),
            "{toasts:?}"
        );
        server.update(cx, |server, cx| server.open_chat("server-chat".into(), cx));
        redraw(cx);
        set_prompt(&composer, "", cx);
        server.update(cx, |server, cx| server.open_new_session(None, cx));
        root.update(cx, |root, cx| {
            root.active_remote_workspace = None;
            root.open_settings(SettingsSection::Devices, cx);
        });

        click("saved-computer-remove-Server", cx);
        assert_eq!(keys(&root, cx), [saved[0].clone()]);
        assert!(cx.debug_bounds("saved-computer-remove-Server").is_none());
        assert!(cx.debug_bounds("saved-computer-remove-MacBook").is_some());

        root.update(cx, |root, cx| {
            root.remote_workspaces[0].shell.update(cx, |macbook, cx| {
                macbook
                    .composer
                    .update(cx, |composer, cx| composer.suggest_prompt("Unsent", cx))
            });
        });
        click("saved-computer-remove-MacBook", cx);
        assert_eq!(keys(&root, cx), [saved[0].clone()]);
        root.read_with(cx, |root, _| {
            assert_eq!(root.active_remote_workspace, Some(0))
        });

        let reloaded = cx.update(|_, cx| {
            cx.new(|cx| {
                let state = cx.new(|_| AppState::new());
                let mut shell = Shell::new(state, boot.clone(), cx);
                shell.restore_computers(cx);
                shell
            })
        });
        assert_eq!(keys(&reloaded, cx), [saved[0].clone()]);

        root.update(cx, |root, cx| {
            let owner = cx.entity().downgrade();
            let boot = root.boot.clone();
            let linked = cx.new(|cx| {
                let state = cx.new(|_| AppState::new());
                let mut shell = Shell::new(state, boot, cx);
                shell.sidebar_owner = Some(owner);
                seed_computer(&mut shell, "Linked", cx);
                shell
            });
            let observation = cx.observe(&linked, |_, _, cx| cx.notify());
            root.remote_workspaces.push(Workspace {
                key: "account:linked".into(),
                label: "Linked".into(),
                collapsed: false,
                removed: false,
                shell: linked,
                _observation: observation,
            });
            root.open_settings(SettingsSection::Devices, cx);
        });
        redraw(cx);
        assert!(cx.debug_bounds("saved-computer-remove-MacBook").is_some());
        assert!(cx.debug_bounds("saved-computer-remove-Linked").is_none());
    }

    #[gpui::test]
    fn a_cliproxyapi_chat_shows_the_cliproxyapi_mark(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            settings::init(settings::UiSettings::default(), dir.path(), cx);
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
        });
        let boot = EngineBootConfig {
            target: None,
            data_dir: dir.path().into(),
            ipc_port: 0,
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None,
            org_id: None,
            workos_client_id: None,
            default_harness: zuse_protocol::HarnessId::Mock,
        };
        let (_, cx) = cx.add_window_view(|_, cx| {
            let root = cx.new(|cx| {
                let state = cx.new(|_| AppState::new());
                let mut shell = Shell::new(state, boot, cx);
                seed_computer(&mut shell, "local", cx);
                shell.debug_gate = Some(GatePhase::Ready);
                shell.state.update(cx, |state, _| {
                    let chat = |id: &str, thread: Option<&str>, options: serde_json::Value| {
                        serde_json::from_value(serde_json::json!({
                            "id": id, "title": id, "spaceId": "project", "deviceId": "local",
                            "threadId": thread, "archived": false, "createdAt": Utc::now(),
                            "config": {"harness": "claude-code", "model": "claude-haiku-4-5",
                                "reasoning": null, "modelOptions": options, "sandbox": "read-only"}
                        }))
                        .unwrap()
                    };
                    let proxy = serde_json::json!({"zuseClaudeConnection": "proxy"});
                    state.chats = vec![
                        chat("proxy-chat", None, proxy),
                        chat("account-chat", None, serde_json::json!({})),
                        chat("account-sibling", Some("proxy-chat"), serde_json::json!({})),
                    ];
                });
                shell
            });
            root.update(cx, |root, cx| {
                root.open_chat("account-chat".into(), cx);
                root.open_chat("proxy-chat".into(), cx);
            });
            SidebarHost(root, true)
        });
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear();
            });
        }
        for selector in [
            "thread-mark-proxy-chat-CLIProxyAPI",
            "thread-mark-account-sibling-Claude Code",
            "chat-agent-proxy-chat-CLIProxyAPI",
            "chat-agent-account-chat-Claude Code",
        ] {
            assert!(cx.debug_bounds(selector).is_some(), "Missing {selector}");
        }
    }

    #[gpui::test]
    fn a_chat_its_proxy_refuses_points_to_cliproxyapi_not_the_claude_account(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            settings::init(settings::UiSettings::default(), dir.path(), cx);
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
        });
        let boot = EngineBootConfig {
            target: None,
            data_dir: dir.path().into(),
            ipc_port: 0,
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None,
            org_id: None,
            workos_client_id: None,
            default_harness: zuse_protocol::HarnessId::Mock,
        };
        let (root, cx) = cx.add_window_view(|_, cx| {
            let root = cx.new(|cx| {
                let state = cx.new(|_| AppState::new());
                let mut shell = Shell::new(state, boot, cx);
                seed_computer(&mut shell, "local", cx);
                shell.debug_gate = Some(GatePhase::Ready);
                shell.state.update(cx, |state, _| {
                    let chat = |id: &str, device: &str, options: serde_json::Value| {
                        serde_json::from_value(serde_json::json!({
                            "id": id, "title": id, "spaceId": "project", "deviceId": device,
                            "archived": false, "createdAt": Utc::now(),
                            "config": {"harness": "claude-code", "model": "claude-haiku-4-5",
                                "reasoning": null, "modelOptions": options, "sandbox": "read-only"}
                        }))
                        .unwrap()
                    };
                    let proxy = serde_json::json!({"zuseClaudeConnection": "proxy"});
                    state.chats = vec![
                        chat("studio-chat", "studio", proxy.clone()),
                        chat("proxy-chat", "local", proxy),
                        chat("account-chat", "local", serde_json::json!({})),
                    ];
                });
                shell
            });
            SidebarHost(root, true)
        });
        let root = root.read_with(cx, |host, _| host.0.clone());
        let redraw = |cx: &mut gpui::VisualTestContext| {
            for _ in 0..3 {
                cx.run_until_parked();
                cx.update(|window, cx| {
                    window.refresh();
                    window.draw(cx).clear();
                });
            }
        };
        let failed = |chat: &str, message: &str, cx: &mut gpui::VisualTestContext| {
            root.update(cx, |root, cx| {
                root.open_chat(chat.into(), cx);
                root.state.update(cx, |state, cx| {
                    let entry = |id: &str, role, part| zuse_doc::SessionMessageEntry {
                        id: format!("{chat}-{id}"),
                        role,
                        parts: vec![part],
                        created_at: 0,
                        device_id: "local".into(),
                        status: None,
                        continuation_of: None,
                        duration_ms: None,
                    };
                    state.transcript = vec![
                        entry(
                            "ask",
                            zuse_doc::MessageRole::User,
                            zuse_doc::MessagePart::Text {
                                id: "t".into(),
                                text: "Hello".into(),
                            },
                        ),
                        entry(
                            "reply",
                            zuse_doc::MessageRole::Assistant,
                            zuse_doc::MessagePart::Error {
                                id: "e".into(),
                                message: message.into(),
                            },
                        ),
                    ];
                    cx.notify();
                });
            });
            redraw(cx);
        };
        let signed_out = |chat: &str, cx: &mut gpui::VisualTestContext| {
            failed(chat, "Not logged in · Please run /login", cx)
        };

        for (chat, computer) in [("studio-chat", Some("studio")), ("proxy-chat", None)] {
            signed_out(chat, cx);
            assert!(cx.debug_bounds("tray-sign-in-body").is_none());
            let settings = cx
                .debug_bounds("tray-error-proxy-settings")
                .unwrap()
                .center();
            cx.simulate_click(settings, gpui::Modifiers::default());
            redraw(cx);
            root.read_with(cx, |root, cx| {
                assert!(matches!(
                    root.route,
                    Route::Settings(SettingsSection::Harnesses)
                ));
                let page = root.harnesses_page.as_ref().unwrap().read(cx);
                assert_eq!(
                    page.expanded_harness(),
                    Some(zuse_protocol::HarnessId::ClaudeCode),
                    "CLIProxyAPI's settings live in Claude Code's accounts"
                );
                assert_eq!(
                    page.target_device(),
                    computer,
                    "{chat}'s Settings opens the proxy of the computer it ran on"
                );
            });
        }

        signed_out("account-chat", cx);
        assert!(cx.debug_bounds("tray-sign-in-body").is_some());
        assert!(cx.debug_bounds("tray-error-proxy-settings").is_none());

        let platform = gpui_platform::current_platform(!cfg!(windows));
        let native = gpui::WindowTextSystem::new(std::sync::Arc::new(gpui::TextSystem::new(
            platform.text_system(),
        )));
        native
            .add_fonts(
                crate::typography::bundled_font_faces()
                    .map(std::borrow::Cow::Borrowed)
                    .collect(),
            )
            .unwrap();

        let width = |text: &str, weight| {
            let mut font = gpui::font(Theme::default().font_sans);
            font.weight = weight;
            let run = gpui::TextRun {
                len: text.len(),
                font,
                color: gpui::black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            native
                .shape_line(text.to_owned().into(), gpui::px(12.0), &[run], None)
                .width()
        };
        for (message, title, subtitle) in [
            (
                "Not logged in · Please run /login",
                "CLIProxyAPI refused this chat",
                "Check CLIProxyAPI in Settings > Providers.",
            ),
            (
                "Usage limit reached: CLIProxyAPI refused this chat. Check CLIProxyAPI in Settings > Providers.",
                "Usage limit reached",
                "Check CLIProxyAPI in Settings > Providers.",
            ),
            (
                "Billing error: CLIProxyAPI refused this chat. Check CLIProxyAPI in Settings > Providers.",
                "Billing error",
                "Check CLIProxyAPI in Settings > Providers.",
            ),
            (
                "harness protocol error: CLIProxyAPI isn't answering at http://127.0.0.1:8317. Start it, or pick another model.",
                "CLIProxyAPI isn't answering",
                "Start it, or check it in Settings.",
            ),
            (
                "harness protocol error: No CLIProxyAPI is set up on this computer. Add it in Settings, or pick another model.",
                "CLIProxyAPI isn't set up",
                "Add it in Settings.",
            ),
        ] {
            failed("proxy-chat", message, cx);
            let [shown_title, shown_subtitle] = [
                format!("tray-provider-error-title {title}"),
                format!("tray-provider-error-subtitle {subtitle}"),
            ]
            .map(|selector| {
                cx.debug_bounds(selector.clone().leak())
                    .unwrap_or_else(|| panic!("{message} shows {selector}"))
            });
            let room = shown_subtitle.right() - shown_title.left();
            let title_width = width(title, gpui::FontWeight::MEDIUM);
            let needed = title_width + gpui::px(8.0) + width(subtitle, gpui::FontWeight::NORMAL);
            assert!(
                needed <= room && title_width <= room * 0.7,
                "{title}: {subtitle} fits beside the tray's actions: needs {needed:?} of {room:?}"
            );
            assert!(
                cx.debug_bounds("tray-error-proxy-settings").is_some(),
                "{message} offers CLIProxyAPI's Settings"
            );
        }
    }

    struct ProxyEngine(std::sync::atomic::AtomicBool, std::sync::atomic::AtomicBool);
    #[async_trait::async_trait]
    impl zuse_rpc::RpcService for ProxyEngine {
        async fn handle(
            &self,
            method: &str,
            params: serde_json::Value,
        ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
            use zuse_rpc::methods;
            let listed = self.0.load(std::sync::atomic::Ordering::SeqCst);
            let claude_off = self.1.load(std::sync::atomic::Ordering::SeqCst);
            let entry = |id: &str, name: &str, enabled: bool| {
                serde_json::json!({"id":id,"name":name,"supportsSteering":true,"signedIn":false,
                    "steeringMode":"step-boundary","reasoningLevels":[],"installed":true,"enabled":enabled})
            };
            let mut list = vec![
                entry("claude-code", "Claude Code", !claude_off),
                entry("codex", "Codex", true),
            ];
            list.extend(listed.then(|| entry("cliproxyapi", "CLIProxyAPI", true)));
            let reply = match method {
                methods::LIST_HARNESSES => serde_json::json!(list),
                methods::LIST_MODELS if params["harness"] == "cliproxyapi" => {
                    return Err(zuse_rpc::RpcError::Failed(
                        "CLIProxyAPI isn't answering at http://127.0.0.1:8317. Start it, or pick another model."
                            .into(),
                    ));
                }
                methods::LIST_MODELS => {
                    serde_json::json!([{"id": "claude-haiku-4-5", "label": "Haiku 4.5"}])
                }
                methods::GET_CLAUDE_CONNECTION => serde_json::json!({
                    "mode": "account", "baseUrl": listed.then_some("http://127.0.0.1:8317"),
                    "hasKey": false, "saved": listed, "enabled": true, "health": "unreachable"
                }),
                _ => return Err(zuse_rpc::RpcError::UnknownMethod(method.into())),
            };
            Ok(zuse_rpc::RpcReply::Value(reply))
        }
    }

    #[gpui::test]
    fn every_cliproxyapi_settings_button_lands_on_its_controls(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_tokio::init_from_handle(cx, runtime.handle().clone());
            let mut preferences = settings::UiSettings::default();
            preferences.default_model = Some(zuse_protocol::presentation::DefaultModelSelection {
                provider: zuse_protocol::HarnessId::ClaudeCode,
                model: "claude-haiku-4-5".into(),
                label: "Haiku 4.5".into(),
                model_options:
                    serde_json::json!({ zuse_providers::claude::CONNECTION_OPTION: "proxy" })
                        .as_object()
                        .unwrap()
                        .clone(),
            });
            settings::init(preferences, dir.path(), cx);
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
        });
        let boot = EngineBootConfig {
            target: None,
            data_dir: dir.path().into(),
            ipc_port: 0,
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None,
            org_id: None,
            workos_client_id: None,
            default_harness: zuse_protocol::HarnessId::Mock,
        };
        let host = std::sync::Arc::new(ProxyEngine(false.into(), false.into()));
        let (root, cx) = cx.add_window_view(|_, cx| {
            let root = cx.new(|cx| {
                let state = cx.new(|_| AppState::new());
                let mut shell = Shell::new(state, boot, cx);
                seed_computer(&mut shell, "local", cx);
                shell.debug_gate = Some(GatePhase::Ready);
                shell.state.update(cx, |state, _| {
                    state.chats = vec![
                        serde_json::from_value(serde_json::json!({
                            "id": "proxy-chat", "title": "proxy-chat", "spaceId": "project",
                            "deviceId": "local", "archived": false, "createdAt": Utc::now(),
                            "config": {"harness": "claude-code", "model": "claude-haiku-4-5",
                                "reasoning": null, "sandbox": "read-only",
                                "modelOptions": {"zuseClaudeConnection": "proxy"}}
                        }))
                        .unwrap(),
                    ];
                });
                shell
            });
            SidebarHost(root, true)
        });
        let root = root.read_with(cx, |host, _| host.0.clone());
        let wait = |cx: &mut gpui::VisualTestContext, selector: &'static str| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                cx.run_until_parked();
                runtime.block_on(tokio::task::yield_now());
                cx.update(|window, cx| {
                    window.refresh();
                    window.draw(cx).clear();
                });
                if let Some(bounds) = cx.debug_bounds(selector) {
                    return bounds;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "{selector} never showed"
                );
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        let providers = |cx: &mut gpui::VisualTestContext| {
            root.read_with(cx, |root, cx| {
                assert!(matches!(
                    root.route,
                    Route::Settings(SettingsSection::Harnesses)
                ));
                let page = root.harnesses_page.as_ref().unwrap().read(cx);
                (
                    page.expanded_harness(),
                    page.target_device().map(str::to_owned),
                )
            })
        };

        root.update(cx, |root, cx| {
            root.open_chat("proxy-chat".into(), cx);
            root.state.update(cx, |state, cx| {
                let entry = |id: &str, role, part| zuse_doc::SessionMessageEntry {
                    id: id.into(),
                    role,
                    parts: vec![part],
                    created_at: 0,
                    device_id: "local".into(),
                    status: None,
                    continuation_of: None,
                    duration_ms: None,
                };
                state.transcript = vec![
                    entry(
                        "ask",
                        zuse_doc::MessageRole::User,
                        zuse_doc::MessagePart::Text {
                            id: "t".into(),
                            text: "Hello".into(),
                        },
                    ),
                    entry(
                        "reply",
                        zuse_doc::MessageRole::Assistant,
                        zuse_doc::MessagePart::Error {
                            id: "e".into(),
                            message: "harness protocol error: No CLIProxyAPI is set up on this computer. Add it in Settings, or pick another model.".into(),
                        },
                    ),
                ];
                cx.notify();
            });
        });
        let settings = wait(cx, "tray-error-proxy-settings");
        let engine = host.clone();
        root.update(cx, |root, cx| {
            root.state.update(cx, |state, _| {
                state.set_test_engine(crate::state::EngineHandle::from_test_client(
                    zuse_rpc::memory_client(engine),
                ))
            })
        });
        cx.simulate_click(settings.center(), gpui::Modifiers::default());
        wait(cx, "proxy-add");
        assert_eq!(
            providers(cx),
            (Some(zuse_protocol::HarnessId::ClaudeCode), None),
            "Add it in Settings lands on Claude Code, where CLIProxyAPI is added"
        );
        host.1.store(true, std::sync::atomic::Ordering::SeqCst);
        root.update(cx, |root, cx| root.set_route(Route::Chat, cx));
        let settings = wait(cx, "tray-error-proxy-settings");
        cx.simulate_click(settings.center(), gpui::Modifiers::default());
        wait(cx, "proxy-add");
        assert_eq!(
            providers(cx),
            (Some(zuse_protocol::HarnessId::ClaudeCode), None),
            "with Claude Code turned off, Add it in Settings still lands on CLIProxyAPI's Add"
        );

        host.0.store(true, std::sync::atomic::Ordering::SeqCst);
        root.update(cx, |root, cx| {
            root.open_settings(SettingsSection::Defaults, cx)
        });
        wait(cx, "default-model Model for new chats · CLIProxyAPI");
        let picker = root.read_with(cx, |root, cx| {
            root.defaults_page.as_ref().unwrap().read(cx).picker()
        });
        cx.update(|window, cx| picker.update(cx, |p, cx| p.open_model_menu(window, cx)));
        let settings = wait(cx, "model-menu-proxy-settings");
        cx.simulate_click(settings.center(), gpui::Modifiers::default());
        wait(cx, "proxy-forget");
        assert_eq!(
            providers(cx),
            (Some(zuse_protocol::HarnessId::ClaudeCode), None),
            "Default models' note opens this computer's CLIProxyAPI, in Claude Code's accounts"
        );
    }

    #[gpui::test]
    fn retry_in_the_shell_keeps_focus_in_the_open_model_picker(cx: &mut TestAppContext) {
        use std::sync::atomic::Ordering::SeqCst;
        #[derive(Default)]
        struct ListEngine {
            held: std::sync::atomic::AtomicBool,
            lists: std::sync::atomic::AtomicUsize,
        }
        #[async_trait::async_trait]
        impl zuse_rpc::RpcService for ListEngine {
            async fn handle(
                &self,
                method: &str,
                _: serde_json::Value,
            ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
                match method {
                    zuse_rpc::methods::LIST_HARNESSES => {
                        self.lists.fetch_add(1, SeqCst);
                        while self.held.load(SeqCst) {
                            tokio::task::yield_now().await;
                        }
                        Err(zuse_rpc::RpcError::Failed(
                            "The agent list failed to load".into(),
                        ))
                    }
                    _ => Err(zuse_rpc::RpcError::UnknownMethod(method.into())),
                }
            }
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_tokio::init_from_handle(cx, runtime.handle().clone());
            settings::init(settings::UiSettings::default(), dir.path(), cx);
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
        });
        let boot = EngineBootConfig {
            target: None,
            data_dir: dir.path().into(),
            ipc_port: 0,
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None,
            org_id: None,
            workos_client_id: None,
            default_harness: zuse_protocol::HarnessId::Mock,
        };
        let host = std::sync::Arc::new(ListEngine::default());
        let engine = host.clone();
        let (root, cx) = cx.add_window_view(|_, cx| {
            let root = cx.new(|cx| {
                let state = cx.new(|_| AppState::new());
                let mut shell = Shell::new(state, boot, cx);
                seed_computer(&mut shell, "local", cx);
                shell.debug_gate = Some(GatePhase::Ready);
                shell.state.update(cx, |state, _| {
                    state.chats = vec![
                        serde_json::from_value(serde_json::json!({
                            "id": "chat", "title": "chat", "spaceId": "project",
                            "deviceId": "local", "archived": false, "createdAt": Utc::now(),
                            "config": {"harness": "claude-code", "model": "claude-haiku-4-5",
                                "reasoning": null, "sandbox": "read-only"}
                        }))
                        .unwrap(),
                    ];
                    state.set_test_engine(crate::state::EngineHandle::from_test_client(
                        zuse_rpc::memory_client(engine),
                    ));
                });
                shell
            });
            SidebarHost(root, true)
        });
        let root = root.read_with(cx, |host, _| host.0.clone());
        root.update(cx, |root, cx| root.open_chat("chat".into(), cx));
        let frame = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            runtime.block_on(tokio::task::yield_now());
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear();
            });
        };
        let shown = |cx: &mut gpui::VisualTestContext, selector: &'static str| {
            frame(cx);
            cx.debug_bounds(selector)
        };
        let wait = |cx: &mut gpui::VisualTestContext, selector: &'static str| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                if let Some(bounds) = shown(cx, selector) {
                    return bounds;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "{selector} never showed"
                );
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        let (pickers, composer) = cx.update(|window, cx| {
            root.update(cx, |root, cx| {
                let composer = root.shortcut_conversation(window, cx).2;
                let pickers = composer.read(cx).pickers().clone();
                (pickers, composer)
            })
        });
        let focus_in = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                (
                    pickers.read(cx).holds_focus(window, cx),
                    composer.focus_handle(cx).contains_focused(window, cx),
                )
            })
        };
        cx.update(|window, cx| pickers.update(cx, |p, cx| p.open_model_menu(window, cx)));
        for press in ["enter", "space", "click"] {
            let retry = wait(cx, "model-menu-retry");
            let before = host.lists.load(SeqCst);
            host.held.store(true, SeqCst);
            if press == "click" {
                cx.simulate_click(retry.center(), gpui::Modifiers::default());
            } else {
                let mut reached = false;
                for _ in 0..40 {
                    cx.simulate_keystrokes("tab");
                    if shown(cx, "model-menu-retry focused").is_some() {
                        reached = true;
                        break;
                    }
                }
                assert!(reached, "Tab reaches the agent list's Retry in the shell");
                cx.simulate_keystrokes(press);
            }
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while host.lists.load(SeqCst) <= before {
                frame(cx);
                assert!(std::time::Instant::now() < deadline, "Retry never reloaded");
            }
            for _ in 0..3 {
                frame(cx);
            }
            assert!(cx.debug_bounds("model-menu-retry").is_none());
            assert_eq!(
                focus_in(cx),
                (true, false),
                "a {press} on Retry keeps focus in the open picker, not the composer, while the list reloads"
            );
            host.held.store(false, SeqCst);
            wait(cx, "model-menu-retry");
            assert_eq!(
                focus_in(cx),
                (true, false),
                "after a {press} on Retry, focus is still in the open picker when the list fails again"
            );
        }
    }
}
