//! "Edit from here": the chat goes back to just before a message you sent,
//! and that message becomes the draft again.
//!
//! The chat's own computer does the going back
//! ([`zuse_protocol::rewind`]). This asks what to do with changed files,
//! returns the message to the draft, and offers Undo in the tray.
use super::draft_store::DraftTake;
use super::tray::{TrayPill, tray_text_action};
use super::*;
use crate::attachments::{self, StagedAttachment};
use crate::state::Controller;
use crate::{icons, popover};
use gpui::AnyElement;
use zuse_doc::{MessagePart, MessageRole};
use zuse_protocol::DiffFileSummary;
use zuse_protocol::rewind::{
    FilesReason, PREVIEW_REWIND, REWIND_CHAT, RewindFiles, RewindMark, RewindOutcome,
    RewindPreview, RewindRequest, RewindTarget, UNDO_REWIND, UndoRewind,
};
use zuse_rpc::RpcError;
use zuse_viewport::privacy::SensitiveText;

const FILE_ROW: f32 = 26.;
/// The list scrolls past this; half a row shows that there is more.
const FILES_HEIGHT: f32 = FILE_ROW * 6.5;

#[derive(Default)]
pub(super) struct Rewind {
    question: Option<Question>,
    /// By chat: what the last one put in the draft, for Undo to take out again.
    pub(super) returned: HashMap<String, Returned>,
    undoing: bool,
}

/// What going back would change, waiting for an answer.
struct Question {
    going: Going,
    preview: RewindPreview,
    focus: FocusHandle,
    focus_pending: bool,
}

/// A chat on its way back to just before `message`.
#[derive(Clone)]
struct Going {
    computer: Controller,
    scope: String,
    chat: String,
    device: String,
    message: String,
    prompt: String,
}

/// What a returned message added to its chat's draft.
pub(super) struct Returned {
    rewind: String,
    before: String,
    after: String,
    /// Ids of its files, captures, review comments and context items.
    items: HashSet<String>,
}

fn call_params(request: &impl serde::Serialize, device: &str) -> serde_json::Value {
    let mut params = serde_json::to_value(request).unwrap_or_default();
    params["targetDeviceId"] = device.into();
    params
}

/// Whether the chat's computer answered at all: without an answer the chat
/// may have gone back. A computer in between passes that on as text.
fn unanswered(error: &RpcError) -> bool {
    match error {
        RpcError::Transport(_) | RpcError::Closed => true,
        RpcError::Failed(said) => said.starts_with("transport: ") || said == "connection closed",
        _ => false,
    }
}

/// The message's files read back. One that can't be stays on the draft and says so.
async fn read_files(
    going: &Going,
    cx: &gpui::AsyncApp,
) -> (Vec<StagedAttachment>, Vec<CapturedAppshot>) {
    let attached = attachments::parse_user_message_images(&going.prompt).attachments;
    let (mut paths, mut files, mut lost) = (Vec::new(), Vec::new(), Vec::new());
    for file in attached {
        let executor = cx.background_executor();
        let device = Some(going.device.as_str());
        let engine = going.computer.engine();
        match attachments::read_back(&engine, executor, device, &file.path).await {
            Some(staged) => {
                files.push(staged);
                paths.push(file.path);
            }
            None => lost.push(StagedAttachment::lost(&file.name)),
        }
    }
    let restored = crate::appshots::restore_queued_appshots(&going.prompt, &paths, &files);
    // Without its page context a capture is still a picture.
    let (mut files, captures) = restored.unwrap_or((files, Vec::new()));
    files.extend(lost);
    (files, captures)
}

impl Composer {
    /// "Edit from here" on a message: ask what changes first, and go straight
    /// back when there is nothing to decide.
    pub(super) fn edit_from_here(&mut self, message: &str, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        if state.going_back_to.is_some() || self.rewind.question.is_some() {
            return;
        }
        let entry = state
            .transcript
            .iter()
            .rfind(|entry| entry.id == message && entry.role == MessageRole::User);
        let (Some(computer), Some(chat), Some(entry)) =
            (state.controller(), state.selected_chat_row(), entry)
        else {
            return;
        };
        let text = entry.parts.iter().filter_map(|part| match part {
            MessagePart::Text { text, .. } => Some(text.as_str()),
            _ => None,
        });
        let going = Going {
            computer,
            scope: self.profile_scope.clone(),
            chat: chat.id.clone(),
            device: chat.device_id.clone(),
            message: message.to_owned(),
            prompt: text.collect::<Vec<_>>().join("\n"),
        };
        self.set_going_back(Some(&going), cx);
        cx.spawn(async move |this, cx| {
            let target = RewindTarget {
                chat_id: going.chat.clone(),
                message_id: going.message.clone(),
            };
            let preview = going
                .computer
                .client()
                .call_as::<RewindPreview>(PREVIEW_REWIND, call_params(&target, &going.device))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.set_going_back(None, cx);
                if this.profile_scope != going.scope
                    || this.state.read(cx).selected_chat.as_ref() != Some(&going.chat)
                {
                    return;
                }
                match preview {
                    Ok(preview)
                        if !preview.stops_work && preview.files == RewindFiles::Unchanged =>
                    {
                        this.go_back(going, false, cx)
                    }
                    Ok(preview) => {
                        this.rewind.question = Some(Question {
                            going,
                            preview,
                            focus: cx.focus_handle(),
                            focus_pending: true,
                        });
                        cx.notify();
                    }
                    Err(error) => failed(&error, cx),
                }
            });
        })
        .detach();
    }

    fn set_going_back(&mut self, going: Option<&Going>, cx: &mut Context<Self>) {
        let message = going.map(|going| going.message.clone());
        self.state.update(cx, |state, cx| {
            state.going_back_to = message;
            cx.notify();
        });
    }

    fn go_back(&mut self, going: Going, restore_files: bool, cx: &mut Context<Self>) {
        self.rewind.question = None;
        self.set_going_back(Some(&going), cx);
        cx.spawn(async move |this, cx| {
            // Read while the message still names them.
            let (files, captures) = read_files(&going, cx).await;
            let request = RewindRequest {
                chat_id: going.chat.clone(),
                message_id: going.message.clone(),
                rewind_id: uuid::Uuid::new_v4().to_string(),
                restore_files,
            };
            let result = going
                .computer
                .client()
                .call_as::<RewindOutcome>(REWIND_CHAT, call_params(&request, &going.device))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.set_going_back(None, cx);
                if this.profile_scope != going.scope {
                    return;
                }
                match &result {
                    Ok(outcome) => files_left(outcome, cx),
                    Err(error) => {
                        failed(error, cx);
                        if !unanswered(error) {
                            return;
                        }
                    }
                }
                let text = attachments::parse_user_message_images(&going.prompt).text;
                let mut take = DraftTake::from_prompt(&text, files, &going.message);
                take.set_captures(captures);
                this.place_message(take, &going.chat, request.rewind_id, cx);
            });
        })
        .detach();
    }

    /// Put a removed message into its chat's draft, ahead of what is there.
    fn place_message(
        &mut self,
        take: DraftTake,
        chat: &str,
        rewind: String,
        cx: &mut Context<Self>,
    ) {
        self.leave_history(cx);
        let before = self.own_draft_text(chat, cx);
        let mut returned = Returned {
            rewind,
            items: take.item_ids().map(str::to_owned).collect(),
            before: before.clone(),
            after: String::new(),
        };
        // Going back twice in a row is one Undo, so it takes both out.
        let earlier = self.rewind.returned.remove(chat);
        if let Some(earlier) = earlier.filter(|earlier| earlier.after == before) {
            returned.before = earlier.before;
            returned.items.extend(earlier.items);
        }
        let take = self.drafts.number_after(chat, take, &before);
        self.return_draft(take, chat, &[], None, cx);
        returned.after = self.own_draft_text(chat, cx);
        self.rewind.returned.insert(chat.to_owned(), returned);
        if chat == self.current_key {
            self.focus_pending = true;
        }
    }

    /// Whether the editor holds `chat`'s own draft, and not something else's.
    fn edits_own_draft(&self, chat: &str) -> bool {
        chat == self.current_key && self.wizard.is_none() && !self.drafts.editor_borrowed()
    }

    /// What `chat`'s own draft says, also while something else has the editor.
    fn own_draft_text(&self, chat: &str, cx: &App) -> String {
        if self.edits_own_draft(chat) {
            self.input.read(cx).text().to_owned()
        } else {
            let held = self.drafts.held(chat, None);
            held.map(|held| held.text.to_owned()).unwrap_or_default()
        }
    }

    fn undo_going_back(&mut self, mark: RewindMark, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let (Some(engine), Some(chat)) = (state.engine().cloned(), state.selected_chat_row())
        else {
            return;
        };
        if self.rewind.undoing {
            return;
        }
        let (chat, device) = (chat.id.clone(), chat.device_id.clone());
        let scope = self.profile_scope.clone();
        self.rewind.undoing = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let request = UndoRewind {
                chat_id: chat.clone(),
                rewind_id: mark.id.clone(),
            };
            let result = engine
                .client()
                .call_as::<RewindOutcome>(UNDO_REWIND, call_params(&request, &device))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.rewind.undoing = false;
                cx.notify();
                if this.profile_scope != scope {
                    return;
                }
                match result {
                    Ok(outcome) => {
                        files_left(&outcome, cx);
                        this.withdraw_message(&chat, &mark.id, cx);
                    }
                    Err(error) => {
                        let error = error.to_string();
                        let message = tr(cx, |l| msg::native::rewind_undo_failed(l, error));
                        crate::toast::error(cx, message);
                    }
                }
            });
        })
        .detach();
    }

    /// The message is back in the chat: take it out of the draft, unless it
    /// was changed there.
    fn withdraw_message(&mut self, chat: &str, rewind: &str, cx: &mut Context<Self>) {
        let Some(returned) = self.rewind.returned.remove(chat) else {
            return;
        };
        if returned.rewind != rewind || self.own_draft_text(chat, cx) != returned.after {
            return;
        }
        self.state.update(cx, |state, cx| {
            for id in &returned.items {
                state.remove_review_comment(chat, id);
                state.remove_context_item(chat, id);
            }
            cx.notify();
        });
        self.drafts
            .withdraw(chat, &returned.items, returned.before.clone());
        if self.edits_own_draft(chat) {
            self.input
                .update(cx, |input, cx| input.set_text(returned.before, cx));
        }
        self.sync_attachment_chips(cx);
        self.draft_changed(cx);
    }

    /// "Went back 3 messages · Undo", until something new is in the chat.
    pub(super) fn rewind_row(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<TrayPill> {
        let state = self.state.read(cx);
        let last = state.transcript.last().map(|entry| entry.id.as_str());
        let mark = state
            .rewind
            .clone()
            .filter(|mark| state.transcript_replayed && mark.undoable(last))
            .filter(|_| state.can_go_back())?;
        let removed = mark.removed as usize;
        let title = tr(cx, |l| msg::native::rewind_went_back_plural(l, removed));
        let mut pill = TrayPill::new("tray-rewind", title).glyph(icons::RESTORE);
        if mark.files {
            pill = pill.subtitle(tr(cx, msg::native::rewind_files_too));
        }
        if self.rewind.undoing {
            let loader = crate::loaders::retro_loader("rewind-undoing", 14., theme.loader_glyph());
            return Some(pill.action(loader));
        }
        let undo = tray_text_action("undo-rewind", tr(cx, msg::native::undo), None, theme)
            .debug_selector(|| "undo-rewind".into())
            .on_click(cx.listener(move |this, _, _, cx| this.undo_going_back(mark.clone(), cx)));
        Some(pill.action(undo))
    }

    fn close_rewind_question(&mut self, cx: &mut Context<Self>) {
        self.rewind.question = None;
        self.focus_pending = true;
        cx.notify();
    }

    pub(super) fn render_rewind_question(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let selected = self.state.read(cx).selected_chat.clone();
        let question = self.rewind.question.as_mut()?;
        if selected.as_ref() != Some(&question.going.chat) {
            return None;
        }
        if std::mem::take(&mut question.focus_pending) {
            window.focus(&question.focus, cx);
        }
        let question = self.rewind.question.as_ref()?;
        let theme = Theme::of(cx).for_popup();
        let say = |copy: String| popover::dialog_body(&theme, copy).mt(px(8.));
        let answer = |restore: bool| {
            let going = question.going.clone();
            move |this: &mut Self, _: &gpui::ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                this.go_back(going.clone(), restore, cx)
            }
        };

        let mut card = popover::dialog_card(&theme)
            .id("rewind-dialog")
            .debug_selector(|| "rewind-dialog".into())
            .track_focus(&question.focus)
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_rewind_question(cx);
                }
            }))
            .w(px(420.))
            .child(popover::dialog_title(
                &theme,
                &tr(cx, msg::native::rewind_title),
            ))
            .child(say(tr(cx, msg::native::rewind_body)));
        if question.preview.stops_work {
            card = card.child(say(tr(cx, msg::native::rewind_stops_work)));
        }
        let cancel = popover::btn_ghost(&theme, &tr(cx, msg::common::cancel), "rewind-cancel")
            .id("rewind-cancel")
            .on_click(cx.listener(|this, _, _, cx| this.close_rewind_question(cx)));
        let mut footer = popover::dialog_footer(&theme).child(cancel);
        match &question.preview.files {
            RewindFiles::Changed { count, files } => {
                card = card
                    .child(changed_files(&theme, *count, files, cx))
                    .child(say(tr(cx, msg::native::rewind_files_note)));
                let keep = tr(cx, msg::native::rewind_keep_files);
                let put_back = tr(cx, msg::native::rewind_put_back);
                footer = footer
                    .child(
                        popover::btn_ghost(&theme, &keep, "rewind-keep-files")
                            .id("rewind-keep-files")
                            .debug_selector(|| "rewind-keep-files".into())
                            .on_click(cx.listener(answer(false))),
                    )
                    .child(
                        popover::btn_primary(&theme, &put_back)
                            .id("rewind-put-back")
                            .debug_selector(|| "rewind-put-back".into())
                            .on_click(cx.listener(answer(true))),
                    );
            }
            files => {
                let why = match files {
                    RewindFiles::Unavailable { reason } => Some(match reason {
                        FilesReason::NotAWorktree => msg::native::rewind_files_no_worktree,
                        FilesReason::Shared => msg::native::rewind_files_shared,
                        FilesReason::Conflicts => msg::native::rewind_files_conflicts,
                        FilesReason::NoSnapshot => msg::native::rewind_files_no_copy,
                    }),
                    _ => None,
                };
                card = card.children(why.map(|why| say(tr(cx, why))));
                let go = tr(cx, msg::native::rewind_go_back);
                footer = footer.child(
                    popover::btn_primary(&theme, &go)
                        .id("rewind-go-back")
                        .debug_selector(|| "rewind-go-back".into())
                        .on_click(cx.listener(answer(false))),
                );
            }
        }
        let card = card.child(footer).into_any_element();
        Some(popover::modal("rewind-modal", window.viewport_size(), card))
    }
}

fn failed(error: &RpcError, cx: &mut App) {
    let error = error.to_string();
    let message = tr(cx, |l| msg::native::rewind_failed(l, error));
    crate::toast::error(cx, message);
}

/// Say which files stayed because Zuse has no copy of what they hold.
fn files_left(outcome: &RewindOutcome, cx: &mut App) {
    if !outcome.not_restored.is_empty() {
        let names = outcome.not_restored.join(", ");
        let message = tr(cx, |l| msg::native::rewind_files_left(l, names));
        crate::toast::info(cx, message);
    }
}

fn changed_files(theme: &Theme, count: u32, files: &[DiffFileSummary], cx: &App) -> gpui::Div {
    let more = (count as usize).saturating_sub(files.len());
    div()
        .mt(px(14.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .text_size(crate::typography::text_sm())
        .child(
            div()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(tr(cx, |l| {
                    msg::native::rewind_files_changed_plural(l, count as usize)
                })),
        )
        .child(
            div()
                .id("rewind-files")
                .max_h(px(FILES_HEIGHT))
                .overflow_y_scroll()
                .py(px(4.))
                .rounded(px(10.))
                .border_1()
                .border_color(theme.hairline(0.08))
                .children(files.iter().map(|file| file_row(theme, file)))
                .children((more > 0).then(|| {
                    row()
                        .text_color(theme.text_faint)
                        .child(tr(cx, |l| msg::native::rewind_more_files_plural(l, more)))
                })),
        )
}

fn row() -> gpui::Div {
    div()
        .h(px(FILE_ROW))
        .flex_none()
        .px(px(10.))
        .flex()
        .items_center()
        .gap(px(8.))
}

fn file_row(theme: &Theme, file: &DiffFileSummary) -> gpui::Div {
    let (folder, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
    let identity = crate::file_icons::FileIconIdentity::file(&file.path);
    row()
        .child(crate::file_icons::icon(identity, theme.appearance).size(px(14.)))
        .child(
            div()
                .max_w(px(240.))
                .truncate()
                .text_color(theme.text)
                .child(SensitiveText::new(name.to_owned())),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(crate::typography::text_xs())
                .text_color(theme.text_faint)
                .child(SensitiveText::new(folder.to_owned())),
        )
        .child(crate::pull_request_detail::counts(
            file.additions.into(),
            file.deletions.into(),
            11.,
            theme,
        ))
}

#[cfg(test)]
mod tests;
