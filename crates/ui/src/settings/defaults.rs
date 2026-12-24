//! New-chat defaults use the same model menu as the composer.
use super::{SavePolicy, widgets};
use crate::localization::message as tr;
use crate::{pickers::Pickers, state::AppState, theme::Theme};
use gpui::{prelude::*, *};
use zuse_i18n::messages as msg;
use zuse_protocol::{command_sandbox::SandboxUnavailable, presentation::PermissionMode};

pub struct DefaultsPage {
    state: Entity<AppState>,
    picker: Entity<Pickers>,
    permission: widgets::SelectState,
    scroll: widgets::PageScroll,
}
impl DefaultsPage {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        crate::command_sandbox::refresh(&state, None, None, cx);
        let picker = cx.new(|cx| Pickers::new_for_defaults(state.clone(), cx));
        cx.observe(&picker, |_, _, cx| cx.notify()).detach();
        cx.observe_global::<super::SettingsStore>(|_: &mut Self, cx| cx.notify())
            .detach();
        Self {
            state,
            picker,
            permission: Default::default(),
            scroll: Default::default(),
        }
    }
    pub fn dismiss_on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self
            .picker
            .update(cx, |picker, cx| picker.dismiss_settings_menu(true, cx))
        {
            return true;
        }
        if self.permission.is_open() {
            widgets::close_select(self, |this| &mut this.permission, cx);
            return true;
        }
        false
    }
}
impl DefaultsPage {
    /// One switch for every chat on this computer.
    fn command_sandbox(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let status = crate::command_sandbox::status(&self.state, None, None, cx);
        let unavailable = status.as_ref().and_then(|status| status.unavailable);
        let on = status.as_ref().is_some_and(|status| status.enabled) && unavailable.is_none();
        let enabled =
            status.is_some() && unavailable.is_none() && !crate::command_sandbox::saving(cx);
        let title = tr(cx, msg::settings::command_sandbox);
        let description = tr(
            cx,
            match unavailable {
                None => msg::settings::command_sandbox_description,
                Some(SandboxUnavailable::Landlock) => msg::settings::command_sandbox_landlock,
                Some(SandboxUnavailable::Refused) => msg::settings::command_sandbox_refused,
                Some(SandboxUnavailable::System) => msg::settings::command_sandbox_system,
            },
        );
        let accent = theme.accent;
        let switch = div()
            .id("command-sandbox")
            .role(Role::Switch)
            .aria_label(title.clone())
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .rounded_full()
            .child(widgets::toggle_switch(theme, on, "command-sandbox"))
            .when(!enabled, |switch| switch.opacity(0.5))
            .when(enabled, |switch| {
                switch
                    .tab_index(0)
                    .focus_visible(move |style| style.border_2().border_color(accent))
                    .cursor_pointer()
                    .on_key_down(super::shortcuts::contain_activation)
                    .on_click(cx.listener(move |page, _, _, cx| {
                        crate::command_sandbox::save(&page.state, !on, cx);
                        cx.notify();
                    }))
            });
        widgets::group(theme, tr(cx, msg::settings::command_sandbox_group), "")
            .child(
                widgets::section_card(theme).mt_0().child(
                    widgets::card_row(theme, true)
                        .items_start()
                        .child(details(theme, &title, &description))
                        .child(
                            div()
                                .h(px(28.))
                                .flex_none()
                                .flex()
                                .items_center()
                                .child(switch),
                        ),
                ),
            )
            .when_some(crate::command_sandbox::failure(cx), |group, error| {
                group.child(widgets::error_strip(theme, error))
            })
    }
}
impl Render for DefaultsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).for_settings_surface();
        let preferences = super::current(cx);
        let selected = PermissionMode::ALL
            .iter()
            .position(|mode| *mode == preferences.default_permission_mode)
            .unwrap_or(0);
        let permission = widgets::select(
            "default-permission",
            "Default permission mode",
            &theme,
            |this: &mut Self| &mut this.permission,
        )
        .options(
            PermissionMode::ALL
                .into_iter()
                .map(|mode| widgets::SelectOption::new(mode.label())),
            selected,
        )
        .width(256_f32.min(f32::from(window.viewport_size().width) * 0.4))
        .on_select(|this, index, _, cx| {
            if let Some(mode) = PermissionMode::ALL.get(index) {
                this.picker.update(cx, |picker, cx| {
                    picker.dismiss_settings_menu(false, cx);
                });
                super::update(SavePolicy::Immediate, cx, |settings| {
                    settings.default_permission_mode = *mode
                });
                cx.refresh_windows();
                cx.notify();
            }
        })
        .render(&self.permission, cx);
        let description = preferences
            .default_model
            .as_ref()
            .map(|selection| {
                format!(
                    "Model for new chats · {}",
                    crate::pickers::harness_display_name(crate::pickers::entry(
                        selection.provider,
                        &selection.model_options
                    ))
                )
            })
            .unwrap_or_else(|| "Model for new chats.".into());
        let selector = format!("default-model {description}");
        let rows = widgets::section_card(&theme)
            .mt_0()
            .child(
                widgets::card_row(&theme, true)
                    .items_start()
                    .child(details(&theme, &tr(cx, msg::settings::settings_page_default_model), &description).debug_selector(move || selector))
                    .child(self.picker.clone()),
            )
            .child(
                widgets::card_row(&theme, false)
                    .items_start()
                    .child(details(
                        &theme,
                        &tr(cx, msg::settings::settings_page_default_permission_mode),
                        &tr(cx, msg::settings::settings_page_how_new_chats_handle_tool_calls_each_chat_can_override_this_from_the_c),
                    ))
                    .child(permission),
            );
        let content = widgets::settings_page_column(window)
            .child(widgets::section_title(
                &theme,
                &tr(cx, msg::settings::settings_page_default_models),
                &tr(cx, msg::native::choose_how_new_chats_start),
            ))
            .child(widgets::section_stack().child(
                widgets::group(
                    &theme,
                    tr(cx, msg::settings::settings_page_chat_defaults),
                    tr(cx, msg::settings::settings_page_these_choices_apply_when_you_start_a_new_chat_you_can_still_change_eit),
                )
                .child(rows),
            )
            .child(self.command_sandbox(&theme, cx)));
        let area = div()
            .id("default-models-page")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll.scroll)
            .child(content);
        widgets::scroll_faded("defaults-settings-scroll", area)
    }
}
fn details(theme: &Theme, title: &str, description: &str) -> Div {
    widgets::row_copy(theme, title, description)
}
