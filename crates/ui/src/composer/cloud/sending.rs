//! A cloud chat's messages on their way out. Each is in the chat (or the
//! queue) the moment it is sent; this computer's engine keeps it from the
//! hand-over on, across a lost connection and this app closing.
//!
//! ```text
//! send ─▶ shown ─▶ files uploaded ─▶ handed over (saved) ─▶ taken
//!                       └─────────────── refused, or never confirmed ─▶ back in the draft, with why
//! ```
//!
//! Messages are handed over in the order they were sent: one written while an
//! earlier one's files upload waits behind it.
use super::*;
use crate::submit::Taken;
use futures::channel::oneshot;
use zuse_protocol::submit::Settings;

/// A message as it was sent, with the draft it came from.
#[derive(Clone)]
pub(super) struct Sent {
    pub(super) message: Submission,
    /// Its text and files, handed back to the draft if it is not sent.
    pub(super) take: DraftTake,
}

#[derive(Default)]
pub(in crate::composer) struct State {
    /// Closes once the newest message is saved: the next one goes after it.
    last: Option<oneshot::Receiver<()>>,
    /// Messages no conversation has yet, oldest first.
    on_the_way: Vec<OnTheWay>,
}
struct OnTheWay {
    id: String,
    /// Shown in the queue, whose row says it is being sent.
    queued: bool,
    /// The engine has it: closing the app no longer loses it.
    saved: bool,
}
impl State {
    pub(super) fn has(&self, id: &str) -> bool {
        self.on_the_way.iter().any(|message| message.id == id)
    }
    /// A message only this window has.
    pub(super) fn holds_unsaved(&self) -> bool {
        self.on_the_way.iter().any(|message| !message.saved)
    }
    pub(super) fn sending(&self) -> bool {
        self.on_the_way.iter().any(|message| !message.queued)
    }
    #[cfg(test)]
    pub(super) fn count(&self) -> usize {
        self.on_the_way.len()
    }
    fn forget(&mut self, id: &str) {
        self.on_the_way.retain(|message| message.id != id);
    }
}

/// The drafts a message came from: the profile, and which opening of it.
#[derive(Clone, PartialEq)]
pub(in crate::composer) struct Origin {
    pub(in crate::composer) scope: String,
    epoch: u64,
    key: String,
}

impl Composer {
    /// Send, queue or steer a cloud chat's message, as a chat on this device
    /// does. `false` when this is no cloud chat.
    pub(in crate::composer) fn send_cloud_task(
        &mut self,
        text: String,
        queue: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        self.send_cloud_task_as(text, queue, false, cx)
    }
    pub(in crate::composer) fn send_cloud_task_as(
        &mut self,
        text: String,
        queue: bool,
        steer: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(task) = &self.cloud.native else {
            return false;
        };
        if self.cloud.registering {
            // A shown reason (a failed attempt being retried) stays visible.
            self.failure.get_or_insert_with(|| STILL_OPENING.into());
            cx.notify();
            return true;
        }
        // A refused message back in the draft waits until it fits what its
        // computer takes; the tray on the composer says what to remove.
        if self.cloud_refused_blocks_send() {
            cx.notify();
            return true;
        }
        let changed = self.pickers.read(cx).cloud_task_selection_changed();
        let target = send_plan::Target::CloudChat {
            limit: AttachmentLimit::new(task.attachment_limit),
            queue_keeps_choice: task.queue_selection_version
                == zuse_protocol::cloud_task_commands::QUEUE_RUN_SELECTION_VERSION,
            steers_mid_turn: !changed,
        };
        let outgoing = Outgoing {
            text: &text,
            busy: queue,
            steer: (steer || queue) && !changed,
            files: self.staged().len(),
            file_bytes: self.staged().iter().map(|file| file.bytes().len()).sum(),
            captures: self.staged_appshots().len(),
        };
        let kind = match send_plan::plan(&target, &outgoing) {
            Ok(kind) => kind,
            Err(refusal) => {
                self.refuse(refusal, cx);
                return true;
            }
        };
        let target = task.target.clone();
        let settings = self.cloud_task_settings(cx);
        // A steer goes into a turn that already has its settings.
        if kind != SendKind::Steer
            && let Err(refusal) = settings
        {
            self.refuse(refusal, cx);
            return true;
        }
        // What the agent reads; the take keeps the user's own words and the
        // staged context apart, so a returned message restages both.
        let prompt = crate::context_items::with_contexts(&text, &self.staged_contexts(cx));
        let take = self.take_cloud_draft(text, &target, cx);
        let message = Submission {
            id: uuid::Uuid::new_v4().to_string(),
            conversation: Route::Cloud(target.clone()).conversation(&target.initial_session),
            text: prompt,
            files: Vec::new(),
            settings: settings.ok(),
            intent: match kind {
                SendKind::Steer => Intent::JoinTurn,
                SendKind::Queue => Intent::Queue,
                SendKind::Run => Intent::Run,
            },
            place: Place::default(),
        };
        self.clear_sent_text(cx);
        self.deliver(Sent { message, take }, cx);
        true
    }
    /// The settings the picker shows for this chat.
    fn cloud_task_settings(&self, cx: &App) -> Result<Settings, Refusal> {
        let pickers = self.pickers.read(cx);
        let choice = pickers
            .cloud_task_choice()
            .ok_or(Refusal::CloudChoiceLoading)?;
        if choice.harness.is_none() || choice.model.is_none() {
            return Err(Refusal::CloudChoiceIncomplete);
        }
        Ok(Settings {
            payer: pickers.cloud_task_payer(),
            ..choice.settings(false)
        })
    }

    pub(in crate::composer) fn origin(&self) -> Origin {
        Origin {
            scope: self.profile_scope.clone(),
            epoch: self.profile_epoch,
            key: self.current_key.clone(),
        }
    }
    /// Show a message where it belongs and see it out.
    pub(super) fn deliver(&mut self, mut sent: Sent, cx: &mut Context<Self>) {
        let Some(target) = self.cloud_command_target() else {
            return;
        };
        self.show_sent(&sent, cx);
        self.failure = None;
        self.cloud.sending.on_the_way.push(OnTheWay {
            id: sent.message.id.clone(),
            queued: sent.message.intent == Intent::Queue,
            saved: false,
        });
        let (saved, next) = oneshot::channel::<()>();
        let earlier = self.cloud.sending.last.replace(next);
        let origin = self.origin();
        cx.spawn(async move |this, cx| {
            if let Some(earlier) = earlier {
                let _ = earlier.await;
            }
            let route = Route::Cloud(target.clone());
            let staged = sent.take.files().to_vec();
            let result = async {
                if sent.message.files.len() != staged.len() {
                    let files = send_upload::deliver(
                        &this,
                        cx,
                        &target,
                        &sent.message.id,
                        &staged,
                        origin.epoch,
                        &origin.key,
                    )
                    .await;
                    let _ = this.update(cx, |this, cx| {
                        this.finish_send_upload();
                        cx.notify();
                    });
                    sent.message.files = files.map_err(|failed| match failed {
                        send_upload::Failed::Gone => {
                            "This chat closed before its files uploaded.".to_owned()
                        }
                        send_upload::Failed::Unavailable(failure) => failure.to_string(),
                        send_upload::Failed::Unreadable(error) => {
                            tracing::warn!(%error, "a stored file could not be read back");
                            "Its files couldn't be saved. Attach them again.".to_owned()
                        }
                    })?;
                }
                let executor = cx.background_executor().clone();
                let outgoing = route.hand_over(&executor, &sent.message).await?;
                drop(saved);
                sent.take = std::mem::take(&mut sent.take).settled();
                let _ = this.update(cx, |this, cx| {
                    this.sent_draft_is_safe(&origin.scope, cx);
                    let sending = &mut this.cloud.sending.on_the_way;
                    if let Some(message) = sending.iter_mut().find(|m| m.id == sent.message.id) {
                        message.saved = true;
                        cx.notify();
                    }
                });
                route.taken(&executor, outgoing).await
            }
            .await;
            if result.is_ok() {
                // Only a message its conversation took moves the chat's
                // default computer to the one it was sent from.
                let executor = cx.background_executor().clone();
                let (chat, id) = (target.initial_session.clone(), sent.message.id.clone());
                let target = target.clone();
                cx.spawn(async move |_| {
                    super::computers::claim_primary(target, chat, Some(id), executor).await
                })
                .detach();
            }
            let _ = this.update(cx, |this, cx| this.settle_sent(sent, result, origin, cx));
        })
        .detach();
        cx.notify();
    }

    /// A sent or steered message joins the chat, a queued one the queue (the
    /// server's row replaces it, same id).
    fn show_sent(&mut self, sent: &Sent, cx: &mut Context<Self>) {
        let (id, text) = (&sent.message.id, sent.take.prompt());
        let session = &sent.message.conversation.chat_id;
        if sent.message.intent == Intent::Queue {
            let files = sent
                .take
                .files()
                .iter()
                .map(|file| format!("pending/{}/{}", file.id, file.name))
                .collect();
            self.show_optimistic_queued(session, id, &text, files, cx);
        } else {
            self.push_cloud_echo(session, id, &text, cx);
        }
    }
    fn unshow_sent(&mut self, sent: &Sent, cx: &mut Context<Self>) {
        let (session, id) = (&sent.message.conversation.chat_id, &sent.message.id);
        self.state.update(cx, |state, cx| {
            state.remove_echo(session, id);
            state.drop_optimistic_queued(session, id);
            cx.notify();
        });
    }
    fn settle_sent(
        &mut self,
        sent: Sent,
        result: Result<Taken, String>,
        origin: Origin,
        cx: &mut Context<Self>,
    ) {
        let (session, id) = (
            sent.message.conversation.chat_id.clone(),
            sent.message.id.clone(),
        );
        let front = self.profile_epoch == origin.epoch;
        if front || self.profile_scope == origin.scope {
            self.cloud.sending.forget(&id);
        } else if let Some(parked) = self.profile_drafts.get_mut(&origin.scope) {
            parked.cloud.sending.forget(&id);
        }
        let taken = match result {
            Ok(taken) => taken,
            Err(reason) => {
                tracing::warn!(chat = %session, message_id = %id, error = %reason, "message send failed");
                self.unshow_sent(&sent, cx);
                self.return_unsent(sent.take, reason, origin, cx);
                return;
            }
        };
        if !front {
            return;
        }
        let waiting = taken
            .waiting_for
            .as_deref()
            .and_then(waiting::waiting)
            .is_some();
        let queued = sent.message.intent == Intent::Queue || taken.queue_id.is_some();
        if queued {
            if sent.message.intent != Intent::Queue {
                // The running turn didn't take it: it waits for the turn.
                self.unshow_sent(&sent, cx);
                self.show_optimistic_queued(&session, &id, &sent.take.prompt(), Vec::new(), cx);
            }
            // Saved: the row stays until the server's queue lists it.
            let revision = taken.revision.unwrap_or(1);
            self.state.update(cx, |state, cx| {
                state.remember_queued_revision(&session, &id, revision);
                state.set_optimistic_queued(
                    &session,
                    &id,
                    crate::state::OptimisticState::Saved(chrono::Utc::now().timestamp_millis()),
                );
                cx.notify();
            });
        } else {
            cx.emit(ComposerEvent::Sent {
                chat_id: session,
                message_id: id.clone(),
            });
            if sent.message.intent == Intent::Run && !waiting {
                self.cloud.admitted_native = Some(id);
                cx.emit(ComposerEvent::CloudForegroundAdmitted);
            }
        }
        if waiting {
            // The computer may be replaced meanwhile, with its files.
            self.keep_waiting_files_on_server(&sent, &taken, cx);
        }
        // Kept until the computer takes them, in case they go missing there.
        self.keep_cloud_files(sent);
        cx.emit(ComposerEvent::CloudLaunchChanged);
        cx.notify();
    }
    /// A message that was not sent goes back to the draft it came from.
    pub(in crate::composer) fn return_unsent(
        &mut self,
        take: DraftTake,
        reason: String,
        origin: Origin,
        cx: &mut Context<Self>,
    ) {
        if self.profile_scope == origin.scope {
            let reason = (self.profile_epoch == origin.epoch).then(|| reason.into());
            self.return_draft(take, &origin.key, &[], reason, cx);
            return;
        }
        let bin = self.profile_drafts.entry(origin.scope.clone()).or_default();
        let text = bin.drafts.hand_back(take, &origin.key, &[]);
        if bin.drafts.text(&origin.key).is_empty() {
            bin.drafts.save_text(&origin.key, text);
        }
        self.save_profile_drafts(&origin.scope, cx);
    }

    /// Send a message again under a new identity with its files uploaded
    /// again; it keeps its place in the chat. Returns its new id.
    pub(super) fn send_cloud_message_again(
        &mut self,
        mut sent: Sent,
        cx: &mut Context<Self>,
    ) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        let old = std::mem::replace(&mut sent.message.id, id.clone());
        sent.message.files.clear();
        let session = &sent.message.conversation.chat_id;
        self.state.update(cx, |state, cx| {
            if state.rekey_echo(session, &old, &id) {
                cx.notify();
            }
        });
        self.deliver(sent, cx);
        id
    }

    /// Messages this device sent before the app last closed that no
    /// conversation took yet: they show again, and one that can't be sent
    /// returns to the draft. Once per chat.
    pub(in crate::composer) fn adopt_outgoing(&mut self, cx: &mut Context<Self>) {
        let Some(route) = self.route(cx).filter(Route::is_cloud) else {
            return;
        };
        let chat = match self.cloud_command_target() {
            Some(target) => target.initial_session,
            None => self.current_key.clone(),
        };
        if chat.is_empty() || !self.adopted.insert(route.conversation(&chat)) {
            return;
        }
        let origin = self.origin();
        cx.spawn(async move |this, cx| {
            for outgoing in route.left_behind(&chat).await {
                let (route, origin, chat) = (route.clone(), origin.clone(), chat.clone());
                let _ = this.update(cx, |this, cx| {
                    let message = &outgoing.submission;
                    let id = message.id.clone();
                    let text = message.text.clone();
                    this.push_cloud_echo(&chat, &id, &text, cx);
                    cx.spawn(async move |this, cx| {
                        let executor = cx.background_executor().clone();
                        let Err(reason) = route.taken(&executor, outgoing).await else {
                            return;
                        };
                        let _ = this.update(cx, |this, cx| {
                            this.state
                                .update(cx, |state, _| state.remove_echo(&chat, &id));
                            let take = DraftTake::from_prompt(&text, Vec::new(), &id);
                            this.return_unsent(take, reason, origin, cx);
                        });
                    })
                    .detach();
                });
            }
        })
        .detach();
    }
}
