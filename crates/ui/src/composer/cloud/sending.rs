//! A cloud chat's messages on their way out. Each is in the chat (or the
//! queue) the moment it is sent; this computer's engine keeps it from the
//! hand-over on, across a lost connection and this app closing.
//!
//! ```text
//! send ─▶ shown ─▶ files uploaded ─▶ handed over (saved) ─┬─▶ taken
//!                                                          ├─▶ refused ─▶ back in the draft, with why
//!                                                          └─▶ unconfirmed ─▶ stays, with Retry and Edit
//! ```
//!
//! The engine keeps a refused message until its text is saved in a draft, so
//! nothing here depends on this composer: a message whose chat was closed
//! meanwhile is taken up by the composer that opens it next. An unconfirmed
//! one may be running: Retry sends the same id, and Edit first makes sure the
//! cloud doesn't have it.
//!
//! Messages are handed over in the order they were sent: one written while an
//! earlier one's files upload waits behind it.
use super::*;
use crate::composer::draft_disk;
use crate::composer::tray::{TrayPill, TrayTone, tray_text_action};
use crate::submit::{NotSent, Taken, settled};
use futures::channel::oneshot;
use gpui::{AsyncApp, WeakEntity};
use std::sync::{LazyLock, Mutex, PoisonError};
use zuse_protocol::submit::{FileRef, Outgoing as Held, OutgoingState, Settings, Verb};

/// How long a draft may take to be read or saved before a refused message is
/// left with the engine, for the next time its chat opens.
const DRAFT_WAIT: Duration = Duration::from_secs(60);
const LOOK_AGAIN: Duration = Duration::from_secs(1);

/// Messages some composer returns to a draft if they are refused. The one
/// that sent a message has its files, so others showing the chat leave it be.
static RETURNED_BY: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);
pub(in crate::composer) struct Claim(String);
impl Claim {
    pub(in crate::composer) fn of(id: &str) -> Option<Self> {
        let mut claimed = RETURNED_BY.lock().unwrap_or_else(PoisonError::into_inner);
        claimed.insert(id.to_owned()).then(|| Self(id.to_owned()))
    }
}
impl Drop for Claim {
    fn drop(&mut self) {
        let mut claimed = RETURNED_BY.lock().unwrap_or_else(PoisonError::into_inner);
        claimed.remove(&self.0);
    }
}

/// Messages nobody confirmed in time, by chat and id, oldest first.
#[derive(Default)]
pub(in crate::composer) struct Unconfirmed {
    messages: Vec<(String, String)>,
    /// Retry or Edit on its way.
    acting: bool,
}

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
    unconfirmed: bool,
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
        self.on_the_way
            .iter()
            .any(|message| !message.queued && !message.unconfirmed)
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
            unconfirmed: false,
        });
        let (saved, next) = oneshot::channel::<()>();
        let earlier = self.cloud.sending.last.replace(next);
        let origin = self.origin();
        let claim = Claim::of(&sent.message.id);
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
                let id = sent.message.id.clone();
                let on_saved = move |this: &mut Self, cx: &mut Context<Self>| {
                    drop(saved);
                    let sending = &mut this.cloud.sending.on_the_way;
                    if let Some(message) = sending.iter_mut().find(|m| m.id == id) {
                        message.saved = true;
                        cx.notify();
                    }
                };
                Self::send_out(&this, &route, &sent.message, &mut sent.take, on_saved, cx).await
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
            Self::conclude(&this, &route, sent, result, origin, claim, cx).await;
        })
        .detach();
        cx.notify();
    }

    /// Hand `message` over and see it through. `on_saved` runs once it is safe
    /// from this app quitting. Every message goes out through here.
    pub(in crate::composer) async fn send_out(
        this: &WeakEntity<Self>,
        route: &Route,
        message: &Submission,
        take: &mut DraftTake,
        on_saved: impl FnOnce(&mut Self, &mut Context<Self>),
        cx: &mut AsyncApp,
    ) -> Result<Taken, NotSent> {
        // Without its composer the message is back in the chat's draft.
        this.update(cx, |this, _| {
            this.followed.insert(message.id.clone());
            this.handing_over(take);
        })
        .map_err(|_| "This chat closed before the message was sent.")?;
        let executor = cx.background_executor().clone();
        let outgoing = match route.hand_over(&executor, message).await {
            Ok(outgoing) => outgoing,
            Err(reason) => {
                let alive = this.update(cx, |this, _| this.followed.remove(&message.id));
                if alive.is_err() {
                    cx.update(|cx| draft_disk::left(take, cx));
                }
                return Err(reason.into());
            }
        };
        cx.update(|cx| draft_disk::sent(take, cx));
        *take = std::mem::take(take).settled();
        let _ = this.update(cx, on_saved);
        let chat = &message.conversation.chat_id;
        Self::see_out(this, route, chat, &message.id, outgoing.state, cx).await
    }
    /// Wait for the conversation to take or refuse a message the engine has,
    /// however long that is.
    async fn see_out(
        this: &WeakEntity<Self>,
        route: &Route,
        chat: &str,
        id: &str,
        mut state: OutgoingState,
        cx: &mut AsyncApp,
    ) -> Result<Taken, NotSent> {
        let executor = cx.background_executor().clone();
        loop {
            let unconfirmed = state == OutgoingState::NotSent;
            let _ = this.update(cx, |this, cx| {
                this.mark_unconfirmed(chat, id, unconfirmed, cx)
            });
            if let Some(settled) = settled(&state) {
                if settled.is_ok() {
                    let _ = this.update(cx, |this, _| this.followed.remove(id));
                }
                return settled;
            }
            match route.next(&executor, chat, id, &state).await {
                Some(next) => state = next,
                // Dropped, or its engine is gone; its record will say.
                None => state = Taken::default().into(),
            }
        }
    }
    /// The end of a cloud chat's message.
    async fn conclude(
        this: &WeakEntity<Self>,
        route: &Route,
        sent: Sent,
        result: Result<Taken, NotSent>,
        origin: Origin,
        claim: Option<Claim>,
        cx: &mut AsyncApp,
    ) {
        let id = sent.message.id.clone();
        let _ = this.update(cx, |this, _| {
            if this.profile_epoch == origin.epoch || this.profile_scope == origin.scope {
                this.cloud.sending.forget(&id);
            } else if let Some(parked) = this.profile_drafts.get_mut(&origin.scope) {
                parked.cloud.sending.forget(&id);
            }
        });
        match result {
            Ok(taken) => {
                let _ = this.update(cx, |this, cx| this.settle_sent(sent, taken, origin, cx));
            }
            Err(not_sent) => {
                let chat = sent.message.conversation.chat_id;
                Self::give_back(
                    this, route, &chat, &id, sent.take, not_sent, origin, claim, cx,
                )
                .await;
            }
        }
    }
    /// A message that was not sent leaves the chat and goes back to the draft
    /// it came from. Only then does the engine forget it.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::composer) async fn give_back(
        this: &WeakEntity<Self>,
        route: &Route,
        chat: &str,
        id: &str,
        take: DraftTake,
        not_sent: NotSent,
        origin: Origin,
        claim: Option<Claim>,
        cx: &mut AsyncApp,
    ) {
        let NotSent { reason, kept } = not_sent;
        tracing::warn!(%chat, message_id = %id, error = %reason, "message send failed");
        let executor = cx.background_executor().clone();
        let mut claim = claim.or_else(|| Claim::of(id));
        while claim.is_none() {
            executor.timer(LOOK_AGAIN).await;
            let left = route.left_behind(chat).await;
            if left.is_ok_and(|left| !left.iter().any(|held| held.submission.id == id)) {
                // It is back in a draft, from another window.
                let _ = this.update(cx, |this, cx| {
                    this.followed.remove(id);
                    this.unshow(chat, id, cx);
                });
                return;
            }
            claim = Claim::of(id);
        }
        let scope = origin.scope.clone();
        let started = executor.now();
        // What the disk has of this draft may say it already.
        while this
            .read_with(cx, |this, cx| {
                kept && this.profile_scope == scope && !this.draft_is_read(&origin.key, cx)
            })
            .unwrap_or(false)
            && executor.now().duration_since(started) < DRAFT_WAIT
        {
            executor.timer(LOOK_AGAIN).await;
        }
        let returned = this.update(cx, |this, cx| {
            this.unshow(chat, id, cx);
            this.return_unsent(take, reason, origin, cx);
        });
        if returned.is_ok() && kept {
            Self::drop_returned(this, route, chat, id, &scope, cx).await;
        }
    }
    /// The text of a refused message is back in a draft of `scope`: once that
    /// is on disk, the engine may forget the message.
    pub(in crate::composer) async fn drop_returned(
        this: &WeakEntity<Self>,
        route: &Route,
        chat: &str,
        id: &str,
        scope: &str,
        cx: &mut AsyncApp,
    ) {
        let executor = cx.background_executor().clone();
        let started = executor.now();
        loop {
            let Ok(safe) = this.update(cx, |this, cx| this.drafts_are_safe(scope, cx)) else {
                return;
            };
            if safe.await {
                break;
            }
            if executor.now().duration_since(started) > DRAFT_WAIT {
                tracing::warn!(%chat, message_id = %id, "a returned message's draft wasn't saved; it is kept");
                return;
            }
            executor.timer(LOOK_AGAIN).await;
        }
        if let Err(error) = route.act(chat, id, Verb::Dismiss).await {
            tracing::warn!(%chat, message_id = %id, %error, "a returned message could not be dropped");
        }
        let _ = this.update(cx, |this, _| this.followed.remove(id));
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
    fn unshow(&mut self, session: &str, id: &str, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            state.remove_echo(session, id);
            state.end_pending_send(session, id);
            state.drop_optimistic_queued(session, id);
            cx.notify();
        });
    }
    fn settle_sent(&mut self, sent: Sent, taken: Taken, origin: Origin, cx: &mut Context<Self>) {
        let (session, id) = (
            sent.message.conversation.chat_id.clone(),
            sent.message.id.clone(),
        );
        if self.profile_epoch != origin.epoch {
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
                self.unshow(&session, &id, cx);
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
            if sent.message.intent == Intent::Run && !waiting && self.is_native_cloud() {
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
        bin.drafts.join_text(&origin.key, &text);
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

    /// Messages sent from this device that no conversation took yet, whoever
    /// showed the chat then: they are in it again, and one that was refused
    /// returns to the draft. Looked up each time a chat comes in front.
    pub(in crate::composer) fn adopt_outgoing(&mut self, cx: &mut Context<Self>) {
        let route = self.route(cx).filter(Route::is_cloud);
        let chat = match self.cloud_command_target() {
            Some(target) => target.initial_session,
            None => self.current_key.clone(),
        };
        let conversation = route
            .as_ref()
            .filter(|_| !chat.is_empty())
            .map(|route| route.conversation(&chat));
        if self.adopted == conversation {
            return;
        }
        self.adopted = conversation.clone();
        let Some(route) = route.filter(|_| conversation.is_some()) else {
            return;
        };
        let origin = self.origin();
        cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            loop {
                match route.left_behind(&chat).await {
                    Ok(left) => {
                        for held in left {
                            let _ = this.update(cx, |this, cx| {
                                this.take_up(route.clone(), held, origin.clone(), cx)
                            });
                        }
                        return;
                    }
                    Err(error) => {
                        tracing::warn!(%chat, %error, "unsent messages could not be listed");
                    }
                }
                executor.timer(LOOK_AGAIN).await;
                let wanted = this.read_with(cx, |this, _| this.adopted == conversation);
                if !wanted.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }
    /// See a message through that this composer didn't send, or sent before
    /// its chat was last closed.
    fn take_up(&mut self, route: Route, held: Held, origin: Origin, cx: &mut Context<Self>) {
        let message = held.submission;
        let (id, files) = (message.id.clone(), message.files.clone());
        let sent = Sent {
            take: DraftTake::from_prompt(&message.text, Vec::new(), &id),
            message,
        };
        let shown = |file: &FileRef| match file {
            FileRef::Held(asset) => zuse_engine::cloud::task_commands::asset_ref(asset).ok(),
            FileRef::Path(path) => Some(path.clone()),
        };
        let shown: Vec<String> = files.iter().filter_map(shown).collect();
        if sent.message.intent == Intent::Queue {
            let chat = &sent.message.conversation.chat_id;
            self.show_optimistic_queued(chat, &id, &sent.message.text, shown, cx);
        } else {
            let text =
                zuse_protocol::message_attachments::with_attachments(&sent.message.text, &shown);
            self.push_cloud_echo(&sent.message.conversation.chat_id, &id, &text, cx);
        }
        if !self.followed.insert(id.clone()) {
            return;
        }
        if self.is_native_cloud() {
            self.cloud.sending.on_the_way.push(OnTheWay {
                id: id.clone(),
                queued: sent.message.intent == Intent::Queue,
                saved: true,
                unconfirmed: false,
            });
        }
        cx.spawn(async move |this, cx| {
            let chat = sent.message.conversation.chat_id.clone();
            let mut result = Self::see_out(&this, &route, &chat, &id, held.state, cx).await;
            if let Err(not_sent) = &mut result
                && !files.is_empty()
            {
                let names: Vec<_> = files.iter().map(file_name).collect();
                not_sent.reason += &format!(" Attach {} again to send it.", names.join(", "));
            }
            Self::conclude(&this, &route, sent, result, origin, None, cx).await;
        })
        .detach();
        cx.notify();
    }
    /// The copy an older server gets of a message it can't retry: `prompt`
    /// is shown under `id` already.
    pub(super) async fn follow_copy(
        this: &WeakEntity<Self>,
        route: &Route,
        chat: &str,
        id: &str,
        prompt: &str,
        origin: Origin,
        cx: &mut AsyncApp,
    ) {
        let first = this.update(cx, |this, _| this.followed.insert(id.to_owned()));
        if !first.unwrap_or(false) {
            return;
        }
        let state = OutgoingState::Sending;
        if let Err(not_sent) = Self::see_out(this, route, chat, id, state, cx).await {
            let take = DraftTake::from_prompt(prompt, Vec::new(), id);
            Self::give_back(this, route, chat, id, take, not_sent, origin, None, cx).await;
        }
    }

    fn mark_unconfirmed(
        &mut self,
        chat: &str,
        id: &str,
        unconfirmed: bool,
        cx: &mut Context<Self>,
    ) {
        let listed = &mut self.unconfirmed.messages;
        let had = listed.len();
        listed.retain(|(_, listed)| listed != id);
        if unconfirmed {
            listed.push((chat.to_owned(), id.to_owned()));
            // Nothing works on it as far as anyone knows.
            self.state
                .update(cx, |state, _| state.end_pending_send(chat, id));
        }
        if let Some(message) = self
            .cloud
            .sending
            .on_the_way
            .iter_mut()
            .find(|message| message.id == id)
        {
            message.unconfirmed = unconfirmed;
        }
        if unconfirmed || had != self.unconfirmed.messages.len() {
            cx.notify();
        }
    }
    /// The chat's history lists a message nobody confirmed: it arrived.
    /// Sending it again under its id gets the answer that was lost.
    pub(super) fn confirm_from_history(&mut self, history: &Value, cx: &mut Context<Self>) {
        let rows = || {
            [&history["messages"], &history["commandAdmissions"]]
                .into_iter()
                .filter_map(Value::as_array)
                .flatten()
        };
        let arrived: Vec<_> = self
            .unconfirmed
            .messages
            .iter()
            .filter(|(_, id)| rows().any(|row| row["messageId"] == id.as_str()))
            .cloned()
            .collect();
        let Some(route) = self.route(cx).filter(|_| !arrived.is_empty()) else {
            return;
        };
        for (chat, id) in arrived {
            self.mark_unconfirmed(&chat, &id, false, cx);
            let route = route.clone();
            cx.spawn(async move |_, _| {
                if let Err(error) = route.act(&chat, &id, Verb::Retry).await {
                    tracing::warn!(%chat, message_id = %id, %error, "a message could not be confirmed");
                }
            })
            .detach();
        }
    }
    /// The oldest message of the chat in front that nobody confirmed.
    fn unconfirmed_here(&self) -> Option<(String, String)> {
        let chat = match self.native_cloud_target() {
            Some(target) => target.initial_session.as_str(),
            None => &self.current_key,
        };
        self.unconfirmed
            .messages
            .iter()
            .find(|(of, _)| of == chat)
            .cloned()
    }
    pub(in crate::composer) fn cloud_unconfirmed_row(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<TrayPill> {
        if self.unconfirmed.acting {
            return None;
        }
        self.unconfirmed_here()?;
        let button = |id: &'static str, label: &'static str, verb: Verb| {
            tray_text_action(id, label, None, theme)
                .debug_selector(move || id.into())
                .on_click(
                    cx.listener(move |this, _, _, cx| this.act_on_unconfirmed(verb.clone(), cx)),
                )
        };
        Some(
            TrayPill::new("unconfirmed-message", "Couldn't confirm this message")
                .subtitle("The cloud didn't answer. Retry never sends it twice.")
                .tone(TrayTone::Warning)
                .glyph(crate::icons::ALERT_CIRCLE)
                .action(button("retry-unconfirmed", "Retry", Verb::Retry))
                .action(button("edit-unconfirmed", "Edit", Verb::TakeBack)),
        )
    }
    /// Retry, or take back into the draft, the message the row is about.
    pub(in crate::composer) fn act_on_unconfirmed(&mut self, verb: Verb, cx: &mut Context<Self>) {
        let (Some((chat, id)), Some(route)) = (self.unconfirmed_here(), self.route(cx)) else {
            return;
        };
        if std::mem::replace(&mut self.unconfirmed.acting, true) {
            return;
        }
        self.failure = None;
        cx.spawn(async move |this, cx| {
            let result = route.act(&chat, &id, verb).await;
            let _ = this.update(cx, |this, cx| {
                this.unconfirmed.acting = false;
                // What became of it shows by itself.
                if let Err(error) = result {
                    this.failure = Some(error.to_string().into());
                    this.failure_key = None;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

fn file_name(file: &FileRef) -> String {
    match file {
        FileRef::Held(asset) => asset.original_name.clone(),
        FileRef::Path(path) => path.rsplit('/').next().unwrap_or(path).to_owned(),
    }
}
