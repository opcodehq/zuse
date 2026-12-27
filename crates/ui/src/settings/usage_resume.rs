//! Whether chats continue by themselves after a usage limit. The engine owns it.
use super::widgets;
use crate::{state::AppState, theme::Theme};
use gpui::{prelude::*, *};

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct UsageResumePreference {
    enabled: bool,
}

pub(super) struct UsageResumeCard {
    state: Entity<AppState>,
    status: Option<UsageResumePreference>,
    busy: bool,
    error: Option<String>,
    task: Option<Task<()>>,
    engine: Option<crate::state::EngineHandle>,
}

impl UsageResumeCard {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let mut card = Self {
            state,
            status: None,
            busy: false,
            error: None,
            task: None,
            engine: None,
        };
        card.request(None, cx);
        card
    }

    fn request(&mut self, enabled: Option<bool>, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        self.engine = Some(engine.clone());
        self.busy = true;
        self.error = None;
        self.task = Some(cx.spawn(async move |this, cx| {
            let (method, params) = match enabled {
                Some(enabled) => (
                    zuse_rpc::methods::SET_USAGE_RESUME,
                    serde_json::json!({ "enabled": enabled }),
                ),
                None => (zuse_rpc::methods::GET_USAGE_RESUME, serde_json::json!({})),
            };
            let result = engine
                .client()
                .call(method, params)
                .await
                .map_err(|e| e.to_string())
                .and_then(|value| {
                    serde_json::from_value::<UsageResumePreference>(value)
                        .map_err(|e| e.to_string())
                });
            this.update(cx, |card, cx| {
                card.busy = false;
                match result {
                    Ok(status) => card.status = Some(status),
                    Err(error) => {
                        card.error = Some(error);
                        card.status = None;
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }
}

impl Render for UsageResumeCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let connected = self.state.read(cx).engine().cloned();
        let changed = match (&connected, &self.engine) {
            (Some(next), Some(previous)) => !next.same_connection(previous),
            (None, None) => false,
            _ => true,
        };
        if changed {
            self.task = None;
            self.busy = false;
            self.status = None;
            self.error = None;
            self.engine = connected;
            if self.engine.is_some() {
                self.request(None, cx);
            }
        }
        let theme = Theme::of(cx).for_settings_surface();
        let enabled = self.status.as_ref().is_some_and(|s| s.enabled);
        let interactive = self.status.is_some() && !self.busy;
        widgets::group(&theme, "Usage limits", "")
        .child(
            widgets::section_card(&theme).mt_0().child(
                widgets::card_row(&theme, true)
                    .child(widgets::row_copy(
                        &theme,
                        "Auto-resume after usage limits",
                        "Continue paused chats on this computer when Claude Code or Codex limits reset.",
                    ))
                    .child(
                        widgets::toggle_switch(&theme, enabled, "usage-resume-enabled")
                            .id("usage-resume-enabled")
                            .role(Role::Switch)
                            .aria_label("Auto-resume after usage limits")
                            .aria_toggled(if enabled {
                                Toggled::True
                            } else {
                                Toggled::False
                            })
                            .when(interactive, |el| {
                                el.cursor_pointer().tab_index(0).on_click(cx.listener(
                                    move |card, _, _, cx| card.request(Some(!enabled), cx),
                                ))
                            })
                            .when(!interactive, |el| el.opacity(0.5)),
                    ),
            ),
        )
        .when_some(self.error.clone(), |el, error| {
            el.child(widgets::error_strip(&theme, error))
        })
    }
}
