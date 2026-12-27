//! The dashboard's two filters (session provider, computer) share one menu,
//! with its focus and dismissal.
use super::view::{PROVIDERS, column};
use super::*;
use crate::localization::message as tr;
use crate::{assets::icon, palette::rgb, settings_style as style, shell::BORDER};
use zuse_i18n::messages as msg;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Menu {
    Provider,
    Computer,
}
impl Menu {
    /// The element id of the button that opens it.
    pub(super) fn trigger(self) -> &'static str {
        match self {
            Self::Provider => "usage-provider",
            Self::Computer => "usage-computer",
        }
    }
}
pub(super) struct MenuOption {
    id: String,
    name: String,
    pub(super) selected: bool,
    action: Action,
}

impl UsageDashboard {
    /// A menu's choices, "all" first.
    pub(super) fn menu_options(&self, menu: Menu) -> Vec<MenuOption> {
        match menu {
            Menu::Provider => std::iter::once(MenuOption {
                id: "usage-provider-all".into(),
                name: "All providers".into(),
                selected: self.provider.is_none(),
                action: Action::Provider(None),
            })
            .chain(PROVIDERS.iter().map(|(_, id, name, _)| MenuOption {
                id: format!("usage-filter-{id}"),
                name: (*name).into(),
                selected: self.provider == Some(id),
                action: Action::Provider(Some(id)),
            }))
            .collect(),
            Menu::Computer => std::iter::once(MenuOption {
                id: "usage-computer-all".into(),
                name: "All computers".into(),
                selected: self.computer.is_none(),
                action: Action::Computer(None),
            })
            .chain(self.computers().map(|computer| MenuOption {
                id: format!("usage-computer-{}", computer.id),
                name: if computer.online {
                    computer.label.clone()
                } else {
                    format!("{} (offline)", computer.label)
                },
                selected: self.computer.as_ref() == Some(&computer.id),
                action: Action::Computer(Some(computer.id.clone())),
            }))
            .collect(),
        }
    }
    pub(super) fn filter_menu(
        &mut self,
        which: Menu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let options = self.menu_options(which);
        let name = options
            .iter()
            .find(|option| option.selected)
            .unwrap_or(&options[0])
            .name
            .clone();
        let open = self.menu == Some(which);
        // Shared by both triggers: only the open one's place matters.
        let painted = self.menu_bounds.clone();
        let mut trigger = self
            .text_button(which.trigger(), &name, false, Action::Menu(which), cx)
            .role(Role::ComboBox)
            .aria_expanded(open)
            .relative()
            .h(px(28.))
            .px(px(8.))
            .text_size(px(12.))
            .bg(style::card_bg())
            .border_1()
            .border_color(rgb(BORDER))
            .child(icon("alt-arrow-down").size(px(12.)).ml(px(6.)))
            .child(
                canvas(
                    move |bounds, _, _| {
                        if open {
                            painted.set(bounds);
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if matches!(
                    event.keystroke.key.as_str(),
                    "down" | "up" | "arrowdown" | "arrowup"
                ) {
                    if this.menu != Some(which) {
                        this.action(Action::Menu(which), window, cx);
                    } else {
                        this.menu_focus = Some(this.menu_cursor);
                        cx.notify();
                    }
                    cx.stop_propagation();
                }
            }));
        if open {
            let count = options.len();
            let trigger_bounds = self.menu_bounds.clone();
            let mut menu = column()
                .id(match which {
                    Menu::Provider => "usage-provider-options",
                    Menu::Computer => "usage-computer-options",
                })
                .role(Role::ListBox)
                .aria_label(match which {
                    Menu::Provider => {
                        tr(cx, msg::usage::usage_dashboard_filter_sessions_by_provider)
                    }
                    Menu::Computer => "Computer".into(),
                })
                .w(px(match which {
                    Menu::Provider => 160.,
                    Menu::Computer => 220.,
                }))
                .p(px(4.))
                .rounded(px(6.))
                .border_1()
                .border_color(rgb(BORDER))
                .bg(style::card_bg())
                .shadow_lg()
                .on_mouse_down_out(
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        if !trigger_bounds.get().contains(&event.position) {
                            this.menu = None;
                            this.menu_focus = None;
                            let previous = window.focused(cx);
                            let trigger = this.focus.get(which.trigger()).cloned();
                            window.defer(cx, move |window, cx| {
                                if window.focused(cx) == previous {
                                    if let Some(trigger) = trigger {
                                        window.focus(&trigger, cx);
                                    }
                                }
                            });
                            cx.notify();
                        }
                    }),
                )
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                    let cursor = match event.keystroke.key.as_str() {
                        "down" | "arrowdown" => (this.menu_cursor + 1) % count,
                        "up" | "arrowup" => (this.menu_cursor + count - 1) % count,
                        "home" => 0,
                        "end" => count - 1,
                        _ => return,
                    };
                    this.menu_cursor = cursor;
                    this.menu_focus = Some(cursor);
                    cx.notify();
                    cx.stop_propagation();
                }));
            let ids: Vec<_> = options.iter().map(|option| option.id.clone()).collect();
            for (i, option) in options.into_iter().enumerate() {
                let current = self.menu_cursor == i;
                menu = menu.child(
                    self.button(option.id, option.name.clone(), current, option.action, cx)
                        .role(Role::ListBoxOption)
                        .aria_selected(current)
                        .h(px(28.))
                        .justify_start()
                        .text_size(px(12.))
                        .child(div().min_w_0().truncate().child(option.name)),
                );
            }
            if let Some(id) = self.menu_focus.take().and_then(|i| ids.get(i))
                && let Some(focus) = self.focus.get(id)
            {
                window.focus(focus, cx);
            }
            trigger = trigger.child(deferred(
                div().absolute().top(px(32.)).right_0().child(menu),
            ));
        }
        trigger.into_any_element()
    }
}
