use super::*;
use crate::computer::Tone;

const HEADER: f32 = 34.;
/// The player's border and the picture's side and bottom inset.
const INSET: f32 = 5.;

pub(super) struct Player {
    pub pane: Entity<crate::computer::ComputerPane>,
    _observe: Subscription,
    position: Option<Point<Pixels>>,
    width: f32,
    pub visible: bool,
    pub minimized: bool,
    expanded: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn player_stays_reachable_after_drag_resize_and_window_shrink() {
        for viewport in [(1320., 880.), (640., 480.), (320., 240.)] {
            for position in [
                None,
                Some(gpui::point(px(-500.), px(-500.))),
                Some(gpui::point(px(5000.), px(5000.))),
            ] {
                for (minimized, expanded) in [(false, false), (true, false), (false, true)] {
                    for aspect in [None, Some(0.1), Some(0.5), Some(1.6), Some(50.)] {
                        let rect = player_rect(
                            viewport,
                            720.,
                            aspect,
                            position,
                            minimized,
                            expanded,
                            viewport.1 - 160.,
                        );
                        assert!(rect.x >= 0. && rect.y >= 0.);
                        assert!(
                            rect.x + rect.width <= viewport.0 && rect.y + rect.height <= viewport.1
                        );
                        assert!(rect.width > 0. && rect.height > 0.);
                    }
                }
            }
        }
    }
    #[test]
    fn initial_player_sits_above_the_composer_and_minimizes_to_chrome() {
        let rect = player_rect((1320., 880.), 352., Some(1.6), None, false, false, 700.);
        assert_eq!(rect.width, 352.);
        assert!(rect.y + rect.height < 700.);
        assert_eq!(
            player_rect((1320., 880.), 352., None, None, true, false, 700.).height,
            36.
        );
    }
    #[test]
    fn the_picture_fits_the_window_without_empty_bars() {
        for aspect in [1., 1.6, 2.2] {
            let rect = player_rect((1320., 880.), 352., Some(aspect), None, false, false, 700.);
            let picture = (rect.width - 2. * INSET, rect.height - HEADER - INSET - 1.);
            assert!((picture.0 / picture.1 - aspect).abs() < 0.01, "{picture:?}");
        }
    }
    #[test]
    fn a_player_needs_a_window_the_agent_really_observed() {
        use zuse_protocol::desktop::State;
        // What a failed search for an app used to publish, and what opened an
        // empty player titled after it.
        let failed = State {
            phase: "error".into(),
            tool: Some("desktop_windows".into()),
            app: Some("Zuse".into()),
            error: Some("App must match exactly one running application".into()),
            ..State::default()
        };
        let observed = State {
            pid: Some(10),
            window_id: Some(7),
            ..State::default()
        };
        assert_eq!(presence(&failed, false, false), Presence::None);
        assert_eq!(presence(&failed, true, false), Presence::None);
        assert_eq!(presence(&observed, false, false), Presence::Open);
        // Closing it is respected, but leaves the chip to bring it back.
        assert_eq!(presence(&observed, false, true), Presence::Closed);
        assert_eq!(presence(&observed, true, true), Presence::Keep);
    }
}
/// What new activity does to a chat's player.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Presence {
    /// Nothing has been observed, so there is nothing to show.
    None,
    Keep,
    Open,
    /// The user closed it: only the chip.
    Closed,
}
fn presence(state: &zuse_protocol::desktop::State, exists: bool, dismissed: bool) -> Presence {
    match (state.target(), exists, dismissed) {
        (None, ..) => Presence::None,
        (_, true, _) => Presence::Keep,
        (_, false, false) => Presence::Open,
        (_, false, true) => Presence::Closed,
    }
}
pub(super) struct ComputerDrag;
#[derive(Clone, Copy)]
pub(super) enum PlayerAction {
    Minimize,
    Expand,
    Close,
    Restore,
}
pub(super) struct PlayerDrag {
    key: String,
    pointer: Point<Pixels>,
    origin: Point<Pixels>,
    width: f32,
    resize: bool,
}
#[derive(Clone, Copy, Debug)]
struct PlayerRect {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}
fn player_rect(
    viewport: (f32, f32),
    width: f32,
    aspect: Option<f32>,
    position: Option<Point<Pixels>>,
    minimized: bool,
    expanded: bool,
    composer_top: f32,
) -> PlayerRect {
    let (vw, vh) = viewport;
    let available = (vw - 32.).max(0.);
    let width = if minimized {
        240_f32.min(available)
    } else if expanded {
        (vw - 80.).min(880.).max(0.)
    } else {
        width.clamp(280_f32.min(available), 720_f32.min(available))
    };
    let height = if minimized {
        (HEADER + 2.).min((vh - 64.).max(0.))
    } else {
        // Follow the window's own shape; extreme ones are letterboxed instead.
        let picture = (width - 2. * INSET) / aspect.unwrap_or(1.6).clamp(0.7, 3.);
        (picture + HEADER + INSET + 1.).min((vh - 80.).max(0.))
    };
    let (x, y) = if expanded {
        ((vw - width) * 0.5, (vh - height) * 0.5)
    } else if let Some(p) = position {
        (f32::from(p.x), f32::from(p.y))
    } else {
        (vw - width - 20., composer_top - height - 16.)
    };
    PlayerRect {
        x: x.clamp(16_f32.min(vw), (vw - width - 16.).max(16_f32.min(vw))),
        y: y.clamp(48_f32.min(vh), (vh - height - 16.).max(48_f32.min(vh))),
        width,
        height,
    }
}

impl Shell {
    pub(super) fn computer_action(
        &mut self,
        key: &str,
        action: PlayerAction,
        cx: &mut Context<Self>,
    ) {
        if let Some(player) = self.computers.get_mut(key) {
            match action {
                PlayerAction::Minimize => {
                    player.minimized = true;
                    player.expanded = false;
                }
                PlayerAction::Expand => {
                    player.expanded = !player.expanded;
                    player.minimized = false;
                }
                PlayerAction::Close => {
                    player.visible = false;
                    let (chat, turn) = player.pane.read(cx).turn();
                    self.computer_dismissed.insert(chat.into(), turn);
                }
                PlayerAction::Restore => {
                    player.visible = true;
                    player.minimized = false;
                    self.computer_dismissed
                        .remove(player.pane.read(cx).turn().0);
                }
            }
            cx.notify();
        }
    }
    fn computer_button(
        &self,
        key: &str,
        id: &'static str,
        label: &'static str,
        glyph: &'static str,
        action: PlayerAction,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = Theme::of(cx).clone();
        let click_key = key.to_owned();
        let key_key = click_key.clone();
        div()
            .id(id)
            .role(gpui::Role::Button)
            .aria_label(label)
            .tab_index(0)
            .size(px(24.))
            .flex_none()
            .rounded(px(5.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_color(theme.text_muted)
            .hover(|s| s.bg(theme.element_hover).text_color(theme.text_strong))
            .focus_visible(|s| s.border_1().border_color(theme.accent))
            .tooltip(crate::settings::widgets::text_tooltip(label))
            .child(icon(glyph).size(px(12.)).text_color(theme.text_muted))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.computer_action(&click_key, action, cx);
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    this.computer_action(&key_key, action, cx);
                    cx.stop_propagation();
                }
            }))
    }
    pub(super) fn render_computer_player(
        &mut self,
        viewport: gpui::Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !matches!(self.route, Route::Chat) || self.active_chat.is_empty() {
            return None;
        }
        let key = self.panel_key(cx);
        let player = self.computers.get(&key)?;
        let theme = Theme::of(cx).clone();
        if !player.visible {
            let reopen = key.clone();
            return Some(
                div()
                    .absolute()
                    .right(px(20.))
                    .bottom(px(192_f32.min((f32::from(viewport.height) - 80.).max(12.))))
                    .id("computer-reopen")
                    .role(gpui::Role::Button)
                    .aria_label("Show computer preview")
                    .tab_index(0)
                    .h(px(28.))
                    .px(px(10.))
                    .rounded(px(8.))
                    .bg(theme.surface_card)
                    .shadow_md()
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.text_muted)
                    .child(
                        icon(icons::MONITOR)
                            .size(px(12.))
                            .text_color(theme.text_muted),
                    )
                    .child("Computer")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.computer_action(&reopen, PlayerAction::Restore, cx)
                    }))
                    .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            this.computer_action(&key, PlayerAction::Restore, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .into_any_element(),
            );
        }
        let composer_top = self
            .composer
            .read(cx)
            .surface_bounds()
            .get()
            .map(|b| f32::from(b.top()))
            .unwrap_or(f32::from(viewport.height) - 180.);
        let rect = player_rect(
            (f32::from(viewport.width), f32::from(viewport.height)),
            player.width,
            player.pane.read(cx).aspect(),
            player.position,
            player.minimized,
            player.expanded,
            composer_top,
        );
        let (pane, minimized, expanded, width) = (
            player.pane.clone(),
            player.minimized,
            player.expanded,
            rect.width,
        );
        let ((app, window), (tone, status), error) = {
            let pane = pane.read(cx);
            (pane.title(), pane.status(), pane.action_error())
        };
        let (dot, status_color) = match tone {
            Tone::Live => (theme.success, theme.text_muted),
            Tone::Quiet => (theme.text_faint, theme.text_muted),
            Tone::Warning => (theme.warning, theme.warning),
            Tone::Danger => (theme.danger, theme.danger),
        };
        let drag_key = key.clone();
        let keyboard_key = key.clone();
        let resize_key = key.clone();
        let escape_key = key.clone();
        let title = div()
            .id("computer-player-handle")
            .role(gpui::Role::Group)
            .aria_label("Computer preview. Use arrow keys to move.")
            .tab_index(0)
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .gap(px(7.))
            .cursor_grab()
            .text_size(crate::typography::text_xs())
            .child(div().size(px(6.)).flex_none().rounded_full().bg(dot))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.text_strong)
                    .child(app),
            )
            .when_some(window.filter(|_| !minimized), |view, window| {
                view.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.text_muted)
                        .child(window),
                )
            })
            .focus_visible(|s| s.bg(theme.element_hover))
            .when(!expanded, |view| {
                view.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        this.computer_drag = Some(PlayerDrag {
                            key: drag_key.clone(),
                            pointer: event.position,
                            origin: gpui::point(px(rect.x), px(rect.y)),
                            width,
                            resize: false,
                        });
                        cx.stop_propagation();
                    }),
                )
                .on_drag(ComputerDrag, |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.new(|_| DragGhost)
                })
            })
            .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                if expanded {
                    return;
                }
                let delta = match event.keystroke.key.as_str() {
                    "left" => (-16., 0.),
                    "right" => (16., 0.),
                    "up" => (0., -16.),
                    "down" => (0., 16.),
                    _ => return,
                };
                if let Some(player) = this.computers.get_mut(&keyboard_key) {
                    player.position = Some(gpui::point(px(rect.x + delta.0), px(rect.y + delta.1)));
                }
                cx.notify();
                cx.stop_propagation();
            }));
        let mut header = div()
            .w_full()
            .h(px(HEADER))
            .flex_none()
            .pl(px(10.))
            .pr(px(6.))
            .flex()
            .items_center()
            .gap(px(2.))
            .child(title);
        if !status.is_empty() && (!minimized || error.is_some()) {
            header = header.child(
                div()
                    .id("computer-player-status")
                    .flex_none()
                    .px(px(6.))
                    .text_size(crate::typography::text_xs())
                    .text_color(status_color)
                    .child(status)
                    .when_some(error, |view, error| {
                        view.tooltip(crate::settings::widgets::text_tooltip(error))
                    }),
            );
        }
        if !minimized {
            header = header.child(self.computer_button(
                &key,
                "computer-minimize",
                "Minimize preview",
                icons::WINDOW_MINIMIZE,
                PlayerAction::Minimize,
                cx,
            ));
        }
        header = header
            .child(self.computer_button(
                &key,
                "computer-expand",
                if minimized {
                    "Restore preview"
                } else if expanded {
                    "Restore size"
                } else {
                    "Expand preview"
                },
                if expanded {
                    icons::COLLAPSE_ARROWS
                } else {
                    icons::EXPAND_ARROWS
                },
                if minimized {
                    PlayerAction::Restore
                } else {
                    PlayerAction::Expand
                },
                cx,
            ))
            .child(self.computer_button(
                &key,
                "computer-close",
                "Close preview",
                icons::CLOSE,
                PlayerAction::Close,
                cx,
            ));
        let card = div()
            .id("computer-player")
            .absolute()
            .left(px(rect.x))
            .top(px(rect.y))
            .w(px(rect.width))
            .h(px(rect.height))
            .occlude()
            .rounded(px(12.))
            .border_1()
            .border_color(theme.popover_glass_border())
            .bg(crate::popover::surface_bg(&theme))
            .shadow(theme.popover_glass_shadows())
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            )
            .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.computer_action(
                        &escape_key,
                        if expanded {
                            PlayerAction::Expand
                        } else {
                            PlayerAction::Minimize
                        },
                        cx,
                    );
                    cx.stop_propagation();
                }
            }))
            .child(header)
            .when(!minimized, |view| {
                view.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .px(px(INSET - 1.))
                        .pb(px(INSET - 1.))
                        .child(pane),
                )
            })
            .when(!minimized && !expanded, |view| {
                view.child(
                    div()
                        .id("computer-player-resize")
                        .absolute()
                        .right_0()
                        .bottom_0()
                        .size(px(12.))
                        .cursor_nwse_resize()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                this.computer_drag = Some(PlayerDrag {
                                    key: resize_key.clone(),
                                    pointer: event.position,
                                    origin: gpui::point(px(rect.x), px(rect.y)),
                                    width,
                                    resize: true,
                                });
                                cx.stop_propagation();
                            }),
                        )
                        .on_drag(ComputerDrag, |_, _, _, cx| {
                            cx.stop_propagation();
                            cx.new(|_| DragGhost)
                        }),
                )
            });
        Some(card.into_any_element())
    }
    pub(super) fn on_computer_drag(
        &mut self,
        event: &gpui::DragMoveEvent<ComputerDrag>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.computer_drag.as_ref() else {
            return;
        };
        let dx = f32::from(event.event.position.x - drag.pointer.x);
        let dy = f32::from(event.event.position.y - drag.pointer.y);
        if let Some(player) = self.computers.get_mut(&drag.key) {
            if drag.resize {
                let delta = if dx.abs() > dy.abs() * 1.6 {
                    dx
                } else {
                    dy * 1.6
                };
                player.width = (drag.width + delta).clamp(280., 720.);
                player.position = Some(drag.origin);
            } else {
                player.position = Some(gpui::point(drag.origin.x + px(dx), drag.origin.y + px(dy)));
            }
            cx.notify();
        }
    }
    /// Applies one report of the agent's desktop activity to its chat's player.
    pub(super) fn apply_computer_activity(
        &mut self,
        activity: zuse_protocol::desktop::State,
        cx: &mut Context<Self>,
    ) {
        let key = self.panel_key(cx);
        let next = presence(
            &activity,
            self.computers.contains_key(&key),
            self.state
                .read(cx)
                .selected_chat_row()
                .and_then(|chat| self.computer_dismissed.get(&chat.id))
                == Some(&activity.turn),
        );
        match next {
            Presence::None => {
                if let Some(player) = self.computers.remove(&key) {
                    player
                        .pane
                        .update(cx, |pane, cx| pane.set_active(false, cx));
                    cx.notify();
                }
                return;
            }
            Presence::Keep => {
                // The end of the turn it was closed in may have gone unseen.
                if let Some(player) = self.computers.get_mut(&key)
                    && player.pane.read(cx).turn().1 != activity.turn
                {
                    player.visible = true;
                }
            }
            Presence::Open | Presence::Closed => {
                let state = self.state.read(cx);
                let (Some(engine), Some(chat)) =
                    (state.engine().cloned(), state.selected_chat_row())
                else {
                    return;
                };
                let (chat, host) = (chat.id.clone(), chat.device_id.clone());
                let pane = cx.new(|_| crate::computer::ComputerPane::new(engine, chat, host));
                self.computers.insert(
                    key.clone(),
                    Player {
                        // The header shows the pane's title and status.
                        _observe: cx.observe(&pane, |_, _, cx| cx.notify()),
                        pane,
                        position: None,
                        width: 352.,
                        visible: next == Presence::Open,
                        minimized: false,
                        expanded: false,
                    },
                );
            }
        }
        if let Some(player) = self.computers.get(&key) {
            player
                .pane
                .update(cx, |pane, cx| pane.set_state(activity, cx));
        }
        cx.notify();
    }

    /// Workspaces of computers that are not on screen do not render, so they
    /// cannot stop their own previews. The one on screen manages its own.
    pub(super) fn stop_hidden_computer_players(&self, cx: &mut Context<Self>) {
        if self.active_remote_workspace.is_some() {
            self.stop_computer_players(cx);
        }
        for (index, workspace) in self.remote_workspaces.iter().enumerate() {
            if self.active_remote_workspace != Some(index) {
                workspace
                    .shell
                    .update(cx, |shell, cx| shell.stop_computer_players(cx));
            }
        }
    }
    fn stop_computer_players(&self, cx: &mut Context<Self>) {
        for player in self.computers.values() {
            player
                .pane
                .update(cx, |pane, cx| pane.set_active(false, cx));
        }
    }

    pub(super) fn watch_computer_activity(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let key = state
            .selected_chat_row()
            .map(|chat| (chat.id.clone(), chat.device_id.clone()));
        if self.computer_watch_key == key && (key.is_none() || self.computer_watch.is_some()) {
            return;
        }
        self.computer_watch = None;
        self.computer_drag = None;
        self.computer_watch_key = key.clone();
        let (Some(key), Some(engine)) = (key, state.engine().cloned()) else {
            return;
        };
        self.computer_watch = Some(cx.spawn(async move |this, cx| {
            let mut wait = Duration::from_secs(1);
            let mut engine = engine;
            loop {
                let stream = engine
                    .client()
                    .subscribe_checked(
                        methods::WATCH_DESKTOP,
                        serde_json::json!({"chatId":key.0,"targetDeviceId":key.1}),
                    )
                    .await;
                let mut stream = match stream {
                    Ok(stream) => Some(stream),
                    // Still reconnecting. Any other refusal is final.
                    Err(zuse_rpc::RpcError::Closed | zuse_rpc::RpcError::Transport(_)) => None,
                    Err(_) => return,
                };
                while let Some(stream) = &mut stream
                    && let Some(value) = stream.recv().await
                {
                    let Ok(activity) = serde_json::from_value(value) else {
                        return;
                    };
                    wait = Duration::from_secs(1);
                    let applied = this.update(cx, |this, cx| {
                        if this.computer_watch_key.as_ref() == Some(&key) {
                            this.apply_computer_activity(activity, cx);
                        }
                    });
                    if applied.is_err() {
                        return;
                    }
                }
                // The connection dropped: follow the engine that replaces it.
                cx.background_executor().timer(wait).await;
                wait = (wait * 2).min(Duration::from_secs(60));
                match this.update(cx, |this, cx| this.state.read(cx).engine().cloned()) {
                    Ok(Some(current)) => engine = current,
                    Ok(None) => {}
                    Err(_) => return,
                }
            }
        }));
    }
}
