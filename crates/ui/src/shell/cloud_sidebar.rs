//! Cloud tasks share project headings with local checkouts. These are real
//! account task rows, never synthetic local chats or guest connections; the
//! one exception is a new cloud chat still being created, shown from its
//! tab's pending launch until the account's list has it.
use super::sidebar_model::{self, CloudRow};
use super::*;
use serde_json::Value;

pub(super) struct CloudSidebarGroup {
    pub group: Option<(String, String)>,
    pub project: Value,
    pub rows: Vec<CloudRow>,
}

/// Where a cloud sidebar row opens: its session in a workspace of the
/// signed-in account, through this computer's engine.
pub(super) fn cloud_row_target(
    state: &AppState,
    row: &CloudRow,
    cx: &App,
) -> Option<crate::state::CloudTarget> {
    if row.launch().is_some() || row.workspace.is_empty() {
        return None;
    }
    let session = row.session.clone()?;
    Some(crate::state::CloudTarget {
        controller: crate::computers::local_controller(cx)?,
        subject: state.cloud_user_id()?.to_owned(),
        organization: state.cloud_organization_id().map(str::to_owned),
        workspace: row.workspace.clone(),
        initial_session: session,
    })
}

/// The account's cloud chats without the snoozed and settled ones. Those leave
/// the sidebar, but keep running and stay reachable from search and links.
pub(super) fn awake_cloud_rows(state: &AppState, cx: &App) -> impl Iterator<Item = CloudRow> {
    let now = Utc::now();
    state
        .cloud_sidebar_workspaces(cx)
        .into_iter()
        .filter_map(|row| CloudRow::parse(&row))
        .filter(move |row| !row.attention(state.attention_entries(), now).quiet())
}

impl Shell {
    pub(super) fn has_offline_cloud_navigation(&self, cx: &App) -> bool {
        let state = self.state.read(cx);
        matches!(state.connection, ConnectionStatus::Failed(_))
            && state.engine().is_some()
            && state.has_cloud_sidebar_projects(cx)
    }

    /// Account navigation stays available while the local execution lane fails.
    /// This never changes its connection state or installs a local composer.
    pub(super) fn render_offline_cloud_sidebar(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let groups = self.cloud_sidebar_groups(cx);
        let mut elements = Vec::new();
        for group in groups {
            let project = group.project;
            let title = group
                .group
                .as_ref()
                .map(|(_, name)| name.as_str())
                .or_else(|| project["displayName"].as_str())
                .unwrap_or("Cloud project")
                .to_owned();
            let id = project["projectId"].as_str().unwrap_or_default().to_owned();
            let header = div()
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(8.))
                .py(px(8.))
                .child(
                    icon(icons::CLOUD)
                        .size(px(14.))
                        .text_color(theme.text_muted),
                )
                .child(div().flex_1().text_size(px(12.)).child(title))
                .child(
                    div()
                        .id(SharedString::from(format!("offline-cloud-new-{id}")))
                        .cursor_pointer()
                        .px(px(5.))
                        .py(px(3.))
                        .rounded_md()
                        .text_size(px(11.))
                        .child("New thread")
                        .hover(|v| v.bg(theme.element_hover))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_new_cloud_session(project.clone(), cx)
                        })),
                );
            // Each project previews its first threads, like the online sidebar.
            let sort = self.settings.sidebar_sort;
            let mut openable: Vec<(&CloudRow, zuse_protocol::ChatIndicator)> = group
                .rows
                .iter()
                .filter(|row| row.launch().is_some() || self.cloud_row_target(row, cx).is_some())
                .map(|row| (row, self.cloud_row_status(row, cx)))
                .collect();
            openable.sort_by_key(|(row, _)| std::cmp::Reverse(row.sort_time(sort)));
            let listed: Vec<sidebar_model::Row> = openable
                .iter()
                .map(|(row, status)| sidebar_model::Row {
                    id: row.id.clone(),
                    time: row.sort_time(sort),
                    status: *status,
                })
                .collect();
            let keep = openable
                .iter()
                .filter(|(row, _)| self.cloud_row_selected(row, cx))
                .map(|(row, _)| row.id.clone())
                .collect();
            let (shown, toggle) = sidebar_model::page(
                Some((
                    format!("offline-cloud:{id}"),
                    sidebar_model::PROJECT_PREVIEW,
                )),
                &self.sidebar_threads_expanded,
                &listed,
                &keep,
            );
            let mut rows = Vec::new();
            for (row, status) in openable.into_iter().take(shown) {
                if let Some((_, _, row)) =
                    self.render_cloud_sidebar_row(row, status, None, None, &theme, cx)
                {
                    rows.push(row)
                }
            }
            let toggle = toggle
                .map(|(key, expanded)| self.render_sidebar_show_more(key, expanded, &theme, cx));
            elements.push(
                div()
                    .child(header)
                    .children(rows)
                    .children(toggle)
                    .into_any_element(),
            );
        }
        div()
            .id("offline-cloud-sidebar")
            .w(px(self.settings.sidebar_width.max(SIDEBAR_MIN)))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(theme.bg)
            .text_color(theme.text)
            .border_r_1()
            .border_color(theme.border)
            .child(
                div()
                    .px(px(16.))
                    .py(px(16.))
                    .text_size(px(14.))
                    .child("Cloud conversations"),
            )
            .child(
                div()
                    .id("offline-cloud-projects")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(6.))
                    .children(elements),
            )
            .child(
                div()
                    .px(px(16.))
                    .py(px(12.))
                    .text_size(px(11.))
                    .text_color(theme.text_muted)
                    .child("Local computer offline · Cloud access is separate"),
            )
            .into_any_element()
    }

    /// Cloud chats are this computer's: they list once, from this computer's
    /// shell, never again under each connected desktop. Shells that read one
    /// catalog otherwise (a cloud window beside the main one) leave it to one
    /// of them.
    pub(super) fn lists_cloud_catalog(&self, cx: &App) -> bool {
        self.state
            .read(cx)
            .cloud_catalog_lister(cx)
            .is_none_or(|lister| lister == self.state.entity_id())
    }

    /// The cloud chats this window can list.
    pub(super) fn listed_cloud_rows(&self, cx: &App) -> Vec<CloudRow> {
        awake_cloud_rows(self.state.read(cx), cx)
            // A chat moving here from this computer keeps its own row.
            .filter(|row| !self.cloud_row_moving_in(&row.workspace, cx))
            .collect()
    }

    pub(super) fn cloud_sidebar_groups(&self, cx: &App) -> Vec<CloudSidebarGroup> {
        let state = self.state.read(cx);
        let now = Utc::now();
        let quiet = |id: &str| {
            zuse_protocol::attention::cloud_workspace_quiet(state.attention_entries(), id, now)
        };
        let listed = self.listed_cloud_rows(cx);
        let mut workspaces = if self.lists_cloud_catalog(cx) {
            listed.clone()
        } else {
            Vec::new()
        };
        // New chats still being created show at once, like a local chat
        // does, until the account's list has them (in whichever shell lists
        // the catalog).
        let now = Utc::now().timestamp_millis();
        for launch in self.chat(cx).composer().read(cx).cloud_launch_summaries() {
            if launch_takes_a_row(&launch, &listed, quiet) {
                workspaces.extend(CloudRow::parse(&pending_launch_row(&launch, now)));
            }
        }
        let filter_key = self
            .settings
            .space_filter
            .as_deref()
            .and_then(|id| self.sidebar_filter_space(id, cx))
            .as_ref()
            .map(super::remote_workspaces::shared_project_key);
        let projects = state.cloud_sidebar_projects(cx);
        let labels = state.project_labels(&projects);
        let catalog = projects.clone();
        projects
            .into_iter()
            .filter_map(|project| {
                let mut identity = zuse_protocol::presentation::cloud_project_group(
                    &project,
                    &catalog,
                    &state.spaces,
                )?;
                if let Some(label) = labels.cloud.get(&identity.project_id) {
                    identity.name = label.clone();
                }
                if filter_key
                    .as_ref()
                    .is_some_and(|key| key != &self.merged_project_key(state, &identity.key, cx))
                {
                    return None;
                }
                let group = match self.settings.sidebar_organization {
                    SidebarOrganization::ByProject => Some((identity.key, identity.name)),
                    SidebarOrganization::ByDevice => {
                        Some(("cloud-computers".into(), "Cloud computers".into()))
                    }
                    SidebarOrganization::InOneList => None,
                };
                let mut rows: Vec<CloudRow> = workspaces
                    .iter()
                    .filter(|row| row.project == identity.project_id)
                    .cloned()
                    .collect();
                rows.sort_by_key(|row| std::cmp::Reverse(row.updated_at.unwrap_or_default()));
                Some(CloudSidebarGroup {
                    group,
                    project,
                    rows,
                })
            })
            .collect()
    }

    /// Activity lists active, snoozed and settled cloud chats, plus pending cloud launches.
    pub(super) fn cloud_activity_rows(&self, cx: &App) -> Vec<CloudRow> {
        let mut rows: Vec<CloudRow> = self
            .state
            .read(cx)
            .cloud_sidebar_workspaces(cx)
            .iter()
            .filter_map(CloudRow::parse)
            .filter(|row| !self.cloud_row_moving_in(&row.workspace, cx))
            .collect();
        let now = Utc::now().timestamp_millis();
        for launch in self.chat(cx).composer().read(cx).cloud_launch_summaries() {
            if launch_takes_a_row(&launch, &rows, |_| false) {
                rows.extend(CloudRow::parse(&pending_launch_row(&launch, now)));
            }
        }
        rows.retain(|row| row.launch().is_some() || self.cloud_row_target(row, cx).is_some());
        rows
    }

    pub(super) fn cloud_activity_project_key(&self, row: &CloudRow, cx: &App) -> Option<String> {
        let state = self.state.read(cx);
        let catalog = state.cloud_sidebar_projects(cx);
        let project = catalog
            .iter()
            .find(|project| project["projectId"] == *row.project)?;
        let all_spaces = self.all_computer_spaces(cx);
        super::remote_workspaces::cloud_project_merged_key(project, &catalog, &all_spaces)
    }

    /// The conversation target for a cloud task row, when it can open.
    pub(super) fn cloud_row_target(
        &self,
        row: &CloudRow,
        cx: &App,
    ) -> Option<crate::state::CloudTarget> {
        cloud_row_target(self.state.read(cx), row, cx)
    }

    /// The listed cloud chat of `workspace`.
    pub(super) fn cloud_sidebar_row(&self, workspace: &str, cx: &App) -> Option<CloudRow> {
        CloudRow::parse(self.state.read(cx).cloud_sidebar_workspace(workspace, cx)?)
    }

    /// Open a cloud chat from its sidebar row, a link or a jump.
    pub(super) fn open_cloud_workspace(&mut self, workspace: &str, cx: &mut Context<Self>) {
        self.sync_cloud_tab_scope(cx);
        if let Some(view) = self.chat(cx).cloud_tabs.reopen_tab(workspace, cx) {
            self.select_cloud_view(view, cx);
            return;
        }
        let Some(row) = self.cloud_sidebar_row(workspace, cx) else {
            return;
        };
        if let Some(target) = self.cloud_row_target(&row, cx) {
            self.open_cloud_conversation(target, row.raw, serde_json::json!({}), cx);
        }
    }

    /// Archive the cloud task behind a `cloud:<workspace>` row. Its computer
    /// sleeps now and is deleted after the archive retention; the chat stays
    /// in Settings → Archived, where restoring it brings a computer back.
    pub(super) fn archive_cloud_sidebar_row(&mut self, id: &str, cx: &mut Context<Self>) {
        self.close_chat_menu(cx);
        let row = RowId::parse(id);
        let Some(workspace) = row.workspace() else {
            return;
        };
        motion::set_hover(&format!("chat-{id}-hover"), false, true);
        let row = self.cloud_sidebar_row(workspace, cx);
        let Some(target) = row.and_then(|row| self.cloud_row_target(&row, cx)) else {
            return;
        };
        // The row leaves at once and stays out of every list, including one
        // read before the server records the archive, until it is confirmed.
        // A row already archiving is hidden, so it cannot be sent twice.
        let Some(archive) = self.state.update(cx, |state, cx| {
            let archive = state.begin_cloud_sidebar_archive(workspace, cx);
            cx.notify();
            archive
        }) else {
            return;
        };
        let generation = self.state.read(cx).runtime_generation;
        let command = uuid::Uuid::new_v4().to_string();
        let (complete, outcome) = futures::channel::oneshot::channel();
        self.remember_sidebar_change(
            &self.own_rows(),
            super::sidebar_undo::Change::CloudArchive {
                target: target.clone(),
                archive: archive.clone(),
                outcome,
            },
            "Cloud chat archived",
            cx,
        );
        cx.spawn(async move |this, cx| {
            let result = target.archive(&command).await;
            // The row's fate is the catalog's, whatever this computer reads
            // by now; a held row would stay hidden otherwise.
            cx.update(|cx| archive.settle(result.is_ok(), cx));
            let _ = complete.send(result.is_ok());
            let _ = this.update(cx, |this, cx| {
                let state = this.state.read(cx);
                if state.runtime_generation != generation
                    || state.cloud_user_id() != Some(target.subject.as_str())
                    || state.cloud_organization_id() != target.organization.as_deref()
                {
                    return;
                }
                match result {
                    Ok(_) => this
                        .state
                        .update(cx, |state, cx| state.retry_cloud_sidebar(cx)),
                    Err(error) => this.show_notice(
                        crate::toast::ToastKind::Error,
                        format!("Couldn’t archive this cloud chat. {error}"),
                        cx,
                    ),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl ChatSurface {
    /// A cloud task drawn exactly like a local chat row: the project's
    /// avatar, its title and age, and the same activity corner. Only the
    /// click target differs.
    /// Whether a cloud row is the thread in front: its open conversation,
    /// or for a chat still being created, the composer tab creating it.
    /// Rendering and paging share this so a selected row is never paged away.
    pub(super) fn cloud_row_selected(&self, row: &CloudRow, cx: &App) -> bool {
        let state = self.local_state.read(cx);
        match row.launch() {
            Some(key) => {
                self.canvas_in_front(cx) && self.chat.composer().read(cx).current_key == key
            }
            None => {
                let workspace = row.workspace.as_str();
                self.chat
                    .front
                    .cloud()
                    .is_some_and(|view| view.read(cx).target.workspace == workspace)
                    || state
                        .engine()
                        .and_then(|engine| engine.cloud_workspace())
                        .as_deref()
                        == Some(workspace)
            }
        }
    }
}

impl Shell {
    pub(super) fn render_cloud_sidebar_row(
        &self,
        row: &CloudRow,
        status: zuse_protocol::ChatIndicator,
        jump_label: Option<SharedString>,
        compact: Option<bool>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<(String, f32, AnyElement)> {
        if row.launch().is_none() {
            self.cloud_row_target(row, cx)?;
        }
        let workspace = row.workspace.clone();
        let selected = self.cloud_row_selected(row, cx);
        let title = transcript::single_line(&zuse_protocol::file_mentions::mention_display_text(
            row.title.as_deref().unwrap_or("New session"),
        ));
        let now = Utc::now();
        let updated = chrono::DateTime::from_timestamp_millis(row.updated()).unwrap_or(now);
        let time_ago = zuse_protocol::view::format_time_ago(updated, now);
        let background = self.cloud_row_background(row, cx);
        let harness = self
            .settings
            .sidebar_show_harness
            .then(|| {
                self.chat(cx)
                    .front
                    .cloud()
                    .map(|view| view.read(cx))
                    .filter(|view| view.target.workspace == workspace)
                    .and_then(|view| view.tab_brand(Some(&row.raw), cx))
                    .or_else(|| super::cloud_conversation::cloud_harness(&row.raw))
                    .or_else(|| settings::remembered_cloud_agent(&workspace, cx))
            })
            .flatten();
        // A credit or native model on Zuse's harness wears its maker's mark,
        // read from the chat's own choice while it is open.
        let model = self
            .chat(cx)
            .cloud_tabs
            .view(
                &workspace,
                row.raw["initialSessionId"].as_str().unwrap_or_default(),
                cx,
            )
            .and_then(|view| view.read(cx).tab_model(cx))
            .or_else(|| row.raw["model"].as_str().map(str::to_owned));
        // Under a project or device heading, rows take the nested shape.
        let project_group = compact.is_none()
            && self.settings.sidebar_organization != SidebarOrganization::InOneList;
        let height = sidebar_row_height(
            compact.unwrap_or_else(|| self.sidebar_row_compact(project_group)),
            compact.is_some() || self.sidebar_project_labels(),
            project_group,
        );
        let id = row.id.key();
        // Under a project heading, the card names its branch, as local
        // cards do, while Branch is shown. Device-grouped rows keep the
        // project name because the heading names only the host.
        let by_project = compact.is_none()
            && self.settings.sidebar_organization == SidebarOrganization::ByProject;
        let description = by_project.then(|| {
            row.branch
                .clone()
                .filter(|_| self.settings.sidebar_show_branch)
                .unwrap_or_default()
        });
        let project = description.unwrap_or_else(|| self.cloud_row_project_name(row, cx));
        let element = self.render_chat_row(
            &self.own_rows(),
            id.clone(),
            title.into(),
            time_ago.into(),
            project.into(),
            None,
            None,
            harness,
            status,
            background,
            selected,
            false,
            false,
            None,
            jump_label,
            self.settings.sidebar_show_project_icon && !project_group,
            project_group,
            None,
            compact,
            model,
            theme,
            cx,
        );
        Some((id, height, element))
    }

    /// A cloud chat row's status: [`CloudRow::status`] from the chat's
    /// live activity across the app.
    pub(super) fn cloud_row_status(
        &self,
        row: &CloudRow,
        cx: &App,
    ) -> zuse_protocol::ChatIndicator {
        let activity = row
            .launch()
            .is_none()
            .then(|| self.state.read(cx).cloud_chat_activity(&row.workspace, cx))
            .unwrap_or_default();
        row.status(&activity)
    }

    /// Background work a cloud chat's agent left running, as its open
    /// conversations (in front, in a tab, or kept running in the background)
    /// report it. A chat no conversation here has open reports none: the
    /// account's chat list does not carry it.
    pub(super) fn cloud_row_background(&self, row: &CloudRow, cx: &App) -> u32 {
        row.launch()
            .is_none()
            .then(|| {
                self.state
                    .read(cx)
                    .cloud_chat_activity(&row.workspace, cx)
                    .live
            })
            .flatten()
            .map_or(0, |live| live.background)
    }

    pub(super) fn cloud_row_project_name(&self, row: &CloudRow, cx: &App) -> String {
        let state = self.state.read(cx);
        let catalog = state.cloud_sidebar_projects(cx);
        catalog
            .iter()
            .find(|project| project["projectId"].as_str() == Some(row.project.as_str()))
            .and_then(|project| {
                zuse_protocol::presentation::cloud_project_group(project, &catalog, &state.spaces)
                    .map(|group| group.name)
            })
            .unwrap_or_else(|| "Cloud".into())
    }
}

/// Whether a new chat still being created gets its own row: not once the
/// account's list has its workspace, and not while it starts for a workspace
/// the user snoozed or settled (it stays parked with it). A failed launch
/// stays listed either way, as a failed launch rather than the workspace, so
/// its Retry and Delete remain one click away.
fn launch_takes_a_row(
    launch: &crate::composer::cloud::CloudLaunchSummary,
    listed: &[CloudRow],
    quiet: impl Fn(&str) -> bool,
) -> bool {
    let Some(id) = launch.workspace.as_deref() else {
        return true;
    };
    !listed.iter().any(|row| row.workspace == id) && (launch.failed || !quiet(id))
}

/// The sidebar row of a new chat before the server lists it: its first
/// message as the title, starting (or failed) like a starting computer.
fn pending_launch_row(launch: &crate::composer::cloud::CloudLaunchSummary, now: i64) -> Value {
    let started = launch
        .started_at
        .map(|at| now - at.elapsed().as_millis() as i64)
        .unwrap_or(now);
    serde_json::json!({
        "workspaceId": format!("launch:{}", launch.key),
        "pendingLaunch": launch.key,
        "projectId": launch.project_id,
        "title": launch.first_message,
        "agent": launch.harness,
        "state": if launch.failed { "failed" } else { "provisioning" },
        "createdAt": started,
        "updatedAt": started,
    })
}

impl Shell {
    pub(super) fn render_cloud_sidebar_status(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = self.state.read(cx);
        if state.cloud_user_id().is_none()
            || self
                .workspace_card
                .as_ref()
                .is_some_and(|card| card.read(cx).selected_workspace_role() == Some("billing"))
        {
            return None;
        }
        // Background refreshes stay silent: the rows are already on screen
        // and update in place. Only a failure the user can act on shows.
        let loading = false;
        let label = state.cloud_sidebar_error(cx)?.to_owned();
        Some(
            div()
                .id("cloud-sidebar-sync-status")
                .debug_selector(|| "cloud-sidebar-sync-status".into())
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(12.))
                .py(px(5.))
                .text_size(px(11.))
                .text_color(theme.text_muted)
                .when(loading, |row| {
                    row.child(crate::loaders::mini_mono_spinner(
                        "cloud-sidebar-sync-spinner",
                        2.,
                        theme.text_muted,
                        cx.entity_id(),
                        cx,
                    ))
                })
                .child(div().flex_1().min_w_0().child(SensitiveText::new(label)))
                .child(
                    div()
                        .id("cloud-sidebar-retry")
                        .debug_selector(|| "cloud-sidebar-retry".into())
                        .cursor_pointer()
                        .child("Retry")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state
                                .update(cx, |state, cx| state.retry_cloud_sidebar(cx))
                        })),
                )
                .into_any_element(),
        )
    }
}

/// The window's calls into its chat area (see `Shell::with_chat`).
impl Shell {
    pub(super) fn cloud_row_selected(&self, row: &CloudRow, cx: &App) -> bool {
        self.chat_surface.read(cx).cloud_row_selected(row, cx)
    }
}
