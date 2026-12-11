//! Optimistic pin/section writes are an overlay, never the authoritative watch state.
//! Serialize drops per attachment; old replies cannot undo a newer drop/profile.

use super::*;
use crate::state::EngineHandle;
use std::collections::VecDeque;
use zuse_protocol::{SidebarPinChange, SidebarPreferencesState};

pub(super) struct PendingSidebarPins {
    pub id: u64,
    pub profile_key: String,
    pub engine: EngineHandle,
    pub queue: VecDeque<SidebarPinChange>,
    pub unconfirmed: bool,
}

pub(super) fn preferences_reply(
    value: serde_json::Value,
) -> Result<SidebarPreferencesState, String> {
    serde_json::from_value(value.get("sidebarPreferences").cloned().unwrap_or_default())
        .map_err(|_| "The engine did not confirm the sidebar changes".into())
}

impl Shell {
    fn set_pin_write_notice(&mut self, message: SharedString, cx: &mut App) {
        self.sidebar_pin_write_notice = Some(message.clone());
        self.show_notice(crate::toast::ToastKind::Error, message, cx);
    }

    fn clear_pin_write_notice(&mut self) {
        if self.sidebar_notice == self.sidebar_pin_write_notice {
            self.sidebar_notice = None;
        }
        self.sidebar_pin_write_notice = None;
    }

    fn pin_write_is_current(
        &self,
        on: &RowComputer,
        pending: &PendingSidebarPins,
        cx: &App,
    ) -> bool {
        self.active_sidebar_pin_profile_key(on, cx).as_ref() == Some(&pending.profile_key)
            && on
                .source
                .read(cx)
                .engine()
                .is_some_and(|engine| engine.same_connection(&pending.engine))
    }

    pub(super) fn optimistic_sidebar_pins(
        &self,
        on: &RowComputer,
        cx: &App,
    ) -> Option<Vec<String>> {
        let pending = self
            .rows_ref(&on.key)?
            .pin_write
            .as_ref()
            .filter(|pending| !pending.unconfirmed && self.pin_write_is_current(on, pending, cx))?;
        let mut pins = on
            .source
            .read(cx)
            .sidebar_preferences
            .pinned_session_ids
            .clone();
        for change in &pending.queue {
            change.project(&mut pins);
        }
        Some(pins)
    }

    pub(super) fn discard_stale_sidebar_pin_writes(&mut self, on: &RowComputer, cx: &App) {
        if self
            .rows_ref(&on.key)
            .and_then(|rows| rows.pin_write.as_ref())
            .is_some_and(|pending| !self.pin_write_is_current(on, pending, cx))
        {
            self.rows_of(&on.key).pin_write = None;
        }
    }

    pub(super) fn queue_sidebar_pin_write(
        &mut self,
        on: &RowComputer,
        profile_key: String,
        change: SidebarPinChange,
        cx: &mut Context<Self>,
    ) -> bool {
        self.discard_stale_sidebar_pin_writes(on, cx);
        let Some(engine) = on.source.read(cx).engine().cloned() else {
            self.set_pin_write_notice("Engine not connected. Sidebar was not changed.".into(), cx);
            cx.notify();
            return false;
        };
        if let Some(pending) = &mut self.rows_of(&on.key).pin_write {
            if pending.unconfirmed {
                self.set_pin_write_notice(
                    "Waiting for the engine to confirm the previous sidebar change.".into(),
                    cx,
                );
                cx.notify();
                return false;
            }
            pending.queue.push_back(change);
            cx.notify();
            return true;
        }
        self.sidebar_pin_write_generation += 1;
        let id = self.sidebar_pin_write_generation;
        self.rows_of(&on.key).pin_write = Some(PendingSidebarPins {
            id,
            profile_key,
            engine: engine.clone(),
            queue: VecDeque::from([change.clone()]),
            unconfirmed: false,
        });
        // Detached from generic sidebar mutations: rename/archive must not
        // cancel a pin write, and rapid drops must reach the engine in order.
        let computer = on.key.clone();
        cx.spawn(async move |this, cx| {
            let mut next = change;
            loop {
                let request = engine.client().call(
                    methods::MUTATE,
                    serde_json::json!({
                        "op": "changeSidebarPin", "change": next,
                    }),
                );
                let deadline = cx.background_executor().timer(Duration::from_secs(20));
                let result =
                    match futures::future::select(Box::pin(request), Box::pin(deadline)).await {
                        futures::future::Either::Left((result, _)) => result
                            .map_err(|error| error.to_string())
                            .and_then(preferences_reply),
                        futures::future::Either::Right((_, request)) => {
                            // The old request may still run. Do not send a later
                            // intent whose execution order is uncertain.
                            this.update(cx, |shell, cx| {
                                shell.on_row_computer(&computer, cx, |shell, on, cx| {
                                    shell.mark_pin_write_unconfirmed(on, id, cx)
                                })
                            })
                            .ok();
                            // Keep observing the original request. No later user
                            // drop may overtake it until it resolves or disconnects.
                            request
                                .await
                                .map_err(|error| error.to_string())
                                .and_then(preferences_reply)
                        }
                    };
                let queued = this
                    .update(cx, |shell, cx| {
                        let on = shell.row_computer(&computer, cx)?;
                        shell.finish_sidebar_pin_write(&on, id, result, cx)
                    })
                    .ok()
                    .flatten();
                let Some(queued) = queued else { break };
                next = queued;
            }
        })
        .detach();
        cx.notify();
        true
    }

    pub(super) fn finish_sidebar_pin_write(
        &mut self,
        on: &RowComputer,
        id: u64,
        result: Result<SidebarPreferencesState, String>,
        cx: &mut Context<Self>,
    ) -> Option<SidebarPinChange> {
        self.discard_stale_sidebar_pin_writes(on, cx);
        if self
            .rows_ref(&on.key)
            .and_then(|rows| rows.pin_write.as_ref())
            .is_none_or(|pending| pending.id != id)
        {
            return None;
        }
        let imported_profile = if result.is_ok() {
            self.rows_ref(&on.key)
                .and_then(|rows| rows.pin_write.as_ref())
                .and_then(|pending| {
                    matches!(
                        pending.queue.front(),
                        Some(SidebarPinChange::Section {
                            change: zuse_protocol::SidebarSectionChange::Import { .. }
                        })
                    )
                    .then(|| pending.profile_key.clone())
                })
        } else {
            None
        };
        match result {
            Ok(value) => {
                self.clear_pin_write_notice();
                on.source.update(cx, |state, cx| {
                    if state.apply_sidebar_preferences(value) {
                        cx.notify();
                    }
                });
            }
            Err(error) => {
                self.set_pin_write_notice(
                    format!("Couldn't save sidebar changes: {error}").into(),
                    cx,
                );
            }
        }
        if let Some(profile) = imported_profile {
            // The engine durably owns these rows (including its offline outbox).
            self.settings.sidebar_sections_by_profile.remove(&profile);
            self.schedule_save(cx);
        }
        let rows = self.rows_of(&on.key);
        let pending = rows.pin_write.as_mut()?;
        pending.queue.pop_front();
        let next = pending.queue.front().cloned();
        if next.is_none() {
            // Removing the overlay reveals the latest watch/ack, not a stale
            // pre-drag backup that could erase a concurrent remote update.
            rows.pin_write = None;
        }
        cx.notify();
        next
    }

    pub(super) fn mark_pin_write_unconfirmed(
        &mut self,
        on: &RowComputer,
        id: u64,
        cx: &mut Context<Self>,
    ) {
        self.discard_stale_sidebar_pin_writes(on, cx);
        if let Some(pending) = self
            .rows_of(&on.key)
            .pin_write
            .as_mut()
            .filter(|pending| pending.id == id)
        {
            pending.queue.clear();
            pending.unconfirmed = true;
        } else {
            return;
        }
        self.set_pin_write_notice("Couldn't confirm sidebar changes. Queued edits were cancelled; waiting for the engine before allowing more changes.".into(), cx);
        cx.notify();
    }
}
