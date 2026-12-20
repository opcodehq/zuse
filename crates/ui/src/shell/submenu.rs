//! Shared hover-submenu machinery and neutral cloud-link RPC helper for context menus.
//!
//! Used by the chat menu (Copy, Slack) and the Intern menu (Slack, Discord) so
//! Slack and Discord remain peer modules with no cross-dependencies.
use super::*;

/// Hover-intent keys of the Intern menu's rows that own a submenu.
pub(super) const INTERN_MENU_ROW_SLACK: u8 = 3;
pub(super) const INTERN_MENU_ROW_DISCORD: u8 = 5;
/// A row key that owns no submenu: switching to it closes any open one.
const NO_SUBMENU: u8 = u8::MAX;
const COPY_SUBMENU_WIDTH: f32 = 232.0;

/// The context menu a submenu hangs off.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum SubmenuHost {
    Chat,
    Intern,
}

/// Pointer intent and geometry of a context menu's open submenu.
#[derive(Default)]
pub(super) struct Submenu {
    pub(super) intent: popover::HoverIntent<u8>,
    /// The open submenu's painted bounds: presses inside it are inside the menu.
    pub(super) bounds: Option<gpui::Bounds<Pixels>>,
    /// Opens to the left of the menu when the right side has no room.
    pub(super) left: bool,
    /// Clicked open: leaving it no longer closes it, so its inputs can be used.
    pub(super) pinned: bool,
}

impl Submenu {
    pub(super) fn reset(&mut self) {
        self.intent.reset();
        self.pinned = false;
    }
}

pub(super) struct Trigger {
    pub(super) host: SubmenuHost,
    pub(super) key: u8,
    pub(super) id: &'static str,
    pub(super) chat_id: String,
    pub(super) glyph: &'static str,
    pub(super) label: SharedString,
    pub(super) status: Option<SharedString>,
    pub(super) open: bool,
    pub(super) width: f32,
    /// When set, clicking the row pins the submenu open and runs this focus hook.
    pub(super) on_pin: Option<fn(&mut Shell, &mut Window, &mut Context<Shell>)>,
}

impl Shell {
    pub(super) fn submenu(&mut self, host: SubmenuHost) -> &mut Submenu {
        match host {
            SubmenuHost::Chat => &mut self.chat_submenu,
            SubmenuHost::Intern => &mut self.intern_ui.submenu,
        }
    }

    pub(super) fn submenu_ref(&self, host: SubmenuHost) -> &Submenu {
        match host {
            SubmenuHost::Chat => &self.chat_submenu,
            SubmenuHost::Intern => &self.intern_ui.submenu,
        }
    }

    fn host_menu_open(&self, host: SubmenuHost) -> bool {
        match host {
            SubmenuHost::Chat => self.chat_menu.is_open(),
            SubmenuHost::Intern => self.intern_ui.menu.is_open(),
        }
    }

    /// The row key whose submenu is open, if any.
    pub(super) fn open_submenu_key(&self, host: SubmenuHost) -> Option<u8> {
        match host {
            SubmenuHost::Chat => self.chat_menu.as_open().and_then(|menu| match menu.page {
                ChatMenuPage::Root | ChatMenuPage::Snooze => None,
                ChatMenuPage::Copy => Some(CHAT_MENU_ROW_COPY),
                ChatMenuPage::Slack => Some(CHAT_MENU_ROW_SLACK),
            }),
            SubmenuHost::Intern => self
                .intern_ui
                .menu
                .as_open()
                .and(self.intern_ui.open_submenu),
        }
    }

    /// Show the submenu row `key` owns; rows without one close any open submenu.
    pub(super) fn set_submenu(&mut self, host: SubmenuHost, key: u8, cx: &mut Context<Self>) {
        let changed = match host {
            SubmenuHost::Chat => {
                let page = match key {
                    CHAT_MENU_ROW_COPY => ChatMenuPage::Copy,
                    CHAT_MENU_ROW_SLACK => ChatMenuPage::Slack,
                    _ => ChatMenuPage::Root,
                };
                match self.chat_menu.open_mut() {
                    Some(menu) if menu.page != page => {
                        menu.page = page;
                        true
                    }
                    _ => false,
                }
            }
            SubmenuHost::Intern => {
                let open =
                    matches!(key, INTERN_MENU_ROW_SLACK | INTERN_MENU_ROW_DISCORD).then_some(key);
                if self.intern_ui.menu.is_open() && self.intern_ui.open_submenu != open {
                    self.intern_ui.open_submenu = open;
                    true
                } else {
                    false
                }
            }
        };
        if changed {
            let submenu = self.submenu(host);
            submenu.pinned = false;
            submenu.bounds = None;
            cx.notify();
        }
    }

    pub(super) fn close_submenu_host(&mut self, host: SubmenuHost, cx: &mut Context<Self>) {
        match host {
            SubmenuHost::Chat => self.close_chat_menu(cx),
            SubmenuHost::Intern => self.close_intern_menu(cx),
        }
    }

    /// Pointer intent over a menu row: hovering a row with a submenu opens it,
    /// any other row closes it after a grace corridor while moving toward the
    /// open submenu. A pinned submenu stays until another row is clicked.
    fn hover_submenu_row(
        &mut self,
        host: SubmenuHost,
        key: u8,
        pointer: Point<Pixels>,
        moved: bool,
        cx: &mut Context<Self>,
    ) {
        let current = self.open_submenu_key(host);
        if self.submenu_ref(host).pinned && current.is_some() {
            return;
        }
        let submenu = self.submenu(host);
        let (bounds, left) = (submenu.bounds, submenu.left);
        let action = if moved {
            submenu
                .intent
                .moved(current.as_ref(), &key, pointer, bounds, left)
        } else {
            submenu
                .intent
                .enter(current.as_ref(), &key, pointer, bounds, left)
        };
        match action {
            popover::HoverAction::None => {}
            popover::HoverAction::Open => {
                self.set_submenu(host, key, cx);
                self.submenu(host).intent.record_origin(pointer);
            }
            popover::HoverAction::Defer => {
                self.submenu(host).intent.defer(cx, move |this, cx| {
                    if this.host_menu_open(host)
                        && this.submenu_ref(host).intent.pending() == Some(&key)
                    {
                        this.submenu(host).intent.cancel();
                        this.set_submenu(host, key, cx);
                        this.submenu(host).intent.record_origin(pointer);
                    }
                });
            }
        }
    }

    /// Wrap a menu row in the hover surface that feeds [`Self::hover_submenu_row`].
    pub(super) fn submenu_hover_row(
        &self,
        host: SubmenuHost,
        key: u8,
        row: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = match host {
            SubmenuHost::Chat => "chat-menu-hover",
            SubmenuHost::Intern => "intern-menu-hover",
        };
        div()
            .id((id, key as usize))
            .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                if *hovered {
                    this.hover_submenu_row(host, key, window.mouse_position(), false, cx);
                } else {
                    this.submenu(host).intent.leave(&key);
                }
            }))
            .on_mouse_move(
                cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                    this.hover_submenu_row(host, key, event.position, true, cx);
                }),
            )
            .child(row)
            .into_any_element()
    }

    pub(super) fn chat_menu_hover_row(
        &self,
        key: u8,
        row: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.submenu_hover_row(SubmenuHost::Chat, key, row, cx)
    }

    /// Record where a submenu card painted so presses inside it do not close the menu.
    pub(super) fn measure_submenu_bounds(
        &self,
        host: SubmenuHost,
        card: gpui::Div,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entity = cx.entity().downgrade();
        card.child(
            gpui::canvas(
                move |bounds, _, cx| {
                    let _ = entity.update(cx, |this, _| {
                        this.submenu(host).bounds = Some(bounds);
                    });
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .into_any_element()
    }

    /// A row that opens its submenu beside the menu on hover (or click), on
    /// whichever side has room.
    pub(super) fn render_submenu_trigger(
        &mut self,
        trigger: Trigger,
        submenu: Option<AnyElement>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Trigger {
            host,
            key,
            id,
            chat_id,
            glyph,
            label,
            status,
            open,
            width,
            on_pin,
        } = trigger;
        let entity = cx.entity().downgrade();
        let exit_entity = entity.clone();
        let mut row = popover::menu_row_nav(theme, open, false, format!("{id}-{chat_id}"))
            .id(id)
            .relative()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.submenu(host).intent.reset();
                this.set_submenu(host, key, cx);
                if let Some(pin) = on_pin {
                    this.submenu(host).pinned = true;
                    pin(this, window, cx);
                }
                cx.stop_propagation();
            }))
            .child(icon(glyph).size(px(16.0)).text_color(theme.text_muted))
            .child(div().flex_1().child(label))
            .when_some(status, |row, status| {
                row.child(
                    div()
                        .text_size(crate::typography::text_xs())
                        .text_color(theme.text_muted)
                        .child(status),
                )
            })
            .child(
                icon(icons::ALT_ARROW_RIGHT)
                    .size(px(14.0))
                    .text_color(theme.text_muted),
            )
            .child(
                gpui::canvas(
                    move |bounds, window, cx| {
                        let left = bounds.right() + px(width + 12.0) > window.viewport_size().width;
                        let _ = entity.update(cx, |this, cx| {
                            if this.submenu_ref(host).left != left {
                                this.submenu(host).left = left;
                                cx.notify();
                            }
                        });
                    },
                    move |trigger, _, window, _| {
                        if !open {
                            return;
                        }
                        // Leaving the trigger anywhere but toward the submenu
                        // closes it, as in the sidebar options menu.
                        window.on_mouse_event(move |event: &gpui::MouseMoveEvent, phase, _, cx| {
                            if phase != gpui::DispatchPhase::Bubble {
                                return;
                            }
                            let _ = exit_entity.update(cx, |this, cx| {
                                let submenu = this.submenu(host);
                                if submenu.pinned {
                                    return;
                                }
                                let (bounds, left) = (submenu.bounds, submenu.left);
                                if submenu.intent.contains_pointer(
                                    trigger,
                                    bounds,
                                    event.position,
                                    left,
                                ) {
                                    return;
                                }
                                submenu.intent.reset();
                                this.set_submenu(host, NO_SUBMENU, cx);
                            });
                        });
                    },
                )
                .absolute()
                .inset_0(),
            );
        if let Some(submenu) = submenu {
            let left = self.submenu_ref(host).left;
            row = row.child(popover::nested_menu(
                format!("{id}-submenu-{chat_id}"),
                submenu,
                left,
            ));
        }
        row.into_any_element()
    }

    /// The chat menu's Copy row and, when open, its submenu.
    pub(super) fn render_chat_copy_trigger(
        &mut self,
        on: &RowComputer,
        chat_id: &str,
        open: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let submenu = open.then(|| self.render_chat_copy_submenu(on, chat_id, theme, cx));
        self.render_submenu_trigger(
            Trigger {
                host: SubmenuHost::Chat,
                key: CHAT_MENU_ROW_COPY,
                id: "chat-menu-copy",
                chat_id: chat_id.to_owned(),
                glyph: icons::COPY,
                label: "Copy".into(),
                status: None,
                open,
                width: COPY_SUBMENU_WIDTH,
                on_pin: None,
            },
            submenu,
            theme,
            cx,
        )
    }

    /// Run a cloud-link RPC (Slack or Discord) on the engine hosting the active
    /// menu target; `apply` receives the response's `data`.
    pub(super) fn spawn_intern_link_rpc(
        &mut self,
        method: &'static str,
        params: serde_json::Value,
        unavailable: String,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut Self, Result<serde_json::Value, String>, &mut Context<Self>) + 'static,
    ) -> Task<()> {
        let mut params = params;
        let cloud = self.intern_ui.menu.as_open().and_then(|(_, intern, _)| {
            self.state
                .read(cx)
                .cloud_intern_workspaces
                .get(intern)
                .filter(|workspace| !workspace.trim().is_empty())
                .map(|workspace| (workspace.clone(), intern.clone()))
        });
        if let Some((workspace, intern)) = &cloud {
            params["cloudWorkspaceId"] = serde_json::json!(workspace);
            params["internId"] = serde_json::json!(intern);
        }
        let state = if cloud.is_some() {
            self.state.clone()
        } else {
            self.slack_links
                .computer
                .as_deref()
                .and_then(|key| self.row_computer(key, cx))
                .map_or_else(|| self.state.clone(), |on| on.source.client(cx))
        };
        let engine = crate::computers::serving_engine(state.read(cx), cx);
        let job = engine.map(|engine| {
            Tokio::spawn(cx, async move {
                engine
                    .client()
                    .call_scoped(method, params)
                    .await
                    .map_err(|e| e.to_string())
            })
        });
        cx.spawn(async move |this, cx| {
            let result = match job {
                Some(job) => job.await.unwrap_or_else(|e| Err(e.to_string())),
                None => Err(unavailable),
            };
            let _ = this.update(cx, |this, cx| {
                apply(this, result.map(|value| value["data"].clone()), cx);
                cx.notify();
            });
        })
    }
}
