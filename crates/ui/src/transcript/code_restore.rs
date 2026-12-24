//! A reply's Restore button, after Fork, and the row a restore leaves in the
//! transcript. The shell asks what would change and confirms it
//! (`shell/code_restore.rs`).
use super::*;
use crate::localization::message as tr;
use zuse_i18n::messages as msg;

/// What the person asked to restore.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeRestoreRequest {
    pub chat_id: String,
    /// A reply, or the row of the restore to undo.
    pub message_id: String,
    pub undo: bool,
}

/// The engine's own words, or a plain sentence when it predates this.
pub(crate) fn restore_error(error: impl std::fmt::Display, cx: &gpui::App) -> SharedString {
    let text = error.to_string();
    let lower = text.to_lowercase();
    if lower.contains("unknown method") || lower.contains("not supported") {
        tr(cx, msg::native::code_restore_old_device).into()
    } else {
        text.into()
    }
}

impl Transcript {
    /// The state this transcript reads: the app's, or a cloud chat's own.
    pub(crate) fn app_state(&self) -> &Entity<AppState> {
        &self.state
    }

    /// Only a chat in a Git folder has saved files to go back to.
    pub(super) fn can_restore_code(&self, chat_id: &str, cx: &gpui::App) -> bool {
        let state = self.state.read(cx);
        let Some(chat) = state.chats.iter().find(|chat| chat.id == chat_id) else {
            return false;
        };
        let space = chat.space_id.as_deref();
        !chat.archived
            && (chat.checkout_id.is_some()
                || state
                    .spaces
                    .iter()
                    .any(|row| Some(row.id.as_str()) == space && row.git_detected))
    }

    pub(super) fn restore_button(
        &self,
        entry_id: SharedString,
        chat_id: String,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fade_key = format!("restore-message-hover-{entry_id}");
        let label = tr(cx, msg::native::code_restore);
        let request = CodeRestoreRequest {
            chat_id,
            message_id: entry_id.to_string(),
            undo: false,
        };
        div()
            .id(SharedString::from(format!("restore-message-{entry_id}")))
            .debug_selector(|| "restore-message".into())
            .size(px(Theme::SPACE_MD * 2.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(Theme::CONTROL_RADIUS))
            .cursor_pointer()
            .role(gpui::Role::Button)
            .aria_label(label.clone())
            .bg(motion::hover_blend(
                &fade_key,
                gpui::transparent_black(),
                crate::theme::ink(0.08),
            ))
            .on_hover(motion::hover_listener(fade_key))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(TranscriptEvent::RestoreCode(request.clone()));
            }))
            .tip(label)
            .child(
                crate::icons::icon(crate::icons::RESTORE)
                    .size(px(14.0))
                    .text_color(theme.text_muted),
            )
            .into_any_element()
    }

    /// "Code restored to “…” · Undo", while the files it replaced are saved.
    pub(super) fn render_code_restored(
        &self,
        row: &Row,
        title: &SharedString,
        undone: bool,
        can_undo: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = if undone {
            tr(cx, msg::native::code_restore_undone)
        } else if title.is_empty() {
            tr(cx, msg::native::code_restore_done_untitled)
        } else {
            tr(cx, |l| msg::native::code_restore_done(l, title.as_ref()))
        };
        let chat_id = self.chat_id.clone().filter(|chat_id| {
            can_undo && self.doc_override.is_none() && self.can_restore_code(chat_id, cx)
        });
        let undo = chat_id.map(|chat_id| {
            let request = CodeRestoreRequest {
                chat_id,
                message_id: row.entry_id.to_string(),
                undo: true,
            };
            let text = tr(cx, msg::native::code_restore_undo);
            div()
                .id(SharedString::from(format!("undo-{}", row.id)))
                .debug_selector(|| "undo-code-restore".into())
                .role(gpui::Role::Button)
                .aria_label(text.clone())
                .cursor_pointer()
                .underline()
                .hover(|undo| undo.text_color(theme.text))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(TranscriptEvent::RestoreCode(request.clone()));
                }))
                .child(text)
        });
        labeled_rule(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(label)
                .children(undo)
                .into_any_element(),
            theme,
        )
    }
}
