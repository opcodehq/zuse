//! A cloud chat's messages on their way out, and what became of them.
//!
//! ```text
//! send ─▶ shown ─▶ handed to this computer's engine (saved, with its files)
//!                      │  the engine uploads, sends and keeps at it
//!                      ▼
//! what the engine says of the chat (one read, for whoever shows it)
//!   ├─ a row still sending ─▶ shown, for as long as it takes; never a draft
//!   ├─ a row refused or cancelled ─▶ its text and files back in the draft,
//!   │                               saved, then acknowledged: the row goes
//!   └─ the server's records ─▶ a message that ended badly: Retry, Dismiss
//! ```
//!
//! Nothing here depends on the composer that sent a message: one that opens
//! the chat later reads the same rows and records. A message leaves the chat
//! for the draft in one place only ([`Composer::take_back`]).
use super::*;
use crate::composer::draft_disk;
use crate::composer::tray::{TrayPill, TrayTone, tray_text_action};
use crate::state::{FailedNote, MessageNote};
use crate::submit::{Message, Settings, Taken, refusal_text};
use crate::transcript::{Transcript, TranscriptEvent};
use crate::turn_activity::cloud::held_needs_notice;
use gpui::{AsyncApp, WeakEntity};
use std::sync::{LazyLock, Mutex, PoisonError};
use zuse_protocol::failure_class::{FailureClass, Wording};
use zuse_protocol::messages::{Act, MessageRecord, MessageState, Verb, held};
use zuse_protocol::methods::outbox::{Conversation, LocalFile, Row, RowState, Watched};

/// How long a draft may take to be read from disk before a message that
/// came back joins what is there.
const DRAFT_WAIT: Duration = Duration::from_secs(60);
const LOOK_AGAIN: Duration = Duration::from_secs(1);

/// Messages on their way back into a draft, in any window: one composer
/// does it (`false`). `true`: a draft has the text and the engine did not
/// hear so; whoever sees the row next only tells it, so nothing puts the
/// text there twice.
static RETURNING: LazyLock<Mutex<HashMap<String, bool>>> = LazyLock::new(Mutex::default);
fn returning() -> std::sync::MutexGuard<'static, HashMap<String, bool>> {
    RETURNING.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
pub(in crate::composer) struct State {
    /// Messages only this window has: the engine has not saved them yet.
    /// Each with whether it was queued.
    handing: Vec<(String, bool)>,
    /// The conversation being read, and the read.
    watch: Option<(Conversation, Task<()>)>,
    /// What the engine said last: this device's rows and the server's records.
    rows: Vec<Row>,
    records: Vec<MessageRecord>,
    /// The read says the conversation's queue is paused.
    paused: bool,
    /// The server refused the read: the chat is not there for this account.
    refusal: Option<zuse_protocol::messages::Refusal>,
    /// Refused or cancelled rows another window is returning to its draft.
    elsewhere: HashSet<String>,
    /// The message whose Retry or Dismiss is on its way.
    acting: Option<String>,
    /// Notices retried or dismissed here, by message and attempt: an older
    /// read can't bring them back, and the next failure of the message is
    /// news. With whether it was retried.
    settled: HashMap<(String, u32), bool>,
}
impl State {
    /// A message only this window has.
    pub(super) fn holds_unsaved(&self) -> bool {
        !self.handing.is_empty()
    }
    pub(super) fn sending(&self) -> bool {
        self.handing.iter().any(|(_, queued)| !queued)
            || self
                .rows
                .iter()
                .any(|row| row.state == RowState::Sending && row.submit.intent != Intent::Queue)
            || self.acting.is_some()
    }
    pub(super) fn records(&self) -> &[MessageRecord] {
        &self.records
    }
    pub(super) fn paused(&self) -> bool {
        self.paused
    }
    #[cfg(test)]
    pub(in crate::composer) fn set_records(&mut self, records: Vec<MessageRecord>) {
        self.records = records;
    }
    #[cfg(test)]
    pub(super) fn count(&self) -> usize {
        self.handing.len() + self.rows.len()
    }
}

/// The drafts a message came from: the profile, and which opening of it.
#[derive(Clone, PartialEq)]
pub(in crate::composer) struct Origin {
    pub(in crate::composer) scope: String,
    epoch: u64,
    key: String,
}

/// The files of a message as files on this device, for the engine to copy:
/// each as a cloud computer gets it (images scaled down). `ahead` has those
/// that started uploading when they were attached, by file id.
fn written(
    id: &str,
    files: Vec<StagedAttachment>,
    ahead: &HashMap<String, LocalFile>,
) -> std::io::Result<Vec<LocalFile>> {
    let folder = std::env::temp_dir().join("zuse-outgoing").join(id);
    let written = files
        .into_iter()
        .enumerate()
        .map(|(index, file)| match ahead.get(&file.id) {
            Some(uploading) => Ok(uploading.clone()),
            None => super::ahead::write_shrunk(&folder, index, file),
        });
    written.collect()
}
/// A file the engine kept of a message that came back. `Err`: its name.
fn restaged(file: &LocalFile) -> Result<StagedAttachment, String> {
    let path = std::path::Path::new(&file.path);
    let mut staged = crate::attachments::stage_file_verbatim(path).or_else(|_| {
        std::fs::read(path)
            .map(|bytes| StagedAttachment::from_file(&file.name, bytes))
            .map_err(|_| file.name.clone())
    })?;
    staged.name = file.name.clone();
    // The engine's copy goes with the row: the draft keeps its own.
    staged.source = None;
    Ok(staged)
}

/// What a notice says of a message held for `reason`: what holds it, and
/// what happens next. The reasons that clear by themselves have none
/// ([`held_needs_notice`]). A reason this app does not know reads as itself:
/// the record carries the word and no sentence.
fn held_wording(reason: &str) -> (String, &'static str) {
    let (title, next) = match reason {
        held::COMPUTER_NEEDS_ATTENTION => (
            "The computer needs attention",
            "Your message runs once the computer starts again.",
        ),
        held::PLAN_OR_CREDITS_NEEDED => (
            "A plan or credits are needed",
            "Your message runs once the workspace can run again.",
        ),
        held::SENDER_ACCESS_CHANGED => (
            "Your access changed",
            "This message can't run with the access you have now.",
        ),
        _ => {
            let listed = zuse_message_trace::code::lookup(reason);
            let title = listed.map_or_else(
                || format!("Your message is waiting: {reason}"),
                |listed| listed.text.trim_end_matches('.').to_owned(),
            );
            return (title, "Your message runs once that is cleared.");
        }
    };
    (title.to_owned(), next)
}

impl Composer {
    /// Send, queue or steer a cloud chat's message, as a chat on this device
    /// does. Whether it went out; `None` when this is no cloud chat.
    #[cfg(test)]
    pub(in crate::composer) fn send_cloud_task(
        &mut self,
        text: String,
        queue: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        self.send_cloud_task_as(text, queue, false, cx) == Some(true)
    }
    pub(in crate::composer) fn send_cloud_task_as(
        &mut self,
        text: String,
        queue: bool,
        steer: bool,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        self.send_cloud_message(text, queue, steer, false, cx)
    }
    /// Send `text` alone (a reply from a form in the chat). It was never the
    /// draft: the draft, its files and its copy on disk stay as they are.
    pub(in crate::composer) fn send_cloud_reply(
        &mut self,
        text: String,
        queue: bool,
        steer: bool,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        self.send_cloud_message(text, queue, steer, true, cx)
    }
    fn send_cloud_message(
        &mut self,
        text: String,
        queue: bool,
        steer: bool,
        alone: bool,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        let task = self.cloud.native.as_ref()?;
        if self.cloud.registering {
            // A shown reason (a failed attempt being retried) stays visible.
            self.failure.get_or_insert_with(|| STILL_OPENING.into());
            cx.notify();
            return Some(false);
        }
        let target = send_plan::Target::CloudChat {
            limit: AttachmentLimit::new(task.attachment_limit),
            queue_keeps_choice: true,
        };
        let outgoing = Outgoing {
            text: &text,
            busy: queue,
            // A steer joins the running turn whatever settings it carries:
            // they are the conversation's from the next turn.
            steer,
            files: if alone { 0 } else { self.staged().len() },
            file_bytes: if alone {
                0
            } else {
                self.staged().iter().map(|file| file.bytes().len()).sum()
            },
            captures: if alone {
                0
            } else {
                self.staged_appshots().len()
            },
        };
        let kind = match send_plan::plan(&target, &outgoing) {
            Ok(kind) => kind,
            Err(refusal) => {
                self.refuse(refusal, cx);
                return Some(false);
            }
        };
        let target = task.target.clone();
        let settings = self.cloud_task_settings(cx);
        // A steer goes into a turn that already has its settings.
        if kind != SendKind::Steer
            && let Err(refusal) = settings
        {
            self.refuse(refusal, cx);
            return Some(false);
        }
        // What the agent reads; the take keeps the user's own words and the
        // staged context apart, so a returned message restages both.
        // Uploads that began when its files were attached are the message's.
        let ahead = match alone {
            true => Vec::new(),
            false => self.take_ahead(&target, &self.staged().to_vec()),
        };
        let (prompt, take) = if alone {
            (text.clone(), DraftTake::detached(text, Vec::new()))
        } else {
            let prompt = crate::context_items::with_contexts(&text, &self.staged_contexts(cx));
            let mut take = self.take_draft(text, false, cx);
            take.unfold(&uuid::Uuid::new_v4().to_string());
            (prompt, take)
        };
        let message = Message {
            id: uuid::Uuid::new_v4().to_string(),
            chat: target.initial_session.clone(),
            text: prompt,
            files: Vec::new(),
            local: Vec::new(),
            settings: settings.ok(),
            intent: intent_of(kind),
            place: Place::default(),
        };
        if !alone {
            self.input.update(cx, |input, cx| input.set_text("", cx));
        }
        let shown = with_pictures(&take.prompt(), take.files(), intent_of(kind));
        self.deliver(Route::Cloud(target), message, take, shown, ahead, cx);
        Some(true)
    }
    /// The settings the picker shows for this chat: the server's, with what
    /// this person picked since. The message carries them.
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

    /// Send `text` to a cloud computer that is not connected (asleep,
    /// waking, starting, reconnecting), with what is staged on the draft as
    /// any send takes it: it reads as sent, the way a local chat's does, this
    /// computer's engine uploads its files and the server wakes the computer
    /// for it. `alone`: `text` is a reply from a form in the chat, and the
    /// draft stays as it is. Whether it went out; `None` when this is no such
    /// computer or chat, or there is nothing to send.
    pub(in crate::composer) fn send_while_away(
        &mut self,
        text: String,
        steer: bool,
        alone: bool,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        let state = self.state.read(cx);
        if !(state.cloud_computer_coming_up() || state.cloud_wake_failed()) {
            return None;
        }
        let (Some(chat), Some(target)) = (state.selected_chat.clone(), state.cloud_target(cx))
        else {
            return None;
        };
        let staged = match alone {
            true => Vec::new(),
            false => self.staged().to_vec(),
        };
        let notes = if alone { 0 } else { self.staged_note_count(cx) };
        let captures = if alone {
            0
        } else {
            self.staged_appshots().len()
        };
        if chat != self.current_key
            || (text.trim().is_empty() && staged.is_empty() && notes == 0 && captures == 0)
        {
            return None;
        }
        // What one message to a cloud conversation carries, as a cloud chat
        // checks it: a refusal says why, and the draft stays.
        let outgoing = Outgoing {
            text: &text,
            // An earlier message may still be waking it.
            busy: self.run_live(cx),
            steer,
            files: staged.len(),
            file_bytes: staged.iter().map(|file| file.bytes().len()).sum(),
            captures,
        };
        let carries = send_plan::Target::CloudChat {
            limit: AttachmentLimit::new(zuse_protocol::cloud_assets::MAX_ASSETS),
            queue_keeps_choice: true,
        };
        let intent = match send_plan::plan(&carries, &outgoing) {
            Ok(kind) => intent_of(kind),
            Err(refusal) => {
                self.refuse(refusal, cx);
                return Some(false);
            }
        };
        // The chat's own settings are read from its computer: until they are
        // known here the message carries none, and the chat's apply.
        let state = self.state.read(cx);
        let route = Route::Cloud(target.clone());
        let settings = state
            .selected_chat_row()
            .map(|_| route.settings(self.pickers.read(cx).resolved(cx), cx));
        let id = uuid::Uuid::new_v4().to_string();
        let ahead = self.take_ahead(&target, &staged);
        let (prompt, take) = if alone {
            (text.clone(), DraftTake::detached(text, Vec::new()))
        } else {
            let take = self.take_draft(text, true, cx);
            // What the Intern reads, folded as a send to a computer that is
            // up folds it. Its files travel beside the text.
            let attached: Vec<u32> = staged.iter().filter_map(|file| file.mention).collect();
            let prompt = zuse_protocol::attachment_mentions::demote_unattached_mentions(
                take.text(),
                &attached,
            );
            let prompt = crate::comments::with_comments(&prompt, &take.comments);
            let prompt = crate::context_items::with_contexts(&prompt, &take.contexts);
            self.input.update(cx, |input, cx| input.set_text("", cx));
            (prompt, take)
        };
        let shown = with_pictures(&prompt, &staged, intent);
        if intent != Intent::Queue {
            self.state.update(cx, |state, _| {
                state.begin_pending_send(&chat, &id, chrono::Utc::now())
            });
        }
        let message = Message {
            id,
            chat,
            text: prompt,
            files: Vec::new(),
            local: Vec::new(),
            settings,
            intent,
            place: Place::default(),
        };
        // The server wakes it for the message; this opens the live view.
        crate::state::AppState::wake_computer(self.state.clone(), cx);
        self.deliver(route, message, take, shown, ahead, cx);
        Some(true)
    }

    pub(in crate::composer) fn origin(&self) -> Origin {
        Origin {
            scope: self.profile_scope.clone(),
            epoch: self.profile_epoch,
            key: self.current_key.clone(),
        }
    }

    /// Show `message` where it belongs (as `shown`) and hand it to this
    /// computer's engine, after the messages sent before it. Its files are
    /// the draft's.
    fn deliver(
        &mut self,
        route: Route,
        mut message: Message,
        take: DraftTake,
        shown: String,
        ahead: Vec<(String, LocalFile, super::ahead::Ahead)>,
        cx: &mut Context<Self>,
    ) {
        if let Some(named) = message.selection().filter(|_| route.is_cloud()) {
            crate::cloud_settings::carries(&message.id, named, cx);
        }
        let queued = message.intent == Intent::Queue;
        let files = take.files().iter();
        let files = files.map(|file| format!("pending/{}/{}", file.id, file.name));
        let files = queued.then(|| files.collect());
        crate::attachments::keep_sent(&message.id, take.files());
        self.show(&message.chat, &message.id, &shown, files, cx);
        self.failure = None;
        self.cloud
            .sending
            .handing
            .push((message.id.clone(), queued));
        self.note_messages(cx);
        let line = route.line_up(&message.chat, &message.id, cx);
        self.handing_over(&take);
        let origin = self.origin();
        self.watch_outbox(cx);
        if !queued {
            cx.emit(ComposerEvent::Sent {
                chat_id: message.chat.clone(),
                message_id: message.id.clone(),
            });
        }
        cx.spawn(async move |this, cx| {
            let mut line = line;
            if let Some(line) = &mut line {
                line.turn().await;
            }
            let mut take = take;
            let staged = take.files().to_vec();
            let id = message.id.clone();
            let uploading: HashMap<String, LocalFile> = ahead
                .iter()
                .map(|(file, local, _)| (file.clone(), local.clone()))
                .collect();
            let files = cx
                .background_executor()
                .spawn(async move { written(&id, staged, &uploading) })
                .await;
            let result = match files {
                Ok(files) => {
                    message.local = files;
                    Self::send_out(&this, &route, &message, &mut take, cx).await
                }
                Err(error) => {
                    tracing::warn!(message = %message.id, %error, "a message's files could not be written");
                    Err("Its files couldn't be read. Attach them again.".to_owned())
                }
            };
            // The engine has its own copies now, or the draft has them back.
            drop(ahead);
            let folder = std::env::temp_dir().join("zuse-outgoing").join(&message.id);
            cx.background_executor()
                .spawn(async move { std::fs::remove_dir_all(folder) })
                .detach();
            if let Some(line) = line.as_mut().filter(|_| result.is_ok()) {
                line.handed();
            }
            drop(line);
            if result.is_err() && this.upgrade().is_none() {
                cx.update(|cx| draft_disk::left(&take, cx));
            }
            let _ = this.update(cx, |this, cx| {
                let sending = if this.profile_epoch == origin.epoch
                    || this.profile_scope == origin.scope
                {
                    Some(&mut this.cloud.sending)
                } else {
                    let parked = this.profile_drafts.get_mut(&origin.scope);
                    parked.map(|parked| &mut parked.cloud.sending)
                };
                if let Some(sending) = sending {
                    sending.handing.retain(|(id, _)| *id != message.id);
                }
                this.note_messages(cx);
                match result {
                    Ok(_) => this.saved(&route, &message, cx),
                    // It never left this window: the draft has it again.
                    Err(reason) => {
                        tracing::warn!(chat = %message.chat, message = %message.id, error = %reason, "a message was not saved for sending");
                        this.unshow(&message.chat, &message.id, cx);
                        this.return_unsent(take, format!("Send failed: {reason}"), origin, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    /// The engine has `message`: it is sent however long that takes.
    fn saved(&mut self, route: &Route, message: &Message, cx: &mut Context<Self>) {
        if let Route::Cloud(target) = route {
            // Only a message this device holds moves the chat's default
            // computer to the one it was sent from.
            let executor = cx.background_executor().clone();
            let (target, chat, id) = (target.clone(), message.chat.clone(), message.id.clone());
            cx.spawn(async move |_, _| {
                super::computers::claim_primary(target, chat, Some(id), executor).await
            })
            .detach();
        }
        if message.intent == Intent::Run && self.is_native_cloud() {
            // It will run: the chat opens its live view for the reply. The
            // server wakes the computer for the message, not this.
            self.cloud.admitted_native = Some(message.id.clone());
            cx.emit(ComposerEvent::CloudForegroundAdmitted);
        }
        cx.emit(ComposerEvent::CloudLaunchChanged);
    }

    /// Hand `message` over. Once this returns `Ok` it is safe from this app
    /// quitting, and its draft is off the disk. Every message goes out
    /// through here.
    pub(in crate::composer) async fn send_out(
        this: &WeakEntity<Self>,
        route: &Route,
        message: &Message,
        take: &mut DraftTake,
        cx: &mut AsyncApp,
    ) -> Result<Taken, String> {
        // To an engine, a message without its composer is back in the chat's
        // draft. A cloud one goes on from the moment it was sent.
        if !route.is_cloud() {
            this.update(cx, |this, _| this.handing_over(take))
                .map_err(|_| "This chat closed before the message was sent.")?;
        }
        let executor = cx.background_executor().clone();
        // A cloud message whose draft is on disk: that draft becomes the
        // message in one write, so the two never both exist.
        let folder = draft_disk::folder_of(take);
        let handed = match (route, route.outbox_send(message), &folder) {
            (Route::Cloud(target), Some(send), Some(folder)) => {
                let written = cx
                    .update(|cx| draft_disk::becomes_message(folder, send, cx))
                    .await;
                match written {
                    Ok(send) => crate::submit::hand_to_outbox(&target.controller, &executor, &send)
                        .await
                        .map(|()| Taken::default()),
                    Err(error) => {
                        tracing::error!(message_id = %message.id, %error, "a message could not be written before sending");
                        Err(zuse_protocol::methods::outbox::unsaved(&error))
                    }
                }
            }
            _ => route.send(&executor, message).await,
        };
        match handed {
            Ok(taken) => {
                cx.update(|cx| draft_disk::sent(take, cx));
                *take = std::mem::take(take).settled();
                Ok(taken)
            }
            Err(reason) => {
                if let Some(folder) = folder.filter(|_| route.is_cloud()) {
                    cx.update(|cx| draft_disk::stays_draft(folder, cx)).await;
                }
                Err(reason)
            }
        }
    }

    /// A sent or steered message joins the chat, a queued one the queue (the
    /// server's row replaces it, same id).
    fn show(
        &mut self,
        chat: &str,
        id: &str,
        text: &str,
        queued: Option<Vec<String>>,
        cx: &mut Context<Self>,
    ) {
        if let Some(files) = queued {
            self.show_optimistic_queued(chat, id, text, files, cx);
        } else {
            self.push_cloud_echo(chat, id, text, cx);
        }
    }
    fn unshow(&mut self, chat: &str, id: &str, cx: &mut Context<Self>) {
        self.over(chat, id, cx);
        self.state.update(cx, |state, cx| {
            state.remove_echo(chat, id);
            state.drop_optimistic_queued(chat, id);
            cx.notify();
        });
    }
    /// The message `id` will have no turn: it was taken back, or its record
    /// says it ended early. Nothing shows as working for it from here on, in
    /// the chat, on its tab or in the sidebar.
    fn over(&mut self, chat: &str, id: &str, cx: &mut Context<Self>) {
        if self.cloud.admitted_native.as_deref() == Some(id) {
            self.cloud.admitted_native = None;
        }
        self.state.update(cx, |state, cx| {
            if state.end_pending_send(chat, id) {
                cx.notify();
            }
        });
    }
    /// A message that was never handed over goes back to the draft it came
    /// from.
    fn return_unsent(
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

    /// Read what this computer's engine says of the chat in front: the
    /// messages this device still holds for it and the server's records.
    /// Looked up each time a chat comes in front.
    pub(in crate::composer) fn watch_outbox(&mut self, cx: &mut Context<Self>) {
        let route = self.route(cx).filter(Route::is_cloud);
        let chat = match self.cloud_command_target() {
            Some(target) => target.initial_session,
            None => self.current_key.clone(),
        };
        let conversation = route
            .as_ref()
            .filter(|_| !chat.is_empty())
            .and_then(|route| route.conversation(&chat));
        let sending = &mut self.cloud.sending;
        if sending.watch.as_ref().map(|(of, _)| of) == conversation.as_ref() {
            // The chat may only now be the one selected.
            self.show_waiting(&chat, cx);
            return;
        }
        sending.watch = None;
        sending.rows.clear();
        sending.records.clear();
        sending.paused = false;
        sending.refusal = None;
        sending.elsewhere.clear();
        let (Some(route), Some(conversation)) = (route, conversation) else {
            cx.notify();
            return;
        };
        let of = conversation.clone();
        let task = cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            // The stream ends when the engine is replaced; the next one has
            // the same messages.
            loop {
                match route.watch(&chat).await {
                    Ok(mut said) => {
                        while let Some(said) = said.recv().await {
                            let watched = match serde_json::from_value::<Watched>(said) {
                                Ok(watched) => watched,
                                Err(error) => {
                                    tracing::warn!(%chat, %error, "the chat's messages could not be read");
                                    continue;
                                }
                            };
                            let applied = this.update(cx, |this, cx| {
                                this.apply_watched(&route, &of, watched, cx)
                            });
                            if applied.is_err() {
                                return;
                            }
                        }
                    }
                    Err(error) => {
                        tracing::debug!(%chat, %error, "the chat's messages are not readable yet");
                    }
                }
                executor.timer(LOOK_AGAIN).await;
            }
        });
        self.cloud.sending.watch = Some((conversation, task));
        cx.notify();
    }
    fn apply_watched(
        &mut self,
        route: &Route,
        of: &Conversation,
        watched: Watched,
        cx: &mut Context<Self>,
    ) {
        let sending = &mut self.cloud.sending;
        if sending.watch.as_ref().map(|(watched, _)| watched) != Some(of) {
            return;
        }
        let chat = of.session_id.clone();
        let before = std::mem::replace(&mut sending.rows, watched.sending);
        sending.records = watched.records;
        sending.paused = watched.paused.is_some();
        sending.refusal = watched.refusal;
        let listed = |rows: &[Row], id: &str| rows.iter().any(|row| row.submit.message_id == id);
        sending.handing.retain(|(id, _)| !listed(&sending.rows, id));
        // Sent before this app was last closed, some of them.
        for row in &sending.rows {
            if let (RowState::Sending, Some(named)) = (&row.state, &row.submit.settings) {
                crate::cloud_settings::carries(&row.submit.message_id, named.clone(), cx);
            }
        }
        if let Some(view) = &watched.settings {
            let observed = crate::cloud_settings::read(view, &sending.records);
            let own = observed.config.clone();
            let not_taken = crate::cloud_settings::not_taken(&sending.records, cx);
            self.pickers.update(cx, |pickers, cx| {
                pickers.observe_cloud_settings(Some(observed), None, cx);
                for named in &not_taken {
                    pickers.cloud_settings_kept(named, own.as_ref(), cx);
                }
            });
        }
        // One asked to run again is not over: its next attempt says so.
        let retried = |it: &MessageRecord| {
            let act = (it.message_id.clone(), it.attempt);
            self.cloud.sending.settled.get(&act) == Some(&true)
        };
        let records = self.cloud.sending.records.iter();
        let over =
            records.filter(|it| crate::turn_activity::cloud::ended_early(it) && !retried(it));
        let over: Vec<_> = over.map(|it| it.message_id.clone()).collect();
        for id in over {
            self.over(&chat, &id, cx);
        }
        // What left the outbox since the last read.
        for row in &before {
            let id = &row.submit.message_id;
            if listed(&self.cloud.sending.rows, id) {
                continue;
            }
            // A draft has it: here it is no message any more. One the server
            // took stays as it is shown until its record says what it does.
            if row.state != RowState::Sending && self.cloud.sending.elsewhere.remove(id) {
                self.unshow(&chat, id, cx);
            }
        }
        for row in self.cloud.sending.rows.clone() {
            let id = row.submit.message_id.clone();
            if row.state == RowState::Sending {
                // Sent before this chat was last closed, or from another window.
                let files = row.files.iter();
                let files = files.map(|file| format!("pending/{id}/{}", file.name));
                let files = (row.submit.intent == Intent::Queue).then(|| files.collect());
                self.show(&chat, &id, &row.submit.content.text, files, cx);
            } else {
                self.take_back(route.clone(), row, cx);
            }
        }
        // The queue lists what the records say waits.
        self.show_waiting(&chat, cx);
        self.note_messages(cx);
        if let Some(admitted) = &self.cloud.admitted_native {
            let recorded = |record: &MessageRecord| record.message_id == *admitted;
            if self.cloud.sending.records.iter().any(recorded) {
                self.cloud.admitted_native = None;
            }
        }
        cx.emit(ComposerEvent::CloudLaunchChanged);
        cx.notify();
    }

    /// The one place a sent message becomes a draft again: the server
    /// refused it, or confirmed that the person cancelled it before it ran.
    /// Its text and files go back into the draft of its chat; once that is
    /// on disk the engine is told to let go of it.
    fn take_back(&mut self, route: Route, row: Row, cx: &mut Context<Self>) {
        let id = row.submit.message_id.clone();
        let chat = row.conversation.session_id.clone();
        let scope = self.profile_scope.clone();
        let restored = {
            let mut returning = returning();
            match returning.get(&id) {
                // Another composer is at it.
                Some(false) => {
                    self.cloud.sending.elsewhere.insert(id);
                    return;
                }
                // Its draft has it; the engine didn't hear so yet.
                Some(true) => {
                    returning.insert(id.clone(), false);
                    true
                }
                None => {
                    returning.insert(id.clone(), false);
                    false
                }
            }
        };
        let key = self.current_key.clone();
        let reason = match &row.state {
            RowState::Refused { refusal } => {
                tracing::warn!(%chat, message = %id, code = %refusal.code, "a message was refused");
                Some(refusal_text(refusal, &id))
            }
            _ => None,
        };
        cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            if !restored {
                let kept = row.files.clone();
                let files = executor
                    .spawn(async move { kept.iter().map(restaged).collect::<Vec<_>>() })
                    .await;
                // What the disk has of this draft is read first: the message
                // joins it.
                let started = executor.now();
                while this
                    .read_with(cx, |this, cx| {
                        this.profile_scope == scope && !this.draft_is_read(&key, cx)
                    })
                    .unwrap_or(false)
                    && executor.now().duration_since(started) < DRAFT_WAIT
                {
                    executor.timer(LOOK_AGAIN).await;
                }
                let returned = this.update(cx, |this, cx| {
                    if this.profile_scope != scope {
                        return false;
                    }
                    let (files, lost): (Vec<_>, Vec<_>) =
                        files.into_iter().partition(Result::is_ok);
                    let lost: Vec<String> = lost.into_iter().filter_map(Result::err).collect();
                    let reason = match (reason, lost.is_empty()) {
                        (reason, true) => reason,
                        (reason, false) => Some(format!(
                            "{} Attach {} again to send it.",
                            reason.unwrap_or_default(),
                            lost.join(", ")
                        )),
                    };
                    this.unshow(&chat, &id, cx);
                    let take = DraftTake::from_prompt(
                        &row.submit.content.text,
                        files.into_iter().filter_map(Result::ok).collect(),
                        &id,
                    );
                    this.return_draft(take, &key, &[], reason.map(Into::into), cx);
                    true
                });
                if returned.ok() != Some(true) {
                    // Whoever opens the chat next does it.
                    returning().remove(&id);
                    return;
                }
            }
            // Only a draft that is on disk lets the engine forget the message.
            loop {
                let Ok(safe) = this.update(cx, |this, cx| this.drafts_are_safe(&scope, cx)) else {
                    returning().insert(id.clone(), true);
                    return;
                };
                if safe.await {
                    break;
                }
                executor.timer(LOOK_AGAIN).await;
            }
            match route.ack(&chat, &id).await {
                Ok(()) => {
                    returning().remove(&id);
                }
                Err(error) => {
                    returning().insert(id.clone(), true);
                    tracing::warn!(%chat, message = %id, %error, "a returned message could not be acknowledged");
                }
            }
        })
        .detach();
    }

    /// Every message that ended badly and nobody acted on, oldest first. A
    /// newer message never hides one: see [`Self::cloud_notice`].
    fn cloud_notices(&self) -> Vec<&MessageRecord> {
        let sending = &self.cloud.sending;
        let mut open: Vec<&MessageRecord> = sending
            .records
            .iter()
            .filter(|record| record.notice_open && !record.internal())
            .filter(|record| {
                !sending
                    .settled
                    .contains_key(&(record.message_id.clone(), record.attempt))
            })
            .collect();
        open.sort_by_key(|record| record.accepted_at);
        open
    }
    #[cfg(all(test, feature = "release-gate"))]
    pub(in crate::composer) fn cloud_outcome_title(&self) -> Option<&'static str> {
        self.cloud_notice()
            .map(|record| notice_wording(record).title)
    }
    /// The open notice over the composer: the newest message's own, when it
    /// ran. One that never ran, and an older one, say it under the message
    /// instead ([`Self::note_messages`]) and never come back here.
    fn cloud_notice(&self) -> Option<&MessageRecord> {
        let sending = &self.cloud.sending;
        // A message on its way is newer than every record.
        if sending.handing.iter().any(|(_, queued)| !queued)
            || sending
                .rows
                .iter()
                .any(|row| row.state == RowState::Sending && row.submit.intent != Intent::Queue)
        {
            return None;
        }
        let sent = sending.records.iter();
        let newest = sent
            .filter(|record| !crate::turn_activity::cloud::queued(record) && !record.internal())
            .max_by_key(|record| record.accepted_at)?;
        let open = self.cloud_notices().into_iter();
        open.rev()
            .find(|record| record.accepted_at == newest.accepted_at)
            .filter(|record| !ended_unrun(record))
    }
    /// Say under each sent message what its record says of it: that it ran
    /// on the chat's own settings, or that it ended badly. One that ended
    /// without running is in no transcript: it is shown from its record,
    /// also once dismissed.
    pub(in crate::composer) fn note_messages(&self, cx: &mut Context<Self>) {
        let over_composer = self.cloud_notice().map(|record| &record.message_id);
        let mut notes: HashMap<String, MessageNote> = HashMap::new();
        let records = self.cloud.sending.records.iter();
        for record in records.filter(|record| record.settings_kept.is_some()) {
            let note = notes.entry(record.message_id.clone()).or_default();
            note.settings_kept = true;
        }
        let open = self.cloud_notices();
        let mut unrun = Vec::new();
        let mut chat = None;
        for record in &self.cloud.sending.records {
            let id = &record.message_id;
            let act = (id.clone(), record.attempt);
            let retried = self.cloud.sending.settled.get(&act) == Some(&true);
            let open = open.iter().any(|it| it.message_id == *id);
            let never_ran = asked_unrun(record) && !retried;
            if never_ran {
                chat = Some(record.session_id.as_str());
                unrun.push(record);
            } else if !open || Some(id) == over_composer {
                continue;
            }
            notes.entry(id.clone()).or_default().failed = Some(failed_note(record, open));
        }
        let records = &self.cloud.sending.records;
        let again = |id: &str| {
            let mut records = records.iter();
            records.any(|it| it.message_id == id && it.state != MessageState::Cancelled)
        };
        self.state.update(cx, |state, cx| {
            let mut changed = state.message_notes != notes;
            state.message_notes = notes;
            let front = state.selected_chat.clone().unwrap_or_default();
            if chat.is_none_or(|chat| chat == front) {
                let unrun = unrun_rows(state, unrun);
                changed |= state.set_unrun(&front, unrun, again);
            }
            if changed {
                cx.notify();
            }
        });
    }
    /// A press in `transcript`, this composer's chat. The one answer to it,
    /// whichever view shows the chat. No catch-all: a new event is answered
    /// here or named as the view's.
    pub(crate) fn on_transcript_event(
        &mut self,
        transcript: &Entity<Transcript>,
        event: &TranscriptEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            TranscriptEvent::StageContext(context) => self.stage_context(context.clone(), cx),
            TranscriptEvent::FocusRefusedDraft | TranscriptEvent::FindClosed => {
                self.focus_pending = true;
                cx.notify();
            }
            TranscriptEvent::SendUiBlockReply { row_id, text } => {
                let sent = self.send_reply(text.clone(), cx);
                transcript.update(cx, |transcript, cx| {
                    transcript.ui_block_reply_sent(row_id, sent, cx)
                });
            }
            TranscriptEvent::EditFromHere(id) => self.edit_from_here(id, cx),
            TranscriptEvent::RetryMessage(id) => self.act_on_outcome(id, Verb::Retry, cx),
            TranscriptEvent::DismissMessage(id) => self.act_on_outcome(id, Verb::Dismiss, cx),
            TranscriptEvent::DiagnoseMessage(id) => {
                let watch = self.cloud.sending.watch.as_ref();
                let about = watch.map(|(of, _)| (of.workspace_id.clone(), id.clone()));
                crate::diagnostics::copy(about, cx);
            }
            // The view's: they open something beside the chat, or load it.
            TranscriptEvent::LoadEarlierHistory
            | TranscriptEvent::OpenSubagent { .. }
            | TranscriptEvent::OpenChildChat { .. }
            | TranscriptEvent::OpenInternThread { .. }
            | TranscriptEvent::OpenInternAutomation { .. }
            | TranscriptEvent::OpenWorkflowAgent { .. }
            | TranscriptEvent::ForkChat { .. }
            | TranscriptEvent::UiBlockPlugin(_) => {}
        }
    }
    /// The newest message, when it failed or its computer lost it part way
    /// and nothing will retry it by itself: why, with Retry and Dismiss. It
    /// never blocks another message.
    pub(in crate::composer) fn cloud_outcome_row(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<TrayPill> {
        if self.cloud.sending.acting.is_some()
            || self.run_live(cx)
            || super::super::tray::latest_transcript_error(&self.state.read(cx).transcript)
                .is_some()
        {
            return None;
        }
        let watch = self.cloud.sending.watch.as_ref();
        let workspace = watch.map(|(of, _)| of.workspace_id.clone());
        self.cloud_notice().map(|record| {
            let id = &record.message_id;
            let Wording { title, next } = notice_wording(record);
            let tail = outcome_tail(record);
            let said = format!("{title}. {next}{tail}");
            let pill = TrayPill::new(format!("cloud-message-outcome-{id}"), title)
                .subtitle(format!("{next}{tail}"))
                .tone(TrayTone::Warning)
                .glyph(crate::icons::ALERT_CIRCLE);
            let button = |name: &'static str, label: &'static str, verb: Verb| {
                let message = id.clone();
                tray_text_action(format!("{name}-{id}"), label, None, theme)
                    .debug_selector(move || name.into())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.act_on_outcome(&message, verb.clone(), cx)
                    }))
            };
            let pill = if record.can_retry {
                pill.action(button("retry-cloud-message", "Retry", Verb::Retry))
            } else {
                pill
            };
            let pill = pill.action(button("dismiss-cloud-message", "Dismiss", Verb::Dismiss));
            let copy = format!("copy-cloud-message-outcome-{id}");
            let pill = pill.action(copy_action(copy, "copy-cloud-message-outcome", said, theme));
            let about = workspace.clone().map(|workspace| (workspace, id.clone()));
            pill.action(
                tray_text_action(format!("diagnose-{id}"), "Copy diagnostics", None, theme)
                    .debug_selector(|| "copy-cloud-message-diagnostics".into())
                    .on_click(move |_, _, cx| crate::diagnostics::copy(about.clone(), cx)),
            )
        })
    }
    /// The oldest message the server holds for something that does not
    /// clear by itself, and what a person reads of it: why, the reason's
    /// code and the message's reference.
    pub(in crate::composer) fn cloud_held_notice(&self) -> Option<(String, String)> {
        let held = self.cloud.sending.records.iter().filter_map(|record| {
            let reason = record.held_reason.as_deref()?;
            (record.state == MessageState::Held && held_needs_notice(reason))
                .then_some((record, reason))
        });
        let (record, reason) = held.min_by_key(|(record, _)| record.accepted_at)?;
        let (title, next) = held_wording(reason);
        let tail = zuse_message_trace::reference::suffix(reason, &record.message_id);
        Some((title, format!("{next}{tail}")))
    }
    /// Why the server holds a message of the chat, when it is no everyday
    /// wait: a notice that can be copied, never only a working line. One held
    /// for a computer that could not be woken has Retry.
    pub(in crate::composer) fn cloud_held_row(&self, theme: &Theme, cx: &App) -> Option<TrayPill> {
        let (title, subtitle) = self.cloud_held_notice()?;
        let said = format!("{title}. {subtitle}");
        let pill = TrayPill::new("cloud-message-held", title)
            .subtitle(subtitle)
            .glyph(crate::icons::CLOUD);
        let pill = match self.cloud_held_retry(cx) {
            Some(retry) => pill.action(
                tray_text_action("retry-cloud-message-held", "Retry", None, theme)
                    .debug_selector(|| "retry-cloud-message-held".into())
                    .on_click(move |_, _, cx| retry(cx)),
            ),
            None => pill,
        };
        Some(pill.action(copy_action(
            "copy-cloud-message-held",
            "copy-cloud-message-held",
            said,
            theme,
        )))
    }
    /// What Retry on the held notice does: the server used up the wakes of a
    /// message to this sleeping computer (an Intern's), so a person asks for
    /// the wake, as the message first did. `None` when the notice is about
    /// anything else.
    pub(in crate::composer) fn cloud_held_retry(&self, cx: &App) -> Option<Box<dyn Fn(&mut App)>> {
        let needs_wake = |record: &MessageRecord| {
            record.state == MessageState::Held
                && record.held_reason.as_deref() == Some(held::COMPUTER_NEEDS_ATTENTION)
        };
        let state = self.state.read(cx);
        if !self.cloud.sending.records.iter().any(needs_wake)
            || !state.computer_asleep()
            || state.connecting_now()
        {
            return None;
        }
        let computer = self.state.downgrade();
        Some(Box::new(move |cx| {
            if let Some(computer) = computer.upgrade() {
                crate::state::AppState::wake_computer(computer, cx)
            }
        }))
    }
    /// Why the server does not show this chat: said, never a silent empty
    /// chat. About no message, so without a reference.
    pub(in crate::composer) fn cloud_read_refused(&self) -> Option<String> {
        let reason = json!(self.cloud.sending.refusal.as_ref()?.reason);
        let reason = reason.as_str().unwrap_or_default();
        let known = zuse_message_trace::code::lookup(reason);
        let said = known.map_or("This chat could not be read.", |known| known.text);
        Some(format!("{said} ({reason})"))
    }
    pub(in crate::composer) fn cloud_read_refused_row(&self, theme: &Theme) -> Option<TrayPill> {
        let said = self.cloud_read_refused()?;
        Some(
            TrayPill::new("cloud-chat-refused", said.clone())
                .tone(TrayTone::Warning)
                .glyph(crate::icons::ALERT_CIRCLE)
                .action(copy_action(
                    "copy-cloud-chat-refused",
                    "copy-cloud-chat-refused",
                    said,
                    theme,
                )),
        )
    }
    /// A sent message that waits because the app is signed in to another
    /// account or organization than it is sent as: it says so, never silent.
    pub(in crate::composer) fn cloud_waiting_row(&self) -> Option<TrayPill> {
        let rows = &self.cloud.sending.rows;
        rows.iter().find(|row| row.waiting_for.is_some())?;
        Some(
            TrayPill::new("cloud-message-waiting", "Waiting for its workspace")
                .subtitle(
                    "Your message is sent as soon as you are back in the workspace it is for.",
                )
                .glyph(crate::icons::CLOUD),
        )
    }
    /// A sent message whose files are still going up: how far they are.
    pub(in crate::composer) fn cloud_uploading_row(&self) -> Option<TrayPill> {
        let uploading = self.cloud.sending.rows.iter().filter(|row| {
            row.state == RowState::Sending && !row.cancelling && row.uploaded < row.upload_total
        });
        let (mut files, mut up, mut total) = (0, 0, 0);
        for row in uploading {
            files += row.files.len();
            up += row.uploaded;
            total += row.upload_total;
        }
        if total == 0 {
            return None;
        }
        let title = if files == 1 {
            "Uploading 1 file".to_owned()
        } else {
            format!("Uploading {files} files")
        };
        Some(
            TrayPill::new("cloud-message-uploading", title)
                .subtitle(format!("{}%", up * 100 / total))
                .glyph(crate::icons::CLOUD),
        )
    }
    /// Retry or dismiss the message `id`, whose row was clicked. Retry runs
    /// the same message again: never another one.
    pub(in crate::composer) fn act_on_outcome(
        &mut self,
        id: &str,
        verb: Verb,
        cx: &mut Context<Self>,
    ) {
        let retry = verb == Verb::Retry;
        let action = if retry { "retry" } else { "dismiss" };
        let notices = self.cloud_notices();
        let record = notices.into_iter().find(|record| record.message_id == id);
        let ready = match (record.cloned(), self.route(cx), &self.cloud.sending.acting) {
            // Pressed twice: it is on its way.
            (_, _, Some(acting)) if acting == id => return,
            (_, _, Some(_)) => Err("Another one is still on its way. Try again in a moment."),
            (None, ..) => Err("It has changed since."),
            (_, None, _) => Err("Zuse isn't connected yet. Try again in a moment."),
            (Some(record), Some(route), None) => Ok((record, route)),
        };
        let (record, route) = match ready {
            Ok(ready) => ready,
            Err(why) => {
                return self.show_error(format!("Couldn't {action} the message: {why}"), cx);
            }
        };
        self.cloud.sending.acting = Some(id.to_owned());
        self.failure = None;
        cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            let act = Act {
                verb,
                revision: None,
            };
            let (chat, id) = (&record.session_id, &record.message_id);
            let result = route.act(&executor, chat, id, act).await;
            let _ = this.update(cx, |this, cx| {
                let sending = &mut this.cloud.sending;
                sending.acting = None;
                match result {
                    Ok(_) => {
                        sending.settled.insert((id.clone(), record.attempt), retry);
                        // A cloud chat reads it from the record alone.
                        if retry && !this.is_native_cloud() {
                            this.state.update(cx, |state, _| {
                                state.begin_pending_send(chat, id, chrono::Utc::now())
                            });
                        }
                        this.note_messages(cx);
                        cx.emit(ComposerEvent::CloudLaunchChanged);
                    }
                    Err(error) => {
                        tracing::warn!(message = %id, %error, "couldn't {action} a message");
                        this.failure =
                            Some(format!("Couldn't {action} the message: {error}").into());
                        this.failure_key = None;
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

/// What the server is asked to do with a message sent this way.
fn intent_of(kind: SendKind) -> Intent {
    match kind {
        SendKind::Steer => Intent::JoinTurn,
        SendKind::Queue => Intent::Queue,
        SendKind::Run => Intent::Run,
    }
}

/// Copies what a row says, with its code and reference, for support.
fn copy_action(
    id: impl Into<gpui::SharedString>,
    name: &'static str,
    said: String,
    theme: &Theme,
) -> impl IntoElement {
    tray_text_action(id, "Copy", None, theme)
        .debug_selector(move || name.into())
        .on_click(move |_, _, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(said.clone()));
        })
}

/// A message as its chat shows it while it is on its way: with its files,
/// from what is staged here. A queue row lists its files beside the text.
fn with_pictures(prompt: &str, staged: &[StagedAttachment], intent: Intent) -> String {
    if intent == Intent::Queue {
        return prompt.to_owned();
    }
    let path = |file: &StagedAttachment| format!("pending/{}/{}", file.id, file.name);
    for file in staged {
        crate::attachments::seed_staged(crate::attachments::SENT_HERE, &path(file), file);
    }
    let paths: Vec<String> = staged.iter().map(path).collect();
    crate::attachments::with_attachments(prompt, &paths)
}

/// It ended without running: only its record has what the person wrote.
fn ended_unrun(record: &MessageRecord) -> bool {
    matches!(
        record.state,
        MessageState::Failed | MessageState::Interrupted
    ) && record.started_at.is_none()
}

/// [`ended_unrun`], and a person is told so.
fn asked_unrun(record: &MessageRecord) -> bool {
    ended_unrun(record) && !record.internal()
}

/// What stands under a message that ended badly. `open` when it can still be
/// retried or dismissed.
fn failed_note(record: &MessageRecord, open: bool) -> FailedNote {
    let title = notice_wording(record).title;
    FailedNote {
        said: format!("{title}.{}", outcome_tail(record)),
        can_retry: open && record.can_retry,
        open,
    }
}

/// The messages that never ran as rows of the chat, in the order sent.
fn unrun_rows(
    state: &AppState,
    mut unrun: Vec<&MessageRecord>,
) -> Vec<zuse_model::SessionMessageEntry> {
    unrun.sort_by_key(|record| record.accepted_at);
    let rows = unrun.into_iter().map(|record| {
        let id = &record.message_id;
        let part = format!("text:{id}");
        state.user_echo(id, part, with_file_names(record), record.accepted_at)
    });
    rows.collect()
}

/// A saved conversation that can only be read: its messages that never ran,
/// each with why, and nothing to click.
pub(crate) fn show_unrun(state: &mut AppState, chat: &str, records: &[MessageRecord]) {
    let unrun: Vec<_> = records.iter().filter(|it| asked_unrun(it)).collect();
    state.message_notes = unrun
        .iter()
        .map(|record| {
            let failed = Some(failed_note(record, false));
            let note = MessageNote {
                failed,
                ..MessageNote::default()
            };
            (record.message_id.clone(), note)
        })
        .collect();
    let rows = unrun_rows(state, unrun);
    state.set_unrun(chat, rows, |_| false);
}

/// What the person wrote, with the names of its files: their contents may be
/// gone with the message.
pub(super) fn with_file_names(record: &MessageRecord) -> String {
    let assets = record.input.attachments.iter();
    let on_computer = record.input.computer_files.iter();
    let on_computer = on_computer.filter_map(|path| path.rsplit('/').next());
    let names = assets.map(|asset| asset.original_name.as_str());
    let named: Vec<String> = names
        .chain(on_computer)
        .enumerate()
        .map(|(nth, name)| {
            let name = name.replace(['/', '\\', '\n'], "_");
            format!(
                "{}{}/{nth}/{name}",
                crate::attachments::ONLY_NAMED,
                record.message_id
            )
        })
        .collect();
    crate::attachments::with_attachments(&record.input.text, &named)
}

/// The code and the reference of a message that ended badly.
fn outcome_tail(record: &MessageRecord) -> String {
    let code = record.outcome_code.as_deref().unwrap_or("interrupted");
    zuse_message_trace::reference::suffix(code, &record.message_id)
}

fn notice_wording(record: &MessageRecord) -> Wording {
    let class: Option<FailureClass> = record
        .outcome_code
        .as_ref()
        .and_then(|code| serde_json::from_value(json!(code)).ok());
    // "Didn't go through" is only for a message that never ran: a turn that
    // started and then failed is a failed turn, named by its code.
    let ran = record.started_at.is_some();
    class.and_then(FailureClass::wording).unwrap_or(
        match (record.state == MessageState::Interrupted, record.can_retry) {
            (_, true) if ran => Wording {
                title: "The turn failed",
                next: "It started and then stopped. Retry to run it again.",
            },
            (_, false) if ran => Wording {
                title: "The turn failed",
                next: "It started and then stopped. Send it as a new message.",
            },
            (true, false) => Wording {
                title: "Couldn't confirm this message",
                next: "It may have run. Check its reply.",
            },
            (_, true) => Wording {
                title: "Message didn't go through",
                next: "The computer couldn't run it. Retry to send it again.",
            },
            (false, false) => Wording {
                title: "Message didn't go through",
                next: "The computer couldn't run it. Send it as a new message.",
            },
        },
    )
}

#[cfg(test)]
mod tests;
