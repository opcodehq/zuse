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
    LOCAL_CHAT_MOVE, LOCAL_CHAT_MOVES, LocalMove, MOVE_CHAT_TO_CLOUD, MOVE_CLOUD_CHAT,
    MoveProgress, MoveStage,
};

/// The card's handoff: the destinations menu, a move underway and where
/// chats of this computer moved.
#[derive(Default)]
pub(super) struct Handoff {
    /// The destinations beside the card are open.
    pub(super) menu_open: bool,
    row_bounds: Option<Bounds<Pixels>>,
    /// The chat the running (or last) move is for, with its computer: the
    /// move reads and writes that computer's chats when it ends, whichever
    /// computer's chat is in front by then.
    chat: Option<crate::computers::ChatRef>,
    run: Option<Task<()>>,
    progress: Option<MoveProgress>,
    /// Moving back rather than to the cloud.
    back: bool,
    error: Option<String>,
    read: Option<Task<()>>,
    /// Every moved chat of this computer was read once (`LocalChatMoves`),
    /// so the sidebar lists each moved chat once, where it continues.
    moves_read: Option<Task<()>>,
    moves_loaded: bool,
    /// Cloud computers a failed move started and deleted: their rows never
    /// show while the account's list catches up.
    discarded: std::collections::HashSet<String>,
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
        let current = self.chat.session_handoff.chat.as_ref() == Some(&self.chat_ref(&chat.id));
        if !(running && current)
            && let Some(Some(entry)) = self.source().read(cx).chat_moves.get(&chat.id).cloned()
        {
            return self.render_moved_rows(chat, &entry, theme, cx);
        }
        let state = self.source().read(cx);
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
            self.source()
                .read(cx)
                .spaces
                .iter()
                .find(|space| &space.id == id)
                .cloned()
        });
        let config = chat.config.clone();
        let pickers = self.chat.composer().read(cx).pickers().clone();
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
                        this.show_front(front_conversation::Front::Chat(back.clone()), cx);
                    }))
                    .child(popover::picker_icon_slot(row_glyph(icons::LAPTOP, theme)))
                    .child(div().flex_1().min_w_0().truncate().child("Moved back"))
                    .into_any_element(),
            ],
            Moved::Away { name } => {
                let workspace = entry.workspace_id.clone();
                let error = (self.chat.session_handoff.chat.as_ref()
                    == Some(&self.chat_ref(&chat.id)))
                .then(|| self.chat.session_handoff.error.clone())
                .flatten();
                let connected =
                    matches!(self.source().read(cx).connection, ConnectionStatus::Ready);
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
        if self.source().read(cx).chat_moves.contains_key(chat_id) {
            return;
        }
        self.reread_chat_move(chat_id, cx);
    }

    /// Read where `chat_id` (on the computer in front) moved, replacing
    /// what is shown once it answers.
    fn reread_chat_move(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        let computer = self.computer_key();
        self.reread_chat_move_on(&computer, chat_id, cx);
    }

    /// Read where `chat_id` on computer `computer` moved.
    fn reread_chat_move_on(&mut self, computer: &str, chat_id: &str, cx: &mut Context<Self>) {
        if self.chat.session_handoff.read.is_some() {
            return;
        }
        let Some(source) = self.source_for(computer) else {
            return;
        };
        let Some(engine) = source.read(cx).engine().cloned() else {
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
                source.update(cx, |state, cx| {
                    match result {
                        Ok(value) => {
                            let entry = serde_json::from_value::<Option<LocalMove>>(value)
                                .ok()
                                .flatten();
                            state.chat_moves.insert(chat_id, entry);
                        }
                        // Older engines don't know the method: nothing moved.
                        // A lost answer keeps what is shown.
                        Err(_) => {
                            state.chat_moves.entry(chat_id).or_insert(None);
                        }
                    }
                    cx.notify();
                });
                cx.notify();
            });
        }));
    }

    /// Read once where every chat of this computer moved, so a moved chat
    /// is listed once (as the chat it continues in) from the first frame.
    pub(super) fn read_chat_moves(&mut self, cx: &mut Context<Self>) {
        if self.chat.session_handoff.moves_loaded
            || self.chat.session_handoff.moves_read.is_some()
            || !matches!(
                self.local_state.read(cx).connection,
                ConnectionStatus::Ready
            )
        {
            return;
        }
        let Some(engine) = crate::computers::local_engine(cx) else {
            return;
        };
        self.chat.session_handoff.moves_read = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(LOCAL_CHAT_MOVES, serde_json::json!({}))
                .await;
            let _ = this.update(cx, |shell, cx| {
                shell.chat.session_handoff.moves_read = None;
                // Older engines don't list moves: each chat reads its own.
                shell.chat.session_handoff.moves_loaded = true;
                let Ok(value) = result else {
                    return;
                };
                let moves: std::collections::HashMap<String, LocalMove> =
                    serde_json::from_value(value).unwrap_or_default();
                shell.local_state.update(cx, |state, cx| {
                    apply_chat_moves(state, moves);
                    cx.notify();
                });
            });
        }));
    }

    /// Whether the cloud chat of `workspace` is a chat of this computer
    /// moving there (or one that failed to and is being deleted): the chat
    /// here keeps the only row until the move is done.
    pub(super) fn cloud_row_moving_in(&self, workspace: &str, cx: &App) -> bool {
        let handoff = &self.chat.session_handoff;
        let running = handoff.run.is_some()
            && !handoff.back
            && handoff
                .progress
                .as_ref()
                .and_then(|progress| progress.workspace_id.as_deref())
                == Some(workspace);
        running
            || handoff.discarded.contains(workspace)
            || self.source().read(cx).cloud_chat_shown_here(workspace)
    }

    /// The seam above the composer while the chat in front moves, or after
    /// its move failed: "Moving to Cloud…", else a short failure line with
    /// Retry (the reason in its tooltip). A finished move draws its seam in
    /// the transcript of the chat it continues in.
    pub(super) fn render_handoff_seam(
        &mut self,
        composer_width: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let selected = self.front_chat_ref(cx)?;
        let handoff = &self.chat.session_handoff;
        if handoff.chat.as_ref() != Some(&selected) {
            return None;
        }
        let seam = seam(
            handoff.run.is_some(),
            handoff.back,
            handoff.progress.as_ref(),
            handoff.error.as_deref(),
        )?;
        let theme = cx.global::<Theme>().clone();
        let label = match &seam {
            Seam::Moving(label) => div()
                .flex()
                .items_center()
                .gap(px(6.))
                .debug_selector(|| "handoff-seam-moving".into())
                .child(crate::loaders::mini_mono_spinner(
                    "handoff-seam-spinner",
                    2.,
                    theme.text_muted,
                    cx.entity_id(),
                    cx,
                ))
                .child(label.clone())
                .into_any_element(),
            Seam::Failed { label, reason } => {
                let chat = selected.clone();
                let back = handoff.back;
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .id("handoff-seam-failed")
                            .debug_selector(|| "handoff-seam-failed".into())
                            .text_color(theme.danger)
                            .tip(reason.clone())
                            .child(label.clone()),
                    )
                    .child(
                        div()
                            .id("handoff-seam-retry")
                            .debug_selector(|| "handoff-seam-retry".into())
                            .role(gpui::Role::Button)
                            .aria_label("Retry")
                            .cursor_pointer()
                            .text_color(theme.text_strong)
                            .hover(|row| row.underline())
                            .tip(reason.clone())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.retry_handoff(&chat, back, cx);
                            }))
                            .child("Retry"),
                    )
                    .into_any_element()
            }
        };
        Some(
            div()
                .w(px(composer_width))
                .mx_auto()
                .px(px(crate::composer::COMPOSER_OUTER_PAD + 8.))
                .child(crate::transcript::labeled_rule(label, &theme))
                .into_any_element(),
        )
    }

    /// Run the failed move of `chat` again, as a new move.
    /// Retry the move of `chat`, from its own computer's chat in front.
    fn retry_handoff(
        &mut self,
        chat: &crate::computers::ChatRef,
        back: bool,
        cx: &mut Context<Self>,
    ) {
        if chat.computer != self.computer_key() {
            return;
        }
        self.chat.session_handoff.error = None;
        if back {
            self.start_move_back(&chat.chat, cx);
        } else {
            self.start_move_to_cloud(&chat.chat, cx);
        }
        cx.notify();
    }

    fn start_move_to_cloud(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        if self.chat.session_handoff.run.is_some() {
            return;
        }
        let state = self.source().read(cx);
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
        let Some(Some(entry)) = self.source().read(cx).chat_moves.get(chat_id).cloned() else {
            return;
        };
        let state = self.source().read(cx);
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
        let computer = self.computer_key();
        let handoff = &mut self.chat.session_handoff;
        handoff.chat = Some(crate::computers::ChatRef::new(
            computer.clone(),
            chat_id.clone(),
        ));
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
                let done = last
                    .as_ref()
                    .filter(|done| failure.is_none() && done.stage == MoveStage::Done)
                    .cloned();
                // Where the chat is now, at once: the row it continues in
                // replaces it in the same frame (no second row, no flash).
                // Anything else is read again from the engine.
                let Some(source) = this.source_for(&computer) else {
                    this.chat.session_handoff.run = None;
                    this.chat.session_handoff.progress = None;
                    cx.notify();
                    return;
                };
                source.update(cx, |state, _| {
                    let previous = state.chat_moved(&chat_id).cloned();
                    match done
                        .as_ref()
                        .and_then(|done| finished_move(previous, done, back))
                    {
                        Some(entry) => {
                            state.chat_moves.insert(chat_id.clone(), Some(entry));
                        }
                        None => {
                            state.chat_moves.remove(&chat_id);
                        }
                    }
                });
                // The engine's record (account, times) replaces it.
                this.chat.session_handoff.read = None;
                this.reread_chat_move_on(&computer, &chat_id, cx);
                let handoff = &mut this.chat.session_handoff;
                handoff.run = None;
                handoff.progress = None;
                if done.is_none()
                    && !back
                    && let Some(workspace) = last.as_ref().and_then(|p| p.workspace_id.clone())
                {
                    // The engine deletes the computer a failed move started.
                    handoff.discarded.insert(workspace);
                }
                match (failure, last) {
                    (None, Some(done)) if done.stage == MoveStage::Done => {
                        this.close_session_info_overlay(cx);
                        if back {
                            if let Some(local) = done.chat_id {
                                let (chat_id, tab) = (chat_id.clone(), local.clone());
                                this.defer_root(cx, move |shell, cx| {
                                    let from = shell.moved_tab_key(&chat_id, cx);
                                    shell.replace_moved_tab(&from, tab);
                                });
                                // The chat that continues it is on the
                                // computer the move started from.
                                if this.computer_key() == computer {
                                    this.show_front(front_conversation::Front::Chat(local), cx);
                                } else {
                                    let target = sidebar_model::ComputerRow {
                                        computer: computer.clone(),
                                        row: RowId::Chat(local),
                                    };
                                    this.defer_root(cx, move |shell, cx| {
                                        shell.open_computer_chat(target, cx)
                                    });
                                }
                            }
                        } else if let Some(workspace) = done.workspace_id {
                            let (chat_id, tab) = (chat_id.clone(), RowId::cloud_key(&workspace));
                            this.defer_root(cx, move |shell, _| {
                                shell.replace_moved_tab(&chat_id, tab)
                            });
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
        let selected = self.source().update(cx, |state, cx| {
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
                    prompt_suggestion: None,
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
        let computer = self.computer_key();
        let handoff = &mut self.chat.session_handoff;
        handoff.fixture_cloud = true;
        match variant {
            "stopping" => {
                handoff.chat =
                    selected.map(|chat| crate::computers::ChatRef::new(computer.clone(), chat));
                handoff.progress = Some(MoveProgress::at(MoveStage::Preparing));
                handoff.run = Some(Task::ready(()));
            }
            "cloud" => handoff.menu_open = true,
            "moved" => {
                if let Some(chat) = selected {
                    self.source().update(cx, |state, _| {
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

/// What the seam above the composer says.
#[derive(Debug, PartialEq, Eq)]
enum Seam {
    Moving(String),
    Failed { label: String, reason: String },
}

fn seam(
    running: bool,
    back: bool,
    progress: Option<&MoveProgress>,
    error: Option<&str>,
) -> Option<Seam> {
    let place = if back { "this device" } else { "Cloud" };
    if running {
        let stage = progress.map_or(MoveStage::Preparing, |p| p.stage);
        let label = match stage {
            MoveStage::Done => format!("Moved to {place}"),
            _ if back => "Moving back to this device…".to_owned(),
            _ => "Moving to Cloud…".to_owned(),
        };
        return Some(Seam::Moving(label));
    }
    error.map(|reason| Seam::Failed {
        label: format!("Couldn't move to {place}"),
        reason: reason.to_owned(),
    })
}

/// The record of a move that just finished, from what was recorded before
/// and its last step. `None` when it can't be told: read it again.
fn finished_move(
    previous: Option<LocalMove>,
    done: &MoveProgress,
    back: bool,
) -> Option<LocalMove> {
    if back {
        let mut entry = previous?;
        entry.returned_chat_id = Some(done.chat_id.clone()?);
        entry.moving = false;
        return Some(entry);
    }
    let base = previous.unwrap_or_else(|| LocalMove {
        handoff_id: String::new(),
        workspace_id: String::new(),
        session_id: String::new(),
        destination_name: "Cloud".into(),
        moved_at: chrono::Utc::now().timestamp_millis(),
        expected_account_id: String::new(),
        expected_organization_id: None,
        returned_chat_id: None,
        moving: false,
    });
    Some(LocalMove {
        handoff_id: done.handoff_id.clone()?,
        workspace_id: done.workspace_id.clone()?,
        session_id: done.chat_id.clone()?,
        moving: false,
        returned_chat_id: None,
        ..base
    })
}

/// `tabs` with `from` replaced by `to` in its place, listed once.
fn replace_tab(tabs: &mut Vec<String>, from: &str, to: String) {
    let Some(index) = tabs.iter().position(|tab| tab == from) else {
        return;
    };
    tabs[index] = to.clone();
    let mut seen = false;
    tabs.retain(|tab| {
        if *tab != to {
            return true;
        }
        let first = !seen;
        seen = true;
        first
    });
}

/// Fill every chat of this computer's move from `LocalChatMoves`: chats it
/// does not list did not move.
fn apply_chat_moves(
    state: &mut crate::state::AppState,
    moves: std::collections::HashMap<String, LocalMove>,
) {
    let local = state.local_device_id.clone();
    let ids: Vec<String> = state
        .chats
        .iter()
        .filter(|chat| local.as_deref() == Some(chat.device_id.as_str()))
        .map(|chat| chat.id.clone())
        .collect();
    for id in ids {
        let entry = moves.get(&id).cloned();
        state.chat_moves.entry(id).or_insert(entry);
    }
    for (id, entry) in moves {
        state.chat_moves.entry(id).or_insert(Some(entry));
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
    /// The tab a moved chat shows in: the cloud chat it moved into, else
    /// the chat itself.
    fn moved_tab_key(&self, chat: &str, cx: &App) -> String {
        self.state
            .read(cx)
            .chat_moved(chat)
            .filter(|entry| !entry.workspace_id.is_empty())
            .map(|entry| RowId::cloud_key(&entry.workspace_id))
            .filter(|key| self.sidebar_thread_tabs.contains(key))
            .unwrap_or_else(|| chat.to_owned())
    }

    /// The chat's open tab now shows the chat it continues in, in place.
    fn replace_moved_tab(&mut self, from: &str, to: String) {
        replace_tab(&mut self.sidebar_thread_tabs, from, to);
    }

    pub(super) fn read_chat_moves(&mut self, cx: &mut Context<Self>) {
        self.with_chat(cx, |chat, cx| chat.read_chat_moves(cx))
    }

    pub(super) fn cloud_row_moving_in(&self, workspace: &str, cx: &App) -> bool {
        self.chat_surface
            .read(cx)
            .cloud_row_moving_in(workspace, cx)
    }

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

    fn chat(id: &str, device: &str) -> zuse_protocol::Chat {
        serde_json::from_value(serde_json::json!({
            "id": id, "deviceId": device, "title": "Fix login", "archived": false,
            "cwd": "/code/app", "branch": null, "checkoutId": null, "config": null,
            "lastMessagePreview": null, "lastMessageAt": null,
            "createdAt": "2026-12-09T00:00:00Z"
        }))
        .unwrap()
    }

    fn state_with_chat() -> crate::state::AppState {
        let mut state = crate::state::AppState::new();
        state.local_device_id = Some("laptop".into());
        state.chats = vec![chat("chat-a", "laptop"), chat("chat-b", "laptop")];
        state
    }

    fn listed(state: &crate::state::AppState) -> Vec<String> {
        state.visible_chats().map(|chat| chat.id.clone()).collect()
    }

    #[test]
    fn a_chat_moving_to_cloud_keeps_the_only_row_and_one_row_after() {
        let mut state = state_with_chat();
        // Moving: the chat here stays listed; the new cloud chat waits.
        let moving = LocalMove {
            moving: true,
            ..entry()
        };
        apply_chat_moves(
            &mut state,
            std::collections::HashMap::from([("chat-a".to_owned(), moving)]),
        );
        assert_eq!(listed(&state), ["chat-a", "chat-b"]);
        assert!(state.cloud_chat_shown_here("ws"));
        assert_eq!(state.chat_moves.get("chat-b"), Some(&None));
        // Done: the cloud chat is its row now, never a second one.
        let done = MoveProgress {
            handoff_id: Some("handoff_a".into()),
            workspace_id: Some("ws".into()),
            chat_id: Some("s".into()),
            ..MoveProgress::at(MoveStage::Done)
        };
        let previous = state.chat_moved("chat-a").cloned();
        let finished = finished_move(previous, &done, false).unwrap();
        assert!(!finished.moving);
        assert_eq!(finished.expected_account_id, "account");
        state.chat_moves.insert("chat-a".into(), Some(finished));
        assert_eq!(listed(&state), ["chat-b"]);
        assert!(!state.cloud_chat_shown_here("ws"));
        // Moved back: the chat that came back is its row; the cloud chat
        // and the original stay out of the list.
        let back = MoveProgress {
            chat_id: Some("chat-c".into()),
            ..MoveProgress::at(MoveStage::Done)
        };
        let previous = state.chat_moved("chat-a").cloned();
        let returned = finished_move(previous, &back, true).unwrap();
        assert_eq!(returned.returned_chat_id.as_deref(), Some("chat-c"));
        state.chat_moves.insert("chat-a".into(), Some(returned));
        assert_eq!(listed(&state), ["chat-b"]);
        assert!(state.cloud_chat_shown_here("ws"));
    }

    #[test]
    fn a_failed_move_keeps_the_chat_in_place_with_retry() {
        let mut state = state_with_chat();
        // The engine cleared its hold; the chat is listed and takes messages.
        state.chat_moves.insert("chat-a".into(), None);
        assert_eq!(listed(&state), ["chat-a", "chat-b"]);
        assert_eq!(
            seam(
                false,
                false,
                None,
                Some("The cloud computer couldn't prepare it.")
            ),
            Some(Seam::Failed {
                label: "Couldn't move to Cloud".into(),
                reason: "The cloud computer couldn't prepare it.".into(),
            })
        );
        // Nothing to say once it is retried and running, or never failed.
        assert_eq!(
            seam(
                true,
                false,
                Some(&MoveProgress::at(MoveStage::Uploading)),
                None
            ),
            Some(Seam::Moving("Moving to Cloud…".into()))
        );
        assert_eq!(
            seam(true, true, None, None),
            Some(Seam::Moving("Moving back to this device…".into()))
        );
        assert_eq!(seam(false, false, None, None), None);
    }

    #[test]
    fn the_moved_chat_tab_shows_where_it_continues_in_place() {
        let mut tabs = vec!["chat-x".to_owned(), "chat-a".into(), "chat-y".into()];
        replace_tab(&mut tabs, "chat-a", "cloud:ws".into());
        assert_eq!(tabs, ["chat-x", "cloud:ws", "chat-y"]);
        // Already open elsewhere: listed once.
        let mut tabs = vec!["cloud:ws".to_owned(), "chat-a".into()];
        replace_tab(&mut tabs, "chat-a", "cloud:ws".into());
        assert_eq!(tabs, ["cloud:ws"]);
        let mut tabs = vec!["chat-x".to_owned()];
        replace_tab(&mut tabs, "chat-a", "cloud:ws".into());
        assert_eq!(tabs, ["chat-x"]);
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
