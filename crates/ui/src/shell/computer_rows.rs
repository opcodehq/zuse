//! Every computer's sidebar rows, drawn by this window's one shell.
//!
//! A row belongs to one computer. The shell draws it from that computer's
//! state ([`RowComputer`]) and every listener it registers captures the
//! computer's key, so opening, renaming, pinning, archiving, dragging or a
//! menu action on the row reaches that computer's engine and state, never
//! this computer's.
use super::*;

/// The computer whose sidebar rows are being drawn or acted on.
#[derive(Clone)]
pub(crate) struct RowComputer {
    /// Its key in [`crate::computers::Computers`]; [`crate::computers::LOCAL`] for this one.
    pub(super) key: String,
    pub(super) state: Entity<AppState>,
    /// What its rows call it while the list holds chats from several computers.
    pub(super) name: Option<String>,
    /// Its chat is the one in front.
    pub(super) front: bool,
    /// The jump slots its rows wear this frame, when the list spans computers.
    pub(super) slots: Option<std::collections::HashMap<RowId, usize>>,
}

impl RowComputer {
    pub(super) fn is_local(&self) -> bool {
        self.key == crate::computers::LOCAL
    }
}

/// The small mark before an offline computer's row details.
pub(super) fn offline_dot(row_id: &str, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(SharedString::from(format!("{row_id}-offline")))
        .debug_selector({
            let row_id = row_id.to_owned();
            move || format!("chat-offline-{row_id}")
        })
        .flex_none()
        .size(px(5.0))
        .rounded_full()
        .bg(theme.text_muted.opacity(0.7))
        .aria_label("Its computer is offline")
}

/// What the sidebar keeps for one computer's rows between frames.
#[derive(Default)]
pub(super) struct ComputerRows {
    /// Last drawn order (key + estimated height): the resort glide's baseline.
    pub(super) prev_order: Vec<(String, f32)>,
    /// Paint offsets of the resort in flight.
    pub(super) resort: std::collections::HashMap<String, f32>,
    /// Keys that just appeared (fade in, no glide).
    pub(super) new_keys: std::collections::HashSet<String>,
    pub(super) resort_epoch: usize,
    /// Pinned row heights, for the pinned drag's hit testing.
    pub(super) pinned_heights: Vec<f32>,
    /// Activity's Working and return state for this computer's account scope.
    pub(super) activity_tracker: zuse_protocol::activity::ActivityTracker,
    pub(super) activity_generation: u64,
    /// The single wake-up for its nearest Working exit deadline.
    pub(super) activity_wake: Option<(chrono::DateTime<Utc>, Task<()>)>,
    /// Pin and section writes waiting for its engine.
    pub(super) pin_write: Option<sidebar_pins::PendingSidebarPins>,
    /// The profile and engine its local sections were last imported to.
    pub(super) section_migration: Option<(String, crate::state::EngineHandle)>,
    /// The single wake-up for its nearest snooze deadline.
    pub(super) attention_wake: Option<(chrono::DateTime<Utc>, Task<()>)>,
}

impl Shell {
    /// The computer `key` names (an alias included), for its rows.
    pub(super) fn row_computer(&self, key: &str) -> Option<RowComputer> {
        let key = self.computers.canonical_key(key)?;
        let source = self
            .computers
            .sources()
            .into_iter()
            .find(|source| source.key == key)?;
        Some(self.row_computer_for(source.key, source.state))
    }

    /// This shell's own computer, for its rows and chats.
    pub(super) fn own_rows(&self) -> RowComputer {
        self.row_computer_for(self.computer_key.clone(), self.state.clone())
    }

    fn row_computer_for(&self, key: String, state: Entity<AppState>) -> RowComputer {
        let front = match self.computers.focused() {
            Some(remote) => remote.key == key,
            None => key == crate::computers::LOCAL,
        };
        RowComputer {
            name: self.row_computer_names.get(&key).cloned(),
            front,
            key,
            state,
            slots: None,
        }
    }

    /// The thread `on` shows, while its chat is the one in front. A computer
    /// in the background still remembers its last chat, but its row stays
    /// plain: only the chat in front reads as selected.
    pub(super) fn front_thread_on(&self, on: &RowComputer, cx: &App) -> Option<String> {
        if !on.front {
            return None;
        }
        on.state
            .read(cx)
            .selected_chat_row()
            .map(|chat| chat.thread_id().to_owned())
    }

    /// Every computer listed in the sidebar, this computer first.
    pub(super) fn row_computers(&self) -> Vec<RowComputer> {
        self.computers
            .sources()
            .into_iter()
            .filter(|source| {
                self.computers
                    .remote()
                    .iter()
                    .all(|remote| remote.key != source.key || !remote.removed)
            })
            .map(|source| self.row_computer_for(source.key, source.state))
            .collect()
    }

    pub(super) fn rows_of(&mut self, key: &str) -> &mut ComputerRows {
        self.computer_rows.entry(key.to_owned()).or_default()
    }

    /// Drop `key`'s resort baseline so the next frame does not glide.
    pub(super) fn clear_sidebar_resort(&mut self, key: &str) {
        let rows = self.rows_of(key);
        rows.prev_order.clear();
        rows.resort.clear();
        rows.new_keys.clear();
    }

    /// Drop every computer's resort baseline (a layout change).
    pub(super) fn clear_sidebar_resorts(&mut self) {
        for rows in self.computer_rows.values_mut() {
            rows.prev_order.clear();
            rows.resort.clear();
            rows.new_keys.clear();
        }
    }

    pub(super) fn rows_ref(&self, key: &str) -> Option<&ComputerRows> {
        self.computer_rows.get(key)
    }

    /// Run `action` on the computer `key` names, if it is still listed.
    pub(super) fn on_row_computer(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
        action: impl FnOnce(&mut Self, &RowComputer, &mut Context<Self>),
    ) {
        if let Some(on) = self.row_computer(key) {
            action(self, &on, cx);
        }
    }

    /// Bring the computer whose row was used to the front, so the main pane
    /// and its menus belong to it.
    pub(super) fn focus_row_computer(&mut self, on: &RowComputer, cx: &mut Context<Self>) {
        let focus = if on.is_local() {
            None
        } else {
            self.computers.position(&on.key)
        };
        if (on.is_local() || focus.is_some()) && self.computers.focus() != focus {
            self.computers.set_focus(focus);
            cx.notify();
        }
    }

    /// Start a new chat in a project listed under `computer`, on that
    /// computer.
    pub(super) fn open_new_chat_in_project_on(
        &mut self,
        computer: &str,
        cloud_project: Option<serde_json::Value>,
        space: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.on_row_computer(computer, cx, |this, on, cx| {
            this.focus_row_computer(on, cx);
            this.on_chat_surface(on, cx, |surface, cx| {
                surface.open_new_chat_in_project(cloud_project, space, cx)
            });
        });
    }

    /// Open a sidebar row's chat on its own computer.
    pub(super) fn open_row(&mut self, on: &RowComputer, row: RowId, cx: &mut Context<Self>) {
        self.open_computer_chat(
            sidebar_model::ComputerRow {
                computer: on.key.clone(),
                row,
            },
            cx,
        );
    }
}

impl Shell {
    /// The computer the open chat runs on, named beside its title once
    /// there is more than one computer.
    pub(super) fn front_computer_name(&self, cx: &App) -> Option<String> {
        if self.sidebar_owner.is_none() && self.computers.remote().is_empty() {
            return None;
        }
        let state = self.state.read(cx);
        state.selected_chat.as_ref()?;
        if self.computer_key == crate::computers::LOCAL {
            return Some("This computer".into());
        }
        let device = state.local_device_id.as_deref();
        Some(
            device
                .and_then(|device| state.device_name(device))
                .or(state.computer_label.as_deref())
                .unwrap_or("Another computer")
                .to_owned(),
        )
    }

    pub(super) fn render_front_computer_name(&self, theme: &Theme, cx: &App) -> Option<AnyElement> {
        let name = self.front_computer_name(cx)?;
        Some(
            div()
                .id("front-computer-name")
                .debug_selector(|| "front-computer-name".into())
                .flex_none()
                .text_size(crate::typography::text_xs())
                .text_color(theme.text_muted)
                .child(name)
                .into_any_element(),
        )
    }

    /// Run a chat action where `on`'s chats live: this shell for this
    /// computer, that computer's surface for another.
    pub(super) fn on_chat_surface(
        &mut self,
        on: &RowComputer,
        cx: &mut Context<Self>,
        action: impl FnOnce(&mut Shell, &mut Context<Shell>),
    ) {
        if on.is_local() {
            action(self, cx);
        } else if let Some(surface) = self
            .computers
            .position(&on.key)
            .map(|index| self.computers.remote()[index].surface.clone())
        {
            surface.update(cx, action);
        }
    }
}

impl Shell {
    /// Open a row's chat menu for the chat `chat_id` on computer `computer`,
    /// bringing that computer to the front.
    pub(super) fn open_row_menu(
        &mut self,
        computer: &str,
        chat_id: String,
        position: Point<Pixels>,
        page: ChatMenuPage,
        sidebar_actions: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(on) = self.row_computer(computer) else {
            return;
        };
        self.focus_row_computer(&on, cx);
        self.chat_menu.open(ChatMenuState {
            computer: on.key,
            chat_id,
            tab: None,
            position,
            page,
            sidebar_actions,
        });
        cx.notify();
    }
}
