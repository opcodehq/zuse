//! Native Computer actions use the account API; execution availability is not authority.
use super::environment_card::{self, StatusAction};
use super::*;
use crate::state::Lifecycle;
use zuse_protocol::cloud_computers::RefusedStart;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Restart,
    Recreate,
    Delete,
    RetryRestart,
    RetryRecreate,
    /// Ask again for the computer a start ended without.
    RetryStart,
    Continue,
    Discard,
}
impl Action {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Restart => "Restart runtime",
            Self::Recreate => "Recreate computer",
            Self::Delete => "Delete computer",
            Self::RetryRestart => "Retry runtime restart",
            Self::RetryRecreate => "Retry computer recreation",
            Self::RetryStart => "Retry computer start",
            Self::Continue => "Continue with new commands",
            Self::Discard => "Discard unstarted messages",
        }
    }
    pub(super) fn detail(self) -> &'static str {
        match self {
            Self::Restart | Self::RetryRestart => {
                "Restart the Zuse runtime, agents and terminals on this computer. Repository files stay on its disk. Interrupted commands will not be replayed automatically."
            }
            Self::Recreate | Self::RetryRecreate => {
                "Verify a recovery backup before replacing this computer. Files and supported environment state are restored; running processes and terminals restart. The task and its messages keep their identities."
            }
            Self::RetryStart => {
                "Ask for this chat's computer again. Nothing ran on it yet, and your messages are kept."
            }
            Self::Delete => {
                "Permanently delete this task's computer, retained disk, stored cloud history and recovery data. Save any work you need first. This cannot be undone."
            }
            Self::Continue => {
                "Permit new commands after reviewing interrupted work. Commands with uncertain outcomes are not replayed."
            }
            Self::Discard => {
                "Cancel messages that never started and permit new commands. Commands with uncertain outcomes are not replayed."
            }
        }
    }
    fn method(self) -> &'static str {
        match self {
            Self::Restart | Self::RetryRestart | Self::Continue | Self::Discard => {
                methods::CLOUD_RUNTIME_REPAIR
            }
            Self::Recreate | Self::RetryRecreate => methods::CLOUD_COMPUTER_RECREATION,
            Self::RetryStart => methods::CLOUD_ALLOCATION_RETRY,
            Self::Delete => methods::CLOUD_DELETE,
        }
    }
    pub(super) fn summary(self) -> &'static str {
        match self {
            Self::Recreate | Self::RetryRecreate => "computerRecreation",
            Self::RetryStart => RefusedStart::FIELD,
            _ => "runtimeRepair",
        }
    }
}
/// How a status reads: its dot's color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum Tone {
    Running,
    Busy,
    Idle,
    Failed,
}
impl Tone {
    pub(in crate::shell) fn color(self, theme: &Theme) -> gpui::Hsla {
        match self {
            Self::Running => theme.success,
            Self::Busy => theme.warning,
            Self::Idle => theme.text_muted.opacity(0.5),
            Self::Failed => theme.danger,
        }
    }
}
/// A cloud computer at a glance.
#[derive(Clone, Debug)]
pub(in crate::shell) struct ComputerSummary {
    pub label: &'static str,
    /// While the computer updates (a recreation or runtime restart): where
    /// it is, "Backing up files…". The label then reads "Updating computer".
    pub step: Option<&'static str>,
    pub tone: Tone,
    pub sleeping: bool,
    /// The server's own record of it takes a pause: not while it is set up,
    /// even when its early connection is already open.
    pub can_sleep: bool,
    pub repository: Option<String>,
    pub branch: Option<String>,
    pub created: Option<String>,
    pub size: Option<String>,
    /// How it last woke: from memory, or restarted on a provider that does
    /// not keep memory across sleep.
    pub last_wake: Option<String>,
}

/// "Woke from memory · 1.2 s" or "Restarted on wake · 6.4 s". Absent until the
/// computer has woken once under a runtime that reports it.
pub(in crate::shell) fn last_wake_label(row: &serde_json::Value) -> Option<String> {
    let wake = &row["lastWake"];
    let kind = match wake["fromMemory"].as_bool()? {
        true => "Woke from memory",
        false => "Restarted on wake",
    };
    Some(match wake["ms"].as_i64() {
        Some(ms) if ms >= 0 => format!("{kind} · {:.1} s", ms as f64 / 1000.0),
        _ => kind.to_owned(),
    })
}
/// The computer menu's pages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Summary,
    /// Every action on the computer.
    More,
}
/// What to do once SSH access is ready.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SshAction {
    Monitor,
    Terminal,
    Copy,
    /// Open the repository in an installed editor or terminal.
    Open(crate::shell::ssh_open::SshTarget),
}
/// One row of the "Open via SSH" list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SshEntry {
    /// An installed app that opens the computer over SSH.
    App(crate::shell::ssh_open::SshTarget),
    /// The system terminal, before the apps are known.
    Terminal,
    Copy,
}
impl SshEntry {
    pub(super) fn id(&self) -> &'static str {
        match self {
            Self::App(target) => target.app.id(),
            Self::Terminal => "terminal",
            Self::Copy => "copy",
        }
    }
    pub(super) fn label(&self) -> &'static str {
        match self {
            Self::App(target) => target.app.label(),
            Self::Terminal => "Terminal",
            Self::Copy => "Copy SSH command",
        }
    }
    pub(super) fn action(&self) -> SshAction {
        match self {
            Self::App(target) => SshAction::Open(target.clone()),
            Self::Terminal => SshAction::Terminal,
            Self::Copy => SshAction::Copy,
        }
    }
}
/// The SSH list: every detected app in menu order (the system terminal
/// until detection finishes), then "Copy SSH command".
pub(super) fn ssh_entries(targets: &[crate::shell::ssh_open::SshTarget]) -> Vec<SshEntry> {
    let mut entries: Vec<SshEntry> = targets.iter().cloned().map(SshEntry::App).collect();
    if entries.is_empty() {
        entries.push(SshEntry::Terminal);
    }
    entries.push(SshEntry::Copy);
    entries
}
/// Run a blocking app launch off the UI thread; a failure names the app.
fn launch_reporting(
    label: &'static str,
    job: impl FnOnce() -> Result<(), String> + Send + 'static,
    cx: &mut Context<CloudConversation>,
) {
    let launch = cx.background_executor().spawn(async move { job() });
    cx.spawn(async move |this, cx| {
        if let Err(error) = launch.await {
            tracing::warn!(target = label, %error, "open over SSH failed");
            let _ = this.update(cx, |_, cx| {
                crate::toast::show(
                    cx,
                    crate::toast::ToastKind::Error,
                    format!("Couldn't open {label} over SSH: {error}"),
                );
            });
        }
    })
    .detach();
}
#[derive(Clone)]
struct Pending {
    action: Action,
    key: String,
    params: Value,
}
#[derive(Default)]
pub(super) struct State {
    pub open: bool,
    pub(super) menu: popover::Popup<()>,
    pub metadata: Value,
    logs: Value,
    /// The action waiting in its confirmation dialog (`computer_dialog`).
    pub(super) dialog: Option<Action>,
    /// The dialog's Check is reading its last request's state.
    pub(super) checking: bool,
    /// Reads the record again while the computer updates, so its step
    /// moves on even without account events.
    update_poll: Option<Task<()>>,
    pending: Option<Pending>,
    refresh: Option<Task<()>>,
    refresh_again: bool,
    pub(super) error: Option<String>,
    /// Local sync of this computer's repository: its last status, the poll
    /// that keeps it current while the menu is open, and a pending change.
    sync: Value,
    sync_poll: Option<Task<()>>,
    sync_change: Option<Task<()>>,
    sync_error: Option<String>,
    /// This chat's files in the user's own checkout here.
    pub(super) checkout: super::checkout_sync::Checkout,
    /// Moving this chat to a device: the picker, the move, "Moved to".
    pub(super) handoff: super::handoff::Handoff,
    /// Which page of the menu shows.
    page: Page,
    /// The submenu open beside this menu (the folder's apps, the ways in
    /// over SSH, the hand-off devices): which one, its highlight, and where
    /// it painted, so a press inside it keeps this menu open.
    pub(super) submenus: popover::Submenus,
    /// The open submenu's row, where a press leaves the submenu open.
    pub(super) submenu_row: Option<gpui::Bounds<Pixels>>,
    /// Delete folder is waiting for its second press.
    pub(super) confirm_delete: bool,
    /// SSH access: the host once prepared, the preparation, its failure.
    ssh: Option<crate::cloud_ssh::Prepared>,
    ssh_task: Option<Task<()>>,
    ssh_error: Option<String>,
    monitor_connecting: bool,
    /// The last Desktop attach found no `zuse-monitor` on this image.
    monitor_missing: bool,
    /// Desktop asked this computer to wake and is waiting for it.
    desktop_wake: bool,
    monitor: Option<super::monitor::Connection>,
    monitor_browser: Option<Entity<crate::browser::BrowserSurface>>,
    /// The apps this computer can open a folder in (the shell detects them).
    pub(super) open_targets: Vec<crate::shell::open_in::OpenTarget>,
    /// The apps this computer can open the cloud computer in over SSH.
    pub(super) ssh_targets: Vec<crate::shell::ssh_open::SshTarget>,
    /// The app's account state: this computer's id and the account's
    /// devices, for Hand off. This view's own state is scoped to the cloud
    /// computer and never hears of the user's devices.
    pub(super) account: Option<gpui::WeakEntity<AppState>>,
    /// The machine's last CPU, memory and disk snapshot, and the poll that
    /// keeps it current while the summary shows it.
    pub(super) resources: Value,
    resources_poll: Option<Task<()>>,
    resources_wanted: Option<std::time::Instant>,
}
impl State {
    pub(super) fn monitor_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<CloudConversation>,
    ) -> Option<Entity<crate::browser::BrowserSurface>> {
        let connection = self.monitor.as_ref()?;
        if self.monitor_browser.is_none() {
            // An isolated browser keeps the SSH-delivered credential out of shared history.
            let browser = cx.new(|cx| {
                crate::browser::BrowserSurface::new(Default::default(), false, window, cx)
            });
            browser.update(cx, |view, cx| {
                view.hide_toolbar();
                view.set_presentation(crate::browser::model::Presentation::Live, cx);
                view.navigate(&connection.url, window, cx);
            });
            self.monitor_browser = Some(browser);
        }
        self.monitor_browser.clone()
    }

    pub(super) fn observe_metadata(&mut self, row: Value) -> bool {
        if row["revision"]
            .as_i64()
            .zip(self.metadata["revision"].as_i64())
            .is_some_and(|(next, current)| next < current)
        {
            return false;
        }
        let changed = [
            "state",
            "statusCode",
            "preparation",
            "startupPhase",
            "computerRecreation",
            "runtimeRepair",
            RefusedStart::FIELD,
        ]
        .iter()
        .any(|key| self.metadata[*key] != row[*key]);
        self.metadata = row;
        self.open && changed
    }
    pub(super) fn execution_controls_enabled(&self) -> bool {
        self.pending.is_none()
            && !active(&self.metadata)
            && !matches!(
                self.metadata["state"].as_str(),
                Some("deleting" | "deleted" | "archiving" | "archived")
            )
    }
    pub(super) fn composer_enabled(&self) -> bool {
        !matches!(
            self.metadata["state"].as_str(),
            Some("deleting" | "deleted")
        ) && !self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.action == Action::Delete)
    }
}
pub(super) fn preparation_steps(row: &Value) -> Vec<zuse_viewport::CloudPreparationStep> {
    zuse_viewport::cloud_preparation_progress(row, false)
        .steps
        .into_iter()
        .filter(|step| {
            !(row["state"] == "ready"
                && step.state == zuse_viewport::CloudPreparationStepState::Pending
                && row["preparation"][step.key]["state"].is_null())
        })
        .collect()
}
fn editable(row: &Value) -> bool {
    row["taskCommandCanEdit"] == true
        || row["runtimeRepairCanEdit"] == true
        || row["computerRecreationCanEdit"] == true
}
fn active(row: &Value) -> bool {
    ["runtimeRepair", "computerRecreation"].iter().any(|key| {
        row[*key]["operationId"].is_string()
            && row[*key]["state"]
                .as_str()
                .is_some_and(|state| state != "ready")
    })
}
/// Updating steps, in order. A recreation backs the files up, retires the
/// old machine for a new one on the target base, then restores the files.
/// How soon an open computer menu reads again after a read that never
/// reached Zuse cloud.
const READ_RETRY: std::time::Duration = std::time::Duration::from_secs(3);
pub(super) const BACKING_UP: &str = "Backing up files…";
pub(super) const CREATING: &str = "Creating new computer…";
pub(super) const RESTORING: &str = "Restoring files…";
/// The status line while the computer updates.
pub(super) const UPDATING_COMPUTER: &str = "Updating computer";
/// Why a row is off while the computer updates.
pub(super) const UPDATING_TIP: &str = "Updating…";
/// Where an update of this computer is: a recreation (`computerRecreation`
/// with its phase, and the record's `statusCode`) or a runtime restart
/// (`runtimeRepair`). `None` when neither is running. A finished, cancelled
/// or stuck one is not updating: the record's own state says the rest.
pub(super) fn updating_step(row: &Value) -> Option<&'static str> {
    let recreation = &row["computerRecreation"];
    if recreation["operationId"].is_string() {
        let phase = recreation["state"].as_str().unwrap_or_default();
        if !matches!(
            phase,
            "ready" | "cancelled" | "attention-required" | "failed"
        ) {
            let code = row["statusCode"].as_str().unwrap_or_default();
            return Some(match phase {
                _ if code.starts_with("archive") => BACKING_UP,
                "waking" | "quiescing" | "capturing" => BACKING_UP,
                "retiring" | "allocating" | "provisioning" | "creating" | "replacing" => CREATING,
                "restoring" | "restored" | "starting" => RESTORING,
                _ => BACKING_UP,
            });
        }
    }
    let repair = &row["runtimeRepair"];
    if repair["operationId"].is_string() {
        let phase = repair["state"].as_str().unwrap_or_default();
        return match phase {
            "ready" | "failed" | "attention-required" => None,
            "starting" | "waiting-for-runtime" => Some("Starting runtime…"),
            _ => Some("Restarting runtime…"),
        };
    }
    None
}
/// Whether the server takes a runtime restart of this computer now.
fn restartable(row: &Value) -> bool {
    !active(row) && row["runtimeRepairAvailable"] == true
}
/// The call that sets a computer up again.
pub(in crate::shell) struct SetupRetry {
    pub method: &'static str,
    pub params: Value,
    /// What the answer replaces in the computer's row.
    pub summary: &'static str,
}
/// How a computer is set up again, for a page outside its chat; `None` while
/// the server takes nothing. The caller knows who may ask: the row of an
/// Intern's computer doesn't say.
pub(in crate::shell) fn setup_retry(scope: Value, key: &str, row: &Value) -> Option<SetupRetry> {
    let action = if RefusedStart::of(row).is_some() {
        Action::RetryStart
    } else {
        restartable(row).then_some(Action::Restart)?
    };
    Some(SetupRetry {
        method: action.method(),
        params: request(scope, action, key, row, false)?,
        summary: action.summary(),
    })
}
pub(super) fn allowed(row: &Value, action: Action) -> bool {
    if !editable(row)
        || matches!(
            row["state"].as_str(),
            Some("deleting" | "deleted" | "archiving" | "archived")
        )
    {
        return false;
    }
    match action {
        Action::Restart => row["runtimeRepairCanEdit"] == true && restartable(row),
        Action::Recreate => {
            !active(row)
                && row["computerRecreationCanEdit"] == true
                && row["computerRecreationAvailable"] == true
        }
        Action::Delete => true,
        Action::RetryStart => RefusedStart::of(row).is_some_and(|start| start.retry.is_some()),
        Action::RetryRestart => {
            let operation = &row[action.summary()];
            row["runtimeRepairCanEdit"] == true
                && operation["operationId"].is_string()
                && operation["errorCode"].is_string()
                && !matches!(
                    operation["state"].as_str(),
                    Some("ready" | "attention-required")
                )
        }
        Action::RetryRecreate => {
            let operation = &row["computerRecreation"];
            row["computerRecreationCanEdit"] == true
                && operation["operationId"].is_string()
                && operation["errorCode"].is_string()
                && operation["state"] == "attention-required"
        }
        Action::Continue | Action::Discard => {
            row["runtimeRepairCanEdit"] == true
                && row["runtimeRepair"]["state"] == "attention-required"
                && row["runtimeRepair"]["operationId"].is_string()
        }
    }
}
/// Why the server doesn't take an action on this computer now.
pub(super) fn unavailable(row: &Value) -> &'static str {
    if row["runtimeRepairCanEdit"] == false {
        "Only people who can edit this chat can do this."
    } else if updating_step(row).is_some() {
        "This computer is being updated. Try again when that is done."
    } else if Lifecycle::of_row(row).sleeping() {
        "This computer is asleep. Wake it first."
    } else {
        "This computer can't do this right now. Try again in a moment."
    }
}
/// The repair the status line's Retry asks to confirm, when the server offers one.
fn retry_action(row: &Value) -> Option<Action> {
    [
        Action::RetryStart,
        Action::RetryRestart,
        Action::RetryRecreate,
        Action::Restart,
        Action::Recreate,
    ]
    .into_iter()
    .find(|action| allowed(row, *action))
}
/// Why this computer needs attention, for every place that says so.
pub(in crate::shell) fn issue(row: &Value) -> Option<(&'static str, &'static str)> {
    if let Some(start) = RefusedStart::of(row) {
        return Some((start.title(), start.detail()));
    }
    issue_code(row["statusCode"].as_str().unwrap_or_default()).or_else(|| {
        zuse_viewport::cloud_preparation_progress(row,false).steps.into_iter()
            .filter(|step|step.key!="computer" && step.state==zuse_viewport::CloudPreparationStepState::Failed)
            .find_map(|step|issue_code(row["preparation"][step.key]["errorCode"].as_str().unwrap_or_default()).or_else(||match step.key {
                "repository"=>issue_code("repository_preparation_failed"),
                "environment"=>issue_code("environment_setup_failed"),
                "credentials"=>issue_code("credential_preparation_failed"),
                "agent"=>Some(("Coding agent startup needs attention","Review the startup output and selected connection in Cloud settings. Your saved message will not be resent.")),
                _=>Some(("Computer start needs attention","Review the computer status and compute access in Cloud settings. Your saved message will not be resent.")),
            }))
    }).or_else(|| (Lifecycle::of_row(row) == Lifecycle::Failed).then_some(("Computer start needs attention","Review the computer status and compute access in Cloud settings. Your saved message will not be resent.")))
}
/// The computer stopped because this person's own GitHub isn't linked.
pub(super) fn needs_github_link(row: &Value) -> bool {
    issue(row).is_some_and(|(title, _)| title == zuse_viewport::CLOUD_GITHUB_LINK_TITLE)
}
fn issue_code(code: &str) -> Option<(&'static str, &'static str)> {
    match code {
        "cloud_retained_machine_missing" => Some((
            "This computer no longer exists",
            "This computer no longer exists in Cloud, so it can't wake. Recreate it from this menu, or start a new chat. This conversation is saved.",
        )),
        "repository_network_unavailable" => Some((
            "Couldn't reach GitHub from the cloud computer",
            "Network problem on the cloud computer, not a GitHub access problem. Retry restarts setup on this computer. Your message is kept; if it didn't go through, send it again with its own Retry.",
        )),
        // Nobody's identity to push as yet: linking it is the fix.
        "github_user_reconnect_required" | "github_user_connection_required" => Some((
            zuse_viewport::CLOUD_GITHUB_LINK_TITLE,
            zuse_viewport::CLOUD_GITHUB_LINK_DETAIL,
        )),
        "repository_preparation_failed"
        | "github_repository_access_denied"
        | "github_reconnect_required" => Some((
            "Repository setup needs attention",
            "Check GitHub access and the selected branch in Cloud settings. Reconnecting alone cannot repair repository permissions. Your message remains saved.",
        )),
        "credential_preparation_failed"
        | "agent_connection_required"
        | "agent_connection_reconnect_required"
        | "agent_connection_refresh_uncertain" => Some((
            "Coding agent connection needs attention",
            "Reconnect the selected coding agent in Cloud settings, then restart its runtime when available. Your message is not sent again.",
        )),
        "environment_setup_failed" => Some((
            "Environment setup failed",
            "Review the setup output below and correct the project's environment commands before restarting. Your task and message remain saved.",
        )),
        "cloud_entitlement_required" | "cloud_subscription_required" => Some((
            "Compute access required",
            "Review compute access in Cloud settings before resuming this computer.",
        )),
        "managed_base_unavailable_for_agent"
        | "staging_managed_base_candidate_expired"
        | "cloud_initial_runtime_bootstrap_fenced" => Some((
            "Computer configuration needs attention",
            "The server's managed environment or staging allowance needs an operator update. Repeating your message cannot fix this.",
        )),
        _ => None,
    }
}
fn request(mut scope: Value, action: Action, key: &str, row: &Value, check: bool) -> Option<Value> {
    if check {
        scope["action"] = json!("status");
        scope["operationId"] = row[action.summary()]["operationId"].clone();
        return scope["operationId"].is_string().then_some(scope);
    }
    match action {
        Action::Delete => scope["commandId"] = json!(key),
        Action::RetryStart => {
            scope["operationId"] = json!(RefusedStart::of(row)?.retry?);
            scope["commandId"] = json!(key);
        }
        Action::RetryRestart | Action::RetryRecreate => {
            scope["action"] = json!("retry");
            scope["operationId"] = row[action.summary()]["operationId"].clone();
            if !scope["operationId"].is_string() {
                return None;
            }
        }
        Action::Continue | Action::Discard => {
            scope["action"] = json!("resolve");
            scope["operationId"] = row["runtimeRepair"]["operationId"].clone();
            if !scope["operationId"].is_string() {
                return None;
            }
            scope["decision"] = json!(if action == Action::Continue {
                "continue"
            } else {
                "discard"
            });
        }
        _ => {
            scope["action"] = json!("start");
            scope["idempotencyKey"] = json!(key);
        }
    }
    Some(scope)
}
impl CloudConversation {
    pub(super) fn close_computer(&mut self, cx: &mut Context<Self>) {
        self.computer.open = false;
        self.computer.page = Page::Summary;
        self.computer.submenus.close_all();
        self.computer.submenu_row = None;
        self.computer.confirm_delete = false;
        if self.computer.menu.begin_close() {
            popover::reap_popup(cx, |this: &mut Self| &mut this.computer.menu);
        }
        cx.notify();
    }
    pub(super) fn toggle_computer(&mut self, cx: &mut Context<Self>) {
        if self.computer.open {
            self.close_computer(cx);
        } else {
            self.computer.open = true;
            self.computer.menu.open(());
            self.refresh_computer(cx);
            // Apps installed since the last look show up in the SSH and
            // open-in lists; the last snapshot stays while this runs.
            cx.emit(CloudConversationEvent::RefreshOpenTargets);
            #[cfg(feature = "appshots-fixture")]
            self.open_fixture_nested(cx);
            #[cfg(feature = "appshots-fixture")]
            self.open_fixture_dialog(cx);
            cx.notify();
        }
    }
    pub(super) fn refresh_computer(&mut self, cx: &mut Context<Self>) {
        if !self.availability.owner() {
            return;
        }
        if self.computer.refresh.is_some() {
            self.computer.refresh_again = true;
            return;
        }
        let target = self.target.clone();
        let mut params = self.params();
        // Deleted history has no setup logs; its final metadata remains useful.
        params["includePreparationLogs"] = json!(!matches!(
            self.computer.metadata["state"].as_str(),
            Some("deleting" | "deleted")
        ));
        self.computer.refresh = Some(cx.spawn(async move |this, cx| {
            let result = target
                .controller
                .client()
                .call_scoped(methods::CLOUD_WORKSPACE, params)
                .await;
            let _ = this.update(cx, |this, cx| {
                this.computer.refresh = None;
                if !this.availability.owner() {
                    return;
                }
                match result {
                    Ok(value)
                        if value["accountId"] == target.subject
                            && value["organizationId"].as_str()
                                == target.organization.as_deref()
                            && value["workspace"]["workspaceId"] == target.workspace =>
                    {
                        this.computer.observe_metadata(value["workspace"].clone());
                        this.computer.logs = value["preparationLogs"]["log"].clone();
                    }
                    Ok(_) => this.revoke(cx),
                    // A read that never reached Zuse cloud says nothing about
                    // the computer: the connection's health (the strip, the
                    // header and this menu's status line) speaks for it, and
                    // the menu reads again shortly while it is open.
                    Err(error)
                        if crate::state::connection_health::unreachable_error(
                            &error.to_string(),
                        ) =>
                    {
                        let executor = cx.background_executor().clone();
                        this.computer.refresh = Some(cx.spawn(async move |this, cx| {
                            executor.timer(READ_RETRY).await;
                            let _ = this.update(cx, |this, cx| {
                                this.computer.refresh = None;
                                if this.computer.open {
                                    this.refresh_computer(cx);
                                }
                            });
                        }));
                    }
                    Err(error) => this.computer.error = Some(error.to_string()),
                }
                this.publish_availability(cx);
                if std::mem::take(&mut this.computer.refresh_again)
                    && this.computer.open
                    && this.availability.owner()
                {
                    this.refresh_computer(cx);
                }
                cx.notify();
            });
        }));
    }
    fn computer_action(&mut self, action: Action, check: bool, cx: &mut Context<Self>) {
        if !self.availability.owner() || self.operation.is_some() {
            return;
        }
        if !check && self.earlier_request(action) {
            return;
        }
        let retry = self
            .computer
            .pending
            .as_ref()
            .is_some_and(|pending| pending.action == action);
        if !check && !retry && !allowed(&self.computer.metadata, action) {
            return;
        }
        let key = if let Some(pending) = self
            .computer
            .pending
            .as_ref()
            .filter(|p| p.action == action)
        {
            pending.key.clone()
        } else {
            uuid::Uuid::new_v4().to_string()
        };
        let params = if !check && retry {
            self.computer.pending.as_ref().unwrap().params.clone()
        } else {
            let Some(params) = request(self.params(), action, &key, &self.computer.metadata, check)
            else {
                return;
            };
            params
        };
        if !check {
            self.computer.pending = Some(Pending {
                action,
                key,
                params: params.clone(),
            });
        }
        self.computer.checking = check;
        self.computer.error = None;
        let target = self.target.clone();
        self.operation = Some(cx.spawn(async move |this, cx| {
            let result = target.controller.client().call_scoped(action.method(), params).await;
            let _ = this.update(cx, |this, cx| {
                this.operation = None;
                this.computer.checking = false;
                if !this.availability.owner() { return; }
                match result {
                    Ok(value) if value["accountId"] == target.subject && value["organizationId"].as_str() == target.organization.as_deref() && (if action == Action::Delete { value["workspace"]["workspaceId"] == target.workspace } else { value["workspaceId"] == target.workspace }) => {
                        // Done: its dialog closes. A check leaves it open
                        // with the request's state.
                        if !check {
                            this.computer.pending = None;
                            if this.computer.dialog == Some(action) {
                                this.computer.dialog = None;
                            }
                        }
                        if action == Action::Delete {
                            this.computer.metadata = value["workspace"].clone();
                            this.terminal = None;
                            this.state.update(cx, |state, cx| state.detach_cloud_conversation_execution(cx));
                            this.apply(super::availability::Event::Deleting, cx);
                        } else {
                            this.computer.metadata[action.summary()] = value[action.summary()].clone();
                            if matches!(action, Action::Restart | Action::Recreate | Action::RetryRestart | Action::RetryRecreate) && !check {
                                this.terminal = None;
                                this.state.update(cx, |state, cx| state.detach_cloud_conversation_execution(cx));
                                this.apply(super::availability::Event::Restarting, cx);
                            }
                        }
                        this.refresh_computer(cx);
                        this.refresh_history(cx);
                    }
                    Ok(_) => this.revoke(cx),
                    Err(error) => this.computer.error = Some(format!("{error}. Check this computer before retrying; the original request identity is retained.")),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    /// The composer's Update computer started a recreation: follow it like
    /// one started from this menu.
    pub(super) fn computer_recreation_started(
        &mut self,
        recreation: Value,
        cx: &mut Context<Self>,
    ) {
        if !self.availability.owner() {
            return;
        }
        self.computer.metadata["computerRecreation"] = recreation;
        self.terminal = None;
        self.state.update(cx, |state, cx| {
            state.detach_cloud_conversation_execution(cx)
        });
        self.apply(super::availability::Event::Restarting, cx);
        self.refresh_computer(cx);
        self.refresh_history(cx);
        self.publish_availability(cx);
        cx.notify();
    }
    /// Whether this computer is updating: its record says a recreation or
    /// runtime restart is running, or Update computer was just asked for
    /// here and the server hasn't said yet.
    pub(super) fn computer_updating(&self, cx: &App) -> bool {
        updating_step(&self.computer.metadata).is_some()
            || self.composer.read(cx).cloud_computer_recreating()
    }
    /// While the computer updates, read its record every few seconds so the
    /// step moves on; stops once it isn't updating.
    pub(super) fn follow_computer_update(&mut self, cx: &mut Context<Self>) {
        if updating_step(&self.computer.metadata).is_none() || !self.availability.owner() {
            self.computer.update_poll = None;
            return;
        }
        if self.computer.update_poll.is_some() {
            return;
        }
        self.computer.update_poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                let followed = this.update(cx, |this, cx| {
                    if this.availability.owner() && updating_step(&this.computer.metadata).is_some()
                    {
                        this.refresh_computer(cx);
                    }
                });
                if followed.is_err() {
                    return;
                }
            }
        }));
    }
    fn sync_body(&self) -> Value {
        json!({"expectedAccountId":self.target.subject,"expectedOrganizationId":self.target.organization,"workspaceId":self.target.workspace})
    }
    /// Keep the local sync status current while the menu is open.
    fn watch_sync(&mut self, cx: &mut Context<Self>) {
        if self.computer.sync_poll.is_some() || !self.availability.owner() {
            return;
        }
        let target = self.target.clone();
        let body = self.sync_body();
        self.computer.sync_poll = Some(cx.spawn(async move |this, cx| {
            loop {
                let open = this
                    .update(cx, |this, _| {
                        this.computer.open && this.availability.owner()
                    })
                    .unwrap_or(false);
                if !open {
                    let _ = this.update(cx, |this, _| this.computer.sync_poll = None);
                    return;
                }
                let idle = this
                    .update(cx, |this, _| this.computer.sync_change.is_none())
                    .unwrap_or(false);
                if idle {
                    let result = target
                        .controller
                        .client()
                        .call_scoped(methods::CLOUD_SYNC_STATUS, body.clone())
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        if this.computer.sync_change.is_some() {
                            return;
                        }
                        match result {
                            Ok(value) if value["accountId"] == target.subject => {
                                this.computer.sync = value["status"].clone();
                                this.computer.sync_error = None;
                            }
                            Ok(_) => {}
                            Err(error) => this.computer.sync_error = Some(error.to_string()),
                        }
                        cx.notify();
                    });
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }
        }));
    }
    /// The folder on this computer holding this chat's files while sync to
    /// it is on (the chat's own folder, else the older computer-wide sync).
    pub(in crate::shell) fn synced_folder(&self) -> Option<String> {
        let checkout = &self.computer.checkout.status;
        let sync = &self.computer.sync;
        [checkout, sync]
            .into_iter()
            .find(|status| status["enabled"] == true && status["localPath"].is_string())
            .and_then(|status| status["localPath"].as_str().map(str::to_owned))
    }
    /// What the summary and the menu say about this computer.
    pub(in crate::shell) fn computer_summary(&self, cx: &App) -> ComputerSummary {
        let availability = self.availability(cx);
        let row = &self.computer.metadata;
        // An update stops and replaces the machine: never "Sleeping" then.
        let step = updating_step(row).filter(|_| availability.lifecycle != Lifecycle::Deleted);
        let (label, tone) = match availability.lifecycle {
            _ if step.is_some() => (UPDATING_COMPUTER, Tone::Busy),
            Lifecycle::Running | Lifecycle::Offline => ("Running", Tone::Running),
            _ if availability.waking => ("Waking…", Tone::Busy),
            Lifecycle::Pausing | Lifecycle::Asleep if row["pauseReason"] == "member-limit" => {
                ("Monthly minute limit reached", Tone::Failed)
            }
            // Background work keeps a computer awake only while it shows
            // progress and up to a maximum; say which bound let it sleep.
            Lifecycle::Pausing | Lifecycle::Asleep
                if row["pauseReason"] == "background-work-stalled" =>
            {
                ("Sleeping · background work stalled", Tone::Idle)
            }
            Lifecycle::Pausing | Lifecycle::Asleep
                if row["pauseReason"] == "background-work-limit" =>
            {
                ("Sleeping · background work hit time limit", Tone::Idle)
            }
            Lifecycle::Pausing | Lifecycle::Asleep | Lifecycle::Archived => {
                ("Sleeping", Tone::Idle)
            }
            Lifecycle::Failed => ("Needs attention", Tone::Failed),
            Lifecycle::Deleted => ("Deleted", Tone::Idle),
            Lifecycle::Starting | Lifecycle::Unknown => ("Starting…", Tone::Busy),
        };
        let config = &self.config;
        let repository = row["repositoryDisplayName"]
            .as_str()
            .or_else(|| config["repositoryDisplayName"].as_str())
            .or_else(|| row["repositoryIdentity"].as_str())
            .or_else(|| config["repositoryIdentity"].as_str())
            .map(str::to_owned)
            .or_else(|| {
                row["repositoryUrl"].as_str().map(|url| {
                    url.trim_end_matches(".git")
                        .trim_start_matches("https://")
                        .trim_start_matches("github.com/")
                        .to_owned()
                })
            });
        ComputerSummary {
            label,
            step,
            tone,
            // Still asleep until its record says otherwise; menus keep
            // offering Wake, which asks again.
            sleeping: step.is_none() && availability.sleeping(),
            can_sleep: step.is_none() && Lifecycle::of_row(row).up(),
            repository,
            branch: self.branch_label(),
            size: row["computerSizeId"]
                .as_str()
                .or_else(|| self.config["sizeId"].as_str())
                .filter(|size| !size.is_empty())
                .map(|size| {
                    if let Some(label) = zuse_protocol::cloud_billing::plans::size_label(size) {
                        return label.to_owned();
                    }
                    let mut chars = size.chars();
                    chars
                        .next()
                        .map(|first| first.to_uppercase().collect::<String>() + chars.as_str())
                        .unwrap_or_default()
                }),
            last_wake: last_wake_label(row),
            created: row["createdAt"]
                .as_i64()
                .and_then(chrono::DateTime::from_timestamp_millis)
                .map(|time| {
                    time.with_timezone(&chrono::Local)
                        .format("%b %-d, %-I:%M %p")
                        .to_string()
                }),
        }
    }
    /// Keep the machine's CPU, memory and disk current while something shows
    /// them. Each call extends the want; the poll stops a few seconds after
    /// the last one. Reads go to the computer's own engine, so they need it
    /// connected.
    pub(in crate::shell) fn want_resources(&mut self, cx: &mut Context<Self>) {
        self.computer.resources_wanted = Some(std::time::Instant::now());
        if self.computer.resources_poll.is_some() {
            return;
        }
        self.computer.resources_poll = Some(cx.spawn(async move |this, cx| {
            loop {
                let engine = this
                    .update(cx, |this, cx| {
                        let wanted = this
                            .computer
                            .resources_wanted
                            .is_some_and(|at| at.elapsed() < Duration::from_secs(4));
                        if !wanted {
                            return Err(());
                        }
                        Ok(this.state.read(cx).engine().cloned())
                    })
                    .ok()
                    .and_then(Result::ok);
                let Some(engine) = engine else {
                    let _ = this.update(cx, |this, _| this.computer.resources_poll = None);
                    return;
                };
                if let Some(engine) = engine {
                    let job = gpui_tokio::Tokio::spawn(cx, async move {
                        engine
                            .client()
                            .call(methods::MACHINE_RESOURCES, json!({}))
                            .await
                    });
                    if let Ok(Ok(value)) = job.await {
                        let _ = this.update(cx, |this, cx| {
                            this.computer.resources = value;
                            cx.notify();
                        });
                    }
                }
                cx.background_executor().timer(Duration::from_secs(3)).await;
            }
        }));
    }
    /// The apps the synced folder, and the computer over SSH, can open in,
    /// as the shell detected them.
    pub(in crate::shell) fn set_open_targets(
        &mut self,
        targets: Vec<crate::shell::open_in::OpenTarget>,
        ssh_targets: Vec<crate::shell::ssh_open::SshTarget>,
    ) {
        self.computer.open_targets = targets;
        self.computer.ssh_targets = ssh_targets;
    }
    /// The app's account state, where Hand off finds this computer and the
    /// user's other devices.
    pub(in crate::shell) fn set_account_state(&mut self, state: &Entity<AppState>) {
        self.computer.account = Some(state.downgrade());
    }
    /// The last machine snapshot, when one arrived.
    pub(in crate::shell) fn resources(&self) -> &Value {
        &self.computer.resources
    }
    /// Pause a running computer, or wake a sleeping one.
    pub(in crate::shell) fn toggle_sleep(&mut self, cx: &mut Context<Self>) {
        self.apply(super::availability::Event::ToggleSleep, cx);
    }
    /// The computer card's row: wake it, or put it to sleep. The server puts
    /// it to sleep, so this needs no connection to it.
    pub(in crate::shell) fn sleep_or_wake(&mut self, cx: &mut Context<Self>) {
        let summary = self.computer_summary(cx);
        if summary.sleeping {
            self.toggle_sleep(cx);
        } else if summary.can_sleep {
            cx.emit(CloudConversationEvent::Sleep);
        }
    }
    /// Whether the computer is up, so SSH can reach it.
    pub(in crate::shell) fn desktop_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<crate::browser::BrowserSurface>> {
        let availability = self.availability(cx);
        if availability.access != crate::state::Access::Owner || !availability.running() {
            self.disconnect_desktop(cx);
            return None;
        }
        if availability.ready()
            && self.computer.monitor.is_none()
            && self.computer.ssh_task.is_none()
            && self.computer.ssh_error.is_none()
        {
            self.open_ssh(SshAction::Monitor, cx);
        }
        self.computer.monitor_view(window, cx)
    }
    pub(in crate::shell) fn connect_desktop(&mut self, cx: &mut Context<Self>) {
        if self.availability.owner() {
            if self.availability(cx).sleeping() {
                self.computer.desktop_wake = true;
                self.apply(
                    super::availability::Event::Wake(super::availability::Wake::Desktop),
                    cx,
                );
            } else {
                self.computer.ssh_error = None;
                self.computer.monitor_missing = false;
                self.open_ssh(SshAction::Monitor, cx);
            }
            cx.notify();
        }
    }
    /// Wake the computer for Desktop only if it sleeps; a running one
    /// connects as soon as the pane shows.
    pub(in crate::shell) fn wake_for_desktop(&mut self, cx: &mut Context<Self>) {
        if self.availability(cx).sleeping() {
            self.connect_desktop(cx);
        }
    }
    pub(in crate::shell) fn desktop_status(
        &self,
        cx: &App,
    ) -> crate::shell::desktop_panel::DesktopState {
        let availability = self.availability(cx);
        let state = self.computer.metadata["state"].as_str().unwrap_or_default();
        crate::shell::desktop_panel::DesktopFacts {
            access: availability.access == crate::state::Access::Owner,
            running: availability.running(),
            sleeping: availability.sleeping(),
            deleted: matches!(state, "deleting" | "deleted"),
            needs_attention: availability.lifecycle == crate::state::Lifecycle::Failed,
            can_wake: availability.can_wake(),
            wake_requested: self.computer.desktop_wake,
            wake_failure: availability
                .failure
                .filter(|_| self.computer.desktop_wake)
                .map(|failure| failure.to_string()),
            connecting: self.computer.ssh_task.is_some() && self.computer.monitor_connecting,
            monitor_missing: self.computer.monitor_missing,
            error: self.computer.ssh_error.clone(),
        }
        .state()
    }
    pub(in crate::shell) fn disconnect_desktop(&mut self, cx: &mut Context<Self>) {
        if self.computer.monitor_connecting {
            self.computer.ssh_task.take();
            self.computer.monitor_connecting = false;
        }
        self.computer.monitor.take();
        if let Some(browser) = self.computer.monitor_browser.take() {
            browser.update(cx, |v, cx| {
                v.set_presentation(crate::browser::model::Presentation::Hidden, cx);
                v.close(cx);
            });
        }
    }
    pub(super) fn computer_running(&self, cx: &App) -> bool {
        self.availability(cx).running()
    }
    /// The status line's Retry on a computer that needs attention: the
    /// repair the server offers for it, confirmed in its dialog.
    pub(super) fn retry_failed_computer(&mut self, cx: &mut Context<Self>) {
        if let Some(action) = retry_action(&self.computer.metadata) {
            self.ask_computer_action(action, cx);
            return;
        }
        self.open_computer(cx);
        // A computer whose setup failed is put to sleep after a while; Retry
        // then wakes it, and waking re-runs the interrupted setup.
        if self.availability(cx).sleeping() {
            self.toggle_sleep(cx);
        }
        cx.notify();
    }
    /// The status line's Delete: confirmed in its dialog, like Delete
    /// computer in the menu.
    pub(super) fn delete_failed_computer(&mut self, cx: &mut Context<Self>) {
        self.ask_computer_action(Action::Delete, cx);
    }
    pub(in crate::shell) fn open_computer(&mut self, cx: &mut Context<Self>) {
        if !self.computer.open {
            self.toggle_computer(cx);
        }
    }
    /// Prepare SSH access (this device's key, the computer's sshd, the host
    /// entry), then run `action`.
    /// The menu's recreation (or its retry) when it can run now: what
    /// "Update computer" asks for when this computer is too old for a job.
    pub(super) fn update_computer_action(&self) -> Option<Action> {
        let row = &self.computer.metadata;
        if self.operation.is_some() || self.computer.pending.is_some() {
            return None;
        }
        [Action::RetryRecreate, Action::Recreate]
            .into_iter()
            .find(|action| allowed(row, *action))
    }
    /// Ask to confirm `action` in its dialog. The computer menu closes; the
    /// computer's record is read again so the dialog acts on fresh state.
    pub(super) fn ask_computer_action(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.computer.open {
            self.close_computer(cx);
        }
        self.computer.dialog = Some(action);
        self.computer.error = None;
        self.refresh_computer(cx);
        cx.notify();
    }
    /// Update computer: recreate it onto the newest base (`targetRelease:
    /// "latest"`), the composer's Update computer flow, which follows it to
    /// ready. The menu's Recreate computer keeps the computer's release.
    pub(super) fn update_computer(&mut self, cx: &mut Context<Self>) {
        if self.update_computer_action().is_none() {
            return;
        }
        let started = self
            .composer
            .update(cx, |composer, cx| composer.start_cloud_computer_update(cx));
        if started {
            self.close_computer(cx);
        }
    }
    /// Close the dialog. A request it started keeps running.
    pub(super) fn cancel_computer_action(&mut self, cx: &mut Context<Self>) {
        self.computer.dialog = None;
        cx.notify();
    }
    /// Whether an earlier, different request still waits for its answer.
    pub(super) fn earlier_request(&self, action: Action) -> bool {
        let pending = self.computer.pending.as_ref();
        pending.is_some_and(|pending| pending.action != action)
    }
    /// The dialog's confirm: run its action.
    pub(super) fn run_computer_dialog(&mut self, cx: &mut Context<Self>) {
        if let Some(action) = self.computer.dialog {
            self.computer_action(action, false, cx);
        }
    }
    /// The dialog's Check: read the state of the action's last request.
    pub(super) fn check_computer_dialog(&mut self, cx: &mut Context<Self>) {
        if let Some(action) = self.computer.dialog {
            self.computer_action(action, true, cx);
        }
    }
    /// Whether SSH access is being set up.
    pub(super) fn ssh_busy(&self) -> bool {
        self.computer.ssh_task.is_some()
    }
    pub(super) fn open_ssh(&mut self, action: SshAction, cx: &mut Context<Self>) {
        if self.computer.ssh_task.is_some() {
            return;
        }
        if !self.computer_running(cx) {
            self.computer.ssh_error = Some("Wake the computer to open it over SSH.".into());
            cx.notify();
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            self.apply(super::availability::Event::OpenTools, cx);
            self.computer.ssh_error =
                Some("Connecting to the computer. Try again in a moment.".into());
            cx.notify();
            return;
        };
        let workspace = self.target.workspace.clone();
        let subject = self.target.subject.clone();
        let organization = self.target.organization.clone();
        let port = self.boot.ipc_port;
        self.computer.ssh_error = None;
        self.computer.monitor_connecting = action == SshAction::Monitor;
        if action == SshAction::Monitor {
            self.computer.monitor_missing = false;
            self.computer.desktop_wake = false;
        }
        self.computer.ssh_task = Some(cx.spawn(async move |this, cx| {
            // For Desktop (Poof), prefer the direct raw-binary gateway proxy
            // (no ssh/sshd/ssh-proxy/Base64/JSON/Python video hop). Fall back
            // to SSH only if the guest runtime predates `PoofAttach`.
            if action == SshAction::Monitor {
                let direct_ws = workspace.clone();
                let direct_subject = subject.clone();
                let direct_org = organization.clone();
                let direct = gpui_tokio::Tokio::spawn(cx, async move {
                    super::monitor::Connection::open_direct(
                        port,
                        &direct_ws,
                        &direct_subject,
                        direct_org.as_deref(),
                    )
                    .await
                })
                .await
                .unwrap_or(Err(super::monitor::DirectError::Unsupported));
                match direct {
                    Ok(connection) => {
                        let _ = this.update(cx, |this, cx| {
                            this.computer.ssh_task = None;
                            this.computer.monitor_connecting = false;
                            this.computer.monitor = Some(connection);
                            this.close_computer(cx);
                            cx.notify();
                        });
                        return;
                    }
                    Err(super::monitor::DirectError::Missing) => {
                        let _ = this.update(cx, |this, cx| {
                            this.computer.ssh_task = None;
                            this.computer.monitor_connecting = false;
                            this.computer.monitor_missing = true;
                            this.computer.ssh_error =
                                Some(super::monitor::AttachError::Missing.message().into());
                            cx.notify();
                        });
                        return;
                    }
                    Err(super::monitor::DirectError::Failed(error)) => {
                        let _ = this.update(cx, |this, cx| {
                            this.computer.ssh_task = None;
                            this.computer.monitor_connecting = false;
                            this.computer.ssh_error = Some(error.message().into());
                            cx.notify();
                        });
                        return;
                    }
                    Err(super::monitor::DirectError::Unsupported) => {}
                }
            }
            let result: Result<crate::cloud_ssh::Prepared, String> = async {
                let key = cx
                    .background_executor()
                    .spawn(async { crate::cloud_ssh::ensure_key() })
                    .await?;
                let prepared = gpui_tokio::Tokio::spawn(cx, async move {
                    engine
                        .client()
                        .call(methods::SSH_PREPARE, json!({"publicKey": key}))
                        .await
                })
                .await
                .map_err(|_| "SSH setup was interrupted.".to_string())?
                .map_err(|e| e.to_string())?;
                let user = prepared["user"].as_str().unwrap_or("zuse").to_owned();
                let path = prepared["path"]
                    .as_str()
                    .unwrap_or("/home/zuse/workspace")
                    .to_owned();
                let host_key = prepared["hostKey"].as_str().map(str::to_owned);
                if action == SshAction::Monitor && host_key.is_none() {
                    return Err("Couldn't verify this computer's SSH identity.".into());
                }
                let host_workspace = workspace.clone();
                let host_user = user.clone();
                cx.background_executor()
                    .spawn(async move {
                        if let Some(host_key) = host_key {
                            crate::cloud_ssh::pin_host_key(&host_workspace, &host_key)?;
                        }
                        crate::cloud_ssh::install_host(&host_workspace, &host_user, port)
                    })
                    .await?;
                Ok(crate::cloud_ssh::Prepared {
                    host: crate::cloud_ssh::host_alias(&workspace),
                    user,
                    path,
                })
            }
            .await;
            let monitor = if action == SshAction::Monitor {
                if let Ok(prepared) = &result {
                    let host = prepared.host.clone();
                    Some(
                        gpui_tokio::Tokio::spawn(cx, async move {
                            super::monitor::Connection::open(&host).await
                        })
                        .await
                        .unwrap_or(Err(super::monitor::AttachError::Failed)),
                    )
                } else {
                    None
                }
            } else {
                None
            };
            let _ = this.update(cx, |this, cx| {
                this.computer.ssh_task = None;
                this.computer.monitor_connecting = false;
                match result {
                    Ok(prepared) => {
                        this.computer.ssh = Some(prepared.clone());
                        match action {
                            SshAction::Monitor => match monitor.expect("Monitor SSH handshake") {
                                Ok(connection) => {
                                    this.computer.monitor = Some(connection);
                                    this.close_computer(cx);
                                }
                                Err(error) => {
                                    this.computer.monitor_missing =
                                        error == super::monitor::AttachError::Missing;
                                    this.computer.ssh_error = Some(error.message().into());
                                }
                            },
                            SshAction::Copy => {
                                cx.write_to_clipboard(ClipboardItem::new_string(format!(
                                    "ssh {}",
                                    prepared.host
                                )));
                                crate::toast::show(
                                    cx,
                                    crate::toast::ToastKind::Success,
                                    "SSH command copied",
                                );
                                this.close_computer(cx);
                            }
                            SshAction::Terminal => {
                                let command = crate::cloud_ssh::terminal_command(&prepared);
                                launch_reporting(
                                    "Terminal",
                                    move || crate::cloud_ssh::open_terminal(&command),
                                    cx,
                                );
                                this.close_computer(cx);
                            }
                            SshAction::Open(target) => {
                                launch_reporting(
                                    target.app.label(),
                                    move || crate::shell::ssh_open::open(&target, &prepared),
                                    cx,
                                );
                                this.close_computer(cx);
                            }
                        }
                    }
                    Err(error) => this.computer.ssh_error = Some(error),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    pub(super) fn render_computer(&mut self, cx: &mut Context<Self>) -> AnyElement {
        /// The width of a reading's load bar.
        const COMPUTER_LOAD_BAR_WIDTH: f32 = 36.;
        self.watch_sync(cx);
        let theme = Theme::of(cx).for_popup();
        let row = self.computer.metadata.clone();
        let busy = self.operation.is_some();
        let summary = self.computer_summary(cx);
        let running = matches!(summary.tone, Tone::Running);
        if running && self.computer.page == Page::Summary {
            self.want_resources(cx);
        }
        let card = environment_card::card(environment_card::Inputs {
            summary: &summary,
            row: &row,
            config: &self.config,
            resources: &self.computer.resources,
            now: chrono::Utc::now(),
            restart_allowed: !busy
                && self.computer.pending.is_none()
                && allowed(&row, Action::Restart),
        });
        // One summary row: icon, label, then the value pushed to the end.
        let detail = |id: &'static str, label: &'static str, glyph: &'static str| {
            div()
                .id(id)
                .px(px(8.))
                .h(px(28.))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    icon(glyph)
                        .size(px(14.))
                        .flex_none()
                        .text_color(theme.text_muted),
                )
                .child(div().flex_none().child(label))
        };
        let value = || {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(6.))
                .text_color(theme.text_muted)
        };
        let text = |value: String| div().min_w_0().truncate().child(SensitiveText::new(value));
        let dot = |tone: Tone| {
            div()
                .flex_none()
                .size(px(6.))
                .rounded_full()
                .bg(tone.color(&theme))
        };

        // Title, and every other action behind the overflow button.
        let mut menu = div()
            .id("native-computer-panel")
            .flex()
            .flex_col()
            .text_size(crate::typography::text_xs())
            .child(
                div()
                    .pl(px(8.))
                    .pr(px(2.))
                    .pt(px(2.))
                    .pb(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::typography::text_sm())
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(SensitiveText::new(self.title.clone())),
                    )
                    .child(
                        div()
                            .id("computer-more")
                            .debug_selector(|| "computer-more".into())
                            .flex_none()
                            .size(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(|el| el.bg(theme.element_hover))
                            .role(gpui::Role::Button)
                            .aria_label("More computer actions")
                            .tip("More")
                            .child(
                                icon(icons::MORE_HORIZONTAL)
                                    .size(px(14.))
                                    .text_color(theme.text_muted),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.computer.page = Page::More;
                                cx.notify();
                            })),
                    ),
            );

        // Who and what: repository, created, setup.
        if let Some(repository) = card.repository.clone() {
            let mut name = value().child(text(repository.name));
            if let Some(url) = repository.url {
                name = name.child(
                    div()
                        .id("computer-repository-link")
                        .flex_none()
                        .size(px(18.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .cursor_pointer()
                        .hover(|el| el.bg(theme.element_hover))
                        .tip("Open repository")
                        .child(
                            icon(icons::ARROW_UP_RIGHT)
                                .size(px(12.))
                                .text_color(theme.text_muted),
                        )
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                );
            }
            menu =
                menu.child(detail("computer-repository", "Repository", icons::FOLDER).child(name));
        }
        if let Some(created) = card.created.clone() {
            let mut created_row = detail("computer-created", "Created", icons::CLOCK_CIRCLE)
                .child(value().child(text(created.relative)));
            if let Some(exact) = created.exact {
                created_row = created_row.tip(exact);
            }
            menu = menu.child(created_row);
        }
        if let Some((label, tone)) = card.setup {
            menu = menu.child(
                detail("computer-setup", "Setup", icons::PR_REPAIR).child(
                    value()
                        .when(tone == Tone::Failed, |el| el.text_color(theme.danger))
                        .child(text(label.to_owned())),
                ),
            );
        }

        // The machine: where it runs, its state, and what it is using.
        let mut status = value();
        if let Some(action) = card.action {
            let enabled = self.computer.execution_controls_enabled()
                && (action == StatusAction::Wake || !busy);
            status = status.child(
                div()
                    .id("computer-status-action")
                    .flex_none()
                    .h(px(20.))
                    .px(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .opacity(if enabled { 1. } else { 0.45 })
                    .hover(|el| el.bg(theme.element_hover).text_color(theme.text))
                    .role(gpui::Role::Button)
                    .child(
                        icon(match action {
                            StatusAction::Restart => icons::RESTART,
                            StatusAction::Wake => icons::ACTION_PLAY,
                        })
                        .size(px(12.))
                        .text_color(theme.text_muted),
                    )
                    .child(action.label())
                    .on_click(cx.listener(move |this, _, _, cx| match action {
                        StatusAction::Restart => this.ask_computer_action(Action::Restart, cx),
                        StatusAction::Wake => this.toggle_sleep(cx),
                    })),
            );
        }
        status = match summary.step {
            // Updating: a spinner, and where it is.
            Some(step) => status
                .child(crate::loaders::mini_mono_spinner(
                    "computer-status-spinner",
                    2.,
                    theme.text_muted,
                    cx.entity_id(),
                    cx,
                ))
                .child(text(format!("{} · {step}", card.status))),
            None => status.child(dot(card.tone)).child(card.status),
        };
        let mut status_row =
            detail("computer-status", "Status", icons::CLOUD_ACTIVITY).child(status);
        if let Some(wake) = card.last_wake.clone() {
            status_row = status_row.tip(wake);
        }
        // The rows by the submenu rows close an open submenu on hover.
        let level = super::open_menu::level();
        let mut plain = super::open_menu::PLAIN_ROWS..;
        menu = menu
            .child(popover::menu_separator())
            .child(
                level.item(
                    plain.next().unwrap_or_default(),
                    detail("computer-environment", "Environment", icons::CLOUD)
                        .child(value().child(text(card.environment.clone()))),
                    cx,
                ),
            )
            .child(level.item(plain.next().unwrap_or_default(), status_row, cx));
        if let Some(startup) = card.startup.clone() {
            let startup_row = detail("computer-startup", "Startup", icons::CLOCK_CIRCLE).child(
                value()
                    .child(crate::loaders::mini_mono_spinner(
                        "computer-startup-spinner",
                        2.,
                        theme.text_muted,
                        cx.entity_id(),
                        cx,
                    ))
                    .child(text(startup)),
            );
            menu = menu.child(level.item(plain.next().unwrap_or_default(), startup_row, cx));
        }
        // Live readings carry a small dithered load bar before the value.
        let load = super::load::machine_load(&self.computer.resources);
        for (id, label, glyph, reading, fraction) in [
            (
                "computer-cpu",
                "CPU",
                icons::CLOUD_CPU,
                card.cpu.clone(),
                load.cpu,
            ),
            (
                "computer-memory",
                "Memory",
                icons::CLOUD_MEMORY,
                card.memory.clone(),
                load.memory,
            ),
            (
                "computer-disk",
                "Disk",
                icons::HARD_DRIVE,
                card.disk.clone(),
                load.disk,
            ),
            (
                "computer-size",
                "Size",
                icons::MONITOR,
                card.size.clone(),
                None,
            ),
        ] {
            if let Some(reading) = reading {
                let bar = fraction.map(|fraction| {
                    crate::dither_bar::load_bar(fraction, &theme).w(px(COMPUTER_LOAD_BAR_WIDTH))
                });
                let reading_row =
                    detail(id, label, glyph).child(value().children(bar).child(text(reading)));
                menu = menu.child(level.item(plain.next().unwrap_or_default(), reading_row, cx));
            }
        }

        let link_github = needs_github_link(&row);
        if let Some((title, detail)) = issue(&row) {
            menu = menu.child(popover::menu_separator()).child(
                div()
                    .px(px(8.))
                    .py(px(6.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(div().text_color(theme.danger).child(title))
                    .child(div().text_color(theme.text_muted).child(detail)),
            );
            menu = menu.child(if link_github {
                popover::menu_row(&theme, false, "computer-link-github")
                    .id("computer-link-github")
                    .child(
                        icon(icons::SITE_GITHUB)
                            .size(px(14.))
                            .text_color(theme.text_muted),
                    )
                    .child("Link GitHub")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.close_computer(cx);
                        window.dispatch_action(Box::new(LinkGithub), cx)
                    }))
            } else {
                popover::menu_row(&theme, false, "computer-setup-settings")
                    .id("computer-setup-settings")
                    .child(
                        icon(icons::SETTINGS)
                            .size(px(14.))
                            .text_color(theme.text_muted),
                    )
                    .child("Open Cloud settings")
                    .on_click(cx.listener(|_, _, window, cx| {
                        window.dispatch_action(Box::new(OpenCloudSettings), cx)
                    }))
            });
        }

        // Every action lives on the "More" page.
        let mut more_rows: Vec<AnyElement> = Vec::new();
        let lifecycle_enabled = !busy && self.computer.execution_controls_enabled();
        // While the server sets it up it takes neither, so neither is here.
        let starting = crate::state::Lifecycle::of_row(&row) == crate::state::Lifecycle::Starting;
        let label = if summary.sleeping {
            Some("Wake computer")
        } else if !self.ready(cx) {
            (!starting).then_some("Reconnect")
        } else {
            summary.can_sleep.then_some("Put computer to sleep")
        };
        if let Some(label) = label {
            more_rows.push(
                popover::menu_row(&theme, false, "native-cloud-lifecycle")
                    .id("native-cloud-lifecycle")
                    .debug_selector(|| "native-cloud-lifecycle".into())
                    .opacity(if lifecycle_enabled { 1. } else { 0.45 })
                    .child(
                        icon(if summary.sleeping {
                            icons::ACTION_PLAY
                        } else {
                            icons::MOON
                        })
                        .size(px(14.))
                        .text_color(theme.text_muted),
                    )
                    .child(label)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_sleep(cx)))
                    .into_any_element(),
            );
        }
        if editable(&row) && !busy && self.ready(cx) && self.computer.execution_controls_enabled() {
            more_rows.push(
                popover::menu_row(&theme, false, "computer-stop-agent")
                    .id("computer-stop-agent")
                    .child(icon(icons::STOP).size(px(14.)).text_color(theme.text_muted))
                    .child("Stop agent")
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.operation.is_none()
                            && this.ready(cx)
                            && this.computer.execution_controls_enabled()
                        {
                            this.composer
                                .update(cx, |composer, cx| composer.interrupt_selected(cx));
                        }
                    }))
                    .into_any_element(),
            );
        }

        if settings::cloud_desktop_enabled(cx) {
            more_rows.push(
                popover::menu_row(&theme, false, "computer-monitor")
                    .id("computer-monitor")
                    .child("Open Desktop")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_computer(cx);
                        cx.emit(CloudConversationEvent::Desktop);
                    }))
                    .into_any_element(),
            );
        }
        // SSH, while the computer runs: the row opens a terminal; hovering
        // it or its chevron lists every way in beside the menu.
        let ssh_busy = self.computer.ssh_task.is_some();
        let host = crate::cloud_ssh::host_alias(&self.target.workspace);
        let ssh_body = div()
            .id("computer-ssh-open")
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(10.))
            .role(gpui::Role::Button)
            .aria_label("Open via SSH")
            .tip(format!(
                "Open a terminal over SSH. Adds the host {host} to your SSH config."
            ))
            .child(
                icon(icons::TERMINAL)
                    .size(px(14.))
                    .flex_none()
                    .text_color(theme.text_muted),
            )
            .child(div().min_w_0().truncate().child(if ssh_busy {
                "Setting up SSH…"
            } else {
                "Open via SSH"
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                // The row's own click; the chevron opens the list.
                cx.stop_propagation();
                if running {
                    this.open_ssh(SshAction::Terminal, cx);
                }
            }));
        menu = menu.child(self.submenu_row(
            super::open_menu::Kind::Ssh,
            "computer-ssh",
            ssh_body.into_any_element(),
            running,
            &theme,
            cx,
        ));
        if let Some(error) = self.computer.ssh_error.clone() {
            menu = menu.child(
                div()
                    .px(px(8.))
                    .pb(px(4.))
                    .text_color(theme.danger)
                    .child(SensitiveText::new(error)),
            );
        }

        // This chat in the user's own checkout here, and moving it to a
        // device.
        menu = menu
            .child(popover::menu_separator())
            .children(self.render_checkout_rows(&theme, cx))
            .children(self.render_handoff_rows(&theme, cx));

        // Repair and removal.
        let mut repair = Vec::new();
        for action in [
            Action::RetryStart,
            Action::RetryRestart,
            Action::RetryRecreate,
            Action::Continue,
            Action::Discard,
            Action::Restart,
            Action::Recreate,
            Action::Delete,
        ] {
            if !busy && self.computer.pending.is_none() && allowed(&row, action) {
                let danger = action == Action::Delete;
                repair.push(
                    popover::menu_row(&theme, false, format!("computer-{action:?}"))
                        .id(SharedString::from(format!("computer-{action:?}")))
                        .when(danger, |row| row.text_color(theme.danger))
                        .child(
                            icon(match action {
                                Action::Delete => icons::TRASH_BIN_MINIMALISTIC,
                                Action::Recreate | Action::RetryRecreate => icons::REFRESH,
                                _ => icons::RESTART,
                            })
                            .size(px(14.))
                            .text_color(if danger {
                                theme.danger
                            } else {
                                theme.text_muted
                            }),
                        )
                        .child(action.label())
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.ask_computer_action(action, cx)),
                        )
                        .into_any_element(),
                );
            }
        }
        for action in [Action::Restart, Action::Recreate] {
            let operation = &row[action.summary()];
            if operation["operationId"].is_string() && !busy {
                let phase = operation["state"].as_str().unwrap_or("checking");
                repair.push(
                    popover::menu_row(&theme, false, format!("check-{action:?}"))
                        .id(SharedString::from(format!("check-{action:?}")))
                        .child(
                            icon(icons::REFRESH)
                                .size(px(14.))
                                .text_color(theme.text_muted),
                        )
                        .child(
                            div()
                                .flex_1()
                                .child(format!("Check {}", action.label().to_lowercase())),
                        )
                        .child(div().text_color(theme.text_muted).child(phase.to_owned()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            // The check runs and reports in the action's dialog.
                            this.ask_computer_action(action, cx);
                            this.check_computer_dialog(cx);
                        }))
                        .into_any_element(),
                );
            }
        }
        if let Some(pending) = self.computer.pending.clone().filter(|_| !busy) {
            repair.push(
                popover::menu_row(&theme, false, "computer-retry-original")
                    .id("computer-retry-original")
                    .child(
                        icon(icons::REFRESH)
                            .size(px(14.))
                            .text_color(theme.text_muted),
                    )
                    .child("Retry original request")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.computer_action(pending.action, false, cx)
                    }))
                    .into_any_element(),
            );
        }
        repair.push(
            popover::menu_row(&theme, false, "computer-refresh")
                .id("computer-refresh")
                .child(
                    icon(icons::REFRESH)
                        .size(px(14.))
                        .text_color(theme.text_muted),
                )
                .child("Refresh status")
                .on_click(cx.listener(|this, _, _, cx| this.refresh_computer(cx)))
                .into_any_element(),
        );
        if self.computer.page == Page::More {
            // The "More" page replaces the summary page: a way back, then
            // the actions, then whatever they report.
            menu = div()
                .id("native-computer-more")
                .flex()
                .flex_col()
                .text_size(crate::typography::text_xs())
                .child(
                    popover::menu_row(&theme, false, "computer-more-back")
                        .id("computer-more-back")
                        .child(
                            icon(icons::ALT_ARROW_LEFT)
                                .size(px(14.))
                                .text_color(theme.text_muted),
                        )
                        .child(
                            div()
                                .flex_1()
                                .text_color(theme.text_muted)
                                .child("Computer"),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.computer.page = Page::Summary;
                            cx.notify();
                        })),
                )
                .child(popover::menu_separator())
                .children(more_rows)
                .child(popover::menu_separator())
                .children(repair);
        }
        if busy {
            menu = menu.child(
                div()
                    .px(px(8.))
                    .py(px(4.))
                    .text_color(theme.text_muted)
                    .child("Request in progress…"),
            );
        }
        // The connection's health, as the strip says it: never a one-off
        // failed read.
        if let Some(notice) = self.connection_notice(cx) {
            menu = menu.child(
                div()
                    .px(px(8.))
                    .py(px(4.))
                    .text_color(theme.text_muted)
                    .child(notice.text()),
            );
        }
        if let Some(error) = &self.computer.error {
            menu = menu.child(
                div()
                    .px(px(8.))
                    .py(px(4.))
                    .text_color(theme.danger)
                    .child(SensitiveText::new(error.clone())),
            );
        }
        if self.computer.logs.is_object() {
            let output = format!(
                "{}\n{}",
                self.computer.logs["stdout"].as_str().unwrap_or_default(),
                self.computer.logs["stderr"].as_str().unwrap_or_default()
            )
            .chars()
            .take(16_384)
            .collect::<String>();
            if !output.trim().is_empty() {
                menu = menu.child(popover::menu_separator()).child(
                    div()
                        .id("computer-setup-output")
                        .mx(px(8.))
                        .my(px(4.))
                        .max_h(px(140.))
                        .overflow_y_scroll()
                        .font_family("Geist Mono")
                        .text_size(px(11.))
                        .text_color(theme.text_muted)
                        .child(SensitiveText::new(output)),
                );
            }
        }
        menu.into_any_element()
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_update_reads_as_its_step() {
        let row = |phase: &str, code: &str| json!({"statusCode":code,"computerRecreation":{"operationId":"op","state":phase}});
        assert_eq!(updating_step(&row("quiescing", "")), Some(BACKING_UP));
        assert_eq!(
            updating_step(&row("capturing", "archive-uploading")),
            Some(BACKING_UP)
        );
        assert_eq!(updating_step(&row("retiring", "")), Some(CREATING));
        assert_eq!(updating_step(&row("restoring", "")), Some(RESTORING));
        for done in ["ready", "cancelled", "attention-required"] {
            assert_eq!(updating_step(&row(done, "")), None, "{done}");
        }
        assert_eq!(updating_step(&json!({"state":"paused"})), None);
        let repair = |phase: &str| json!({"runtimeRepair":{"operationId":"op","state":phase}});
        assert_eq!(
            updating_step(&repair("stopping")),
            Some("Restarting runtime…")
        );
        assert_eq!(
            updating_step(&repair("waiting-for-runtime")),
            Some("Starting runtime…")
        );
        assert_eq!(updating_step(&repair("failed")), None);
    }
    #[gpui::test]
    fn runtime_restart_detaches_execution_without_erasing_cloud_history(
        cx: &mut gpui::TestAppContext,
    ) {
        let state = cx.new(|_| AppState::new());
        state.update(cx, |state, cx| {
            state.selected_chat = Some("cloud-session".into());
            let entry = zuse_model::SessionMessageEntry {
                id: "saved-message".into(),
                role: zuse_model::MessageRole::User,
                parts: vec![zuse_model::MessagePart::Text {
                    id: "text".into(),
                    text: "Keep this saved message".into(),
                }],
                created_at: 1,
                device_id: "cloud".into(),
                status: None,
                continuation_of: None,
                duration_ms: None,
            };
            state.transcript = vec![entry.clone()];
            state.push_echo("cloud-session", entry);
            state.detach_cloud_conversation_execution(cx);
            assert_eq!(state.selected_chat.as_deref(), Some("cloud-session"));
            assert_eq!(state.transcript[0].id, "saved-message");
            assert_eq!(state.pending_echoes()[0].id, "saved-message");
            assert!(state.engine().is_none());
            assert!(matches!(state.connection, ConnectionStatus::Connecting));
        });
    }
    #[test]
    fn computer_actions_require_server_permission_and_real_capabilities() {
        let mut row = json!({"state":"setup","taskCommandCanEdit":true,"runtimeRepairCanEdit":true,"runtimeRepairAvailable":true});
        assert!(allowed(&row, Action::Restart));
        assert!(!allowed(&row, Action::Recreate));
        row["runtimeRepair"] = json!({"operationId":"repair","state":"starting"});
        assert!(!allowed(&row, Action::Restart));
        assert!(!allowed(&row, Action::Recreate));
        row["state"] = json!("deleted");
        assert!(!allowed(&row, Action::Delete));
        assert!(!allowed(&json!({"state":"ready"}), Action::Restart));
    }
    #[test]
    fn original_request_scope_and_identity_survive_retry_and_status_is_read_only() {
        let scope = json!({"workspaceId":"task","expectedAccountId":"owner","expectedOrganizationId":"org"});
        let row = json!({"runtimeRepair":{"operationId":"original"}});
        let first = request(scope.clone(), Action::Restart, "same-key", &row, false).unwrap();
        assert_eq!(
            first,
            request(scope.clone(), Action::Restart, "same-key", &row, false).unwrap()
        );
        assert_eq!(first["workspaceId"], "task");
        assert_eq!(first["expectedAccountId"], "owner");
        assert_eq!(first["expectedOrganizationId"], "org");
        let check = request(scope, Action::Restart, "ignored", &row, true).unwrap();
        assert_eq!(check["action"], "status");
        assert_eq!(check["operationId"], "original");
        assert!(check.get("idempotencyKey").is_none());
        let retry = request(
            json!({"workspaceId":"task"}),
            Action::RetryRestart,
            "unused",
            &row,
            false,
        )
        .unwrap();
        assert_eq!(retry["operationId"], "original");
        assert_eq!(retry["action"], "retry");
        assert!(retry.get("idempotencyKey").is_none());
    }

    /// The provider had no computer to give and the server stopped asking
    /// (its row stays on `provisioning`): every place says so and offers
    /// another try of that same start, which is no restart: there is no
    /// computer yet. A code this app doesn't know reads as a plain failure.
    #[test]
    fn a_computer_that_could_not_be_given_says_so_and_is_asked_for_again() {
        use zuse_protocol::interns::ComputerStatus;
        let mut row = json!({"workspaceId":"task","state":"provisioning","desiredState":"ready",
            "statusCode":"cloud_provider_rejected","taskCommandCanEdit":true,
            "runtimeRepairCanEdit":true,"runtimeRepairAvailable":false,
            "allocationRecovery":{"operationId":"start-1","state":"rejected",
                "errorCode":"cloud_provider_rejected","reason":"no-computer",
                "message":"No computer is available right now. Try again in a few minutes.",
                "retryAvailable":true,"rejectedAt":7}});
        let (title, detail) = issue(&row).expect("a reason");
        assert_eq!(title, "No computer is available right now");
        assert!(
            detail.starts_with("Try again in a few minutes."),
            "{detail}"
        );
        assert_eq!(ComputerStatus::of(&row), Some(ComputerStatus::Failed));
        assert_eq!(
            crate::state::Lifecycle::of_row(&row),
            crate::state::Lifecycle::Failed
        );
        let chat = zuse_viewport::cloud_preparation_progress(&row, false);
        assert!(!chat.busy, "the chat says it too");
        assert_eq!(chat.title, title);
        // The chat's Retry and the Intern page's ask for the same start.
        let action = retry_action(&row).expect("Retry");
        let scope = json!({"workspaceId":"task","expectedAccountId":"owner"});
        let asked = json!({"workspaceId":"task","expectedAccountId":"owner",
            "operationId":"start-1","commandId":"key"});
        assert_eq!(action.method(), methods::CLOUD_ALLOCATION_RETRY);
        assert_eq!(
            request(scope.clone(), action, "key", &row, false),
            Some(asked.clone())
        );
        let retry = setup_retry(scope, "key", &row).expect("Retry on the page");
        assert_eq!(retry.method, methods::CLOUD_ALLOCATION_RETRY);
        assert_eq!(retry.params, asked);
        // Who may not ask reads the reason alone.
        row["allocationRecovery"]["retryAvailable"] = json!(false);
        assert_eq!(retry_action(&row), None);
        assert!(issue(&row).is_some());
        // Another reason, or a code nobody here knows: a plain sentence.
        row["allocationRecovery"]["reason"] = json!("another-word");
        let unknown = [
            row,
            json!({"state":"failed","statusCode":"a_new_code"}),
            json!({"state":"error","statusCode":"a_new_code"}),
            json!({"state":"setup","preparation":{"repository":{"state":"failed",
                "errorCode":"a_new_code"}}}),
        ];
        for row in unknown {
            let (title, detail) = issue(&row).unwrap_or_else(|| panic!("silent: {row}"));
            for text in [title, detail] {
                assert!(!text.is_empty() && !text.contains('_') && !text.contains("another-word"));
            }
        }
    }

    #[test]
    fn an_unlinked_github_asks_to_link_it() {
        let failed = |code: &str| json!({"state":"failed","statusCode":code});
        for code in [
            "github_user_reconnect_required",
            "github_user_connection_required",
        ] {
            assert_eq!(
                issue(&failed(code)),
                Some((
                    zuse_viewport::CLOUD_GITHUB_LINK_TITLE,
                    zuse_viewport::CLOUD_GITHUB_LINK_DETAIL
                ))
            );
            assert!(needs_github_link(&failed(code)));
        }
        // Reported on the repository step instead of the computer.
        let step = json!({"state":"failed","preparation":{"repository":{
            "state":"failed","errorCode":"github_user_reconnect_required"}}});
        assert!(needs_github_link(&step));
        // Access an admin grants on GitHub keeps the general message.
        let denied = failed("github_repository_access_denied");
        assert!(!needs_github_link(&denied));
        assert_eq!(
            issue(&denied).map(|(title, _)| title),
            Some("Repository setup needs attention")
        );
    }
}
