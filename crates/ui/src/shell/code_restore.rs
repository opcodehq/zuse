//! Restoring a chat's code to a reply: ask the engine what would change,
//! confirm with that list, restore, and fork when asked to. Undo runs the
//! same way, without the question while nothing changed since.
use super::*;
use crate::transcript::{CodeRestoreRequest, ForkTarget, restore_error};
use zuse_protocol::code_restore::{CodeRestorePreview, RestoreChange, RestoredCode};

pub(super) struct CodeRestoreFlow {
    request: CodeRestoreRequest,
    stage: Stage,
    /// The question is on screen. An Undo stays quiet until it needs one.
    shown: bool,
    task: Option<Task<()>>,
}

enum Stage {
    Checking,
    Ready(CodeRestorePreview),
    Restoring(CodeRestorePreview),
    Failed(SharedString),
}

fn files(count: usize) -> String {
    match count {
        1 => "1 file".to_owned(),
        count => format!("{count} files"),
    }
}

/// The question's text, from the engine's facts.
fn description(request: &CodeRestoreRequest, preview: &CodeRestorePreview) -> String {
    if preview.files.is_empty() {
        return "The files already match this message.".into();
    }
    let count = files(preview.files.len());
    let verb = if preview.files.len() == 1 {
        "goes"
    } else {
        "go"
    };
    if request.undoes == Some(false) {
        format!("{count} {verb} back to how they were before the restore. You can take this back.")
    } else {
        let place = if request.fork {
            " in the original chat"
        } else {
            ""
        };
        format!(
            "{count} {verb} back to how they were after this message. You can undo this{place}."
        )
    }
}

fn notes(preview: &CodeRestorePreview) -> Vec<String> {
    let mut notes = Vec::new();
    if preview.files.is_empty() {
        return notes;
    }
    let outside = preview.files.iter().filter(|file| file.outside).count();
    if outside > 0 {
        notes.push(format!(
            "{} also changed outside this chat's turns. Undo brings those edits back too.",
            files(outside)
        ));
    }
    if let Some(branch) = &preview.branch_then {
        notes.push(format!(
            "The files were on {branch} then. The current branch stays checked out."
        ));
    }
    if preview.commits_kept {
        notes.push("Commits stay. Restored files show as uncommitted changes.".into());
    }
    let left = &preview.left_alone;
    if !left.is_empty() {
        let named = left.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
        let more = match left.len().saturating_sub(3) {
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        notes.push(format!("Left as they are: {named}{more}."));
    }
    notes
}

impl ChatSurface {
    /// Ask what restoring would change. An Undo that would only take back
    /// the restore goes straight ahead.
    pub(super) fn open_code_restore(
        &mut self,
        request: CodeRestoreRequest,
        cx: &mut Context<Self>,
    ) {
        let restoring = |flow: &CodeRestoreFlow| matches!(flow.stage, Stage::Restoring(_));
        if self.chat.code_restore.as_ref().is_some_and(restoring) {
            return;
        }
        let shown = request.undoes.is_none();
        let Some((engine, params)) = self.code_restore_call(&request, cx) else {
            return self.fail_code_restore(request, "Engine is not connected.".into(), cx);
        };
        let asked = request.clone();
        let task = cx.spawn(async move |this, cx| {
            let answer = engine
                .client()
                .call_as::<CodeRestorePreview>(methods::PREVIEW_CODE_RESTORE, params)
                .await;
            let _ = this.update(cx, |this, cx| match answer {
                Err(error) => {
                    let reason = restore_error(error, cx);
                    this.fail_code_restore(asked, reason, cx);
                }
                Ok(preview) => {
                    let Some(flow) = this.chat.code_restore.as_mut() else {
                        return;
                    };
                    flow.shown = flow.shown || preview.confirm;
                    let ask = flow.shown;
                    flow.stage = Stage::Ready(preview);
                    cx.notify();
                    if !ask {
                        this.confirm_code_restore(cx);
                    }
                }
            });
        });
        self.chat.code_restore = Some(CodeRestoreFlow {
            request,
            stage: Stage::Checking,
            shown,
            task: Some(task),
        });
        cx.notify();
    }

    fn code_restore_call(
        &self,
        request: &CodeRestoreRequest,
        cx: &App,
    ) -> Option<(crate::state::EngineHandle, serde_json::Value)> {
        let state = self.source().read(cx);
        let device = state
            .chats
            .iter()
            .find(|chat| chat.id == request.chat_id)
            .map(|chat| chat.device_id.clone());
        let params = serde_json::json!({
            "chatId": request.chat_id,
            "messageId": request.message_id,
            "targetDeviceId": device,
        });
        Some((state.engine().cloned()?, params))
    }

    fn fail_code_restore(
        &mut self,
        request: CodeRestoreRequest,
        reason: SharedString,
        cx: &mut Context<Self>,
    ) {
        self.chat.code_restore = Some(CodeRestoreFlow {
            request,
            stage: Stage::Failed(reason),
            shown: true,
            task: None,
        });
        cx.notify();
    }

    fn confirm_code_restore(&mut self, cx: &mut Context<Self>) {
        let Some(flow) = self.chat.code_restore.as_ref() else {
            return;
        };
        let Stage::Ready(preview) = &flow.stage else {
            return;
        };
        let (request, preview, shown) = (flow.request.clone(), preview.clone(), flow.shown);
        if preview.files.is_empty() {
            self.chat.code_restore = None;
            self.fork_restored(&request, cx);
            cx.notify();
            return;
        }
        let Some((engine, mut params)) = self.code_restore_call(&request, cx) else {
            return self.fail_code_restore(request, "Engine is not connected.".into(), cx);
        };
        params["expected"] = preview.expected.clone().into();
        let asked = request.clone();
        let task = cx.spawn(async move |this, cx| {
            let answer = engine
                .client()
                .call_as::<RestoredCode>(methods::RESTORE_CODE, params)
                .await;
            let _ = this.update(cx, |this, cx| match answer {
                Ok(_) => {
                    this.chat.code_restore = None;
                    this.fork_restored(&asked, cx);
                    cx.notify();
                }
                Err(error) => {
                    let reason = restore_error(error, cx);
                    this.fail_code_restore(asked, reason, cx);
                }
            });
        });
        self.chat.code_restore = Some(CodeRestoreFlow {
            request,
            stage: Stage::Restoring(preview),
            shown,
            task: Some(task),
        });
        cx.notify();
    }

    fn fork_restored(&mut self, request: &CodeRestoreRequest, cx: &mut Context<Self>) {
        if !request.fork {
            return;
        }
        let source = self
            .source()
            .read(cx)
            .chats
            .iter()
            .find(|chat| chat.id == request.chat_id)
            .cloned();
        if let Some(source) = source {
            let through = Some(request.message_id.clone());
            self.fork_chat(source, ForkTarget::Conversation, through, cx);
        }
    }

    pub(super) fn code_restore_open(&self) -> bool {
        self.chat
            .code_restore
            .as_ref()
            .is_some_and(|flow| flow.shown)
    }

    /// Dismiss the question. A restore already running keeps its dialog.
    pub(super) fn close_code_restore(&mut self, cx: &mut Context<Self>) {
        let restoring = |flow: &CodeRestoreFlow| matches!(flow.stage, Stage::Restoring(_));
        if !self.chat.code_restore.as_ref().is_some_and(restoring) {
            self.chat.code_restore = None;
            cx.notify();
        }
    }
}

impl Shell {
    pub(super) fn render_code_restore_dialog(
        &self,
        viewport: gpui::Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        let surface = self.chat_surface.read(cx);
        let flow = surface.chat.code_restore.as_ref().filter(|f| f.shown)?;
        let request = &flow.request;
        let title = match (request.undoes, request.fork) {
            (Some(false), _) => "Undo restoring the code?",
            (Some(true), _) => "Restore the code again?",
            (None, true) => "Restore code and fork from here?",
            (None, false) => "Restore code to here?",
        };
        let (preview, body) = match &flow.stage {
            Stage::Checking => (None, "Checking the files…".to_owned()),
            Stage::Failed(reason) => (None, reason.to_string()),
            Stage::Ready(preview) | Stage::Restoring(preview) => {
                (Some(preview), description(request, preview))
            }
        };
        let restoring = matches!(flow.stage, Stage::Restoring(_));
        let nothing = preview.is_some_and(|preview| preview.files.is_empty());
        let action = match &flow.stage {
            Stage::Failed(_) => None,
            _ if nothing && !request.fork => None,
            _ if nothing => Some("Fork"),
            Stage::Restoring(_) if request.undoes == Some(false) => Some("Undoing…"),
            Stage::Restoring(_) => Some("Restoring…"),
            _ if request.undoes == Some(false) => Some("Undo"),
            _ if request.fork => Some("Restore and fork"),
            _ => Some("Restore"),
        };
        let ready = matches!(flow.stage, Stage::Ready(_));

        let list = preview
            .filter(|preview| !preview.files.is_empty())
            .map(|preview| {
                div()
                    .id("code-restore-files")
                    .mt(px(12.0))
                    .max_h(px(200.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(preview.files.iter().map(|file| {
                        let change = match file.change {
                            RestoreChange::Restored => "Restored",
                            RestoreChange::Removed => "Removed",
                            RestoreChange::BroughtBack => "Brought back",
                        };
                        div()
                            .h(px(24.0))
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .text_size(crate::typography::text_xs())
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(theme.font_mono.clone())
                                    .text_color(theme.text)
                                    .child(SharedString::from(file.path.clone())),
                            )
                            .child(div().flex_none().text_color(theme.text_muted).child(change))
                    }))
            });
        let notes = preview.map(notes).unwrap_or_default();
        let close = if action.is_none() {
            SharedString::from("Close")
        } else {
            tr(cx, msg::common::cancel).into()
        };
        let card = popover::dialog_card(&theme)
            .debug_selector(|| "code-restore-dialog".into())
            .child(popover::dialog_title(&theme, title))
            .child(div().mt(px(6.0)).child(popover::dialog_body(&theme, body)))
            .children(list)
            .children(
                notes
                    .into_iter()
                    .map(|note| div().mt(px(8.0)).child(popover::dialog_body(&theme, note))),
            )
            .child(
                popover::dialog_footer(&theme)
                    .child(
                        popover::btn_ghost(&theme, &close, "code-restore-cancel")
                            .id("code-restore-cancel")
                            .when(restoring, |button| button.opacity(0.5))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.with_chat(cx, |chat, cx| chat.close_code_restore(cx));
                                cx.notify();
                            })),
                    )
                    .children(action.map(|action| {
                        popover::btn_primary(&theme, action)
                            .id("code-restore-confirm")
                            .when(!ready, |button| button.opacity(0.5))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.with_chat(cx, |chat, cx| chat.confirm_code_restore(cx));
                                cx.notify();
                            }))
                    })),
            )
            .into_any_element();
        Some(popover::modal("code-restore-dialog", viewport, card))
    }
}
