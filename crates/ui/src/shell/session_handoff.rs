//! Prepare an existing conversation for handoff, without promising cloud
//! resume. Other chats never hold it back unless they work in the same
//! folder; a running turn of this chat is stopped first.
use super::session_info::{action_row, row_glyph};
use super::*;
use zuse_engine::rpc::handoff::same_folder;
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
        let busy = |chat_id: &str| {
            state.sessions.iter().any(|session| {
                session.chat_id == chat_id
                    && matches!(
                        session.status,
                        zuse_protocol::SessionStatus::Working
                            | zuse_protocol::SessionStatus::AwaitingInput
                    )
            })
        };
        // This chat's own turn is stopped by the handoff; only a chat working
        // in the same folder holds it back (the engine checks the worktree).
        let running = busy(&chat.id);
        let blocked_by = state
            .chats
            .iter()
            .find(|other| {
                other.id != chat.id
                    && other.device_id == chat.device_id
                    && !other.archived
                    && shares_folder(other.cwd.as_deref(), chat.cwd.as_deref())
                    && busy(&other.id)
            })
            .map(|other| {
                other
                    .title
                    .clone()
                    .filter(|title| !title.trim().is_empty())
                    .unwrap_or_else(|| "Another chat".into())
            });
        let preparing = self.session_handoff.task.is_some();
        let current = self.session_handoff.chat.as_deref() == Some(chat.id.as_str());
        // A new turn in this chat makes an earlier checkpoint stale.
        if running && current && !preparing && matches!(self.session_handoff.result, Some(Ok(_))) {
            self.session_handoff.result = None;
        }
        let disabled = preparing || blocked_by.is_some() || !connected || chat.archived;
        let result = current
            .then_some(self.session_handoff.result.as_ref())
            .flatten();
        // The row itself confirms a finished checkpoint; hovering explains it.
        let prepared = !preparing && matches!(result, Some(Ok(_)));
        let label = if preparing && current && running {
            "Stopping this turn…"
        } else if preparing && current {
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
            _ if blocked_by.is_some() && !preparing => (
                same_folder(blocked_by.as_deref().unwrap_or_default()),
                false,
            ),
            _ if !connected => ("Reconnect to prepare this chat.".to_owned(), false),
            Some(Ok(exported)) => (prepared_detail(exported.size_bytes), false),
            Some(Err(error)) => (error.clone(), true),
            None if preparing && current && running => (
                "Stopping this turn before saving the checkpoint…".to_owned(),
                false,
            ),
            None if preparing && current => (
                "Saving this chat’s history and project files…".to_owned(),
                false,
            ),
            None if running => (
                "Stops this turn and saves a local checkpoint. Cloud transfer and resume are not available yet."
                    .to_owned(),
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

    #[cfg(feature = "browser-fixture")]
    /// Review fixture: the selected chat runs a turn in a Git project and
    /// its environment card is open, optionally while a handoff stops it.
    pub(super) fn fixture_running_handoff(&mut self, stopping: bool, cx: &mut Context<Self>) {
        let selected = self.state.update(cx, |state, cx| {
            let chat = state.selected_chat.clone()?;
            let row = state.chats.iter().find(|row| row.id == chat)?.clone();
            for space in &mut state.spaces {
                if Some(&space.id) == row.space_id.as_ref() {
                    space.git_detected = true;
                }
            }
            let now = chrono::Utc::now();
            state.sessions.retain(|session| session.chat_id != chat);
            state.sessions.push(zuse_protocol::Session {
                last_completed_turn_automatic: false,
                last_completed_turn_at: None,
                last_urgent_at: None,
                last_completed_turn: None,
                awaiting_input: Default::default(),
                running_subagents: 0,
                background_tasks: Vec::new(),
                notice: None,
                chat_id: chat.clone(),
                device_id: row.device_id.clone(),
                status: zuse_protocol::SessionStatus::Working,
                started_at: Some(now),
                updated_at: now,
            });
            cx.notify();
            Some(chat)
        });
        if stopping {
            self.session_handoff.chat = selected;
            self.session_handoff.result = None;
            self.session_handoff.task = Some(Task::ready(()));
        }
        self.session_info_overlay = true;
        cx.notify();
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

/// One chat's folder holds the other's, so an agent in it can write files a
/// checkpoint reads. The engine decides by Git worktree; this mirrors it for
/// folders the UI can compare.
fn shares_folder(a: Option<&str>, b: Option<&str>) -> bool {
    let (Some(a), Some(b)) = (a, b) else {
        return false;
    };
    let (a, b) = (std::path::Path::new(a), std::path::Path::new(b));
    a.starts_with(b) || b.starts_with(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_chats_in_the_same_folder_hold_a_handoff_back() {
        assert!(shares_folder(Some("/code/app"), Some("/code/app")));
        assert!(shares_folder(Some("/code/app/web"), Some("/code/app")));
        assert!(shares_folder(Some("/code/app"), Some("/code/app/web")));
        assert!(!shares_folder(Some("/code/app"), Some("/code/app-2")));
        assert!(!shares_folder(
            Some("/code/app/.zuse/worktrees/a"),
            Some("/code/other")
        ));
        assert!(!shares_folder(None, Some("/code/app")));
        assert_eq!(
            same_folder("Fix login"),
            "“Fix login” is working in the same folder."
        );
    }
}
