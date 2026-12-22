//! Native cloud launch uses the existing attached tray and retains the accepted request on failure.
use super::*;
use crate::turn_activity::{self, TurnActivity};
use serde_json::{Value, json};
mod launch_upload;
mod outcome;
mod pre_upload;
mod refused;
mod reupload;
mod runtime_update;
pub(super) mod send_upload;
mod sending;
mod waiting;
/// Shown when a message is sent before the server has recorded its new
/// conversation; cleared once it has.
const STILL_OPENING: &str =
    "This chat is still opening on its computer. Your draft is preserved; send again in a moment.";
#[derive(Default)]
pub(super) struct Launch {
    pub task: Option<Task<()>>,
    pub message: Option<String>,
    cached: Option<bool>,
    owner: Option<String>,
    organization: Option<String>,
    pub(super) request: Option<Value>,
    accepted: Option<Value>,
    /// The new chat's first message, out of the draft until it is admitted.
    pub(super) launch_take: Option<DraftTake>,
    pub pause_task: Option<Task<()>>,
    pub pause_error: Option<String>,
    native: Option<NativeTask>,
    /// The message the server took last, until its record or a reply shows.
    admitted_native: Option<String>,
    /// First messages the server refused while a newer draft was in the box.
    pub(super) rejected_drafts: Vec<DraftTake>,
    pause_command: Option<String>,
    /// A message that ended badly.
    pub(super) outcome: outcome::State,
    /// Update computer, started from here.
    pub(super) runtime: runtime_update::State,
    /// Where the conversation's computer update is ("Backing up files…"),
    /// set by the conversation while one runs, whoever started it.
    pub(super) update_step: Option<&'static str>,
    /// Messages on their way out (see [`sending`]).
    pub(super) sending: sending::State,
    /// Admitted messages' files, kept until their computer takes them.
    pub(super) reupload: reupload::State,
    /// A message its computer refused, back in the draft.
    pub(super) refused: refused::State,
    /// The cloud computer's stage, set by the conversation that owns this
    /// composer and shown in the tray's single status line.
    status: Option<(String, bool)>,
    /// The conversation's computer needs attention: its status line offers
    /// Retry and Delete.
    status_actions: bool,
    /// The computer stopped because this person's GitHub isn't linked: its
    /// status line explains and offers Link GitHub.
    status_link_github: bool,
    /// The server's command records for the bound chat, as its history
    /// last delivered them: what the chat's turn activity reads.
    admissions: Value,
    /// Why a parked launch failed, shown when its tab is in front again.
    pub(super) failure: Option<SharedString>,
    /// When the new chat's first message was sent.
    started_at: Option<std::time::Instant>,
    /// The new chat's first-message files uploading while its computer
    /// starts (see [`launch_upload`]).
    upload: Option<launch_upload::Progress>,
    /// A waiting message's files being copied to server storage.
    waiting_copy: Option<waiting::WaitingCopy>,
    /// The files of the message being sent, while they upload (see
    /// [`send_upload`]).
    send_upload: Option<send_upload::Upload>,
    /// The draft's files uploading as soon as they were attached (see
    /// [`pre_upload`]).
    pre_upload: pre_upload::State,
    /// A conversation just added beside the computer's others is still being
    /// recorded by the server (a few tens of milliseconds, no computer work):
    /// a send waits for it, so it never reaches the server unregistered.
    registering: bool,
}
impl Launch {
    pub(super) fn admitted(&self) -> bool {
        self.accepted.is_some()
    }
    /// A new chat is being created (or failed to be and waits for Retry or
    /// Delete).
    pub(super) fn pending(&self) -> bool {
        self.request.is_some() || self.task.is_some()
    }
    /// Move the new-chat launch out, leaving the rest (a bound cloud chat's
    /// state) in place.
    pub(super) fn take_launch(&mut self) -> Launch {
        Launch {
            task: self.task.take(),
            message: self.message.take(),
            request: self.request.take(),
            accepted: self.accepted.take(),
            launch_take: self.launch_take.take(),
            failure: self.failure.take(),
            started_at: self.started_at.take(),
            upload: self.upload.take(),
            owner: self.owner.clone(),
            organization: self.organization.clone(),
            ..Default::default()
        }
    }
    pub(super) fn put_launch(&mut self, launch: Launch) {
        self.task = launch.task;
        self.message = launch.message;
        self.request = launch.request;
        self.accepted = launch.accepted;
        self.launch_take = launch.launch_take;
        self.failure = launch.failure;
        self.started_at = launch.started_at;
        self.upload = launch.upload;
    }
}
/// A new cloud chat being created in some tab: what its sidebar row and tab
/// show before the server confirms it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CloudLaunchSummary {
    pub key: String,
    pub project_id: String,
    pub first_message: String,
    pub harness: Option<HarnessId>,
    pub workspace: Option<String>,
    pub failed: bool,
    pub started_at: Option<std::time::Instant>,
}
/// A computer stage as the short status line shows it.
fn short_stage(message: &str) -> &str {
    match message {
        "Starting computer" | "Starting computer…" => "Starting computer…",
        "Preparing cloud computer…" => "Preparing computer…",
        other => other,
    }
}
/// Tries to archive a computer whose new chat was deleted or removed.
const ARCHIVE_ATTEMPTS: u32 = 5;
/// How long the server has to confirm a new cloud chat before its tab shows
/// it as failed with Retry and Delete.
pub(crate) const CLOUD_CREATE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(90);
pub(crate) const CLOUD_CREATE_TIMEOUT: &str =
    "Cloud didn't confirm this chat in time. Retry checks the same request.";
/// How long an accepted computer has to become ready before its tab shows a
/// failed state instead of waiting forever.
pub(crate) const CLOUD_READY_DEADLINE: std::time::Duration =
    std::time::Duration::from_secs(20 * 60);
pub(crate) const CLOUD_READY_TIMEOUT: &str =
    "The computer didn't start in time. Retry to check it again.";
struct NativeTask {
    target: crate::state::CloudTarget,
    wake: bool,
    queue_selection_version: u32,
    /// Most files one message may carry, as its server advertises.
    attachment_limit: usize,
}
/// Files a cloud draft may hold: how many and how many bytes together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AttachmentLimit {
    pub(crate) files: usize,
    pub(crate) bytes: usize,
}
impl AttachmentLimit {
    pub(crate) fn new(files: usize) -> Self {
        Self {
            files,
            bytes: zuse_protocol::cloud_assets::MAX_MESSAGE_BYTES,
        }
    }
    /// `adding` cut to what fits beside `held`, in order: the first files
    /// that fit stay, and the rest come back as refused.
    pub(crate) fn fit(
        &self,
        held: &[StagedAttachment],
        adding: Vec<StagedAttachment>,
    ) -> (Vec<StagedAttachment>, usize) {
        let mut count = held.len();
        let mut bytes: usize = held.iter().map(|a| a.bytes().len()).sum();
        let mut kept = Vec::with_capacity(adding.len());
        let mut refused = 0;
        for file in adding {
            let size = file.bytes().len();
            if count < self.files && bytes.saturating_add(size) <= self.bytes {
                count += 1;
                bytes += size;
                kept.push(file);
            } else {
                refused += 1;
            }
        }
        (kept, refused)
    }
    /// The quiet note for files left out of a full draft.
    pub(crate) fn note(&self, held: &[StagedAttachment]) -> String {
        if held.len() >= self.files {
            format!("Kept the first {} files", self.files)
        } else {
            "Kept the files that fit in 200 MB".to_owned()
        }
    }
}
impl Composer {
    pub(crate) fn set_cloud_task(
        &mut self,
        target: crate::state::CloudTarget,
        config: Value,
        cx: &mut Context<Self>,
    ) {
        let wake = self.cloud.native.as_ref().is_some_and(|previous| {
            previous.target.subject == target.subject
                && previous.target.organization == target.organization
                && previous.target.workspace == target.workspace
                && previous.target.initial_session == target.initial_session
                && previous.wake
        });
        let executor = if config["model"]
            .as_str()
            .and_then(zuse_protocol::cloud_catalog::native_provider)
            .is_some()
        {
            Some(HarnessId::Zuse)
        } else {
            serde_json::from_value::<HarnessId>(config["agent"].clone()).ok()
        };
        let seed = executor.map(|harness| zuse_protocol::ChatConfig {
            harness,
            plan: false,
            model: config["model"].as_str().map(str::to_owned),
            reasoning: serde_json::from_value(config["reasoning"].clone())
                .ok()
                .flatten(),
            model_options: serde_json::from_value(
                config
                    .get("modelOptions")
                    .cloned()
                    .unwrap_or_else(|| json!({})),
            )
            .unwrap_or_default(),
            sandbox: serde_json::from_value(config["sandbox"].clone()).unwrap_or_else(|_| {
                match config["runtimeMode"].as_str() {
                    Some("full-access") => SandboxLevel::DangerFullAccess,
                    Some("auto") => SandboxLevel::Auto,
                    _ => SandboxLevel::WorkspaceWrite,
                }
            }),
        });
        self.pickers.update(cx, |pickers, cx| {
            pickers.bind_cloud_task(
                target.clone(),
                config["providerId"].as_str().unwrap_or("boxd").to_owned(),
                config["agentConnectionId"].as_str().map(str::to_owned),
                serde_json::from_value(config["managedInferenceModelIds"].clone())
                    .unwrap_or_default(),
                seed,
                cx,
            )
        });
        self.cloud.native = Some(NativeTask {
            target,
            wake,
            queue_selection_version: config["queueRunSelectionVersion"].as_u64().unwrap_or(0)
                as u32,
            attachment_limit: zuse_protocol::cloud_assets::advertised_limit(
                &config[zuse_protocol::cloud_assets::MESSAGE_LIMIT_FIELD],
            ),
        });
        self.cloud.cached = None;
        // The draft's files go up now (or again, for a different computer).
        self.reconcile_pre_uploads(cx);
        self.adopt_outgoing(cx);
        cx.notify();
    }
    pub(crate) fn clear_cloud_task(&mut self, cx: &mut Context<Self>) {
        self.cloud.outcome = Default::default();
        self.cloud.runtime = Default::default();
        self.cloud.reupload = Default::default();
        self.cloud.refused = Default::default();
        self.cloud.sending = Default::default();
        self.cloud.native = None;
        self.cloud.admitted_native = None;
        self.cloud.admissions = Value::Null;
        self.pickers
            .update(cx, |pickers, cx| pickers.clear_cloud_task_binding(cx));
        self.input.update(cx, |input, cx| input.set_text("", cx));
        cx.notify();
    }
    /// Whether this composer belongs to a cloud chat, whose files go
    /// straight to its computer.
    pub(crate) fn is_native_cloud(&self) -> bool {
        self.cloud.native.is_some()
    }
    /// What files the draft on screen may hold when it goes to the cloud:
    /// its chat's limit, or for a new cloud chat the limit of the computer it
    /// would start (a picked issue goes along as one more file). `None` for
    /// drafts that don't go to the cloud.
    pub(crate) fn cloud_attachment_limit(&self, cx: &App) -> Option<AttachmentLimit> {
        if let Some(task) = &self.cloud.native {
            return Some(AttachmentLimit::new(task.attachment_limit));
        }
        let state = self.state.read(cx);
        if state.selected_chat.is_some() || state.cloud_project.is_none() {
            return None;
        }
        let pickers = self.pickers.read(cx);
        let issue = usize::from(pickers.source_issue(cx).is_some());
        Some(AttachmentLimit::new(
            pickers
                .cloud_launch_attachment_limit()
                .saturating_sub(issue)
                .max(1),
        ))
    }
    /// The cloud chat this composer is bound to, if any.
    pub(super) fn native_cloud_target(&self) -> Option<&crate::state::CloudTarget> {
        self.cloud.native.as_ref().map(|task| &task.target)
    }
    /// Hold sends while the server records this new conversation.
    pub(crate) fn set_cloud_registering(&mut self, registering: bool, cx: &mut Context<Self>) {
        self.cloud.registering = registering;
        if !registering {
            // Its notices (held send, retried attempt) are resolved now.
            self.failure = None;
            // Files attached meanwhile go up now.
            self.reconcile_pre_uploads(cx);
        }
        cx.notify();
    }
    pub(crate) fn set_cloud_task_sleeping(&mut self, sleeping: bool) {
        if let Some(task) = &mut self.cloud.native {
            task.wake = sleeping;
        }
    }
    /// Put a queued message in the queue before the server confirms it.
    fn show_optimistic_queued(
        &mut self,
        session: &str,
        id: &str,
        text: &str,
        attachments: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let row = crate::state::OptimisticQueued {
            item: zuse_doc::QueuedMessage {
                id: id.to_owned(),
                text: text.to_owned(),
                attachments,
                hold_for_turn_end: true,
                issued_by: "cloud-authority".into(),
                issued_at: chrono::Utc::now().timestamp_millis(),
                edited_at: None,
                delivery_gate: None,
            },
            message_id: id.to_owned(),
            state: crate::state::OptimisticState::Sending,
        };
        let session = session.to_owned();
        self.state.update(cx, |state, cx| {
            state.push_optimistic_queued(&session, row);
            cx.notify();
        });
    }

    /// Resume a cloud chat's queue that Stop paused. False for other chats.
    pub(crate) fn resume_cloud_queue(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(task) = &self.cloud.native else {
            return false;
        };
        let target = task.target.clone();
        let session = target.initial_session.clone();
        let request = json!({"commandId":uuid::Uuid::new_v4().to_string(),"sessionId":session,
            "action":{"type":"pause-queue","paused":false}});
        self.state.update(cx, |state, cx| {
            state.set_queue_paused(&session, false);
            cx.notify();
        });
        cx.spawn(async move |this, cx| {
            let result = target
                .controller
                .client()
                .call_scoped(
                    methods::CLOUD_TASK_COMMAND,
                    json!({"workspaceId":target.workspace,"expectedAccountId":target.subject,
                    "expectedOrganizationId":target.organization,"request":request}),
                )
                .await;
            if let Err(error) = &result {
                tracing::warn!(workspace = %target.workspace, chat = %session, %error, "cloud queue resume failed");
            }
            let resumed = result.is_ok_and(|value| value["data"]["durablyAdmitted"] == true);
            let _ = this.update(cx, |this, cx| {
                if !resumed {
                    this.state.update(cx, |state, cx| {
                        state.set_queue_paused(&session, true);
                        cx.notify();
                    });
                    this.failure = Some("Couldn't resume the queue. Try again.".into());
                }
                cx.notify();
            });
        })
        .detach();
        true
    }

    /// Put a sent message in the conversation before the server confirms it.
    fn push_cloud_echo(
        &mut self,
        session: &str,
        message: &str,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        let message = message.to_owned();
        let text = text.to_owned();
        let session = session.to_owned();
        self.state.update(cx, |state, cx| {
            let echo = state.user_echo(
                &message,
                format!("text:{message}"),
                text,
                chrono::Utc::now().timestamp_millis(),
            );
            state.push_echo(&session, echo);
            cx.notify();
        });
    }
    /// Take the draft for a message to `target`: the files already going up
    /// to it are the message's now, so letting go of the draft doesn't stop
    /// them. A prompt sent again has its context items unfolded.
    fn take_cloud_draft(
        &mut self,
        text: String,
        target: &crate::state::CloudTarget,
        cx: &mut Context<Self>,
    ) -> DraftTake {
        let staged = self.staged().to_vec();
        self.claim_pre_uploads(target, &staged, cx);
        let mut take = self.take_draft(text, false, cx);
        take.unfold(&uuid::Uuid::new_v4().to_string());
        take
    }
    /// The sent text leaves the editor; delivery continues behind it.
    fn clear_sent_text(&mut self, cx: &mut Context<Self>) {
        // A refused message that came back has gone out again.
        self.settle_cloud_refused();
        self.input.update(cx, |input, cx| input.set_text("", cx));
        cx.notify();
    }
    /// Run a send without losing what is being typed.
    pub(super) fn keeping_draft<R>(
        &mut self,
        cx: &mut Context<Self>,
        retry: impl FnOnce(&mut Self, &mut Context<Self>) -> R,
    ) -> R {
        let draft = self.input.read(cx).text().to_owned();
        let key = self.current_key.clone();
        let contexts = self
            .state
            .update(cx, |state, _| state.take_context_items(&key));
        let result = retry(self, cx);
        self.state.update(cx, |state, cx| {
            for context in contexts {
                state.add_context_item(&key, context);
            }
            cx.notify();
        });
        if !draft.is_empty() && self.input.read(cx).text().is_empty() {
            self.input.update(cx, |input, cx| input.set_text(draft, cx));
        }
        result
    }

    /// Where a cloud conversation's commands go: `None` for a chat on a
    /// computer this app reaches directly.
    pub(crate) fn cloud_command_target(&self) -> Option<crate::state::CloudTarget> {
        self.cloud.native.as_ref().map(|task| task.target.clone())
    }

    /// Show the cloud computer's stage above the composer (`busy` spins).
    pub(crate) fn set_cloud_status(
        &mut self,
        status: Option<(String, bool)>,
        cx: &mut Context<Self>,
    ) {
        if self.cloud.status != status {
            self.cloud.status = status;
            cx.notify();
        }
    }
    /// The conversation's computer needs attention: offer Retry and Delete
    /// on its status line.
    pub(crate) fn set_cloud_status_actions(&mut self, actions: bool, cx: &mut Context<Self>) {
        if self.cloud.status_actions != actions {
            self.cloud.status_actions = actions;
            cx.notify();
        }
    }
    /// The conversation's computer needs this person's GitHub linked.
    pub(crate) fn set_cloud_status_link_github(&mut self, link: bool, cx: &mut Context<Self>) {
        if self.cloud.status_link_github != link {
            self.cloud.status_link_github = link;
            cx.notify();
        }
    }
    /// The selected chat's turn activity. A cloud chat's reads its sends,
    /// the server's command records and the computer's live session;
    /// `computer_starting` (its computer starts under an unanswered message,
    /// which only its conversation knows) shapes the line, never the turn.
    /// Any other chat's reads its session row and the send in flight.
    pub(crate) fn turn_activity(&self, computer_starting: bool, cx: &App) -> TurnActivity {
        if let Some(facts) = self.cloud_turn_facts(cx) {
            return turn_activity::cloud::activity(&facts, computer_starting);
        }
        let state = self.state.read(cx);
        state
            .selected_chat
            .as_deref()
            .map(|chat| TurnActivity::local(state, chat, chrono::Utc::now()))
            .unwrap_or_default()
    }
    /// What a cloud chat's sources say about its turn, when this composer
    /// belongs to one.
    pub(crate) fn cloud_turn_facts<'a>(
        &'a self,
        cx: &'a App,
    ) -> Option<turn_activity::cloud::Facts<'a>> {
        self.cloud.native.as_ref()?;
        let state = self.state.read(cx);
        let local = state
            .selected_chat
            .as_deref()
            .map(|chat| turn_activity::Local::read(state, chat, chrono::Utc::now()))
            .unwrap_or_default();
        Some(turn_activity::cloud::Facts {
            local,
            outbox: self.cloud_activity(),
            refused: self.cloud_refused_note(cx),
            admissions: &self.cloud.admissions,
            transcript: &state.transcript,
        })
    }
    /// The server's command records for the bound chat.
    pub(crate) fn cloud_admissions(&self) -> &Value {
        &self.cloud.admissions
    }
    /// The one status line above the composer while a cloud computer starts:
    /// a new chat's launch, then the conversation's computer stage. A spinner
    /// and a short label while it works; a failed state with Retry and
    /// Delete when it can't go on.
    pub(super) fn cloud_status_row(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<super::tray::TrayPill> {
        if let Some((label, busy)) = self.cloud_creation_activity(cx) {
            let pill = super::tray::TrayPill::new("native-cloud-status", label.to_owned());
            if busy {
                let pill = match self.cloud.upload.as_ref() {
                    Some(upload) => pill.subtitle(upload.detail()),
                    None => pill,
                };
                return Some(pill.icon_element(crate::loaders::mini_mono_spinner(
                    "native-cloud-status-spinner",
                    2.,
                    theme.text_muted,
                    cx.entity_id(),
                    cx,
                )));
            }
            if self.launch_upload_failed() {
                return Some(
                    pill.glyph(crate::icons::CLOUD)
                        .tone(super::tray::TrayTone::Danger)
                        .action(
                            super::tray::tray_text_action(
                                "retry-cloud-upload",
                                "Retry",
                                None,
                                theme,
                            )
                            .tip("Upload the file again")
                            .debug_selector(|| "retry-cloud-upload".into())
                            .on_click(cx.listener(|this, _, _, cx| {
                                let text = this.input.read(cx).text().to_owned();
                                this.send_cloud(text, cx);
                            })),
                        )
                        .action(
                            super::tray::tray_text_action(
                                "remove-cloud-upload",
                                "Remove",
                                None,
                                theme,
                            )
                            .tip("Remove the file and keep your message as a draft")
                            .debug_selector(|| "remove-cloud-upload".into())
                            .on_click(
                                cx.listener(|this, _, _, cx| this.remove_failed_cloud_upload(cx)),
                            ),
                        ),
                );
            }
            return Some(
                pill.glyph(crate::icons::CLOUD)
                    .tone(super::tray::TrayTone::Danger)
                    .action(
                        super::tray::tray_text_action("retry-cloud-launch", "Retry", None, theme)
                            .debug_selector(|| "retry-cloud-launch".into())
                            .on_click(cx.listener(|this, _, _, cx| {
                                let text = this.input.read(cx).text().to_owned();
                                this.send_cloud(text, cx);
                            })),
                    )
                    .action(
                        super::tray::tray_text_action("delete-cloud-launch", "Delete", None, theme)
                            .debug_selector(|| "delete-cloud-launch".into())
                            .on_click(cx.listener(|this, _, _, cx| this.discard_cloud_launch(cx))),
                    ),
            );
        }
        if let Some(upload) = self.cloud_send_upload() {
            // A message's files on their way: how far along they are.
            return Some(
                super::tray::TrayPill::new("cloud-send-upload", upload.label())
                    .subtitle(upload.detail())
                    .icon_element(crate::loaders::mini_mono_spinner(
                        "cloud-send-upload-spinner",
                        2.,
                        theme.text_muted,
                        cx.entity_id(),
                        cx,
                    )),
            );
        }
        let (label, busy) = self.cloud.status.clone()?;
        let pill = super::tray::TrayPill::new("native-cloud-status", label);
        if busy {
            return Some(pill.icon_element(crate::loaders::mini_mono_spinner(
                "native-cloud-status-spinner",
                2.,
                theme.text_muted,
                cx.entity_id(),
                cx,
            )));
        }
        if self.cloud.status_link_github {
            // Only set on a failed computer. Retrying can't help until GitHub
            // is linked, so linking is the main action; Retry stays quiet
            // for once it is.
            return Some(
                super::tray::TrayPill::new("native-cloud-status", "Link your GitHub to continue")
                    .subtitle("Your message stays saved")
                    .icon_element(
                        crate::icons::icon(crate::icons::SITE_GITHUB)
                            .size(px(14.))
                            .text_color(theme.text),
                    )
                    .action(
                        super::tray::tray_quiet_action("retry-cloud-computer", "Retry", theme)
                            .debug_selector(|| "retry-cloud-computer".into())
                            .on_click(
                                cx.listener(|_, _, _, cx| cx.emit(ComposerEvent::CloudStatusRetry)),
                            ),
                    )
                    .action(
                        super::tray::tray_primary_action(
                            "link-github-cloud-computer",
                            "Link GitHub",
                            theme,
                        )
                        .debug_selector(|| "link-github-cloud-computer".into())
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(crate::shell::LinkGithub), cx)
                        }),
                    ),
            );
        }
        let pill = pill.glyph(crate::icons::CLOUD);
        if !self.cloud.status_actions {
            return Some(pill);
        }
        Some(
            pill.tone(super::tray::TrayTone::Danger)
                .action(
                    super::tray::tray_quiet_action("delete-cloud-computer", "Delete", theme)
                        .debug_selector(|| "delete-cloud-computer".into())
                        .on_click(
                            cx.listener(|_, _, _, cx| cx.emit(ComposerEvent::CloudStatusDelete)),
                        ),
                )
                .action(
                    super::tray::tray_primary_action("retry-cloud-computer", "Retry", theme)
                        .debug_selector(|| "retry-cloud-computer".into())
                        .on_click(
                            cx.listener(|_, _, _, cx| cx.emit(ComposerEvent::CloudStatusRetry)),
                        ),
                ),
        )
    }
    /// The new chat's status line: its stage while it is created, or why it
    /// stopped. `busy` spins.
    pub(super) fn cloud_creation_activity(&self, cx: &App) -> Option<(String, bool)> {
        if self.cloud.request.is_none() || self.state.read(cx).selected_chat.is_some() {
            return None;
        }
        if self.cloud.task.is_some() {
            if let Some(upload) = &self.cloud.upload {
                return Some((upload.label(), true));
            }
            let label = self
                .cloud
                .message
                .as_deref()
                .map(short_stage)
                .unwrap_or("Starting computer…");
            return Some((label.to_owned(), true));
        }
        let failure = self
            .failure
            .as_ref()
            .filter(|_| {
                self.failure_key
                    .as_ref()
                    .is_none_or(|key| *key == self.current_key)
            })
            .map(|failure| failure.to_string());
        Some((
            failure.unwrap_or_else(|| {
                if self.cloud.admitted() {
                    "Cloud startup needs attention. Your message is queued.".into()
                } else {
                    "Cloud startup needs attention. Your message is saved here.".into()
                }
            }),
            false,
        ))
    }
    /// The stage of a message still on its way to the agent.
    pub(crate) fn cloud_activity(&self) -> Option<&str> {
        if self.cloud_reupload_in_flight() {
            // Its files are going to the computer again: still just waiting.
            return Some("Waiting for agent…");
        }
        if self.cloud.sending.sending() || self.cloud_outcome_retrying() {
            return Some("Sending message…");
        }
        self.cloud
            .admitted_native
            .as_ref()
            .map(|_| "Waiting for agent…")
    }
    pub(crate) fn needs_cloud_response_activity(&self) -> bool {
        self.cloud.reupload.has_kept() || self.cloud.admitted_native.is_some()
    }

    pub(crate) fn apply_cloud_response_activity_from_state(
        &mut self,
        state: &Entity<AppState>,
        cx: &mut Context<Self>,
    ) {
        if !self.needs_cloud_response_activity() {
            return;
        }
        let started = {
            let messages = &state.read(cx).transcript;
            self.observe_cloud_reupload_transcript(messages);
            self.cloud
                .admitted_native
                .as_deref()
                .is_some_and(|message| zuse_viewport::cloud_response_started(messages, message))
        };
        if started {
            self.cloud.admitted_native = None;
            cx.notify();
        }
    }

    /// The server's records arrived with the chat's history.
    pub(crate) fn apply_cloud_admissions(&mut self, history: &Value, cx: &mut Context<Self>) {
        let admissions = &history["commandAdmissions"];
        if self.cloud.admissions != *admissions {
            self.cloud.admissions = admissions.clone();
            cx.notify();
        }
        self.observe_cloud_outcome(history, cx);
        self.observe_cloud_reupload(admissions, cx);
        self.observe_cloud_refused(admissions, cx);
        let Some(pending) = self.cloud.admitted_native.as_ref() else {
            return;
        };
        // The authoritative command row takes over even when it is queued.
        if admissions
            .as_array()
            .is_some_and(|rows| rows.iter().any(|row| row["messageId"] == pending.as_str()))
        {
            self.cloud.admitted_native = None;
            cx.notify();
        }
    }

    /// The first message of a cloud chat that is still being created.
    pub(crate) fn cloud_launch_prompt(&self) -> Option<String> {
        self.cloud.request.as_ref()?["firstMessage"]
            .as_str()
            .filter(|text| !text.trim().is_empty())
            .map(str::to_owned)
    }
    /// The new chat is still being created (not failed).
    pub(crate) fn cloud_launch_working(&self) -> bool {
        self.cloud.request.is_some() && self.cloud.task.is_some()
    }
    pub(crate) fn cloud_launch_pending(&self, cx: &App) -> bool {
        self.cloud.request.is_some() && self.state.read(cx).selected_chat.is_none()
    }
    pub(super) fn cached_cloud(&self) -> bool {
        self.cloud.cached.is_some()
    }
    /// Bound to a cloud task, which sends with its own saved settings.
    pub(crate) fn native_cloud_task(&self) -> bool {
        self.cloud.native.is_some()
    }
    pub(crate) fn set_cached_cloud(&mut self, paused: bool, cx: &mut Context<Self>) {
        if self.cloud.cached != Some(paused) {
            self.cloud.cached = Some(paused);
            cx.notify();
        }
    }
    pub(super) fn live_cloud_row(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<super::tray::TrayPill> {
        if !self.cloud.rejected_drafts.is_empty() {
            return Some(super::tray::TrayPill::new("rejected-cloud-draft","Previous message was not queued")
                .subtitle("Your previous draft and attachments are preserved.")
                .action(super::tray::tray_text_action("restore-rejected-cloud-draft","Restore previous draft",None,theme)
                    .on_click(cx.listener(|this,_,_,cx| {
                        if !this.input.read(cx).text().is_empty() {
                            this.failure=Some("Clear or save the current draft before restoring the previous message.".into());cx.notify();return;
                        }
                        if !this.cloud.rejected_drafts.is_empty() {
                            let take=this.cloud.rejected_drafts.remove(0);
                            this.restore_rejected_draft(take,cx);
                            this.failure=Some("Draft restored. Check the selected repository before sending.".into());cx.notify();
                        }
                    }))));
        }
        if let Some(paused) = self.cloud.cached {
            return Some(
                super::tray::TrayPill::new(
                    "cached-cloud-connection",
                    if paused {
                        "Cloud workspace paused"
                    } else {
                        "Reconnect to cloud workspace"
                    },
                )
                .glyph(crate::icons::CLOUD)
                .subtitle("Sending a message will resume this workspace.")
                .action(
                    super::tray::tray_text_action(
                        "resume-cloud-workspace",
                        if paused { "Resume" } else { "Reconnect" },
                        None,
                        theme,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.emit(ComposerEvent::ResumeCloud {
                            text: this.input.read(cx).text().to_owned(),
                            send: false,
                        });
                    })),
                ),
            );
        }
        self.state.read(cx).engine()?.cloud_workspace()?;
        let busy = self.cloud.pause_task.is_some();
        if !busy && self.cloud.pause_error.is_none() {
            return None;
        }
        let mut row = super::tray::TrayPill::new(
            "live-cloud-workspace",
            if busy {
                "Pausing cloud workspace…"
            } else {
                "Couldn’t pause cloud workspace"
            },
        )
        .glyph(crate::icons::CLOUD);
        if let Some(error) = &self.cloud.pause_error {
            row = row.subtitle(error.clone());
        }
        Some(
            row.action(
                super::tray::tray_text_action(
                    "pause-cloud-workspace",
                    if busy {
                        "Pausing…"
                    } else if self.cloud.pause_error.is_some() {
                        "Retry pause"
                    } else {
                        "Pause"
                    },
                    None,
                    theme,
                )
                .opacity(if busy { 0.5 } else { 1. })
                .on_click(cx.listener(|this, _, window, cx| this.pause_cloud(window, cx))),
            ),
        )
    }
    pub(crate) fn cloud_has_draft(&self, cx: &App) -> bool {
        self.unsent_input_key(cx).is_some()
    }
    pub(super) fn cloud_holds_unsent(&self) -> bool {
        let cloud = &self.cloud;
        cloud.request.is_some()
            || !cloud.rejected_drafts.is_empty()
            || cloud.sending.holds_unsaved()
            || cloud.outcome.current.is_some()
    }
    pub(crate) fn pause_cloud(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cloud.native.is_some() {
            cx.emit(ComposerEvent::CloudSleepRequested);
            return;
        }
        if self.cloud.pause_task.is_some() {
            return;
        }
        let unsaved_files = window
            .root::<crate::shell::Shell>()
            .flatten()
            .is_none_or(|shell| shell.read(cx).cloud_pause_has_unsaved_work(cx));
        if self.cloud_has_draft(cx) || unsaved_files {
            self.cloud.pause_error = Some("Send or clear drafts and save editor changes before pausing. Your work is preserved.".into());
            cx.notify();
            return;
        }
        let state = self.state.read(cx);
        let Some(engine) = state.engine() else {
            return;
        };
        let Some(workspace) = engine.cloud_workspace() else {
            return;
        };
        let Some(subject) = state.cloud_user_id().map(str::to_owned) else {
            return;
        };
        let Some(controller) = crate::computers::local_controller(cx) else {
            return;
        };
        let target = crate::state::CloudTarget {
            controller,
            subject,
            organization: state.cloud_organization_id().map(str::to_owned),
            workspace,
            initial_session: state.selected_chat.clone().unwrap_or_default(),
        };
        let command = self
            .cloud
            .pause_command
            .get_or_insert_with(|| uuid::Uuid::new_v4().to_string())
            .clone();
        let root = target.controller.clone();
        let request = json!({"workspaceId":target.workspace,"expectedAccountId":target.subject,"expectedOrganizationId":target.organization,"commandId":command});
        let handle = window.window_handle();
        self.cloud.pause_error = None;
        let profile_epoch = self.profile_epoch;
        self.cloud.pause_task = Some(cx.spawn(async move |this, cx| {
            let result = root
                .client()
                .call_scoped(methods::CLOUD_PAUSE, request)
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.profile_epoch != profile_epoch {
                    return;
                }
                this.cloud.pause_task = None;
                match result {
                    Ok(_) => {
                        gpui::App::defer(cx, move |cx| {
                            crate::cloud_history::saved::open(target, cx);
                            if let Some(handle) = handle.downcast::<crate::shell::Shell>() {
                                let _ = handle.update(cx, |shell, window, cx| {
                                    if shell.cloud_pause_can_close(cx)
                                        && shell.prepare_window_close(cx)
                                    {
                                        window.remove_window();
                                    }
                                });
                            }
                        });
                    }
                    Err(error) => this.cloud.pause_error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    pub(super) fn send_cloud(&mut self, text: String, cx: &mut Context<Self>) -> bool {
        if self.cloud.cached.is_some() {
            let text = crate::context_items::with_contexts(&text, &self.staged_contexts(cx));
            cx.emit(ComposerEvent::ResumeCloud { text, send: true });
            return true;
        }
        let state = self.state.read(cx);
        if state.selected_chat.is_some() {
            return false;
        }
        let Some(mut project) = state.cloud_project.clone() else {
            return false;
        };
        if self
            .cloud
            .request
            .as_ref()
            .is_some_and(|request| request["projectId"] != project["projectId"])
        {
            self.refuse(Refusal::LaunchInOtherProject, cx);
            return true;
        }
        if self.cloud.task.is_some() {
            return true;
        }
        if self.cloud.request.is_none() {
            let refreshed = state.cloud_sidebar_projects(cx).into_iter().find(|row| {
                row["projectId"] == project["projectId"] && row["accountId"] == project["accountId"]
            });
            let access = refreshed.as_ref().unwrap_or(&project);
            if access["canCreate"] == false {
                let reason = access["creationBlockedReason"].as_str().unwrap_or(
                    "Select a repository available through your connected GitHub installation.",
                );
                self.refuse(Refusal::LaunchBlocked(reason.to_owned()), cx);
                return true;
            }
        }
        if self.cloud.request.is_none() {
            match self.pickers.read(cx).cloud_launch_provider(cx) {
                Ok(provider) => project["providerId"] = json!(provider),
                Err(reason) => {
                    self.refuse(Refusal::LaunchBlocked(reason), cx);
                    return true;
                }
            }
        }
        if self.cloud.request.is_none() && !self.pickers.read(cx).cloud_model_ready(cx) {
            self.refuse(Refusal::CloudModelMissing, cx);
            return true;
        }
        // Cloud chats are created through this computer's engine, whichever
        // computer's composer asks.
        let Some(controller) = crate::computers::local_controller(cx) else {
            self.refuse(Refusal::EngineOffline, cx);
            return true;
        };
        let Some(subject) = state.cloud_user_id().map(str::to_owned) else {
            self.refuse(Refusal::SignedOut, cx);
            return true;
        };
        let organization = state.cloud_organization_id().map(str::to_owned);
        if self.cloud.owner.as_deref() != Some(subject.as_str())
            || self.cloud.organization != organization
        {
            self.cloud = Launch {
                owner: Some(subject.clone()),
                organization: organization.clone(),
                ..Default::default()
            };
        }
        let expected_owner = organization
            .as_ref()
            .map(|org| format!("organization:{org}"))
            .unwrap_or_else(|| subject.clone());
        if project["accountId"].as_str() != Some(expected_owner.as_str()) {
            self.refuse(Refusal::AccountChanged, cx);
            return true;
        }
        // A launch already requested carries the draft it took; the one in
        // the editor now is not part of it. A picked issue goes along as a file.
        let (mut files, mut file_bytes) = (0, 0);
        if self.cloud.request.is_none() {
            let issue = self.pickers.read(cx).source_issue(cx);
            files = self.staged().len() + usize::from(issue.is_some());
            file_bytes = self
                .staged()
                .iter()
                .map(|file| file.bytes().len())
                .sum::<usize>()
                + issue.map_or(0, |(_, markdown)| markdown.len());
        }
        let target = send_plan::Target::CloudLaunch {
            limit: AttachmentLimit::new(self.pickers.read(cx).cloud_launch_attachment_limit()),
        };
        let outgoing = Outgoing {
            text: &text,
            busy: false,
            steer: false,
            files,
            file_bytes,
            captures: self.staged_appshots().len(),
        };
        if let Err(refusal) = send_plan::plan(&target, &outgoing) {
            self.refuse(refusal, cx);
            return true;
        }
        let mut staged = self
            .cloud
            .launch_take
            .as_ref()
            .map(|take| take.files().to_vec())
            .unwrap_or_default();
        if self.cloud.request.is_none() {
            let (base_ref, branch) = self
                .pickers
                .read(cx)
                .source_cloud_ref(project["defaultBranch"].as_str().unwrap_or("main"), cx);
            let config = self.pickers.read(cx).resolved(cx);
            let (Some(agent), Some(model)) = (config.harness, config.model) else {
                self.refuse(Refusal::AgentOrModelMissing, cx);
                return true;
            };
            if config.plan {
                self.refuse(Refusal::PlanUnavailable, cx);
                return true;
            }
            let size = match self
                .pickers
                .read(cx)
                .cloud_launch_size(project["providerId"].as_str().unwrap_or_default(), cx)
            {
                Ok(size) => size,
                Err(reason) => {
                    self.refuse(Refusal::LaunchBlocked(reason), cx);
                    return true;
                }
            };
            let choice = {
                let pickers = self.pickers.read(cx);
                let preference = pickers.cloud_preference(
                    agent,
                    Some(&model),
                    config.reasoning,
                    Some(config.model_options.clone()),
                );
                pickers
                    .cloud_launch_choice(&preference, zuse_protocol::cloud_launch::Purpose::NewChat)
            };
            let choice = match choice {
                Ok(choice) => choice,
                Err(reason) => {
                    self.refuse(Refusal::LaunchBlocked(reason), cx);
                    return true;
                }
            };
            let runtime_mode = match config.sandbox {
                SandboxLevel::WorkspaceWrite => "approval-required",
                SandboxLevel::Auto => "auto",
                SandboxLevel::DangerFullAccess => "full-access",
            };
            // The launch belongs to this tab: give the draft its own key so
            // the composer can serve other tabs while the chat is created.
            self.ensure_cloud_canvas_key(cx);
            let issue = self.pickers.read(cx).source_issue(cx);
            let take = self.take_draft(text, false, cx).with_issue(issue);
            let prompt = take.prompt();
            staged = take.files().to_vec();
            self.cloud.launch_take = Some(take);
            self.cloud.started_at = Some(std::time::Instant::now());
            self.cloud.request = Some(
                json!({"runtimeMode":runtime_mode,"agentConnectionId":choice.connection_id(),"projectId":project["projectId"],"providerId":project["providerId"],"sizeId":size,"baseRef":base_ref,"branch":branch,"agent":choice.agent,"model":choice.model,"reasoning":choice.reasoning,"modelOptions":choice.model_options,"idempotencyKey":uuid::Uuid::new_v4().to_string(),"firstMessage":prompt,"expectedAccountId":subject,"expectedOrganizationId":organization,"attachmentTransfers":staged.iter().map(|a|json!({"uploadId":a.id,"fileName":a.name})).collect::<Vec<_>>()}),
            );
            if project[crate::shell::SETUP_PROJECT_FLAG] == true {
                self.cloud.request.as_mut().unwrap()["purpose"] =
                    json!(zuse_protocol::machine_setup::PURPOSE);
            }
            if staged.iter().any(|file| file.workspace_handoff) {
                self.cloud.request.as_mut().unwrap()["purpose"] =
                    json!(zuse_protocol::handoff::WORKSPACE_PURPOSE);
            }
            let provider = project["providerId"].as_str().unwrap_or("boxd");
            if self.pickers.read(cx).cloud_v2_available(provider) {
                self.cloud.request.as_mut().unwrap()["initialMessageDelivery"] =
                    json!("server-admitted-v2");
            }
            // Files declared up front: the computer starts now and the
            // bytes upload beside it; the server holds the first turn until
            // they land.
            if !staged.is_empty() && self.pickers.read(cx).cloud_launch_attachment_hold(provider) {
                let pending = launch_upload::pending_attachments(&staged);
                let request = self.cloud.request.as_mut().unwrap();
                request["pendingAttachments"] = json!(pending);
                request["attachmentTransfers"] = json!([]);
            }
            self.input.update(cx, |input, cx| input.set_text("", cx));
            cx.emit(ComposerEvent::CloudLaunchChanged);
        }
        self.pickers
            .update(cx, |pickers, cx| pickers.freeze_cloud_launch(true, cx));
        let request = self.cloud.request.clone().unwrap();
        let accepted = self.cloud.accepted.clone();
        let hold = request["pendingAttachments"]
            .as_array()
            .is_some_and(|files| !files.is_empty());
        self.cloud.message = Some(
            if staged.is_empty() || hold {
                "Starting computer"
            } else {
                "Uploading attachments…"
            }
            .into(),
        );
        if let Some(upload) = self.cloud.upload.as_mut() {
            upload.failed = None;
        }
        self.failure = None;
        let launch_controller = controller.clone();
        // The launch belongs to this tab's draft: progress and the outcome land
        // on it even after the user moves to another tab or chat.
        let key = self.current_key.clone();
        let profile_epoch = self.profile_epoch;
        self.cloud.task = Some(cx.spawn(async move |this, cx| {
            let mut request = request;
            let mut staged = staged;
            // Images bigger than any model looks at go scaled down (off the
            // UI thread), and the files declared up front are those bytes. A
            // retry keeps them: shrinking an already shrunk file is a no-op.
            if accepted.is_none() && hold {
                let files = staged.clone();
                staged = cx
                    .background_executor()
                    .spawn(async move { attachments::shrink_for_cloud(files) })
                    .await;
                request["pendingAttachments"] =
                    json!(launch_upload::pending_attachments(&staged));
                let (files, declared) = (staged.clone(), request["pendingAttachments"].clone());
                let _ = this.update(cx, |this, cx| {
                    this.on_launch(&key, cx, |this, _| {
                        if let Some(take) = this.cloud.launch_take.as_mut() {
                            take.replace_files(files);
                        }
                        if let Some(request) = this.cloud.request.as_mut() {
                            request["pendingAttachments"] = declared;
                        }
                    })
                });
            }
            if accepted.is_none() && !hold {
                for attachment in &staged {
                    if let Err(error) = uploads::upload_attachment(
                        &controller.engine(),
                        cx.background_executor(),
                        uploads::Destination::Engine,
                        &attachment.id,
                        attachment,
                        None,
                    )
                    .await
                    {
                        let name = &attachment.name;
                        let _ = this.update(cx, |this, cx| {
                            this.on_profile_launch(profile_epoch, &key, cx, |this, cx| this.cloud_failure(format!("{name} couldn't be uploaded: {error}"), cx))
                        });
                        return;
                    }
                }
            }
            let create = gpui_tokio::Tokio::spawn(cx, async move {
                match accepted {
                    Some(value) => Ok(value),
                    None => {
                        let response = launch_controller
                            .client()
                            .call_scoped(methods::CLOUD_CREATE, request)
                            .await?;
                        let value = &response["workspace"];
                        Ok::<Value, zuse_rpc::RpcError>(
                            value.get("workspace").unwrap_or(value).clone(),
                        )
                    }
                }
            });
            // A server that never answers must not hold the tab: past the
            // deadline the launch shows as failed with Retry and Delete.
            let deadline = cx.background_executor().timer(CLOUD_CREATE_DEADLINE);
            let result = match futures::future::select(create, deadline).await {
                futures::future::Either::Left((result, _)) => Some(result),
                futures::future::Either::Right(_) => None,
            };
            let workspace = match result {
                Some(Ok(Ok(value))) => value,
                _ => {
                    let message = match result {
                        Some(Ok(Err(error))) => error.to_string(),
                        None => CLOUD_CREATE_TIMEOUT.into(),
                        _ => {
                            "Cloud request interrupted. Retry the same request to check acceptance."
                                .into()
                        }
                    };
                    let _ = this.update(cx, |this, cx| {
                        this.on_profile_launch(profile_epoch, &key, cx, |this, cx| this.cloud_create_failure(message, cx))
                    });
                    return;
                }
            };
            let id = workspace["workspaceId"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let initial = workspace["initialSessionId"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            if id.is_empty() || initial.is_empty() {
                let _ = this.update(cx, |this, cx| {
                    this.on_profile_launch(profile_epoch, &key, cx, |this, cx| {
                        this.cloud_failure("Invalid cloud launch response".into(), cx)
                    })
                });
                return;
            }
            // The computer a chat is started from is its primary. Only a
            // created chat claims it; the launch never waits long for it.
            super::computers::claim_primary(
                crate::state::CloudTarget {
                    controller: controller.clone(),
                    subject: subject.clone(),
                    organization: organization.clone(),
                    workspace: id.clone(),
                    initial_session: initial.clone(),
                },
                initial.clone(),
                None,
                cx.background_executor().clone(),
            )
            .await;
            if workspace["commandDeliveryMode"] == "server-admitted-v2"
                && workspace["commandAdmissionVersion"] == 2
            {
                if hold {
                    // The computer is starting: its first turn waits on the
                    // server for these files. A Retry skips files that
                    // already committed.
                    let mut progress = None;
                    let _ = this.update(cx, |this, cx| {
                        this.on_launch(&key, cx, |this, cx| {
                            let resumed = launch_upload::Progress::resume(
                                &staged,
                                this.cloud.upload.as_ref(),
                            );
                            this.cloud.accepted = Some(workspace.clone());
                            this.cloud.upload = Some(resumed.clone());
                            progress = Some(resumed);
                            cx.emit(ComposerEvent::CloudLaunchChanged);
                            cx.notify();
                        })
                    });
                    let Some(progress) = progress else {
                        return;
                    };
                    let engine = controller.clone();
                    let account = subject.clone();
                    let scope = organization.clone();
                    let call =
                        launch_upload::asset_call(&engine, &id, &account, scope.as_deref());
                    let executor = cx.background_executor().clone();
                    let mut upload = std::pin::pin!(launch_upload::upload_files(
                        &call,
                        &executor,
                        &launch_upload::STORAGE_ROUTE,
                        &staged,
                        &progress
                    ));
                    let result = loop {
                        let paint = executor.timer(launch_upload::PAINT_INTERVAL);
                        match futures::future::select(upload.as_mut(), paint).await {
                            futures::future::Either::Left((result, _)) => break result,
                            futures::future::Either::Right(_) => {
                                if this
                                    .update(cx, |this, cx| {
                                        this.on_launch(&key, cx, |_, cx| cx.notify())
                                    })
                                    .is_err()
                                {
                                    return;
                                }
                            }
                        }
                    };
                    let _ = this.update(cx, |this, cx| {
                        this.on_launch(&key, cx, |this, cx| match result {
                            Ok(()) => {
                                this.finish_admitted_launch(workspace, subject, organization, cx)
                            }
                            Err(failure) => this.launch_upload_failure(failure, cx),
                        })
                    });
                    return;
                }
                let _ = this.update(cx, |this, cx| {
                    this.on_profile_launch(profile_epoch, &key, cx, |this, cx| {
                        this.finish_admitted_launch(workspace, subject, organization, cx)
                    })
                });
                return;
            }
            if this
                .update(cx, |this, cx| {
                    this.on_profile_launch(profile_epoch, &key, cx, |this, cx| {
                        this.cloud.accepted = Some(workspace);
                        this.cloud.message = Some("Starting computer".into());
                        cx.emit(ComposerEvent::CloudLaunchChanged);
                        cx.notify();
                    })
                })
                .is_err()
            {
                return;
            }
            let root = controller.clone();
            let workspace_id = id.clone();
            let open_subject = subject.clone();
            let open_organization = organization.clone();
            let open = gpui_tokio::Tokio::spawn(cx, async move {
                root.client()
                    .subscribe_scoped(
                        methods::CLOUD_ENVIRONMENT,
                        json!({"workspaceId":workspace_id,"expectedAccountId":open_subject,"expectedOrganizationId":open_organization}),
                    )
                    .await
            });
            let mut updates = match open.await {
                Ok(Ok(updates)) => updates,
                _ => {
                    let _ = this.update(cx, |this, cx| {
                        this.on_profile_launch(profile_epoch, &key, cx, |this, cx| {
                            this.cloud_failure(
                                "Cloud connection interrupted. Retry to reopen the accepted workspace."
                                    .into(),
                                cx,
                            )
                        })
                    });
                    return;
                }
            };
            // A computer that never becomes ready ends in a failed state too.
            let ready_by = std::time::Instant::now() + CLOUD_READY_DEADLINE;
            loop {
                let remaining = ready_by.saturating_duration_since(std::time::Instant::now());
                let next = futures::future::select(
                    Box::pin(updates.recv()),
                    cx.background_executor().timer(remaining),
                )
                .await;
                let value = match next {
                    futures::future::Either::Left((Some(value), _)) => value,
                    futures::future::Either::Left((None, _)) => break,
                    futures::future::Either::Right(_) => {
                        let _ = this.update(cx, |this, cx| {
                            this.on_profile_launch(profile_epoch, &key, cx, |this, cx| {
                                this.cloud_failure(CLOUD_READY_TIMEOUT.into(), cx)
                            })
                        });
                        return;
                    }
                };
                if value["state"] == "ready" {
                    let _ = this.update(cx, |this, cx| {
                        this.on_profile_launch(profile_epoch, &key, cx, |this, cx| {
                            let workspace = this.cloud.accepted.clone().unwrap_or_default();
                            this.finish_admitted_launch(workspace, subject, organization, cx)
                        })
                    });
                    return;
                }
                if matches!(value["state"].as_str(), Some("blocked" | "failed")) {
                    let _ = this.update(cx, |this, cx| {
                        this.on_profile_launch(profile_epoch, &key, cx, |this, cx| {
                            this.cloud_failure(
                                value["message"]
                                    .as_str()
                                    .unwrap_or("Cloud startup failed")
                                    .into(),
                                cx,
                            )
                        })
                    });
                    return;
                }
                if this
                    .update(cx, |this, cx| {
                        this.on_profile_launch(profile_epoch, &key, cx, |this, cx| {
                            this.cloud.message = value["message"].as_str().map(str::to_owned);
                            cx.notify();
                        })
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.on_profile_launch(profile_epoch, &key, cx, |this, cx| {
                    this.cloud_failure(
                        "Cloud startup connection closed. Retry to reopen the accepted workspace."
                            .into(),
                        cx,
                    )
                })
            });
        }));
        cx.emit(ComposerEvent::CloudLaunchChanged);
        cx.notify();
        true
    }
    /// The server admitted the new chat: hand it to the shell, which opens
    /// it in the tab that sent it.
    fn finish_admitted_launch(
        &mut self,
        workspace: Value,
        account: String,
        organization: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let launch = self.cloud.request.take().unwrap_or_default();
        self.cloud.accepted = None;
        self.cloud.upload = None;
        self.cloud.launch_take = None;
        self.cloud.task = None;
        self.cloud.message = None;
        self.cloud.failure = None;
        if !self.parked_launch_run {
            self.pickers
                .update(cx, |pickers, cx| pickers.finish_cloud_launch(cx));
        }
        cx.emit(ComposerEvent::CloudAdmitted {
            key: self.current_key.clone(),
            workspace,
            account,
            organization,
            launch,
        });
        cx.emit(ComposerEvent::CloudLaunchChanged);
        cx.notify();
    }
    /// Run `update` against the launch that `key`'s tab sent. While that tab
    /// is in front this is the composer's own launch; otherwise the parked
    /// launch is swapped in for the update and parked again after, so the
    /// tab in front keeps its own draft, pickers and errors.
    /// [`Self::on_launch`] for a launch started in one workspace profile: after
    /// a workspace switch its late progress and outcome are dropped.
    pub(super) fn on_profile_launch(
        &mut self,
        profile_epoch: u64,
        key: &str,
        cx: &mut Context<Self>,
        update: impl FnOnce(&mut Self, &mut Context<Self>),
    ) {
        if self.profile_epoch != profile_epoch {
            return;
        }
        self.on_launch(key, cx, update);
    }
    pub(super) fn on_launch(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
        update: impl FnOnce(&mut Self, &mut Context<Self>),
    ) {
        if self.current_key == key {
            update(self, cx);
            return;
        }
        let Some(parked) = self.parked_launches.remove(key) else {
            // The tab was closed and its launch discarded.
            return;
        };
        let active = self.cloud.take_launch();
        let failure = (self.failure.take(), self.failure_key.take());
        let current = std::mem::replace(&mut self.current_key, key.to_owned());
        self.cloud.put_launch(parked);
        self.parked_launch_run = true;
        update(self, cx);
        self.parked_launch_run = false;
        let mut done = self.cloud.take_launch();
        if let Some(error) = self.failure.take() {
            done.failure = Some(error);
        }
        self.current_key = current;
        if done.pending() {
            self.parked_launches.insert(key.to_owned(), done);
        }
        self.cloud.put_launch(active);
        (self.failure, self.failure_key) = failure;
        cx.emit(ComposerEvent::CloudLaunchChanged);
        cx.notify();
    }
    /// Navigation moved the composer from `from` to `to`: a pending launch
    /// stays with its tab, and the one waiting for `to` comes back.
    pub(super) fn swap_cloud_launch(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        if self.cloud.pending() {
            let mut launch = self.cloud.take_launch();
            if self.failure_key.as_deref() == Some(from) {
                launch.failure = self.failure.take();
                self.failure_key = None;
            }
            self.parked_launches.insert(from.to_owned(), launch);
            self.pickers
                .update(cx, |pickers, cx| pickers.freeze_cloud_launch(false, cx));
        }
        if let Some(mut launch) = self.parked_launches.remove(to) {
            if let Some(error) = launch.failure.take() {
                self.failure = Some(error);
                self.failure_key = Some(to.to_owned());
            }
            self.cloud.put_launch(launch);
            // The pickers freeze again once the tab's own choices are back
            // (see `refreeze_cloud_launch`).
        }
    }
    /// The tab with a pending launch is in front again with its choices
    /// restored: lock them while the chat is being created.
    pub(crate) fn refreeze_cloud_launch(&mut self, cx: &mut Context<Self>) {
        if self.cloud.pending() {
            self.pickers
                .update(cx, |pickers, cx| pickers.freeze_cloud_launch(true, cx));
        }
    }
    /// Whether the tab drafted under `key` is creating a cloud chat.
    pub(crate) fn has_cloud_launch(&self, key: &str) -> bool {
        if key == self.current_key {
            self.cloud.pending()
        } else {
            self.parked_launches.contains_key(key)
        }
    }
    /// The pending launch of the tab drafted under `key`, for its sidebar
    /// row and tab label.
    pub(crate) fn cloud_launch_summary(&self, key: &str) -> Option<CloudLaunchSummary> {
        let launch = if key == self.current_key {
            &self.cloud
        } else {
            self.parked_launches.get(key)?
        };
        let request = launch.request.as_ref()?;
        Some(CloudLaunchSummary {
            key: key.to_owned(),
            project_id: request["projectId"].as_str().unwrap_or_default().to_owned(),
            first_message: request["firstMessage"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            harness: serde_json::from_value(request["agent"].clone()).ok(),
            workspace: launch.accepted.as_ref().and_then(|row| {
                row["workspaceId"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
            }),
            failed: launch.task.is_none(),
            started_at: launch.started_at,
        })
    }
    /// Every pending launch, the one in front first.
    pub(crate) fn cloud_launch_summaries(&self) -> Vec<CloudLaunchSummary> {
        std::iter::once(self.current_key.as_str())
            .chain(self.parked_launches.keys().map(String::as_str))
            .filter_map(|key| self.cloud_launch_summary(key))
            .collect()
    }
    /// Delete the failed (or stuck) chat this tab is creating: an accepted
    /// computer is archived, and the first message returns to the draft.
    pub(crate) fn discard_cloud_launch(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.cloud.request.take() else {
            return;
        };
        let accepted = self.cloud.accepted.take();
        self.cloud.task = None;
        self.cloud.message = None;
        self.cloud.failure = None;
        self.cloud.upload = None;
        let take = self.take_launch_draft(&request);
        if self
            .failure_key
            .as_ref()
            .is_none_or(|key| *key == self.current_key)
        {
            self.failure = None;
            self.failure_key = None;
        }
        self.pickers
            .update(cx, |pickers, cx| pickers.freeze_cloud_launch(false, cx));
        if self.input.read(cx).text().is_empty() {
            self.restore_rejected_draft(take, cx);
        } else {
            // A newer draft is in the box: the message and its files wait
            // behind "Restore previous draft" instead of being lost.
            self.cloud.rejected_drafts.push(take);
        }
        self.archive_abandoned_launch(request, accepted, cx);
        cx.emit(ComposerEvent::CloudLaunchChanged);
        cx.notify();
    }
    /// A launch whose tab was closed or deleted must not leave a computer
    /// running unnoticed: an accepted computer is archived; one whose create
    /// may still be in flight is looked up by replaying the same create
    /// (idempotent by its key) and archived once the server returns it.
    pub(super) fn archive_abandoned_launch(
        &mut self,
        request: Value,
        accepted: Option<Value>,
        cx: &mut Context<Self>,
    ) {
        let Some(controller) = crate::computers::local_controller(cx) else {
            return;
        };
        let known = accepted
            .as_ref()
            .and_then(|row| row["workspaceId"].as_str())
            .map(str::to_owned);
        gpui_tokio::Tokio::spawn(cx, async move {
            let workspace = match known {
                Some(workspace) => workspace,
                None => match controller
                    .client()
                    .call_scoped(methods::CLOUD_CREATE, request.clone())
                    .await
                {
                    Ok(response) => {
                        let row = &response["workspace"];
                        let row = row.get("workspace").unwrap_or(row);
                        match row["workspaceId"].as_str().filter(|id| !id.is_empty()) {
                            Some(id) => id.to_owned(),
                            None => return,
                        }
                    }
                    // Refused: no computer exists for this request.
                    Err(_) => return,
                },
            };
            // One command identity across tries: a slow archive that did
            // land is not archived twice. A dropped call is tried again so
            // the computer never keeps running unnoticed.
            let params = json!({"workspaceId":workspace,
                "expectedAccountId":request["expectedAccountId"],
                "expectedOrganizationId":request["expectedOrganizationId"],
                "commandId":uuid::Uuid::new_v4().to_string()});
            for attempt in 1..=ARCHIVE_ATTEMPTS {
                match controller
                    .client()
                    .call_scoped(methods::CLOUD_ARCHIVE, params.clone())
                    .await
                {
                    Ok(_) => return,
                    Err(error) => {
                        tracing::warn!(%error, attempt, "archiving an abandoned cloud launch failed");
                        if attempt < ARCHIVE_ATTEMPTS {
                            tokio::time::sleep(std::time::Duration::from_secs(2u64.pow(attempt)))
                                .await;
                        }
                    }
                }
            }
        })
        .detach();
    }
    /// A tab that is closed takes its pending chat creation with it, without
    /// leaving its computer behind.
    pub(super) fn abandon_launch(&mut self, mut launch: Launch, cx: &mut Context<Self>) {
        launch.task = None;
        if let Some(request) = launch.request.take() {
            self.archive_abandoned_launch(request, launch.accepted.take(), cx);
        }
    }
    fn cloud_create_failure(&mut self, message: String, cx: &mut Context<Self>) {
        // A parked tab keeps its request: Retry there gets the same answer
        // and handles it in front of the user.
        if !self.parked_launch_run
            && self.cloud.accepted.is_none()
            && zuse_engine::cloud::definitive_create_rejection(&message).is_some()
        {
            if let Some(request) = self.cloud.request.take() {
                let take = self.take_launch_draft(&request);
                let same_project = self
                    .state
                    .read(cx)
                    .cloud_project
                    .as_ref()
                    .is_some_and(|project| project["projectId"] == request["projectId"]);
                if same_project && self.input.read(cx).text().is_empty() {
                    self.restore_rejected_draft(take, cx);
                } else {
                    self.cloud.rejected_drafts.push(take);
                }
            }
            self.cloud.task = None;
            self.cloud.message = None;
            self.pickers
                .update(cx, |pickers, cx| pickers.finish_cloud_launch(cx));
            self.failure = Some(format!("Draft saved · not queued. {message}").into());
            self.failure_key = None;
            cx.emit(ComposerEvent::CloudLaunchChanged);
            cx.notify();
        } else {
            self.cloud_failure(message, cx);
        }
    }
    /// The first message of a launch that won't go ahead, out of the launch.
    fn take_launch_draft(&mut self, request: &Value) -> DraftTake {
        self.cloud.launch_take.take().unwrap_or_else(|| {
            let text = request["firstMessage"].as_str().unwrap_or_default();
            let source = request["idempotencyKey"].as_str().unwrap_or_default();
            DraftTake::from_prompt(text, Vec::new(), source)
        })
    }
    fn restore_rejected_draft(&mut self, take: DraftTake, cx: &mut Context<Self>) {
        let key = self.current_key.clone();
        self.return_draft(take, &key, &[], None, cx);
    }
    /// A first-message file ran out of attempts while the computer started:
    /// the launch waits with Retry (the same files to the same computer)
    /// and Remove.
    fn launch_upload_failure(&mut self, failure: launch_upload::Failure, cx: &mut Context<Self>) {
        tracing::warn!(error = %failure.error, "cloud launch upload failed");
        if let Some(upload) = self.cloud.upload.as_mut() {
            upload.failed = Some(failure.file);
        }
        self.cloud_failure(
            format!(
                "Couldn't upload {}: {}. Your message is saved here.",
                failure.name, failure.error
            ),
            cx,
        );
    }
    /// The launch's upload stopped and offers Remove.
    pub(super) fn launch_upload_failed(&self) -> bool {
        self.cloud.task.is_none()
            && self
                .cloud
                .upload
                .as_ref()
                .is_some_and(|upload| upload.failed.is_some())
    }
    /// Remove the file that wouldn't upload. The started computer is archived
    /// (its first turn waits for that file), and the message with its other
    /// files returns to the draft, ready to send again.
    pub(crate) fn remove_failed_cloud_upload(&mut self, cx: &mut Context<Self>) {
        let Some(failed) = self
            .cloud
            .upload
            .as_ref()
            .and_then(|upload| upload.failed.clone())
        else {
            return;
        };
        self.discard_cloud_launch(cx);
        self.drafts
            .retain_files(&self.current_key, |file| file.id != failed);
        for take in &mut self.cloud.rejected_drafts {
            take.remove_file(&failed);
        }
        self.sync_attachment_chips(cx);
        cx.notify();
    }
    pub(super) fn cloud_failure(&mut self, message: String, cx: &mut Context<Self>) {
        self.cloud.task = None;
        self.cloud.message = None;
        self.failure = Some(message.into());
        // A new chat's failure stays on its own tab.
        self.failure_key = self
            .cloud
            .request
            .is_some()
            .then(|| self.current_key.clone());
        cx.emit(ComposerEvent::CloudLaunchChanged);
        cx.notify();
    }
}

/// A cloud chat's computer was asked to wake but isn't connected yet.
pub(crate) enum ComputerWait {
    /// The composer went away while waiting.
    Gone,
    /// The computer didn't connect within [`COMPUTER_WAIT`].
    TimedOut,
}
/// How long a message's files wait for their computer to connect.
pub(crate) const COMPUTER_WAIT: std::time::Duration = std::time::Duration::from_secs(180);
pub(crate) const COMPUTER_TIMEOUT: &str =
    "The computer didn't start in time to receive the files. Send again to retry.";
/// Wake a cloud chat's computer if it sleeps and wait up to
/// [`COMPUTER_WAIT`] for its connection, so files can go straight to it
/// instead of server storage.
pub(crate) async fn computer_engine(
    this: &gpui::WeakEntity<Composer>,
    profile_epoch: u64,
    chat: &str,
    cx: &mut gpui::AsyncApp,
) -> Result<crate::state::EngineHandle, ComputerWait> {
    let ready = |cx: &mut gpui::AsyncApp| {
        this.read_with(cx, |this, cx| {
            if this.profile_epoch != profile_epoch || this.current_key != chat {
                return Err(ComputerWait::Gone);
            }
            let state = this.state.read(cx);
            Ok((state.connection == crate::state::ConnectionStatus::Ready)
                .then(|| state.engine().cloned())
                .flatten())
        })
        .map_err(|_| ComputerWait::Gone)?
    };
    match ready(cx) {
        Ok(Some(engine)) => return Ok(engine),
        Ok(None) => {}
        Err(_) => return Err(ComputerWait::Gone),
    }
    let _ = this.update(cx, |_, cx| cx.emit(ComposerEvent::CloudWakeRequested));
    let started = std::time::Instant::now();
    loop {
        if started.elapsed() > COMPUTER_WAIT {
            return Err(ComputerWait::TimedOut);
        }
        cx.background_executor()
            .timer(std::time::Duration::from_millis(250))
            .await;
        match ready(cx) {
            Ok(Some(engine)) => return Ok(engine),
            Ok(None) => {}
            Err(_) => return Err(ComputerWait::Gone),
        }
    }
}
/// Upload files straight to a connected cloud computer, two at a time (each
/// upload holds its whole encoded file), keeping their order. Returns their
/// paths on the computer.
pub(crate) async fn upload_to_computer(
    engine: &crate::state::EngineHandle,
    executor: &gpui::BackgroundExecutor,
    staged: &[StagedAttachment],
) -> Result<Vec<String>, String> {
    use futures::{StreamExt as _, TryStreamExt as _};
    futures::stream::iter(staged.iter())
        .map(|attachment| {
            uploads::upload_attachment(
                engine,
                executor,
                uploads::Destination::Computer,
                &attachment.id,
                attachment,
                None,
            )
        })
        .buffered(2)
        .try_collect::<Vec<_>>()
        .await
        .map_err(|error| format!("The files couldn't reach the computer: {error}"))
}
/// Record where a message's files landed on its computer.

#[cfg(test)]
mod cached_tests {
    use super::*;

    #[gpui::test]
    fn cloud_messages_not_yet_sent_count_as_unsent_input(cx: &mut gpui::TestAppContext) {
        let state = cx.new(|_| crate::state::AppState::new());
        let composer = cx.new(|cx| Composer::new(state, cx));
        composer.update(cx, |composer, cx| {
            assert_eq!(composer.unsent_input_key(cx), None);
            composer.cloud.request = Some(json!({"firstMessage":"Create the chat"}));
            assert!(composer.unsent_input_key(cx).is_some());
            composer.cloud.request = None;
            composer.parked_launches.insert(
                "cloud-canvas:other".into(),
                Launch {
                    request: Some(json!({"firstMessage":"Another tab"})),
                    ..Default::default()
                },
            );
            assert_eq!(
                composer.unsent_input_key(cx).as_deref(),
                Some("cloud-canvas:other")
            );
            composer.parked_launches.clear();
            composer.cloud.pending_native = Some(json!({"action":{"type":"submit"}}));
            assert!(composer.unsent_input_key(cx).is_some());
            composer.cloud.pending_native = None;
            composer
                .cloud
                .rejected_drafts
                .push(DraftTake::detached("Rejected draft".into(), Vec::new()));
            assert!(composer.unsent_input_key(cx).is_some());
            composer.cloud.rejected_drafts.clear();
            composer.cloud.outbox.later.push_back(runtime_update::Held {
                request: json!({}),
                take: DraftTake::detached("Sent after it".into(), Vec::new()),
            });
            assert!(composer.unsent_input_key(cx).is_some());
            composer.cloud.outbox.later.clear();
            assert_eq!(composer.unsent_input_key(cx), None);
        });
    }

    #[gpui::test]
    fn plain_cloud_followup_steers_without_catalog_or_picker_override(
        cx: &mut gpui::TestAppContext,
    ) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let (send, _receive) = tokio::sync::mpsc::channel(1);
        let (_replies, replies) = tokio::sync::mpsc::channel(1);
        let controller =
            crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(send, replies));
        let state = cx.new(|_| crate::state::AppState::new());
        let composer = cx.new(|cx| Composer::new(state, cx));
        composer.update(cx, |c, cx| {
            let target = crate::state::CloudTarget { controller: controller.into(), subject: "owner".into(), organization: None, workspace: "task".into(), initial_session: "session".into() };
            c.set_cloud_task(target.clone(), json!({"agent":"codex","model":"old-model","reasoning":"low","queueRunSelectionVersion":1}), cx);
            c.set_cloud_task(target, json!({"agent":"codex","model":"gpt-6.1-sol","reasoning":"high","queueRunSelectionVersion":1}), cx);
            assert_eq!(c.pickers.read(cx).cloud_task_choice().unwrap().model.as_deref(), Some("gpt-6.1-sol"));
            assert!(c.send_cloud_task_as("keep going".into(), true, false, cx));
            let request = c.cloud.pending_native.as_ref().unwrap();
            assert_eq!(request["action"]["payload"]["kind"], "steer");
            assert!(request["action"]["input"].is_null());
            c.cloud.task = None;
        });
    }

    #[gpui::test]
    fn cloud_queue_preserves_selected_run_config_and_old_server_draft(
        cx: &mut gpui::TestAppContext,
    ) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        for version in [0, 1] {
            let (send, receive) = tokio::sync::mpsc::channel(1);
            let (_replies, replies) = tokio::sync::mpsc::channel(1);
            let controller = crate::state::EngineHandle::from_test_client(
                zuse_rpc::RpcClient::new(send, replies),
            );
            let state = cx.new(|_| {
                let mut state = crate::state::AppState::new();
                state.apply_cloud_account(json!({"user":{"id":"queue-owner"},"orgId":null}));
                state
            });
            let composer = cx.new(|cx| Composer::new(state, cx));
            composer.update(cx,|c,cx| {
                let target=crate::state::CloudTarget{controller: controller.into(),subject:"queue-owner".into(),organization:None,workspace:"task".into(),initial_session:"session".into()};
                c.set_cloud_task(target,json!({"agent":"grok","model":"selected-grok","reasoning":"high","modelOptions":{"speed":"fast"},"sandbox":"workspace-write","queueRunSelectionVersion":version}),cx);
                c.pickers.update(cx, |p, cx| { p.set_cloud_task_sandbox(SandboxLevel::WorkspaceWrite, cx); });
                c.input.update(cx,|input,cx|input.set_text("Keep this queued draft",cx));
                c.drafts.insert_files(&c.current_key,vec![StagedAttachment::from_file("notes.txt",b"retained bytes".to_vec())]);
                assert!(c.send_cloud_task("Keep this queued draft".into(),true,cx));
                if version==0 {assert_eq!(c.input.read(cx).text(),"Keep this queued draft");assert_eq!(c.staged().len(),1);assert!(c.cloud.pending_native.is_none());assert!(c.failure.as_deref().unwrap().contains("draft is preserved"));}
                else {assert_eq!(c.input.read(cx).text(),"","a queued message leaves the draft at once");assert!(c.staged().is_empty());let request=c.cloud.pending_native.as_ref().unwrap();assert_eq!(request["action"]["input"]["runSelection"],json!({"harness":"grok","model":"selected-grok","reasoning":"high","modelOptions":{"speed":"fast"},"sandbox":"workspace-write"}));assert_eq!(request["action"]["input"]["text"],"Keep this queued draft");assert_eq!(c.cloud.native_take.as_ref().unwrap().files().len(),1);c.cloud.task=None;}
            });
            drop(receive);
        }
    }
    #[gpui::test]
    fn a_cloud_send_joins_the_chat_at_once_and_returns_to_the_draft_on_failure(
        cx: &mut gpui::TestAppContext,
    ) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let (send, receive) = tokio::sync::mpsc::channel(1);
        let (_replies, replies) = tokio::sync::mpsc::channel(1);
        let controller =
            crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(send, replies));
        let state = cx.new(|_| {
            let mut state = crate::state::AppState::new();
            state.apply_cloud_account(json!({"user":{"id":"owner"},"orgId":null}));
            // A cloud conversation's selected chat is its session.
            state.selected_chat = Some("session".into());
            state
        });
        let composer = cx.new(|cx| Composer::new(state.clone(), cx));
        composer.update(cx, |c, cx| {
            let target = crate::state::CloudTarget {
                controller: controller.into(),
                subject: "owner".into(),
                organization: None,
                workspace: "task".into(),
                initial_session: "session".into(),
            };
            c.set_cloud_task(
                target,
                json!({"agent":"codex","model":"gpt-6.1-sol","runtimeMode":"full-access"}),
                cx,
            );
            c.input.update(cx, |input, cx| input.set_text("Look at this", cx));
            assert!(c.send_cloud_task("Look at this".into(), false, cx));
            // Before any upload or admission completes.
            assert_eq!(c.input.read(cx).text(), "", "the draft clears at once");
            let echoed = |cx: &App| {
                state
                    .read(cx)
                    .pending_echoes()
                    .iter()
                    .any(|entry| matches!(&entry.parts[..], [zuse_model::MessagePart::Text { text, .. }] if text == "Look at this"))
            };
            assert!(echoed(cx), "the message is in the chat at once");
            // Delivery fails: it leaves the chat and returns to the draft.
            c.cloud.task = None;
            c.return_native_send(None, cx);
            assert!(!echoed(cx));
            assert_eq!(c.input.read(cx).text(), "Look at this");
            assert!(c.cloud.pending_native.is_some(), "Retry keeps the same identity");
        });
        drop(receive);
    }
    /// A composer for a cloud chat whose server takes queued messages.
    fn cloud_composer(
        cx: &mut gpui::TestAppContext,
    ) -> (
        Entity<crate::state::AppState>,
        Entity<Composer>,
        Box<dyn std::any::Any>,
    ) {
        let (send, receive) = tokio::sync::mpsc::channel(8);
        let (_replies, replies) = tokio::sync::mpsc::channel(1);
        let controller =
            crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(send, replies));
        let state = cx.new(|_| {
            let mut state = crate::state::AppState::new();
            state.apply_cloud_account(json!({"user":{"id":"owner"},"orgId":null}));
            state.selected_chat = Some("session".into());
            state
        });
        let composer = cx.new(|cx| Composer::new(state.clone(), cx));
        composer.update(cx, |c, cx| {
            let target = crate::state::CloudTarget {
                controller: controller.into(),
                subject: "owner".into(),
                organization: None,
                workspace: "task".into(),
                initial_session: "session".into(),
            };
            c.set_cloud_task(
                target,
                json!({"agent":"codex","model":"gpt-6.1-sol","runtimeMode":"full-access","queueRunSelectionVersion":1}),
                cx,
            );
        });
        (state, composer, Box::new(receive))
    }
    #[gpui::test]
    fn cloud_model_pick_reverted_to_running_model_steers(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let (_state, composer, _receive) = cloud_composer(cx);
        composer.update(cx, |c, cx| {
            c.pickers.update(cx, |p, cx| {
                p.change_cloud_task_model_for_test("another-model", cx);
                assert!(p.cloud_task_selection_changed());
                p.change_cloud_task_model_for_test("gpt-6.1-sol", cx);
                assert!(!p.cloud_task_selection_changed());
            });
            assert!(c.send_cloud_task("Follow up".into(), true, cx));
            let request = c.cloud.pending_native.as_ref().unwrap();
            assert_eq!(request["action"]["payload"]["kind"], "steer");
            c.cloud.task = None;
        });
    }

    #[gpui::test]
    fn cloud_model_pick_survives_reopening_and_queues(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let (state, composer, _receive) = cloud_composer(cx);
        let target = composer.update(cx, |c, cx| {
            c.pickers.update(cx, |p, cx| {
                p.change_cloud_task_model_for_test("another-model", cx);
            });
            c.cloud.native.as_ref().unwrap().target.clone()
        });
        drop(composer);
        let reopened = cx.new(|cx| Composer::new(state.clone(), cx));
        reopened.update(cx, |c, cx| {
            let config = json!({"agent":"codex","model":"gpt-6.1-sol","runtimeMode":"full-access","queueRunSelectionVersion":1});
            c.set_cloud_task(target.clone(), config.clone(), cx);
            // Repeated history refreshes must also preserve the unsent pick.
            c.set_cloud_task(target, config, cx);
            assert_eq!(c.pickers.read(cx).cloud_task_choice().unwrap().model.as_deref(), Some("another-model"));
            assert!(c.pickers.read(cx).cloud_task_selection_changed());
            assert!(c.send_cloud_task("Follow up".into(), true, cx));
            let request = c.cloud.pending_native.as_ref().unwrap();
            assert_eq!(request["action"]["type"], "queue");
            assert_eq!(request["action"]["input"]["runSelection"]["model"], "another-model");
            c.cloud.task = None;
        });
    }

    #[gpui::test]
    fn cloud_annotations_travel_with_messages(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        for queue in [false, true] {
            let (_state, composer, _receive) = cloud_composer(cx);
            composer.update(cx, |c, cx| {
                let note = crate::context_items::chat_annotation(
                    "session",
                    "Quoted answer",
                    "Fix this part",
                );
                c.stage_context(note.clone(), cx);
                assert!(c.send_cloud_task("Please fix it".into(), queue, cx));
                let request = c.cloud.pending_native.as_ref().unwrap();
                let prompt = if queue {
                    assert_eq!(request["action"]["payload"]["kind"], "steer");
                    &request["action"]["payload"]["prompt"]
                } else {
                    &request["action"]["payload"]["request"]["prompt"]
                };
                assert_eq!(
                    prompt,
                    &json!(crate::context_items::with_contexts(
                        "Please fix it",
                        &[note.clone()]
                    ))
                );
                assert!(c.staged_contexts(cx).is_empty());
                c.cloud.task = None;
                c.return_native_send(None, cx);
                assert_eq!(c.input.read(cx).text(), "Please fix it");
                assert_eq!(c.staged_contexts(cx)[0].body, note.body);
            });
        }
    }

    fn annotation(note: &str) -> crate::context_items::ContextItem {
        crate::context_items::chat_annotation("session", "Quoted answer", note)
    }
    fn staged_notes(c: &Composer, cx: &App) -> Vec<String> {
        let contexts = c.staged_contexts(cx);
        contexts.into_iter().map(|context| context.body).collect()
    }

    /// A message sent while an earlier one is on its way goes out later with
    /// its own annotation, and a retry never picks up a newer one.
    #[gpui::test]
    fn annotations_stay_with_their_own_message(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let (state, composer, _receive) = cloud_composer(cx);
        let (first, second, third) = (annotation("one"), annotation("two"), annotation("three"));
        let prompt = |text: &str, note: &crate::context_items::ContextItem| {
            json!(crate::context_items::with_contexts(text, &[note.clone()]))
        };
        composer.update(cx, |c, cx| {
            c.stage_context(first.clone(), cx);
            assert!(c.send_cloud_task("First".into(), false, cx));
            c.stage_context(second.clone(), cx);
            assert!(c.send_cloud_task("Second".into(), false, cx));
            assert!(staged_notes(c, cx).is_empty());
            let later = &c.cloud.outbox.later[0];
            assert_eq!(
                later.request["action"]["payload"]["request"]["prompt"],
                prompt("Second", &second)
            );

            // The first wasn't sent; a newer draft is being written.
            c.cloud.task = None;
            c.keep_unsent_native_send(cx);
            c.stage_context(third.clone(), cx);
            c.input.update(cx, |input, cx| input.set_text("Third", cx));
            c.retry_unsent_cloud_send(cx);
            let request = c.cloud.pending_native.as_ref().unwrap();
            assert_eq!(
                request["action"]["payload"]["request"]["prompt"],
                prompt("First", &first)
            );
            assert_eq!(c.input.read(cx).text(), "Third");
            assert_eq!(staged_notes(c, cx), [third.body.clone()]);

            // Refused outright: its annotation joins the newer draft as a
            // chip, and the notice quotes only what was typed.
            c.cloud.task = None;
            c.return_native_send(None, cx);
            assert_eq!(c.input.read(cx).text(), "Third");
            assert_eq!(
                staged_notes(c, cx),
                [third.body.clone(), first.body.clone()]
            );
            let failure = c.failure.clone().unwrap();
            assert!(failure.contains("“First”"), "{failure}");
            assert!(!failure.contains("<context"), "{failure}");
        });
        state.read_with(cx, |state, _| {
            let echoes = state.pending_echoes();
            assert_eq!(echoes.len(), 1, "only the second is still on its way");
        });
    }

    #[gpui::test]
    fn a_queued_cloud_message_is_in_the_queue_at_once_and_stays_when_not_sent(
        cx: &mut gpui::TestAppContext,
    ) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let (state, composer, receive) = cloud_composer(cx);
        composer.update(cx, |c, cx| {
            c.input
                .update(cx, |input, cx| input.set_text("and also this", cx));
            c.pickers.update(cx, |p, cx| {
                p.change_cloud_task_model_for_test("another-model", cx)
            });
            assert!(c.send_cloud_task("and also this".into(), true, cx));
            let id = c.cloud.pending_native.as_ref().unwrap()["commandId"]
                .as_str()
                .unwrap()
                .to_owned();
            let row = |cx: &App| {
                let state = state.read(cx);
                let texts: Vec<_> = state.queue.iter().map(|r| r.text.clone()).collect();
                (texts, state.optimistic_queued(&id).map(|r| r.state.clone()))
            };
            // Before the server answers: in the queue, out of the draft.
            assert_eq!(c.input.read(cx).text(), "");
            assert_eq!(
                row(cx),
                (
                    vec!["and also this".to_owned()],
                    Some(crate::state::OptimisticState::Sending)
                )
            );
            // Not confirmed: the row stays, marked not sent; the draft is untouched.
            c.cloud.task = None;
            c.keep_unsent_native_send(cx);
            assert!(matches!(
                row(cx).1,
                Some(crate::state::OptimisticState::Failed(_))
            ));
            assert_eq!(row(cx).0, vec!["and also this".to_owned()]);
            assert_eq!(c.input.read(cx).text(), "");
            // Retry sends the same message again and keeps a newer draft.
            c.input
                .update(cx, |input, cx| input.set_text("a newer draft", cx));
            c.retry_unsent_cloud_queued(&id, cx);
            assert_eq!(row(cx).1, Some(crate::state::OptimisticState::Sending));
            assert_eq!(
                c.cloud.pending_native.as_ref().unwrap()["commandId"],
                id.as_str()
            );
            assert_eq!(c.input.read(cx).text(), "a newer draft");
            // Not sent again, then removed: back into an empty draft.
            c.cloud.task = None;
            c.keep_unsent_native_send(cx);
            c.input.update(cx, |input, cx| input.set_text("", cx));
            c.discard_unsent_cloud_queued(&id, cx);
            assert!(state.read(cx).queue.is_empty());
            assert!(c.cloud.pending_native.is_none());
            assert_eq!(c.input.read(cx).text(), "and also this");
        });
        drop(receive);
    }
    #[gpui::test]
    fn an_unconfirmed_cloud_send_stays_in_the_chat_with_retry_and_edit(
        cx: &mut gpui::TestAppContext,
    ) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let (state, composer, receive) = cloud_composer(cx);
        composer.update(cx, |c, cx| {
            c.input.update(cx, |input, cx| input.set_text("Look at this", cx));
            assert!(c.send_cloud_task("Look at this".into(), false, cx));
            let echoed = |cx: &App| {
                state.read(cx).pending_echoes().iter().filter(|entry| matches!(&entry.parts[..], [zuse_model::MessagePart::Text { text, .. }] if text == "Look at this")).count()
            };
            assert_eq!(echoed(cx), 1);
            c.cloud.task = None;
            c.keep_unsent_native_send(cx);
            assert_eq!(echoed(cx), 1, "it keeps its place in the chat");
            assert!(c.cloud_send_unsent());
            assert_eq!(c.input.read(cx).text(), "");
            // Retry: the same message, still shown once.
            c.retry_unsent_cloud_send(cx);
            assert_eq!(echoed(cx), 1);
            assert!(!c.cloud_send_unsent() || c.cloud.task.is_some());
            // Not sent again; Edit takes it back into the draft.
            c.cloud.task = None;
            c.keep_unsent_native_send(cx);
            c.edit_unsent_cloud_send(cx);
            assert_eq!(echoed(cx), 0);
            assert_eq!(c.input.read(cx).text(), "Look at this");
            assert!(c.cloud.pending_native.is_none());
        });
        drop(receive);
    }
    #[gpui::test]
    fn a_sleeping_cloud_task_takes_a_new_access_mode_into_its_next_message(
        cx: &mut gpui::TestAppContext,
    ) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let (send, receive) = tokio::sync::mpsc::channel(1);
        let (_replies, replies) = tokio::sync::mpsc::channel(1);
        let controller =
            crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(send, replies));
        let state = cx.new(|_| {
            let mut state = crate::state::AppState::new();
            state.apply_cloud_account(json!({"user":{"id":"owner"},"orgId":null}));
            // Selected, but the configuration lives on the sleeping computer.
            state.selected_chat = Some("session".into());
            state
        });
        let composer = cx.new(|cx| Composer::new(state.clone(), cx));
        composer.update(cx, |c, cx| {
            assert!(c.state.read(cx).configuration_blocked());
            let target = crate::state::CloudTarget {
                controller: controller.into(),
                subject: "owner".into(),
                organization: None,
                workspace: "task".into(),
                initial_session: "session".into(),
            };
            c.set_cloud_task(
                target,
                json!({"agent":"codex","model":"gpt-6.1-sol","runtimeMode":"auto"}),
                cx,
            );
            c.set_cloud_task_sleeping(true);
            assert!(c.set_cloud_task_permission(SandboxLevel::DangerFullAccess, cx));
            assert_eq!(
                c.pickers.read(cx).cloud_task_choice().unwrap().sandbox,
                SandboxLevel::DangerFullAccess
            );
            assert!(c.send_cloud_task("Go ahead".into(), false, cx));
            // While that message is unconfirmed, access stays as it was sent.
            assert!(c.set_cloud_task_permission(SandboxLevel::WorkspaceWrite, cx));
            assert_eq!(
                c.pickers.read(cx).cloud_task_choice().unwrap().sandbox,
                SandboxLevel::DangerFullAccess
            );
            let request = &c.cloud.pending_native.as_ref().unwrap()["action"]["payload"]["request"];
            assert_eq!(request["sandbox"], json!(SandboxLevel::DangerFullAccess));
            assert_eq!(request["autoApprove"], true);
            c.cloud.task = None;
        });
        drop(receive);
    }
    #[gpui::test]
    fn a_sleeping_cloud_task_can_send_before_its_engine_configuration_loads(
        cx: &mut gpui::TestAppContext,
    ) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let (send, receive) = tokio::sync::mpsc::channel(1);
        let (_replies, replies) = tokio::sync::mpsc::channel(1);
        let controller =
            crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(send, replies));
        let state = cx.new(|_| {
            let mut state = crate::state::AppState::new();
            state.apply_cloud_account(json!({"user":{"id":"owner"},"orgId":null}));
            // The cloud chat is selected, but its configuration lives on the
            // sleeping computer's engine and has not been confirmed.
            state.selected_chat = Some("session".into());
            state
        });
        let composer = cx.new(|cx| Composer::new(state.clone(), cx));
        composer.update(cx, |c, cx| {
            assert!(c.state.read(cx).configuration_blocked());
            let target = crate::state::CloudTarget {
                controller: controller.into(),
                subject: "owner".into(),
                organization: None,
                workspace: "task".into(),
                initial_session: "session".into(),
            };
            c.set_cloud_task(
                target,
                json!({"agent":"codex","model":"gpt-6.1-sol","runtimeMode":"full-access"}),
                cx,
            );
            c.set_cloud_task_sleeping(true);
            assert!(
                !c.send_blocked(cx),
                "the task's own saved settings are enough; Send wakes the computer"
            );
            assert!(c.send_cloud_task("Wake up and continue".into(), false, cx));
            let request = c.cloud.pending_native.as_ref().expect("command built");
            assert_eq!(
                request["action"]["payload"]["request"]["prompt"],
                "Wake up and continue"
            );
            assert_eq!(request["wake"], "explicit-resume");
            c.cloud.task = None;
        });
        drop(receive);
    }
    #[gpui::test]
    fn definitive_create_rejection_restores_draft_but_uncertain_failure_retains_identity(
        cx: &mut gpui::TestAppContext,
    ) {
        let state = cx.new(|_| {
            let mut state = crate::state::AppState::new();
            state.cloud_project = Some(json!({"projectId":"project"}));
            state
        });
        let composer = cx.new(|cx| Composer::new(state, cx));
        composer.update(cx,|composer,cx| {
            let request=json!({"projectId":"project","firstMessage":"Original first message","idempotencyKey":"original-request"});
            composer.cloud.request=Some(request.clone());
            composer.cloud.launch_take=Some(DraftTake::detached("Original first message".into(),vec![StagedAttachment::from_file("notes.txt",b"retained bytes".to_vec())]));
            composer.cloud_create_failure("This staging account has reached its computer limit. Your new message has not been queued.".into(),cx);
            assert!(composer.cloud.request.is_none());
            assert_eq!(composer.input.read(cx).text(),"Original first message");
            assert_eq!(composer.staged().len(),1);
            assert!(composer.failure.as_ref().unwrap().contains("Draft saved · not queued"));
            composer.cloud.request=Some(request);
            composer.cloud_create_failure("The workspace is busy. Wait for its current operation to finish.".into(),cx);
            assert_eq!(composer.cloud.request.as_ref().unwrap()["idempotencyKey"],"original-request");
            assert_eq!(composer.input.read(cx).text(),"Original first message");
        });
    }

    #[gpui::test]
    fn changing_project_never_retries_a_different_projects_retained_request(
        cx: &mut gpui::TestAppContext,
    ) {
        let state = cx.new(|_| {
            let mut state = crate::state::AppState::new();
            state.cloud_project = Some(json!({"projectId":"new-project","accountId":"owner"}));
            state
        });
        let composer = cx.new(|cx| Composer::new(state, cx));
        composer.update(cx,|composer,cx| {
            composer.cloud.request=Some(json!({"projectId":"old-project","firstMessage":"Original retained message","idempotencyKey":"original-request"}));
            composer.input.update(cx,|input,cx|input.set_text("New project message",cx));
            assert!(composer.send_cloud("New project message".into(),cx));
            assert_eq!(composer.cloud.request.as_ref().unwrap()["idempotencyKey"],"original-request");
            assert_eq!(composer.cloud.request.as_ref().unwrap()["projectId"],"old-project");
            assert_eq!(composer.input.read(cx).text(),"New project message");
            assert!(composer.cloud.task.is_none());
            assert!(composer.failure.as_ref().unwrap().contains("another project"));
        });
    }

    #[gpui::test]
    fn cached_cloud_submit_resumes_without_consuming_the_draft(cx: &mut gpui::TestAppContext) {
        let state = cx.new(|_| {
            let mut state = crate::state::AppState::new();
            state.selected_chat = Some("retained-session".into());
            state
        });
        let composer = cx.new(|cx| Composer::new(state, cx));
        let actions = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let captured = actions.clone();
        let _subscription = cx.update(|cx| {
            cx.subscribe(&composer, move |_, event, _| {
                if let ComposerEvent::ResumeCloud { text, send } = event {
                    captured.borrow_mut().push((text.clone(), *send));
                }
            })
        });
        composer.update(cx, |composer, cx| {
            composer.set_cached_cloud(true, cx);
            composer.input.update(cx, |input, cx| {
                input.set_text("Continue the retained conversation", cx)
            });
            composer.on_submit(cx);
            assert_eq!(
                composer.input.read(cx).text(),
                "Continue the retained conversation"
            );
            assert!(composer.failure.is_none());
        });
        assert_eq!(
            &*actions.borrow(),
            &[("Continue the retained conversation".to_owned(), true)]
        );
    }
}
