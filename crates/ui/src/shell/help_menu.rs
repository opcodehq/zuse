//! The help button beside Settings: every way to reach the people behind
//! Zuse, then the docs and the keyboard shortcuts.
use super::*;

struct Contact {
    id: &'static str,
    glyph: &'static str,
    label: &'static str,
    /// Shown at the end of the row where the label alone doesn't say it.
    detail: Option<&'static str>,
    url: &'static str,
    /// The label for someone without a paid plan, where it differs.
    unpaid: Option<&'static str>,
}

const EMAIL: &str = "support@zuse.sh";
const DOCS_URL: &str = "https://docs.zuse.sh/start";

const CONTACTS: [Contact; 3] = [
    Contact {
        id: "help-discord",
        glyph: icons::CONTACT_DISCORD,
        label: "Join our Discord",
        detail: None,
        url: "https://discord.gg/wzTGEwnDX2",
        unpaid: None,
    },
    Contact {
        id: "help-call",
        glyph: icons::CALENDAR,
        label: "Book a call",
        detail: None,
        url: "https://cal.com/swaraj-zuse",
        unpaid: Some("Want to upgrade? Book a call"),
    },
    Contact {
        id: "help-x",
        glyph: icons::CONTACT_X,
        label: "Message us on X",
        detail: Some("@zuse_sh"),
        url: "https://x.com/zuse_sh",
        unpaid: None,
    },
];

impl Contact {
    fn label(&self, unpaid: bool) -> &'static str {
        self.unpaid.filter(|_| unpaid).unwrap_or(self.label)
    }
}

/// A new email to us. It names the version and system, which is the first
/// thing we would ask, and nothing else about the person or their work.
fn email_url() -> String {
    format!(
        "mailto:{EMAIL}?subject=Zuse%20feedback&body=%0A%0A--%0AZuse%20{}%20on%20{}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
    )
}

fn help_row(
    id: &'static str,
    glyph: &'static str,
    label: &'static str,
    detail: Option<&'static str>,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    popover::menu_row(theme, false, id)
        .id(id)
        .debug_selector(move || id.into())
        .role(gpui::Role::MenuItem)
        .aria_label(label)
        .tab_index(0)
        .focus_visible(|s| s.bg(crate::theme::card_selected_bg()))
        .child(
            icon(glyph)
                .size(px(16.0))
                .flex_none()
                .text_color(theme.text_muted),
        )
        .child(div().flex_1().min_w_0().truncate().child(label))
        .when_some(detail, |row, detail| {
            row.child(
                div()
                    .flex_none()
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.text_muted)
                    .child(detail),
            )
        })
}

impl Shell {
    pub(super) fn close_help_menu(&mut self, cx: &mut Context<Self>) {
        if self.help_menu.begin_close() {
            popover::reap_popup(cx, |shell: &mut Self| &mut shell.help_menu);
            cx.notify();
        }
    }

    pub(super) fn render_help_trigger(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.help_menu.is_open();
        let rail = self.rail_enabled();
        let trigger = div()
            .id("help-trigger")
            .debug_selector(|| "help-trigger".into())
            .role(gpui::Role::Button)
            .aria_label("Help and feedback")
            .aria_expanded(open)
            .when(!open, |el| {
                el.anchored_tooltip(
                    if rail {
                        crate::tooltip::Placement::Beside
                    } else {
                        crate::tooltip::Placement::Below
                    },
                    |_, cx| {
                        cx.new(|_| SurfaceTabTooltip {
                            text: "Help and feedback".into(),
                        })
                        .into()
                    },
                )
            })
            .tab_index(0)
            .size(px(if rail {
                RAIL_FOOTER_BUTTON_SIZE
            } else {
                SIDEBAR_FOOTER_BUTTON_SIZE
            }))
            .flex_none()
            .rounded(px(if rail { 9.0 } else { 8.0 }))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .bg(if open {
                theme.glass_hover()
            } else {
                motion::hover_blend(
                    "help-trigger",
                    theme.glass_hover().opacity(0.0),
                    theme.glass_hover(),
                )
            })
            .on_hover(motion::hover_listener("help-trigger"))
            .focus_visible(|s| s.border_2().border_color(theme.accent))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.help_menu.note_trigger_press()),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                if this.help_menu.take_press_was_open() {
                    this.close_help_menu(cx);
                } else {
                    this.help_menu.open(());
                }
                cx.notify();
            }))
            .child(
                icon(icons::HELP_CIRCLE)
                    .size(px(if rail { 18.0 } else { 14.0 }))
                    .text_color(if open {
                        theme.text
                    } else {
                        motion::hover_blend("help-trigger", theme.text_muted, theme.text)
                    }),
            );
        // The menu is the button's neighbour, not its child: a click on a row
        // must not count as a click on the button.
        div()
            .relative()
            .flex_none()
            .child(trigger)
            .when(self.help_menu.get().is_some(), |el| {
                let closing = self.help_menu.closing_since();
                let menu = self.render_help_menu(theme, cx);
                el.child(popover::anchored_menu_above(
                    "help-menu-popover",
                    menu,
                    closing,
                ))
            })
            .into_any_element()
    }

    fn render_help_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let theme = &theme.for_popup();
        let unpaid = self.state.read(cx).cloud_access().withholds_cloud();
        let link = |row: gpui::Stateful<gpui::Div>, url: SharedString, cx: &mut Context<Self>| {
            row.on_click(cx.listener(move |this, _, _, cx| {
                this.close_help_menu(cx);
                cx.open_url(&url);
            }))
        };
        popover::popover_card(theme)
            .id("help-menu")
            .debug_selector(|| "help-menu".into())
            .role(gpui::Role::Menu)
            .w(px(248.0))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_help_menu(cx)))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(link(
                help_row(
                    "help-email",
                    icons::AUTOMATION_MAIL,
                    "Email us",
                    Some(EMAIL),
                    theme,
                ),
                email_url().into(),
                cx,
            ))
            .children(CONTACTS.iter().map(|contact| {
                link(
                    help_row(
                        contact.id,
                        contact.glyph,
                        contact.label(unpaid),
                        contact.detail,
                        theme,
                    ),
                    contact.url.into(),
                    cx,
                )
            }))
            .child(
                help_row("help-bug", icons::ACTION_DEBUG, "Report a bug", None, theme).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.close_help_menu(cx);
                        this.open_bug_report(cx);
                    }),
                ),
            )
            .child(popover::menu_separator())
            .child(link(
                help_row("help-docs", icons::DOCUMENT, "Docs", None, theme),
                DOCS_URL.into(),
                cx,
            ))
            .child(
                help_row(
                    "help-shortcuts",
                    icons::KEYBOARD,
                    "Keyboard shortcuts",
                    None,
                    theme,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.close_help_menu(cx);
                    this.open_settings(SettingsSection::Shortcuts, cx);
                })),
            )
            .child(popover::menu_separator())
            .child(
                div()
                    .px(px(8.0))
                    .py(px(4.0))
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.text_muted)
                    .child(concat!("Zuse ", env!("CARGO_PKG_VERSION"))),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_email_names_the_version_and_the_system_only() {
        let url = email_url();
        assert!(url.starts_with("mailto:support@zuse.sh?subject=Zuse%20feedback&body="));
        assert!(url.ends_with(&format!(
            "Zuse%20{}%20on%20{}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS
        )));
        assert!(!url.contains(' '));
    }

    #[test]
    fn every_way_to_reach_us_is_a_different_secure_link() {
        let urls: std::collections::HashSet<_> = CONTACTS.iter().map(|c| c.url).collect();
        let ids: std::collections::HashSet<_> = CONTACTS.iter().map(|c| c.id).collect();
        assert_eq!((urls.len(), ids.len()), (CONTACTS.len(), CONTACTS.len()));
        assert!(urls.iter().all(|url| url.starts_with("https://")));
    }

    #[test]
    fn only_the_call_reads_differently_without_a_paid_plan() {
        let differs = |contact: &&Contact| contact.label(true) != contact.label(false);
        let calls: Vec<_> = CONTACTS.iter().filter(differs).map(|c| c.id).collect();
        assert_eq!(calls, ["help-call"]);
        assert_eq!(CONTACTS[1].label(false), "Book a call");
    }

    #[gpui::test]
    fn escape_closes_the_menu_before_anything_below_it(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
            crate::history::init(
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                cx,
            );
        });
        let window = cx.add_window(|_, cx| {
            let state = cx.new(|_| AppState::new());
            Shell::new(
                state,
                EngineBootConfig {
                    target: None,
                    data_dir: dir.path().into(),
                    ipc_port: 0,
                    edge_url: "http://127.0.0.1:1".into(),
                    edge_token: None,
                    org_id: None,
                    workos_client_id: None,
                    default_harness: zuse_protocol::HarnessId::Mock,
                },
                cx,
            )
        });
        window
            .update(cx, |shell, _, cx| {
                shell.help_menu.open(());
                assert!(shell.capture_escape_surface(cx));
                assert!(!shell.help_menu.is_open());
            })
            .unwrap();
    }
}
