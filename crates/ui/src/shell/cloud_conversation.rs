//! A cloud conversation occupies the current native conversation surface.
//! Account history/admission and execution readiness have separate lifetimes.
use super::*;
use crate::state::CloudTarget;
use serde_json::{Value, json};
mod access;
mod activity;
mod availability;
mod checkout_sync;
mod computer;
mod computer_dialog;
mod environment_card;
pub(super) mod handoff;
mod monitor;
mod open_menu;
mod reconnect;

pub(super) use computer::{ComputerSummary, Tone, issue as computer_issue, setup_retry};
mod history;
mod load;
pub(super) use load::{MachineLoad, machine_load};

/// One attempt to attach a cloud computer's tools never outlives this: above
/// the 120 s its connection waits for the computer to report ready, plus the
/// identity check after it.
const CONNECT_LIMIT: std::time::Duration = std::time::Duration::from_secs(150);
/// First saved-history read after the live connection goes down.
const LIVE_DOWN_FIRST_READ: std::time::Duration = std::time::Duration::from_secs(5);
/// Longest wait between saved-history reads while the live connection is down.
const LIVE_DOWN_POLL_MAX: std::time::Duration = std::time::Duration::from_secs(60);
/// The wait before saved-history read `reads` (counted from 0) while no
/// live transcript flows: the first at 5 s, the second at 20 s, then one a
/// minute. The schedule used to step back from 15 s to 5 s and kept
/// alternating, never slowing down.
fn saved_read_delay(reads: u32) -> std::time::Duration {
    match reads {
        0 => LIVE_DOWN_FIRST_READ,
        1 => LIVE_DOWN_SECOND_READ.saturating_sub(LIVE_DOWN_FIRST_READ),
        _ => LIVE_DOWN_POLL_MAX,
    }
}
/// Second saved-history read after the live connection goes down.
const LIVE_DOWN_SECOND_READ: std::time::Duration = std::time::Duration::from_secs(20);

pub(super) enum CloudConversationEvent {
    DraftCleared {
        key: String,
        text: String,
        revision: u64,
    },
    Sleep,
    Desktop,
    Terminal,
    Files,
    Skills,
    OpenFile(String),
    /// Open a folder on this computer (the synced copy) in an app.
    OpenPathIn(super::open_in::OpenTarget, String),
    /// Detect this computer's apps again (the Computer menu opened).
    RefreshOpenTargets,
    /// The chat moved to a device: open it there.
    OpenLocalChat(String),
    /// Its computer was deleted (with its Intern, perhaps) or its chat
    /// archived: every tab of it closes.
    Ended(crate::state::Ended),
    /// The composer's background-work tray asked for a running subagent.
    OpenSubagent {
        chat_id: String,
        doc_id: String,
        title: String,
    },
}
/// The header cloud glyph's color: the theme's success green while the
/// computer is online, muted grey otherwise.
pub(super) fn header_status_color(online: bool, theme: &Theme) -> gpui::Hsla {
    if online {
        theme.success
    } else {
        theme.text_muted.opacity(0.6)
    }
}

/// The agent a cloud chat's saved config names. Account rows may use the
/// short `claude` id for the agent local chats call `claude-code`.
pub(super) fn cloud_harness(config: &Value) -> Option<zuse_protocol::HarnessId> {
    if config["model"]
        .as_str()
        .and_then(zuse_protocol::cloud_catalog::native_provider)
        .is_some()
    {
        return Some(zuse_protocol::HarnessId::Zuse);
    }
    match config["agent"].as_str()? {
        "" => None,
        "claude" => Some(zuse_protocol::HarnessId::ClaudeCode),
        other => zuse_protocol::HarnessId::try_from(other.to_owned()).ok(),
    }
}

/// The agent a cloud tab shows, from the best source on hand: what the chat
/// itself has learned, then the sidebar's catalog row for its workspace, then
/// the agent this device last saw the workspace run. `None` (the plain chat
/// icon) only when no source names an agent yet.
pub(super) fn resolve_cloud_harness(
    learned: Option<zuse_protocol::HarnessId>,
    catalog: Option<&Value>,
    remembered: Option<zuse_protocol::HarnessId>,
) -> Option<zuse_protocol::HarnessId> {
    learned
        .or_else(|| catalog.and_then(cloud_harness))
        .or(remembered)
}

fn prompt_tab_title(prompt: &str) -> Option<String> {
    let task = zuse_protocol::presentation::intern_threads::without_delegation_header(prompt);
    let display = zuse_protocol::file_mentions::mention_display_text(task);
    let first_line = display.trim().lines().next()?;
    Some(first_line.chars().take(60).collect())
}

/// A saved cloud title as a tab shows it: a delegated thread's title named
/// from its header (before servers stripped it) shows nothing of it.
fn saved_tab_title(title: &str) -> Option<String> {
    let task = zuse_protocol::presentation::intern_threads::without_delegation_header(title);
    (!task.trim().is_empty()).then(|| zuse_protocol::file_mentions::mention_display_text(task))
}

/// Whether the agent has replied (with text) after the latest user message.
fn latest_message_answered(transcript: &[zuse_model::SessionMessageEntry]) -> bool {
    let Some(last_user) = transcript
        .iter()
        .rposition(|entry| entry.role == zuse_model::MessageRole::User)
    else {
        return false;
    };
    transcript[last_user + 1..].iter().any(|entry| {
        entry.role == zuse_model::MessageRole::Assistant
            && entry.parts.iter().any(|part| {
                matches!(part, zuse_model::MessagePart::Text { text, .. } if !text.trim().is_empty())
            })
    })
}

/// The latest message has its outcome on screen: a reply, or the error its
/// run ended with. A run that failed is over, so no thinking line shows under
/// its error.
fn latest_message_settled(transcript: &[zuse_model::SessionMessageEntry]) -> bool {
    if latest_message_answered(transcript) {
        return true;
    }
    let Some(last_user) = transcript
        .iter()
        .rposition(|entry| entry.role == zuse_model::MessageRole::User)
    else {
        return false;
    };
    transcript[last_user + 1..].iter().any(|entry| {
        entry.role == zuse_model::MessageRole::Assistant
            && entry
                .parts
                .iter()
                .any(|part| matches!(part, zuse_model::MessagePart::Error { message, .. } if !message.trim().is_empty()))
    })
}

pub(super) struct CloudConversation {
    pub(super) target: CloudTarget,
    pub(super) state: Entity<AppState>,
    pub(super) composer: Entity<Composer>,
    pub(super) transcript: Entity<Transcript>,
    pub(super) terminal: Option<Entity<TerminalPanel>>,
    boot: EngineBootConfig,
    config: Value,
    /// The agent this chat's own data has named. Only ever replaced by
    /// another named agent, so a reload never drops the tab's icon back to
    /// the plain chat glyph.
    learned_harness: Option<zuse_protocol::HarnessId>,
    /// The agent this device last saw the workspace run, read at open.
    remembered_harness: Option<zuse_protocol::HarnessId>,
    pub(super) first_message: Option<String>,
    pub(super) title: String,
    title_is_placeholder: bool,
    error: Option<String>,
    /// Whether the computer is up, waking, asleep or reconnecting.
    availability: availability::Machine,
    /// When this view opened; phase timings in the log are measured from it.
    pub(super) opened_at: std::time::Instant,
    history_read: Option<Task<()>>,
    history: history::State,
    read_again: bool,
    /// The tasks behind the availability's commands; each lives while the
    /// machine wants it.
    environment: Option<Task<()>>,
    account: Option<Task<()>>,
    events: Option<Task<()>>,
    execution: Option<Task<()>>,
    /// The wait before a watch that could not open is opened again.
    reconnect_wait: Option<Task<()>>,
    /// Paints the reconnecting strip once a drop outlasts its grace.
    reconnect_notice: Option<Task<()>>,
    /// The conversation's end was reported to the shell (once).
    ended_reported: bool,
    /// The attached computer connection has been down since then (it is
    /// reconnecting). Saved history keeps the chat current meanwhile.
    live_down_since: Option<std::time::Instant>,
    /// Re-reads saved history while the live connection stays down.
    live_down_poll: Option<Task<()>>,
    /// Re-reads saved history while the computer starts or works with no
    /// live connection attached (see `follows_saved_history`).
    saved_follow_poll: Option<Task<()>>,
    /// A sleep or a computer action call.
    operation: Option<Task<()>>,
    sleep_command: Option<String>,
    /// The state's wake requests (see `AppState::request_cloud_wake`) this
    /// view has answered.
    answered_wake_requests: u64,
    answered_retry_requests: u64,
    /// The owner's email (or name) as the account status last named it, for
    /// the message shown if another account signs in.
    owner_label: Option<String>,
    /// The title (and whether it was a placeholder) hidden when access was
    /// withdrawn, shown again when the owner returns.
    revoked_title: Option<(String, bool)>,
    computer: computer::State,
    /// The computer's conversations the server has registered, including
    /// ones its computer has not installed yet.
    registered: Vec<zuse_protocol::Chat>,
    /// This conversation was opened before the server finished recording it.
    pub(super) registering: bool,
    /// The request that records it, retried until the server confirms.
    registration: Option<(Value, Task<()>)>,
    /// Rerenders the draft bar of a setup chat as its proposals load.
    machine_setup_watch: Option<Subscription>,
    _subscriptions: Vec<Subscription>,
}
impl gpui::EventEmitter<CloudConversationEvent> for CloudConversation {}

/// The transcripts of recently closed cloud conversations, so reopening one
/// shows its messages immediately instead of an empty chat while history
/// loads. Keyed by account and conversation; display only, never authority.
#[derive(Default)]
struct TranscriptCache {
    entries: std::collections::HashMap<String, (Vec<zuse_model::SessionMessageEntry>, usize)>,
    order: std::collections::VecDeque<String>,
    total_bytes: usize,
}
impl gpui::Global for TranscriptCache {}
impl TranscriptCache {
    const CAPACITY: usize = 24;
    const MAX_BYTES: usize = 16 * 1024 * 1024;
    fn entries_bytes(entries: &[zuse_model::SessionMessageEntry]) -> usize {
        entries
            .iter()
            .map(|entry| {
                std::mem::size_of::<zuse_model::SessionMessageEntry>()
                    + entry.id.len()
                    + entry
                        .parts
                        .iter()
                        .map(|part| {
                            std::mem::size_of::<zuse_model::MessagePart>() + part.byte_len()
                        })
                        .sum::<usize>()
            })
            .sum()
    }
    fn key(target: &CloudTarget) -> String {
        format!(
            "{}\u{1f}{}\u{1f}{}\u{1f}{}",
            target.subject,
            target.organization.as_deref().unwrap_or_default(),
            target.workspace,
            target.initial_session
        )
    }
    fn get(&self, key: &str) -> Option<Vec<zuse_model::SessionMessageEntry>> {
        self.entries.get(key).map(|(entries, _)| entries.clone())
    }
    fn put(&mut self, key: String, entries: Vec<zuse_model::SessionMessageEntry>) {
        self.order.retain(|existing| existing != &key);
        if let Some((_, old_bytes)) = self.entries.remove(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(old_bytes);
        }
        let bytes = Self::entries_bytes(&entries);
        self.order.push_back(key.clone());
        self.entries.insert(key, (entries, bytes));
        self.total_bytes = self.total_bytes.saturating_add(bytes);
        while self.order.len() > Self::CAPACITY
            || (self.total_bytes > Self::MAX_BYTES && !self.order.is_empty())
        {
            if let Some(oldest) = self.order.pop_front()
                && let Some((_, old_bytes)) = self.entries.remove(&oldest)
            {
                self.total_bytes = self.total_bytes.saturating_sub(old_bytes);
            }
        }
    }
}
impl CloudConversation {
    pub(super) fn new(
        mut target: CloudTarget,
        row: Value,
        launch: Value,
        boot: EngineBootConfig,
        cx: &mut Context<Self>,
    ) -> Self {
        // Whatever opened it, the chat talks to this computer's engine.
        if let Some(local) = crate::computers::local_controller(cx) {
            target.controller = local;
        }
        let session = target.initial_session.clone();
        let cache_key = TranscriptCache::key(&target);
        let cached = cx.default_global::<TranscriptCache>().get(&cache_key);
        if let Some(entries) = &cached {
            tracing::info!(workspace = %target.workspace, ms = 0u64, hit = true, source = "memory",
                messages = entries.len(), "Cloud chat open: cached history read");
        }
        let state = cx.new(|_| {
            let mut state = AppState::new();
            // Account-owned rendering is available before a guest connects.
            state.connection = ConnectionStatus::Ready;
            state.hosted_on_cloud_computer = true;
            state.selected_chat = Some(session);
            state.auto_selected = true;
            // The last transcript this app showed for the chat paints at
            // once; the history read replaces it, like any saved page.
            if let Some(entries) = cached {
                state.apply_transcript(entries);
            }
            state
        });
        let transcript = cx.new(|cx| Transcript::primary(state.clone(), cx));
        let conversation = cx.weak_entity();
        transcript.update(cx, |transcript, _| {
            transcript.set_turn_source(move |cx| {
                conversation
                    .upgrade()
                    .map(|conversation| conversation.read(cx).turn_activity(cx))
            })
        });
        let composer = cx.new(|cx| Composer::new(state.clone(), cx));
        let mut config = row;
        if let (Some(config), Some(launch)) = (config.as_object_mut(), launch.as_object()) {
            for key in ["agent", "model", "reasoning", "modelOptions", "runtimeMode"] {
                if let Some(value) = launch.get(key) {
                    config.insert(key.into(), value.clone());
                }
            }
        }
        composer.update(cx, |composer, cx| {
            composer.set_cloud_task(target.clone(), config.clone(), cx);
            composer.focus_pending = true;
        });
        let subscriptions = vec![
            cx.on_release({
                let state = state.clone();
                move |_: &mut Self, cx: &mut App| {
                    let entries = state.read(cx).transcript.clone();
                    if !entries.is_empty() {
                        cx.default_global::<TranscriptCache>()
                            .put(cache_key, entries);
                    }
                }
            }),
            cx.subscribe(&composer, |this: &mut Self, _, event, cx| match event {
                ComposerEvent::DraftCleared {
                    key,
                    text,
                    revision,
                } => cx.emit(CloudConversationEvent::DraftCleared {
                    key: key.clone(),
                    text: text.clone(),
                    revision: *revision,
                }),
                ComposerEvent::CloudLaunchChanged => this.refresh_history(cx),
                ComposerEvent::CloudForegroundAdmitted => this.foreground_admitted(cx),
                ComposerEvent::CloudStatusRetry => this.retry_failed_computer(cx),
                ComposerEvent::CloudStatusDelete => this.delete_failed_computer(cx),
                ComposerEvent::CloudSleepRequested => cx.emit(CloudConversationEvent::Sleep),
                ComposerEvent::CloudWakeRequested => {
                    this.apply(availability::Event::Wake(availability::Wake::Upload), cx)
                }
                ComposerEvent::CloudComputerRecreating { recreation } => {
                    this.computer_recreation_started(recreation.clone(), cx)
                }
                ComposerEvent::Sent {
                    chat_id,
                    message_id,
                } => this.transcript.update(cx, |transcript, cx| {
                    transcript.on_own_send(chat_id.clone(), message_id.clone(), cx)
                }),
                ComposerEvent::Queued {
                    chat_id,
                    message_id,
                } => this.transcript.update(cx, |transcript, cx| {
                    transcript.on_own_queued_send(chat_id.clone(), message_id.clone(), cx)
                }),
                ComposerEvent::WorkspaceCommand(crate::composer::WorkspaceCommand::Terminal) => {
                    cx.emit(CloudConversationEvent::Terminal)
                }
                ComposerEvent::WorkspaceCommand(crate::composer::WorkspaceCommand::Files) => {
                    cx.emit(CloudConversationEvent::Files)
                }
                ComposerEvent::WorkspaceCommand(crate::composer::WorkspaceCommand::Skills) => {
                    cx.emit(CloudConversationEvent::Skills)
                }
                ComposerEvent::OpenFile(path) => {
                    cx.emit(CloudConversationEvent::OpenFile(path.to_string()))
                }
                ComposerEvent::OpenSubagent {
                    chat_id,
                    doc_id,
                    title,
                } => cx.emit(CloudConversationEvent::OpenSubagent {
                    chat_id: chat_id.clone(),
                    doc_id: doc_id.clone(),
                    title: title.clone(),
                }),
                _ => {}
            }),
            cx.subscribe(
                &transcript,
                |this: &mut Self, transcript, event, cx| match event {
                    crate::transcript::TranscriptEvent::LoadEarlierHistory => this.load_older(cx),
                    event => this.composer.update(cx, |composer, cx| {
                        composer.on_transcript_event(&transcript, event, cx)
                    }),
                },
            ),
            cx.observe(&composer, |_: &mut Self, _, cx| cx.notify()),
            cx.observe(&state, |this: &mut Self, state, cx| {
                if !this.availability.revoked()
                    && let Some(title) = this.live_tab_title(state.read(cx))
                {
                    this.title = zuse_protocol::file_mentions::mention_display_text(title);
                    this.title_is_placeholder = false;
                }
                this.apply(availability::Event::Observed, cx);
                this.observe_live_connection(cx);
                // A file tab that cannot read its file yet asks for the
                // computer.
                // Retry or Refresh access on this chat's composer: open the
                // computer's connection again, now, past any backoff.
                let retries = state.read(cx).cloud_retry_requests;
                if retries != this.answered_retry_requests {
                    this.answered_retry_requests = retries;
                    this.apply(availability::Event::Reconnect, cx);
                    this.apply(availability::Event::OpenTools, cx);
                }
                let requests = state.read(cx).cloud_wake_requests;
                if requests != this.answered_wake_requests {
                    this.answered_wake_requests = requests;
                    this.apply(availability::Event::Wake(availability::Wake::File), cx);
                }
                this.history.observe_live(state.read(cx));
                // New transcript or admissions reconcile the first message's
                // stand-in and the status line right away.
                this.sync_progress(cx);
                if this.composer.read(cx).needs_cloud_response_activity() {
                    this.composer.update(cx, |composer, cx| {
                        composer.apply_cloud_response_activity_from_state(&state, cx)
                    });
                }
                cx.notify();
            }),
            cx.subscribe(
                &state,
                |this: &mut Self, state, _event: &crate::state::TranscriptTextChanged, cx| {
                    this.history.observe_live(state.read(cx));
                    this.sync_progress(cx);
                    if this.composer.read(cx).needs_cloud_response_activity() {
                        this.composer.update(cx, |composer, cx| {
                            composer.apply_cloud_response_activity_from_state(&state, cx)
                        });
                    }
                },
            ),
        ];
        let first_message = launch["firstMessage"].as_str().map(str::to_owned);
        // A conversation added beside the computer's first one starts
        // untitled, like a new chat tab in a local thread.
        let added = config["initialSessionId"]
            .as_str()
            .is_some_and(|first| first != target.initial_session);
        let title = config["title"]
            .as_str()
            .and_then(saved_tab_title)
            .or_else(|| first_message.as_deref().and_then(prompt_tab_title));
        let title_is_placeholder = title.is_none();
        let title = title.unwrap_or_else(|| if added { "New chat" } else { "Cloud chat" }.into());
        let initial_metadata = config.clone();
        let learned_harness = cloud_harness(&config);
        let remembered_harness = crate::settings::remembered_cloud_agent(&target.workspace, cx);
        if let Some(agent) = learned_harness {
            crate::settings::remember_cloud_agent(&target.workspace, agent, cx);
        }
        let mut this = Self {
            target,
            state,
            composer,
            transcript,
            terminal: None,
            boot,
            config,
            learned_harness,
            remembered_harness,
            first_message,
            title,
            title_is_placeholder,
            error: None,
            availability: availability::Machine::default(),
            opened_at: std::time::Instant::now(),
            history_read: None,
            history: history::State::default(),
            read_again: false,
            environment: None,
            account: None,
            events: None,
            execution: None,
            reconnect_wait: None,
            reconnect_notice: None,
            ended_reported: false,
            live_down_since: None,
            live_down_poll: None,
            saved_follow_poll: None,
            operation: None,
            sleep_command: None,
            answered_wake_requests: 0,
            answered_retry_requests: 0,
            owner_label: None,
            revoked_title: None,
            computer: computer::State::default(),
            registered: Vec::new(),
            registering: false,
            registration: None,
            machine_setup_watch: None,
            _subscriptions: subscriptions,
        };
        this.computer.metadata = initial_metadata;
        this.publish_availability(cx);
        this.watch_account(cx);
        // Paint the saved copy now; the fresh read follows the account check.
        this.read_provisional_history(cx);
        this
    }
    /// Route the transcript's links through the shell: file links open on
    /// this computer's own files, web links keep their normal handling.
    pub(super) fn set_link_handler(
        &mut self,
        links: crate::markdown::render::LinkUi,
        cx: &mut Context<Self>,
    ) {
        self.transcript.update(cx, |transcript, _| {
            transcript.set_workspace_link_handler(links)
        });
    }
    #[cfg(any(test, feature = "image-links-fixture"))]
    pub(super) fn transcript_for_test(&self) -> &Entity<Transcript> {
        &self.transcript
    }
    /// The computer's connection refuses the wake.
    #[cfg(any(test, feature = "image-links-fixture"))]
    pub(super) fn fail_wake_for_fixture(&mut self, cx: &mut Context<Self>) {
        let status = json!({"state":"blocked","message":"Couldn't reach the computer."});
        self.apply(
            availability::Event::Environment {
                status: &status,
                interactive: true,
            },
            cx,
        );
    }
    /// The cloud computer's own stage (starting, cloning, environment).
    fn computer_activity(&self, cx: &App) -> Option<activity::Activity> {
        if self.availability.revoked() {
            return None;
        }
        let state = self.state.read(cx);
        let launch = activity::launch_message(self.composer.read(cx).cloud_records());
        // Before the first history receipt, this newly admitted session's first
        // canonical user is its launch message. Never credit an older assistant.
        let initial_id = launch.map(|record| record.message_id.as_str()).or_else(|| {
            state
                .transcript
                .iter()
                .find(|entry| entry.role == zuse_model::MessageRole::User)
                .map(|entry| entry.id.as_str())
        });
        // The computer may record the first message under its own id: a reply
        // to the transcript's first user message counts as well.
        let first_user = state
            .transcript
            .iter()
            .find(|entry| entry.role == zuse_model::MessageRole::User)
            .map(|entry| entry.id.as_str());
        let response_started = [initial_id, first_user]
            .into_iter()
            .flatten()
            .any(|id| zuse_viewport::cloud_response_started(&state.transcript, id));
        let initial = !response_started
            && (self.first_message.is_some() || launch.is_some_and(activity::not_delivered));
        activity::preparation(&self.computer.metadata, initial)
    }
    /// What this conversation reports for its chat's sidebar row and tab:
    /// its turn activity, so tabs and rows spin and ask for input like a
    /// local chat's.
    pub(super) fn live_activity(&self, cx: &App) -> crate::state::CloudLiveActivity {
        let turn = self.turn_activity(cx).turn;
        crate::state::CloudLiveActivity {
            working: matches!(
                turn,
                crate::turn_activity::Turn::Sending | crate::turn_activity::Turn::Running
            ),
            awaiting_input: turn == crate::turn_activity::Turn::AwaitingInput,
            online: self.availability(cx).online(),
            background: self.background_work(cx),
        }
    }
    /// Background work this conversation's agent holds beside its turn,
    /// what its Background work row lists.
    pub(super) fn background_work(&self, cx: &App) -> u32 {
        if self.availability.revoked() {
            return 0;
        }
        let state = self.state.read(cx);
        state.selected_chat.as_deref().map_or(0, |chat| {
            state.background_work_for(chat, chrono::Utc::now())
        })
    }
    /// The chat's turn activity: the one answer its transcript's working
    /// line, its composer's Stop and its sidebar row all read.
    pub(super) fn turn_activity(&self, cx: &App) -> crate::turn_activity::TurnActivity {
        self.composer
            .read(cx)
            .turn_activity(self.computer_starting(cx), cx)
    }
    /// The computer is starting and has not answered the latest message:
    /// the working line waits for it. A sleeping computer is not starting.
    fn computer_starting(&self, cx: &App) -> bool {
        !self.availability(cx).sleeping()
            && self.computer_activity(cx).is_some_and(|stage| stage.busy)
            && !latest_message_settled(&self.state.read(cx).transcript)
    }
    /// What the agent's side reports for the newest message (see
    /// [`crate::turn_activity::cloud::agent`]).
    fn agent_report(&self, cx: &App) -> Option<crate::turn_activity::cloud::Report> {
        let composer = self.composer.read(cx);
        composer
            .cloud_turn_facts(cx)
            .and_then(|facts| crate::turn_activity::cloud::agent(&facts))
    }
    /// Id of the stand-in for the launch prompt until history delivers it.
    fn launch_echo_id(&self) -> String {
        format!(
            "{}{}",
            crate::turn_activity::cloud::LAUNCH_ECHO,
            self.target.workspace
        )
    }
    /// Put progress where an ordinary chat shows it: the prompt as the first
    /// message right away and an issue with the computer or the agent in the
    /// composer's status line. (The working line reads the turn activity.)
    /// Every setter ignores unchanged values, so this is safe on each frame.
    fn sync_progress(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let pending = activity::pending_initial_prompt(
            self.first_message.as_deref(),
            self.composer.read(cx).cloud_records(),
            &state.transcript,
            state.pending_echoes(),
        );
        let echo = self.launch_echo_id();
        let session = self.state.read(cx).selected_chat.clone();
        if let Some(session) = session {
            let shown = self
                .state
                .read(cx)
                .pending_echoes()
                .iter()
                .any(|entry| entry.id == echo);
            // The first message's stand-in is in the server's transcript now
            // (under its own id): the send anchor moves to it, then the
            // stand-in goes, so the message keeps its place with no jump.
            if pending.is_none() && shown {
                let real = self
                    .state
                    .read(cx)
                    .transcript
                    .iter()
                    .find(|entry| entry.role == zuse_model::MessageRole::User)
                    .map(|entry| entry.id.clone());
                if let Some(real) = real {
                    self.transcript.update(cx, |transcript, cx| {
                        transcript.retarget_own_send(&echo, &real, cx)
                    });
                }
            }
            let anchor = pending.is_some() && !shown;
            let pending_changed = pending.is_some() != shown;
            match (pending, shown) {
                (Some(text), false) => self.state.update(cx, |state, cx| {
                    let entry = state.user_echo(
                        &echo,
                        format!("text:{echo}"),
                        text,
                        chrono::Utc::now().timestamp_millis(),
                    );
                    state.push_echo(&session, entry);
                    cx.notify();
                }),
                (None, true) => self.state.update(cx, |state, cx| {
                    state.remove_echo(&session, &echo);
                    cx.notify();
                }),
                _ => {}
            }
            if pending_changed {
                // This can run while the conversation renders, where the
                // transcript would not hear the state change: tell it, so it
                // rebuilds its rows (the stand-in never lingers).
                self.transcript.update(cx, |_, cx| cx.notify());
            }
            if anchor {
                // Like any send: the first message moves to the top and the
                // reply streams in below it.
                self.transcript.update(cx, |transcript, cx| {
                    transcript.on_own_first_send(session.clone(), echo.clone(), cx)
                });
            }
        }
        let computer = self.computer_activity(cx);
        let agent = self.agent_report(cx);
        // Only issues (a failed stage, a message that needs checking) reach
        // the status line; startup phases are the environment card's.
        let status = activity::status_line(computer.as_ref(), agent.as_ref());
        // A computer stage that failed (the server's failed or
        // needs-attention status) offers Retry and Delete on that line.
        let failed = computer.as_ref().is_some_and(|stage| !stage.busy);
        let link_github = failed && computer::needs_github_link(&self.computer.metadata);
        let status = if link_github {
            Some((zuse_viewport::CLOUD_GITHUB_LINK_TITLE.to_owned(), false))
        } else {
            status
        };
        self.composer.update(cx, |composer, cx| {
            composer.set_cloud_status(status, cx);
            composer.set_cloud_status_actions(failed, cx);
            composer.set_cloud_status_link_github(link_github, cx);
        });
        self.observe_saved_follow(cx);
    }

    pub(super) fn branch_label(&self) -> Option<String> {
        if self.availability.revoked() {
            return None;
        }
        self.computer.metadata["branch"]
            .as_str()
            .or_else(|| self.config["branch"].as_str())
            .filter(|branch| !branch.trim().is_empty())
            .map(str::to_owned)
    }

    /// Follow the conversation's current model selection, including unsent
    /// changes. Saved workspace agents only seed the icon while it loads.
    pub(super) fn tab_brand(
        &self,
        catalog: Option<&Value>,
        cx: &App,
    ) -> Option<zuse_protocol::HarnessId> {
        self.current_choice(cx)
            .map(|choice| {
                zuse_model::AgentIdentity {
                    harness: choice.harness,
                    model: choice.model,
                }
                .brand()
            })
            .or_else(|| {
                resolve_cloud_harness(self.learned_harness, catalog, self.remembered_harness)
            })
    }

    /// The model this chat runs on, which names the maker a Zuse-harness
    /// chat (a credit or native subscription model) wears on its tab.
    pub(super) fn tab_model(&self, cx: &App) -> Option<String> {
        self.current_choice(cx)
            .and_then(|choice| choice.model)
            .or_else(|| self.config["model"].as_str().map(str::to_owned))
    }

    /// Adopt the agent the chat's settings now name, and remember it for the
    /// next time this workspace opens. A config without one changes nothing.
    fn learn_harness(&mut self, cx: &mut Context<Self>) {
        let agent = match self.current_choice(cx) {
            Some(choice) => choice.harness,
            None => match cloud_harness(&self.config) {
                Some(agent) => agent,
                None => return,
            },
        };
        if self.learned_harness != Some(agent) {
            self.learned_harness = Some(agent);
            cx.notify();
        }
        crate::settings::remember_cloud_agent(&self.target.workspace, agent, cx);
    }

    /// Whether the computer is up, waking, asleep or reconnecting, as every
    /// surface reads it: the computer's row, its connection status, the
    /// account and the attached tools.
    pub(super) fn availability(&self, cx: &App) -> crate::state::CloudAvailability {
        self.availability.value_with(self.availability_facts(cx))
    }
    fn availability_facts(&self, cx: &App) -> availability::Facts {
        let state = self.state.read(cx);
        let link = match state.engine() {
            None => availability::Link::None,
            Some(engine) if engine.connection_stopped() => availability::Link::Stopped,
            Some(_) if matches!(state.connection, ConnectionStatus::Ready) => {
                availability::Link::Connected
            }
            Some(_) => availability::Link::Down,
        };
        availability::Facts {
            row: crate::state::Lifecycle::of_row(&self.computer.metadata),
            controls: self.computer.execution_controls_enabled(),
            operation: self.operation.is_some(),
            link,
        }
    }
    /// Feed the availability an event, run the commands it returns, end the
    /// tasks it no longer wants, and publish the new value.
    fn apply(&mut self, event: availability::Event, cx: &mut Context<Self>) {
        let facts = self.availability_facts(cx);
        let now = cx.background_executor().now();
        for command in self.availability.handle(event, facts, now) {
            self.run(command, cx);
        }
        // The strip, header and computer menu change on their own when an
        // outage outlasts its quiet time or a recovery settles: repaint then.
        self.reconnect_notice = self.availability.next_change(now).map(|at| {
            let executor = cx.background_executor().clone();
            cx.spawn(async move |this, cx| {
                executor.timer(at.saturating_duration_since(now)).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
        });
        if !self.availability.watching() {
            self.environment = None;
        }
        if !self.availability.connecting() {
            self.execution = None;
        }
        if !self.availability.retry_pending() {
            self.reconnect_wait = None;
        }
        self.publish_availability(cx);
        // Its computer was deleted or its chat archived: the shell closes
        // every tab of it and records why, for every other surface.
        if let Some(ended) = self.availability.ended()
            && !std::mem::replace(&mut self.ended_reported, true)
        {
            let intern = !self.state.read(cx).interns.is_empty();
            tracing::info!(workspace = %self.target.workspace, ?ended, intern, "Cloud chat: conversation ended");
            cx.emit(CloudConversationEvent::Ended(ended.for_intern(intern)));
        }
    }
    /// Why this conversation ended, if it has.
    pub(super) fn ended(&self, cx: &App) -> Option<crate::state::Ended> {
        let intern = !self.state.read(cx).interns.is_empty();
        self.availability
            .ended()
            .map(|ended| ended.for_intern(intern))
    }
    fn run(&mut self, command: availability::Command, cx: &mut Context<Self>) {
        use availability::Command;
        match command {
            Command::Watch { interactive } => self.watch_environment(interactive, cx),
            Command::Connect => self.connect_execution(cx),
            Command::ReadRow => self.refresh_history(cx),
            Command::RetryLink => {
                let retrying = self
                    .state
                    .read(cx)
                    .engine()
                    .is_some_and(|engine| engine.retry_connection());
                if !retrying {
                    self.apply(availability::Event::LinkStopped, cx);
                }
            }
            Command::Detach => self.detach_execution(cx),
            Command::RetryAfter(delay) => {
                let executor = cx.background_executor().clone();
                self.reconnect_wait = Some(cx.spawn(async move |this, cx| {
                    reconnect::wait(executor, delay).await;
                    let _ =
                        this.update(cx, |this, cx| this.apply(availability::Event::RetryDue, cx));
                }));
            }
            Command::Retry { interactive } => self.retry_environment(interactive, cx),
            Command::AskSleep => cx.emit(CloudConversationEvent::Sleep),
            Command::Pause => self.pause(cx),
        }
    }

    /// The same cloud icon placement as an ordinary conversation. Computer
    /// details never consume a second header or push the transcript down.
    /// The glyph is green while the computer is online and grey otherwise;
    /// startup progress never shows in the header.
    pub(super) fn render_header_control(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let open = self.computer.open;
        // The same connection health as the strip: a lasting outage greys
        // the icon and says which side is down; a short one changes nothing.
        let notice = self.connection_notice(cx);
        let online = self.availability(cx).online() && notice.is_none();
        let glyph = icon(icons::CLOUD)
            .size(px(14.0))
            .text_color(header_status_color(online, &theme));
        let mut button = header_icon_button_with(
            "native-cloud-computer",
            glyph,
            if online {
                "Cloud computer: running"
            } else if let Some(availability::Notice::Retrying(fault)) = notice {
                match fault {
                    crate::state::connection_health::Fault::Cloud => {
                        "Can't reach Zuse cloud · retrying"
                    }
                    crate::state::connection_health::Fault::Computer => {
                        "Cloud computer: reconnecting"
                    }
                }
            } else {
                match self.computer_summary(cx).step {
                    Some(computer::BACKING_UP) => "Updating computer · Backing up files…",
                    Some(computer::CREATING) => "Updating computer · Creating new computer…",
                    Some(computer::RESTORING) => "Updating computer · Restoring files…",
                    Some(_) => "Updating computer",
                    None => "Cloud computer: not available",
                }
            },
            cx.listener(|this, _, _, cx| {
                if this.computer.menu.take_press_was_open() {
                    this.close_computer(cx);
                } else {
                    this.toggle_computer(cx);
                }
            }),
        )
        .role(gpui::Role::Button)
        .aria_label("Cloud computer")
        .aria_expanded(open)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, window, _| {
                window.prevent_default();
                this.computer.menu.note_trigger_press();
            }),
        );
        if self.computer.menu.get().is_some() {
            let panel = self.render_computer(cx);
            let card = popover::popover_card(&theme)
                .id("native-cloud-computer-card")
                .w(px(320.))
                .max_h(px(560.))
                .overflow_y_scroll()
                .on_mouse_down_out(cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                    // A submenu floats beside this card; a press in it
                    // isn't outside.
                    if !this.computer.submenus.contains(event.position) {
                        this.close_computer(cx);
                    }
                }))
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                    if this.computer_menu_key(event, cx) {
                        cx.stop_propagation();
                    }
                }))
                .child(panel);
            button = button.relative().child(popover::anchored_menu_below_end(
                "native-cloud-computer-menu",
                card.into_any_element(),
                self.computer.menu.closing_since(),
            ));
        }
        match self.render_checkout_badge(cx) {
            Some(badge) => div()
                .flex()
                .items_center()
                .gap(px(2.))
                .child(badge)
                .child(button)
                .into_any_element(),
            None => button.into_any_element(),
        }
    }
    /// The workspace's thread: every conversation on this computer belongs
    /// to it, as every conversation tab of a local thread does.
    pub(super) fn thread_id(&self) -> Option<String> {
        self.computer.metadata["chatId"]
            .as_str()
            .or_else(|| self.config["chatId"].as_str())
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
    }
    /// The chat a new conversation on this computer copies its agent and
    /// model from: this conversation's own.
    pub(super) fn template_chat(&self, cx: &App) -> Value {
        let state = self.state.read(cx);
        let mut chat = state
            .chats
            .iter()
            .chain(&self.registered)
            .find(|chat| chat.id == self.target.initial_session)
            .and_then(|chat| serde_json::to_value(chat).ok())
            .unwrap_or_else(|| json!({}));
        // What the picker shows now, not the settings the chat started with.
        if let Some(choice) = self.current_choice(cx)
            && chat.is_object()
        {
            chat["config"] = serde_json::to_value(choice).unwrap_or(Value::Null);
        }
        chat
    }
    /// The agent settings this conversation's picker shows.
    fn current_choice(&self, cx: &App) -> Option<zuse_protocol::ChatConfig> {
        let composer = self.composer.read(cx);
        composer
            .pickers()
            .read(cx)
            .cloud_task_choice()?
            .chat_config()
    }
    /// The computer record for `session`, another conversation on this
    /// computer: this one's, without this conversation's title, on
    /// `session`'s own agent settings. A conversation added with "+" copied
    /// this one's current pick into its template; an older one keeps what
    /// the server recorded for it. Unknown settings are left out, so its
    /// own history seeds its picker rather than this conversation's.
    pub(super) fn sibling_row(&self, session: &str, cx: &App) -> Value {
        let mut row = self.config.clone();
        // The computer as it is now, not as it was when this chat opened.
        if let (Some(row), Some(current)) =
            (row.as_object_mut(), self.computer.metadata.as_object())
        {
            row.extend(current.clone());
        }
        // The server's record follows every message; the computer's copy
        // is the one the chat was created with.
        let config = self
            .registered
            .iter()
            .chain(&self.state.read(cx).chats)
            .find(|chat| chat.id == session)
            .and_then(|chat| chat.config.clone());
        if let Some(row) = row.as_object_mut() {
            row.remove("title");
            row.remove("firstMessage");
            match config {
                Some(config) => {
                    row.insert(
                        "agent".into(),
                        serde_json::to_value(config.harness).unwrap_or_default(),
                    );
                    row.insert("model".into(), json!(config.model));
                    row.insert(
                        "reasoning".into(),
                        serde_json::to_value(config.reasoning).unwrap_or_default(),
                    );
                    row.insert("modelOptions".into(), json!(config.model_options));
                    row.insert(
                        "sandbox".into(),
                        serde_json::to_value(config.sandbox).unwrap_or_default(),
                    );
                }
                None => {
                    row.remove("model");
                }
            }
        }
        row
    }
    /// Opened at once, before the server has recorded this conversation:
    /// sends and history reads wait until `request` (the `CloudRpc` that
    /// records it) is confirmed.
    pub(super) fn start_registering(
        &mut self,
        chat: zuse_protocol::Chat,
        request: Value,
        cx: &mut Context<Self>,
    ) {
        self.registering = true;
        self.remember_conversation(chat.clone());
        self.state.update(cx, |state, cx| {
            state.note_created_chat(chat);
            cx.notify();
        });
        self.composer
            .update(cx, |composer, cx| composer.set_cloud_registering(true, cx));
        self.register(request, std::time::Duration::ZERO, cx);
    }
    /// Send the request that records this conversation, after `delay`. A
    /// failure shows and is retried with the same request (so the same
    /// conversation), backing off to half a minute, while the tab is open.
    fn register(&mut self, request: Value, delay: std::time::Duration, cx: &mut Context<Self>) {
        let controller = self.target.controller.clone();
        let session = self.target.initial_session.clone();
        let started = std::time::Instant::now();
        let params = request.clone();
        let task = cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let result = async {
                let mut reply = controller
                    .client()
                    .subscribe_scoped(methods::CLOUD_RPC, params)
                    .await
                    .map_err(|error| error.to_string())?;
                let frame = reply
                    .recv()
                    .await
                    .ok_or_else(|| "The new chat was not confirmed.".to_owned())?;
                if let Some(error) = frame["err"].as_str() {
                    return Err(error.to_owned());
                }
                serde_json::from_value::<zuse_protocol::Chat>(frame["ok"].clone())
                    .ok()
                    .filter(|chat| chat.id == session)
                    .map(|_| ())
                    .ok_or_else(|| "The new chat was not confirmed.".to_owned())
            }
            .await;
            let _ = this.update(cx, |this, cx| {
                tracing::info!(workspace = %this.target.workspace,
                    ms = started.elapsed().as_millis() as u64, ok = result.is_ok(),
                    "Cloud conversation recorded");
                this.registered(result, delay, cx)
            });
        });
        self.registration = Some((request, task));
    }
    /// The server recorded this conversation, or the attempt failed.
    fn registered(
        &mut self,
        result: Result<(), String>,
        delay: std::time::Duration,
        cx: &mut Context<Self>,
    ) {
        if !self.registering {
            return;
        }
        match result {
            Ok(()) => {
                self.registering = false;
                self.registration = None;
                self.error = None;
                self.composer
                    .update(cx, |composer, cx| composer.set_cloud_registering(false, cx));
                if std::mem::take(&mut self.read_again) {
                    self.refresh_history(cx);
                }
            }
            Err(error) => {
                let message =
                    format!("This chat isn't open on its computer yet: {error} Retrying…");
                self.error = Some(message.clone());
                self.composer
                    .update(cx, |composer, cx| composer.show_error(message, cx));
                if let Some((request, _)) = self.registration.take() {
                    let next = (delay * 2).clamp(
                        std::time::Duration::from_secs(2),
                        std::time::Duration::from_secs(30),
                    );
                    self.register(request, next, cx);
                }
            }
        }
        cx.notify();
    }
    /// Learn a conversation just added to this computer before the server's
    /// list is read again.
    pub(super) fn remember_conversation(&mut self, chat: zuse_protocol::Chat) {
        if !self.registered.iter().any(|row| row.id == chat.id) {
            self.registered.push(chat);
        }
    }

    fn live_tab_title<'a>(&self, state: &'a AppState) -> Option<&'a str> {
        if !state.chats_synced || state.engine().is_none() {
            return None;
        }
        state
            .chats
            .iter()
            .find(|chat| chat.id == self.target.initial_session)?
            .title
            .as_deref()
            .map(zuse_protocol::presentation::intern_threads::without_delegation_header)
            .filter(|title| !title.trim().is_empty())
    }

    pub(super) fn tab_title(&self, cx: &App) -> String {
        if self.title_is_placeholder && !self.availability.revoked() {
            let state = self.state.read(cx);
            if let Some(title) = state
                .transcript
                .iter()
                .chain(state.unrun(false))
                .chain(state.pending_echoes())
                .filter(|entry| entry.role == zuse_model::MessageRole::User)
                .flat_map(|entry| &entry.parts)
                .find_map(|part| match part {
                    zuse_model::MessagePart::Text { text, .. } => prompt_tab_title(text),
                    _ => None,
                })
            {
                return title;
            }
        }
        self.title.clone()
    }

    fn params(&self) -> Value {
        json!({"workspaceId":self.target.workspace,"sessionId":self.target.initial_session,
            "expectedAccountId":self.target.subject,"expectedOrganizationId":self.target.organization})
    }
    /// The computer's tools are connected and usable.
    pub(super) fn ready(&self, cx: &App) -> bool {
        self.availability(cx).ready()
    }
    /// Authorize this chat while the signed-in account is its owner. The
    /// watch never ends on its own: signing out or another account signing
    /// in withdraws access, and the owner's return restores it in place. A
    /// status stream that ends (the engine restarted or went away) is opened
    /// again and changes nothing meanwhile: the chat stays as it was, since
    /// the server checks access on every request anyway. Revoking when the
    /// stream ended used to empty the owner's chats whenever the engine
    /// behind them dropped.
    fn watch_account(&mut self, cx: &mut Context<Self>) {
        let target = self.target.clone();
        self.account = Some(cx.spawn(async move |this, cx| {
            loop {
                let result = target
                    .controller
                    .client()
                    .subscribe_scoped(methods::CLOUD_ACCOUNT_STATUS, json!({}))
                    .await;
                if let Ok(mut stream) = result {
                    while let Some(value) = stream.recv().await {
                        let check =
                            access::check(&value, &target.subject, target.organization.as_deref());
                        if this
                            .update(cx, |this, cx| this.account_checked(check, cx))
                            .is_err()
                        {
                            return;
                        }
                    }
                }
                if this.update(cx, |_, _| {}).is_err() {
                    return;
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
            }
        }));
    }
    fn account_checked(&mut self, check: access::Check, cx: &mut Context<Self>) {
        match check {
            access::Check::Owner { label } => {
                if label.is_some() {
                    self.owner_label = label;
                }
                if !self.availability.owner() {
                    tracing::info!(workspace = %self.target.workspace, ms = self.opened_at.elapsed().as_millis() as u64, "Cloud chat open: account confirmed");
                    self.restore_access(cx);
                    self.apply(availability::Event::Authorized, cx);
                    self.read_provisional_history(cx);
                    self.refresh_history(cx);
                    self.watch_events(cx);
                    cx.notify();
                }
            }
            // Before the owner was ever confirmed there is nothing to hide.
            access::Check::SignedOut if self.availability.owner() => {
                self.revoke_because(access::Revocation::SignedOut, cx)
            }
            access::Check::SignedOut => {}
            access::Check::OtherAccount => {
                self.revoke_because(access::Revocation::OtherAccount, cx)
            }
            // The owner under another scope, or a value naming nothing: the
            // engine and server refuse this chat's requests if they must.
            other @ (access::Check::OtherScope { .. } | access::Check::Unknown) => {
                tracing::info!(workspace = %self.target.workspace, check = ?other, "Cloud chat: account status kept access");
            }
        }
    }
    /// The owner is back after access was withdrawn: show the chat as it
    /// was (title, composer) while its history is read again, with no
    /// leftover notice.
    fn restore_access(&mut self, cx: &mut Context<Self>) {
        if !self.availability.revoked() {
            return;
        }
        if let Some((title, placeholder)) = self.revoked_title.take() {
            self.title = title;
            self.title_is_placeholder = placeholder;
        }
        self.error = None;
        self.composer.update(cx, |composer, cx| {
            composer.set_cloud_task(self.target.clone(), self.config.clone(), cx)
        });
    }
    /// The server refused this account or withdrew the chat.
    fn revoke(&mut self, cx: &mut Context<Self>) {
        self.revoke_because(access::Revocation::Denied, cx);
    }
    fn revoke_because(&mut self, reason: access::Revocation, cx: &mut Context<Self>) {
        let message = reason.message(self.owner_label.as_deref());
        if self.availability.revoked() {
            self.error = Some(message);
            cx.notify();
            return;
        }
        tracing::warn!(workspace = %self.target.workspace, ?reason, "Cloud chat: access withdrawn");
        self.events = None;
        self.history_read = None;
        self.history = history::State::default();
        self.operation = None;
        self.computer = computer::State::default();
        self.state
            .update(cx, |state, cx| state.prepare_runtime_replacement(cx));
        self.apply(availability::Event::Revoked, cx);
        self.composer
            .update(cx, |composer, cx| composer.clear_cloud_task(cx));
        self.revoked_title = Some((
            std::mem::replace(&mut self.title, "Cloud chat".into()),
            self.title_is_placeholder,
        ));
        self.first_message = None;
        self.error = Some(message);
        cx.notify();
    }
    fn revoke_for_history_error(&mut self, error: &zuse_rpc::RpcError, cx: &mut Context<Self>) {
        self.revoke(cx);
        if matches!(error, zuse_rpc::RpcError::Capability(code) if code == "workspace_not_found") {
            self.error = Some("This conversation is no longer available. Choose another conversation or start a new chat.".into());
        }
    }
    fn watch_events(&mut self, cx: &mut Context<Self>) {
        let target = self.target.clone();
        let executor = cx.background_executor().clone();
        self.events=Some(cx.spawn(async move |this,cx| {
          // A stream that ends (the controller reconnected, the machine
          // slept) is opened again; a bare return left this chat without
          // updates until it was reopened. Reopening re-reads history, since
          // events in between were missed.
          let mut failures = 0u32;
          let mut reopened = false;
          loop {
            let result=target.controller.client().subscribe_scoped(methods::CLOUD_EVENTS,
                json!({"expectedAccountId":target.subject,"expectedOrganizationId":target.organization})).await;
            let mut stream = match result {
                Ok(stream) => stream,
                Err(_) => {
                    failures = failures.saturating_add(1);
                    reopened = true;
                    reconnect::wait(executor.clone(), Duration::from_secs((1u64 << failures.min(5)).min(30))).await;
                    if this.update(cx, |_, _| {}).is_err() { return; }
                    continue;
                }
            };
            failures = 0;
            if std::mem::take(&mut reopened) {
                if this.update(cx,|this,cx|this.refresh_history(cx)).is_err() { return; }
            }
            while let Some(value)=stream.recv().await {
                if value["accountId"]!=target.subject || value["organizationId"].as_str()!=target.organization.as_deref(){continue;}
                match access::feed(&value["data"], &target.workspace) {
                    access::Feed::Ignore => {}
                    access::Feed::Refresh => {
                        if this.update(cx,|this,cx|this.refresh_history(cx)).is_err() { return; }
                    }
                    access::Feed::Revoke => {
                        let _=this.update(cx,|this,cx|this.revoke(cx));
                        return;
                    }
                    // The feed dropped or hit a server error: open it again
                    // (with backoff) and re-read history then, never take
                    // the chat away for it.
                    access::Feed::Reopen => {
                        failures = failures.saturating_add(1);
                        tracing::info!(workspace = %target.workspace, code = value["data"]["code"].as_str().unwrap_or_default(), kind = value["data"]["type"].as_str().unwrap_or_default(), "Cloud chat: account events dropped; reopening");
                        break;
                    }
                }
            }
            reopened = true;
            reconnect::wait(executor.clone(), Duration::from_secs((1u64 << failures.min(5)).min(30))).await;
            if this.update(cx, |_, _| {}).is_err() { return; }
          }
        }));
    }
    fn refresh_history(&mut self, cx: &mut Context<Self>) {
        if !self.availability.owner() {
            return;
        }
        if self.registering {
            // Its history exists once the server has recorded it.
            self.read_again = true;
            return;
        }
        if self.history_read.is_some() {
            self.read_again = true;
            return;
        }
        let target = self.target.clone();
        let mut params = self.params();
        params["incremental"] = json!(true);
        self.history_read = Some(cx.spawn(async move |this, cx| {
            let result = target
                .controller
                .client()
                .call_scoped(methods::CLOUD_HISTORY, params)
                .await;
            let _ = this.update(cx, |this, cx| {
                this.history_read = None;
                if !this.availability.owner() {
                    return;
                }
                match result {
                    Ok(value)
                        if value["accountId"] == target.subject
                            && value["organizationId"].as_str()
                                == target.organization.as_deref() =>
                    {
                        this.apply_history(value, cx)
                    }
                    Ok(_) => this.revoke(cx),
                    Err(error) if history::access_revoked(&error) => {
                        this.revoke_for_history_error(&error, cx)
                    }
                    // Nothing saved yet: the conversation is starting. Its
                    // computer's first write (live events) reads it again.
                    Err(error) if crate::cloud_history::not_saved_yet(&error) => {
                        tracing::info!(workspace = %target.workspace,
                            "Cloud chat open: nothing saved yet");
                    }
                    Err(error) => {
                        this.error = Some(error.to_string());
                        cx.notify();
                    }
                }
                if std::mem::take(&mut this.read_again) {
                    this.refresh_history(cx);
                }
            });
        }));
    }
    fn apply_history(&mut self, value: Value, cx: &mut Context<Self>) {
        if !self.history.fresh_received {
            tracing::info!(workspace = %self.target.workspace, ms = self.opened_at.elapsed().as_millis() as u64,
                messages = value["head"]["transcript"]["reset"].as_array().map_or(0, Vec::len),
                replaced_cache = self.history.provisional_painted,
                "Cloud chat open: fresh history painted");
        }
        // A validated fresh receipt wins even if the local cache finishes later.
        self.history.fresh_received = true;
        self.history.provisional_read = None;
        self.history.provisional_request = None;
        if std::mem::take(&mut self.history.provisional_painted) {
            // Cached cursors are provisional too: they cannot reject a fresh
            // authoritative receipt as stale after a local snapshot replay.
            self.history.head = None;
            self.history.older_read = None;
        }
        let decoded = serde_json::from_value::<zuse_model::cloud::Head>(value["head"].clone());
        if decoded.as_ref().is_ok_and(|head| self.history.stale(head)) {
            return;
        }
        self.apply_computer_metadata(&value["workspace"], cx);
        let Ok(head) = decoded else {
            self.error = Some(
                "This conversation's saved history is unavailable. Refresh to try again.".into(),
            );
            cx.notify();
            return;
        };
        if head.workspace_id != self.target.workspace
            || head.session_id != self.target.initial_session
        {
            self.revoke(cx);
            return;
        }
        let shown = crate::cloud_history::computer_rows(&self.state.read(cx).transcript);
        let Some(history::Accepted {
            head,
            replaced,
            behind,
        }) = self.history.latest(head, &shown)
        else {
            return;
        };
        if replaced {
            // The conversation itself carries over to the new runtime: a row
            // its computer has not listed yet stays held.
            let session = self.target.initial_session.clone();
            self.state.update(cx, |state, cx| {
                let held = state.created_chat(&session).cloned();
                state.prepare_runtime_replacement(cx);
                if let Some(chat) = held {
                    state.note_created_chat(chat);
                }
            });
            self.apply(availability::Event::RuntimeReplaced, cx);
        }
        let saved_title = head
            .chat
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty());
        if let Some(title) = self.live_tab_title(self.state.read(cx)).or(saved_title) {
            self.title = zuse_protocol::file_mentions::mention_display_text(title);
            self.title_is_placeholder = false;
        }
        self.first_message = None;
        self.error = None;
        let registered = serde_json::from_value::<Vec<zuse_protocol::Chat>>(
            value["registeredConversations"].clone(),
        )
        .ok();
        self.config["managedInferenceModelIds"] = value["managedInferenceModelIds"].clone();
        self.config[zuse_protocol::cloud_assets::MESSAGE_LIMIT_FIELD] =
            value[zuse_protocol::cloud_assets::MESSAGE_LIMIT_FIELD].clone();
        if let Some(registered) = registered {
            self.registered = registered;
        }
        // Registered here but not yet on the computer: keep its row while
        // the computer's chat list catches up, or attaching drops it.
        // The row lives until the computer lists the conversation (then
        // `apply_chats` drops it) or this tab closes with its state.
        let registered_only = value["source"] == "admission"
            && value["session"].is_object()
            && value["admission"].is_null();
        if registered_only {
            self.state.update(cx, |state, _| {
                state.note_created_chat(head.chat.clone());
            });
        }
        // Never inject saved pages into the live watch's delta baseline.
        self.project_saved_history(&head, behind, cx);
        self.composer.update(cx, |composer, cx| {
            composer.set_cloud_task(self.target.clone(), self.config.clone(), cx);
            composer.seed_cloud_settings(head.chat.config.clone(), cx);
        });
        self.learn_harness(cx);
        self.apply(availability::Event::HistoryApplied, cx);
        cx.notify();
    }
    fn detach_execution(&mut self, cx: &mut Context<Self>) {
        self.history.observe_live(self.state.read(cx));
        self.execution = None;
        self.state.update(cx, |state, cx| {
            state.detach_cloud_conversation_execution(cx)
        });
    }
    fn apply_computer_metadata(&mut self, row: &Value, cx: &mut Context<Self>) {
        if row["workspaceId"] != self.target.workspace {
            return;
        }
        let refresh_logs = self.computer.observe_metadata(row.clone());
        // The header's status glyph follows the new state; a computer gone
        // to sleep drops its tools.
        self.apply(availability::Event::Row, cx);
        cx.notify();
        if refresh_logs {
            self.refresh_computer(cx);
        }
    }
    fn foreground_admitted(&mut self, cx: &mut Context<Self>) {
        if !self.availability.owner() {
            return;
        }
        // A durable Run already owns the wake. This only replaces a retired
        // attachment; neither history nor queue/config changes can resume it.
        self.apply(availability::Event::ForegroundAdmitted, cx);
        self.refresh_history(cx);
    }
    /// Publish the computer's availability to this chat's views (file tabs,
    /// panels, the sidebar through the shell), and to the composer, whose
    /// Send wakes a sleeping computer.
    pub(super) fn publish_availability(&mut self, cx: &mut Context<Self>) {
        // The composer says where an update is, never "asleep".
        let step = self.computer_summary(cx).step;
        self.composer.update(cx, |composer, cx| {
            composer.set_cloud_computer_update_step(step, cx)
        });
        self.follow_computer_update(cx);
        let value = self.availability(cx);
        let sleeping = value.sleeping();
        self.composer
            .update(cx, |composer, _| composer.set_cloud_task_sleeping(sleeping));
        if self.state.read(cx).cloud_computer != value {
            self.state.update(cx, |state, cx| {
                state.cloud_computer = value;
                cx.notify();
            });
        }
    }
    fn watch_environment(&mut self, interactive: bool, cx: &mut Context<Self>) {
        let target = self.target.clone();
        let mut params = self.params();
        params["interactiveResume"] = json!(interactive);
        self.environment = Some(cx.spawn(async move |this, cx| {
            let result = target
                .controller
                .client()
                .subscribe_scoped(methods::CLOUD_ENVIRONMENT, params)
                .await;
            let mut stream = match result {
                Ok(stream) => stream,
                Err(error) => {
                    tracing::warn!(workspace = %target.workspace, %error, interactive,
                    "Cloud computer connection status unavailable; retrying");
                    let _ = this.update(cx, |this, cx| {
                        // Watched again after a backoff; shown only if it lasts.
                        this.apply(
                            availability::Event::EnvironmentUnavailable { interactive },
                            cx,
                        );
                        cx.notify();
                    });
                    return;
                }
            };
            // Each change of the connection's state is logged once, so a
            // chat that never connects says what its connection is waiting on.
            let mut last = None::<(String, String)>;
            while let Some(status) = stream.recv().await {
                let seen = (
                    status["state"].as_str().unwrap_or_default().to_owned(),
                    status["message"].as_str().unwrap_or_default().to_owned(),
                );
                if last.as_ref() != Some(&seen) {
                    tracing::info!(workspace = %target.workspace, state = %seen.0,
                        message = %seen.1, interactive, "Cloud computer connection status");
                    last = Some(seen);
                }
                let _ = this.update(cx, |this, cx| {
                    this.apply(
                        availability::Event::Environment {
                            status: &status,
                            interactive,
                        },
                        cx,
                    );
                    cx.notify();
                });
            }
            let _ = this.update(cx, |this, cx| {
                this.apply(availability::Event::EnvironmentEnded { interactive }, cx)
            });
        }));
    }
    fn connect_execution(&mut self, cx: &mut Context<Self>) {
        let mut boot = self.boot.clone();
        boot.target = Some(crate::state::RemoteTarget::Cloud(self.target.clone()));
        let session = self.target.initial_session.clone();
        tracing::info!(workspace = %self.target.workspace, "Cloud computer tools connecting");
        let started = std::time::Instant::now();
        let connect = Tokio::spawn(cx, async move {
            // Every step inside has its own wait, but an attempt that hangs
            // must still end, or the chat follows saved history forever with
            // nobody retrying.
            tokio::time::timeout(CONNECT_LIMIT, crate::state::EngineHandle::bootstrap(boot))
                .await
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Connecting to the computer timed out")))
        });
        self.execution = Some(cx.spawn(async move |this, cx| {
            let result = connect.await;
            let _ = this.update(cx, |this, cx| {
                this.execution = None;
                let connected = match result {
                    Ok(Ok(handle)) => {
                        tracing::info!(workspace = %this.target.workspace,
                            ms = started.elapsed().as_millis() as u64,
                            "Cloud computer tools connected");
                        if this.availability.owner() {
                            this.history
                                .start_live(this.state.read(cx).transcript_revision);
                            this.state.update(cx, |state, cx| {
                                state.attach_cloud_conversation(handle, session, cx)
                            });
                        }
                        true
                    }
                    result => {
                        let error = match result {
                            Ok(Err(error)) => error.to_string(),
                            _ => "connection task ended".into(),
                        };
                        tracing::warn!(workspace = %this.target.workspace, %error,
                            ms = started.elapsed().as_millis() as u64,
                            "Cloud computer tools did not connect; retrying");
                        false
                    }
                };
                this.apply(availability::Event::ConnectFinished { connected }, cx);
                cx.notify();
            });
        }));
    }
    /// Ask the controller's connection to try again now: the same retry its
    /// own timer runs. One that nobody watches anymore is watched afresh.
    fn retry_environment(&mut self, interactive: bool, cx: &mut Context<Self>) {
        let target = self.target.clone();
        let mut params = self.params();
        params["interactiveResume"] = json!(interactive);
        cx.spawn(async move |this, cx| {
            let result = target
                .controller
                .client()
                .call_scoped(methods::CLOUD_ENVIRONMENT_RETRY, params)
                .await;
            let retrying = match result {
                Ok(value) => value["retrying"] != false,
                Err(error) => {
                    tracing::info!(workspace = %target.workspace, %error,
                        "Cloud computer retry not delivered; watching again");
                    false
                }
            };
            if !retrying {
                let _ = this.update(cx, |this, cx| {
                    this.watch_environment(interactive, cx);
                });
            }
        })
        .detach();
    }
    /// The strip's Reconnect: the controller's retry, at once.
    fn reconnect_now(&mut self, cx: &mut Context<Self>) {
        self.apply(availability::Event::Reconnect, cx);
        cx.notify();
    }
    fn sleep(&mut self, cx: &mut Context<Self>) {
        self.apply(availability::Event::Sleep, cx);
    }
    fn pause(&mut self, cx: &mut Context<Self>) {
        let target = self.target.clone();
        let mut params = self.params();
        params["commandId"] = json!(
            self.sleep_command
                .get_or_insert_with(|| uuid::Uuid::new_v4().to_string())
        );
        self.operation = Some(cx.spawn(async move |this, cx| {
            let result = target
                .controller
                .client()
                .call_scoped(methods::CLOUD_PAUSE, params)
                .await;
            let _ = this.update(cx, |this, cx| {
                this.operation = None;
                let ok = match result {
                    Ok(value) => {
                        this.sleep_command = None;
                        this.apply_computer_metadata(&value["workspace"], cx);
                        true
                    }
                    Err(error) => {
                        this.error = Some(error.to_string());
                        false
                    }
                };
                this.apply(availability::Event::SleepFinished { ok }, cx);
                this.refresh_history(cx);
                cx.notify();
            });
        }));
    }
}
/// What the agent said after the user's latest message holding `tag`, up to
/// the next message of the user; `None` while the message does not show.
#[cfg(test)]
pub(super) fn reply_after(
    transcript: &[zuse_model::SessionMessageEntry],
    tag: &str,
) -> Option<String> {
    let texts = |entry: &zuse_model::SessionMessageEntry| {
        entry
            .parts
            .iter()
            .filter_map(|part| match part {
                zuse_model::MessagePart::Text { text, .. } => Some(text.trim().to_owned()),
                _ => None,
            })
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let message = transcript.iter().rposition(|entry| {
        entry.role == zuse_model::MessageRole::User && texts(entry).contains(tag)
    })?;
    Some(
        transcript[message + 1..]
            .iter()
            .take_while(|entry| entry.role != zuse_model::MessageRole::User)
            .filter(|entry| entry.role == zuse_model::MessageRole::Assistant)
            .map(texts)
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

/// What the desktop release gate (`super::release_gate`) reads of a cloud
/// chat: what the user sees, not the engine's own answers.
#[cfg(all(test, feature = "release-gate"))]
impl CloudConversation {
    /// The connection strip as shown: `(stopped, text)`. Stopped is the
    /// "Couldn't reach the computer" kind that waits for Reconnect.
    pub(super) fn gate_strip(&self, cx: &App) -> Option<(bool, String)> {
        self.connection_notice(cx).map(|notice| match notice {
            notice => (notice.offers_reconnect(), notice.text().to_string()),
        })
    }
    /// Messages in the transcript, by role, for failure output.
    pub(super) fn gate_transcript_summary(&self, cx: &App) -> String {
        let transcript = &self.state.read(cx).transcript;
        let users = transcript
            .iter()
            .filter(|entry| entry.role == zuse_model::MessageRole::User)
            .count();
        format!(
            "{} entries ({users} from the user, {} from the agent)",
            transcript.len(),
            transcript.len() - users
        )
    }
    pub(super) fn gate_error(&self) -> Option<String> {
        self.error.clone()
    }
    pub(super) fn gate_live(&self, cx: &App) -> bool {
        self.live_connected(cx)
    }
    /// The chat reads its computer as asleep.
    pub(super) fn gate_asleep(&self, cx: &App) -> bool {
        self.availability(cx).sleeping()
    }
    /// The computer menu's Sleep, as a person chooses it.
    pub(super) fn gate_request_sleep(&mut self, cx: &mut Context<Self>) {
        cx.emit(CloudConversationEvent::Sleep);
    }
    pub(super) fn gate_availability(&self, cx: &App) -> String {
        let availability = self.availability(cx);
        format!(
            "lifecycle={:?} tools={:?} failure={:?}",
            availability.lifecycle, availability.tools, availability.failure
        )
    }
    /// Read the saved history again, as opening the chat does: the answer
    /// carries the server's record of this conversation.
    pub(super) fn gate_reread_history(&mut self, cx: &mut Context<Self>) {
        self.refresh_history(cx);
    }
    /// A fresh history read has been applied and none is running or owed.
    pub(super) fn gate_history_settled(&self) -> bool {
        self.history.fresh_received && self.history_read.is_none() && !self.read_again
    }
    /// The model in the server's record of the conversation as the last
    /// history read listed it (`registeredConversations`).
    pub(super) fn gate_server_model(&self) -> Option<String> {
        self.registered
            .iter()
            .find(|chat| chat.id == self.target.initial_session)
            .and_then(|chat| chat.config.as_ref())
            .and_then(|config| config.model.clone())
    }
}

impl CloudConversation {
    /// What the strip says about the computer's connection: a typed stop
    /// at once, "Reconnecting" once a drop outlasts its grace. The
    /// controller retries either way; nothing here does.
    pub(super) fn connection_notice(&self, cx: &App) -> Option<availability::Notice> {
        let facts = self.availability_facts(cx);
        let intern = !self.state.read(cx).interns.is_empty();
        self.availability
            .notice(facts, cx.background_executor().now())
            .map(|notice| notice.for_intern(intern))
    }
    /// The live transcript is flowing: a computer connection is attached and
    /// connected. An attached connection that is reconnecting delivers
    /// nothing, so it must not hold back saved history.
    pub(super) fn live_connected(&self, cx: &App) -> bool {
        let state = self.state.read(cx);
        state.engine().is_some() && matches!(state.connection, ConnectionStatus::Ready)
    }
    /// Follow the attached connection going down and coming back. While it
    /// is down (a sleep, a lost network), the live transcript stops: tool
    /// calls and thoughts that settle on the computer would keep showing as
    /// running. Saved history takes over until it returns, re-read on a
    /// backoff since account events may be down too.
    fn observe_live_connection(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let attached = state.engine().is_some();
        // Not the brief Connecting while a new connection attaches.
        let down = attached && matches!(state.connection, ConnectionStatus::Failed(_));
        match (down, self.live_down_since.is_some()) {
            (true, false) => {
                tracing::info!(workspace = %self.target.workspace,
                    "Cloud chat live connection down; following saved history");
                self.live_down_since = Some(std::time::Instant::now());
                let executor = cx.background_executor().clone();
                self.live_down_poll = Some(cx.spawn(async move |this, cx| {
                    // Most drops end within these seconds. A read that finds
                    // a copy from before what is on screen changes nothing
                    // (`history::State::latest`).
                    let mut reads = 0;
                    loop {
                        reconnect::wait(executor.clone(), saved_read_delay(reads)).await;
                        let still_down = this
                            .update(cx, |this, cx| {
                                if this.live_down_since.is_none() {
                                    return false;
                                }
                                this.refresh_history(cx);
                                // The strip appears once the outage has lasted.
                                cx.notify();
                                true
                            })
                            .unwrap_or(false);
                        if !still_down {
                            return;
                        }
                        // The second tick shows the strip on time.
                        reads += 1;
                    }
                }));
            }
            (false, true) => {
                let down_ms = self
                    .live_down_since
                    .take()
                    .map_or(0, |since| since.elapsed().as_millis() as u64);
                self.live_down_poll = None;
                tracing::info!(workspace = %self.target.workspace, down_ms,
                    attached, "Cloud chat live connection up");
                cx.notify();
            }
            _ => {}
        }
        self.observe_saved_follow(cx);
    }
    /// The computer is starting, or the agent is working on a message, and
    /// no live transcript flows: no connection is attached yet, or it is
    /// still opening. Saved history (and the computer's record that comes
    /// with it) is then the only way this chat learns anything. Account
    /// events may be off, and a live connection may never open (a wake the
    /// server started, a gateway that keeps failing): waiting on it alone
    /// left a resumed, working computer showing "Resuming computer" forever.
    /// An attached connection that went down is `observe_live_connection`'s.
    fn follows_saved_history(&self, cx: &App) -> bool {
        self.availability.owner()
            && !crate::state::Lifecycle::of_row(&self.computer.metadata).sleeping()
            && self.live_down_since.is_none()
            && !self.live_connected(cx)
            && (self
                .computer_activity(cx)
                .is_some_and(|activity| activity.busy)
                || self.turn_activity(cx).turn == crate::turn_activity::Turn::Running)
    }
    /// Start or stop the saved-history reads `follows_saved_history` asks
    /// for: 5 s, then 20 s, then every 60 s at most, like a connection that
    /// went down. Each read refreshes the computer's record too, so the
    /// chat follows it to running, and a turn to its end.
    fn observe_saved_follow(&mut self, cx: &mut Context<Self>) {
        let wanted = self.follows_saved_history(cx);
        match (wanted, self.saved_follow_poll.is_some()) {
            (true, false) => {
                tracing::info!(workspace = %self.target.workspace,
                    state = self.computer.metadata["state"].as_str().unwrap_or_default(),
                    "Cloud chat not attached while its computer is busy; following saved history");
                let executor = cx.background_executor().clone();
                self.saved_follow_poll = Some(cx.spawn(async move |this, cx| {
                    let mut reads = 0;
                    loop {
                        reconnect::wait(executor.clone(), saved_read_delay(reads)).await;
                        let still = this
                            .update(cx, |this, cx| {
                                if !this.follows_saved_history(cx) {
                                    this.saved_follow_poll = None;
                                    return false;
                                }
                                this.refresh_history(cx);
                                true
                            })
                            .unwrap_or(false);
                        if !still {
                            return;
                        }
                        reads += 1;
                    }
                }));
            }
            (false, true) => self.saved_follow_poll = None,
            _ => {}
        }
    }
    /// The connection strip. While the controller retries on its own it is
    /// a calm line naming which side is down, with no button: pressing one
    /// could not make it faster. Reconnect appears only once automatic
    /// retry has stopped.
    fn render_tools_offline(
        &self,
        theme: &Theme,
        notice: availability::Notice,
        reconnecting: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let offers_reconnect = notice.offers_reconnect();
        div()
            .id("native-cloud-tools-offline")
            .debug_selector(|| "native-cloud-tools-offline".into())
            .flex()
            .flex_row()
            .items_center()
            .gap(px(Theme::SPACE_SM))
            .px(px(12.))
            .py(px(6.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.))
                    .text_color(theme.text_muted)
                    .child(notice.text()),
            )
            .when(offers_reconnect, |strip| {
                strip.child(
                    crate::popover::btn_primary(
                        theme,
                        if reconnecting {
                            "Reconnecting…"
                        } else {
                            "Reconnect"
                        },
                    )
                    .id("native-cloud-tools-reconnect")
                    .debug_selector(|| "native-cloud-tools-reconnect".into())
                    .flex_none()
                    .when(reconnecting, |button| button.opacity(0.6))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !reconnecting {
                            this.reconnect_now(cx);
                        }
                    })),
                )
            })
    }
}
impl CloudConversation {
    /// A setup chat's build card and draft bar, above its composer.
    fn machine_setup_bar(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let proposals = self.transcript.read(cx).machine_setup_proposals();
        if proposals.is_empty() {
            return None;
        }
        if self.machine_setup_watch.is_none() {
            let cards =
                crate::machine_setup_cards::MachineSetupCards::shared(self.state.clone(), cx);
            self.machine_setup_watch = Some(cx.observe(&cards, |_, _, cx| cx.notify()));
        }
        // "Ask agent to fix" sends through this chat's composer; a message
        // wakes the sleeping setup computer.
        let composer = self.composer.downgrade();
        let fix: crate::machine_setup_cards::FixSender =
            std::rc::Rc::new(move |text, _window, cx| {
                if let Some(composer) = composer.upgrade() {
                    composer.update(cx, |composer, cx| composer.send_reply(text, cx));
                }
            });
        crate::machine_setup_cards::setup_panel(&proposals, fix, cx.entity_id(), cx)
    }
}

impl Render for CloudConversation {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        self.sync_progress(cx);
        let saved_history = (self.availability.owner()
            && self.state.read(cx).engine().is_none()
            && !self.history.retains_complete_live()
            && self
                .history
                .head
                .as_ref()
                .is_some_and(|head| head.older_message_sequence.is_some()))
        .then_some(self.history.older_read.is_some());
        self.transcript.update(cx, |transcript, cx| {
            transcript.set_saved_history(saved_history, cx)
        });
        let view_only = zuse_viewport::chat_sharing::row_sharing(&self.config)
            .filter(|_| !self.availability.revoked())
            .and_then(|sharing| sharing.view_only_note);
        let composer_visible =
            self.availability.owner() && self.computer.composer_enabled() && view_only.is_none();
        let composer_width =
            settings::current(cx).transcript_width + 2. * crate::composer::COMPOSER_OUTER_PAD;
        let notice = self.error.clone();
        let tools_offline = self.connection_notice(cx);
        let reconnecting = self.availability.connecting();
        let show_tray = notice.is_some() || tools_offline.is_some();
        let setup_bar = composer_visible
            .then(|| self.machine_setup_bar(cx))
            .flatten();
        div()
            .id("native-cloud-conversation")
            .size_full()
            .flex()
            .flex_col()
            // No top padding: the transcript's first row already clears the titlebar, as in a local chat
            // and on the launch screen, so padding here would park the first message a titlebar too low.
            .child(div().flex_1().min_h_0().child(self.transcript.clone()))
            .when(
                show_tray || composer_visible || view_only.is_some(),
                |view| {
                    view.child(
                        div()
                            .w_full()
                            .max_w(px(composer_width))
                            .mx_auto()
                            .pb(px(12.))
                            .when(show_tray, |stack| {
                                stack.child(
                                    div()
                                        .id("native-cloud-queue-tray")
                                        .debug_selector(|| "native-cloud-queue-tray".into())
                                        .mx(px(24.))
                                        .rounded_t(px(14.))
                                        .border_1()
                                        .border_b_0()
                                        .border_color(theme.border)
                                        .bg(theme.bg)
                                        .overflow_hidden()
                                        .when_some(notice, |tray, text| {
                                            tray.child(
                                                div()
                                                    .id("native-cloud-conversation-notice")
                                                    .px(px(12.))
                                                    .py(px(8.))
                                                    .text_size(px(12.))
                                                    .text_color(theme.text_muted)
                                                    .child(SensitiveText::new(text)),
                                            )
                                        })
                                        .when_some(tools_offline, |tray, offline| {
                                            tray.child(self.render_tools_offline(
                                                &theme,
                                                offline,
                                                reconnecting,
                                                cx,
                                            ))
                                        }),
                                )
                            })
                            .when_some(setup_bar, |stack, bar| {
                                stack.child(div().mx(px(24.)).mb(px(8.)).child(bar))
                            })
                            .when(composer_visible, |stack| stack.child(self.composer.clone()))
                            .when_some(view_only, |stack, note| {
                                stack.child(
                                    div()
                                        .id("native-cloud-view-only")
                                        .role(gpui::Role::Status)
                                        .w_full()
                                        .py(px(10.))
                                        .flex()
                                        .justify_center()
                                        .text_size(px(12.))
                                        .text_color(theme.text_muted)
                                        .child(note),
                                )
                            }),
                    )
                },
            )
    }
}

impl ChatSurface {
    /// A new cloud chat between Send and the conversation opening. It already
    /// reads as the conversation it becomes: the prompt is the first message,
    /// with the working line under it, laid out where the transcript puts
    /// them, so nothing moves when the conversation takes over.
    pub(super) fn render_cloud_launch_outlet(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let Some(prompt) = self.chat.composer().read(cx).cloud_launch_prompt() else {
            return div().into_any_element();
        };
        // A failed start says why on the status line; nothing spins here.
        let working = self.chat.composer().read(cx).cloud_launch_working();
        let width = crate::settings::transcript_width(cx);
        // The first message sits where the transcript puts a new chat's
        // first message when its send anchors it (the top, the reply below),
        // so the conversation that takes over shows it in the same place.
        div()
            .id("cloud-launch-outlet")
            .debug_selector(|| "cloud-launch-outlet".into())
            .size_full()
            .flex()
            .flex_col()
            .justify_start()
            .pt(px(crate::transcript::FIRST_ROW_TOP_GAP_PX))
            .child(
                div().w_full().flex().justify_center().px(px(48.0)).child(
                    div()
                        .w_full()
                        .max_w(px(width))
                        .min_w_0()
                        .child(
                            div().w_full().flex().justify_end().child(
                                div()
                                    .id("cloud-launch-prompt")
                                    .debug_selector(|| "cloud-launch-prompt".into())
                                    .min_w_0()
                                    .max_w(px(width * 0.8))
                                    .bg(theme.user_bubble_fill())
                                    .rounded(px(12.0))
                                    .rounded_tr(px(4.0))
                                    .px(px(14.0))
                                    .py(px(8.0))
                                    .text_size(crate::typography::text_md())
                                    .line_height(crate::typography::ui_rems(
                                        crate::transcript::USER_LINE_HEIGHT,
                                    ))
                                    .text_color(theme.text)
                                    .opacity(0.65)
                                    .child(SensitiveText::new(prompt)),
                            ),
                        )
                        .when(working, |column| {
                            column.child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(Theme::SPACE_SM))
                                    .pt(px(Theme::SPACE_LG))
                                    .child(crate::loaders::retro_loader(
                                        "cloud-launch-working",
                                        11.0,
                                        theme.loader_glyph(),
                                    ))
                                    .child(
                                        div()
                                            .text_size(crate::typography::text_xs())
                                            .text_color(theme.text_muted)
                                            .child(crate::transcript::working_word(
                                                false, false, 0, None, 0,
                                            )),
                                    ),
                            )
                        }),
                ),
            )
            .into_any_element()
    }

    pub(super) fn sleep_cloud_computer(
        &mut self,
        view: Entity<CloudConversation>,
        cx: &mut Context<Self>,
    ) {
        let workspace = view.read(cx).target.workspace.clone();
        let drafted = self
            .chat
            .front
            .cloud()
            .into_iter()
            .chain(self.chat.cloud_tabs.conversations())
            .map(|tab| tab.read(cx))
            .find(|tab| {
                tab.target.workspace == workspace
                    && tab.composer.read(cx).unsent_input_key(cx).is_some()
            })
            .map(|tab| tab.tab_title(cx));
        if let Some(title) = drafted {
            crate::toast::error(
                cx,
                format!(
                    "\"{title}\" has an unsent draft. Send or clear it before putting this computer to sleep."
                ),
            );
            return;
        }
        view.update(cx, |view, cx| view.sleep(cx));
    }

    pub(super) fn open_cloud_conversation(
        &mut self,
        target: CloudTarget,
        row: Value,
        launch: Value,
        cx: &mut Context<Self>,
    ) {
        self.sync_cloud_tab_scope(cx);
        let state = self.local_state.read(cx);
        if state.cloud_user_id() != Some(target.subject.as_str())
            || state.cloud_organization_id() != target.organization.as_deref()
        {
            return;
        }
        if !self.cloud_tab_navigation_ready(cx) {
            return;
        }
        // A deleted computer's conversation never opens again; an archived
        // one opened from a live row (restored) is no longer ended.
        let ended = self
            .local_state
            .read(cx)
            .conversation_gone(crate::state::Conversation::Cloud(&target.workspace));
        match ended {
            Some(crate::state::Ended::Archived) => {
                self.local_state.update(cx, |state, _| {
                    state.reopen_cloud_conversation(&target.workspace);
                });
            }
            Some(ended) => {
                crate::toast::error(cx, ended.text());
                return;
            }
            None => {}
        }
        if let Some(front) = self.chat.front.cloud().cloned()
            && front.read(cx).target.same_conversation(&target)
        {
            self.show_front(super::front_conversation::Front::Cloud(front), cx);
            self.set_route(Route::Chat, cx);
            return;
        }
        // Chats left with a single tab are forgotten as this one opens.
        self.chat
            .cloud_tabs
            .forget_single_tab_chats(&target.workspace, cx);
        if let Some(view) = self.chat.cloud_tabs.retained(&target, cx) {
            self.select_cloud_view(view, cx);
            return;
        }
        self.track_current_cloud_canvas(cx);
        // A conversation still working in the background comes back as is.
        let view = match self.background_cloud_conversation(&target, cx) {
            Some(view) => view,
            None => self.new_cloud_conversation_view(target, row, launch, cx),
        };
        // The chat shows its own tabs; a canvas still creating a chat keeps
        // it (the sidebar reopens it).
        self.retain_cloud_tab(&view, cx);
        self.show_front(super::front_conversation::Front::Cloud(view), cx);
        self.set_route(Route::Chat, cx);
        cx.notify();
    }

    /// A cloud conversation view for `target`, its row enriched with the
    /// repository's name from the account's project list.
    pub(super) fn new_cloud_conversation_view(
        &mut self,
        target: CloudTarget,
        row: Value,
        launch: Value,
        cx: &mut Context<Self>,
    ) -> Entity<CloudConversation> {
        // The computer record names its project only by id; carry the
        // repository's name in from the account's project list.
        let mut row = row;
        let project_id = row["projectId"]
            .as_str()
            .or_else(|| launch["projectId"].as_str())
            .map(str::to_owned);
        if let Some(project) = project_id.and_then(|id| {
            self.local_state
                .read(cx)
                .cloud_sidebar_projects(cx)
                .into_iter()
                .find(|project| project["projectId"].as_str() == Some(id.as_str()))
        }) && let Some(object) = row.as_object_mut()
        {
            for key in ["displayName", "repositoryIdentity", "repositoryUrl"] {
                if let Some(value) = project.get(key).filter(|value| value.is_string()) {
                    let field = if key == "displayName" {
                        "repositoryDisplayName"
                    } else {
                        key
                    };
                    object.entry(field).or_insert_with(|| value.clone());
                }
            }
        }
        let links = Self::session_links(Some(target.initial_session.clone()), cx);
        let view = cx.new(|cx| CloudConversation::new(target, row, launch, self.boot.clone(), cx));
        view.update(cx, |view, cx| view.set_link_handler(links, cx));
        self.track_cloud_conversation(&view, cx);
        view
    }
}

/// The window's calls into its chat area (see `Shell::with_chat`).
impl Shell {
    pub(super) fn open_cloud_conversation(
        &mut self,
        target: CloudTarget,
        row: Value,
        launch: Value,
        cx: &mut Context<Self>,
    ) {
        self.with_chat(cx, |chat, cx| {
            chat.open_cloud_conversation(target, row, launch, cx)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};

    /// Owner screenshot, prod 2026-12-17 11:46Z: "Run failed" with Retry,
    /// and the working line still under it. A message whose run ended
    /// with an error is settled; only a reply counts as the gate's answer.
    #[test]
    fn a_failed_run_settles_its_message_without_a_reply() {
        let entry = |id: &str, role, parts| zuse_model::SessionMessageEntry {
            id: id.into(),
            role,
            parts,
            created_at: 0,
            device_id: "runtime".into(),
            status: Some(zuse_model::MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        };
        let mut transcript = vec![entry(
            "ask",
            zuse_model::MessageRole::User,
            vec![zuse_model::MessagePart::Text {
                id: "t".into(),
                text: "hello".into(),
            }],
        )];
        assert!(!latest_message_settled(&transcript), "still waiting");
        transcript.push(entry(
            "failed",
            zuse_model::MessageRole::Assistant,
            vec![zuse_model::MessagePart::Error {
                id: "e".into(),
                message: "Model request failed (model_inventory_unavailable)".into(),
            }],
        ));
        assert!(latest_message_settled(&transcript), "the error settles it");
        assert!(!latest_message_answered(&transcript), "but is no reply");
    }

    /// 2026-12-24: flow 3 took the reply on screen for the answer to a
    /// message the conversation did not show yet, in every run.
    #[test]
    fn a_reply_is_what_the_agent_said_after_its_own_message() {
        let entry = |role, text: &str| zuse_model::SessionMessageEntry {
            id: text.into(),
            role,
            parts: vec![zuse_model::MessagePart::Text {
                id: "t".into(),
                text: text.into(),
            }],
            created_at: 0,
            device_id: "runtime".into(),
            status: Some(zuse_model::MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        };
        use zuse_model::MessageRole::{Assistant, User};
        let mut transcript = vec![entry(User, "first"), entry(Assistant, "e2e-ok")];
        assert_eq!(reply_after(&transcript, "second"), None, "not shown yet");
        transcript.push(entry(User, "say second"));
        assert_eq!(reply_after(&transcript, "second").as_deref(), Some(""));
        transcript.push(entry(Assistant, "again"));
        transcript.push(entry(User, "third"));
        transcript.push(entry(Assistant, "later"));
        assert_eq!(reply_after(&transcript, "second").as_deref(), Some("again"));
        assert_eq!(reply_after(&transcript, "first").as_deref(), Some("e2e-ok"));
    }
    fn initialize(cx: &mut App) {
        gpui_base::init(cx);
        cx.set_global(Theme::default());
        crate::app_menus::init(cx);
    }
    fn boot(path: &std::path::Path) -> EngineBootConfig {
        EngineBootConfig {
            target: None,
            data_dir: path.into(),
            ipc_port: 0,
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None,
            org_id: None,
            workos_client_id: None,
            default_harness: zuse_protocol::HarnessId::Mock,
        }
    }
    struct RetiredEnvironmentController {
        awake: std::sync::atomic::AtomicBool,
        environment_calls: std::sync::Mutex<Vec<Value>>,
        requests: std::sync::Mutex<Vec<Value>>,
        admit: tokio::sync::Semaphore,
    }
    fn retained_history(awake: bool) -> Value {
        json!({"accountId":"owner","organizationId":null,"workspace":{"workspaceId":"task","providerId":"boxd","state":if awake{"ready"}else{"paused"},"desiredState":if awake{"ready"}else{"paused"}},"head":{"schemaVersion":1,"payloadFormat":"fixture","workspaceId":"task","sessionId":"session","runtimeGeneration":1,"cursor":{"epoch":"fixture","version":1},"chat":{"id":"session","deviceId":"cloud:task","archived":false,"createdAt":"2026-10-31T00:00:00Z","title":"Retained work"},"conversations":[],"transcript":{"reset":[{"id":"saved-user","role":"user","parts":[{"id":"saved-text","kind":"text","text":"Earlier saved work"}],"createdAt":1,"deviceId":"cloud:task"}]},"queue":[],"queuePaused":false,"olderMessageSequence":null}})
    }
    #[test]
    fn qualified_models_keep_native_execution_with_provider_launch_metadata() {
        assert_eq!(
            cloud_harness(&json!({"agent":"codex","model":"chatgpt/future"})),
            Some(zuse_protocol::HarnessId::Zuse)
        );
        assert_eq!(
            cloud_harness(&json!({"agent":"grok","model":"supergrok/future"})),
            Some(zuse_protocol::HarnessId::Zuse)
        );
        assert_eq!(
            cloud_harness(&json!({"agent":"codex","model":"legacy-model"})),
            Some(zuse_protocol::HarnessId::Codex)
        );
    }
    #[async_trait::async_trait]
    impl zuse_rpc::RpcService for RetiredEnvironmentController {
        async fn handle(
            &self,
            method: &str,
            params: Value,
        ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
            use futures::StreamExt as _;
            let pending = |initial: Value| {
                zuse_rpc::RpcReply::Stream(Box::pin(
                    futures::stream::once(async move { initial }).chain(futures::stream::pending()),
                ))
            };
            match method {
                methods::CLOUD_ACCOUNT_STATUS => {
                    Ok(pending(json!({"user":{"id":"owner"},"orgId":null})))
                }
                methods::CLOUD_EVENTS => Ok(zuse_rpc::RpcReply::Stream(Box::pin(
                    futures::stream::pending(),
                ))),
                methods::CLOUD_HISTORY => Ok(zuse_rpc::RpcReply::Value(retained_history(
                    self.awake.load(std::sync::atomic::Ordering::SeqCst),
                ))),
                methods::CLOUD_ENVIRONMENT => {
                    self.environment_calls.lock().unwrap().push(params);
                    Ok(pending(
                        if self.awake.load(std::sync::atomic::Ordering::SeqCst) {
                            json!({"state":"ready","epoch":2})
                        } else {
                            json!({"state":"blocked","epoch":1,"message":zuse_engine::cloud::environment::PAUSING_MESSAGE})
                        },
                    ))
                }
                methods::OUTBOX_SEND => {
                    self.requests.lock().unwrap().push(params.clone());
                    self.admit.acquire().await.unwrap().forget();
                    self.awake.store(true, std::sync::atomic::Ordering::SeqCst);
                    Ok(zuse_rpc::RpcReply::Value(
                        crate::composer::cloud::test_chat::taken(&params),
                    ))
                }
                methods::CLOUD_RPC => {
                    let request = params["requestId"].clone();
                    let value = match params["method"].as_str().unwrap_or_default() {
                        methods::ENGINE_INFO => {
                            json!({"id":request,"ok":{"deviceId":"cloud:task","workspaceScope":"synced","capabilities":[]}})
                        }
                        methods::WATCH_CHATS => {
                            json!({"id":request,"item":[retained_history(true)["head"]["chat"].clone()]})
                        }
                        methods::WATCH_DOC_MESSAGES => {
                            json!({"id":request,"item":retained_history(true)["head"]["transcript"]})
                        }
                        _ => json!({"id":request,"ok":[]}),
                    };
                    // RpcReply::Stream supplies the controller's outer item.
                    // Its payload is already the complete guest server frame.
                    Ok(pending(value))
                }
                _ => Err(zuse_rpc::RpcError::UnknownMethod(method.into())),
            }
        }
    }
    #[gpui::test]
    fn paused_history_and_retired_transport_send_reopens_passively_without_losing_native_canvas(
        cx: &mut TestAppContext,
    ) {
        use std::sync::{Arc, Mutex, atomic::AtomicBool};
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        cx.update(|cx| {
            initialize(cx);
            gpui_tokio::init_from_handle(cx, runtime.handle().clone());
        });
        let service = Arc::new(RetiredEnvironmentController {
            awake: AtomicBool::new(false),
            environment_calls: Mutex::new(vec![]),
            requests: Mutex::new(vec![]),
            admit: tokio::sync::Semaphore::new(0),
        });
        let controller =
            crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(service.clone()));
        let old_engine = controller.clone();
        let directory = tempfile::tempdir().unwrap();
        let view=cx.new(|cx|CloudConversation::new(CloudTarget{controller: controller.into(),subject:"owner".into(),organization:None,workspace:"task".into(),initial_session:"session".into()},json!({"workspaceId":"task","agent":"codex","model":"gpt-6.1-sol","runtimeMode":"full-access"}),Value::Null,boot(directory.path()),cx));
        view.update(cx, |view, cx| {
            view.account = None;
            view.apply(availability::Event::Authorized, cx);
            view.state
                .update(cx, |state, _| state.set_test_engine(old_engine));
            view.apply_history(retained_history(false), cx);
        });
        for _ in 0..12 {
            cx.run_until_parked();
            runtime.block_on(async {
                tokio::task::yield_now().await;
            });
        }
        let (composer_id, state_id) = view.read_with(cx, |view, _| {
            (view.composer.entity_id(), view.state.entity_id())
        });
        view.update(cx, |view, cx| {
            view.composer.update(cx, |composer, cx| {
                composer
                    .input
                    .update(cx, |input, cx| input.set_text("Continue retained work", cx));
                composer.send_for_test("Continue retained work".into(), false, cx);
            })
        });
        for _ in 0..12 {
            cx.run_until_parked();
            runtime.block_on(async {
                tokio::task::yield_now().await;
            });
        }
        {
            let requests = service.requests.lock().unwrap();
            assert_eq!(requests.len(), 1);
            assert_eq!(
                (
                    &requests[0]["submit"]["content"]["text"],
                    &requests[0]["submit"]["intent"]
                ),
                (&json!("Continue retained work"), &json!("run")),
                "Send hands the message over despite blocked transport"
            );
        }
        view.update(cx, |view, cx| {
            view.composer.update(cx, |composer, cx| {
                composer
                    .input
                    .update(cx, |input, cx| input.set_text("Next retained draft", cx))
            })
        });
        service.admit.add_permits(1);
        for _ in 0..40 {
            cx.run_until_parked();
            runtime.block_on(async {
                tokio::task::yield_now().await;
            });
        }
        cx.run_until_parked();
        view.read_with(cx, |view, cx| {
            assert_eq!(view.composer.entity_id(), composer_id);
            assert_eq!(view.state.entity_id(), state_id);
            assert_eq!(
                view.composer.read(cx).input.read(cx).text(),
                "Next retained draft"
            );
            assert!(
                view.state
                    .read(cx)
                    .transcript
                    .iter()
                    .any(|entry| entry.id == "saved-user")
            );
            assert!(
                view.state.read(cx).engine().is_some(),
                "fresh passive connection must attach after retired handle"
            );
            assert_eq!(
                view.state
                    .read(cx)
                    .engine()
                    .unwrap()
                    .engine_info()
                    .device_id,
                "cloud:task",
                "old memory-test engine must be replaced"
            );
        });
        let calls = service.environment_calls.lock().unwrap();
        assert!(
            calls.len() >= 2,
            "durable foreground admission must reopen the retired environment"
        );
        assert!(
            calls.iter().all(|p| p["interactiveResume"] == false),
            "attachment must not issue a second Resume"
        );
        assert_eq!(
            service.requests.lock().unwrap().len(),
            1,
            "one durable Run only"
        );
        drop(calls);
        view.update(cx, |view, cx| view.revoke(cx));
        for _ in 0..12 {
            cx.run_until_parked();
            runtime.block_on(async {
                tokio::task::yield_now().await;
            });
        }
    }
    /// Records every call with its params; answers with a pending stream.
    struct RecordingController(std::sync::Mutex<Vec<(String, Value)>>);
    #[async_trait::async_trait]
    impl zuse_rpc::RpcService for RecordingController {
        async fn handle(
            &self,
            method: &str,
            params: Value,
        ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
            self.0.lock().unwrap().push((method.to_owned(), params));
            Ok(zuse_rpc::RpcReply::Stream(Box::pin(
                futures::stream::pending(),
            )))
        }
    }
    /// The menu's Update computer (Hand off's "Update computer to hand
    /// off", sync's Update computer) moves the computer onto the newest
    /// base; recreating it on the same one would leave the old runtime.
    #[gpui::test]
    fn the_menus_update_computer_recreates_onto_the_latest_base(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let directory = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            initialize(cx);
            gpui_tokio::init_from_handle(cx, runtime.handle().clone());
            settings::init(UiSettings::default(), directory.path(), cx);
            crate::history::init(
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                cx,
            );
        });
        let service = std::sync::Arc::new(RecordingController(Default::default()));
        let controller =
            crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(service.clone()));
        let view = cx.new(|cx| {
            CloudConversation::new(
                CloudTarget {
                    controller: controller.into(),
                    subject: "owner".into(),
                    organization: None,
                    workspace: "task".into(),
                    initial_session: "first".into(),
                },
                json!({"workspaceId":"task","initialSessionId":"first","agent":"codex","model":"fixture"}),
                Value::Null,
                boot(directory.path()),
                cx,
            )
        });
        view.update(cx, |view, cx| {
            view.account = None;
            view.apply(availability::Event::Authorized, cx);
            view.computer.metadata = json!({"workspaceId":"task","state":"ready",
                "computerRecreationCanEdit":true,"computerRecreationAvailable":true});
            assert!(view.update_computer_action().is_some());
            view.update_computer(cx);
        });
        for _ in 0..4 {
            cx.run_until_parked();
            runtime.block_on(tokio::time::sleep(std::time::Duration::from_millis(10)));
        }
        let calls = service.0.lock().unwrap();
        let starts: Vec<_> = calls
            .iter()
            .filter(|(method, _)| method == methods::CLOUD_COMPUTER_RECREATION)
            .collect();
        assert_eq!(starts.len(), 1, "one recreation request: {calls:?}");
        let params = &starts[0].1;
        assert_eq!(params["action"], "start");
        assert_eq!(params["targetRelease"], "latest");
        assert_eq!(params["workspaceId"], "task");
    }
    /// A computer still being set up takes no pause, though its early
    /// connection is open: the computer card has no such row then.
    #[gpui::test]
    fn sleep_is_offered_only_when_the_server_takes_it(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let directory = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            initialize(cx);
            gpui_tokio::init_from_handle(cx, runtime.handle().clone());
            settings::init(UiSettings::default(), directory.path(), cx);
            crate::history::init(
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                cx,
            );
        });
        let service = std::sync::Arc::new(RecordingController(Default::default()));
        let controller =
            crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(service.clone()));
        let view = cx.new(|cx| {
            CloudConversation::new(
                CloudTarget {
                    controller: controller.into(),
                    subject: "owner".into(),
                    organization: None,
                    workspace: "task".into(),
                    initial_session: "first".into(),
                },
                json!({"workspaceId":"task","initialSessionId":"first","agent":"codex","model":"fixture"}),
                Value::Null,
                boot(directory.path()),
                cx,
            )
        });
        view.update(cx, |view, cx| {
            view.account = None;
            view.apply(availability::Event::Authorized, cx);
            view.apply(
                availability::Event::Environment {
                    status: &json!({"state":"ready"}),
                    interactive: false,
                },
                cx,
            );
        });
        for (state, offered) in [
            ("queued", false),
            ("provisioning", false),
            ("setup", false),
            ("ready", true),
            ("paused", true),
            ("failed", false),
        ] {
            view.update(cx, |view, cx| {
                view.computer.metadata = json!({"workspaceId":"task","state":state});
                let summary = view.computer_summary(cx);
                let rows = super::super::session_info::cloud_menu_rows(&summary, false);
                let row = super::super::session_info::CloudMenuRow::Sleep;
                assert_eq!(rows.contains(&row), offered, "{state}");
                assert_eq!(summary.sleeping, state == "paused");
            });
        }
    }

    /// While Update computer from the menu runs, the computer reads
    /// "Updating computer" with its step, never "Sleeping" or "not
    /// available", though the old machine is stopped; the composer shows
    /// the same step, and Hand off and Update computer are off until ready.
    #[gpui::test]
    fn an_updating_computer_says_its_step_instead_of_sleeping(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let directory = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            initialize(cx);
            gpui_tokio::init_from_handle(cx, runtime.handle().clone());
            settings::init(UiSettings::default(), directory.path(), cx);
            crate::history::init(
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                cx,
            );
        });
        let service = std::sync::Arc::new(RecordingController(Default::default()));
        let controller =
            crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(service.clone()));
        let view = cx.new(|cx| {
            CloudConversation::new(
                CloudTarget {
                    controller: controller.into(),
                    subject: "owner".into(),
                    organization: None,
                    workspace: "task".into(),
                    initial_session: "first".into(),
                },
                json!({"workspaceId":"task","initialSessionId":"first","agent":"codex","model":"fixture"}),
                Value::Null,
                boot(directory.path()),
                cx,
            )
        });
        view.update(cx, |view, cx| {
            view.account = None;
            view.apply(availability::Event::Authorized, cx);
            view.computer.metadata = json!({"workspaceId":"task","state":"ready",
                "computerRecreationCanEdit":true,"computerRecreationAvailable":true});
            assert!(!view.computer_updating(cx));
            view.update_computer(cx);
            // Asked for, before the server answers: already updating here.
            assert!(view.computer_updating(cx));
        });
        // The old machine is stopped while its files are backed up.
        let steps = [
            (
                json!({"state":"paused","desiredState":"paused","statusCode":"archive-uploading",
                    "computerRecreation":{"operationId":"op","state":"capturing"}}),
                Some(computer::BACKING_UP),
            ),
            (
                json!({"state":"paused","desiredState":"paused",
                    "computerRecreation":{"operationId":"op","state":"retiring"}}),
                Some(computer::CREATING),
            ),
            (
                json!({"state":"starting","desiredState":"running",
                    "computerRecreation":{"operationId":"op","state":"restoring"}}),
                Some(computer::RESTORING),
            ),
            (
                json!({"state":"ready","desiredState":"running",
                    "computerRecreation":{"operationId":"op","state":"ready"}}),
                None,
            ),
        ];
        for (row, step) in steps {
            let mut row = row;
            row["workspaceId"] = json!("task");
            view.update(cx, |view, cx| {
                view.apply_computer_metadata(&row, cx);
                let summary = view.computer_summary(cx);
                assert_eq!(summary.step, step, "{row}");
                let composer_step = view.composer.read(cx).cloud_computer_update_step();
                assert_eq!(composer_step, step, "{row}");
                if step.is_some() {
                    assert_eq!(summary.label, "Updating computer");
                    assert!(!summary.sleeping, "never Sleeping while updating");
                    assert!(view.computer_updating(cx));
                } else {
                    assert_eq!(summary.label, "Running");
                }
            });
        }
    }
    /// The chat's own state is the cloud computer's and lists no devices;
    /// Hand off reads the app's account state, so every device of the
    /// account shows by its own name.
    #[gpui::test]
    fn hand_off_lists_the_accounts_devices_by_their_names(cx: &mut TestAppContext) {
        struct Pending;
        #[async_trait::async_trait]
        impl zuse_rpc::RpcService for Pending {
            async fn handle(
                &self,
                _method: &str,
                _params: Value,
            ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
                Ok(zuse_rpc::RpcReply::Stream(Box::pin(
                    futures::stream::pending(),
                )))
            }
        }
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let directory = tempfile::tempdir().unwrap();
        cx.update(initialize);
        let controller = crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(
            std::sync::Arc::new(Pending),
        ));
        let now = chrono::Utc::now();
        let cap = zuse_protocol::capabilities::CLOUD_HANDOFF_DESTINATION_V1;
        let device = |id: &str, name: &str, platform: &str| -> zuse_protocol::Device {
            serde_json::from_value(json!({
                "id": id, "name": name, "platform": platform,
                "lastSeenAt": now, "capabilities": [cap],
            }))
            .unwrap()
        };
        let account = cx.new(|_| {
            let mut state = AppState::new();
            state.connection = ConnectionStatus::Ready;
            state.local_device_id = Some("mac".into());
            state.devices = vec![
                device("mac", "MacBook Pro", "macos"),
                device("box", "build-box", "linux"),
            ];
            state
        });
        let view = cx.new(|cx| {
            CloudConversation::new(
                CloudTarget {
                    controller: controller.into(),
                    subject: "owner".into(),
                    organization: None,
                    workspace: "task".into(),
                    initial_session: "first".into(),
                },
                json!({"workspaceId":"task","initialSessionId":"first"}),
                Value::Null,
                boot(directory.path()),
                cx,
            )
        });
        view.update(cx, |view, cx| {
            // Alone, the chat knows only this computer.
            assert_eq!(view.handoff_destinations(cx).len(), 1);
            view.set_account_state(&account);
            let list = view.handoff_destinations(cx);
            let names: Vec<_> = list.iter().map(|d| d.name.as_str()).collect();
            assert_eq!(names, ["MacBook Pro", "build-box"]);
            assert_eq!(list[0].device_id, None, "this computer moves locally");
            assert!(list[0].here.is_some() && list[1].here.is_none());
            assert!(list.iter().all(|d| d.online && d.supported));
        });
    }
    /// Zuse cloud that never answers.
    struct NoAnswer;
    #[async_trait::async_trait]
    impl zuse_rpc::RpcService for NoAnswer {
        async fn handle(
            &self,
            _method: &str,
            _params: Value,
        ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
            Ok(zuse_rpc::RpcReply::Stream(Box::pin(
                futures::stream::pending(),
            )))
        }
    }
    /// A computer action asks in a dialog over the app: the menu closes,
    /// Enter confirms only when the server allows the action, Escape cancels.
    #[gpui::test]
    fn computer_actions_confirm_in_a_dialog_outside_the_menu(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let directory = tempfile::tempdir().unwrap();
        cx.update(initialize);
        let controller = crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(
            std::sync::Arc::new(NoAnswer),
        ));
        let view = cx.new(|cx| {
            CloudConversation::new(
                CloudTarget {
                    controller: controller.into(),
                    subject: "owner".into(),
                    organization: None,
                    workspace: "task".into(),
                    initial_session: "first".into(),
                },
                json!({"workspaceId":"task","initialSessionId":"first"}),
                Value::Null,
                boot(directory.path()),
                cx,
            )
        });
        let key = |name: &str| gpui::KeyDownEvent {
            keystroke: crate::settings::keybindings::parse_keystroke(name).unwrap(),
            is_held: false,
            prefer_character_input: false,
        };
        view.update(cx, |view, cx| {
            view.account = None;
            view.apply(availability::Event::Authorized, cx);
            view.open_computer(cx);
            assert!(view.computer.open);
            view.ask_computer_action(computer::Action::Recreate, cx);
            assert!(!view.computer.open, "the menu closes for the dialog");
            assert_eq!(view.computer.dialog, Some(computer::Action::Recreate));
            assert!(
                view.render_computer_dialog(gpui::size(px(1000.), px(800.)), cx)
                    .is_some()
            );
            // Not allowed by the server yet: Enter runs nothing.
            assert!(view.computer_dialog_key(&key("enter"), cx));
            assert!(view.operation.is_none());
            view.computer.metadata = json!({"workspaceId":"task","state":"ready",
                "computerRecreationCanEdit":true,"computerRecreationAvailable":true});
            assert!(view.computer_dialog_key(&key("enter"), cx));
            assert!(view.operation.is_some(), "Enter confirms");
            assert_eq!(view.computer.dialog, Some(computer::Action::Recreate));
            assert!(view.computer_dialog_key(&key("escape"), cx));
            assert_eq!(view.computer.dialog, None, "Escape cancels");
            assert!(!view.computer_dialog_key(&key("escape"), cx));
        });
    }
    /// A confirm that can't run says why in the dialog, and is pale under
    /// the pointer too; once the server takes the action, it runs.
    #[gpui::test]
    fn a_computer_dialog_that_cannot_run_says_why(cx: &mut TestAppContext) {
        struct Dialog(Entity<CloudConversation>);
        impl Render for Dialog {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let size = window.viewport_size();
                div().size_full().children(
                    self.0
                        .update(cx, |view, cx| view.render_computer_dialog(size, cx)),
                )
            }
        }
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let directory = tempfile::tempdir().unwrap();
        cx.update(initialize);
        let controller = crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(
            std::sync::Arc::new(NoAnswer),
        ));
        let view = cx.new(|cx| {
            CloudConversation::new(
                CloudTarget {
                    controller: controller.into(),
                    subject: "owner".into(),
                    organization: None,
                    workspace: "task".into(),
                    initial_session: "first".into(),
                },
                json!({"workspaceId":"task","initialSessionId":"first"}),
                Value::Null,
                boot(directory.path()),
                cx,
            )
        });
        view.update(cx, |view, cx| {
            view.account = None;
            view.apply(availability::Event::Authorized, cx);
        });
        let shown = view.clone();
        let (_, cx) = cx.add_window_view(move |_, _| Dialog(shown));
        let ready = json!({"workspaceId":"task","state":"ready","taskCommandCanEdit":true,
            "runtimeRepairCanEdit":true,"runtimeRepairAvailable":true,
            "computerRecreationCanEdit":true,"computerRecreationAvailable":true});
        let short = json!({"workspaceId":"task","state":"ready"});
        for action in [
            computer::Action::Restart,
            computer::Action::Recreate,
            computer::Action::Delete,
            computer::Action::RetryRestart,
            computer::Action::RetryRecreate,
            computer::Action::RetryStart,
            computer::Action::Continue,
            computer::Action::Discard,
        ] {
            view.update(cx, |view, cx| {
                view.computer.metadata = short.clone();
                view.ask_computer_action(action, cx);
            });
            cx.run_until_parked();
            assert!(
                cx.debug_bounds("computer-dialog-why").is_some(),
                "{action:?} says nothing"
            );
        }
        view.update(cx, |view, cx| {
            view.computer.metadata = ready;
            view.ask_computer_action(computer::Action::Restart, cx);
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("computer-dialog-why").is_none());
        let confirm = cx.debug_bounds("computer-dialog-confirm").expect("shown");
        cx.simulate_click(confirm.center(), gpui::Modifiers::none());
        view.update(cx, |view, _| {
            assert!(view.operation.is_some(), "a click restarts")
        });
    }
    /// "+" opens the new conversation on what is known of the computer now,
    /// not on the row this conversation was opened with.
    #[gpui::test]
    fn a_new_conversation_starts_from_the_computers_current_state(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let directory = tempfile::tempdir().unwrap();
        cx.update(initialize);
        let controller = crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(
            std::sync::Arc::new(NoAnswer),
        ));
        let view = cx.new(|cx| {
            CloudConversation::new(
                CloudTarget {
                    controller: controller.into(),
                    subject: "owner".into(),
                    organization: None,
                    workspace: "task".into(),
                    initial_session: "first".into(),
                },
                json!({"workspaceId":"task","state":"provisioning","chatId":"thread",
                    "title":"First","model":"m"}),
                Value::Null,
                boot(directory.path()),
                cx,
            )
        });
        view.update(cx, |view, cx| {
            view.apply_computer_metadata(
                &json!({"workspaceId":"task","state":"ready","title":"First","model":"m"}),
                cx,
            );
            let row = view.sibling_row("second", cx);
            assert_eq!(row["state"], "ready");
            assert_eq!(row["chatId"], "thread");
            assert!(row["title"].is_null() && row["model"].is_null());
        });
    }
    struct ProvisionalHistoryController {
        fresh_failure: Option<&'static str>,
        events: std::sync::Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<Value>>>,
        all_requests: std::sync::Mutex<Vec<(String, Value)>>,
        cache: tokio::sync::Semaphore,
        fresh: tokio::sync::Semaphore,
        requests: std::sync::Mutex<Vec<Value>>,
    }
    #[async_trait::async_trait]
    impl zuse_rpc::RpcService for ProvisionalHistoryController {
        async fn handle(
            &self,
            method: &str,
            params: Value,
        ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
            use futures::StreamExt as _;
            self.all_requests
                .lock()
                .unwrap()
                .push((method.into(), params.clone()));
            match method {
                methods::CLOUD_ACCOUNT_STATUS => Ok(zuse_rpc::RpcReply::Stream(Box::pin(
                    futures::stream::once(async { json!({"user":{"id":"owner"},"orgId":null}) })
                        .chain(futures::stream::pending()),
                ))),
                methods::CLOUD_HISTORY => {
                    self.requests.lock().unwrap().push(params.clone());
                    if params["beforeSequence"].as_i64().is_some() {
                        return Err(match self.fresh_failure {
                            Some("older-permission-denied") => zuse_rpc::RpcError::Failed(
                                "You do not have access to this workspace.".into(),
                            ),
                            Some("older-transport-error") => zuse_rpc::RpcError::Transport(
                                "synthetic older-page network unavailable".into(),
                            ),
                            _ => zuse_rpc::RpcError::Failed("unexpected older request".into()),
                        });
                    }
                    let cached = params["cacheOnly"] == true;
                    if cached {
                        self.cache.acquire().await.unwrap().forget();
                    } else {
                        self.fresh.acquire().await.unwrap().forget();
                    }
                    if !cached {
                        match self.fresh_failure {
                            Some("permission-denied") => {
                                return Err(zuse_rpc::RpcError::Failed(
                                    "You do not have access to this workspace.".into(),
                                ));
                            }
                            Some("session-denied") => return Err(zuse_rpc::RpcError::Failed("Cloud could not verify your session. Reconnect in Settings → General.".into())),
                            Some("workspace-missing") => return Err(zuse_rpc::RpcError::Capability("workspace_not_found".into())),
                            Some("capability-denied") => {
                                return Err(zuse_rpc::RpcError::Capability(
                                    "workspace_access_denied".into(),
                                ));
                            }
                            Some("transport-error") => {
                                return Err(zuse_rpc::RpcError::Transport(
                                    "synthetic network unavailable".into(),
                                ));
                            }
                            _ => {}
                        }
                    }
                    let mut value = retained_history(false);
                    if matches!(
                        self.fresh_failure,
                        Some("older-permission-denied" | "older-transport-error")
                    ) {
                        value["head"]["olderMessageSequence"] = json!(1);
                    }
                    value["head"]["cursor"]["version"] = json!(if cached { 99 } else { 2 });
                    value["head"]["transcript"]["reset"][0]["id"] =
                        json!(if cached { "cached-user" } else { "fresh-user" });
                    if cached {
                        value["provisional"] = json!(true);
                        value["workspace"] = json!({"state":"ready"});
                        value["head"]["chat"]["config"] = json!({"harness":"grok","model":"grok-4.7","sandbox":"danger-full-access","modelOptions":{}});
                    }
                    Ok(zuse_rpc::RpcReply::Value(value))
                }
                methods::CLOUD_EVENTS => {
                    let receiver = self.events.lock().unwrap().take().unwrap();
                    Ok(zuse_rpc::RpcReply::Stream(Box::pin(
                        futures::stream::unfold(receiver, |mut receiver| async {
                            receiver.recv().await.map(|value| (value, receiver))
                        }),
                    )))
                }
                methods::CLOUD_ENVIRONMENT => Ok(zuse_rpc::RpcReply::Stream(Box::pin(
                    futures::stream::pending(),
                ))),
                _ => Err(zuse_rpc::RpcError::UnknownMethod(method.into())),
            }
        }
    }
    fn provisional_cache_fixture(cx: &mut TestAppContext, scenario: &str) {
        use std::sync::{Arc, Mutex};
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        cx.update(|cx| {
            initialize(cx);
            gpui_tokio::init_from_handle(cx, runtime.handle().clone());
        });
        let (events_tx, events_rx) = tokio::sync::mpsc::unbounded_channel();
        let service = Arc::new(ProvisionalHistoryController {
            events: Mutex::new(Some(events_rx)),
            all_requests: Mutex::new(vec![]),
            fresh_failure: match scenario {
                "permission-denied" => Some("permission-denied"),
                "session-denied" => Some("session-denied"),
                "capability-denied" => Some("capability-denied"),
                "workspace-missing" => Some("workspace-missing"),
                "transport-error" => Some("transport-error"),
                "older-permission-denied" => Some("older-permission-denied"),
                "older-transport-error" => Some("older-transport-error"),
                _ => None,
            },
            cache: tokio::sync::Semaphore::new(0),
            fresh: tokio::sync::Semaphore::new(0),
            requests: Mutex::new(vec![]),
        });
        let controller =
            crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(service.clone()));
        let directory = tempfile::tempdir().unwrap();
        let view=cx.new(|cx|CloudConversation::new(CloudTarget{controller: controller.into(),subject:"owner".into(),organization:None,workspace:"task".into(),initial_session:"session".into()},json!({"workspaceId":"task","agent":"codex","model":"gpt-6.1-sol","state":"paused"}),Value::Null,boot(directory.path()),cx));
        view.update(cx, |view, cx| {
            view.composer.update(cx, |composer, cx| {
                composer
                    .input
                    .update(cx, |input, cx| input.set_text("Retained draft", cx))
            })
        });
        let pump = |cx: &mut TestAppContext| {
            for _ in 0..30 {
                cx.run_until_parked();
                runtime.block_on(async {
                    tokio::task::yield_now().await;
                });
            }
        };
        pump(cx);
        let requests = service.requests.lock().unwrap().clone();
        assert_eq!(
            requests.len(),
            2,
            "account authorization must race cache with exactly one fresh read"
        );
        assert_eq!(
            requests.iter().filter(|p| p["cacheOnly"] == true).count(),
            1
        );
        assert!(requests.iter().all(|p| p["workspaceId"] == "task"));
        if scenario.starts_with("events-") {
            service.cache.add_permits(1);
            pump(cx);
            view.read_with(cx, |view, cx| {
                assert!(
                    view.state
                        .read(cx)
                        .transcript
                        .iter()
                        .any(|row| row.id == "cached-user")
                )
            });
            let identity = view.read_with(cx, |view, _| {
                (
                    view.state.entity_id(),
                    view.composer.entity_id(),
                    view.transcript.entity_id(),
                )
            });
            if scenario == "events-reset" {
                service.fresh.add_permits(1);
                pump(cx);
                for reason in [
                    None,
                    Some(Value::Null),
                    Some(json!("cursor_expired")),
                    Some(json!("consumer_lagged")),
                ] {
                    let mut data = json!({"type":"reset","cacheRevoked":true});
                    if let Some(reason) = reason {
                        data["reason"] = reason;
                    }
                    events_tx
                        .send(json!({"accountId":"owner","organizationId":null,"data":data}))
                        .unwrap();
                    service.fresh.add_permits(1);
                    pump(cx);
                }
                events_tx.send(json!({"accountId":"another-owner","organizationId":null,"data":{"type":"closed","cacheRevoked":true}})).unwrap();
                pump(cx);
                assert_eq!(
                    service.requests.lock().unwrap().len(),
                    6,
                    "only one fresh revalidation per known reset, no stale-scope refresh"
                );
                view.read_with(cx, |view, cx| {
                    assert!(view.availability.owner());
                    assert_eq!(
                        (
                            view.state.entity_id(),
                            view.composer.entity_id(),
                            view.transcript.entity_id()
                        ),
                        identity
                    );
                    assert!(
                        view.state
                            .read(cx)
                            .transcript
                            .iter()
                            .any(|row| row.id == "fresh-user")
                    );
                    assert_eq!(
                        view.composer.read(cx).input.read(cx).text(),
                        "Retained draft"
                    );
                });
                let calls = service.all_requests.lock().unwrap();
                assert!(calls.iter().all(|(method, _)| matches!(
                    method.as_str(),
                    methods::CLOUD_ACCOUNT_STATUS
                        | methods::CLOUD_EVENTS
                        | methods::CLOUD_HISTORY
                        | methods::CLOUD_ENVIRONMENT
                )));
                let environments = calls
                    .iter()
                    .filter(|(method, _)| method == methods::CLOUD_ENVIRONMENT)
                    .collect::<Vec<_>>();
                assert_eq!(
                    environments.len(),
                    1,
                    "reset must not reopen or wake the execution connection"
                );
                assert_eq!(environments[0].1["interactiveResume"], false);
            } else {
                let data = match scenario {
                    "events-target-revoked" => {
                        json!({"type":"reset","reason":"cursor_expired","cacheRevoked":true,"revokedWorkspaceIds":["task"]})
                    }
                    "events-error" => {
                        json!({"type":"error","code":"cloud_event_access_denied","cacheRevoked":true})
                    }
                    "events-closed" => json!({"type":"closed","cacheRevoked":true}),
                    _ => panic!("unknown event fixture"),
                };
                events_tx
                    .send(json!({"accountId":"owner","organizationId":null,"data":data}))
                    .unwrap();
                pump(cx);
                view.read_with(cx, |view, cx| {
                    assert!(view.availability.revoked());
                    assert!(view.state.read(cx).transcript.is_empty());
                    assert!(view.history.head.is_none());
                });
            }
            return;
        }
        if matches!(
            scenario,
            "older-permission-denied" | "older-transport-error"
        ) {
            service.cache.add_permits(1);
            pump(cx);
            view.read_with(cx, |view, cx| {
                assert!(
                    view.state
                        .read(cx)
                        .transcript
                        .iter()
                        .any(|row| row.id == "cached-user")
                )
            });
            service.fresh.add_permits(1);
            pump(cx);
            view.update(cx, |view, cx| view.load_older(cx));
            pump(cx);
            let requests = service.requests.lock().unwrap();
            assert_eq!(requests.len(), 3);
            assert_eq!(
                requests.iter().filter(|p| p["beforeSequence"] == 1).count(),
                1
            );
            view.read_with(cx, |view, cx| {
                if scenario == "older-permission-denied" {
                    assert!(
                        view.availability.revoked(),
                        "actual older-page 403 must erase saved rows"
                    );
                    assert!(view.state.read(cx).transcript.is_empty());
                    assert!(view.history.head.is_none());
                } else {
                    assert!(!view.availability.revoked());
                    assert!(
                        view.state
                            .read(cx)
                            .transcript
                            .iter()
                            .any(|row| row.id == "fresh-user")
                    );
                    assert!(view.history.head.is_some());
                    assert!(view.error.as_deref().is_some_and(|error| {
                        error.contains("Earlier history could not be loaded")
                    }));
                }
            });
            return;
        }
        if matches!(
            scenario,
            "permission-denied"
                | "session-denied"
                | "capability-denied"
                | "workspace-missing"
                | "transport-error"
        ) {
            service.cache.add_permits(1);
            pump(cx);
            view.read_with(cx, |view, cx| {
                assert!(
                    view.state
                        .read(cx)
                        .transcript
                        .iter()
                        .any(|row| row.id == "cached-user")
                )
            });
            service.fresh.add_permits(1);
            pump(cx);
            view.read_with(cx, |view, cx| {
                if scenario == "transport-error" {
                    assert!(!view.availability.revoked());
                    assert!(
                        view.state
                            .read(cx)
                            .transcript
                            .iter()
                            .any(|row| row.id == "cached-user")
                    );
                    assert!(
                        view.error
                            .as_deref()
                            .is_some_and(|error| error.contains("network unavailable"))
                    );
                } else {
                    assert!(
                        view.availability.revoked(),
                        "fresh permission denial must revoke already painted saved rows"
                    );
                    assert!(view.state.read(cx).transcript.is_empty());
                    assert!(view.history.head.is_none());
                    assert!(view.history.provisional_read.is_none());
                    if scenario == "workspace-missing" {
                        assert_eq!(view.error.as_deref(), Some("This conversation is no longer available. Choose another conversation or start a new chat."));
                    }
                    assert!(service.all_requests.lock().unwrap().iter().all(|(method, _)| matches!(method.as_str(), methods::CLOUD_ACCOUNT_STATUS | methods::CLOUD_HISTORY | methods::CLOUD_EVENTS | methods::CLOUD_ENVIRONMENT | methods::OUTBOX_WATCH)), "revocation must not admit lifecycle or inference commands");
                }
            });
            return;
        }
        if scenario == "held-fresh" {
            service.cache.add_permits(1);
            pump(cx);
            view.read_with(cx, |view, cx| {
                assert!(
                    view.state
                        .read(cx)
                        .transcript
                        .iter()
                        .any(|row| row.id == "cached-user"),
                    "cached head should paint while fresh API is held"
                );
                assert!(view.state.read(cx).transcript_baseline("session").is_none());
                assert_eq!(view.config["model"], "gpt-6.1-sol");
                assert_eq!(view.computer.metadata["state"], "paused");
                assert!(view.state.read(cx).engine().is_none());
                assert_eq!(
                    view.composer.read(cx).input.read(cx).text(),
                    "Retained draft"
                );
            });
            service.fresh.add_permits(1);
            pump(cx);
        } else if scenario == "late-cache" {
            service.fresh.add_permits(1);
            pump(cx);
            service.cache.add_permits(1);
            pump(cx);
        } else {
            view.update(cx, |view, cx| view.revoke(cx));
            service.cache.add_permits(1);
            service.fresh.add_permits(1);
            pump(cx);
            view.read_with(cx, |view, cx| {
                assert!(view.availability.revoked());
                assert!(view.state.read(cx).transcript.is_empty());
                assert!(view.history.head.is_none());
            });
            return;
        }
        view.read_with(cx, |view, cx| {
            let rows = &view.state.read(cx).transcript;
            assert!(rows.iter().any(|row| row.id == "fresh-user"));
            assert!(
                !rows.iter().any(|row| row.id == "cached-user"),
                "late cache must never replace fresh receipt"
            );
            assert_eq!(view.config["model"], "gpt-6.1-sol");
            assert_eq!(
                view.composer.read(cx).input.read(cx).text(),
                "Retained draft"
            );
        });
    }
    #[gpui::test]
    fn active_native_late_cache_cannot_replace_fresh_history_or_selection(cx: &mut TestAppContext) {
        provisional_cache_fixture(cx, "late-cache");
    }
    #[gpui::test]
    fn active_native_fresh_permission_denial_clears_already_painted_cache(cx: &mut TestAppContext) {
        provisional_cache_fixture(cx, "permission-denied");
    }
    #[gpui::test]
    fn active_native_transport_failure_keeps_readable_provisional_cache(cx: &mut TestAppContext) {
        provisional_cache_fixture(cx, "transport-error");
    }
    #[gpui::test]
    fn active_native_explicit_target_revocation_overrides_cursor_reset(cx: &mut TestAppContext) {
        provisional_cache_fixture(cx, "events-target-revoked");
    }
    /// The engine behind a cloud chat as the tests drive it: each status or
    /// event subscription takes the next queued channel; with none left the
    /// engine is gone and subscribing fails.
    #[derive(Default)]
    struct AccessController {
        statuses: std::sync::Mutex<
            std::collections::VecDeque<tokio::sync::mpsc::UnboundedReceiver<Value>>,
        >,
        events: std::sync::Mutex<
            std::collections::VecDeque<tokio::sync::mpsc::UnboundedReceiver<Value>>,
        >,
        status_calls: std::sync::atomic::AtomicUsize,
        event_calls: std::sync::atomic::AtomicUsize,
        history_calls: std::sync::atomic::AtomicUsize,
        /// What the server has saved, once a test says so.
        saved: std::sync::Mutex<Option<Value>>,
    }
    impl AccessController {
        fn status(&self) -> tokio::sync::mpsc::UnboundedSender<Value> {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            self.statuses.lock().unwrap().push_back(rx);
            tx
        }
        fn events(&self) -> tokio::sync::mpsc::UnboundedSender<Value> {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            self.events.lock().unwrap().push_back(rx);
            tx
        }
    }
    fn channel_stream(receiver: tokio::sync::mpsc::UnboundedReceiver<Value>) -> zuse_rpc::RpcReply {
        zuse_rpc::RpcReply::Stream(Box::pin(futures::stream::unfold(
            receiver,
            |mut receiver| async { receiver.recv().await.map(|value| (value, receiver)) },
        )))
    }
    #[async_trait::async_trait]
    impl zuse_rpc::RpcService for AccessController {
        async fn handle(
            &self,
            method: &str,
            _params: Value,
        ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
            use std::sync::atomic::Ordering::SeqCst;
            match method {
                methods::CLOUD_ACCOUNT_STATUS => {
                    self.status_calls.fetch_add(1, SeqCst);
                    let next = self.statuses.lock().unwrap().pop_front();
                    next.map(channel_stream).ok_or(zuse_rpc::RpcError::Closed)
                }
                methods::CLOUD_EVENTS => {
                    self.event_calls.fetch_add(1, SeqCst);
                    let next = self.events.lock().unwrap().pop_front();
                    next.map(channel_stream).ok_or(zuse_rpc::RpcError::Closed)
                }
                methods::CLOUD_HISTORY => {
                    self.history_calls.fetch_add(1, SeqCst);
                    let saved = self.saved.lock().unwrap().clone();
                    Ok(zuse_rpc::RpcReply::Value(
                        saved.unwrap_or_else(|| retained_history(false)),
                    ))
                }
                methods::CLOUD_ENVIRONMENT => Ok(zuse_rpc::RpcReply::Stream(Box::pin(
                    futures::stream::pending(),
                ))),
                _ => Err(zuse_rpc::RpcError::UnknownMethod(method.into())),
            }
        }
    }
    struct AccessFixture {
        runtime: tokio::runtime::Runtime,
        service: std::sync::Arc<AccessController>,
        view: Entity<CloudConversation>,
        _directory: tempfile::TempDir,
    }
    impl AccessFixture {
        fn pump(&self, cx: &mut TestAppContext) {
            for _ in 0..30 {
                cx.run_until_parked();
                self.runtime.block_on(async {
                    tokio::task::yield_now().await;
                });
            }
        }
        /// Let `seconds` pass for the chat's retry timers.
        fn wait(&self, cx: &mut TestAppContext, seconds: u64) {
            for _ in 0..seconds {
                cx.executor()
                    .advance_clock(std::time::Duration::from_secs(1));
                self.pump(cx);
            }
        }
        /// The chat shows its saved history, title and composer, with no notice.
        fn assert_intact(&self, cx: &mut TestAppContext, why: &str) {
            self.view.read_with(cx, |view, cx| {
                assert!(view.availability.owner(), "{why}: still the owner's");
                assert!(
                    view.error.is_none(),
                    "{why}: no notice, got {:?}",
                    view.error
                );
                assert_eq!(view.tab_title(cx), "Retained work", "{why}: title kept");
                assert!(
                    view.state
                        .read(cx)
                        .transcript
                        .iter()
                        .any(|entry| entry.id == "saved-user"),
                    "{why}: history kept"
                );
            });
        }
        fn assert_withdrawn(&self, cx: &mut TestAppContext, message: &str) {
            self.view.read_with(cx, |view, cx| {
                assert!(view.availability.revoked());
                assert!(view.state.read(cx).transcript.is_empty());
                assert_eq!(view.tab_title(cx), "Cloud chat");
                assert_eq!(view.error.as_deref(), Some(message));
            });
        }
    }
    fn access_fixture(
        cx: &mut TestAppContext,
        first_status: Value,
    ) -> (
        AccessFixture,
        tokio::sync::mpsc::UnboundedSender<Value>,
        tokio::sync::mpsc::UnboundedSender<Value>,
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        cx.update(|cx| {
            initialize(cx);
            gpui_tokio::init_from_handle(cx, runtime.handle().clone());
        });
        let service = std::sync::Arc::new(AccessController::default());
        let status = service.status();
        let events = service.events();
        status.send(first_status).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let view = {
            let _entered = runtime.enter();
            let controller = crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(
                service.clone(),
            ));
            cx.new(|cx| {
                CloudConversation::new(
                    CloudTarget {
                        controller: controller.into(),
                        subject: "owner".into(),
                        organization: None,
                        workspace: "task".into(),
                        initial_session: "session".into(),
                    },
                    json!({"workspaceId":"task","agent":"codex","model":"gpt-6.1-sol","state":"paused"}),
                    Value::Null,
                    boot(directory.path()),
                    cx,
                )
            })
        };
        let fixture = AccessFixture {
            runtime,
            service,
            view,
            _directory: directory,
        };
        fixture.pump(cx);
        fixture.assert_intact(cx, "opened");
        (fixture, status, events)
    }
    fn owner_status() -> Value {
        json!({"user":{"id":"owner","email":"owner@example.test"},"orgId":null})
    }
    fn feed_frame(data: Value) -> Value {
        json!({"accountId":"owner","organizationId":null,"data":data})
    }

    /// The owner's report: their own chat emptied to "Cloud access changed"
    /// while they stayed signed in. A server error on the account event feed
    /// (a busy database answers 503), the feed closing, or the account status
    /// stream ending (the engine behind the chat went away) each used to wipe
    /// it until it was reselected.
    #[gpui::test]
    fn owner_chat_survives_feed_errors_and_a_lost_status_stream(cx: &mut TestAppContext) {
        use std::sync::atomic::Ordering::SeqCst;
        let (fixture, status, events) = access_fixture(cx, owner_status());
        let _entered = fixture.runtime.enter();
        let reopened = fixture.service.events();
        events
            .send(feed_frame(json!({"type":"error","code":"database_pool_exhausted","status":503,"cacheRevoked":false})))
            .unwrap();
        fixture.pump(cx);
        fixture.assert_intact(cx, "server error on the feed");
        let reads = fixture.service.history_calls.load(SeqCst);
        fixture.wait(cx, 3);
        assert_eq!(fixture.service.event_calls.load(SeqCst), 2, "feed reopened");
        assert!(
            fixture.service.history_calls.load(SeqCst) > reads,
            "history read again after the gap"
        );
        let _again = fixture.service.events();
        reopened
            .send(feed_frame(json!({"type":"closed","cacheRevoked":true})))
            .unwrap();
        fixture.pump(cx);
        fixture.assert_intact(cx, "feed closed");
        fixture.wait(cx, 3);
        assert_eq!(
            fixture.service.event_calls.load(SeqCst),
            3,
            "feed reopened again"
        );

        // The engine behind the chat goes away: its status stream ends and
        // resubscribing fails for a while.
        drop(status);
        fixture.pump(cx);
        fixture.assert_intact(cx, "status stream ended");
        fixture.wait(cx, 5);
        fixture.assert_intact(cx, "status unavailable");
        assert!(
            fixture.service.status_calls.load(SeqCst) >= 3,
            "keeps resubscribing"
        );
        // It comes back with the owner still signed in.
        let back = fixture.service.status();
        back.send(owner_status()).unwrap();
        fixture.wait(cx, 3);
        fixture.assert_intact(cx, "status back");
    }

    /// A row of the transcript as the computer writes it.
    fn said(id: &str, role: &str, text: &str, status: Option<&str>) -> Value {
        let mut row = json!({"id":id,"role":role,"createdAt":1,"deviceId":"cloud:task",
            "parts":[{"id":format!("text:{id}"),"kind":"text","text":text}]});
        if let Some(status) = status {
            row["status"] = json!(status);
        }
        row
    }
    /// The question every test below starts from.
    fn asked() -> Value {
        json!({"id":"saved-user","role":"user","createdAt":1,"deviceId":"cloud:task",
            "parts":[{"id":"saved-text","kind":"text","text":"Earlier saved work"}]})
    }
    fn answered() -> Vec<Value> {
        vec![
            asked(),
            said("answer", "assistant", "KIWI 58", Some("complete")),
        ]
    }
    /// The server's saved copy at `version`, of a computer that runs.
    fn saved(version: i64, rows: Vec<Value>) -> Value {
        let mut value = retained_history(true);
        value["head"]["cursor"]["version"] = json!(version);
        value["head"]["transcript"]["reset"] = json!(rows);
        value
    }
    /// The computer's live session while a turn runs.
    fn working(since: chrono::DateTime<chrono::Utc>) -> zuse_protocol::Session {
        serde_json::from_value(json!({
            "chatId":"session","deviceId":"cloud:task","status":"working",
            "startedAt":since,"updatedAt":since,
            "lastCompletedTurn":"answer","lastCompletedTurnAt":since,
        }))
        .unwrap()
    }
    impl AccessFixture {
        /// The live connection is up and showed `rows`; the turn has just
        /// completed.
        fn live(&self, cx: &mut TestAppContext, rows: Vec<Value>) {
            self.view.update(cx, |view, cx| {
                let engine = view.target.controller.engine();
                view.history
                    .start_live(view.state.read(cx).transcript_revision);
                view.state.update(cx, |state, cx| {
                    state.set_test_engine(engine);
                    state.connection = ConnectionStatus::Ready;
                    let update = serde_json::from_value(json!({"reset": rows})).unwrap();
                    state.receive_transcript_update(update, cx).unwrap();
                    let now = chrono::Utc::now();
                    let session = serde_json::from_value(json!({
                        "chatId":"session","deviceId":"cloud:task","status":"idle",
                        "startedAt":null,"updatedAt":now,
                        "lastCompletedTurn":"answer","lastCompletedTurnAt":now,
                    }))
                    .unwrap();
                    state.apply_sessions(vec![session]);
                    cx.notify();
                });
            });
            self.pump(cx);
        }
        fn sessions(&self, cx: &mut TestAppContext, sessions: Vec<zuse_protocol::Session>) {
            self.view.update(cx, |view, cx| {
                view.state
                    .update(cx, |state, _| state.apply_sessions(sessions));
            });
        }
        /// The server's record of the message "second" says `state`: what
        /// the chat reads then.
        fn recorded(
            &self,
            cx: &mut TestAppContext,
            text: &str,
            state: &str,
        ) -> crate::turn_activity::TurnActivity {
            let records = serde_json::from_value(json!([{
                "messageId":"second","sessionId":"session","state":state,"attempt":1,
                "revision":1,"acceptedAt":2,"startedAt":2,"input":{"text":text},
            }]))
            .unwrap();
            self.view.update(cx, |view, cx| {
                view.composer
                    .update(cx, |composer, _| composer.set_cloud_records(records));
                view.turn_activity(cx)
            })
        }
        /// The computer's connection drops (an update, a server deploy, a
        /// lost network): the attachment stays and waits for the next one.
        fn cut(&self, cx: &mut TestAppContext) {
            self.view.update(cx, |view, cx| {
                view.state.update(cx, |state, cx| {
                    state.connection = ConnectionStatus::Failed("Reconnecting".into());
                    state.remote_reconnecting = true;
                    cx.notify();
                })
            });
            self.pump(cx);
        }
        /// The server has `value` saved and says something changed.
        fn server_saved(
            &self,
            cx: &mut TestAppContext,
            events: &tokio::sync::mpsc::UnboundedSender<Value>,
            value: Value,
        ) {
            use std::sync::atomic::Ordering::SeqCst;
            *self.service.saved.lock().unwrap() = Some(value);
            let reads = self.service.history_calls.load(SeqCst);
            events
                .send(feed_frame(json!({"type":"revalidate"})))
                .unwrap();
            self.pump(cx);
            assert!(self.service.history_calls.load(SeqCst) > reads, "read");
        }
        fn rows(&self, cx: &mut TestAppContext) -> Vec<String> {
            self.view.read_with(cx, |view, cx| {
                let rows = &view.state.read(cx).transcript;
                rows.iter().map(|row| row.id.clone()).collect()
            })
        }
        /// The answer is on screen and nothing says a turn runs.
        fn assert_answered(&self, cx: &mut TestAppContext, why: &str) {
            let rows = self.rows(cx);
            let activity = self.view.read_with(cx, |view, cx| view.turn_activity(cx));
            let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
            assert_eq!(
                (rows, activity),
                (vec!["saved-user", "answer"], Default::default()),
                "{why}: the answer, no thinking line and no running turn"
            );
        }
    }

    /// Staging, 2026-12-24: a computer updated itself three seconds after
    /// its answer. The server's saved copy, still from before the answer,
    /// took its place and the thinking line came back under the question.
    #[gpui::test]
    fn an_answer_stays_when_its_computer_updates(cx: &mut TestAppContext) {
        let (fixture, _status, events) = access_fixture(cx, owner_status());
        let _entered = fixture.runtime.enter();
        fixture.server_saved(cx, &events, saved(2, vec![asked()]));
        fixture.live(cx, answered());
        fixture.assert_answered(cx, "live");
        fixture.cut(cx);
        fixture.assert_answered(cx, "cut");
        fixture.server_saved(cx, &events, saved(2, vec![asked()]));
        fixture.assert_answered(cx, "the copy read before");
        fixture.server_saved(cx, &events, saved(3, vec![asked()]));
        fixture.assert_answered(cx, "a later copy, still without the answer");
        let begun = said("answer", "assistant", "KIW", Some("streaming"));
        fixture.server_saved(cx, &events, saved(4, vec![asked(), begun]));
        fixture.assert_answered(cx, "a copy with the start of the answer");
        fixture.view.read_with(cx, |view, cx| {
            let zuse_model::MessagePart::Text { text, .. } =
                &view.state.read(cx).transcript[1].parts[0]
            else {
                panic!("text")
            };
            assert_eq!(text, "KIWI 58");
        });
        fixture.server_saved(cx, &events, saved(5, answered()));
        fixture.assert_answered(cx, "the copy with the answer");
    }

    /// The same when the computer goes to sleep right after its answer, and
    /// when a server deploy also drops the account's events (opening them
    /// again reads the saved copy at once).
    #[gpui::test]
    fn an_answer_stays_through_a_sleep_and_a_deploy(cx: &mut TestAppContext) {
        let (fixture, _status, events) = access_fixture(cx, owner_status());
        let _entered = fixture.runtime.enter();
        fixture.server_saved(cx, &events, saved(2, vec![asked()]));
        fixture.live(cx, answered());
        fixture.cut(cx);
        *fixture.service.saved.lock().unwrap() = Some(saved(3, vec![asked()]));
        let reopened = fixture.service.events();
        drop(events);
        fixture.wait(cx, 3);
        fixture.assert_answered(cx, "a deploy");
        let mut asleep = saved(4, vec![asked()]);
        asleep["workspace"]["state"] = json!("paused");
        asleep["workspace"]["desiredState"] = json!("paused");
        fixture.server_saved(cx, &reopened, asleep);
        fixture.view.read_with(cx, |view, cx| {
            assert!(view.state.read(cx).engine().is_none(), "asleep: detached");
        });
        fixture.assert_answered(cx, "asleep");
        fixture.server_saved(cx, &reopened, saved(5, vec![asked()]));
        fixture.assert_answered(cx, "read again");
    }

    /// Another device went on in the chat, or the computer finished its
    /// answer, while this app was cut off: the newer saved copy shows.
    #[gpui::test]
    fn a_newer_saved_copy_shows_while_cut_off(cx: &mut TestAppContext) {
        let (fixture, _status, events) = access_fixture(cx, owner_status());
        let _entered = fixture.runtime.enter();
        fixture.server_saved(cx, &events, saved(2, vec![asked()]));
        let begun = said("answer", "assistant", "KIW", Some("streaming"));
        fixture.live(cx, vec![asked(), begun]);
        fixture.cut(cx);
        fixture.server_saved(cx, &events, saved(3, answered()));
        fixture.assert_answered(cx, "finished while cut off");
        let mut rows = answered();
        rows.push(said("elsewhere", "user", "And this?", None));
        rows.push(said("later", "assistant", "PEAR 4", Some("complete")));
        fixture.server_saved(cx, &events, saved(4, rows.clone()));
        assert_eq!(
            fixture.rows(cx),
            ["saved-user", "answer", "elsewhere", "later"]
        );
        // Copies that differ from the screen never hold back what is new,
        // now or in any later read.
        rows[1] = said("answer", "assistant", "KIWI", Some("streaming"));
        rows.remove(3);
        rows.push(said("newest", "user", "Still there?", None));
        fixture.server_saved(cx, &events, saved(5, rows));
        assert_eq!(
            fixture.rows(cx),
            ["saved-user", "answer", "elsewhere", "newest"]
        );
    }

    /// Staging, 2026-12-24: a turn failed, and its computer updated itself
    /// before it was read. The restarted computer lists no session, and for
    /// 30 s after it was sent the message read as waiting for its turn,
    /// with Stop, under the error on screen.
    #[gpui::test]
    fn a_turn_that_failed_before_a_drop_does_not_read_as_working_after_it(cx: &mut TestAppContext) {
        let (fixture, _status, events) = access_fixture(cx, owner_status());
        let _entered = fixture.runtime.enter();
        fixture.server_saved(cx, &events, saved(2, answered()));
        let now = chrono::Utc::now();
        let mut rows = answered();
        let mut second = said("second", "user", "What happened?", None);
        second["createdAt"] = json!(now.timestamp_millis());
        rows.push(second);
        fixture.live(cx, rows.clone());
        fixture.sessions(cx, vec![working(now)]);
        let record =
            |cx: &mut TestAppContext, state: &str| fixture.recorded(cx, "What happened?", state);
        assert!(record(cx, "started").running(), "live");
        fixture.cut(cx);
        // It is back, and restarted.
        fixture.live(cx, rows.clone());
        fixture.sessions(cx, Vec::new());
        assert!(record(cx, "started").running(), "still its turn");
        assert_eq!(record(cx, "failed"), Default::default(), "its record");
        assert_eq!(record(cx, "cancelled"), Default::default(), "stopped");
        // The error is in the transcript before the record was read.
        rows.push(
            json!({"id":"failed","role":"assistant","createdAt":2,"status":"complete",
            "deviceId":"cloud:task","parts":[{"id":"e0","kind":"error","message":"It broke."}]}),
        );
        fixture.live(cx, rows);
        fixture.sessions(cx, Vec::new());
        assert_eq!(record(cx, "started"), Default::default(), "its error");
    }

    /// The computer went to sleep in the middle of a turn: its last live
    /// word was "working", and the server's record says the turn is over.
    /// While it is cut off that record decides, for a turn the server still
    /// counts as running just as for one that ended.
    #[gpui::test]
    fn a_turn_cut_off_by_a_sleep_does_not_read_as_working(cx: &mut TestAppContext) {
        let (fixture, _status, events) = access_fixture(cx, owner_status());
        let _entered = fixture.runtime.enter();
        let mut rows = answered();
        rows.push(said("second", "user", "Now sleep", None));
        fixture.server_saved(cx, &events, saved(2, answered()));
        fixture.live(cx, rows.clone());
        let now = chrono::Utc::now();
        fixture.sessions(cx, vec![working(now)]);
        let record =
            |cx: &mut TestAppContext, state: &str| fixture.recorded(cx, "Now sleep", state);
        let live = record(cx, "started");
        assert!(live.running(), "live");
        fixture.cut(cx);
        assert_eq!(record(cx, "started"), live, "a short drop: the same clock");
        let mut asleep = saved(3, rows);
        asleep["workspace"]["state"] = json!("paused");
        asleep["workspace"]["desiredState"] = json!("paused");
        fixture.server_saved(cx, &events, asleep);
        assert!(record(cx, "started").running(), "not over yet");
        for over in ["interrupted", "cancelled", "failed"] {
            assert_eq!(record(cx, over), Default::default(), "{over}");
        }
    }

    /// A computer that was replaced starts a history of its own. When that
    /// is shorter, it is what the chat holds now.
    #[gpui::test]
    fn a_replaced_computers_shorter_history_shows(cx: &mut TestAppContext) {
        let (fixture, _status, events) = access_fixture(cx, owner_status());
        let _entered = fixture.runtime.enter();
        fixture.server_saved(cx, &events, saved(2, vec![asked()]));
        fixture.live(cx, answered());
        fixture.cut(cx);
        let mut replaced = saved(1, vec![asked()]);
        replaced["head"]["runtimeGeneration"] = json!(2);
        replaced["head"]["cursor"]["epoch"] = json!("replacement");
        fixture.server_saved(cx, &events, replaced);
        assert_eq!(fixture.rows(cx), ["saved-user"]);
    }

    /// A long chat keeps the earlier messages it showed when a newer saved
    /// page, which holds only the latest ones, takes over.
    #[gpui::test]
    fn a_saved_page_keeps_the_earlier_messages_shown(cx: &mut TestAppContext) {
        let (fixture, _status, events) = access_fixture(cx, owner_status());
        let _entered = fixture.runtime.enter();
        fixture.server_saved(cx, &events, saved(2, vec![asked()]));
        fixture.live(cx, answered());
        fixture.cut(cx);
        let mut page = saved(
            3,
            vec![
                answered().remove(1),
                said("elsewhere", "user", "And this?", None),
            ],
        );
        page["head"]["olderMessageSequence"] = json!(1);
        fixture.server_saved(cx, &events, page);
        assert_eq!(fixture.rows(cx), ["saved-user", "answer", "elsewhere"]);
    }

    #[gpui::test]
    fn another_account_withdraws_the_chat_and_the_owner_gets_it_back_in_place(
        cx: &mut TestAppContext,
    ) {
        let (fixture, status, _events) = access_fixture(cx, owner_status());
        let _entered = fixture.runtime.enter();
        let _reopened = fixture.service.events();
        status
            .send(json!({"user":{"id":"someone-else"},"orgId":null}))
            .unwrap();
        fixture.pump(cx);
        fixture.assert_withdrawn(
            cx,
            "This chat belongs to owner@example.test. Switch to that account to see it.",
        );
        status.send(owner_status()).unwrap();
        fixture.pump(cx);
        fixture.assert_intact(cx, "owner switched back");

        // Signing out withdraws it too, and signing back in restores it.
        status.send(json!({"user":null,"orgId":null})).unwrap();
        fixture.pump(cx);
        fixture.assert_withdrawn(cx, "Sign in as owner@example.test to see this chat.");
        status.send(owner_status()).unwrap();
        fixture.pump(cx);
        fixture.assert_intact(cx, "owner signed back in");
    }

    /// The same user under another organization scope (or a partial status)
    /// is not another account: the server decides, the chat stays.
    #[gpui::test]
    fn an_organization_change_for_the_same_user_keeps_the_chat(cx: &mut TestAppContext) {
        let (fixture, status, _events) = access_fixture(cx, owner_status());
        let _entered = fixture.runtime.enter();
        status
            .send(json!({"user":{"id":"owner"},"orgId":"team"}))
            .unwrap();
        status.send(json!({"login":null})).unwrap();
        fixture.pump(cx);
        fixture.assert_intact(cx, "organization scope changed");
        status.send(owner_status()).unwrap();
        fixture.pump(cx);
        fixture.assert_intact(cx, "scope back");
    }

    /// A cloud chat on a computer that answers nothing, whose agent just
    /// showed a form.
    fn chat_with_a_form(
        config: Value,
        cx: &mut TestAppContext,
    ) -> (
        tokio::runtime::Runtime,
        std::sync::Arc<RecordingController>,
        Entity<CloudConversation>,
        tempfile::TempDir,
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let directory = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            initialize(cx);
            gpui_tokio::init_from_handle(cx, runtime.handle().clone());
        });
        let service = std::sync::Arc::new(RecordingController(Default::default()));
        let view = {
            let _entered = runtime.enter();
            let controller = crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(
                service.clone(),
            ));
            cx.new(|cx| {
                CloudConversation::new(
                    CloudTarget {
                        controller: controller.into(),
                        subject: "owner".into(),
                        organization: None,
                        workspace: "task".into(),
                        initial_session: "session".into(),
                    },
                    config,
                    Value::Null,
                    boot(directory.path()),
                    cx,
                )
            })
        };
        view.update(cx, |view, cx| {
            view.account = None;
            view.apply(availability::Event::Authorized, cx);
            let mut history = retained_history(false);
            history["head"]["transcript"]["reset"] = crate::transcript::shown_form::rows();
            view.apply_history(history, cx);
            view.composer.update(cx, |composer, cx| {
                composer
                    .input
                    .update(cx, |input, cx| input.set_text("half a thought", cx))
            });
        });
        (runtime, service, view, directory)
    }
    /// The texts handed to this computer's engine as messages of the chat.
    fn messages(
        runtime: &tokio::runtime::Runtime,
        service: &RecordingController,
        cx: &mut gpui::VisualTestContext,
    ) -> Vec<String> {
        for _ in 0..12 {
            cx.run_until_parked();
            runtime.block_on(async { tokio::task::yield_now().await });
        }
        let calls = service.0.lock().unwrap();
        calls
            .iter()
            .filter(|(method, _)| method == methods::OUTBOX_SEND)
            .map(|(_, params)| {
                assert_eq!(params["conversation"]["workspaceId"], "task");
                let text = params["submit"]["content"]["text"].as_str();
                text.unwrap().to_owned()
            })
            .collect()
    }

    /// Staging, 2026-12-24: Submit on a form the agent showed in a cloud chat
    /// turned the form grey and sent nothing; the answer was lost.
    #[gpui::test]
    fn a_forms_answer_is_a_message_of_the_cloud_chat(cx: &mut TestAppContext) {
        use crate::transcript::shown_form;
        let config = json!({"workspaceId":"task","agent":"codex","model":"gpt-6.1-sol",
            "runtimeMode":"full-access"});
        let (runtime, service, view, _directory) = chat_with_a_form(config, cx);
        let _entered = runtime.enter();
        let transcript = view.read_with(cx, |view, _| view.transcript.clone());
        let cx = shown_form::window(&transcript, cx);
        assert!(shown_form::submit(cx));
        assert_eq!(messages(&runtime, &service, cx), [shown_form::ANSWER]);
        view.read_with(cx, |view, cx| {
            let echoed = view.state.read(cx).pending_echoes().len();
            assert_eq!(echoed, 1, "it is in the chat at once");
            let draft = view.composer.read(cx).input.read(cx).text().to_owned();
            assert_eq!(draft, "half a thought", "the draft is untouched");
        });
        shown_form::submit(cx);
        assert_eq!(messages(&runtime, &service, cx).len(), 1, "sent once");
    }

    /// An answer that can't go out leaves the form as it was: the same press
    /// sends it once the chat takes messages.
    fn refused_answer_can_be_sent_again(config: Value, cx: &mut TestAppContext) {
        use crate::transcript::shown_form;
        let (runtime, service, view, _directory) = chat_with_a_form(config, cx);
        let _entered = runtime.enter();
        let transcript = view.read_with(cx, |view, _| view.transcript.clone());
        let cx = shown_form::window(&transcript, cx);
        assert!(shown_form::submit(cx));
        assert!(messages(&runtime, &service, cx).is_empty());
        view.update(cx, |view, cx| {
            let target = view.target.clone();
            view.composer.update(cx, |composer, cx| {
                let config = json!({"agent":"codex","model":"gpt-6.1-sol",
                    "runtimeMode":"full-access"});
                composer.set_cloud_task(target, config, cx);
            });
        });
        assert!(shown_form::submit(cx));
        assert_eq!(messages(&runtime, &service, cx), [shown_form::ANSWER]);
    }
    #[gpui::test]
    fn a_forms_answer_waits_for_the_chats_settings(cx: &mut TestAppContext) {
        refused_answer_can_be_sent_again(json!({}), cx);
    }
    #[gpui::test]
    fn a_refused_form_answer_can_be_sent_again(cx: &mut TestAppContext) {
        refused_answer_can_be_sent_again(json!({"agent":"codex"}), cx);
    }

    /// The saved copy of a chat sends a form's answer as typed text goes
    /// there; an archived one takes none, and its form says so.
    #[gpui::test]
    fn a_saved_copys_form_sends_and_an_archived_ones_takes_no_input(cx: &mut TestAppContext) {
        use crate::{cloud_history, transcript::shown_form};
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        cx.update(|cx| {
            initialize(cx);
            gpui_tokio::init_from_handle(cx, runtime.handle().clone());
        });
        for (state, answers) in [("paused", vec![shown_form::ANSWER]), ("archived", vec![])] {
            let mut saved = retained_history(false);
            saved["head"]["transcript"]["reset"] = shown_form::rows();
            let workspace = json!({"workspaceId":"task","chatId":"session",
                "initialSessionId":"session","branch":"main","state":state,
                "desiredState":state,"statusCode":state,"revision":1});
            let controller = crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(
                std::sync::Arc::new(RecordingController(Default::default())),
            ));
            let history = cx.new(|cx| {
                cloud_history::CloudHistory::new(
                    controller.into(),
                    serde_json::from_value(workspace).unwrap(),
                    serde_json::from_value(saved["head"].clone()).unwrap(),
                    "owner".into(),
                    cx,
                )
            });
            let sent = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let heard = sent.clone();
            let _events = cx.update(|cx| {
                cx.subscribe(&history, move |_, event, _| {
                    if let cloud_history::Event::Resume { text, send, .. } = event {
                        assert!(send);
                        heard.borrow_mut().push(text.clone());
                    }
                })
            });
            let transcript = history.read_with(cx, |history, _| history.transcript_for_test());
            let cx = shown_form::window(&transcript, cx);
            assert!(shown_form::submit(cx));
            assert_eq!(*sent.borrow(), answers, "{state}");
        }
    }

    /// Closing the find bar puts the cursor back in the chat's own composer.
    #[gpui::test]
    fn closing_find_returns_to_the_cloud_chats_composer(cx: &mut TestAppContext) {
        let (runtime, _service, view, _directory) = chat_with_a_form(json!({}), cx);
        let _entered = runtime.enter();
        view.update(cx, |view, cx| {
            view.composer.update(cx, |c, _| c.focus_pending = false);
            view.transcript.update(cx, |_, cx| {
                cx.emit(crate::transcript::TranscriptEvent::FindClosed)
            });
        });
        cx.run_until_parked();
        view.read_with(cx, |view, cx| assert!(view.composer.read(cx).focus_pending));
    }
}
