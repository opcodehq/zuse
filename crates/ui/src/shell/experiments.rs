//! Settings → Experimental: features people turn on themselves.
use super::*;
use zuse_protocol::lead::{LeadCommand, LeadMode};

impl Shell {
    pub(super) fn experimental_settings(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use settings::widgets;
        let theme = Theme::of(cx).for_settings_surface();
        let state = self.state.read(cx);
        let scope = state.experiment_scope();
        let interns = state.interns_enabled(cx);
        let lead = state.lead_enabled(cx);
        let runs_lead = crate::lead::runs(state);
        let rail = self.settings.experimental_navigation_rail;
        let interns_switch = self.experiment_switch(
            "experimental-interns",
            "Interns",
            interns,
            scope.is_some(),
            |this, on, cx| this.switch_interns(on, cx),
            cx,
        );
        let lead_switch = runs_lead.then(|| {
            self.experiment_switch(
                "experimental-lead",
                "Lead",
                lead,
                scope.is_some(),
                |this, on, cx| this.switch_lead(on, cx),
                cx,
            )
        });
        let rail_switch = self.experiment_switch(
            "experimental-navigation-rail",
            "Navigation rail",
            rail,
            true,
            |this, on, cx| {
                this.settings.experimental_navigation_rail = on;
                this.sidebar_controls
                    .update(cx, |controls, cx| controls.set_stacked(on, cx));
                this.schedule_save(cx);
                cx.notify();
            },
            cx,
        );
        let row = |first: bool, title: &'static str, note: &'static str, switch: AnyElement| {
            widgets::card_row(&theme, first)
                .child(widgets::row_copy(&theme, title, note))
                .child(switch)
        };
        let card = widgets::section_card(&theme)
            .child(row(
                true,
                "Interns",
                "Show Interns in the sidebar. Turning this off hides them without stopping their work.",
                interns_switch,
            ))
            .children(lead_switch.map(|switch| {
                row(
                    false,
                    "Lead",
                    "One chat that answers your other chats when they stop. It runs on your own model and turns on Interns too. Turning this off stops it.",
                    switch,
                )
            }))
            .child(row(
                false,
                "Navigation rail",
                "Show an icon rail beside the sidebar for sections, settings, and account controls.",
                rail_switch,
            ));
        div()
            .id("experimental-settings")
            .size_full()
            .overflow_y_scroll()
            .child(
                widgets::settings_page_column(window)
                    .child(widgets::section_title(
                        &theme,
                        "Experimental",
                        "Try features that are still in development. Your choices apply on this computer.",
                    ))
                    .child(card),
            )
            .into_any_element()
    }

    fn experiment_switch(
        &self,
        id: &'static str,
        label: &'static str,
        on: bool,
        available: bool,
        change: impl Fn(&mut Self, bool, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::of(cx).for_settings_surface();
        settings::widgets::toggle_switch(&theme, on, id)
            .id(SharedString::from(format!("{id}-toggle")))
            .debug_selector(move || format!("{id}-toggle"))
            .role(gpui::Role::Switch)
            .aria_label(label)
            .aria_toggled(if on {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .when(!available, |switch| switch.opacity(0.4))
            .when(available, |switch| {
                switch
                    .cursor_pointer()
                    .tab_index(0)
                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                    .on_click(cx.listener(move |this, _, _, cx| change(this, !on, cx)))
            })
            .into_any_element()
    }

    fn switch_interns(&mut self, on: bool, cx: &mut Context<Self>) {
        let save = move |settings: &mut settings::UiSettings, scope: String| {
            if on {
                settings.experimental_interns.insert(scope);
            } else {
                settings.experimental_interns.remove(&scope);
                settings.experimental_lead.remove(&scope);
            }
        };
        if on {
            self.save_experiment(save, cx);
        } else {
            self.set_lead_mode_then(LeadMode::Off, save, cx);
        }
    }

    fn switch_lead(&mut self, on: bool, cx: &mut Context<Self>) {
        if on {
            self.set_lead_mode_then(
                LeadMode::Ask,
                |settings, scope| {
                    settings.experimental_interns.insert(scope.clone());
                    settings.experimental_lead.insert(scope);
                },
                cx,
            );
        } else {
            self.set_lead_mode_then(
                LeadMode::Off,
                |settings, scope| {
                    settings.experimental_lead.remove(&scope);
                },
                cx,
            );
        }
    }

    /// Saves `change` once a lead that was started before is stopped, or
    /// answers again. One that nobody can see must not keep answering, so when
    /// it can't be told, the switch stays as it was.
    fn set_lead_mode_then(
        &mut self,
        mode: LeadMode,
        change: impl FnOnce(&mut settings::UiSettings, String) + 'static,
        cx: &mut Context<Self>,
    ) {
        let state = self.state.read(cx);
        let now = crate::lead::intern(state).and_then(|intern| intern.lead.as_ref());
        let told = match now.map(|lead| lead.mode) {
            None => true,
            Some(now) => (now == LeadMode::Off) == (mode == LeadMode::Off),
        };
        if told {
            self.save_experiment(change, cx);
            return;
        }
        let scope = state.experiment_scope();
        let state = self.state.clone();
        let answer = crate::lead::tell(&state, LeadCommand::SetMode { mode, model: None }, cx);
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| match answer {
                Ok(_) if this.state.read(cx).experiment_scope() == scope => {
                    this.save_experiment(change, cx)
                }
                Ok(_) => {}
                Err(error) => crate::toast::error(cx, error),
            });
        })
        .detach();
    }

    /// The choice belongs to whoever is signed in.
    fn save_experiment(
        &mut self,
        change: impl FnOnce(&mut settings::UiSettings, String),
        cx: &mut Context<Self>,
    ) {
        if let Some(scope) = self.state.read(cx).experiment_scope() {
            settings::update(settings::SavePolicy::Immediate, cx, |settings| {
                change(settings, scope)
            });
            cx.notify();
        }
    }
}
