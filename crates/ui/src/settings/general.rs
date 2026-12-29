//! Original Zuse General groups; settings writes use the existing shared store.
use super::*;
use crate::appearance::{self, AppearanceMode};
use crate::localization::message as tr;
use zuse_i18n::messages as msg;
use zuse_viewport::privacy::SensitiveText;
impl ShortcutsPage {
    pub(super) fn general_header(&self, theme: &Theme, cx: &gpui::App) -> gpui::Div {
        widgets::section_title(
            theme,
            &tr(cx, msg::settings::settings_page_general),
            &tr(
                cx,
                msg::native::workspace_defaults_and_your_personal_app_preferences,
            ),
        )
    }

    pub(super) fn general_preferences(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let mode = appearance::mode(cx);
        let preferences = crate::settings::current(cx);
        let modes = div()
            .flex()
            .p(px(2.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border.opacity(0.6))
            .bg(theme.settings_frame_bg())
            .children(
                AppearanceMode::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(index, choice)| {
                        div()
                            .id(("general-theme", index))
                            .role(gpui::Role::Button)
                            .tab_index(0)
                            .aria_label(choice.localized_label(cx))
                            .aria_toggled(if mode == choice {
                                gpui::Toggled::True
                            } else {
                                gpui::Toggled::False
                            })
                            .on_key_down(contain_activation)
                            .cursor_pointer()
                            .h(px(28.))
                            .px(px(10.))
                            .flex()
                            .items_center()
                            .rounded(px(6.))
                            .text_size(crate::typography::text_xs())
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(if mode == choice {
                                theme.text
                            } else {
                                theme.text_muted
                            })
                            .when(mode == choice, |view| view.bg(theme.bg))
                            .child(choice.localized_label(cx))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                appearance::set_mode(choice, cx);
                                cx.refresh_windows();
                            }))
                    }),
            );
        let appearance = widgets::group(
            theme,
            tr(cx, msg::settings::settings_page_appearance),
            tr(cx, msg::settings::settings_page_choose_the_app_theme_or_follow_your_system_setting),
        )
        .child(
            widgets::section_card(theme).mt_0().child(
                widgets::card_row(theme, true)
                    .items_start()
                    .child(general_details(
                        theme,
                        &tr(cx, msg::settings::settings_page_theme),
                        &tr(cx, msg::settings::settings_page_choose_the_app_theme_or_follow_your_system_setting),
                    ))
                    .child(
                        div()
                            .h(px(28.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .child(modes),
                    ),
            ),
        );
        let updates = preferences.agent_update_notifications;
        let sound = preferences.sound_enabled && preferences.sound_completion_enabled;
        let update_switch = widgets::toggle_switch(theme, updates, "general-provider-updates")
            .id("general-provider-updates")
            .role(gpui::Role::Switch)
            .tab_index(0)
            .on_key_down(contain_activation)
            .aria_label(tr(
                cx,
                msg::settings::settings_page_provider_update_notifications,
            ))
            .aria_toggled(if updates {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .cursor_pointer()
            .on_click(cx.listener(move |_, _, _, cx| {
                crate::settings::update(SavePolicy::Immediate, cx, |settings| {
                    settings.agent_update_notifications = !settings.agent_update_notifications
                });
                cx.refresh_windows();
            }));
        let sound_switch = widgets::toggle_switch(theme, sound, "general-completion-sound")
            .id("general-completion-sound")
            .role(gpui::Role::Switch)
            .tab_index(0)
            .on_key_down(contain_activation)
            .aria_label(tr(cx, msg::settings::settings_page_agent_completion_sound))
            .aria_toggled(if sound {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .cursor_pointer()
            .on_click(cx.listener(move |_, _, _, cx| {
                crate::settings::update(SavePolicy::Immediate, cx, |settings| {
                    let enable = !(settings.sound_enabled && settings.sound_completion_enabled);
                    settings.sound_completion_enabled = enable;
                    if enable {
                        settings.sound_enabled = true;
                    }
                });
                cx.refresh_windows();
            }));
        use zuse_protocol::completion_sound::CompletionSoundPreset as Preset;
        let preset = preferences.completion_sound_preset;
        let selected = Preset::ALL
            .iter()
            .position(|choice| *choice == preset)
            .unwrap_or(0);
        let selector = if sound {
            widgets::select(
                "general-completion-preset",
                "Completion sound preset",
                theme,
                |page: &mut Self| &mut page.completion_preset_select,
            )
            .options(
                Preset::ALL
                    .into_iter()
                    .map(|preset| widgets::SelectOption::new(preset.label())),
                selected,
            )
            .width(160.)
            .on_select(|_, selected, _, cx| {
                if let Some(preset) = Preset::ALL.get(selected) {
                    crate::settings::update(SavePolicy::Immediate, cx, |settings| {
                        settings.completion_sound_preset = *preset
                    });
                    cx.refresh_windows();
                }
            })
            .render(&self.completion_preset_select, cx)
            .h(px(24.))
            .px(px(7.))
            .bg(theme.surface_card)
            .border_color(theme.border)
            .text_size(crate::typography::ui_rems(11.))
            .into_any_element()
        } else {
            widgets::text_action(theme, widgets::ActionTone::Outlined, preset.label())
                .w(px(160.))
                .h(px(24.))
                .px(px(7.))
                .justify_between()
                .text_size(crate::typography::ui_rems(11.))
                .child(crate::icons::icon(crate::icons::ALT_ARROW_DOWN).size(px(14.)))
                .opacity(0.64)
                .cursor_default()
                .into_any_element()
        };
        let notifications=widgets::group(theme,tr(cx, msg::settings::settings_page_notifications),"")
            .child(widgets::section_card(theme).mt_0()
                .child(widgets::card_row(theme,true).items_start().child(general_details(theme,&tr(cx, msg::settings::settings_page_provider_update_notifications),&tr(cx, msg::settings::settings_page_provider_update_notifications_description))).child(div().h(px(28.)).flex_none().flex().items_center().child(update_switch)))
                .child(widgets::card_row(theme,false).flex_col().flex_nowrap().items_stretch().gap(px(8.))
                    .child(div().flex().items_start().gap(px(10.)).child(general_details(theme,&tr(cx, msg::settings::settings_page_agent_completion_sound),&tr(cx, msg::settings::settings_page_play_a_short_sound_when_any_agent_turn_finishes_including_agents_worki))).child(div().flex().items_center().h(px(28.)).child(sound_switch)))
                    .child(div().flex().items_center().flex_wrap().gap(px(8.)).when(!sound,|controls|controls.opacity(0.6))
                        .child(crate::icons::icon(crate::icons::VOLUME_LOUD).size(px(16.)).text_color(theme.text_muted))
                        .child(selector)
                        .child(widgets::text_action(theme,widgets::ActionTone::Outlined,tr(cx, msg::settings::settings_page_preview)).id("general-preview-sound").tab_index(0).tab_stop(sound).when(!sound, |button| button.opacity(0.64)).on_click(move|_,_,_|{if sound{crate::sound::play_with_completion_preset(crate::sound::Sound::Done, preset);}})))));
        let prompt_suggestions = preferences.prompt_suggestions_enabled;
        let prompt_suggestions_switch =
            widgets::toggle_switch(theme, prompt_suggestions, "general-prompt-suggestions")
                .id("general-prompt-suggestions")
                .role(gpui::Role::Switch)
                .tab_index(0)
                .on_key_down(contain_activation)
                .aria_label("Suggest next prompt")
                .aria_toggled(if prompt_suggestions {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .cursor_pointer()
                .on_click(cx.listener(move |_, _, _, cx| {
                    crate::settings::update(SavePolicy::Immediate, cx, |settings| {
                        settings.prompt_suggestions_enabled = !settings.prompt_suggestions_enabled
                    });
                    cx.refresh_windows();
                }));
        let composer = widgets::group(theme, "Composer", "").child(
            widgets::section_card(theme).mt_0().child(
                widgets::card_row(theme, true)
                    .items_start()
                    .child(general_details(
                        theme,
                        "Suggest next prompt",
                        "Show a predicted follow-up in the empty composer after a turn completes. Press Tab or Right Arrow to accept, or Escape to dismiss.",
                    ))
                    .child(
                        div()
                            .h(px(28.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .child(prompt_suggestions_switch),
                    ),
            ),
        );
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(self.language_preferences(theme, cx))
            .child(appearance)
            .child(composer)
            .child(notifications)
            .child(self.keep_awake.clone())
            .child(self.usage_resume.clone())
            .child(pull_request_preferences(theme, preferences.pr_auto_fix, cx))
            .child(tour_preferences(theme, cx))
            .child(self.privacy_preferences(theme, cx))
    }

    fn privacy_preferences(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let hidden = zuse_viewport::privacy::is_hidden(cx);
        let title = tr(cx, msg::native::hide_sensitive_text);
        let switch = widgets::toggle_switch(theme, hidden, "general-hide-sensitive-text")
            .id("general-hide-sensitive-text")
            .debug_selector(|| "general-hide-sensitive-text".into())
            .role(gpui::Role::Switch)
            .tab_index(0)
            .on_key_down(contain_activation)
            .aria_label(title.clone())
            .aria_toggled(if hidden {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .cursor_pointer()
            .on_click(|_, _, cx| crate::sensitive_text::toggle(cx));
        let row = widgets::card_row(theme, true)
            .items_start()
            .child(general_details(
                theme,
                &title,
                &tr(cx, msg::native::hide_sensitive_text_detail),
            ))
            .child(
                div()
                    .h(px(28.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .child(switch),
            );
        widgets::group(theme, "Privacy", "").child(
            widgets::section_card(theme)
                .mt_0()
                .child(row)
                .child(self.analytics.clone()),
        )
    }

    fn language_preferences(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        use zuse_i18n::{LanguagePreference, Locale};
        let selected = crate::settings::current(cx).language;
        let options = std::iter::once((LanguagePreference::System, tr(cx, msg::common::system)))
            .chain(Locale::ALL.into_iter().map(|locale| {
                (
                    LanguagePreference::Explicit(locale),
                    locale.name().to_owned(),
                )
            }))
            .enumerate()
            .map(|(index, (preference, name))| {
                widgets::text_action(theme, widgets::ActionTone::Outlined, name)
                    .id(("language-option", index))
                    .role(gpui::Role::RadioButton)
                    .tab_index(0)
                    .aria_selected(selected == preference)
                    .aria_toggled(if selected == preference {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .when(selected == preference, |view| {
                        view.bg(theme.bg).border_color(theme.accent)
                    })
                    .on_click(move |_, _, cx| crate::localization::set(preference, cx))
                    .on_key_down(move |event: &gpui::KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            crate::localization::set(preference, cx);
                            cx.stop_propagation();
                        }
                    })
            });
        let title = tr(cx, msg::native::language_settings);
        widgets::group(theme, title.clone(), "").child(
            widgets::section_card(theme).mt_0().child(
                div()
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .id("language-choices")
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .role(gpui::Role::RadioGroup)
                            .aria_label(title)
                            .children(options),
                    )
                    .when(
                        crate::localization::localizer(cx).locale() != Locale::En,
                        |view| {
                            view.child(
                                div()
                                    .text_size(crate::typography::text_xs())
                                    .text_color(theme.text_muted)
                                    .child(tr(cx, msg::native::language_settings_description)),
                            )
                        },
                    )
                    .when_some(
                        cx.try_global::<crate::localization::LanguageSaveError>()
                            .and_then(|state| state.0.clone()),
                        |view, error| view.child(SensitiveText::new(error)),
                    ),
            ),
        )
    }

    pub(super) fn general_app_updates(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let Some(update) = crate::app_update::AppUpdate::global(cx) else {
            return div();
        };
        let channel = update.read(cx).channel();
        let error = update.read(cx).channel_error();
        let updates_by = match update.read(cx).package_manager() {
            None => tr(cx, msg::native::check_for_a_newer_version_of_zuse),
            Some(manager) => tr(cx, |l10n| match manager.command() {
                None => msg::native::updates_itself_from_package_manager(l10n, manager.name()),
                Some(command) => {
                    msg::native::update_with_package_manager(l10n, command, manager.name())
                }
            }),
        };
        let label = tr(cx, msg::settings::update_channel_label);
        let labels = [
            tr(cx, msg::settings::update_channel_stable),
            tr(cx, msg::settings::update_channel_preview),
        ];
        let channel_select = widgets::select(
            "release-channel",
            label.clone(),
            theme,
            |page: &mut Self| &mut page.release_channel_select,
        )
        .options(
            labels.into_iter().map(widgets::SelectOption::new),
            zuse_update::ReleaseChannel::ALL
                .iter()
                .position(|choice| *choice == channel)
                .unwrap_or_default(),
        )
        .width(140.0)
        .on_select(move |_, index, _, cx| {
            update.update(cx, |update, cx| {
                update.set_channel(zuse_update::ReleaseChannel::ALL[index], cx)
            });
            cx.refresh_windows();
            cx.notify();
        })
        .render(&self.release_channel_select, cx);
        widgets::group(theme, tr(cx, msg::native::about_zuse), "").child(
            widgets::section_card(theme)
                .mt_0()
                .child(
                    widgets::card_row(theme, true)
                        .child(general_details(
                            theme,
                            &label,
                            &tr(cx, msg::native::release_channel_description),
                        ))
                        .child(channel_select),
                )
                .when_some(error, |card, error| {
                    card.child(
                        div()
                            .px(px(16.))
                            .py(px(8.))
                            .text_size(crate::typography::text_xs())
                            .text_color(theme.text)
                            .child(SensitiveText::new(error)),
                    )
                })
                .child(
                    widgets::card_row(theme, false)
                        .child(general_details(
                            theme,
                            &tr(cx, msg::native::app_updates),
                            &updates_by,
                        ))
                        .when(!zuse_update::policy_allows_automatic(), |row| {
                            row.child(managed::lock(theme, cx))
                        })
                        .child(
                            widgets::text_action(
                                theme,
                                widgets::ActionTone::Outlined,
                                tr(cx, msg::native::check_for_updates),
                            )
                            .id("general-check-updates")
                            .debug_selector(|| "general-check-updates".into())
                            .track_focus(&self.general_updates_focus)
                            .tab_index(0)
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    window.focus(&this.general_updates_focus, cx);
                                }),
                            )
                            .on_key_down(cx.listener(|_, event: &gpui::KeyDownEvent, _, cx| {
                                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                    crate::app_update::check_for_updates(cx);
                                    cx.stop_propagation();
                                }
                            }))
                            .on_click(|_, _, cx| crate::app_update::check_for_updates(cx)),
                        ),
                ),
        )
    }
}
fn contain_activation(event: &gpui::KeyDownEvent, _: &mut gpui::Window, cx: &mut gpui::App) {
    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
        cx.stop_propagation();
    }
}
/// Which of a chat's pull requests it follows through on by itself. Each
/// connected computer gets the choice as its default for new watches.
fn pull_request_preferences(
    theme: &Theme,
    scope: zuse_protocol::pr_watch::PrAutoFixScope,
    cx: &mut Context<ShortcutsPage>,
) -> gpui::Div {
    use zuse_protocol::pr_watch::PrAutoFixScope as Scope;
    let choices = div()
        .flex()
        .p(px(2.))
        .rounded(px(8.))
        .border_1()
        .border_color(theme.border.opacity(0.6))
        .bg(theme.settings_frame_bg())
        .children(Scope::ALL.into_iter().enumerate().map(|(index, choice)| {
            let selected = scope == choice;
            div()
                .id(("general-pr-auto-fix", index))
                .debug_selector(move || format!("general-pr-auto-fix-{index}"))
                .role(gpui::Role::Button)
                .tab_index(0)
                .aria_label(choice.label())
                .aria_toggled(if selected {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .on_key_down(contain_activation)
                .cursor_pointer()
                .h(px(28.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(px(6.))
                .text_size(crate::typography::text_xs())
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(if selected {
                    theme.text
                } else {
                    theme.text_muted
                })
                .when(selected, |view| view.bg(theme.bg))
                .child(choice.label())
                .on_click(cx.listener(move |_, _, _, cx| {
                    crate::settings::update(SavePolicy::Immediate, cx, |settings| {
                        settings.pr_auto_fix = choice
                    });
                    cx.refresh_windows();
                }))
        }));
    let description = match scope {
        Scope::Off => "Chats only fix a PR when you turn auto-fix on for it.",
        Scope::Opened => {
            "A chat fixes failing checks, review comments and merge conflicts on PRs it opens."
        }
        Scope::All => {
            "A chat fixes failing checks, review comments and merge conflicts on every PR on its branch, including ones it pushed to or you linked."
        }
    };
    widgets::group(theme, "Pull requests", "").child(
        widgets::section_card(theme).mt_0().child(
            widgets::card_row(theme, true)
                .flex_col()
                .flex_nowrap()
                .items_stretch()
                .gap(px(10.))
                .child(general_details(
                    theme,
                    "Auto-fix",
                    &format!(
                        "{description} Up to five fixes per PR, committed and pushed normally. Drafts wait until they're ready. You can still turn it on or off for any PR."
                    ),
                ))
                .child(div().flex().child(choices)),
        ),
    )
}

/// "Diagnostics": what support asks for when something went wrong.
pub(super) fn diagnostics(theme: &Theme) -> gpui::Div {
    widgets::group(theme, "Diagnostics", "").child(
        widgets::section_card(theme).mt_0().child(
            widgets::card_row(theme, true)
                .child(general_details(
                    theme,
                    "App log",
                    "Recent times, codes and ids, for support. No message text or file names.",
                ))
                .child(
                    widgets::text_action(theme, widgets::ActionTone::Outlined, "Copy diagnostics")
                        .id("general-copy-diagnostics")
                        .debug_selector(|| "general-copy-diagnostics".into())
                        .tab_index(0)
                        .on_click(|_, _, cx| crate::diagnostics::copy(None, cx)),
                ),
        ),
    )
}

/// "Tour": replays the guided tour of the app shown after onboarding.
fn tour_preferences(theme: &Theme, cx: &mut Context<ShortcutsPage>) -> gpui::Div {
    widgets::group(theme, "Tour", "").child(
        widgets::section_card(theme).mt_0().child(
            widgets::card_row(theme, true)
                .items_start()
                .child(general_details(
                    theme,
                    "Take the tour",
                    "A short walk through chats, agents, your workspace and Settings.",
                ))
                .child(
                    div().h(px(28.)).flex_none().flex().items_center().child(
                        widgets::text_action(theme, widgets::ActionTone::Outlined, "Start tour")
                            .id("general-replay-tour")
                            .tab_index(0)
                            .on_click(
                                cx.listener(|_, _, _, cx| cx.emit(ShortcutsEvent::ReplayTour)),
                            ),
                    ),
                ),
        ),
    )
}

fn general_details(theme: &Theme, title: &str, description: &str) -> gpui::Div {
    widgets::row_copy(theme, title, description)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Row;
    impl gpui::Render for Row {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let theme = cx.global::<Theme>().clone();
            div().size_full().child(diagnostics(&theme))
        }
    }

    /// Copy diagnostics in Settings, clicked: the app's log, and nothing
    /// private that was in it.
    #[gpui::test]
    fn copy_diagnostics_in_settings_copies_nothing_private(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        crate::diagnostics::click::private_log(dir.path());
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::dark());
            crate::settings::init(Default::default(), dir.path(), cx);
        });
        let (_, cx) = cx.add_window_view(|_, _| Row);
        crate::diagnostics::click::copied("general-copy-diagnostics", cx);
    }
}
