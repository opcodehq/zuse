//! The quiet mark in the sidebar while Zuse keeps a computer awake. It names
//! the chat and opens the setting.
use super::*;
use crate::settings::keep_awake::Computer;

impl Shell {
    /// The computers the setting covers: every one that is connected.
    pub(super) fn keep_awake_computers(&self, cx: &App) -> Vec<Computer> {
        self.settings_computers(cx)
            .into_iter()
            .filter(|computer| computer.online || computer.key == crate::computers::LOCAL)
            .filter_map(|computer| {
                Some(Computer {
                    state: self.computer_state(&computer.key)?,
                    key: computer.key,
                    label: computer.label,
                })
            })
            .collect()
    }

    pub(super) fn render_keep_awake_mark(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let awake: Vec<_> = self
            .keep_awake_computers(cx)
            .into_iter()
            .filter_map(|computer| {
                let chat = computer.state.read(cx).kept_awake_for(cx)?;
                Some(format!("{}: {chat}", computer.label))
            })
            .collect();
        if awake.is_empty() {
            return None;
        }
        let text: SharedString = awake.join("\n").into();
        let rail = self.rail_enabled();
        Some(
            div()
                .id("keep-awake-mark")
                .debug_selector(|| "keep-awake-mark".into())
                .role(gpui::Role::Button)
                .aria_label(text.clone())
                .anchored_tooltip(
                    if rail {
                        crate::tooltip::Placement::Beside
                    } else {
                        crate::tooltip::Placement::Below
                    },
                    move |_, cx| {
                        let text = text.clone();
                        cx.new(|_| SurfaceTabTooltip { text }).into()
                    },
                )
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
                .bg(motion::hover_blend(
                    "keep-awake-mark",
                    theme.glass_hover().opacity(0.0),
                    theme.glass_hover(),
                ))
                .on_hover(motion::hover_listener("keep-awake-mark"))
                .focus_visible(|s| s.border_2().border_color(theme.accent))
                .on_click(
                    cx.listener(|this, _, _, cx| this.open_settings(SettingsSection::General, cx)),
                )
                .child(
                    icon(icons::COFFEE)
                        .size(px(if rail { 18.0 } else { 14.0 }))
                        .text_color(motion::hover_blend(
                            "keep-awake-mark",
                            theme.text_muted,
                            theme.text,
                        )),
                )
                .into_any_element(),
        )
    }

    /// Every computer of a native fixture says this.
    #[cfg(feature = "project-palette-fixture")]
    pub fn fixture_keep_awake(
        &mut self,
        status: zuse_protocol::keep_awake::KeepAwakeStatus,
        cx: &mut Context<Self>,
    ) {
        for computer in self.computers.iter() {
            computer.client.update(cx, |state, cx| {
                state.apply_keep_awake(status.clone());
                cx.notify();
            });
        }
    }
}
