//! Settings uses the same rail, framed groups and card rows as Zuse.
use super::*;
use crate::localization::message as tr;
use crate::{
    assets::icon,
    settings_style as s,
    shell::{BG, BORDER, MUTED, TEXT, column, provider_icon, row},
};
use zuse_i18n::messages as msg;
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Section {
    General,
    Workspace,
    /// Cloud computer → Overview.
    Cloud,
    CloudRepositories,
    CloudEnvironments,
    CloudMachine,
    CloudAgents,
    Providers,
    Defaults,
    Devices,
    Plugins,
    Usage,
    Billing,
    Shortcuts,
    Archived,
}
impl Section {
    /// Grouped like the desktop settings: workspace, agents on this computer,
    /// the cloud computer, what it all costs, then the app. See [`Self::heading`].
    const NAV: [Self; 15] = [
        Self::General,
        Self::Shortcuts,
        Self::Devices,
        Self::Archived,
        Self::Workspace,
        Self::Usage,
        Self::Billing,
        Self::Providers,
        Self::Defaults,
        Self::Plugins,
        Self::Cloud,
        Self::CloudRepositories,
        Self::CloudEnvironments,
        Self::CloudMachine,
        Self::CloudAgents,
    ];
    /// Tabs this build shows. Cloud and Plugins need the Zuse account and
    /// Remote access pairs other devices; local-only builds hide all three.
    fn nav() -> Vec<Self> {
        Self::NAV.into_iter().filter(|s| s.visible()).collect()
    }
    /// The Cloud computer page a section shows, for the Cloud computer group.
    pub(super) fn cloud_page(self) -> Option<crate::cloud_repositories::CloudPage> {
        use crate::cloud_repositories::CloudPage;
        Some(match self {
            Self::Cloud => CloudPage::Overview,
            Self::CloudRepositories => CloudPage::Repositories,
            Self::CloudEnvironments => CloudPage::Environments,
            Self::CloudMachine => CloudPage::Machine,
            Self::CloudAgents => CloudPage::Agents,
            _ => return None,
        })
    }
    /// The section that shows a Cloud computer page.
    pub(super) fn from_cloud_page(page: crate::cloud_repositories::CloudPage) -> Self {
        use crate::cloud_repositories::CloudPage;
        match page {
            CloudPage::All | CloudPage::Overview => Self::Cloud,
            CloudPage::Repositories => Self::CloudRepositories,
            CloudPage::Environments => Self::CloudEnvironments,
            CloudPage::Machine => Self::CloudMachine,
            CloudPage::Agents => Self::CloudAgents,
        }
    }
    /// One of the Cloud computer pages.
    pub(super) fn is_cloud(self) -> bool {
        self.cloud_page().is_some()
    }
    fn visible(self) -> bool {
        match self {
            _ if self.is_cloud() => crate::cloud_gate::enabled(),
            Self::Plugins => crate::cloud_gate::enabled(),
            Self::Devices => crate::cloud_gate::remote_enabled(),
            _ => true,
        }
    }

    /// The group heading this section opens, if any.
    fn heading(self) -> Option<&'static str> {
        match self {
            Self::General => Some("App"),
            Self::Workspace => Some("Workspace"),
            Self::Providers => Some("Local agents"),
            Self::Cloud => Some("Cloud computer"),
            _ => None,
        }
    }
    fn title(self, cx: &App) -> String {
        match self {
            Self::Cloud => "Overview".into(),
            Self::CloudRepositories => "Repositories".into(),
            Self::CloudEnvironments => "Environments".into(),
            Self::CloudMachine => "Machine".into(),
            Self::CloudAgents => "Agent accounts".into(),
            Self::General => tr(cx, msg::settings::settings_page_general),
            Self::Workspace => "Members & settings".into(),
            Self::Providers => tr(cx, msg::providers::opencode_provider_manager_providers),
            Self::Defaults => tr(cx, msg::settings::settings_page_default_models),
            Self::Devices => tr(cx, msg::settings::settings_page_remote_access),
            Self::Plugins => tr(cx, msg::plugins::plugins_title),
            Self::Usage => "Usage".into(),
            Self::Billing => "Billing".into(),
            Self::Shortcuts => tr(cx, msg::settings::keybindings_editor_keyboard_shortcuts),
            Self::Archived => tr(cx, msg::chat::archived_chats_page_archived_chats),
        }
    }
    fn icon(self) -> &'static str {
        match self {
            Self::Cloud => "cloud",
            Self::CloudRepositories => "git-lane-branch",
            Self::CloudEnvironments => "dither-term",
            Self::CloudMachine => "dither-monitor",
            Self::CloudAgents => "dither-key",
            Self::General => "settings-general",
            Self::Workspace => "users-group-rounded",
            Self::Providers => "settings-providers",
            Self::Defaults => "settings-defaults",
            Self::Devices => "settings-remote",
            Self::Plugins => "settings-plugins",
            Self::Usage => "analytics",
            Self::Billing => "tag",
            Self::Shortcuts => "keyboard",
            Self::Archived => "archive-minimalistic",
        }
    }
    fn description(self, cx: &App) -> String {
        match self {
            Self::Cloud => {
                "Agents run on fresh cloud computers that keep working after you close Zuse.".into()
            }
            Self::CloudRepositories => {
                "Connect GitHub and choose which repositories cloud computers can check out.".into()
            }
            Self::CloudEnvironments => {
                "Setup commands, services and secrets for each repository, applied when a task's computer starts.".into()
            }
            Self::CloudMachine => {
                "One machine image for all your repositories: the tools, packages and instructions every task starts with.".into()
            }
            Self::CloudAgents => {
                "The subscriptions and keys cloud chats run on: yours first, then the workspace's, then Zuse credits.".into()
            }
            Self::General => tr(cx, msg::native::workspace_defaults_and_your_personal_app_preferences),
            Self::Workspace => "Members, roles and settings for the workspace you're in.".into(),
            Self::Providers => {
                tr(cx, msg::native::verify_what_s_installed_signed_in_and_which_subscription_each_provider_runs_on_bc027e5e)
            }
            Self::Defaults => tr(cx, msg::native::choose_how_new_chats_start),
            Self::Devices => tr(cx, msg::native::use_this_computer_from_your_phone_a_browser_or_another_computer),
            Self::Plugins => tr(cx, msg::native::your_zuse_account_and_the_tools_shared_across_your_agents),
            Self::Usage => "Spend across models, cloud computers and members, plus your agents' plan limits.".into(),
            Self::Billing => "Plan, balance and invoices for the workspace you're in.".into(),
            Self::Shortcuts => tr(cx, msg::native::keyboard_shortcuts_for_the_browser_workspace),
            Self::Archived => tr(cx, msg::native::read_saved_conversations_or_restore_them_to_your_workspace),
        }
    }
}
impl WorkspaceView {
    pub(super) fn select_settings_section(&mut self, section: Section, cx: &mut Context<Self>) {
        let section = if section.visible() {
            section
        } else {
            Section::General
        };
        self.settings_scroll.set_offset(point(px(0.), px(0.)));
        if section != Section::Archived && self.project_archive.global {
            self.close_project_archives();
        }
        self.close_plugins_browse();
        self.plugins_add_menu = false;
        self.settings_section = section;
        self.completion_preset_menu = false;
        self.default_permission_menu = false;
        self.model_picker = false;
        if section.is_cloud() || matches!(section, Section::Billing | Section::Usage) {
            self.refresh_billing(false);
        }
        if let Some(page) = section.cloud_page() {
            self.repository_panel
                .update(cx, |panel, cx| panel.set_page(page, cx));
        }
        if section == Section::General {
            self.refresh_worktree_settings();
            self.refresh_title_settings();
        }
        if section == Section::Devices {
            self.refresh_pairings();
            self.refresh_managed_access();
        }
        if section == Section::Providers {
            self.refresh_custom_acp(cx);
        }
        if matches!(section, Section::Providers | Section::Usage) {
            self.call(methods::LIST_AGENT_ACCOUNTS, json!({"forceUsage":false}));
        }
        cx.notify();
    }
    fn on_settings_nav_key(
        &mut self,
        event: &KeyDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let nav = Section::nav();
        match event.keystroke.key.as_str() {
            "up" => {
                self.settings_nav_active = (self.settings_nav_active + nav.len() - 1) % nav.len()
            }
            "down" => self.settings_nav_active = (self.settings_nav_active + 1) % nav.len(),
            "home" => self.settings_nav_active = 0,
            "end" => self.settings_nav_active = nav.len() - 1,
            "enter" | "space" if !event.is_held => {}
            _ => return,
        }
        self.settings_nav_active = self.settings_nav_active.min(nav.len() - 1);
        self.select_settings_section(nav[self.settings_nav_active], cx);
        cx.stop_propagation();
    }
    fn shortcuts_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let groups = [
            (
                "Navigation",
                vec![
                    ("Search sessions", "Cmd K / Ctrl K"),
                    ("Switch workspace", "Cmd Option W / Ctrl Alt W"),
                    ("New chat", "Cmd N / Ctrl N"),
                    ("Close settings or a preview", "Esc"),
                ],
            ),
            (
                "Composer",
                vec![
                    ("Send message or save queued edit", "Enter"),
                    ("Insert a new line", "Shift Enter"),
                    ("Cancel a queued-message edit", "Esc"),
                ],
            ),
            (
                "Workspace files",
                vec![("Save the open file", "Cmd S / Ctrl S")],
            ),
            (
                "Menus and settings",
                vec![
                    ("Move between options", "↑ / ↓"),
                    ("First or last option", "Home / End"),
                    ("Choose a focused menu option", "Enter / Space"),
                    ("Dismiss a menu", "Esc"),
                ],
            ),
        ];
        let mut custom=column().gap(px(8.)).child("Application shortcuts").child("Use mod for Command on Mac or Control on other platforms. Leave a binding empty to disable it.");
        for (index, (command, input)) in self.shortcut_inputs.iter().enumerate() {
            let command = *command;
            custom =
                custom.child(
                    row()
                        .gap(px(8.))
                        .child(div().flex_1().child(command.label()))
                        .child(div().w(px(180.)).child(input.clone()))
                        .child(
                            s::button(("shortcut-apply", index), "Apply").on_click(cx.listener(
                                move |view, _, _, cx| {
                                    let key =
                                        view.shortcut_inputs[index].1.read(cx).value(cx).to_owned();
                                    view.set_browser_shortcut(command, key, cx);
                                },
                            )),
                        )
                        .child(s::button(("shortcut-reset", index), "Reset").on_click(
                            cx.listener(move |view, _, _, cx| {
                                view.set_browser_shortcut(
                                    command,
                                    command.default_combo().into(),
                                    cx,
                                )
                            }),
                        )),
                );
        }
        if let Some(error) = &self.shortcut_error {
            custom = custom.child(div().text_color(s::destructive_text()).child(error.clone()));
        }
        column()
            .gap_4()
            .child(s::frame().child(custom))
            .children(groups.into_iter().map(|(title, items)| {
                s::frame().child(s::header(title, "")).child(
                    s::card().children(items.into_iter().enumerate().map(
                        |(index, (name, shortcut))| {
                            s::setting_row(index == 0)
                                .child(s::title_text(name).flex_1().min_w_0())
                                .child(
                                    row()
                                        .h(px(24.))
                                        .px_2()
                                        .rounded(px(5.))
                                        .border_1()
                                        .border_color(rgb(BORDER))
                                        .bg(s::frame_bg())
                                        .text_size(px(11.))
                                        .child(shortcut),
                                )
                        },
                    )),
                )
            }))
            .into_any_element()
    }
    pub(super) fn settings_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.suspend_usage(cx) {
            window.focus(&self.workspace_focus, cx);
        }
        let section = self.settings_section;
        if section == Section::Archived {
            self.load_cloud_archive();
        }
        let compact = self.content_width < 800.;
        let navigation = column()
            .id("settings-navigation")
            .role(Role::TabList)
            .aria_label(tr(cx, msg::native::settings_sections))
            .track_focus(&self.settings_nav_focus)
            .tab_index(0)
            .on_key_down(cx.listener(Self::on_settings_nav_key))
            .overflow_y_scroll()
            .w(px(if compact { 48. } else { 208. }))
            .h_full()
            .flex_none()
            .bg(s::sidebar_bg())
            .border_r_1()
            .border_color(s::sidebar_border())
            .px(px(if compact { 6. } else { 10. }))
            .py_3()
            .gap(px(2.))
            .children(Section::nav().into_iter().enumerate().map(|(index, item)| {
                let heading = item.heading().filter(|_| !compact);
                let entry = row()
                    .id(("settings-section", index))
                    .role(Role::Tab)
                    .aria_selected(item == section)
                    .aria_label(item.title(cx))
                    .cursor_pointer()
                    .min_h(px(28.))
                    .px(px(if compact { 6. } else { 10. }))
                    .when(compact, |row| row.justify_center())
                    .py(px(4.))
                    .gap_2()
                    .rounded(px(7.))
                    .when(item == section, |row| row.bg(s::sidebar_active()))
                    .text_color(rgb(if item == section { TEXT } else { MUTED }))
                    .hover(|row| row.bg(s::sidebar_active().opacity(0.6)))
                    .child(
                        icon(item.icon())
                            .size(px(16.))
                            .text_color(rgb(if item == section { TEXT } else { MUTED })),
                    )
                    .when(!compact, |row| {
                        row.child(div().text_size(px(12.)).child(item.title(cx)))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.settings_nav_active = index;
                        window.focus(&this.settings_nav_focus, cx);
                        this.select_settings_section(item, cx);
                    }));
                column()
                    .when_some(heading, |group, heading| {
                        group.child(
                            div()
                                .px(px(10.))
                                .pt(px(14.))
                                .pb(px(4.))
                                .text_size(px(11.))
                                .text_color(rgb(crate::shell::FAINT))
                                .child(heading),
                        )
                    })
                    .child(entry)
            }));
        let content = match section {
            Section::Workspace => self.team_card.clone().into_any_element(),
            Section::General => column()
                .gap_4()
                .when(crate::cloud_gate::enabled(), |view| {
                    view.child(self.account_settings(cx))
                })
                .child(self.language_settings(cx))
                .child(self.appearance_settings(cx))
                .child(self.completion_sound_settings(cx))
                .child(self.motion_settings(cx))
                .child(self.worktree_settings_card(cx))
                .child(self.thread_naming_settings_card(cx))
                .into_any_element(),
            Section::Defaults => self.default_model_settings(cx),
            Section::Providers => self.providers_settings(cx),
            Section::Cloud
            | Section::CloudRepositories
            | Section::CloudEnvironments
            | Section::CloudMachine
            | Section::CloudAgents => self.billing_settings(cx),
            Section::Devices => self.pairing_settings(cx),
            Section::Plugins => self.cloud_settings(cx),
            Section::Usage => column()
                .gap_4()
                .child(self.workspace_usage_page(cx))
                .child(self.usage_settings(cx))
                .into_any_element(),
            Section::Billing => self.billing_page(window, cx),
            Section::Shortcuts => self.shortcuts_settings(cx),
            Section::Archived => self.archive_list(window, cx),
        };
        let content_panel = if section == Section::Archived && self.project_archive.global {
            self.project_archives_view(window, cx)
        } else if section == Section::Archived && self.cloud_archive.state.head.is_some() {
            self.cloud_archive_history(window, cx)
        } else {
            column()
                .id("settings-content")
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_y_scroll()
                .track_scroll(&self.settings_scroll)
                .p(px(if compact { 16. } else { 24. }))
                .child(
                    column()
                        .w_full()
                        .max_w(px(if section == Section::Shortcuts {
                            1152.
                        } else {
                            768.
                        }))
                        .mx_auto()
                        .gap_5()
                        .child(
                            column()
                                .gap_1()
                                .border_b_1()
                                .border_color(rgb(BORDER))
                                .pb(px(16.))
                                .child(
                                    div()
                                        .text_size(px(20.))
                                        .line_height(px(28.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(if section == Section::Cloud {
                                            "Cloud computer".to_string()
                                        } else {
                                            (section.title(cx)).to_string()
                                        }),
                                )
                                .child(
                                    s::description_text(section.description(cx))
                                        .text_size(px(12.))
                                        .line_height(px(20.)),
                                ),
                        )
                        .child(content),
                )
                .into_any_element()
        };
        column()
            .id("workspace-settings")
            .relative()
            .tab_group()
            .tab_stop(false)
            .on_key_down(|event: &KeyDownEvent, window, cx| {
                let modifiers = event.keystroke.modifiers;
                if event.keystroke.key == "tab"
                    && !modifiers.control
                    && !modifiers.alt
                    && !modifiers.platform
                {
                    if modifiers.shift {
                        window.focus_prev(cx);
                    } else {
                        window.focus_next(cx);
                    }
                    cx.stop_propagation();
                }
            })
            .flex_1()
            .size_full()
            .min_h_0()
            .bg(rgb(BG))
            .child(
                row()
                    .h(px(36.))
                    .flex_none()
                    .px_3()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(div().w(px(64.)).flex_none())
                    .child(
                        row()
                            .id("settings-back")
                            .tab_index(0)
                            .role(Role::Button)
                            .aria_label(tr(cx, msg::settings::settings_page_back_to_app))
                            .cursor_pointer()
                            .rounded(px(4.))
                            .p(px(4.))
                            .gap_1()
                            .text_size(px(12.))
                            .text_color(rgb(MUTED))
                            .hover(|view| view.bg(s::frame_bg().opacity(0.4)).text_color(rgb(TEXT)))
                            .child(icon("alt-arrow-left").size(px(14.)).text_color(rgb(MUTED)))
                            .child(tr(cx, msg::settings::settings_page_back_to_app))
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.project_archive.global {
                                    this.close_project_archives();
                                }
                                this.settings = false;
                                this.completion_preset_menu = false;
                                this.default_permission_menu = false;
                                this.model_picker = false;
                                this.picker_target = model_picker::PickerTarget::Composer;
                                window.focus(&this.input.focus_handle(cx), cx);
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        row()
                            .gap_2()
                            .text_size(px(11.))
                            .text_color(rgb(MUTED))
                            .child(
                                icon(
                                    if self.cloud_controller || self.paired || self.account_remote {
                                        "globe"
                                    } else {
                                        "monitor"
                                    },
                                )
                                .size(px(14.)),
                            )
                            .child(if self.cloud_account["user"]["id"].is_string() {
                                self.team_card.read(cx).current_name()
                            } else if self.cloud_controller {
                                ("Cloud").to_string()
                            } else if self.account_remote {
                                ("Account computer").to_string()
                            } else if self.paired {
                                ("Paired computer").to_string()
                            } else {
                                crate::localization::text("native-local_workspace", cx)
                            }),
                    ),
            )
            .child(
                row()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .child(navigation)
                    .child(content_panel),
            )
            .when_some(
                (section == Section::Archived)
                    .then(|| self.archive_error.clone())
                    .flatten(),
                |view, error| {
                    view.child(
                        row()
                            .id("archive-error-notice")
                            .role(Role::Alert)
                            .absolute()
                            .bottom(px(16.))
                            .right(px(16.))
                            .w(px(360.))
                            .items_start()
                            .gap(px(8.))
                            .p(px(12.))
                            .rounded(px(10.))
                            .border_1()
                            .border_color(s::destructive_text().opacity(0.35))
                            .bg(s::card_bg())
                            .shadow_lg()
                            .occlude()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(12.))
                                    .line_height(px(16.))
                                    .text_color(s::destructive_text())
                                    .child(error),
                            )
                            .child(
                                s::button("archive-error-dismiss", "")
                                    .size(px(24.))
                                    .px_0()
                                    .tab_index(0)
                                    .aria_label(tr(cx, msg::native::dismiss_archive_error))
                                    .child(icon("close").size(px(12.)))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.archive_error = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                },
            )
            .into_any_element()
    }
    fn account_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut status = self.cloud_account.clone();
        if let Some(error) = &self.account_action_error {
            if !status.is_object() {
                status = json!({});
            }
            status["error"] = json!(error);
        }
        let properties = crate::account_settings::Properties {
            status,
            display_name: self.preferences.display_name.clone(),
            loaded: !self.cloud_account.is_null() || self.account_action_error.is_some(),
            available: self.connected,
            busy: self.pending.values().any(|method| {
                matches!(
                    method.as_str(),
                    methods::CLOUD_ACCOUNT_SIGN_IN | methods::CLOUD_ACCOUNT_SIGN_OUT
                )
            }),
            colors: crate::account_settings::Colors {
                text: rgb(TEXT).into(),
                muted: rgb(MUTED).into(),
                frame: s::frame_bg(),
                background: s::card_bg(),
                border: s::card_border(),
                card_border: s::card_border(),
                danger: s::destructive_text(),
            },
        };
        self.account_card
            .update(cx, |card, cx| card.set_properties(properties, cx));
        let owner = self.cloud_account["user"]["id"].as_str().map(|account| {
            (
                account.to_owned(),
                self.cloud_account["orgId"].as_str().map(str::to_owned),
            )
        });
        self.team_card
            .update(cx, |card, cx| card.set_owner(owner, cx));
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(self.account_card.clone())
            .into_any_element()
    }
    fn appearance_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        use zuse_protocol::presentation::AppearanceMode;
        let selected = self.preferences.appearance;
        let choices = row()
            .p(px(2.))
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(BORDER).opacity(0.6))
            .bg(s::frame_bg())
            .children(
                AppearanceMode::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(index, mode)| {
                        s::choice(
                            ("general-theme", index),
                            crate::localization::appearance_label(mode, cx),
                            selected == mode,
                        )
                        .when(selected == mode, |view| view.bg(rgb(BG)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.preferences.appearance = mode;
                            this.save_preferences();
                            cx.notify();
                        }))
                    }),
            );
        s::frame()
            .child(s::header(
                tr(cx, msg::settings::settings_page_appearance),
                tr(cx, msg::settings::settings_page_choose_the_app_theme_or_follow_your_system_setting),
            ))
            .child(
                s::card().child(
                    s::setting_row(true)
                        .child(s::details(
                            tr(cx, msg::settings::settings_page_theme),
                            tr(cx, msg::settings::settings_page_choose_the_app_theme_or_follow_your_system_setting),
                        ))
                        .child(row().h(px(28.)).flex_none().child(choices)),
                ),
            )
            .into_any_element()
    }
    fn motion_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let motion = row()
            .id("reduce-motion-options")
            .role(Role::RadioGroup)
            .aria_label(tr(cx, msg::native::reduce_motion))
            .gap_1()
            .children(
                zuse_protocol::presentation::motion::ReduceMotion::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(i, mode)| {
                        s::choice(
                            ("reduce-motion", i),
                            crate::localization::motion_label(mode, cx),
                            self.preferences.reduce_motion == mode,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.preferences.reduce_motion = mode;
                            this.save_preferences();
                            cx.notify();
                        }))
                    }),
            );
        let paused = self.preferences.pause_animations_in_background;
        s::frame().child(s::header(tr(cx, msg::native::motion),tr(cx, msg::native::choose_how_the_app_animates)))
            .child(s::card()
                .child(s::setting_row(true).child(s::details(tr(cx, msg::native::reduce_motion),tr(cx, msg::native::follow_system_motion_preferences_keep_animations_still_or_allow_motion))).child(motion))
                .child(s::setting_row(false).child(s::details(tr(cx, msg::native::pause_animations_in_background),tr(cx, msg::native::keep_animations_still_while_the_app_is_out_of_focus)))
                    .child(s::toggle("pause-animations-background",paused,tr(cx, msg::native::pause_animations_in_background)).tab_index(0)
                        .on_click(cx.listener(|this,_,_,cx|{this.preferences.pause_animations_in_background=!this.preferences.pause_animations_in_background;this.save_preferences();cx.notify();}))))).into_any_element()
    }
    fn default_model_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        use super::model_picker::TriggerBounds;
        let model_bounds = self.picker_menu.trigger.clone();
        let model_bounds_measure = model_bounds.clone();
        let permission_bounds = TriggerBounds::default();
        let permission_bounds_measure = permission_bounds.clone();
        let provider = self.preferences.default_provider.as_deref();
        let model = provider.and_then(|provider| self.preferences.default_models.get(provider));
        let label = model
            .and_then(|id| {
                provider
                    .and_then(|provider| self.picker_catalog.providers.get(provider))
                    .and_then(|catalog| catalog.models.iter().find(|model| model.id == *id))
            })
            .map(|model| model.label.as_str())
            .or_else(|| model.map(String::as_str).filter(|id| *id != "default"))
            .unwrap_or("Agent default")
            .to_owned();
        let trigger = column()
            .relative()
            .w(px(256.))
            .child(
                canvas(
                    move |bounds, _, _| model_bounds_measure.set(Some(bounds)),
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                s::button("settings-default-model", "")
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .w_full()
                    .px(px(10.))
                    .text_size(px(12.))
                    .justify_between()
                    .role(Role::ComboBox)
                    .aria_label(format!("Default model: {label}"))
                    .aria_expanded(
                        self.model_picker
                            && self.picker_target == model_picker::PickerTarget::Defaults,
                    )
                    .track_focus(&self.default_model_focus)
                    .tab_index(0)
                    .child(
                        row()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .when_some(provider, |view, provider| {
                                view.child(icon(provider_icon(provider)).size(px(14.)))
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(label),
                            ),
                    )
                    .child(icon("alt-arrow-down").size(px(14.)))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_settings_model_picker(
                            model_picker::PickerTarget::Defaults,
                            window,
                            cx,
                        );
                        this.default_permission_menu = false;
                        if !this.model_picker {
                            window.focus(&this.default_model_focus, cx);
                        }
                        cx.notify();
                    })),
            )
            .when(
                self.model_picker && self.picker_target == model_picker::PickerTarget::Defaults,
                |view| {
                    view.child(
                        deferred(self.composer_picker(cx, Some(model_bounds.clone()))).priority(1),
                    )
                },
            );
        use zuse_protocol::presentation::PermissionMode;
        let selected = self.preferences.default_permission_mode;
        let permission = column()
            .id("default-permission-control")
            .track_focus(&self.default_permission_focus)
            .on_key_down(cx.listener(Self::on_default_permission_key))
            .relative()
            .child(
                canvas(
                    move |bounds, _, _| permission_bounds_measure.set(Some(bounds)),
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                s::button("settings-default-permission", selected.label())
                    .w(px(256.))
                    .px(px(10.))
                    .text_size(px(12.))
                    .justify_between()
                    .role(Role::ComboBox)
                    .tab_index(0)
                    .aria_label(tr(cx, msg::settings::settings_page_default_permission_mode))
                    .aria_expanded(self.default_permission_menu)
                    .child(icon("alt-arrow-down").size(px(14.)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&this.default_permission_focus, cx);
                        this.default_permission_active = PermissionMode::ALL
                            .iter()
                            .position(|mode| *mode == selected)
                            .unwrap_or(0);
                        this.default_permission_menu = !this.default_permission_menu;
                        this.model_picker = false;
                        cx.notify();
                    })),
            )
            .when(self.default_permission_menu, |view| {
                view.child(
                    deferred(
                        column()
                            .id("default-permission-options")
                            .on_mouse_down_out(cx.listener(
                                move |this, event: &MouseDownEvent, window, cx| {
                                    if !permission_bounds
                                        .get()
                                        .is_some_and(|bounds| bounds.contains(&event.position))
                                    {
                                        this.default_permission_menu = false;
                                        window.focus(&this.default_permission_focus, cx);
                                        cx.notify();
                                    }
                                },
                            ))
                            .role(Role::ListBox)
                            .absolute()
                            .top_full()
                            .right_0()
                            .mt_1()
                            .w(px(256.))
                            .p_1()
                            .rounded(px(10.))
                            .border_1()
                            .border_color(rgb(BORDER))
                            .bg(s::card_bg())
                            .shadow_lg()
                            .occlude()
                            .children(PermissionMode::ALL.into_iter().enumerate().map(
                                |(index, mode)| {
                                    row()
                                        .id(("default-permission-mode", index))
                                        .role(Role::ListBoxOption)
                                        .aria_selected(selected == mode)
                                        .when(self.default_permission_active == index, |view| {
                                            view.bg(s::frame_bg())
                                        })
                                        .cursor_pointer()
                                        .h(px(28.))
                                        .px_2()
                                        .gap_2()
                                        .rounded(px(7.))
                                        .text_size(px(12.))
                                        .hover(|view| view.bg(s::frame_bg()))
                                        .child(div().flex_1().child(mode.label()))
                                        .when(selected == mode, |view| {
                                            view.child(icon("check").size(px(14.)))
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.preferences.default_permission_mode = mode;
                                            this.default_permission_menu = false;
                                            this.save_preferences();
                                            cx.notify();
                                        }))
                                },
                            )),
                    )
                    .priority(1),
                )
            });
        let description = provider
            .and_then(|id| self.providers.iter().find(|provider| provider["id"] == id))
            .and_then(|provider| provider["name"].as_str())
            .map(|name| format!("Model for new chats · {name}"))
            .unwrap_or_else(|| "Model for new chats.".into());
        let card = s::card()
            .child(s::setting_row(true).child(s::details(tr(cx, msg::settings::settings_page_default_model), description)).child(trigger))
            .child(s::setting_row(false).child(s::details(tr(cx, msg::settings::settings_page_default_permission_mode), tr(cx, msg::settings::settings_page_how_new_chats_handle_tool_calls_each_chat_can_override_this_from_the_c))).child(permission));
        column()
            .child(s::frame().child(s::header(tr(cx, msg::settings::settings_page_chat_defaults), tr(cx, msg::settings::settings_page_these_choices_apply_when_you_start_a_new_chat_you_can_still_change_eit))).child(card))
            .into_any_element()
    }
    fn on_default_permission_key(
        &mut self,
        event: &KeyDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use zuse_protocol::presentation::PermissionMode;
        match event.keystroke.key.as_str() {
            "escape" => self.default_permission_menu = false,
            "enter" | "space" if !event.is_held => {
                if self.default_permission_menu {
                    self.preferences.default_permission_mode =
                        PermissionMode::ALL[self.default_permission_active];
                    self.save_preferences();
                } else {
                    self.default_permission_active = PermissionMode::ALL
                        .iter()
                        .position(|mode| *mode == self.preferences.default_permission_mode)
                        .unwrap_or(0);
                }
                self.default_permission_menu = !self.default_permission_menu;
            }
            "up" | "down" if self.default_permission_menu => {
                let count = PermissionMode::ALL.len();
                self.default_permission_active = if event.keystroke.key == "up" {
                    (self.default_permission_active + count - 1) % count
                } else {
                    (self.default_permission_active + 1) % count
                };
            }
            "home" if self.default_permission_menu => self.default_permission_active = 0,
            "end" if self.default_permission_menu => {
                self.default_permission_active = PermissionMode::ALL.len() - 1
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
    fn usage_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let accounts = self.accounts["accounts"].as_array();
        s::frame()
            .child(
                s::header(
                    tr(cx, msg::native::provider_usage),
                    tr(
                        cx,
                        msg::native::usage_and_plan_information_reported_by_your_signed_in_agents,
                    ),
                )
                .child(
                    s::button(
                        "refresh-settings-usage",
                        tr(cx, msg::settings::organizations_refresh),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.call(methods::LIST_AGENT_ACCOUNTS, json!({"forceUsage":true}));
                        cx.notify();
                    })),
                ),
            )
            .child(
                s::card()
                    .when(
                        accounts.is_none_or(|accounts| accounts.is_empty()),
                        |card| {
                            card.child(s::setting_row(true).child(s::details(
                                tr(cx, msg::native::no_provider_accounts_yet),
                                tr(
                                    cx,
                                    msg::native::sign_in_to_an_agent_to_see_its_plan_and_usage_here,
                                ),
                            )))
                        },
                    )
                    .children(accounts.into_iter().flatten().enumerate().map(
                        |(index, account)| {
                            column()
                                .when(index > 0, |row| row.border_t_1().border_color(rgb(BORDER)))
                                .child(
                                    s::setting_row(true)
                                        .child(
                                            icon(provider_icon(
                                                account["harness"].as_str().unwrap_or_default(),
                                            ))
                                            .size(px(18.)),
                                        )
                                        .child(s::details(
                                            account["email"]
                                                .as_str()
                                                .or_else(|| account["displayName"].as_str())
                                                .unwrap_or("CLI account")
                                                .to_owned(),
                                            account["planLabel"]
                                                .as_str()
                                                .unwrap_or_default()
                                                .to_owned(),
                                        )),
                                )
                                .children(
                                    account["usageWindows"]
                                        .as_array()
                                        .into_iter()
                                        .flatten()
                                        .map(|window| {
                                            let fraction = window["usedFraction"]
                                                .as_f64()
                                                .unwrap_or(0.)
                                                .clamp(0., 1.)
                                                as f32;
                                            column()
                                                .px_3()
                                                .pb_3()
                                                .gap_1()
                                                .child(
                                                    row()
                                                        .child(s::description_text(
                                                            window["label"]
                                                                .as_str()
                                                                .unwrap_or("Usage")
                                                                .to_owned(),
                                                        ))
                                                        .child(div().flex_1())
                                                        .child(s::description_text(format!(
                                                            "{:.0}%",
                                                            fraction * 100.
                                                        ))),
                                                )
                                                .child(
                                                    div()
                                                        .h(px(3.))
                                                        .rounded_full()
                                                        .bg(rgb(BORDER))
                                                        .child(
                                                            div()
                                                                .h_full()
                                                                .w(relative(fraction))
                                                                .rounded_full()
                                                                .bg(rgb(0x89ca21)),
                                                        ),
                                                )
                                        }),
                                )
                                .when_some(
                                    account["usageError"].as_str().map(str::to_owned),
                                    |row, error| {
                                        row.child(s::description_text(error).px_3().pb_3())
                                    },
                                )
                        },
                    )),
            )
            .into_any_element()
    }
}
