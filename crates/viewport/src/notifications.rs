//! Completion cues consume durable markers even while muted or awaiting delivery.
use super::*;
use crate::localization::message as tr;
use crate::{
    assets::icon,
    settings_style as s,
    shell::{BORDER, MUTED, TEXT, column, row},
};
use zuse_i18n::messages as msg;
use zuse_protocol::{
    Session,
    completion_sound::CompletionSoundPreset,
    notifications::{AlertGate, NotificationSound, SessionNotificationState},
};
impl WorkspaceView {
    pub(super) fn play_completion_sound(&self) {
        let _ = self.requests.unbounded_send(
            json!({"ui":"playCompletionSound", "preset":self.preferences.completion_sound.preset}),
        );
    }
    pub(super) fn receive_session_notifications(&mut self, value: &Value) {
        let Ok(sessions) = serde_json::from_value::<Vec<Session>>(value.clone()) else {
            return;
        };
        self.observe_session_notifications(&sessions);
    }

    /// Attention inputs changed (preferences, chats, captains): observe the
    /// cached sessions now, so a Reopen reseeds at the moment it arrives and
    /// later frames compare against that.
    pub(super) fn reobserve_session_notifications(&mut self) {
        let sessions: Vec<Session> = self
            .sessions
            .iter()
            .filter_map(|row| serde_json::from_value(row.clone()).ok())
            .collect();
        self.observe_session_notifications(&sessions);
    }

    fn observe_session_notifications(&mut self, sessions: &[Session]) {
        let now = chrono::Utc::now();
        self.notification_baselines
            .retain(|chat| sessions.iter().any(|session| session.chat_id == chat));
        let chats: Vec<zuse_protocol::Chat> = self
            .chats
            .iter()
            .filter_map(|chat| serde_json::from_value(chat.clone()).ok())
            .collect();
        let mut completed = false;
        for session in sessions {
            let pending = self
                .send_draft
                .values()
                .chain(self.uncertain_drafts.iter())
                .any(|draft| draft.chat_id.as_deref() == Some(session.chat_id.as_str()));
            // The baseline always advances; only the cue is gated.
            let gate = self.attention_gate(&chats, &session.chat_id, now);
            completed |= self.notification_baselines.observe(
                &session.chat_id,
                SessionNotificationState::new(session, now),
                gate,
                pending,
                now,
            ) == Some(NotificationSound::Done);
        }
        // Coalesce a watch snapshot's simultaneous completions into one cue.
        if completed && self.preferences.completion_sound.enabled {
            self.play_completion_sound();
        }
    }

    /// The shared attention gate (quiet targets, captain-only workers, side
    /// chats). Silent until an attention-capable engine's state arrives.
    pub(super) fn attention_gate(
        &self,
        chats: &[zuse_protocol::Chat],
        chat_id: &str,
        now: chrono::DateTime<chrono::Utc>,
    ) -> AlertGate {
        match &self.sidebar_preferences {
            Some(preferences) => {
                zuse_protocol::AttentionView::new(chats, &self.zappers.items, preferences)
                    .alert_gate(chat_id, now)
            }
            None if self.attention_supported => AlertGate::plain(false),
            None => AlertGate::plain(
                chats
                    .iter()
                    .any(|chat| chat.id == chat_id && !chat.archived && chat.is_top_level()),
            ),
        }
    }

    /// Sidebar rows (captains, their threads) the attention state allows.
    pub(super) fn attention_sidebar_row(&self, chat_id: &str) -> bool {
        let Some(preferences) = &self.sidebar_preferences else {
            return true;
        };
        let chats: Vec<zuse_protocol::Chat> = self
            .chats
            .iter()
            .filter_map(|chat| serde_json::from_value(chat.clone()).ok())
            .collect();
        zuse_protocol::AttentionView::new(&chats, &self.zappers.items, preferences)
            .sidebar_row(chat_id, chrono::Utc::now())
    }

    fn on_completion_preset_key(
        &mut self,
        event: &KeyDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.preferences.completion_sound.enabled {
            return;
        }
        let key = event.keystroke.key.as_str();
        let count = CompletionSoundPreset::ALL.len();
        match key {
            "escape" if self.completion_preset_menu => self.completion_preset_menu = false,
            "tab" => {
                self.completion_preset_menu = false;
                cx.notify();
                return;
            }
            "up" | "down" | "home" | "end" => {
                if !self.completion_preset_menu {
                    self.completion_preset_active = match key {
                        "home" => 0,
                        "end" => count - 1,
                        _ => CompletionSoundPreset::ALL
                            .iter()
                            .position(|preset| *preset == self.preferences.completion_sound.preset)
                            .unwrap_or(0),
                    };
                } else {
                    self.completion_preset_active = match key {
                        "up" => (self.completion_preset_active + count - 1) % count,
                        "down" => (self.completion_preset_active + 1) % count,
                        "home" => 0,
                        _ => count - 1,
                    };
                }
                self.completion_preset_menu = true;
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
    pub(super) fn completion_sound_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let enabled = self.preferences.completion_sound.enabled;
        let preset = self.preferences.completion_sound.preset;
        let toggle = s::toggle(
            "general-completion-sound",
            enabled,
            tr(cx, msg::settings::settings_page_agent_completion_sound),
        )
        .track_focus(&self.completion_switch_focus)
        .tab_index(0)
        .on_click(cx.listener(move |this, _, window, cx| {
            window.focus(&this.completion_switch_focus, cx);
            this.preferences.completion_sound.enabled = !this.preferences.completion_sound.enabled;
            this.completion_preset_menu = false;
            this.save_preferences();
            cx.notify();
        }));
        let selector = column()
            .id("completion-preset-select")
            .relative()
            .child(
                s::button("general-completion-preset", preset.label())
                    .w(px(160.))
                    .h(px(24.))
                    .px(px(7.))
                    .justify_between()
                    .role(Role::ComboBox)
                    .track_focus(&self.completion_preset_focus.clone().tab_stop(enabled))
                    .tab_index(0)
                    .on_key_down(cx.listener(Self::on_completion_preset_key))
                    .aria_label(tr(cx, msg::native::completion_sound_preset))
                    .aria_expanded(self.completion_preset_menu)
                    .when(!enabled, |button| button.opacity(0.64).cursor_default())
                    .child(icon("alt-arrow-down").size(px(14.)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if !this.preferences.completion_sound.enabled {
                            return;
                        }
                        window.focus(&this.completion_preset_focus, cx);
                        if event.is_keyboard() && this.completion_preset_menu {
                            this.preferences.completion_sound.preset =
                                CompletionSoundPreset::ALL[this.completion_preset_active];
                            this.save_preferences();
                            this.completion_preset_menu = false;
                        } else {
                            let just_closed = !event.is_keyboard()
                                && this.completion_preset_closed.is_some_and(|time| {
                                    time.elapsed() < std::time::Duration::from_millis(300)
                                });
                            this.completion_preset_active = CompletionSoundPreset::ALL
                                .iter()
                                .position(|choice| {
                                    *choice == this.preferences.completion_sound.preset
                                })
                                .unwrap_or(0);
                            this.completion_preset_menu =
                                !this.completion_preset_menu && !just_closed;
                        }
                        this.completion_preset_closed = None;
                        cx.notify();
                    })),
            )
            .when(enabled && self.completion_preset_menu, |view| {
                view.child(
                    deferred(
                        column()
                            .id("completion-preset-list")
                            .role(Role::ListBox)
                            .aria_label(tr(cx, msg::native::completion_sound_presets))
                            .absolute()
                            .top_full()
                            .mt_1()
                            .right_0()
                            .w(px(160.))
                            .p_1()
                            .rounded(px(10.))
                            .border_1()
                            .border_color(rgb(BORDER))
                            .bg(crate::palette::rgb(crate::shell::RAISED))
                            .shadow_lg()
                            .occlude()
                            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                this.completion_preset_menu = false;
                                this.completion_preset_closed = Some(web_time::Instant::now());
                                cx.notify();
                            }))
                            .children(CompletionSoundPreset::ALL.into_iter().enumerate().map(
                                |(index, choice)| {
                                    row()
                                        .id(("completion-sound-preset", index))
                                        .role(Role::ListBoxOption)
                                        .aria_selected(choice == preset)
                                        .cursor_pointer()
                                        .h(px(28.))
                                        .px_2()
                                        .gap_2()
                                        .rounded(px(7.))
                                        .text_size(px(12.))
                                        .text_color(rgb(TEXT))
                                        .when(index == self.completion_preset_active, |view| {
                                            view.bg(s::frame_bg())
                                        })
                                        .hover(|view| view.bg(s::frame_bg()))
                                        .child(div().flex_1().child(choice.label()))
                                        .when(choice == preset, |view| {
                                            view.child(
                                                icon("check").size(px(14.)).text_color(rgb(MUTED)),
                                            )
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.preferences.completion_sound.preset = choice;
                                            this.completion_preset_menu = false;
                                            this.save_preferences();
                                            cx.notify();
                                        }))
                                },
                            )),
                    )
                    .priority(2),
                )
            });
        let controls = row()
            .gap_2()
            .flex_none()
            .flex_wrap()
            .when(!enabled, |controls| controls.opacity(0.6))
            .child(icon("volume-loud").size(px(16.)).text_color(rgb(MUTED)))
            .child(selector)
            .child(
                s::button(
                    "general-preview-sound",
                    tr(cx, msg::projects::file_editor_preview),
                )
                .tab_index(0)
                .tab_stop(enabled)
                .when(!enabled, |button| button.opacity(0.64).cursor_default())
                .on_click(cx.listener(move |this, _, _, _| {
                    if this.preferences.completion_sound.enabled {
                        this.play_completion_sound();
                    }
                })),
            );
        let updates = self.preferences.provider_update_notifications;
        let updates_switch = s::toggle(
            "general-provider-updates",
            updates,
            tr(
                cx,
                msg::settings::settings_page_provider_update_notifications,
            ),
        )
        .track_focus(&self.provider_notice_focus)
        .tab_index(0)
        .on_click(cx.listener(|this, _, window, cx| {
            window.focus(&this.provider_notice_focus, cx);
            this.preferences.provider_update_notifications =
                !this.preferences.provider_update_notifications;
            this.save_preferences();
            cx.notify();
        }));
        let settings_row = s::setting_row(false).flex_col().flex_nowrap().items_stretch().gap_2()
            .child(row().items_start().gap(px(10.)).child(s::details(tr(cx, msg::settings::settings_page_agent_completion_sound), tr(cx, msg::settings::settings_page_play_a_short_sound_when_any_agent_turn_finishes_including_agents_worki))).child(row().h(px(28.)).child(toggle)))
            .child(controls);
        s::frame()
            .child(s::header(tr(cx, msg::settings::settings_page_notifications), ""))
            .child(
                s::card()
                    .map(|mut card| {
                        card.style().overflow = Default::default();
                        card
                    })
                    .child(s::setting_row(true).child(s::details(tr(cx, msg::settings::settings_page_provider_update_notifications),tr(cx, msg::settings::settings_page_provider_update_notifications_description))).child(row().h(px(28.)).child(updates_switch)))
                    .child(settings_row),
            )
            .into_any_element()
    }
}
