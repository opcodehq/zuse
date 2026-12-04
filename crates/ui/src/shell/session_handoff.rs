//! Prepare an existing conversation for handoff, without promising cloud resume.
use super::session_info::{action_row, row_glyph};
use super::*;
use zuse_protocol::handoff::{EXPORT, Exported};

#[derive(Default)]
pub(super) struct Handoff {
    task: Option<Task<()>>,
    chat: Option<String>,
    result: Option<Result<Exported, String>>,
}

impl Shell {
    pub(super) fn render_session_handoff(
        &mut self,
        chat: &zuse_protocol::Chat,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = self.state.read(cx);
        let connected = matches!(state.connection, ConnectionStatus::Ready);
        let busy = |session: &&zuse_protocol::Session| {
            session.device_id == chat.device_id
                && matches!(
                    session.status,
                    zuse_protocol::SessionStatus::Working
                        | zuse_protocol::SessionStatus::AwaitingInput
                )
        };
        let running = state.sessions.iter().any(|session| busy(&session));
        // A new turn in this chat makes an earlier checkpoint stale.
        if state
            .sessions
            .iter()
            .filter(busy)
            .any(|session| session.chat_id == chat.id)
            && self.session_handoff.chat.as_deref() == Some(chat.id.as_str())
            && matches!(self.session_handoff.result, Some(Ok(_)))
        {
            self.session_handoff.result = None;
        }
        let preparing = self.session_handoff.task.is_some();
        let disabled = preparing || running || !connected || chat.archived;
        let current = self.session_handoff.chat.as_deref() == Some(chat.id.as_str());
        let result = current
            .then_some(self.session_handoff.result.as_ref())
            .flatten();
        // The row itself confirms a finished checkpoint; hovering explains it.
        let prepared = !preparing && matches!(result, Some(Ok(_)));
        let label = if preparing && current {
            "Preparing handoff…"
        } else if prepared {
            "Handoff prepared"
        } else {
            "Prepare handoff"
        };
        let (detail, error) = match result {
            _ if preparing && !current => (
                "Another chat’s checkpoint is being prepared.".to_owned(),
                false,
            ),
            _ if running => (
                "Wait until no chat on this computer is running.".to_owned(),
                false,
            ),
            _ if !connected => ("Reconnect to prepare this chat.".to_owned(), false),
            Some(Ok(exported)) => (prepared_detail(exported.size_bytes), false),
            Some(Err(error)) => (error.clone(), true),
            None if preparing && current => (
                "Saving this chat’s history and project files…".to_owned(),
                false,
            ),
            None => (
                "Creates a local checkpoint. Cloud transfer and resume are not available yet."
                    .to_owned(),
                false,
            ),
        };
        let chat_id = chat.id.clone();
        action_row(theme, "session-info-handoff")
            .debug_selector(|| "session-info-handoff".into())
            .role(gpui::Role::Button)
            .aria_label(label)
            .aria_description(detail.clone())
            .tip(detail)
            .when(error, |row| row.text_color(theme.danger))
            .when(disabled, |row| row.opacity(0.5).cursor_default())
            .when(!disabled, |row| {
                row.on_click(cx.listener(move |this, _, _, cx| {
                    this.prepare_session_handoff(&chat_id, cx);
                }))
            })
            .child(popover::picker_icon_slot(row_glyph(
                if prepared { icons::CHECK } else { icons::CLOUD },
                theme,
            )))
            .child(label)
            .into_any_element()
    }

    fn prepare_session_handoff(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        if self.session_handoff.task.is_some() {
            return;
        }
        let state = self.state.read(cx);
        let Some(chat) = state.chats.iter().find(|chat| chat.id == chat_id) else {
            return;
        };
        if chat.archived || state.local_device_id.as_deref() != Some(chat.device_id.as_str()) {
            return;
        }
        let Some(engine) = state.engine().cloned() else {
            return;
        };
        let chat_id = chat_id.to_owned();
        self.session_handoff.chat = Some(chat_id.clone());
        self.session_handoff.result = None;
        self.session_handoff.task = Some(cx.spawn(async move |this, cx| {
            let result = match engine
                .client()
                .call(EXPORT, serde_json::json!({"chatId":chat_id}))
                .await
            {
                Ok(value) => serde_json::from_value::<Exported>(value).map_err(|_| {
                    "The computer returned an invalid checkpoint. Try again.".to_owned()
                }),
                Err(zuse_rpc::RpcError::UnknownMethod(_)) => {
                    Err("Update Zuse on this computer to prepare handoffs.".to_owned())
                }
                Err(error) => Err(error.to_string()),
            };
            let _ = this.update(cx, |shell, cx| {
                shell.session_handoff.result = Some(result);
                shell.session_handoff.task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }
}

/// Tooltip for a finished checkpoint: how much was saved and what is next.
fn prepared_detail(size_bytes: usize) -> String {
    let size = if size_bytes < 1024 * 1024 {
        format!("{} KB", size_bytes.div_ceil(1024))
    } else {
        format!("{:.1} MB", size_bytes as f64 / (1024. * 1024.))
    };
    format!(
        "Checkpoint saved on this computer ({size}). Prepare again after more changes. Cloud transfer and resume are not available yet."
    )
}

#[cfg(test)]
mod tests {
    use super::prepared_detail;

    #[test]
    fn prepared_detail_reports_the_checkpoint_size() {
        assert!(prepared_detail(1769).starts_with("Checkpoint saved on this computer (2 KB)."));
        assert!(prepared_detail(20 * 1024 * 1024 - 1).contains("(20.0 MB)"));
    }
}
