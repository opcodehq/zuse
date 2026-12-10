//! Every computer's sidebar rows, drawn by this window's one shell, and which
//! computer's chat is in front of the window's one chat area.
//!
//! A row belongs to one computer. The shell draws it from that computer's
//! data source ([`RowComputer`]: this computer's state or another
//! computer's [`crate::computers::RemoteComputerSource`]) and every listener
//! it registers captures the computer's key, so opening, renaming, pinning,
//! archiving, dragging or a menu action on the row reaches that computer's
//! engine, never this computer's.
use super::*;

/// The computer whose sidebar rows are being drawn or acted on.
#[derive(Clone)]
pub(crate) struct RowComputer {
    /// Its key in [`crate::computers::Computers`]; [`crate::computers::LOCAL`] for this one.
    pub(super) key: String,
    /// Where its rows are read from and its row actions go.
    pub(super) source: crate::computers::ChatSource,
    /// What its rows call it while the list holds chats from several computers.
    pub(super) name: Option<String>,
    /// It is the computer in front of the chat area.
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
    pub(super) fn row_computer(&self, key: &str, cx: &App) -> Option<RowComputer> {
        let key = self.computers.canonical_key(key)?;
        let source = self.computers.source_of(&key)?;
        Some(self.row_computer_for(key, source, cx))
    }

    /// This computer, for its rows and chats.
    pub(super) fn own_rows(&self) -> RowComputer {
        RowComputer {
            name: self
                .row_computer_names
                .get(crate::computers::LOCAL)
                .cloned(),
            front: false,
            key: crate::computers::LOCAL.to_owned(),
            source: crate::computers::ChatSource::Local(self.state.clone()),
            slots: None,
        }
    }

    fn row_computer_for(
        &self,
        key: String,
        source: crate::computers::ChatSource,
        cx: &App,
    ) -> RowComputer {
        RowComputer {
            name: self.row_computer_names.get(&key).cloned(),
            front: self.front_key(cx) == key,
            key,
            source,
            slots: None,
        }
    }

    /// Every computer listed in the sidebar, this computer first.
    pub(super) fn row_computers(&self, cx: &App) -> Vec<RowComputer> {
        self.computers
            .sources()
            .into_iter()
            .filter(|source| {
                self.computers
                    .remote()
                    .iter()
                    .all(|remote| remote.key != source.key || !remote.removed)
            })
            .map(|source| self.row_computer_for(source.key, source.data, cx))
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
        if let Some(on) = self.row_computer(key, cx) {
            action(self, &on, cx);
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
        if self.front_computer(computer, cx) {
            self.open_new_chat_in_project(cloud_project, space, cx);
        }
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
    /// The key of the computer whose chat (or canvas) is in front.
    pub(super) fn front_key(&self, cx: &App) -> String {
        self.chat_surface.read(cx).computer_key()
    }

    /// Where the chat in front is read from: another computer's data source
    /// while its remote conversation is in front, else this computer's state.
    pub(super) fn front_source(&self, cx: &App) -> crate::computers::ChatSource {
        self.chat_surface.read(cx).source()
    }

    /// The chat in front with its computer: the one value every sidebar
    /// row's selection, keyboard navigation, the tabs and the titlebar read.
    /// `None` on the new-chat canvas and while a cloud chat is in front (its
    /// row reads the cloud view, see `cloud_row_selected`).
    pub(crate) fn front_chat(&self, cx: &App) -> Option<crate::computers::ChatRef> {
        let surface = self.chat_surface.read(cx);
        if surface.chat.front.cloud().is_some() {
            return None;
        }
        // Another computer's chat in front is the one its source streams,
        // chosen by `ChatRef`; this computer's is its selected chat.
        let chat = surface.source().open_chat(cx)?;
        Some(crate::computers::ChatRef::new(surface.computer_key(), chat))
    }

    /// Whether `chat` on computer `on` is the chat in front.
    pub(super) fn is_front_chat(&self, on: &RowComputer, chat: &str, cx: &App) -> bool {
        self.front_chat(cx)
            .is_some_and(|front| front.computer == on.key && front.chat == chat)
    }

    /// The thread (root chat) in front on computer `on`, if its chat is the
    /// one in front.
    pub(super) fn front_thread_on(&self, on: &RowComputer, cx: &App) -> Option<String> {
        let front = self.front_chat(cx)?;
        if front.computer != on.key {
            return None;
        }
        let state = on.source.read(cx);
        let chat = state.chats.iter().find(|chat| chat.id == front.chat)?;
        Some(chat.thread_id().to_owned())
    }

    /// Put the computer `key` names (an alias included) in front of the
    /// chat area: another computer's remote conversation, the way a cloud
    /// conversation is put in front, or this computer's own. The window's
    /// state, sidebar, pages and dialogs never change. Returns false when no
    /// such computer is listed.
    pub(super) fn front_computer(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some(key) = self.computers.canonical_key(key) else {
            return false;
        };
        if key == crate::computers::LOCAL {
            self.zapper_ui.computer = key;
            self.with_chat(cx, |chat, cx| chat.show_local(cx));
            cx.notify();
            return true;
        }
        let Some(source) = self.computers.remote_source(&key) else {
            return false;
        };
        self.zapper_ui.computer = key.clone();
        self.with_chat(cx, |chat, cx| chat.show_remote(key, source, cx));
        cx.notify();
        true
    }

    /// Another computer's source changed: redraw, and note its sessions'
    /// alerts and snooze deadlines as this computer's own are noted.
    pub(crate) fn on_computer_state_changed(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(on) = self.row_computer(key, cx) {
            self.schedule_attention_wake(&on, cx);
            self.close_stale_snooze_dialog(&on, cx);
            let client = on.source.client(cx);
            self.notify_sessions(key, &client, cx);
        }
        // Its remote conversation is in front: the active chat follows its
        // stream, as this computer's state changes are followed.
        if self.front_key(cx) == key {
            self.follow_selection(cx);
        }
        cx.notify();
    }

    /// The computer the open chat runs on, named beside its title once
    /// there is more than one computer.
    pub(super) fn front_computer_name(&self, cx: &App) -> Option<String> {
        if self.computers.remote().is_empty() {
            return None;
        }
        let front = self.front_chat(cx)?;
        if front.is_local() {
            return Some("This computer".into());
        }
        let state = self.front_source(cx);
        let state = state.read(cx);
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
        let Some(on) = self.row_computer(computer, cx) else {
            return;
        };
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
