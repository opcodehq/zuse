//! The Desktop surface uses the selected cloud chat's computer. A local chat
//! remembers an explicit choice within the signed-in account and organization.
use super::*;
use cloud_conversation::CloudConversation;

#[derive(Default)]
pub(super) struct DesktopPanel {
    pub(super) choices: std::collections::HashMap<String, String>,
    enabled: bool,
    scope: Option<(String, Option<String>)>,
    live: Option<(String, Entity<CloudConversation>, Subscription)>,
}

impl Shell {
    pub(super) fn open_desktop_panel(&mut self, cx: &mut Context<Self>) {
        if !settings::cloud_desktop_enabled(cx) || !self.has_conversation(cx) {
            return;
        }
        let key = self.panel_key(cx);
        push_unique_right_surface(
            self.right_tabs.entry(key).or_default(),
            RightSurface::Desktop,
        );
        self.set_right_active(RightSurface::Desktop, cx);
        self.set_surfaces_open(true, cx);
        // Opening Desktop asks for the computer: wake it if it sleeps.
        if let Some(view) = self.cloud_conversation.clone() {
            view.update(cx, |v, cx| v.wake_for_desktop(cx));
        }
    }

    pub(super) fn disconnect_desktop(&mut self, cx: &mut Context<Self>) {
        if let Some((_, view, _)) = self.desktop_panel.live.take() {
            view.update(cx, |v, cx| v.disconnect_desktop(cx));
        }
    }

    pub(super) fn sync_desktop_panel(&mut self, visible: bool, cx: &mut Context<Self>) {
        let enabled = settings::cloud_desktop_enabled(cx);
        if !enabled && !self.desktop_panel.enabled {
            return;
        }
        let state = self.state.read(cx);
        let scope = state.cloud_user_id().map(|user| {
            (
                user.to_owned(),
                state.cloud_organization_id().map(str::to_owned),
            )
        });
        self.desktop_panel.enabled = enabled;
        if scope != self.desktop_panel.scope || !enabled {
            self.disconnect_desktop(cx);
            self.desktop_panel.choices.clear();
            for tabs in self.right_tabs.values_mut() {
                tabs.retain(|s| *s != RightSurface::Desktop);
            }
            self.desktop_panel.scope = scope;
        }
        if !visible
            || self
                .desktop_panel
                .live
                .as_ref()
                .is_some_and(|(key, owner, _)| {
                    *key != self.panel_key(cx)
                        || self
                            .cloud_conversation
                            .as_ref()
                            .is_some_and(|front| front != owner)
                })
        {
            self.disconnect_desktop(cx);
        }
    }

    fn attach_desktop(&mut self, view: Entity<CloudConversation>, cx: &mut Context<Self>) {
        let sub = cx.observe(&view, |_, _, cx| cx.notify());
        self.desktop_panel.live = Some((self.panel_key(cx), view, sub));
    }

    pub(super) fn render_desktop_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !settings::cloud_desktop_enabled(cx) || !self.right_pane_shown(cx) {
            return Empty.into_any_element();
        }
        let key = self.panel_key(cx);
        if self.desktop_panel.live.is_none() {
            if let Some(view) = self.cloud_conversation.clone() {
                self.attach_desktop(view, cx);
            } else {
                let theme = Theme::of(cx).clone();
                let mut rows = div()
                    .mt(px(6.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .w_full()
                    .max_w(px(320.));
                let mut count = 0;
                for row in self.state.read(cx).cloud_sidebar_workspaces(cx) {
                    let Some(target) = sidebar_model::CloudRow::parse(&row)
                        .and_then(|typed| self.cloud_row_target(&typed, cx))
                    else {
                        continue;
                    };
                    if self.desktop_panel.choices.get(&key) == Some(&target.workspace) {
                        let view = self.new_cloud_conversation_view(
                            target,
                            row,
                            serde_json::json!({}),
                            cx,
                        );
                        self.attach_desktop(view, cx);
                        break;
                    }
                    count += 1;
                    let workspace = target.workspace;
                    let name = row["displayName"]
                        .as_str()
                        .or(row["title"].as_str())
                        .unwrap_or(&workspace)
                        .to_owned();
                    rows = rows.child(
                        popover::menu_row(
                            &theme,
                            false,
                            SharedString::from(format!("desktop-pick-{workspace}")),
                        )
                        .id(SharedString::from(workspace.clone()))
                        .role(gpui::Role::Button)
                        .child(div().flex_1().min_w_0().truncate().child(name))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let key = this.panel_key(cx);
                            this.desktop_panel.choices.insert(key, workspace.clone());
                            cx.notify();
                        })),
                    );
                }
                if self.desktop_panel.live.is_none() {
                    if count == 0 {
                        let settings: Handler = Box::new(cx.listener(|this, _, _, cx| {
                            this.open_settings(SettingsSection::Cloud, cx)
                        }));
                        return desktop_state_view(
                            &theme,
                            &DesktopState::NoComputers,
                            None,
                            Some(settings),
                        );
                    }
                    return centered(
                        &theme,
                        "dither-monitor",
                        "Choose a cloud computer",
                        "Desktop shows the screen of the computer you pick.",
                    )
                    .child(rows)
                    .into_any_element();
                }
            }
        }
        let view = self.desktop_panel.live.as_ref().unwrap().1.clone();
        if let Some(browser) = view.update(cx, |v, cx| v.desktop_view(window, cx)) {
            return browser.into_any_element();
        }
        let theme = Theme::of(cx).clone();
        let state = view.read(cx).desktop_status(cx);
        let primary = state.retries().then(|| {
            let view = view.clone();
            Box::new(cx.listener(move |_, _, _, cx| view.update(cx, |v, cx| v.connect_desktop(cx))))
                as Handler
        });
        let settings = state.offers_settings().then(|| {
            Box::new(cx.listener(|this, _, _, cx| this.open_settings(SettingsSection::Cloud, cx)))
                as Handler
        });
        desktop_state_view(&theme, &state, primary, settings)
    }
}

type Handler = Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static>;

/// What the Desktop pane shows until the live screen is attached.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) enum DesktopState {
    /// No cloud account access yet.
    NoAccess,
    /// A local chat with no cloud computer to pick.
    NoComputers,
    /// The computer sleeps and nothing is waking it.
    Asleep { can_wake: bool },
    /// The computer is starting or waking.
    Waking,
    /// The computer stopped in a failed state.
    NeedsAttention,
    /// The computer was deleted.
    Deleted,
    /// SSH and the monitor handshake are under way.
    Connecting,
    /// This computer's image has no Desktop.
    Unavailable,
    /// Something else went wrong; the sentence says what.
    Failed(String),
}

/// The facts [`DesktopState`] is derived from, read off the chat's computer.
#[derive(Clone, Debug, Default)]
pub(in crate::shell) struct DesktopFacts {
    pub access: bool,
    pub running: bool,
    pub sleeping: bool,
    pub deleted: bool,
    pub needs_attention: bool,
    pub can_wake: bool,
    pub wake_requested: bool,
    pub wake_failure: Option<String>,
    pub connecting: bool,
    pub monitor_missing: bool,
    pub error: Option<String>,
}

impl DesktopFacts {
    pub(in crate::shell) fn state(self) -> DesktopState {
        if !self.access {
            return DesktopState::NoAccess;
        }
        if self.running {
            return if self.connecting {
                DesktopState::Connecting
            } else if self.monitor_missing {
                DesktopState::Unavailable
            } else if let Some(error) = self.error {
                DesktopState::Failed(error)
            } else {
                // A running computer connects as soon as the pane shows.
                DesktopState::Connecting
            };
        }
        if self.deleted {
            return DesktopState::Deleted;
        }
        if self.needs_attention {
            return DesktopState::NeedsAttention;
        }
        if self.wake_requested
            && let Some(failure) = self.wake_failure
        {
            return DesktopState::Failed(failure);
        }
        if self.sleeping && !self.wake_requested {
            return DesktopState::Asleep {
                can_wake: self.can_wake,
            };
        }
        DesktopState::Waking
    }
}

impl DesktopState {
    /// Whether the primary button tries again (or wakes the computer).
    fn retries(&self) -> bool {
        matches!(self, Self::Failed(_) | Self::Asleep { can_wake: true })
    }
    /// Whether "Open settings" helps here.
    fn offers_settings(&self) -> bool {
        matches!(
            self,
            Self::NoAccess | Self::NoComputers | Self::Unavailable | Self::Failed(_)
        )
    }
    /// Glyph, title and one muted line. Loading states have no glyph.
    fn copy(&self) -> (&'static str, &'static str, String) {
        match self {
            Self::NoAccess => (
                "dither-lock",
                "Sign in to Cloud",
                "Desktop shows the screen of a cloud computer.".into(),
            ),
            Self::NoComputers => (
                "dither-cloud",
                "No cloud computers yet",
                "Start a cloud chat to get a computer with a desktop.".into(),
            ),
            Self::Asleep { .. } => (
                "dither-cloud",
                "The computer is asleep",
                "Wake it to see its screen.".into(),
            ),
            Self::Waking => ("", "Waking the computer…", String::new()),
            Self::Connecting => ("", "Connecting to the desktop…", String::new()),
            Self::NeedsAttention => (
                "dither-cloud",
                "The computer needs attention",
                "Restart it from the computer menu in the chat.".into(),
            ),
            Self::Deleted => (
                "dither-cloud",
                "This computer was deleted",
                "Start a new cloud chat to get a new one.".into(),
            ),
            Self::Unavailable => (
                "dither-monitor",
                "Desktop isn't on this computer yet",
                "New cloud chats will have it after the next image update.".into(),
            ),
            Self::Failed(message) => ("dither-plug", "Couldn't open the desktop", message.clone()),
        }
    }
}

/// A centered pane state: a small tile, a short title and one muted line.
fn centered(
    theme: &Theme,
    glyph: &'static str,
    title: &str,
    body: &str,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id("desktop-state")
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .px(px(28.))
        .child(zuse_viewport::cloud_settings::kit::icon_tile(glyph, 36.))
        .child(
            div()
                .mt(px(4.))
                .text_size(crate::typography::text_sm())
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(title.to_owned()),
        )
        .when(!body.is_empty(), |v| {
            v.child(
                div()
                    .max_w(px(320.))
                    .text_center()
                    .text_size(px(12.))
                    .text_color(theme.text_muted)
                    .child(body.to_owned()),
            )
        })
}

fn desktop_state_view(
    theme: &Theme,
    state: &DesktopState,
    primary: Option<Handler>,
    settings: Option<Handler>,
) -> AnyElement {
    let (glyph, title, body) = state.copy();
    if glyph.is_empty() {
        // Waking and connecting: the app's quiet loader with one caption.
        let id = if *state == DesktopState::Waking {
            "desktop-waking"
        } else {
            "desktop-connecting"
        };
        return div()
            .id(id)
            .debug_selector(move || id.to_owned())
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .child(crate::loaders::retro_loader(id, 14., theme.loader_glyph()))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.text_muted)
                    .child(title),
            )
            .into_any_element();
    }
    let label = match state {
        DesktopState::Asleep { .. } => "Wake computer",
        _ => "Try again",
    };
    let mut actions = div().mt(px(8.)).flex().items_center().gap(px(8.));
    if let Some(primary) = primary {
        actions = actions.child(
            popover::btn_primary(theme, label)
                .id("desktop-retry")
                .debug_selector(|| "desktop-retry".to_owned())
                .role(gpui::Role::Button)
                .tab_index(0)
                .on_click(primary),
        );
    }
    if let Some(settings) = settings {
        actions = actions.child(
            popover::btn_ghost(theme, "Open settings", "desktop-open-settings")
                .id("desktop-open-settings")
                .debug_selector(|| "desktop-open-settings".to_owned())
                .role(gpui::Role::Button)
                .tab_index(0)
                .on_click(settings),
        );
    }
    centered(theme, glyph, title, &body)
        .child(actions)
        .into_any_element()
}

/// Review captures: the Desktop pane's own view for one named state
/// (`waking`, `connecting`, `asleep`, `unavailable`, `failed`), with inert
/// buttons. Fixture builds only.
#[cfg(feature = "cloud-computer-fixture")]
pub fn fixture_state(name: &str, cx: &App) -> AnyElement {
    let state = match name {
        "waking" => DesktopState::Waking,
        "connecting" => DesktopState::Connecting,
        "asleep" => DesktopState::Asleep { can_wake: true },
        "unavailable" => DesktopState::Unavailable,
        _ => DesktopState::Failed("Couldn't connect to the computer over SSH.".into()),
    };
    let inert = || Box::new(|_: &gpui::ClickEvent, _: &mut Window, _: &mut App| {}) as Handler;
    desktop_state_view(
        &Theme::of(cx).clone(),
        &state,
        state.retries().then(inert),
        state.offers_settings().then(inert),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn running() -> DesktopFacts {
        DesktopFacts {
            access: true,
            running: true,
            can_wake: true,
            ..DesktopFacts::default()
        }
    }

    #[test]
    fn a_missing_monitor_shows_unavailable_and_other_failures_retry() {
        let missing = DesktopFacts {
            monitor_missing: true,
            error: Some("Desktop isn't on this computer yet.".into()),
            ..running()
        };
        assert_eq!(missing.state(), DesktopState::Unavailable);
        assert!(!DesktopState::Unavailable.retries());
        assert!(DesktopState::Unavailable.offers_settings());

        let ssh = DesktopFacts {
            error: Some("Couldn't connect to the computer over SSH.".into()),
            ..running()
        };
        let state = ssh.state();
        assert_eq!(
            state,
            DesktopState::Failed("Couldn't connect to the computer over SSH.".into())
        );
        assert!(state.retries() && state.offers_settings());
    }

    #[test]
    fn a_running_computer_connects_and_a_sleeping_one_offers_wake() {
        assert_eq!(running().state(), DesktopState::Connecting);
        let connecting = DesktopFacts {
            connecting: true,
            error: Some("stale".into()),
            ..running()
        };
        assert_eq!(connecting.state(), DesktopState::Connecting);
        let asleep = DesktopFacts {
            running: false,
            sleeping: true,
            ..running()
        };
        assert_eq!(
            asleep.clone().state(),
            DesktopState::Asleep { can_wake: true }
        );
        assert!(DesktopState::Asleep { can_wake: true }.retries());
        assert!(!DesktopState::Asleep { can_wake: false }.retries());
        let waking = DesktopFacts {
            wake_requested: true,
            ..asleep.clone()
        };
        assert_eq!(waking.state(), DesktopState::Waking);
        let failed = DesktopFacts {
            wake_requested: true,
            wake_failure: Some("Couldn't reach the computer.".into()),
            ..asleep
        };
        assert_eq!(
            failed.state(),
            DesktopState::Failed("Couldn't reach the computer.".into())
        );
        let starting = DesktopFacts {
            running: false,
            ..running()
        };
        assert_eq!(starting.state(), DesktopState::Waking);
    }

    #[test]
    fn access_deletion_and_failed_computers_have_their_own_states() {
        assert_eq!(DesktopFacts::default().state(), DesktopState::NoAccess);
        let gone = DesktopFacts {
            running: false,
            deleted: true,
            ..running()
        };
        assert_eq!(gone.state(), DesktopState::Deleted);
        let broken = DesktopFacts {
            running: false,
            needs_attention: true,
            ..running()
        };
        assert_eq!(broken.state(), DesktopState::NeedsAttention);
    }
}
