//! Commands a cloud chat runs on the owner's computers. The computer the
//! owner types on is used automatically, and their other enrolled online
//! computers are available without attaching anything. Every command asks
//! first: its approval replaces the composer the way a local permission
//! prompt does. Running commands appear in the transcript.
//!
//! In a shared workspace chat each member's messages run on their own
//! computers: this computer sees and approves only its person's requests,
//! and the transcript names a teammate's computer ("Bruno's MacBook").
use super::*;
use crate::composer::tray::{TrayPill, TrayTone, tray_text_action};
use crate::state::change_feed::read_frame;
use crate::{icons, popover};
use gpui::AnyElement;
use serde::Deserialize;
use serde_json::{Value, json};

/// Requests refresh this often while one is waiting or running, or the
/// chat's agent is working.
const FAST_POLL: Duration = Duration::from_millis(2500);
/// Otherwise every fourth round (about every 10 s).
const IDLE_EVERY: u32 = 4;
/// The account's computers and the chat's primary, about every 15 s.
const SLOW_EVERY: u32 = 6;
/// All of it while the account feed is up and names each change: every minute.
const LIVE_EVERY: u32 = 24;
/// Background reads that keep failing back off up to this long between tries.
const BACKOFF_CAP: Duration = Duration::from_secs(30);
/// A read failure is only worth a notice once it has lasted this long and
/// repeated this often: a network blip, a laptop waking up or the account's
/// short renewal cooldown all clear up on their own well before.
const SUSTAINED_FOR: Duration = Duration::from_secs(60);
const SUSTAINED_FAILURES: u32 = 3;

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct BridgeStatus {
    pub state: String,
    pub device_id: Option<String>,
    pub name: Option<String>,
    pub error: Option<String>,
    pub running: usize,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct Computer {
    pub device_id: String,
    pub name: String,
    pub platform: String,
    pub connected: bool,
    pub always_allowed: bool,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct Pending {
    pub id: String,
    pub device_id: String,
    pub computer_name: String,
    pub os_user: String,
    pub shell: String,
    pub cwd: String,
    pub command: String,
    pub timeout_ms: u64,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct Run {
    pub id: String,
    pub device_id: String,
    pub state: String,
}

/// A teammate's command in a shared chat: the computer it ran on and whose
/// it is, as the server names them (never an email).
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct TeammateRun {
    pub id: String,
    pub device_id: String,
    pub computer: String,
    pub platform: String,
    pub owner_name: String,
}

/// The account's computers by enrollment ID, and the computer the chat in
/// front runs on by default. Transcript rows name a command's computer
/// from here. In a shared chat, `teammates` are the other members'
/// commands, and `mine` the commands this person's computers ran.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ComputerDirectory {
    pub computers: Vec<Computer>,
    pub primary: Option<String>,
    pub shared: bool,
    pub teammates: Vec<TeammateRun>,
    pub mine: Vec<(String, String)>,
}
impl gpui::Global for ComputerDirectory {}
impl ComputerDirectory {
    /// Resolve either tool selector: an enrollment ID or a computer name.
    /// No selector means the computer the owner types on.
    pub(crate) fn label(&self, device: Option<&str>) -> Option<(String, &'static str)> {
        let id = device.or(self.primary.as_deref())?.trim();
        let computer = self
            .computers
            .iter()
            .find(|c| c.device_id == id)
            .or_else(|| {
                let mut named = self
                    .computers
                    .iter()
                    .filter(|c| c.name.trim().eq_ignore_ascii_case(id));
                let computer = named.next()?;
                named.next().is_none().then_some(computer)
            })?;
        Some((computer.name.clone(), platform_icon(&computer.platform)))
    }

    /// Use the server's request receipt to identify a command's computer.
    pub(crate) fn label_for(
        &self,
        device: Option<&str>,
        request: Option<&str>,
    ) -> Option<(String, &'static str)> {
        if let Some(id) = request {
            if let Some(run) = self.teammates.iter().find(|run| run.id == id) {
                return Some((
                    format!("{}'s {}", run.owner_name, run.computer),
                    platform_icon(&run.platform),
                ));
            }
            let (_, enrollment) = self.mine.iter().find(|(request, _)| request == id)?;
            return self.label(Some(enrollment));
        }
        // Before a workspace request returns, its computer may belong to
        // any sender. A personal chat can still preview its default.
        if !self.shared {
            return self.label(device);
        }
        None
    }
}

/// A laptop for macOS, a desktop for the others.
pub(crate) fn platform_icon(platform: &str) -> &'static str {
    match platform {
        "macos" => icons::LAPTOP,
        _ => icons::MONITOR,
    }
}

/// The cloud chat these requests belong to, and its workspace (none for
/// a personal chat).
#[derive(Clone)]
struct Scope {
    controller: crate::state::Controller,
    subject: String,
    organization: Option<String>,
    workspace: String,
    chat: String,
}
impl Scope {
    fn key(&self) -> (String, Option<String>, String, String) {
        (
            self.subject.clone(),
            self.organization.clone(),
            self.workspace.clone(),
            self.chat.clone(),
        )
    }
    fn params(&self, action: &str) -> Value {
        json!({"expectedAccountId":self.subject,"expectedOrganizationId":self.organization,
            "workspaceId":self.workspace,"chatId":self.chat,"action":action})
    }
}

#[derive(Default)]
pub(in crate::composer) struct State {
    scope: Option<Scope>,
    /// Bumped on every scope change; replies for an older one are dropped.
    generation: u64,
    poll: Option<Task<()>>,
    actions: Vec<Task<()>>,
    pub(crate) computers: Vec<Computer>,
    pub(crate) primary: Option<String>,
    pub(crate) pending: Vec<Pending>,
    pub(crate) runs: Vec<Run>,
    /// Teammates' commands in a shared chat.
    pub(crate) teammates: Vec<TeammateRun>,
    /// Decided here and waiting for the server to agree.
    decided: HashSet<String>,
    stopping: HashSet<String>,
    /// Unknown outcomes the owner has dismissed on this computer.
    dismissed: HashSet<String>,
    /// An action the owner took here failed; shown right away.
    error: Option<String>,
    /// How the background reads are doing; shown only once a failure lasts.
    reads: ReadHealth,
    /// This computer's connector ("Use this computer from cloud chats") is on.
    bridge_on: bool,
}

/// Consecutive background read failures: when they began, the latest
/// reason, and whether the owner dismissed the notice for this stretch.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct ReadHealth {
    failures: u32,
    since: Option<Instant>,
    last: Option<String>,
    dismissed: bool,
}
impl ReadHealth {
    /// One refresh finished; `failure` is why a read in it failed.
    fn record(&mut self, failure: Option<String>, now: Instant) {
        match failure {
            None => *self = Self::default(),
            Some(reason) => {
                self.failures = self.failures.saturating_add(1);
                self.since.get_or_insert(now);
                self.last = Some(reason);
            }
        }
    }
    /// How long to wait before the next background read: the normal cadence
    /// while healthy, doubled for each failure up to [`BACKOFF_CAP`].
    fn delay(&self) -> Duration {
        match self.failures {
            0 => FAST_POLL,
            n => FAST_POLL.saturating_mul(1 << n.min(8)).min(BACKOFF_CAP),
        }
    }
    fn signed_out(&self) -> bool {
        self.last.as_deref() == Some(zuse_protocol::cloud::SESSION_SIGNED_OUT)
    }
    /// The failure has outlasted every transient cause. A lost sign-in can't
    /// fix itself, so it only waits for a second read to agree.
    fn sustained(&self, now: Instant) -> bool {
        if self.dismissed {
            return false;
        }
        if self.signed_out() {
            return self.failures >= 2;
        }
        self.failures >= SUSTAINED_FAILURES
            && self
                .since
                .is_some_and(|since| now.saturating_duration_since(since) >= SUSTAINED_FOR)
    }
}

/// The notice a lasting read failure shows.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ReadNotice {
    /// The account service or the cloud keeps being unreachable.
    Unreachable,
    /// The saved sign-in is gone; only signing in again helps.
    SignedOut,
    /// The cloud keeps answering with this error.
    Failing(String),
}
impl ReadNotice {
    fn text(&self) -> String {
        match self {
            Self::Unreachable => {
                "Can't reach Zuse Cloud, so this chat's computer requests may be late. Retrying."
                    .to_owned()
            }
            Self::SignedOut => {
                "Your Zuse sign-in ended. Sign in again to get this chat's computer requests."
                    .to_owned()
            }
            Self::Failing(reason) => {
                format!("Couldn't check this chat's computer requests: {reason}")
            }
        }
    }
}

impl State {
    /// Whether a read failure concerns the owner at all: this computer takes
    /// cloud commands, or the chat has a request waiting or running.
    fn relevant(&self) -> bool {
        self.bridge_on || self.busy()
    }

    /// The notice for a lasting read failure that concerns the owner.
    pub(crate) fn read_notice(&self, now: Instant) -> Option<ReadNotice> {
        if !self.relevant() || !self.reads.sustained(now) {
            return None;
        }
        let reason = self.reads.last.clone()?;
        Some(if self.reads.signed_out() {
            ReadNotice::SignedOut
        } else if reason == zuse_protocol::cloud::SESSION_RENEWAL_UNAVAILABLE
            || unreachable(&reason)
        {
            ReadNotice::Unreachable
        } else {
            ReadNotice::Failing(reason)
        })
    }

    /// A request is waiting for the owner or a command is running.
    fn busy(&self) -> bool {
        !self.pending.is_empty()
            || self
                .runs
                .iter()
                .any(|run| matches!(run.state.as_str(), "pending" | "approved" | "running"))
    }
    /// Requests still waiting for a decision here, oldest first.
    fn waiting(&self) -> Vec<&Pending> {
        self.pending
            .iter()
            .filter(|p| !self.decided.contains(&p.id))
            .collect()
    }
}

/// What one refresh read; `None` fields were not part of it.
#[derive(Default)]
struct Fetched {
    computers: Option<Vec<Computer>>,
    primary: Option<Option<String>>,
    pending: Option<Vec<Pending>>,
    runs: Option<Vec<Run>>,
    teammates: Option<Vec<TeammateRun>>,
    bridge_on: Option<bool>,
    /// Why a read failed; `None` when every read made succeeded.
    error: Option<String>,
}

/// The local engine or the network dropped the call, so it never reached
/// the cloud: the same test every cloud surface uses.
use crate::state::connection_health::unreachable_error as unreachable;

async fn fetch(scope: Scope, slow: bool, requests: bool) -> Fetched {
    let client = scope.controller.client();
    let mut out = Fetched::default();
    let call = |action: &str| client.call("CloudComputerControl", scope.params(action));
    if slow {
        match call("list").await {
            Ok(rows) => out.computers = serde_json::from_value(rows).ok(),
            Err(error) => out.error = Some(error.to_string()),
        }
        if let Ok(primary) = call("primary").await {
            out.primary = Some(primary["deviceId"].as_str().map(str::to_owned));
        }
        // Local only: whether this computer takes cloud commands at all.
        if let Ok(status) = client.call("ComputerBridgeStatus", json!({})).await {
            let state = serde_json::from_value::<BridgeStatus>(status).unwrap_or_default();
            out.bridge_on = Some(!matches!(state.state.as_str(), "" | "off"));
        }
        // Only a shared chat has teammates' commands to name.
        if scope.organization.is_some()
            && let Ok(rows) = call("owners").await
        {
            out.teammates = serde_json::from_value(rows).ok();
        }
    }
    if slow || requests {
        match call("pending").await {
            Ok(rows) => out.pending = serde_json::from_value(rows).ok(),
            Err(error) => out.error = Some(error.to_string()),
        }
        match call("results").await {
            Ok(rows) => out.runs = serde_json::from_value(rows).ok(),
            Err(error) => out.error = Some(error.to_string()),
        }
    }
    out
}

/// Whether an account feed frame for `account` in `organization` (none:
/// personal) may have changed the computer requests of chats on cloud
/// computer `workspace`: a `computer-request` hint for it, or a reconnect or
/// reset after which hints may have been missed.
pub(super) fn requests_changed(
    frame: &Value,
    account: &str,
    organization: Option<&str>,
    workspace: &str,
) -> bool {
    if frame["accountId"].as_str() != Some(account)
        || frame["organizationId"].as_str() != organization
    {
        return false;
    }
    let data = &frame["data"];
    matches!(data["type"].as_str(), Some("connected" | "reset"))
        || data["events"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|event| {
                event["kind"] == "computer-request"
                    && event["workspaceId"].as_str() == Some(workspace)
            })
}

impl Composer {
    /// The cloud chat in front, when this composer belongs to one.
    fn computers_scope(&self, cx: &App) -> Option<Scope> {
        if self.side_chat {
            return None;
        }
        let target = self.native_cloud_target()?;
        let chat = self.state.read(cx).selected_chat.clone()?;
        Some(Scope {
            controller: target.controller.clone(),
            subject: target.subject.clone(),
            organization: target.organization.clone(),
            workspace: target.workspace.clone(),
            chat,
        })
    }

    /// Follow the chat in front: a new chat (or account) starts over and
    /// drops anything still in flight for the previous one.
    pub(super) fn sync_computers(&mut self, cx: &mut Context<Self>) {
        let scope = self.computers_scope(cx);
        let same = match (&scope, &self.computers.scope) {
            (Some(a), Some(b)) => a.key() == b.key(),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        let generation = self.computers.generation.wrapping_add(1);
        self.computers = State {
            generation,
            dismissed: std::mem::take(&mut self.computers.dismissed),
            ..Default::default()
        };
        let Some(scope) = scope else {
            return;
        };
        self.computers.scope = Some(scope.clone());
        self.computers.poll = Some(cx.spawn(async move |this, cx| {
            let mut tick = 0u32;
            // The account feed says when this chat's requests change, so an
            // approval replaces the composer as soon as it exists; polling
            // stays as the fallback while the feed is down.
            let mut events: Option<zuse_rpc::RpcSubscription> = None;
            let mut changed = false;
            let mut live = false;
            loop {
                // While reads are failing, every (backed-off) tick reads
                // everything: a retry is never skipped, and a success means
                // every read recovered, not just the cheap ones.
                let failing = this
                    .read_with(cx, |c, _| c.computers.reads.failures > 0)
                    .unwrap_or(false);
                let slow = failing || tick.is_multiple_of(if live { LIVE_EVERY } else { SLOW_EVERY });
                if events.is_none() && slow {
                    events = scope
                        .controller
                        .client()
                        .subscribe_scoped(
                            methods::CLOUD_EVENTS,
                            json!({"expectedAccountId":scope.subject,"expectedOrganizationId":scope.organization}),
                        )
                        .await
                        .ok();
                }
                // While the agent works it may be waiting on a command here:
                // its approval must replace the composer right away. The feed
                // says so when it is up.
                let busy = this
                    .read_with(cx, |c, cx| c.computers.busy() || (!live && c.run_live(cx)))
                    .unwrap_or(false);
                let requests = std::mem::take(&mut changed)
                    || busy
                    || failing
                    || tick.is_multiple_of(if live { LIVE_EVERY } else { IDLE_EVERY });
                if slow || requests {
                    let fetched = fetch(scope.clone(), slow, requests).await;
                    if this
                        .update(cx, |c, cx| c.apply_computers(generation, fetched, cx))
                        .is_err()
                    {
                        return;
                    }
                }
                tick = tick.wrapping_add(1);
                // Failing reads back off instead of hammering a session that
                // is renewing; a pushed hint still reads at once.
                let wait = this
                    .read_with(cx, |c, _| c.computers.reads.delay())
                    .unwrap_or(FAST_POLL);
                let mut timer = std::pin::pin!(cx.background_executor().timer(wait));
                loop {
                    let Some(feed) = events.as_mut() else {
                        timer.as_mut().await;
                        break;
                    };
                    tokio::select! {
                        _ = timer.as_mut() => break,
                        frame = feed.recv() => {
                            let up = match &frame {
                                Some(frame) => read_frame(&frame["data"], &[]).0,
                                None => Some(false),
                            };
                            live = up.unwrap_or(live);
                            match frame {
                                Some(frame) if requests_changed(&frame, &scope.subject, scope.organization.as_deref(), &scope.workspace) => {
                                    changed = true;
                                    break;
                                }
                                Some(_) => {}
                                None => events = None,
                            }
                        },
                    }
                }
            }
        }));
    }

    fn apply_computers(&mut self, generation: u64, fetched: Fetched, cx: &mut Context<Self>) {
        let state = &mut self.computers;
        if state.generation != generation {
            return;
        }
        let mut directory = None;
        if let Some(computers) = fetched.computers {
            state.computers = computers;
            directory = Some(());
        }
        if let Some(primary) = fetched.primary {
            state.primary = primary;
            directory = Some(());
        }
        if let Some(pending) = fetched.pending {
            let had = state.waiting().is_empty();
            state
                .decided
                .retain(|id| pending.iter().any(|p| &p.id == id));
            state.pending = pending;
            if had && !state.waiting().is_empty() {
                // A new request takes the composer's place; take focus with it.
                self.focus_computer_approval = true;
            }
        }
        let state = &mut self.computers;
        if let Some(runs) = fetched.runs {
            state.stopping.retain(|id| {
                runs.iter().any(|run| {
                    &run.id == id && matches!(run.state.as_str(), "approved" | "running")
                })
            });
            // Transcript labels only depend on which commands ran here.
            if !state
                .runs
                .iter()
                .map(|r| (&r.id, &r.device_id))
                .eq(runs.iter().map(|r| (&r.id, &r.device_id)))
            {
                directory = Some(());
            }
            state.runs = runs;
        }
        if let Some(bridge_on) = fetched.bridge_on {
            state.bridge_on = bridge_on;
        }
        if let Some(teammates) = fetched.teammates {
            if state.teammates != teammates {
                directory = Some(());
            }
            state.teammates = teammates;
        }
        // A read failure stays quiet until it lasts; the next good read
        // clears it. Errors from the owner's own actions are not reads.
        state.reads.record(fetched.error, Instant::now());
        if directory.is_some() {
            let next = ComputerDirectory {
                computers: state.computers.clone(),
                primary: state.primary.clone(),
                shared: state
                    .scope
                    .as_ref()
                    .is_some_and(|scope| scope.organization.is_some()),
                teammates: state.teammates.clone(),
                mine: state
                    .runs
                    .iter()
                    .map(|run| (run.id.clone(), run.device_id.clone()))
                    .collect(),
            };
            cx.set_global(next);
        }
        cx.notify();
    }

    /// Read everything again now (after an action).
    fn refresh_computers(&mut self, cx: &mut Context<Self>) {
        let Some(scope) = self.computers.scope.clone() else {
            return;
        };
        let generation = self.computers.generation;
        self.computers.actions.retain(|task| !task.is_ready());
        self.computers.actions.push(cx.spawn(async move |this, cx| {
            let fetched = fetch(scope, true, true).await;
            let _ = this.update(cx, |c, cx| c.apply_computers(generation, fetched, cx));
        }));
    }

    /// Send one control action; `undo` restores the optimistic change if it fails.
    fn computer_action(
        &mut self,
        params: Value,
        undo: impl FnOnce(&mut State) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(scope) = self.computers.scope.clone() else {
            return;
        };
        let generation = self.computers.generation;
        self.computers.error = None;
        self.computers.actions.retain(|task| !task.is_ready());
        self.computers.actions.push(cx.spawn(async move |this, cx| {
            let result = scope
                .controller
                .client()
                .call("CloudComputerControl", params)
                .await;
            let _ = this.update(cx, |c, cx| {
                if c.computers.generation != generation {
                    return;
                }
                if let Err(error) = result {
                    undo(&mut c.computers);
                    c.computers.error = Some(error.to_string());
                }
                c.refresh_computers(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(crate) fn decide_computer_request(
        &mut self,
        request: &str,
        decision: &'static str,
        cx: &mut Context<Self>,
    ) {
        let Some(scope) = self.computers.scope.clone() else {
            return;
        };
        self.computers.decided.insert(request.to_owned());
        let mut params = scope.params("decide");
        params["requestId"] = json!(request);
        params["decision"] = json!(decision);
        let id = request.to_owned();
        self.computer_action(
            params,
            move |state| {
                state.decided.remove(&id);
            },
            cx,
        );
        // The composer comes back once nothing else is waiting.
        self.focus_pending = self.computers.waiting().is_empty();
    }

    pub(super) fn computers_running(&self) -> bool {
        self.computers
            .runs
            .iter()
            .any(|run| matches!(run.state.as_str(), "approved" | "running"))
    }

    /// The composer's existing Stop control also cancels approved commands
    /// on attached computers, including commands left after the agent ended.
    pub(super) fn stop_computer_requests(&mut self, cx: &mut Context<Self>) {
        let Some(scope) = self.computers.scope.clone() else {
            return;
        };
        let requests: Vec<_> = self
            .computers
            .runs
            .iter()
            .filter(|run| {
                matches!(run.state.as_str(), "approved" | "running")
                    && !self.computers.stopping.contains(&run.id)
            })
            .map(|run| run.id.clone())
            .collect();
        for id in requests {
            self.computers.stopping.insert(id.clone());
            let mut params = scope.params("cancel");
            params["requestId"] = json!(id);
            self.computer_action(
                params,
                move |state| {
                    state.stopping.remove(&id);
                },
                cx,
            );
        }
    }

    /// The first request still waiting, which the approval shows.
    pub(crate) fn computer_request_waiting(&self) -> Option<&Pending> {
        self.computers.waiting().into_iter().next()
    }

    /// Keys on the approval: Escape denies, ⌘/Ctrl+Enter allows once.
    fn on_computer_approval_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        // A held key repeats: holding ⌘/Ctrl+Enter must not approve the
        // request that appears after the first one is decided.
        if event.is_held {
            return;
        }
        let Some(request) = self.computer_request_waiting().map(|p| p.id.clone()) else {
            return;
        };
        let decision = match event.keystroke.key.as_str() {
            "escape" => "deny",
            "enter" if event.keystroke.modifiers.platform || event.keystroke.modifiers.control => {
                "once"
            }
            _ => return,
        };
        self.decide_computer_request(&request, decision, cx);
        cx.stop_propagation();
    }

    /// The approval that takes the composer's place while a command waits,
    /// laid out like a local permission prompt.
    pub(super) fn render_computer_approval(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let waiting = self.computers.waiting();
        let request = (*waiting.first()?).clone();
        let more = waiting.len() - 1;
        let theme = Theme::of(cx).clone();
        if std::mem::take(&mut self.focus_computer_approval)
            || self.input.focus_handle(cx).is_focused(window)
        {
            window.focus(&self.computer_focus, cx);
        }
        let platform = self
            .computers
            .computers
            .iter()
            .find(|c| c.device_id == request.device_id)
            .map(|c| c.platform.clone())
            .unwrap_or_default();
        let limit = if request.timeout_ms >= 60_000 {
            format!("up to {} min", request.timeout_ms / 60_000)
        } else {
            format!("up to {}s", (request.timeout_ms / 1000).max(1))
        };
        let meta = [request.os_user.as_str(), request.shell.as_str(), &limit]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let ghost = |label: &str, id: &'static str, decision: &'static str| {
            let request = request.id.clone();
            popover::btn_ghost(&theme, label, id)
                .id(id)
                .debug_selector(move || id.into())
                .role(Role::Button)
                .tab_index(0)
                .h(px(28.))
                .px(px(8.))
                .py(px(4.))
                .rounded(px(6.))
                .text_size(px(11.))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.decide_computer_request(&request, decision, cx)
                }))
        };
        let deny = ghost("Deny", "computer-deny", "deny").tip("Escape".to_owned());
        let chat = ghost("Allow for this chat", "computer-allow-chat", "session")
            .tip("Later commands from this chat on this computer run without asking.");
        let shared = self
            .computers
            .scope
            .as_ref()
            .is_some_and(|scope| scope.organization.is_some());
        let always = ghost("Allow always", "computer-allow-always", "always").tip(if shared {
            "Commands from your messages in this workspace's chats run on this computer without asking."
        } else {
            "Commands from any of your chats on this computer run without asking."
        });
        let once_id = request.id.clone();
        let card = div()
            .id("computer-approval-card")
            .debug_selector(|| "computer-approval-card".into())
            .role(Role::Group)
            .aria_label("Run this command on your computer?")
            .track_focus(&self.computer_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                this.on_computer_approval_key(event, cx)
            }))
            .w_full()
            .rounded(px(12.))
            .p(px(12.))
            .border_1()
            .border_color(theme.border.opacity(0.7))
            .bg(theme.surface_card)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .size(px(24.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.))
                            .bg(theme.muted_fill())
                            .child(
                                icons::icon(platform_icon(&platform))
                                    .size(px(14.))
                                    .text_color(theme.text_muted),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(theme.text_muted)
                            .child("Computer"),
                    )
                    .when(more > 0, |row| {
                        row.child(
                            div()
                                .rounded_full()
                                .px(px(8.))
                                .py(px(2.))
                                .text_size(px(10.))
                                .bg(theme.muted_fill())
                                .text_color(theme.text_muted)
                                .child(format!("+{more} more")),
                        )
                    }),
            )
            .child(
                div()
                    .mt(px(10.))
                    .text_size(px(13.))
                    .line_height(px(20.))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text_strong)
                    .child("Run this command on your computer?"),
            )
            .child(
                div()
                    .truncate()
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .text_color(theme.text_muted)
                    .child(request.computer_name.clone()),
            )
            .child(
                div()
                    .id("computer-request-detail")
                    .mt(px(10.))
                    .max_h(px(120.))
                    .overflow_y_scroll()
                    .rounded(px(6.))
                    .px(px(10.))
                    .py(px(8.))
                    .bg(theme.muted_fill().opacity(0.45))
                    .font_family(theme.font_mono.clone())
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .text_color(theme.text)
                    .child(
                        div()
                            .text_color(theme.text_muted)
                            .child(SensitiveText::new(request.cwd.clone())),
                    )
                    .child(SensitiveText::new(format!("$ {}", request.command))),
            )
            .child(
                div()
                    .mt(px(10.))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(10.))
                            .text_color(theme.text_muted)
                            .child(meta),
                    )
                    .child(deny)
                    .child(chat)
                    .child(always)
                    .child(
                        popover::btn_primary(&theme, "Allow once")
                            .id("computer-allow-once")
                            .debug_selector(|| "computer-allow-once".into())
                            .role(Role::Button)
                            .tab_index(0)
                            .ml(px(4.))
                            .text_size(px(11.))
                            .tip("⌘ / Ctrl + Enter".to_owned())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.decide_computer_request(&once_id, "once", cx)
                            })),
                    ),
            );
        Some(card.into_any_element())
    }

    /// A lasting read failure: what is wrong, and the one place that fixes it.
    fn read_notice_row(
        &self,
        notice: ReadNotice,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> TrayPill {
        use crate::shell::SettingsSection;
        let (label, section) = match notice {
            ReadNotice::SignedOut => ("Sign in", SettingsSection::General),
            _ => ("Settings", SettingsSection::CloudComputers),
        };
        let mut row = TrayPill::new("computers-error", "Computers")
            .subtitle(notice.text())
            .tone(TrayTone::Warning)
            .glyph(icons::ALERT_CIRCLE);
        if notice != ReadNotice::SignedOut {
            row = row.action(
                tray_text_action("computers-error-retry", "Retry", None, theme)
                    .debug_selector(|| "computers-error-retry".into())
                    .tab_index(0)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_computers(cx))),
            );
        }
        row.action(
            tray_text_action("computers-error-settings", label, None, theme)
                .debug_selector(|| "computers-error-settings".into())
                .tab_index(0)
                .on_click(cx.listener(move |_, _, window, cx| {
                    if let Some(shell) = window.root::<crate::shell::Shell>().flatten() {
                        shell.update(cx, |shell, cx| shell.open_settings(section, cx));
                    }
                })),
        )
        .action(
            tray_text_action("computers-error-dismiss", "Dismiss", None, theme)
                .tab_index(0)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.computers.reads.dismissed = true;
                    cx.notify();
                })),
        )
    }

    /// Only actionable errors and unknown outcomes belong above the input.
    pub(super) fn computer_tray_rows(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<TrayPill> {
        // Without a cloud chat in front the state is empty: a scope change
        // starts it over.
        let mut rows = Vec::new();
        if let Some(error) = self.computers.error.clone() {
            rows.push(
                TrayPill::new("computers-error", "Computers")
                    .subtitle(error)
                    .tone(TrayTone::Warning)
                    .glyph(icons::ALERT_CIRCLE)
                    .action(
                        tray_text_action("computers-error-dismiss", "Dismiss", None, theme)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.computers.error = None;
                                cx.notify();
                            })),
                    ),
            );
        } else if let Some(notice) = self.computers.read_notice(Instant::now()) {
            rows.push(self.read_notice_row(notice, theme, cx));
        }
        for (index, run) in self
            .computers
            .runs
            .iter()
            .filter(|run| run.state == "unknown" && !self.computers.dismissed.contains(&run.id))
            .take(2)
            .enumerate()
        {
            let id = run.id.clone();
            rows.push(
                TrayPill::new(
                    SharedString::from(format!("computer-unknown-{index}")),
                    "Outcome unknown",
                )
                .subtitle("It may have run. It won't run again.")
                .tone(TrayTone::Warning)
                .glyph(icons::ALERT_CIRCLE)
                .action(
                    tray_text_action(
                        SharedString::from(format!("computer-unknown-dismiss-{index}")),
                        "Dismiss",
                        None,
                        theme,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.computers.dismissed.insert(id.clone());
                        cx.notify();
                    })),
                ),
            );
        }
        rows
    }
}

#[cfg(feature = "browser-fixture")]
impl Composer {
    /// Review fixture: this computer takes cloud commands and the chat's
    /// reads have kept failing long enough for the notice.
    pub(crate) fn fixture_seed_computer_read_failure(&mut self, failing: bool) {
        self.computers.bridge_on = failing;
        self.computers.reads = ReadHealth::default();
        if failing {
            let now = Instant::now();
            self.computers.reads = ReadHealth {
                failures: SUSTAINED_FAILURES,
                since: Some(now.checked_sub(SUSTAINED_FOR).unwrap_or(now)),
                last: Some(zuse_protocol::cloud::SESSION_RENEWAL_UNAVAILABLE.into()),
                dismissed: false,
            };
        }
    }
}

/// Make the computer the owner is typing on the chat's primary (the local
/// engine proves it with this computer's own key, or clears the primary when
/// its connector is off). A send never waits more than a moment for it and
/// never fails because of it.
pub(super) async fn claim_primary(
    target: crate::state::CloudTarget,
    chat: String,
    command: Option<String>,
    executor: gpui::BackgroundExecutor,
) {
    use futures::future::{Either, select};
    let mut params =
        json!({"expectedAccountId":target.subject,"workspaceId":target.workspace,"chatId":chat});
    if let Some(command) = command {
        // The admitted message this claim belongs to.
        params["commandId"] = json!(command);
    }
    let client = target.controller.client();
    let call = client.call("ClaimComputerPrimary", params);
    let timer = executor.timer(Duration::from_secs(3));
    match select(std::pin::pin!(call), std::pin::pin!(timer)).await {
        Either::Left((Ok(_), _)) => {}
        Either::Left((Err(error), _)) => {
            tracing::info!(%error, "computers: primary not claimed");
        }
        Either::Right(_) => tracing::info!("computers: primary claim timed out"),
    }
}

/// Test RPC channels: answer each send's primary claim the way an engine
/// without this computer's connector does, and pass every other frame on.
#[cfg(test)]
pub(crate) fn answering_primary_claims(
    send: tokio::sync::mpsc::Sender<String>,
    replies: tokio::sync::mpsc::Sender<String>,
) -> tokio::sync::mpsc::Sender<String> {
    let (frames, mut received) = tokio::sync::mpsc::channel::<String>(64);
    tokio::spawn(async move {
        while let Some(line) = received.recv().await {
            let frame: Value = serde_json::from_str(line.trim()).unwrap_or_default();
            if frame["method"] == "ClaimComputerPrimary" {
                let reply = json!({"id":frame["id"],"ok":{"deviceId":null}});
                let _ = replies.send(format!("{reply}\n")).await;
            } else if send.send(line).await.is_err() {
                return;
            }
        }
    });
    frames
}

#[cfg(test)]
mod tests;
