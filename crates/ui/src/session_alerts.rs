//! Chimes and banners for what happens while the user may be looking elsewhere:
//! a run that finished or failed, an agent that waits for an answer, and a lost
//! connection.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use chrono::Utc;
use gpui::App;
use zuse_protocol::ConnectivityState;
use zuse_protocol::notifications::NotificationBaselines;

use crate::settings::UiSettings;
use crate::sound::{
    self, AttentionSoundGate, ConnectivityNotificationState, SessionNotificationState, Sound,
};
use crate::state::AppState;

/// What was seen last, so that only a change alerts.
#[derive(Default)]
pub(crate) struct SessionAlerts {
    /// Every chat's last status, by its computer's key. A chat seen for the
    /// first time never alerts, so starting up stays silent.
    sessions: HashMap<String, NotificationBaselines>,
    connectivity: ConnectivityNotificationState,
    /// Failures that come together make one sound.
    attention: AttentionSoundGate,
}

impl SessionAlerts {
    /// Alerts about what changed in the chats of computer `key` and, for this
    /// computer, in its connection.
    pub(crate) fn update(&mut self, key: &str, state: &AppState, settings: &UiSettings, cx: &App) {
        let now = Utc::now();
        let baselines = self.sessions.entry(key.to_owned()).or_default();
        let live: HashSet<&str> = state
            .sessions
            .iter()
            .map(|session| session.chat_id.as_str())
            .collect();
        baselines.retain(|chat| live.contains(chat));
        // A quiet chat's baseline moves on as well, so nothing it did replays
        // when its alerts return. Pending sends consume completion changes
        // silently, while questions still ring at once.
        let changes: Vec<(&str, Sound)> = state
            .sessions
            .iter()
            .filter_map(|session| {
                let chat = session.chat_id.as_str();
                let sound = baselines.observe(
                    chat,
                    SessionNotificationState::new(session, now),
                    state.attention_alert_gate(chat, now),
                    state.send_pending(chat, now),
                    now,
                )?;
                Some((chat, sound))
            })
            .collect();
        for (id, sound) in changes {
            let chat = state.chats.iter().find(|chat| chat.id == id);
            let title = chat.and_then(|chat| chat.title.as_deref());
            let body = match sound {
                Sound::Done => "Run finished",
                Sound::Request => "Waiting on your input",
                Sound::Attention => "Run failed",
            };
            self.alert(
                sound,
                (title.unwrap_or("New session"), body),
                Some(id),
                settings,
                cx,
            );
        }

        if key != crate::computers::LOCAL {
            return;
        }
        let connectivity = state.connectivity.state;
        let observed = state.connectivity_observed;
        if let Some(sound) = self
            .connectivity
            .update(connectivity, observed, Instant::now())
        {
            let body = match connectivity {
                ConnectivityState::Offline => "Your device is offline",
                _ => "Zuse is trying to reconnect",
            };
            let banner = ("Connection unavailable", body);
            self.alert(sound, banner, None, settings, cx);
        }
    }

    /// Plays `sound` and posts a banner that opens `chat`, each as far as the
    /// settings have it on.
    pub(crate) fn alert(
        &mut self,
        sound: Sound,
        (title, body): (&str, &str),
        chat: Option<&str>,
        settings: &UiSettings,
        cx: &App,
    ) {
        if settings.session_sound_enabled(sound)
            && (sound != Sound::Attention || self.attention.should_play(Instant::now()))
        {
            sound::play_with_completion_preset(sound, settings.completion_sound_preset);
        }
        // Any Zuse window in front counts as looking at Zuse. A chat in its
        // background still chimes, and its sidebar dot carries the rest.
        let looking = cx.active_window().is_some();
        if settings.notifications_enabled && !(settings.notifications_background_only && looking) {
            crate::notify::post(title, body, chat, cx);
        }
    }
}
