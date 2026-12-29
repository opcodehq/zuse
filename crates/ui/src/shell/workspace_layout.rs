//! Workspace surfaces and platform titlebar controls.
use super::*;
use crate::localization::message as tr;
use zuse_i18n::messages as msg;
use zuse_viewport::workspace_style as layout;

/// Room for [`Shell::sensitive_text_indicator`]: its button and the gap that
/// sets it apart from the titlebar's own.
pub(super) const SENSITIVE_TEXT_INDICATOR_SLOT: f32 = 24.0 + TITLEBAR_CONTROL_GAP;

impl Shell {
    pub(super) fn workspace_gutter(&self) -> f32 {
        if matches!(
            self.route,
            Route::Chat
                | Route::PullRequests
                | Route::Automations
                | Route::Plugins
                | Route::Archives
                | Route::Usage
                | Route::Intern
        ) {
            layout::GUTTER
        } else {
            0.
        }
    }

    pub(super) fn main_chrome_visible(&self, cx: &App) -> bool {
        self.workspace_gutter() == 0.
            || matches!(
                self.route,
                Route::Chat | Route::PullRequests | Route::Plugins
            )
            || self.has_conversation(cx)
            || self.list_hidden()
    }

    /// The sidebar's surface. It paints no fill of its own: the sidebar is
    /// the window glass (translucent over the desktop where the platform
    /// blurs it), which sets it apart from the solid conversation card.
    pub(super) fn workspace_surface(&self, _cx: &App) -> gpui::Div {
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .rounded(px(if self.workspace_gutter() > 0. {
                layout::RADIUS
            } else {
                0.
            }))
            .overflow_hidden()
    }

    /// The right-hand inset card's edge: the conversation card's radius and
    /// hairline. The chat's right pane, the pull request pane and the Intern
    /// panel all wear it.
    pub(super) fn inset_pane_card<E: Styled>(card: E) -> E {
        card.rounded(px(layout::RADIUS))
            .border_1()
            .border_color(crate::theme::hairline(0.05))
    }

    /// While sensitive text is hidden, the button that shows it again. It
    /// shares the top right corner with the platform's caption controls, which
    /// every screen leaves clear.
    pub(super) fn sensitive_text_indicator(&self, cx: &App) -> Option<AnyElement> {
        if !zuse_viewport::privacy::is_hidden(cx) {
            return None;
        }
        let theme = Theme::of(cx);
        let accent = theme.accent;
        // Signing in and bedtime have a picture in this corner, so the button
        // brings its own surface.
        let wash = |strength| crate::theme::flatten(accent.opacity(strength), theme.bg);
        let (fill, hover) = (wash(0.12), wash(0.2));
        let label = tr(cx, msg::native::show_sensitive_text);
        let shortcut = ShortcutId::Desktop(settings::keybindings::Command::ToggleSensitiveText);
        let shortcut = settings::badge_combo(self.settings.keymap.get(shortcut));
        let button = header_icon_button_base(
            "sensitive-text-hidden",
            icon(icons::EYE_CLOSED).size(px(14.)).text_color(accent),
            |_, _, cx| crate::sensitive_text::toggle(cx),
        )
        .role(gpui::Role::Button)
        .aria_label(label.clone())
        .bg(fill)
        .hover(move |button| button.bg(hover))
        .tip(format!("{label} {shortcut}").trim_end().to_owned());
        // In line with the tabs where a page has them.
        let (height, top_pad) = if matches!(self.route, Route::Chat | Route::PullRequests) {
            (
                Theme::SESSION_TITLEBAR_HEIGHT,
                Theme::SESSION_TITLEBAR_TOP_PAD,
            )
        } else {
            (Theme::TITLEBAR_HEIGHT, Theme::TITLEBAR_TOP_PAD)
        };
        Some(
            div()
                .absolute()
                .top_0()
                .right(px(self.captions_right_pad(TITLEBAR_ACTION_EDGE_INSET)))
                .h(px(height))
                .pt(px(top_pad))
                .flex()
                .items_center()
                .child(button)
                .into_any_element(),
        )
    }

    /// The gutter around a right-hand inset card: above, below and on the
    /// window side. The board's own right gutter is the seam on its left, so
    /// there is one gap there, not two.
    pub(super) fn inset_pane_frame<E: Styled>(frame: E, gutter: f32) -> E {
        frame.py(px(gutter)).pr(px(gutter))
    }

    pub(super) fn workspace_sidebar_header(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let width = self.sidebar_now(cx);
        if self.workspace_gutter() == 0. || width < 1. {
            return Empty.into_any_element();
        }
        let rail = self.rail_enabled();
        let leading = if cfg!(target_os = "macos") && !self.fullscreen.unwrap_or(false) {
            80. - self.rail_width()
        } else if rail {
            12. + captions_past_rail(self.linux_left_caption_count())
        } else {
            12. + caption_buttons_width(self.linux_left_caption_count())
        };
        let theme = Theme::of(cx).clone();
        let interns = rail && self.list_section(cx) == navigation_rail::ListSection::Interns;
        let title = if interns { "Interns" } else { "Threads" };
        let actions = interns.then(|| self.new_intern_button(&theme, cx));
        let navigation = (!rail && matches!(self.route, Route::PullRequests))
            .then(|| self.render_titlebar_navigation(&theme, cx));
        let hide_label = if rail {
            "Hide the list"
        } else {
            "Hide projects panel"
        };
        self.titlebar_drag_region(
            "workspace-sidebar-titlebar",
            div()
                .absolute()
                .left(px(layout::GUTTER))
                .top(px(layout::GUTTER))
                .w(px((width - layout::GUTTER).max(0.)))
                .h(px(36.))
                .overflow_hidden()
                .pl(px(if rail { leading.max(16.) } else { leading }))
                .pr(px(4.))
                .flex()
                .items_center()
                .gap(px(6.))
                .when(!rail, |el| {
                    el.child(
                        div()
                            .debug_selector(|| "workspace-app-logo".into())
                            .size(px(16.))
                            .flex_none()
                            .child(icon(icons::ZUSE_LOGO).size_full().text_color(theme.text)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(tr(cx, msg::chat::top_bar_zuse_beta)),
                    )
                })
                .when(rail, |el| {
                    el.child(
                        div()
                            .debug_selector(|| "list-title".into())
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::typography::ui_rems(14.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(title),
                    )
                })
                .children(navigation)
                .child(
                    zuse_viewport::sidebar_controls::footer_button(
                        "workspace-hide-sidebar",
                        hide_label,
                    )
                    .debug_selector(|| "workspace-hide-sidebar".into())
                    .track_focus(&self.workspace_sidebar_focus)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .w(px(28.))
                    .child(
                        icon(icons::SPLIT_COLUMNS)
                            .size(px(14.))
                            .text_color(theme.text_muted),
                    )
                    .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            this.toggle_sidebar(cx);
                            cx.stop_propagation();
                        }
                    }))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx))),
                )
                .when_some(actions, |el, actions| {
                    el.child(
                        div()
                            .flex_none()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(actions),
                    )
                }),
            cx,
        )
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn the_sensitive_text_indicator_has_room_and_ends_hiding(cx: &mut gpui::TestAppContext) {
        const INDICATOR: &str = "sensitive-text-hidden";
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
            settings::init(Default::default(), dir.path(), cx);
        });
        let boot = EngineBootConfig {
            target: None,
            data_dir: dir.path().into(),
            ipc_port: 0,
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None,
            org_id: None,
            workos_client_id: None,
            default_harness: zuse_protocol::HarnessId::Mock,
        };
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let state = cx.new(|_| AppState::new());
            Shell::new(state, boot, cx)
        });
        let saved = || settings::UiSettings::load(dir.path()).hide_sensitive_text;
        let right_pad = |cx: &mut gpui::VisualTestContext| {
            shell.read_with(cx, |shell, cx| shell.titlebar_right_pad(0., cx))
        };
        let before = right_pad(cx);
        assert!(cx.debug_bounds(INDICATOR).is_none());

        cx.update(|_, cx| crate::sensitive_text::toggle(cx));
        cx.run_until_parked();
        assert!(saved());
        let button = cx.debug_bounds(INDICATOR).expect("the indicator");
        assert!(px(right_pad(cx) - before) >= button.size.width);

        cx.simulate_click(button.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        assert!(!saved());
        assert!(cx.debug_bounds(INDICATOR).is_none());
        assert_eq!(right_pad(cx), before);
    }
}
