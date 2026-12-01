//! One live sidebar spans computer connections; each computer retains its execution state.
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

pub(super) struct Workspace {
    key: String,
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
        let computers: Vec<_> = self
            .computer_sources(cx)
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
            .collect();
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
                .state
                .read(cx)
                .selected_chat
                .clone()
        } else {
            self.state.read(cx).selected_chat.clone()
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
        let terms = thread_search::search_terms(query);
        let mut ranked = Vec::new();
        for source in sources {
            let state = source.state.read(cx);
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
    ) -> Vec<(zuse_protocol::ChatIndicator, &'a zuse_protocol::Chat)> {
        state
            .sidebar_chats(now, filter)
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

    pub(super) fn render_multi_computer_sidebar(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.settings.sidebar_organization == SidebarOrganization::ByProject {
            return self.render_shared_projects(theme, cx);
        }
        self.sidebar_is_active = self.active_remote_workspace.is_none();
        self.computer_navigation.clear();
        let SidebarSessionItems {
            list: local,
            moving_row: moving,
        } = self.render_sidebar_session_items(theme, cx);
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
                        .find(|device| Some(device.id.as_str()) == state.local_device_id.as_deref())
                        .map(|device| device.name.clone())
                        .unwrap_or(label)
                };
                shell.sidebar_is_active = self.active_remote_workspace == Some(index);
                let status = shell.computer_status(cx);
                let SidebarSessionItems {
                    list: items,
                    moving_row: moving,
                } = shell.render_sidebar_session_items(theme, cx);
                if !collapsed {
                    self.computer_navigation.extend(
                        shell
                            .sidebar_visible_order(cx)
                            .into_iter()
                            .map(|chat| ComputerChat {
                                computer: key.clone(),
                                chat,
                            }),
                    );
                }
                (label, status, items, moving)
            });
            groups.push(
                div()
                    .id(("computer-remote-projects", index))
                    .debug_selector(move || format!("computer-remote-projects-{index}"))
                    .flex()
                    .flex_col()
                    .child(self.computer_heading(Some(index), label, collapsed, status, theme, cx))
                    .when(!collapsed, |el| el.child(items).children(moving))
                    .into_any_element(),
            );
        }
        let header = self.render_computer_sidebar_header(theme, cx);
        let list = div()
            .id("multi-computer-sidebar-list")
            .debug_selector(|| "multi-computer-sidebar-list".into())
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.sidebar_scroll)
            .px(px(Theme::SPACE_SM))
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
                let remote = cx.new(|cx| {
                    let state = cx.new(|_| AppState::new());
                    let mut shell = Shell::new(state, boot, cx);
                    shell.sidebar_owner = Some(owner);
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
            let visible = root.computer_sidebar_chats(state, Utc::now(), None);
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
        let less = cx
            .debug_bounds("sidebar-show-more:shared:repo:shared-fixture")
            .unwrap()
            .center();
        cx.simulate_click(less, gpui::Modifiers::default());
        redraw(cx);
        root.read_with(cx, |root, _| assert_eq!(root.computer_navigation.len(), 5));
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
}
