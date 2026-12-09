//! Hand off a chat of this computer: its environment card's Hand off row
//! opens the destinations beside the card (Cloud today); the engine moves
//! the chat (`MoveChatToCloud`) and reports its steps here. A chat that
//! moved reads "Moved to Cloud" (opens the cloud chat) with Move back,
//! which brings it to this computer through the cloud chat's own handoff
//! (`MoveCloudChat`). Other chats never hold a handoff back unless they
//! work in the same folder; a running turn of this chat is stopped first.
use super::cloud_conversation::handoff::{destinations, stage_label};
use super::session_info::{action_row, row_glyph, row_meta};
use super::*;
use gpui::{Bounds, Pixels};
use zuse_engine::rpc::handoff::same_folder;
use zuse_protocol::handoff::{
    LOCAL_CHAT_MOVE, LocalMove, MOVE_CHAT_TO_CLOUD, MOVE_CLOUD_CHAT, MoveProgress, MoveStage,
};

/// The card's handoff: the destinations menu, a move underway and where
/// chats of this computer moved.
#[derive(Default)]
pub(super) struct Handoff {
    /// The destinations beside the card are open.
    pub(super) menu_open: bool,
    row_bounds: Option<Bounds<Pixels>>,
    /// The chat the running (or last) move is for.
    chat: Option<String>,
    run: Option<Task<()>>,
    progress: Option<MoveProgress>,
    /// Moving back rather than to the cloud.
    back: bool,
    error: Option<String>,
    read: Option<Task<()>>,
    /// Review fixture: Cloud is offered without a signed-in account.
    #[cfg(feature = "browser-fixture")]
    fixture_cloud: bool,
}

/// What the Hand off row says while a move runs.
fn running_label(progress: Option<&MoveProgress>, back: bool, stopping: bool) -> String {
    let stage = progress.map_or(MoveStage::Preparing, |p| p.stage);
    if stopping && stage == MoveStage::Preparing && !back {
        return "Stopping this turn…".into();
    }
    let place = if back { "this device" } else { "Cloud" };
    format!("{} {place}", stage_label(stage))
}

/// The card's rows for a chat that moved: where it went and the way back.
#[derive(Debug, PartialEq, Eq)]
enum Moved {
    /// "Moved to Cloud" and Move back.
    Away { name: String },
    /// Moved back: the chat here that continues it.
    Back { chat: String },
    /// Still moving (another window started it, or a restart).
    Moving { name: String },
}

fn moved(entry: &LocalMove) -> Moved {
    match (&entry.returned_chat_id, entry.moving) {
        (Some(chat), _) => Moved::Back { chat: chat.clone() },
        (None, true) => Moved::Moving {
            name: entry.destination_name.clone(),
        },
        (None, false) => Moved::Away {
            name: entry.destination_name.clone(),
        },
    }
}

impl ChatSurface {
    pub(super) fn render_session_handoff(
        &mut self,
        chat: &zuse_protocol::Chat,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        self.read_chat_move(&chat.id, cx);
        let running = self.chat.session_handoff.run.is_some();
        let current = self.chat.session_handoff.chat.as_deref() == Some(chat.id.as_str());
        if !(running && current)
            && let Some(Some(entry)) = self.state.read(cx).chat_moves.get(&chat.id).cloned()
        {
            return self.render_moved_rows(chat, &entry, theme, cx);
        }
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
        let turn_running = busy(&chat.id);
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
        if running && current {
            // The move's progress, in place of the row.
            let label = running_label(
                self.chat.session_handoff.progress.as_ref(),
                self.chat.session_handoff.back,
                turn_running,
            );
            return vec![
                action_row(theme, "session-info-handoff")
                    .debug_selector(|| "session-info-handoff".into())
                    .cursor_default()
                    .child(popover::picker_icon_slot(row_glyph(icons::CLOUD, theme)))
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .child(row_meta(theme).child(crate::loaders::mini_mono_spinner(
                        "session-info-handoff-spinner",
                        2.,
                        theme.text_muted,
                        cx.entity_id(),
                        cx,
                    )))
                    .into_any_element(),
            ];
        }
        let error = current
            .then(|| self.chat.session_handoff.error.clone())
            .flatten();
        let disabled = running || !connected || chat.archived;
        let open = self.chat.session_handoff.menu_open && !disabled;
        let tip: SharedString = match &error {
            Some(error) => error.clone().into(),
            None if running => "Another chat is being handed off.".into(),
            None if !connected => "Reconnect to hand off this chat.".into(),
            None => "Move this chat and its changes".into(),
        };
        let entity = cx.entity().downgrade();
        let mut row = action_row(theme, "session-info-handoff")
            .debug_selector(|| "session-info-handoff".into())
            .relative()
            .role(gpui::Role::Button)
            .aria_label("Hand off")
            .aria_expanded(open)
            .when(open, |row| row.bg(theme.ink(0.06)))
            .when(disabled, |row| row.opacity(0.5).cursor_default())
            .when(!open, |row| row.tip(tip))
            .when(!disabled, |row| {
                row.on_click(cx.listener(move |this, _, _, cx| {
                    this.chat.summary_pr.menu_open = false;
                    this.chat.session_handoff.menu_open = !open;
                    cx.notify();
                }))
            })
            .child(
                gpui::canvas(
                    move |bounds, _, cx| {
                        let _ = entity.update(cx, |this, _| {
                            this.chat.session_handoff.row_bounds = Some(bounds);
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(popover::picker_icon_slot(row_glyph(icons::CLOUD, theme)))
            .child(div().flex_1().min_w_0().truncate().child("Hand off"))
            .child(
                row_meta(theme)
                    .when(error.is_some(), |meta| {
                        meta.child(div().size(px(6.)).rounded_full().bg(theme.danger))
                    })
                    .child(popover::submenu_chevron(theme)),
            );
        if open {
            let menu = self.render_handoff_destinations(chat, turn_running, blocked_by, theme, cx);
            row = row.child(popover::nested_menu(
                "session-info-handoff-menu",
                menu,
                true,
            ));
        }
        vec![row.into_any_element()]
    }

    /// The destinations beside the card: Cloud, with why it can't take the
    /// chat when it can't.
    fn render_handoff_destinations(
        &mut self,
        chat: &zuse_protocol::Chat,
        turn_running: bool,
        blocked_by: Option<String>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let request = self.cloud_handoff_request(chat, cx);
        let refusal = match (&blocked_by, &request) {
            (Some(title), _) => Some(same_folder(title)),
            (None, Err(reason)) => Some(reason.clone()),
            (None, Ok(_)) => None,
        };
        let tip = refusal.clone().unwrap_or_else(|| {
            if turn_running {
                "Stop this turn and move this chat and its changes to a new cloud computer".into()
            } else {
                "Move this chat and its changes to a new cloud computer".into()
            }
        });
        let chat_id = chat.id.clone();
        let enabled = refusal.is_none();
        let cloud = popover::menu_row(theme, false, "session-info-handoff-cloud")
            .id("session-info-handoff-cloud")
            .debug_selector(|| "session-info-handoff-cloud".into())
            .text_size(crate::typography::text_xs())
            .role(gpui::Role::Button)
            .aria_label("Cloud")
            .aria_description(tip.clone())
            .tip(tip)
            .opacity(if enabled { 1. } else { 0.45 })
            .child(
                icon(icons::CLOUD)
                    .size(px(14.))
                    .text_color(theme.text_muted),
            )
            .child(div().flex_1().min_w_0().truncate().child("Cloud"))
            .when(enabled, |row| {
                row.on_click(cx.listener(move |this, _, _, cx| {
                    this.chat.session_handoff.menu_open = false;
                    this.start_move_to_cloud(&chat_id, cx);
                }))
            });
        popover::popover_card(theme)
            .w(px(200.))
            .flex()
            .flex_col()
            .on_mouse_down_out(cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                // A press on the Hand off row toggles the menu itself.
                let on_row = this
                    .chat
                    .session_handoff
                    .row_bounds
                    .is_some_and(|bounds| bounds.contains(&event.position));
                if !on_row && this.chat.session_handoff.menu_open {
                    this.chat.session_handoff.menu_open = false;
                    cx.notify();
                }
            }))
            .child(cloud)
            .into_any_element()
    }

    /// The new computer's request for moving `chat` to the cloud, or why
    /// it can't move.
    fn cloud_handoff_request(
        &mut self,
        chat: &zuse_protocol::Chat,
        cx: &mut Context<Self>,
    ) -> Result<serde_json::Value, String> {
        #[cfg(feature = "browser-fixture")]
        if self.chat.session_handoff.fixture_cloud {
            return Ok(serde_json::json!({}));
        }
        let space = chat.space_id.as_ref().and_then(|id| {
            self.state
                .read(cx)
                .spaces
                .iter()
                .find(|space| &space.id == id)
                .cloned()
        });
        let config = chat.config.clone();
        let pickers = self.chat.composer.read(cx).pickers().clone();
        pickers.update(cx, |pickers, cx| {
            pickers.cloud_handoff_request(space.as_ref(), config.as_ref(), cx)
        })
    }

    /// Rows for a chat that moved: where it is now, and the way back.
    fn render_moved_rows(
        &mut self,
        chat: &zuse_protocol::Chat,
        entry: &LocalMove,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        match moved(entry) {
            Moved::Moving { name } => vec![
                action_row(theme, "session-info-handoff")
                    .debug_selector(|| "session-info-handoff".into())
                    .cursor_default()
                    .child(popover::picker_icon_slot(row_glyph(icons::CLOUD, theme)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(format!("Moving to {name}…")),
                    )
                    .into_any_element(),
            ],
            Moved::Back { chat: back } => vec![
                action_row(theme, "session-info-handoff-back")
                    .debug_selector(|| "session-info-handoff-back".into())
                    .tip("Continued in a new chat on this device")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_session_info_overlay(cx);
                        this.show_front(front_conversation::Front::Local(back.clone()), cx);
                    }))
                    .child(popover::picker_icon_slot(row_glyph(icons::LAPTOP, theme)))
                    .child(div().flex_1().min_w_0().truncate().child("Moved back"))
                    .into_any_element(),
            ],
            Moved::Away { name } => {
                let workspace = entry.workspace_id.clone();
                let error = (self.chat.session_handoff.chat.as_deref() == Some(chat.id.as_str()))
                    .then(|| self.chat.session_handoff.error.clone())
                    .flatten();
                let connected = matches!(self.state.read(cx).connection, ConnectionStatus::Ready);
                let running = self.chat.session_handoff.run.is_some();
                let chat_id = chat.id.clone();
                let moved_row = action_row(theme, "session-info-handoff-moved")
                    .debug_selector(|| "session-info-handoff-moved".into())
                    .tip(format!("This chat continues in {name}. Open it there."))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_session_info_overlay(cx);
                        this.open_cloud_workspace(&workspace, cx);
                    }))
                    .child(popover::picker_icon_slot(row_glyph(icons::CLOUD, theme)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(format!("Moved to {name}")),
                    )
                    .child(
                        row_meta(theme).child(
                            icon(icons::ARROW_UP_RIGHT)
                                .size(px(12.))
                                .text_color(theme.text_muted),
                        ),
                    );
                let disabled = running || !connected;
                let back_row = action_row(theme, "session-info-handoff-move-back")
                    .debug_selector(|| "session-info-handoff-move-back".into())
                    .role(gpui::Role::Button)
                    .aria_label("Move back")
                    .tip(match &error {
                        Some(error) => error.clone(),
                        None if !connected => "Reconnect to move this chat back.".into(),
                        None => format!("Bring this chat and its changes back from {name}"),
                    })
                    .when(disabled, |row| row.opacity(0.5).cursor_default())
                    .when(!disabled, |row| {
                        row.on_click(cx.listener(move |this, _, _, cx| {
                            this.start_move_back(&chat_id, cx);
                        }))
                    })
                    .child(popover::picker_icon_slot(row_glyph(icons::LAPTOP, theme)))
                    .child(div().flex_1().min_w_0().truncate().child("Move back"))
                    .when(error.is_some(), |row| {
                        row.child(
                            row_meta(theme)
                                .child(div().size(px(6.)).rounded_full().bg(theme.danger)),
                        )
                    });
                vec![moved_row.into_any_element(), back_row.into_any_element()]
            }
        }
    }

    /// Read once per chat where it moved, while it or its card shows.
    pub(super) fn read_chat_move(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        if self.chat.session_handoff.read.is_some()
            || self.state.read(cx).chat_moves.contains_key(chat_id)
        {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let chat_id = chat_id.to_owned();
        self.chat.session_handoff.read = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(LOCAL_CHAT_MOVE, serde_json::json!({ "chatId": chat_id }))
                .await;
            let _ = this.update(cx, |shell, cx| {
                shell.chat.session_handoff.read = None;
                // Older engines don't know the method: nothing moved.
                let entry = result
                    .ok()
                    .and_then(|value| serde_json::from_value::<Option<LocalMove>>(value).ok())
                    .flatten();
                shell.state.update(cx, |state, cx| {
                    state.chat_moves.insert(chat_id, entry);
                    cx.notify();
                });
                cx.notify();
            });
        }));
    }

    fn start_move_to_cloud(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        if self.chat.session_handoff.run.is_some() {
            return;
        }
        let state = self.state.read(cx);
        let Some(chat) = state.chats.iter().find(|chat| chat.id == chat_id).cloned() else {
            return;
        };
        if chat.archived || state.local_device_id.as_deref() != Some(chat.device_id.as_str()) {
            return;
        }
        let (Some(account), organization) = (
            state.cloud_user_id().map(str::to_owned),
            state.cloud_organization_id().map(str::to_owned),
        ) else {
            return;
        };
        // The move runs where the chat lives; the account it moves into is
        // this computer's (the expected account above comes from it).
        let Some(engine) = crate::computers::serving_engine(state, cx) else {
            return;
        };
        let Ok(create) = self.cloud_handoff_request(&chat, cx) else {
            return;
        };
        let params = serde_json::json!({
            "chatId": chat_id,
            "expectedAccountId": account,
            "expectedOrganizationId": organization,
            "requestId": uuid::Uuid::new_v4().to_string(),
            "create": create,
        });
        self.run_handoff(chat_id, false, engine, MOVE_CHAT_TO_CLOUD, params, cx);
    }

    fn start_move_back(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        if self.chat.session_handoff.run.is_some() {
            return;
        }
        let Some(Some(entry)) = self.state.read(cx).chat_moves.get(chat_id).cloned() else {
            return;
        };
        let state = self.state.read(cx);
        let Some(engine) = crate::computers::serving_engine(state, cx) else {
            return;
        };
        let hostname = gethostname::gethostname().into_string().ok();
        let here = destinations(
            &state.devices,
            state.local_device_id.as_deref(),
            hostname.as_deref(),
            chrono::Utc::now(),
        )
        .into_iter()
        .next()
        .map(|destination| destination.name)
        .unwrap_or_else(|| "This device".into());
        let params = serde_json::json!({
            "workspaceId": entry.workspace_id,
            "sessionId": entry.session_id,
            "expectedAccountId": entry.expected_account_id,
            "expectedOrganizationId": entry.expected_organization_id,
            "destinationName": here,
            "requestId": uuid::Uuid::new_v4().to_string(),
        });
        self.run_handoff(chat_id, true, engine, MOVE_CLOUD_CHAT, params, cx);
    }

    /// Follow one move's steps on the card. Done: a move to the cloud opens
    /// the cloud chat, a move back the chat that continues it here.
    fn run_handoff(
        &mut self,
        chat_id: &str,
        back: bool,
        engine: crate::state::EngineHandle,
        method: &'static str,
        params: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        let chat_id = chat_id.to_owned();
        let handoff = &mut self.chat.session_handoff;
        handoff.chat = Some(chat_id.clone());
        handoff.back = back;
        handoff.error = None;
        handoff.progress = Some(MoveProgress::at(MoveStage::Preparing));
        handoff.run = Some(cx.spawn(async move |this, cx| {
            let mut last: Option<MoveProgress> = None;
            let failure = match engine.client().subscribe_checked(method, params).await {
                Ok(mut stream) => {
                    while let Some(item) = stream.recv().await {
                        let Ok(progress) = serde_json::from_value::<MoveProgress>(item) else {
                            continue;
                        };
                        last = Some(progress.clone());
                        if this
                            .update(cx, |this, cx| {
                                this.chat.session_handoff.progress = Some(progress);
                                cx.notify();
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                    None
                }
                Err(zuse_rpc::RpcError::UnknownMethod(_)) => {
                    Some("Update Zuse on this computer to hand off chats.".to_owned())
                }
                Err(error) => Some(error.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                // Read again where the chat is now.
                this.state.update(cx, |state, _| {
                    state.chat_moves.remove(&chat_id);
                });
                let handoff = &mut this.chat.session_handoff;
                handoff.run = None;
                handoff.progress = None;
                match (failure, last) {
                    (None, Some(done)) if done.stage == MoveStage::Done => {
                        this.close_session_info_overlay(cx);
                        if back {
                            if let Some(local) = done.chat_id {
                                this.show_front(front_conversation::Front::Local(local), cx);
                            }
                        } else if let Some(workspace) = done.workspace_id {
                            this.open_cloud_workspace(&workspace, cx);
                        }
                    }
                    (None, Some(failed)) if failed.stage == MoveStage::Failed => {
                        handoff.error = failed.error.or(Some("Hand off failed.".into()));
                    }
                    (Some(error), _) => handoff.error = Some(error),
                    _ => {
                        handoff.error = Some(
                            "The connection closed. Open the card again to check the chat.".into(),
                        );
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    #[cfg(feature = "browser-fixture")]
    /// Review fixture: the selected chat runs a turn in a Git project and
    /// its environment card is open. `variant`: `stopping` shows the
    /// handoff stopping it, `cloud` the destinations beside the card,
    /// `moved` the chat after it moved to Cloud.
    pub(super) fn fixture_running_handoff(&mut self, variant: &str, cx: &mut Context<Self>) {
        let moved = variant == "moved";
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
            if !moved {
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
            }
            cx.notify();
            Some(chat)
        });
        let handoff = &mut self.chat.session_handoff;
        handoff.fixture_cloud = true;
        match variant {
            "stopping" => {
                handoff.chat = selected;
                handoff.progress = Some(MoveProgress::at(MoveStage::Preparing));
                handoff.run = Some(Task::ready(()));
            }
            "cloud" => handoff.menu_open = true,
            "moved" => {
                if let Some(chat) = selected {
                    self.state.update(cx, |state, _| {
                        state.chat_moves.insert(
                            chat,
                            Some(LocalMove {
                                handoff_id: "handoff_fixture".into(),
                                workspace_id: "workspace-fixture".into(),
                                session_id: "session-fixture".into(),
                                destination_name: "Cloud".into(),
                                moved_at: 0,
                                expected_account_id: "account".into(),
                                expected_organization_id: None,
                                returned_chat_id: None,
                                moving: false,
                            }),
                        );
                    });
                }
            }
            _ => {}
        }
        self.chat.session_info_overlay = true;
        cx.notify();
    }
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

/// The window's calls into its chat area (see `Shell::with_chat`).
impl Shell {
    #[cfg(feature = "browser-fixture")]
    pub(super) fn fixture_running_handoff(&mut self, variant: &str, cx: &mut Context<Self>) {
        self.with_chat(cx, |chat, cx| chat.fixture_running_handoff(variant, cx))
    }

    pub(super) fn read_chat_move(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        self.with_chat(cx, |chat, cx| chat.read_chat_move(chat_id, cx))
    }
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

    fn entry() -> LocalMove {
        LocalMove {
            handoff_id: "handoff_a".into(),
            workspace_id: "ws".into(),
            session_id: "s".into(),
            destination_name: "Cloud".into(),
            moved_at: 1,
            expected_account_id: "account".into(),
            expected_organization_id: None,
            returned_chat_id: None,
            moving: false,
        }
    }

    #[test]
    fn a_moved_chat_reads_where_it_went_and_the_way_back() {
        assert_eq!(
            moved(&entry()),
            Moved::Away {
                name: "Cloud".into()
            }
        );
        let moving = LocalMove {
            moving: true,
            ..entry()
        };
        assert_eq!(
            moved(&moving),
            Moved::Moving {
                name: "Cloud".into()
            }
        );
        let back = LocalMove {
            returned_chat_id: Some("moved-1".into()),
            ..entry()
        };
        assert_eq!(
            moved(&back),
            Moved::Back {
                chat: "moved-1".into()
            }
        );
    }

    #[test]
    fn the_running_row_names_each_step_and_its_destination() {
        assert_eq!(running_label(None, false, true), "Stopping this turn…");
        assert_eq!(running_label(None, false, false), "Preparing… Cloud");
        let uploading = MoveProgress::at(MoveStage::Uploading);
        assert_eq!(
            running_label(Some(&uploading), false, true),
            "Uploading… Cloud"
        );
        assert_eq!(
            running_label(Some(&uploading), true, false),
            "Uploading… this device"
        );
    }
}
