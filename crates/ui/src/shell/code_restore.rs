//! Restoring a chat's code to a reply: ask the engine what would change,
//! confirm with that list, restore. Undo runs the same way, without the
//! question while nothing changed since.
use super::*;
use crate::transcript::{CodeRestoreRequest, restore_error};
use zuse_protocol::code_restore::{CodeRestorePreview, RestoreChange, RestoredCode};

pub(super) struct CodeRestoreFlow {
    request: CodeRestoreRequest,
    /// Where the chat's files are. Kept, so what the question lists is what
    /// gets restored even if the app shows another computer by then.
    route: Option<Route>,
    stage: Stage,
    /// The question is on screen. An Undo stays quiet until it needs one.
    shown: bool,
    /// Keeps the request running; dropping the flow drops its answer.
    _task: Option<Task<()>>,
}

#[derive(Clone)]
struct Route {
    engine: crate::state::EngineHandle,
    params: serde_json::Value,
}

enum Stage {
    Checking,
    Ready(CodeRestorePreview),
    Restoring(CodeRestorePreview),
    Failed(SharedString),
}

/// The question's text, from the engine's facts.
fn description(request: &CodeRestoreRequest, preview: &CodeRestorePreview, cx: &App) -> String {
    let count = preview.files.len();
    if count == 0 {
        tr(cx, msg::native::code_restore_nothing)
    } else if request.undo {
        tr(cx, |l| {
            msg::native::code_restore_undo_files_plural(l, count)
        })
    } else {
        tr(cx, |l| msg::native::code_restore_files_plural(l, count))
    }
}

/// "a, b, c and 4 more".
fn listed(paths: &[&str], cx: &App) -> String {
    let named = paths[..paths.len().min(3)].join(", ");
    match paths.len().saturating_sub(3) {
        0 => named,
        more => tr(cx, |l| msg::native::code_restore_more(l, more, named)),
    }
}

fn notes(preview: &CodeRestorePreview, cx: &App) -> Vec<String> {
    let mut notes = Vec::new();
    let outside: Vec<&str> = preview
        .files
        .iter()
        .filter(|file| file.outside)
        .map(|file| file.path.as_str())
        .collect();
    if !outside.is_empty() {
        let files = listed(&outside, cx);
        notes.push(tr(cx, |l| msg::native::code_restore_outside(l, files)));
    }
    // Facts about the files that go back; without any, only what stays counts.
    if !preview.files.is_empty() {
        if let Some(branch) = &preview.branch_then {
            let branch = branch.as_str();
            notes.push(tr(cx, |l| msg::native::code_restore_branch(l, branch)));
        }
        if preview.commits_kept {
            notes.push(tr(cx, msg::native::code_restore_commits));
        }
    }
    let left: Vec<&str> = preview.left_alone.iter().map(String::as_str).collect();
    if !left.is_empty() {
        let files = listed(&left, cx);
        notes.push(tr(cx, |l| msg::native::code_restore_left(l, files)));
    }
    notes
}

fn code_restore_route(request: &CodeRestoreRequest, state: &AppState) -> Option<Route> {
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
    let engine = state.engine().cloned()?;
    Some(Route { engine, params })
}

impl ChatSurface {
    /// Ask what restoring would change. An Undo that would only take back
    /// the restore goes straight ahead. `state` is the transcript's own: a
    /// cloud chat's reaches its computer.
    pub(super) fn open_code_restore(
        &mut self,
        request: CodeRestoreRequest,
        state: &Entity<AppState>,
        cx: &mut Context<Self>,
    ) {
        let restoring = |flow: &CodeRestoreFlow| matches!(flow.stage, Stage::Restoring(_));
        if self.chat.code_restore.as_ref().is_some_and(restoring) {
            return;
        }
        let shown = !request.undo;
        let Some(route) = code_restore_route(&request, state.read(cx)) else {
            return self.fail_code_restore(request, "Engine is not connected.".into(), cx);
        };
        let asked = request.clone();
        let Route { engine, params } = route.clone();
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
            route: Some(route),
            stage: Stage::Checking,
            shown,
            _task: Some(task),
        });
        cx.notify();
    }

    fn fail_code_restore(
        &mut self,
        request: CodeRestoreRequest,
        reason: SharedString,
        cx: &mut Context<Self>,
    ) {
        self.chat.code_restore = Some(CodeRestoreFlow {
            request,
            route: None,
            stage: Stage::Failed(reason),
            shown: true,
            _task: None,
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
        let Some(route) = flow.route.clone() else {
            return;
        };
        let (request, preview, shown) = (flow.request.clone(), preview.clone(), flow.shown);
        if preview.files.is_empty() {
            self.chat.code_restore = None;
            cx.notify();
            return;
        }
        let Route { engine, mut params } = route.clone();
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
            route: Some(route),
            stage: Stage::Restoring(preview),
            shown,
            _task: Some(task),
        });
        cx.notify();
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
        let title = if matches!(flow.stage, Stage::Failed(_)) {
            tr(cx, msg::native::code_restore_failed_title)
        } else if request.undo {
            tr(cx, msg::native::code_restore_undo_title)
        } else {
            tr(cx, msg::native::code_restore_title)
        };
        let (preview, body) = match &flow.stage {
            Stage::Checking => (None, tr(cx, msg::native::code_restore_checking)),
            Stage::Failed(reason) => (None, reason.to_string()),
            Stage::Ready(preview) | Stage::Restoring(preview) => {
                (Some(preview), description(request, preview, cx))
            }
        };
        let restoring = matches!(flow.stage, Stage::Restoring(_));
        // Nothing left to confirm: the one button closes.
        let done = matches!(flow.stage, Stage::Failed(_))
            || preview.is_some_and(|preview| preview.files.is_empty());
        let action = (!done).then(|| {
            if request.undo {
                tr(cx, msg::native::code_restore_undo)
            } else {
                tr(cx, msg::native::code_restore_confirm)
            }
        });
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
                            RestoreChange::Restored => tr(cx, msg::native::code_restore_change),
                            RestoreChange::Removed => tr(cx, msg::native::code_restore_delete),
                            RestoreChange::BroughtBack => tr(cx, msg::native::code_restore_add),
                        };
                        let path = SharedString::from(file.path.clone());
                        // Name first, as in the Changes pane: the end of a
                        // long path is what tells two rows apart.
                        let (folder, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
                        let (folder, name) = (folder.to_owned(), name.to_owned());
                        div()
                            .h(px(24.0))
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .text_size(crate::typography::text_xs())
                            .child(
                                div()
                                    .id(SharedString::from(format!("code-restore-{path}")))
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .gap(px(8.0))
                                    .font_family(theme.font_mono.clone())
                                    .text_color(theme.text)
                                    .tip(path.clone())
                                    .child(div().flex_none().child(name))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(theme.text_muted)
                                            .child(folder),
                                    ),
                            )
                            .child(div().flex_none().text_color(theme.text_muted).child(change))
                    }))
            });
        let notes = preview
            .map(|preview| notes(preview, cx))
            .unwrap_or_default();
        let close = if done {
            tr(cx, msg::common::close)
        } else {
            tr(cx, msg::common::cancel)
        };
        let card = popover::dialog_card(&theme)
            .w(px(440.0))
            .debug_selector(|| "code-restore-dialog".into())
            .child(popover::dialog_title(&theme, &title))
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
                        popover::btn_primary(&theme, &action)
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
