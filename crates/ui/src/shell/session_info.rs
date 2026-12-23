//! The session card: where this chat runs (device, project, checkout,
//! branch, and the branch's pull request), a new side chat, and the
//! project's run actions, in one toggleable card. Its
//! rows follow the environment summary's idiom: 28px icon rows, 12px text,
//! a glass card with no dividers.
//! The card is a popover: its titlebar toggle opens it over the transcript,
//! and a press elsewhere or choosing one of its rows dismisses it. It never
//! takes room from the transcript or the composer.
use super::*;
use crate::localization::message as tr;
use zuse_i18n::messages as msg;

use crate::project_actions::{ProjectActionsStatus, action_icon};

/// The card's width, its inset from the column's right edge, and its drop
/// below the titlebar that holds its toggle.
const SESSION_CARD_WIDTH: f32 = 264.0;
const SESSION_CARD_INSET: f32 = 12.0;
const SESSION_CARD_DROP: f32 = 4.0;

/// The card's row height, padding and corner radius.
const SUMMARY_ROW_HEIGHT: f32 = 32.0;
const SUMMARY_CARD_PADDING: f32 = 6.0;
const SUMMARY_CARD_RADIUS: f32 = 12.0;
/// Where a row's label starts (padding + icon + gap): sub-rows indent to it.
const SUMMARY_LABEL_INSET: f32 = 34.0;

/// One summary row: 16px icon slot, 12px label, trailing meta by the caller.
pub(super) fn summary_row(theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .w_full()
        .min_w_0()
        .min_h(px(SUMMARY_ROW_HEIGHT))
        .px(px(10.0))
        .rounded(px(6.0))
        .text_size(crate::typography::text_sm())
        .text_color(theme.text)
}

/// A non-interactive card row: icon slot and label.
fn info_row(theme: &Theme, glyph: AnyElement, label: SharedString) -> gpui::Div {
    summary_row(theme)
        .child(popover::picker_icon_slot(glyph))
        .child(div().flex_1().min_w_0().truncate().child(label))
}

/// A clickable card row, washed on hover.
pub(super) fn action_row(theme: &Theme, id: impl Into<SharedString>) -> gpui::Stateful<gpui::Div> {
    let wash = theme.ink(0.06);
    summary_row(theme)
        .id(id.into())
        .cursor_pointer()
        .hover(move |style| style.bg(wash))
}

/// The open card's worktree environment, for one chat in one state.
pub(super) struct LoadedWorktreeEnvironment {
    chat: (String, bool),
    environment: Option<zuse_protocol::WorktreeEnvironment>,
    _task: Task<()>,
}

fn port_range(ports: &[u16]) -> String {
    match (ports.first(), ports.last()) {
        (Some(first), Some(last)) if first != last => format!("{first}–{last}"),
        (Some(first), _) => first.to_string(),
        _ => String::new(),
    }
}

/// The variables as rows, ports first; the numbered ports share one row.
fn environment_rows(environment: &zuse_protocol::WorktreeEnvironment) -> Vec<(String, String)> {
    let (ports, rest): (Vec<_>, Vec<_>) = environment
        .variables
        .iter()
        .partition(|variable| variable.name.starts_with("ZUSE_PORT"));
    let mut rows: Vec<(String, String)> = ports
        .into_iter()
        .filter(|variable| variable.name == "ZUSE_PORT")
        .chain(rest)
        .map(|variable| (variable.name.clone(), variable.value.clone()))
        .collect();
    let extra = environment.ports.get(1..).unwrap_or_default();
    if !extra.is_empty() {
        let name = match extra.len() {
            1 => "ZUSE_PORT_1".to_string(),
            count => format!("ZUSE_PORT_1–{count}"),
        };
        rows.insert(1.min(rows.len()), (name, port_range(extra)));
    }
    rows
}

/// The background processes still running, oldest first.
fn running_background(
    tasks: Vec<zuse_protocol::BackgroundTask>,
) -> Vec<zuse_protocol::BackgroundTask> {
    tasks
        .into_iter()
        .filter(zuse_protocol::BackgroundTask::running)
        .collect()
}

fn background_label(task: &zuse_protocol::BackgroundTask) -> SharedString {
    match task.description.trim() {
        "" => "Background process".into(),
        text => text.to_owned().into(),
    }
}

/// The command line shown under a task, unless it only repeats the label.
fn background_command(task: &zuse_protocol::BackgroundTask) -> Option<SharedString> {
    let command = task.command.as_deref()?.trim();
    (!command.is_empty() && command != background_label(task).as_ref())
        .then(|| command.to_owned().into())
}

/// A quiet sub-row under a section, indented to its labels.
pub(super) fn sub_row(theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .min_h(px(24.0))
        .pl(px(SUMMARY_LABEL_INSET))
        .pr(px(10.0))
        .text_size(crate::typography::text_xs())
        .text_color(theme.text_muted)
}

pub(super) fn row_glyph(path: &'static str, theme: &Theme) -> AnyElement {
    icon(path)
        .size(px(16.0))
        .text_color(theme.text_muted)
        .into_any_element()
}

/// Trailing status on a row: counts, states, diff sizes.
pub(super) fn row_meta(theme: &Theme) -> gpui::Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(px(11.0))
        .text_color(theme.text_muted)
}

/// The faint rule between the workspace rows and the session's activity:
/// a hairline that fades out toward both edges.
fn fade_rule(theme: &Theme) -> gpui::Div {
    let ink = theme.text.opacity(0.15);
    let half = |from: gpui::Hsla, to: gpui::Hsla| {
        div().flex_1().h_full().bg(gpui::linear_gradient(
            90.,
            gpui::linear_color_stop(from, 0.0),
            gpui::linear_color_stop(to, 1.0),
        ))
    };
    div()
        .flex_none()
        .mx(px(10.0))
        .my(px(6.0))
        .h(px(1.0))
        .flex()
        .child(half(ink.opacity(0.0), ink))
        .child(half(ink, ink.opacity(0.0)))
}

/// What clicking an agent row in the environment summary opens in the right pane.
enum SummaryAgentTarget {
    Subagent { doc_id: String },
    ChildChat { chat_id: String },
}

/// A spawned subagent or child chat of this conversation.
struct SummaryAgent {
    brand: Option<(&'static str, Option<gpui::Hsla>)>,
    target: SummaryAgentTarget,
    title: SharedString,
    status: zuse_doc::SubagentStatus,
}

/// The chat's native subagents (in spawn order, one per subagent doc) plus its
/// non-archived child chats (Zuse MCP subagents and side chats, by creation).
fn chat_agents(
    state: &AppState,
    chat: &zuse_protocol::Chat,
    now: DateTime<Utc>,
) -> Vec<SummaryAgent> {
    use zuse_doc::{MessagePart, SubagentStatus};
    let parent_brand = chat.config.as_ref().map(|config| {
        crate::pickers::agent_brand_icon(crate::pickers::chat_provider(config), None)
    });
    let mut agents: Vec<SummaryAgent> = Vec::new();
    for part in state.transcript.iter().flat_map(|entry| &entry.parts) {
        let MessagePart::Tool {
            call,
            is_error,
            resolved,
            subagent_ref: Some(doc_id),
            subagent_status,
            ..
        } = part
        else {
            continue;
        };
        if !call.is_subagent_spawn() {
            continue;
        }
        let status = subagent_status.unwrap_or(if *is_error {
            SubagentStatus::Failed
        } else if *resolved {
            SubagentStatus::Done
        } else {
            SubagentStatus::Running
        });
        let agent = SummaryAgent {
            brand: call
                .subagent_model()
                .map(|model| {
                    crate::pickers::maker_brand_icon(crate::pickers::ModelMaker::of(model, model))
                })
                .or(parent_brand),
            target: SummaryAgentTarget::Subagent {
                doc_id: doc_id.clone(),
            },
            title: crate::transcript::subagent_tab_title(call),
            status,
        };
        match agents.iter_mut().find(|known| {
            matches!(&known.target, SummaryAgentTarget::Subagent { doc_id: id } if id == doc_id)
        }) {
            Some(known) => *known = agent,
            None => agents.push(agent),
        }
    }
    let mut children: Vec<&zuse_protocol::Chat> = state
        .chats
        .iter()
        .filter(|child| {
            child.parent_chat_id.as_deref() == Some(chat.id.as_str()) && !child.archived
        })
        .collect();
    children.sort_by_key(|child| child.created_at);
    for child in children {
        let title: SharedString = child
            .title
            .as_deref()
            .filter(|t| !t.trim().is_empty())
            .or_else(|| {
                child
                    .last_message_preview
                    .as_deref()
                    .filter(|t| !t.trim().is_empty())
            })
            .unwrap_or("Side chat")
            .to_owned()
            .into();
        let brand = child.config.as_ref().map(|config| {
            crate::pickers::agent_brand_icon(
                crate::pickers::chat_provider(config),
                config.model.as_deref(),
            )
        });
        agents.push(SummaryAgent {
            brand,
            target: SummaryAgentTarget::ChildChat {
                chat_id: child.id.clone(),
            },
            title,
            status: crate::transcript::child_chat_status(state, child, now),
        });
    }
    agents
}

/// A subagent's state at a glance: a live dot, a check, or a cross.
fn agent_status_glyph(status: zuse_doc::SubagentStatus, theme: &Theme) -> AnyElement {
    use zuse_doc::SubagentStatus;
    let slot = div()
        .size(px(12.0))
        .flex_none()
        .flex()
        .items_center()
        .justify_center();
    match status {
        SubagentStatus::Running => slot.child(
            div()
                .size(px(9.0))
                .rounded_full()
                .bg(theme.success.opacity(0.3))
                .flex()
                .items_center()
                .justify_center()
                .child(div().size(px(5.0)).rounded_full().bg(theme.success)),
        ),
        SubagentStatus::Done => {
            slot.child(icon(icons::CHECK).size(px(12.0)).text_color(theme.success))
        }
        SubagentStatus::Failed => {
            slot.child(icon(icons::CLOSE).size(px(12.0)).text_color(theme.danger))
        }
    }
    .into_any_element()
}

/// The cloud card's Performance submenu: its key and card width.
const CLOUD_PERFORMANCE: &str = "performance";
const CLOUD_PERFORMANCE_WIDTH: f32 = 232.0;

/// The cloud card's rows that take the pointer and keys, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CloudMenuRow {
    Performance,
    Sleep,
    Folder,
    Details,
}

fn cloud_menu_rows(has_folder: bool) -> Vec<CloudMenuRow> {
    let mut rows = vec![CloudMenuRow::Performance, CloudMenuRow::Sleep];
    if has_folder {
        rows.push(CloudMenuRow::Folder);
    }
    rows.push(CloudMenuRow::Details);
    rows
}

fn cloud_menu_index(row: CloudMenuRow, has_folder: bool) -> usize {
    cloud_menu_rows(has_folder)
        .iter()
        .position(|known| *known == row)
        .unwrap_or_default()
}

/// The cloud card as a cascading menu: its rows sit inside the card's
/// padding, which the submenu clears.
fn cloud_menu_level() -> popover::SubmenuLevel<ChatSurface> {
    popover::SubmenuLevel::root("cloud-menu", |shell: &mut ChatSurface| {
        &mut shell.chat.cloud_menu
    })
    .parent_inset(SUMMARY_CARD_PADDING)
}

/// What each menu of the cloud card holds, for keyboard navigation.
fn cloud_menu_shape(
    path: &[SharedString],
    has_folder: bool,
    running: bool,
) -> Vec<popover::SubmenuRow> {
    match path {
        [] => cloud_menu_rows(has_folder)
            .into_iter()
            .map(|row| match row {
                CloudMenuRow::Performance => popover::SubmenuRow::Submenu(CLOUD_PERFORMANCE.into()),
                _ => popover::SubmenuRow::Item,
            })
            .collect(),
        [key] if key.as_ref() == CLOUD_PERFORMANCE => {
            vec![popover::SubmenuRow::Item; if running { 3 } else { 1 }]
        }
        _ => Vec::new(),
    }
}

/// The Performance submenu's rows: CPU, memory and disk, each a label, its
/// reading, and a dithered load bar.
fn performance_meters(
    resources: &serde_json::Value,
    load: super::cloud_conversation::MachineLoad,
    running: bool,
    theme: &Theme,
    menus: &popover::Submenus,
) -> Vec<AnyElement> {
    let line = |index: usize| {
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .px(px(8.0))
            .py(px(7.0))
            .rounded(px(popover::MENU_ITEM_RADIUS))
            .when(menus.is_highlighted(1, index), |row| {
                row.bg(theme.ink(0.06))
            })
    };
    if !running {
        return vec![
            line(0)
                .text_size(crate::typography::text_xs())
                .text_color(theme.text_muted)
                .child("Wake the computer to measure it")
                .into_any_element(),
        ];
    }
    let meter = |index: usize, label: &'static str, fraction: Option<f32>, detail: String| {
        line(index)
            .id(SharedString::from(format!("cloud-performance-{index}")))
            .debug_selector(move || format!("cloud-performance-{label}"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .text_size(crate::typography::text_sm())
                    .text_color(theme.text)
                    .child(label)
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child(detail),
                    ),
            )
            .child(crate::dither_bar::load_bar(fraction.unwrap_or(0.0), theme))
            .into_any_element()
    };
    let gigabytes = |key: &str| resources[key].as_f64().map(|bytes| bytes / 1e9);
    let cpu = resources["cpuPercent"].as_f64();
    let mut rows = vec![meter(
        0,
        "CPU",
        load.cpu,
        match (cpu, resources["cores"].as_u64()) {
            (Some(cpu), Some(cores)) => format!("{cpu:.0}% of {cores} cores"),
            (Some(cpu), None) => format!("{cpu:.0}%"),
            _ => "—".into(),
        },
    )];
    for (index, label, fraction, used, total) in [
        (
            1,
            "Memory",
            load.memory,
            "memoryUsedBytes",
            "memoryTotalBytes",
        ),
        (2, "Disk", load.disk, "diskUsedBytes", "diskTotalBytes"),
    ] {
        rows.push(meter(
            index,
            label,
            fraction,
            match (gigabytes(used), gigabytes(total)) {
                (Some(used), Some(total)) => format!("{used:.1} of {total:.1} GB"),
                _ => "—".into(),
            },
        ));
    }
    rows
}

impl ChatSurface {
    /// Whether the card is open over the transcript.
    pub(super) fn session_info_visible(&self) -> bool {
        self.chat.session_info_overlay
    }

    /// The toggle's mouse-down: note whether the card showed, so the click
    /// that follows closes it rather than reopening it. Reads the last
    /// painted state, which the overlay's click-outside dismissal (handled
    /// on the same press, in either order) leaves alone.
    pub(super) fn note_session_info_press(&mut self) {
        self.chat.session_info_pressed_open = Some(self.chat.session_info_shown);
    }

    pub(super) fn toggle_session_info(&mut self, cx: &mut Context<Self>) {
        let open = self
            .chat
            .session_info_pressed_open
            .take()
            .unwrap_or(self.chat.session_info_shown);
        if open {
            self.close_session_info_overlay(cx);
        } else {
            self.chat.session_info_overlay = true;
        }
        cx.notify();
    }

    /// Dismiss the card.
    pub(super) fn close_session_info_overlay(&mut self, cx: &mut Context<Self>) {
        if self.chat.session_info_overlay {
            self.chat.session_info_overlay = false;
            self.chat.cloud_menu.close_all();
            self.close_summary_pr_menu(cx);
            self.close_branch_menu(cx);
            cx.notify();
        }
    }

    /// Run one of the cloud card's rows, from a click or Enter.
    fn run_cloud_menu_row(
        &mut self,
        row: CloudMenuRow,
        conversation: &Entity<super::cloud_conversation::CloudConversation>,
        cx: &mut Context<Self>,
    ) {
        match row {
            CloudMenuRow::Performance => {
                let has_folder = conversation.read(cx).synced_folder().is_some();
                let index = cloud_menu_index(row, has_folder);
                self.chat.cloud_menu.open(0, index, CLOUD_PERFORMANCE);
                cx.notify();
            }
            CloudMenuRow::Sleep => {
                self.close_session_info_overlay(cx);
                conversation.update(cx, |view, cx| view.toggle_sleep(cx));
            }
            CloudMenuRow::Folder => {
                let path = conversation.read(cx).synced_folder();
                self.close_session_info_overlay(cx);
                if let Some(path) = path {
                    cx.reveal_path(std::path::Path::new(&path));
                }
            }
            CloudMenuRow::Details => {
                self.close_session_info_overlay(cx);
                conversation.update(cx, |view, cx| view.open_computer(cx));
            }
        }
    }

    /// Keys for the open cloud card: ↑/↓ walk its rows, → or Enter opens
    /// Performance beside it, ← or Esc closes back, Esc on the card closes
    /// it. Until a row is highlighted only ↑, ↓ and Esc are taken, so the
    /// composer keeps its other keys. Returns whether the key was used.
    pub(super) fn cloud_menu_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        let modifiers = event.keystroke.modifiers;
        if !self.chat.session_info_overlay
            || modifiers.platform
            || modifiers.control
            || modifiers.alt
            || modifiers.shift
        {
            return false;
        }
        let Some(conversation) = self.chat.front.cloud().cloned() else {
            return false;
        };
        // Space stays the composer's.
        let Some(key) = popover::SubmenuKey::from_keystroke(&event.keystroke.key)
            .filter(|_| event.keystroke.key != "space")
        else {
            return false;
        };
        let engaged = self.chat.cloud_menu.any_open()
            || self
                .chat
                .cloud_menu
                .highlighted(self.chat.cloud_menu.focus())
                .is_some();
        if !engaged
            && !matches!(
                key,
                popover::SubmenuKey::Up | popover::SubmenuKey::Down | popover::SubmenuKey::Escape
            )
        {
            return false;
        }
        let (has_folder, running) = {
            let view = conversation.read(cx);
            (
                view.synced_folder().is_some(),
                matches!(
                    view.computer_summary(cx).tone,
                    super::cloud_conversation::Tone::Running
                ),
            )
        };
        match self
            .chat
            .cloud_menu
            .key(key, |path| cloud_menu_shape(path, has_folder, running))
        {
            popover::SubmenuOutcome::Handled => cx.notify(),
            popover::SubmenuOutcome::Dismiss => self.close_session_info_overlay(cx),
            popover::SubmenuOutcome::Activate { path, index } => {
                if let (true, Some(row)) = (path.is_empty(), cloud_menu_rows(has_folder).get(index))
                {
                    self.run_cloud_menu_row(*row, &conversation, cx);
                }
            }
        }
        true
    }

    /// This frame's reveal of the card, 0 (hidden) → 1 (shown), eased on the
    /// shell's resize clock whenever it opens or closes.
    pub(super) fn session_info_reveal(&mut self, has_selection: bool) -> f32 {
        let shown = has_selection && self.session_info_visible();
        let target = if shown { 1.0 } else { 0.0 };
        if shown != self.chat.session_info_shown {
            // Each opening reads the worktree's ports and files again.
            if shown {
                self.chat.worktree_environment = None;
            }
            let from = self.eval_tween(self.chat.session_info_tween, 1.0 - target);
            self.chat.session_info_tween = Some(WidthTween::new(from, target));
            self.chat.session_info_shown = shown;
        }
        self.eval_tween(self.chat.session_info_tween, target)
    }

    /// The card, positioned within the main column; `None` while closed or
    /// with no chat selected.
    pub(super) fn render_session_info(
        &mut self,
        reveal: f32,
        max_height: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if reveal <= 0.001 || self.front_is_intern_coordinator(cx) {
            return None;
        }
        let theme = Theme::of(cx).for_popup();
        let now = Utc::now();
        let (
            chat,
            device,
            local,
            online,
            project,
            checkout,
            branch,
            change_request,
            diff_stat,
            agents,
            background,
        ) = {
            let state = self.source().read(cx);
            let chat = state.selected_chat_row()?.clone();
            let device: SharedString = state
                .device_name(&chat.device_id)
                .unwrap_or("Unknown device")
                .to_owned()
                .into();
            let local = state.local_device_id.as_deref() == Some(chat.device_id.as_str());
            let online = state.device_online(&chat.device_id, now);
            let project = chat
                .space_id
                .as_deref()
                .and_then(|id| state.space_row(id))
                .map(|space| {
                    (
                        SharedString::from(space.display_name().to_owned()),
                        SharedString::from(space.path.clone()),
                    )
                });
            let branch = crate::change_requests::conversation_branch(&chat, &state.spaces)
                .map(str::trim)
                .filter(|branch| !branch.is_empty())
                .map(|branch| SharedString::from(branch.to_owned()));
            // Git projects name the checkout kind: the project folder itself,
            // or a worktree of it.
            let checkout = chat
                .space_id
                .as_deref()
                .and_then(|id| state.space_row(id))
                .filter(|space| space.git_detected)
                .map(|space| {
                    let cwd = chat.cwd.clone().unwrap_or_else(|| space.path.clone());
                    (cwd != space.path, SharedString::from(cwd))
                });
            let change_request = state.change_request_for_chat(&chat).cloned();
            let diff_stat = state.diff_stat_for_chat(&chat);
            let agents = chat_agents(state, &chat, now);
            // Detached agents are listed with the other agents; this lists
            // processes (shells, dev servers, monitors).
            let background: Vec<zuse_protocol::BackgroundTask> =
                zuse_protocol::view::background_tasks(state.session_for(&chat.id), now)
                    .iter()
                    .filter(|task| task.kind != zuse_protocol::BackgroundTaskKind::Agent)
                    .cloned()
                    .collect();
            (
                chat,
                device,
                local,
                online,
                project,
                checkout,
                branch,
                change_request,
                diff_stat,
                agents,
                background,
            )
        };

        // ── Where it runs: the device (a remote one shows whether it is
        // reachable; its tooltip names the project folder) and the branch.
        let project_path = project.as_ref().map(|(_, path)| path.clone());
        let device_row = info_row(
            &theme,
            row_glyph(if local { icons::LAPTOP } else { icons::MONITOR }, &theme),
            device,
        )
        .id("session-info-device")
        .when_some(project.map(|(_, path)| path), |row, path| row.tip(path))
        .when(!local, |row| {
            row.child(
                row_meta(&theme).child(div().size(px(6.0)).rounded_full().bg(if online {
                    theme.success
                } else {
                    theme.warning
                })),
            )
        });
        // Without a branch the checkout keeps a row of its own.
        let git = checkout.is_some();
        let checkout_path = checkout.as_ref().map(|(_, path)| path.clone());
        let branch_row = match branch {
            Some(branch) => self.render_session_branch(&theme, cx).or_else(|| {
                Some(
                    info_row(&theme, row_glyph(icons::GIT_BRANCH, &theme), branch.clone())
                        .id("session-info-branch")
                        .tip(checkout_path.clone().unwrap_or(branch))
                        .into_any_element(),
                )
            }),
            None => checkout.map(|(worktree, path)| {
                let (glyph, label) = if worktree {
                    (icons::WORKTREE, "Worktree")
                } else {
                    (icons::FOLDER, "Local checkout")
                };
                info_row(&theme, row_glyph(glyph, &theme), label.into())
                    .id("session-info-checkout")
                    .debug_selector(|| "session-info-checkout".into())
                    .tip(path)
                    .into_any_element()
            }),
        };

        // ── What it changed: the checkout's diff (opens the review) and the
        // branch's pull request.
        let changes_row = git.then(|| {
            action_row(&theme, "session-info-changes")
                .debug_selector(|| "session-info-changes".into())
                .on_click(cx.listener(|this, _, window, cx| {
                    this.close_session_info_overlay(cx);
                    this.open_review_tab(window, cx);
                }))
                .child(popover::picker_icon_slot(row_glyph(
                    icons::GIT_COMPARE,
                    &theme,
                )))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(tr(cx, msg::chat::environment_summary_branch_changes)),
                )
                .when_some(diff_stat, |row, (additions, deletions)| {
                    row.child(
                        sidebar_diff_stat(additions, deletions, 1.0, &theme).text_size(px(11.0)),
                    )
                })
        });
        // The branch's pull request, with its menu (view, repair, merge,
        // add to chat, status, GitHub) and its next step.
        let branch_url = change_request.as_ref().map(|summary| summary.url.clone());
        let mut pull_request_rows = match change_request {
            Some(summary) => {
                let target = (!local).then(|| chat.device_id.clone());
                self.render_summary_pull_request(summary, target, &theme, cx)
            }
            None => Vec::new(),
        };
        // The other pull requests linked to this chat.
        pull_request_rows.extend(self.render_linked_pull_requests(
            &chat,
            (!local).then(|| chat.device_id.clone()),
            branch_url.as_deref(),
            &theme,
            cx,
        ));

        // ── What the worktree has of its own: ports, variables, copied files.
        let worktree = git && checkout_path.as_ref() != project_path.as_ref();
        let environment_rows = if worktree {
            self.render_session_info_environment(
                &chat,
                (!local).then(|| chat.device_id.clone()),
                &theme,
                cx,
            )
        } else {
            Vec::new()
        };

        // ── What runs for it: background processes, then the chat's
        // subagents, running ones first.
        let mut activity = self.render_session_info_background(&chat.id, background, &theme, cx);
        activity.extend(self.render_session_info_agents(&chat, agents, &theme, cx));

        // ── This conversation. Forking lives on each reply's footer.
        let busy = self.chat.side_chat_creating;
        let side_chat = action_row(&theme, "session-info-side-chat")
            .debug_selector(|| "session-info-side-chat".into())
            .when(busy, |row| row.opacity(0.5))
            .on_click(cx.listener(|this, _, _, cx| {
                this.close_session_info_overlay(cx);
                this.create_child_chat(None, cx)
            }))
            .child(popover::picker_icon_slot(row_glyph(icons::PLUS, &theme)))
            .child(div().flex_1().child(tr(cx, msg::native::new_side_chat)));

        // ── The project's run actions.
        let actions = self.render_session_info_actions(&theme, cx);
        let handoff = (local && git).then(|| self.render_session_handoff(&chat, &theme, cx));

        let body = div()
            .id("session-info-body")
            .max_h(px(max_height.max(120.0)))
            .overflow_y_scroll()
            .p(px(SUMMARY_CARD_PADDING))
            .flex()
            .flex_col()
            .child(device_row)
            .children(branch_row)
            .children(changes_row)
            .children(pull_request_rows)
            .children(environment_rows)
            // The session's activity sits under a rule, apart from the
            // workspace it runs in.
            .when(!activity.is_empty(), |body| {
                body.child(fade_rule(&theme)).children(activity)
            })
            .child(fade_rule(&theme))
            .child(side_chat)
            .children(handoff.into_iter().flatten())
            .children(actions)
            .children(self.chrome.recovery.clone());

        let card = popover::popover_card(&theme)
            .w(px(SESSION_CARD_WIDTH))
            .p(px(0.0))
            .child(body);

        // It drops in from just under its toggle, placed from the column's
        // right edge so it rides that edge while panes animate.
        let ease = crate::motion::RESIZE.progress(reveal.clamp(0.0, 1.0));
        let dy = -6.0 * (1.0 - ease);
        Some(
            div()
                .id("session-info")
                .debug_selector(|| "session-info".into())
                .absolute()
                .top(px(Theme::SESSION_TITLEBAR_HEIGHT + SESSION_CARD_DROP + dy))
                .right(px(SESSION_CARD_INSET))
                .opacity(ease)
                .occlude()
                // A press elsewhere, or choosing one of its rows, dismisses it.
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    // The pull request menu floats beside the card and
                    // dismisses itself first.
                    if !this.chat.summary_pr.menu_open
                        && !this.chat.session_handoff.menu_open
                        && !this.chat.branch_menu.menu.is_open()
                    {
                        this.close_session_info_overlay(cx);
                    }
                }))
                .child(crate::frost::frosted(
                    SUMMARY_CARD_RADIUS,
                    crate::frost::MENU_BLUR,
                    card,
                ))
                .into_any_element(),
        )
    }

    /// The environment summary for a cloud conversation: the computer and
    /// its state, the repository and branch it works on, and the actions a
    /// computer has (sleep or wake, its details, the synced folder).
    pub(super) fn render_cloud_session_info(
        &mut self,
        conversation: &Entity<super::cloud_conversation::CloudConversation>,
        reveal: f32,
        max_height: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if reveal <= 0.001 {
            return None;
        }
        let theme = Theme::of(cx).for_popup();
        let (summary, synced, resources) = {
            let view = conversation.read(cx);
            (
                view.computer_summary(cx),
                view.synced_folder(),
                view.resources().clone(),
            )
        };
        let running = matches!(summary.tone, super::cloud_conversation::Tone::Running);
        if running {
            conversation.update(cx, |view, cx| view.want_resources(cx));
        }
        let computer = "Cloud computer".to_owned();
        let computer_row = info_row(&theme, row_glyph(icons::CLOUD, &theme), computer.into())
            .id("cloud-session-info-computer")
            .child(
                row_meta(&theme)
                    .child(
                        div()
                            .size(px(6.0))
                            .rounded_full()
                            .bg(summary.tone.color(&theme)),
                    )
                    .child(summary.label),
            );
        let repository_row = summary.repository.clone().map(|repository| {
            info_row(&theme, row_glyph(icons::FOLDER, &theme), repository.into())
                .id("cloud-session-info-repository")
        });
        let branch_row = summary.branch.clone().map(|branch| {
            info_row(&theme, row_glyph(icons::GIT_BRANCH, &theme), branch.into())
                .id("cloud-session-info-branch")
        });
        // Performance: one row with CPU at a glance; its submenu opens
        // beside the card with the dithered CPU, memory and disk bars.
        let load = super::cloud_conversation::machine_load(&resources);
        let has_folder = synced.is_some();
        let menu = cloud_menu_level();
        let item_row = |row: CloudMenuRow, menus: &popover::Submenus| {
            let index = cloud_menu_index(row, has_folder);
            let highlighted = menus.is_highlighted(0, index);
            let id = match row {
                CloudMenuRow::Performance => "session-info-section-cloud-performance",
                CloudMenuRow::Sleep => "cloud-session-info-sleep",
                CloudMenuRow::Folder => "cloud-session-info-folder",
                CloudMenuRow::Details => "cloud-session-info-details",
            };
            (
                index,
                action_row(&theme, id)
                    .debug_selector(move || id.into())
                    .when(highlighted, |row| row.bg(theme.ink(0.06))),
            )
        };
        let performance = {
            let (index, row) = item_row(CloudMenuRow::Performance, &self.chat.cloud_menu);
            let open = self.chat.cloud_menu.is_open(0, CLOUD_PERFORMANCE);
            let panel = open.then(|| {
                let child = menu.child();
                let mut card = popover::popover_card(&theme)
                    .w(px(CLOUD_PERFORMANCE_WIDTH))
                    .flex()
                    .flex_col();
                for (ix, meter) in
                    performance_meters(&resources, load, running, &theme, &self.chat.cloud_menu)
                        .into_iter()
                        .enumerate()
                {
                    card = card.child(child.item(ix, meter, cx));
                }
                card.into_any_element()
            });
            let cpu = load.cpu.map(|cpu| cpu * 100.0);
            let row = row
                .when(open, |row| row.bg(theme.ink(0.06)))
                .role(gpui::Role::Button)
                .aria_label("Performance")
                .aria_expanded(open)
                .child(popover::picker_icon_slot(row_glyph(icons::MONITOR, &theme)))
                .child(div().flex_1().min_w_0().truncate().child("Performance"))
                .child(
                    row_meta(&theme)
                        .child(SharedString::from(match (running, cpu) {
                            (false, _) => "Not running".to_owned(),
                            (true, Some(cpu)) => format!("{cpu:.0}% CPU"),
                            (true, None) => "Measuring…".to_owned(),
                        }))
                        .child(popover::submenu_chevron(&theme)),
                );
            menu.trigger(index, CLOUD_PERFORMANCE, row, panel, cx)
        };
        let sleep = {
            let conversation = conversation.clone();
            let (index, row) = item_row(CloudMenuRow::Sleep, &self.chat.cloud_menu);
            let row = row
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.run_cloud_menu_row(CloudMenuRow::Sleep, &conversation, cx);
                }))
                .child(popover::picker_icon_slot(row_glyph(
                    if summary.sleeping {
                        icons::ACTION_PLAY
                    } else {
                        icons::MOON
                    },
                    &theme,
                )))
                .child(div().flex_1().child(if summary.sleeping {
                    "Wake computer"
                } else {
                    "Put computer to sleep"
                }));
            menu.item(index, row, cx)
        };
        let details = {
            let conversation = conversation.clone();
            let (index, row) = item_row(CloudMenuRow::Details, &self.chat.cloud_menu);
            let row = row
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.run_cloud_menu_row(CloudMenuRow::Details, &conversation, cx);
                }))
                .child(popover::picker_icon_slot(row_glyph(
                    icons::SETTINGS,
                    &theme,
                )))
                .child(div().flex_1().child("Computer details and sync"));
            menu.item(index, row, cx)
        };
        let folder = synced.map(|path| {
            let conversation = conversation.clone();
            let (index, row) = item_row(CloudMenuRow::Folder, &self.chat.cloud_menu);
            let row = row
                .tip(path)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.run_cloud_menu_row(CloudMenuRow::Folder, &conversation, cx);
                }))
                .child(popover::picker_icon_slot(row_glyph(
                    icons::FOLDER_OPEN,
                    &theme,
                )))
                .child(div().flex_1().child("Open synced folder"));
            menu.item(index, row, cx)
        });
        let body = div()
            .id("cloud-session-info-body")
            .max_h(px(max_height.max(120.0)))
            .overflow_y_scroll()
            .p(px(SUMMARY_CARD_PADDING))
            .flex()
            .flex_col()
            .child(computer_row)
            .children(repository_row)
            .children(branch_row)
            .child(fade_rule(&theme))
            .child(performance)
            .child(fade_rule(&theme))
            .child(sleep)
            .children(folder)
            .child(details);
        let card = popover::popover_card(&theme)
            .w(px(SESSION_CARD_WIDTH))
            .p(px(0.0))
            .child(body);
        let ease = crate::motion::RESIZE.progress(reveal.clamp(0.0, 1.0));
        let dy = -6.0 * (1.0 - ease);
        Some(
            div()
                .id("session-info")
                .debug_selector(|| "session-info".into())
                .absolute()
                .top(px(Theme::SESSION_TITLEBAR_HEIGHT + SESSION_CARD_DROP + dy))
                .right(px(SESSION_CARD_INSET))
                .opacity(ease)
                .occlude()
                // The performance submenu floats beside the card: a press on
                // it is not outside.
                .on_mouse_down_out(cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                    if !this.chat.cloud_menu.contains(event.position) {
                        this.close_session_info_overlay(cx);
                    }
                }))
                .child(crate::frost::frosted(
                    SUMMARY_CARD_RADIUS,
                    crate::frost::MENU_BLUR,
                    card,
                ))
                .into_any_element(),
        )
    }

    /// A collapsible section's header: an ordinary icon row whose chevron
    /// folds the rows beneath it. Returns the row and whether it is open.
    /// `session_info_folded` records the sections toggled away from
    /// `default_open`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn session_info_section(
        &mut self,
        key: &'static str,
        default_open: bool,
        glyph: AnyElement,
        label: &'static str,
        meta: Option<SharedString>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> (AnyElement, bool) {
        let open = default_open != self.chat.session_info_folded.contains(key);
        let row = action_row(
            theme,
            SharedString::from(format!("session-info-section-{key}")),
        )
        .debug_selector(move || format!("session-info-section-{key}"))
        .role(gpui::Role::Button)
        .aria_label(label)
        .aria_expanded(open)
        .on_click(cx.listener(move |this, _, _, cx| {
            if !this.chat.session_info_folded.remove(key) {
                this.chat.session_info_folded.insert(key);
            }
            cx.notify();
        }))
        .child(popover::picker_icon_slot(glyph))
        .child(div().flex_1().min_w_0().truncate().child(label))
        .child(
            row_meta(theme).children(meta).child(
                icon(icons::ALT_ARROW_DOWN)
                    .size(px(12.0))
                    .text_color(theme.text_muted)
                    .with_transformation(gpui::Transformation::rotate(gpui::radians(if open {
                        0.0
                    } else {
                        -std::f32::consts::FRAC_PI_2
                    }))),
            ),
        )
        .into_any_element();
        (row, open)
    }

    /// Read the chat's worktree environment from its host, once per opening.
    fn ensure_worktree_environment(
        &mut self,
        chat: &zuse_protocol::Chat,
        target_device_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let wanted = (chat.id.clone(), chat.archived);
        if self
            .chat
            .worktree_environment
            .as_ref()
            .is_some_and(|loaded| loaded.chat == wanted)
        {
            return;
        }
        let Some(engine) = self.source().read(cx).engine().cloned() else {
            return;
        };
        let mut params = serde_json::json!({ "chatId": chat.id });
        if let Some(target) = target_device_id {
            params["targetDeviceId"] = target.into();
        }
        let chat = wanted.clone();
        let task = cx.spawn(async move |this, cx| {
            // A host on an older version has none to show.
            let environment = engine
                .client()
                .call_as::<Option<zuse_protocol::WorktreeEnvironment>>(
                    methods::GET_WORKTREE_ENVIRONMENT,
                    params,
                )
                .await
                .ok()
                .flatten();
            this.update(cx, |this, cx| {
                if let Some(loaded) = this
                    .chat
                    .worktree_environment
                    .as_mut()
                    .filter(|loaded| loaded.chat == chat)
                {
                    loaded.environment = environment;
                    cx.notify();
                }
            })
            .ok();
        });
        self.chat.worktree_environment = Some(LoadedWorktreeEnvironment {
            chat: wanted,
            environment: None,
            _task: task,
        });
    }

    /// The Environment section, folded by default: the worktree's ports and
    /// variables, each with a copy control, its copied files, and how its
    /// teardown went once it is removed.
    fn render_session_info_environment(
        &mut self,
        chat: &zuse_protocol::Chat,
        target_device_id: Option<String>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        self.ensure_worktree_environment(chat, target_device_id, cx);
        let Some(environment) = self
            .chat
            .worktree_environment
            .as_ref()
            .and_then(|loaded| loaded.environment.clone())
            .filter(|own| {
                !own.variables.is_empty() || !own.files.is_empty() || own.teardown.is_some()
            })
        else {
            return Vec::new();
        };
        let failed = environment
            .teardown
            .as_ref()
            .is_some_and(|teardown| teardown.error.is_some());
        let meta = if failed {
            Some("Teardown failed".into())
        } else {
            (!environment.ports.is_empty())
                .then(|| SharedString::from(format!("Ports {}", port_range(&environment.ports))))
        };
        let (header, open) = self.session_info_section(
            "environment",
            false,
            row_glyph(icons::TERMINAL, theme),
            "Environment",
            meta,
            theme,
            cx,
        );
        let mut rows = vec![header];
        if !open {
            return rows;
        }
        for (name, value) in environment_rows(&environment) {
            let copy = value.clone();
            let group = SharedString::from(format!("session-info-variable-{name}"));
            rows.push(
                sub_row(theme)
                    .id(group.clone())
                    .group(group.clone())
                    .min_h(px(36.0))
                    .gap(px(4.0))
                    .text_color(theme.text)
                    .tip(value.clone())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .font_family(theme.font_mono.clone())
                                    .text_size(px(10.0))
                                    .text_color(theme.text_muted)
                                    .child(name.clone()),
                            )
                            .child(div().truncate().child(value)),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("session-info-copy-{name}")))
                            .size(px(20.0))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .hover(|style| style.bg(crate::theme::ink(0.08)))
                            .tip(format!("Copy {name}"))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                            }))
                            .child(
                                icon(icons::COPY)
                                    .size(px(14.0))
                                    .text_color(theme.text_muted),
                            ),
                    )
                    .into_any_element(),
            );
        }
        let mut notes: Vec<String> = environment
            .files
            .iter()
            .map(|file| match &file.skipped {
                Some(reason) => format!("Skipped {}: {reason}", file.path),
                None => format!("Copied {}", file.path),
            })
            .collect();
        if let Some(teardown) = &environment.teardown {
            notes.push(match &teardown.error {
                Some(error) => format!("{} (teardown) failed: {error}", teardown.action_name),
                None => format!("{} (teardown) finished", teardown.action_name),
            });
        }
        rows.extend(notes.into_iter().map(|note| {
            sub_row(theme)
                .py(px(3.0))
                .child(div().min_w_0().child(SharedString::from(note)))
                .into_any_element()
        }));
        if !environment.variables.is_empty() {
            let all = environment
                .variables
                .iter()
                .map(|variable| format!("{}={}", variable.name, variable.value))
                .collect::<Vec<_>>()
                .join("\n");
            rows.push(
                sub_row(theme)
                    .min_h(px(22.0))
                    .justify_end()
                    .text_size(px(11.0))
                    .text_color(theme.text_muted.opacity(0.8))
                    .child(
                        div()
                            .id("session-info-copy-variables")
                            .flex_none()
                            .cursor_pointer()
                            .hover(|style| style.text_color(theme.text))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(all.clone()));
                            }))
                            .child("Copy all"),
                    )
                    .into_any_element(),
            );
        }
        rows
    }

    /// The Background work section, folded by default: the processes still
    /// running, each with its own stop control when the runtime offers one
    /// and its command line beneath. Finished processes drop out, and the
    /// section hides once nothing runs.
    fn render_session_info_background(
        &mut self,
        chat_id: &str,
        tasks: Vec<zuse_protocol::BackgroundTask>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let running = running_background(tasks);
        // A requested stop lasts until the task leaves the live set.
        self.chat
            .background_stops
            .retain(|id| running.iter().any(|task| &task.id == id));
        if running.is_empty() {
            return Vec::new();
        }
        let now = Utc::now();
        let (header, open) = self.session_info_section(
            "background",
            false,
            row_glyph(icons::SUMMARY_BACKGROUND, theme),
            "Background work",
            Some(format!("{} running", running.len()).into()),
            theme,
            cx,
        );
        let mut rows = vec![header];
        if !open {
            return rows;
        }
        let elapsed = |task: &zuse_protocol::BackgroundTask| {
            SharedString::from(crate::transcript::format_elapsed(
                now.signed_duration_since(task.started_at).num_seconds(),
            ))
        };
        for task in &running {
            let stopping = self.chat.background_stops.contains(&task.id);
            let control: AnyElement = if stopping {
                crate::loaders::retro_loader(
                    SharedString::from(format!("session-info-background-stopping-{}", task.id)),
                    12.0,
                    theme.loader_glyph(),
                )
            } else if task.stoppable {
                let (chat_id, id) = (chat_id.to_owned(), task.id.clone());
                let group = SharedString::from(format!("session-info-background-stop-{}", task.id));
                div()
                    .id(group.clone())
                    .group(group.clone())
                    .size(px(16.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .tip("Stop")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.stop_background_task(&chat_id, &id, cx);
                    }))
                    // A filled square: the stop mark, unmistakable at
                    // this size where an outlined one reads as a checkbox.
                    .child(
                        div()
                            .size(px(8.0))
                            .rounded(px(2.0))
                            .bg(theme.text_muted)
                            .group_hover(group, |style| style.bg(theme.text)),
                    )
                    .into_any_element()
            } else {
                agent_status_glyph(zuse_doc::SubagentStatus::Running, theme)
            };
            let label = background_label(task);
            let command = background_command(task);
            let tooltip = match &command {
                Some(command) => format!("{label}\n{command}"),
                None => label.to_string(),
            };
            rows.push(
                sub_row(theme)
                    .id(SharedString::from(format!(
                        "session-info-background-{}",
                        task.id
                    )))
                    .min_h(px(SUMMARY_ROW_HEIGHT))
                    .text_color(theme.text)
                    .gap(px(8.0))
                    .tip(tooltip)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .py(px(if command.is_some() { 4.0 } else { 0.0 }))
                            .child(div().truncate().child(label))
                            .children(command.map(|command| {
                                div()
                                    .truncate()
                                    .font_family(theme.font_mono.clone())
                                    .text_size(px(10.0))
                                    .text_color(theme.text_muted)
                                    .child(command)
                            })),
                    )
                    .child(row_meta(theme).child(elapsed(task)).child(control))
                    .into_any_element(),
            );
        }
        let stoppable: Vec<String> = running
            .iter()
            .filter(|task| task.stoppable && !self.chat.background_stops.contains(&task.id))
            .map(|task| task.id.clone())
            .collect();
        if stoppable.len() > 1 {
            let chat_id = chat_id.to_owned();
            rows.push(
                sub_row(theme)
                    .min_h(px(22.0))
                    .justify_end()
                    .text_size(px(11.0))
                    .text_color(theme.text_muted.opacity(0.8))
                    .child(
                        div()
                            .id("session-info-background-stop-all")
                            .flex_none()
                            .cursor_pointer()
                            .hover(|style| style.text_color(theme.text))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                for id in &stoppable {
                                    this.stop_background_task(&chat_id, id, cx);
                                }
                            }))
                            .child(tr(cx, msg::chat::background_stop_all)),
                    )
                    .into_any_element(),
            );
        }
        rows
    }

    /// The running tasks a stop request would reach right now: the runtime
    /// can stop them and no stop is already on its way. Shared by the
    /// section's Stop all and the stop-background-tasks shortcut.
    pub(super) fn stoppable_background_tasks(
        &self,
        tasks: &[zuse_protocol::BackgroundTask],
    ) -> Vec<String> {
        tasks
            .iter()
            .filter(|task| {
                task.running() && task.stoppable && !self.chat.background_stops.contains(&task.id)
            })
            .map(|task| task.id.clone())
            .collect()
    }

    /// Ask the chat's host to stop one background task: a session command,
    /// so it reaches the device the chat runs on wherever this one is.
    pub(super) fn stop_background_task(
        &mut self,
        chat_id: &str,
        task_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(engine) = self.source().read(cx).engine().cloned() else {
            return;
        };
        if !self.chat.background_stops.insert(task_id.to_owned()) {
            return;
        }
        cx.notify();
        let params = serde_json::json!({
            "chatId": chat_id,
            "command": { "kind": "stopBackgroundTask", "taskId": task_id },
        });
        let task_id = task_id.to_owned();
        cx.spawn(async move |this, cx| {
            if let Err(error) = engine.client().call(methods::QUEUE_COMMAND, params).await {
                tracing::warn!(%error, "background task stop failed");
                this.update(cx, |this, cx| {
                    this.chat.background_stops.remove(&task_id);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// The Agents section: the chat's subagents, running first, each opening
    /// its transcript beside the chat. Settled ones past the first few fold
    /// behind "Show more".
    fn render_session_info_agents(
        &mut self,
        chat: &zuse_protocol::Chat,
        agents: Vec<SummaryAgent>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        /// Settled agents listed before the rest fold away.
        const SETTLED_PREVIEW: usize = 3;
        if agents.is_empty() {
            return Vec::new();
        }
        use zuse_doc::SubagentStatus;
        let (running, settled): (Vec<_>, Vec<_>) = agents
            .into_iter()
            .partition(|agent| agent.status == SubagentStatus::Running);
        let meta = if running.is_empty() {
            (running.len() + settled.len()).to_string()
        } else {
            format!("{} running", running.len())
        };
        let (header, open) = self.session_info_section(
            "agents",
            true,
            row_glyph(icons::TOOL_AGENT, theme),
            "Agents",
            Some(meta.into()),
            theme,
            cx,
        );
        let mut rows = vec![header];
        if !open {
            return rows;
        }
        let show_all = self.chat.session_info_folded.contains("agents-all");
        let hidden = if show_all {
            0
        } else {
            settled.len().saturating_sub(SETTLED_PREVIEW)
        };
        let visible = running
            .into_iter()
            .chain(settled.into_iter().take(if show_all {
                usize::MAX
            } else {
                SETTLED_PREVIEW
            }));
        for agent in visible {
            let title = agent.title.clone();
            let settled = agent.status != SubagentStatus::Running;
            let row = match agent.target {
                SummaryAgentTarget::Subagent { doc_id } => {
                    let chat_id = chat.id.clone();
                    let title = title.clone();
                    action_row(
                        theme,
                        SharedString::from(format!("session-info-agent-{doc_id}")),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_session_info_overlay(cx);
                        this.add_subagent_surface(
                            chat_id.clone(),
                            doc_id.clone(),
                            title.to_string(),
                            settled,
                            cx,
                        );
                    }))
                }
                SummaryAgentTarget::ChildChat { chat_id } => action_row(
                    theme,
                    SharedString::from(format!("session-info-child-chat-{chat_id}")),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.close_session_info_overlay(cx);
                    this.open_child_chat_tab(&chat_id, cx);
                })),
            };
            rows.push(
                row.when(settled, |row| row.text_color(theme.text_muted))
                    .child(popover::picker_icon_slot(match agent.brand {
                        Some((path, tint)) => {
                            icons::brand_icon(path, 14.0, tint.unwrap_or(theme.text_muted))
                        }
                        None => row_glyph(icons::TOOL_AGENT, theme),
                    }))
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .child(row_meta(theme).child(agent_status_glyph(agent.status, theme)))
                    .into_any_element(),
            );
        }
        if hidden > 0 {
            rows.push(
                sub_row(theme)
                    .id("session-info-agents-more")
                    .cursor_pointer()
                    .hover(|style| style.text_color(theme.text))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.chat.session_info_folded.insert("agents-all");
                        cx.notify();
                    }))
                    .child(SharedString::from(format!("Show {hidden} more")))
                    .into_any_element(),
            );
        }
        rows
    }

    /// The Actions section: a header row with the action count, a row per
    /// project action (click runs it; the gear edits it), imports from
    /// zuse.json, and a quiet Add action under them.
    fn render_session_info_actions(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        self.ensure_project_actions(cx);
        let (Some(status), Some(snapshot), Some(key)) = (
            self.chat.project_actions.active_status().cloned(),
            self.chat.project_actions.visible_snapshot(),
            self.chat.project_actions.active.clone(),
        ) else {
            return Vec::new();
        };
        let count = snapshot.actions.len();
        let (header, open) = self.session_info_section(
            "actions",
            false,
            row_glyph(icons::ACTION_PLAY, theme),
            "Actions",
            (count > 0).then(|| SharedString::from(count.to_string())),
            theme,
            cx,
        );
        let mut rows: Vec<AnyElement> = vec![header];
        if !open {
            return rows;
        }
        let note = |text: SharedString, color| {
            sub_row(theme)
                .py(px(4.0))
                .text_color(color)
                .child(text)
                .into_any_element()
        };
        match &status {
            ProjectActionsStatus::Idle | ProjectActionsStatus::Loading => {
                rows.push(note("Loading actions…".into(), theme.text_muted));
                return rows;
            }
            ProjectActionsStatus::Unavailable { message, .. } => {
                rows.push(note(message.clone().into(), theme.text_muted));
                rows.push(
                    sub_row(theme)
                        .id("session-info-actions-retry")
                        .cursor_pointer()
                        .hover(|style| style.text_color(theme.text))
                        .on_click(cx.listener(|this, _, _, cx| this.retry_project_actions(cx)))
                        .child(tr(cx, msg::chat::attempts_retry))
                        .into_any_element(),
                );
            }
            _ => {}
        }
        let can_run = status.can_run();
        for action in snapshot.actions.clone() {
            let row_id = SharedString::from(format!("session-info-action-{}", action.id));
            let group = SharedString::from(format!("session-info-action-group-{}", action.id));
            let key = key.clone();
            let run = action.clone();
            let edit = action.clone();
            let label: SharedString = if action.run_on_worktree_create {
                format!("{} (setup)", action.name).into()
            } else if action.run_on_worktree_remove {
                format!("{} (teardown)", action.name).into()
            } else {
                action.name.clone().into()
            };
            rows.push(
                action_row(theme, row_id)
                    .group(group.clone())
                    .when(!can_run, |row| row.opacity(0.5).cursor_default())
                    .when(can_run, |row| {
                        row.on_click(cx.listener(move |this, _, _, cx| {
                            this.close_session_info_overlay(cx);
                            this.run_project_action(&key, run.clone(), cx)
                        }))
                    })
                    .child(popover::picker_icon_slot(row_glyph(
                        action_icon(action.icon),
                        theme,
                    )))
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "session-info-edit-action-{}",
                                edit.id
                            )))
                            .size(px(20.0))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(5.0))
                            .invisible()
                            .group_hover(group, |style| style.visible())
                            .hover(|style| style.bg(crate::theme::ink(0.08)))
                            .tip("Edit action")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_session_info_overlay(cx);
                                this.open_project_action_editor(Some(edit.clone()), None, cx)
                            }))
                            .child(
                                icon(icons::SETTINGS_MINIMALISTIC)
                                    .size(px(14.0))
                                    .text_color(theme.text_muted),
                            ),
                    )
                    .into_any_element(),
            );
        }
        for draft in snapshot.importable_actions.clone() {
            let row_id = SharedString::from(format!("session-info-import-{}", draft.name));
            let import = draft.clone();
            rows.push(
                action_row(theme, row_id)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_session_info_overlay(cx);
                        this.open_project_action_editor(None, Some(import.clone()), cx)
                    }))
                    .child(popover::picker_icon_slot(row_glyph(
                        action_icon(draft.icon),
                        theme,
                    )))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(draft.name.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(crate::typography::text_xs())
                            .text_color(theme.text_muted)
                            .child(tr(cx, msg::settings::settings_page_import)),
                    )
                    .into_any_element(),
            );
        }
        if let Some(issue) = snapshot.project_file_issue.clone() {
            rows.push(note(issue.into(), theme.text_muted));
        }
        rows.push(
            sub_row(theme)
                .id("session-info-add-action")
                .cursor_pointer()
                .hover(|style| style.text_color(theme.text))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.close_session_info_overlay(cx);
                    this.open_project_action_editor(None, None, cx)
                }))
                .child(tr(cx, msg::native::add_action))
                .into_any_element(),
        );
        if snapshot.environment.is_some() {
            rows.push(
                sub_row(theme)
                    .id("session-info-worktree-environment")
                    .cursor_pointer()
                    .hover(|style| style.text_color(theme.text))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_session_info_overlay(cx);
                        this.open_project_environment(cx)
                    }))
                    .child("Worktree environment")
                    .into_any_element(),
            );
        }
        rows
    }
}

/// The window's calls into its chat area (see `Shell::with_chat`).
impl Shell {
    pub(super) fn close_session_info_overlay(&mut self, cx: &mut Context<Self>) {
        self.with_chat(cx, |chat, cx| chat.close_session_info_overlay(cx))
    }

    pub(super) fn cloud_menu_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        self.with_chat(cx, |chat, cx| chat.cloud_menu_key(event, cx))
    }

    pub(super) fn stop_background_task(
        &mut self,
        chat_id: &str,
        task_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.with_chat(cx, |chat, cx| {
            chat.stop_background_task(chat_id, task_id, cx)
        })
    }

    pub(super) fn toggle_session_info(&mut self, cx: &mut Context<Self>) {
        self.with_chat(cx, |chat, cx| chat.toggle_session_info(cx))
    }
}
