//! The model menu's detail card: what the hovered (or keyboard-highlighted)
//! model offers, and its reasoning, fast mode and other options.
//!
//! The card always describes one row. Its values are what picking that row
//! would run with; changing any of them applies to that model and selects it,
//! so a click on the row afterwards (or closing the menu) keeps them.
use super::*;
use crate::tooltip::TooltipExt as _;

pub(super) const CARD_WIDTH: f32 = 264.;
const PAD: f32 = 12.;
/// Option rows and toggle chips share one height.
const ROW: f32 = 30.;
/// Everything the card shows for one row.
pub(super) struct Detail {
    pub row: ModelRowData,
    pub effort: Option<compact::CompactEffort>,
    /// Fast mode offered by the model, and whether it is on.
    pub fast: Option<bool>,
    /// The long-context switch, for models whose catalog offers one.
    pub long_context: Option<LongContext>,
    /// The remaining options (context window, ...), excluding the ones the
    /// slider and the fast-mode switch own.
    pub options: Vec<SettingGroup>,
    pub favorite: bool,
    /// Your account and credits both run it.
    pub pay: Option<own_copy::PayWith>,
}

/// A model's long-context option as one switch ("1M context").
#[derive(Clone, Debug)]
pub(super) struct LongContext {
    pub option: String,
    pub on_value: String,
    pub off_value: String,
    pub on_label: String,
    pub off_label: String,
    pub on: bool,
    pub off_default: bool,
}

/// "200k" / "1m" as a token count.
fn token_count(value: &str) -> Option<f64> {
    let value = value.trim().to_ascii_lowercase();
    let (number, scale) = if let Some(n) = value.strip_suffix('m') {
        (n, 1_000_000.)
    } else {
        (value.strip_suffix('k')?, 1_000.)
    };
    number.parse::<f64>().ok().map(|n| n * scale)
}

/// The model's long-context switch, read from its catalog options: a
/// two-choice context option whose larger window is at least a million
/// tokens. Models whose catalog has no such option get no switch.
fn long_context(
    model: &Model,
    options: &serde_json::Map<String, serde_json::Value>,
) -> Option<LongContext> {
    model.options.iter().find_map(|option| {
        if !option.id.to_ascii_lowercase().contains("context") {
            return None;
        }
        let (on, off) = zuse_protocol::presentation::binary_switch_values(
            option.choices.iter().map(|c| c.id.as_str()),
        )?;
        if token_count(on)? < 1_000_000. || token_count(off)? >= 1_000_000. {
            return None;
        }
        let current = options
            .get(&option.id)
            .and_then(|v| v.as_str())
            .unwrap_or(&option.default_choice);
        Some(LongContext {
            option: option.id.clone(),
            on_value: on.to_owned(),
            off_value: off.to_owned(),
            on_label: option
                .choices
                .iter()
                .find(|c| c.id == on)
                .map(|c| c.label.clone())
                .unwrap_or_else(|| on.to_uppercase()),
            off_label: option
                .choices
                .iter()
                .find(|c| c.id == off)
                .map(|c| c.label.clone())
                .unwrap_or_else(|| off.to_uppercase()),
            on: current == on,
            off_default: option.default_choice == off,
        })
    })
}

/// The card's tooltip on the name: the description, or for a model that
/// shares its name with another, its id. The list shows names only.
fn card_note(row: &ModelRowData) -> Option<SharedString> {
    row.model
        .description
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(|d| SharedString::from(d.to_owned()))
        .or_else(|| row.ambiguous.then(|| row.model.id.clone().into()))
}

/// A setting's label, with its control to the right.
fn setting_row(label: &'static str, theme: &Theme) -> gpui::Div {
    div()
        .h(px(ROW))
        .flex()
        .items_center()
        .justify_between()
        .text_size(crate::typography::text_xs())
        .child(div().text_color(theme.text_muted).child(label))
}

/// The track of a setting with two choices side by side.
fn segments(id: &'static str, label: &'static str, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .role(gpui::Role::RadioGroup)
        .aria_label(label)
        .flex_none()
        .p(px(2.))
        .rounded(px(8.))
        .bg(theme.muted_fill().opacity(0.45))
        .flex()
        .gap(px(2.))
        .text_size(crate::typography::text_xs())
        .font_weight(gpui::FontWeight::MEDIUM)
}

fn segment_choice(
    id: &'static str,
    text: String,
    on: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .role(gpui::Role::RadioButton)
        .aria_label(SharedString::from(text.clone()))
        .aria_selected(on)
        .tab_index(0)
        .h(px(22.))
        .min_w(px(40.))
        .px(px(8.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_color(if on {
            theme.text_strong
        } else {
            theme.text_muted
        })
        .when(on, |el| model_selected(el, theme))
        .child(text)
}

impl Pickers {
    /// The reasoning level the model trigger names after the model, for
    /// every model that has one (a reasoning ladder or an effort option).
    pub(super) fn chip_reasoning_label(&self, cx: &App) -> Option<SharedString> {
        if self.is_settings_model() {
            return None;
        }
        if self.is_automation() {
            if let Some(label) = self.automation_reasoning_label(cx) {
                return Some(label);
            }
            if self.selection(cx).model_id.is_none() {
                return None;
            }
        }
        let effort = self.compact_effort(cx)?;
        effort.labels.get(effort.selected).cloned()
    }

    fn automation_reasoning_label(&self, cx: &App) -> Option<SharedString> {
        let ladder = self.selection(cx).ladder();
        match self.selection(cx).explicit_reasoning() {
            Some(level) if ladder.contains(&level) => Some(reasoning_label(level).into()),
            Some(level) => Some(format!("{} (unavailable)", reasoning_label(level)).into()),
            None if !ladder.is_empty() => Some("Default".into()),
            None => None,
        }
    }

    /// The row the card describes: the hovered or keyboard-highlighted row,
    /// which starts on the selected model when the menu opens.
    pub(super) fn detail_row(&self, cx: &App) -> Option<ModelRowData> {
        if self.is_settings_model() {
            return None;
        }
        self.model_rows(cx)
            .get(self.active)
            .filter(|row| !row.selected_only)
            .cloned()
    }

    pub(super) fn row_ladder(&self, row: &ModelRowData, cx: &App) -> Vec<ReasoningLevel> {
        if self.in_dialog() {
            return Vec::new();
        }
        if !row.model.reasoning_levels.is_empty() {
            return row.model.reasoning_levels.clone();
        }
        self.catalog(cx)
            .harnesses
            .ready()
            .and_then(|list| list.iter().find(|d| d.id == row.harness))
            .map(|d| d.reasoning_levels.clone())
            .unwrap_or_default()
    }

    /// What picking `row` would run with — the same resolution
    /// [`Self::pick_harness`] and [`Self::pick_model`] apply: an existing
    /// chat (or bound cloud task) keeps its resolved level, clamped, on the
    /// same provider and takes the
    /// provider's remembered picks on another; a new chat takes the level
    /// and options last used with that model.
    fn predicted_settings(
        &self,
        row: &ModelRowData,
        levels: &[ReasoningLevel],
        cx: &App,
    ) -> (
        Option<ReasoningLevel>,
        serde_json::Map<String, serde_json::Value>,
    ) {
        let existing = self.edits_saved_choice(cx);
        let same_provider = self.selection(cx).harness == Some(row.harness);
        let (reasoning, options) = if existing && same_provider {
            // A pick restages the resolved configuration, then clamps it.
            let resolved = self.resolved(cx);
            (resolved.reasoning, resolved.model_options)
        } else if existing {
            let remembered = self.defaults.model_for(row.harness).map(|m| m.id.as_str());
            (
                self.defaults.reasoning_for(row.harness, remembered),
                remembered
                    .and_then(|model| self.defaults.model_options_for(row.harness, model))
                    .cloned()
                    .unwrap_or_default(),
            )
        } else {
            (
                self.defaults
                    .reasoning_for(row.harness, Some(&row.model.id))
                    .or(self.defaults.reasoning),
                self.defaults
                    .model_options_for(row.harness, &row.model.id)
                    .cloned()
                    .unwrap_or_default(),
            )
        };
        (
            clamp_reasoning(reasoning, levels),
            offered_options(&row.model, options),
        )
    }

    pub(super) fn model_detail(&self, cx: &App) -> Option<Detail> {
        let row = self.detail_row(cx)?;
        let selected = self.row_is_selected(&row, cx);
        let pay = self.pay_with(&row, cx);
        let configurable = self.model_configuration_available(cx)
            && !pay.as_ref().is_some_and(own_copy::PayWith::in_new_chat);
        let (effort, options) = if !configurable {
            (None, serde_json::Map::new())
        } else if selected {
            (self.compact_effort(cx), self.selection(cx).options())
        } else {
            let levels = self.row_ladder(&row, cx);
            let (reasoning, options) = self.predicted_settings(&row, &levels, cx);
            (
                compact::effort_stops(levels, reasoning, Some(&row.model), &options),
                options,
            )
        };
        let fast_option = configurable
            .then(|| {
                row.model
                    .options
                    .iter()
                    .find_map(|o| fast_mode_values(o).map(|(on, _)| (o, on)))
            })
            .flatten();
        let fast = fast_option.map(|(option, on)| {
            options
                .get(&option.id)
                .and_then(|v| v.as_str())
                .unwrap_or(&option.default_choice)
                == on
        });
        let long = configurable
            .then(|| long_context(&row.model, &options))
            .flatten();
        let hidden: Vec<&str> = effort
            .as_ref()
            .and_then(|e| e.option_id())
            .into_iter()
            .chain(fast_option.map(|(o, _)| o.id.as_str()))
            .chain(long.as_ref().map(|l| l.option.as_str()))
            .collect();
        let groups = if configurable {
            build_setting_groups(Vec::new(), None, Some(&row.model), &options)
                .into_iter()
                .filter(
                    |g| !matches!(&g.id, ModelSetting::Option(id) if hidden.contains(&id.as_str())),
                )
                .collect()
        } else {
            Vec::new()
        };
        Some(Detail {
            favorite: self.is_starred(&row),
            pay,
            effort,
            fast,
            long_context: long,
            options: groups,
            row,
        })
    }

    /// Keep the highlight on the same account and model after the list re-sorts.
    pub(super) fn follow_row(
        &mut self,
        harness: HarnessId,
        model: &str,
        account_id: Option<&str>,
        cx: &App,
    ) {
        let rows = self.model_rows(cx);
        let same = |row: &&ModelRowData| row.harness == harness && row.model.id == model;
        let exact = |row: &ModelRowData| same(&row) && row.account_id.as_deref() == account_id;
        // A pick can also name the account of a row that had none.
        if let Some(ix) = rows
            .iter()
            .position(exact)
            .or_else(|| rows.iter().position(|row| same(&row)))
        {
            self.active = ix;
        }
    }

    /// Select the card's model (without closing the menu) so a setting
    /// changed in the card applies to it. False when it can't be selected
    /// (a chat locked to another provider).
    pub(super) fn select_detail_model(
        &mut self,
        harness: HarnessId,
        model: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let rows = self.model_rows(cx);
        let active = rows.get(self.active);
        let row = rows
            .iter()
            .find(|row| {
                row.harness == harness
                    && row.model.id == model
                    && active.is_none_or(|active| row.account_id == active.account_id)
            })
            .cloned();
        let Some(row) = row else {
            return false;
        };
        if self.row_is_selected(&row, cx) {
            // The first catalog row can stand in for an unset model in the
            // menu. An edit to its card needs that model in the saved config.
            if self.is_automation() && self.selection(cx).model_id.is_none() {
                self.pick_model(model.to_owned(), cx);
            }
            return true;
        }
        if !self.pick_model_row(&row, cx) {
            return false;
        }
        self.follow_row(harness, model, row.account_id.as_deref(), cx);
        self.row_is_selected(&row, cx)
    }

    /// Set the card model's effort stop `index` (selecting the model first).
    pub(super) fn set_detail_effort(
        &mut self,
        harness: HarnessId,
        model: &str,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        if !self.select_detail_model(harness, model, cx) {
            return;
        }
        if let Some(effort) = self.compact_effort(cx) {
            self.pick_compact_effort(effort, index, cx);
        }
        cx.notify();
    }

    /// Turn the card model's fast mode on or off (selecting the model first).
    pub(super) fn set_detail_fast(
        &mut self,
        harness: HarnessId,
        model: &str,
        on: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.select_detail_model(harness, model, cx) {
            return;
        }
        if let Some((option, next, default, current)) = self.compact_fast_choice(cx)
            && current != on
        {
            self.pick_option(option, next, default, cx);
        }
        cx.notify();
    }

    /// Open or close the card option's inline choice list (Fusion's
    /// lead/sidekick selects), keyed to the list row it belongs to so a
    /// hover to another model's card closes it.
    pub(super) fn toggle_detail_option_list(
        &mut self,
        model: &str,
        option: &str,
        cx: &mut Context<Self>,
    ) {
        if self
            .model_menu
            .open_option
            .as_ref()
            .is_some_and(|(open_model, id)| open_model == model && id == option)
        {
            self.model_menu.open_option = None;
        } else {
            self.model_menu.open_option = Some((model.to_owned(), option.to_owned()));
        }
        cx.notify();
    }

    /// Choose one of the card model's option values (selecting it first).
    pub(super) fn set_detail_option(
        &mut self,
        harness: HarnessId,
        model: &str,
        option: String,
        choice: String,
        default: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.select_detail_model(harness, model, cx) {
            return;
        }
        self.pick_option(option, choice, default, cx);
        cx.notify();
    }

    /// Star or unstar the card's model; the highlight follows it as the
    /// list moves it into or out of Favorites.
    pub(super) fn toggle_detail_favorite(
        &mut self,
        harness: HarnessId,
        model: &str,
        cx: &mut Context<Self>,
    ) {
        let account_id = self
            .model_rows(cx)
            .get(self.active)
            .filter(|row| row.harness == harness && row.model.id == model)
            .and_then(|row| row.account_id.clone());
        self.reload_defaults();
        self.toggle_star(harness, model);
        self.persist_defaults();
        self.catalog_rev += 1;
        self.follow_row(harness, model, account_id.as_deref(), cx);
        self.scroll_to_model_row(self.active, gpui::ScrollStrategy::Nearest, cx);
        cx.notify();
    }

    pub(super) fn render_model_detail(
        &mut self,
        inline: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let detail = self.model_detail(cx)?;
        let theme = Theme::of(cx).for_popup();
        let harness = detail.row.harness;
        let model_id: SharedString = detail.row.model.id.clone().into();
        let (name, source) = model_menu::display_label(&detail.row.model);
        let label: SharedString = name.to_owned().into();
        let group = super::ModelGroup::of(harness, &detail.row.model);
        let (path, tint) = group.icon();
        let divider = || div().h(px(1.)).flex_none().bg(theme.border.opacity(0.5));
        let way = self.way_label(&detail.row, cx);
        let provider_name: SharedString = if harness == HarnessId::ClaudeProxy && way.is_some() {
            "Claude Code".into()
        } else {
            detail.row.harness_name.clone()
        };
        let provider = match group {
            super::ModelGroup::Maker(maker) => SharedString::from(maker.name()),
            super::ModelGroup::Agent(_) => provider_name,
        };
        let subtitle = match (source, way.as_ref()) {
            (Some(source), Some(account))
                if source.strip_suffix(" (local)") != Some(account.as_str()) =>
            {
                SharedString::from(format!("{provider} · {account} · {source}"))
            }
            (Some(source), _) => SharedString::from(format!("{provider} · {source}")),
            (None, Some(account)) => SharedString::from(format!("{provider} · {account}")),
            (None, None) => provider,
        };
        let billed = super::is_billed_by_zuse(&detail.row.model.id);
        let description = detail
            .row
            .model
            .description
            .as_deref()
            .map(str::trim)
            .filter(|text| !billed && !text.is_empty() && *text != name);
        let header = div()
            .px(px(PAD))
            .pt(px(11.))
            .pb(px(10.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .id("model-detail-name")
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(crate::icons::brand_icon(
                        path,
                        15.,
                        tint.unwrap_or(theme.text),
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text_strong)
                            .child(label.clone()),
                    )
                    // Who runs it (provider, account, source) lives in the
                    // tooltip rather than a line of its own.
                    .tip(card_note(&detail.row).map_or_else(
                        || SharedString::from(format!("{label} · {subtitle}")),
                        |note| SharedString::from(format!("{label} · {subtitle} — {note}")),
                    )),
            )
            .when_some(description, |el, text| {
                el.child(
                    div()
                        .line_clamp(2)
                        .text_size(crate::typography::text_xs())
                        .text_color(theme.text_muted)
                        .child(SensitiveText::new(text.to_owned())),
                )
            });

        let mut body = div()
            .px(px(PAD))
            .pt(px(9.))
            .pb(px(4.))
            .flex()
            .flex_col()
            .gap(px(6.));
        if let Some(pay) = &detail.pay {
            body = body.child(self.pay_with_row(pay, &theme, cx));
        }
        if billed
            && !detail
                .pay
                .as_ref()
                .is_some_and(own_copy::PayWith::in_new_chat)
        {
            let line = |name: &'static str, value: SharedString| {
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .text_size(crate::typography::text_xs())
                    .child(div().flex_none().text_color(theme.text_muted).child(name))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.text)
                            .child(SensitiveText::new(value)),
                    )
            };
            if detail.row.model.unlimited {
                // The plan includes it: no price, and no credits spent.
                body = body.child(line("Price", "Unlimited".into()));
            } else {
                if let Some(price) = detail.row.model.description.clone() {
                    body = body.child(line("Price", price.into()));
                }
                if detail.pay.is_none() {
                    body = body.child(line("Billing", "Zuse cloud credits".into()));
                }
            }
        }
        let selected_automation_row = self.is_automation() && self.row_is_selected(&detail.row, cx);
        let reset_reasoning =
            selected_automation_row && self.selection(cx).explicit_reasoning().is_some();
        let native_reasoning = selected_automation_row
            .then(|| self.automation_reasoning_label(cx))
            .flatten();
        if let Some(current) = native_reasoning.or_else(|| {
            let effort = detail.effort.as_ref()?;
            effort.labels.get(effort.selected).cloned()
        }) {
            let reset = crate::settings::widgets::text_action(
                &theme,
                crate::settings::widgets::ActionTone::Quiet,
                "Reset",
            )
            .id("model-detail-reset-reasoning")
            .role(gpui::Role::Button)
            .tab_index(0)
            .aria_label("Reset reasoning to agent default")
            .px(px(6.))
            .min_h(px(20.))
            .on_click(cx.listener(|this, _: &gpui::ClickEvent, window, cx| {
                cx.stop_propagation();
                this.reset_automation_reasoning(cx);
                window.focus(&this.focus, cx);
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space")
                    && !event.keystroke.modifiers.modified()
                {
                    window.prevent_default();
                    cx.stop_propagation();
                    this.reset_automation_reasoning(cx);
                    window.focus(&this.focus, cx);
                }
            }));
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(crate::typography::text_xs())
                    .child(div().text_color(theme.text_muted).child("Reasoning"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(crate::roll_text::roll_text(
                                "model-detail-effort-label",
                                current,
                                motion::reduced_motion(cx),
                            ))
                            .when(reset_reasoning, |row| row.child(reset)),
                    ),
            );
            if let Some(effort) = detail.effort.as_ref()
                && effort.labels.len() > 1
            {
                body =
                    body.child(self.detail_slider(effort, harness, model_id.clone(), &theme, cx));
            }
        }

        if let Some(on) = detail.fast {
            let model = model_id.clone();
            body = body.child(
                div()
                    .id("model-detail-fast")
                    .role(gpui::Role::Switch)
                    .aria_label("Fast mode")
                    .aria_toggled(if on {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .tab_index(0)
                    .h(px(ROW))
                    .flex()
                    .items_center()
                    .justify_between()
                    .cursor_pointer()
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.text_muted)
                    .child("Fast mode")
                    .child(crate::settings::widgets::toggle_switch(
                        &theme,
                        on,
                        "model-detail-fast",
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.set_detail_fast(harness, &model, !on, cx);
                    })),
            );
        }
        let context = detail.long_context.clone().map(|long| {
            let segment =
                |id: &'static str, text: String, value: String, default: bool, on: bool| {
                    let model = model_id.clone();
                    let option = long.option.clone();
                    segment_choice(id, text, on, &theme).on_click(cx.listener(
                        move |this, _: &gpui::ClickEvent, _, cx| {
                            cx.stop_propagation();
                            if !on {
                                this.set_detail_option(
                                    harness,
                                    &model,
                                    option.clone(),
                                    value.clone(),
                                    default,
                                    cx,
                                );
                            }
                        },
                    ))
                };
            segments("model-detail-context", "Context window", &theme)
                .tip("Context window")
                .child(segment(
                    "model-detail-context-off",
                    long.off_label.clone(),
                    long.off_value.clone(),
                    long.off_default,
                    !long.on,
                ))
                .child(segment(
                    "model-detail-context-on",
                    long.on_label.clone(),
                    long.on_value.clone(),
                    !long.off_default,
                    long.on,
                ))
        });
        if let Some(context) = context {
            body = body.child(setting_row("Context", &theme).child(context));
        }
        for (gx, group) in detail.options.iter().enumerate() {
            body = body.child(self.detail_option(gx, group, harness, &model_id, &theme, cx));
        }

        let favorite = detail.favorite;
        let favorite_model = model_id.clone();
        let star = div()
            .id("model-detail-favorite")
            .role(gpui::Role::Button)
            .aria_label("Favorite")
            .tip(if favorite {
                "Remove from favorites"
            } else {
                "Add to favorites"
            })
            .aria_toggled(if favorite {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .tab_index(0)
            .m(px(5.))
            .h(px(32.))
            .flex_none()
            .rounded(px(8.))
            // A fill tied to the text color reads on any card, glass or solid.
            .bg(theme.text.opacity(0.07))
            .border_1()
            .border_color(theme.border.opacity(0.6))
            .hover(|s| s.bg(theme.text.opacity(0.11)))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(7.))
            .cursor_pointer()
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_size(crate::typography::text_sm())
            .text_color(theme.text_strong)
            .child(
                crate::icons::icon(if favorite {
                    crate::icons::STAR_BOLD
                } else {
                    crate::icons::STAR
                })
                .size(px(15.))
                .text_color(if favorite {
                    theme.accent
                } else {
                    theme.text_muted
                }),
            )
            .child("Favorite")
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_detail_favorite(harness, &favorite_model, cx);
            }));

        let entity = cx.entity().downgrade();
        let container = if inline {
            div().relative()
        } else {
            popover::popover_card_flush(&theme)
                .gap_0()
                .when(!theme.is_frost(), |el| el.bg(theme.surface))
        };
        Some(
            container
                .id("model-detail-card")
                .w(px(CARD_WIDTH))
                .flex()
                .flex_col()
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(header)
                .when(
                    detail.effort.is_some()
                        || detail.fast.is_some()
                        || detail.long_context.is_some()
                        || !detail.options.is_empty()
                        || detail.pay.is_some()
                        || billed,
                    |el| el.child(divider()).child(body),
                )
                .child(star)
                .child(
                    gpui::canvas(
                        move |bounds, _, cx| {
                            let _ = entity.update(cx, |this, _| {
                                this.model_menu.card_bounds = Some(bounds);
                            });
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
                .into_any_element(),
        )
    }

    /// Which of the two copies runs: the account's or the credits one.
    fn pay_with_row(
        &self,
        pay: &own_copy::PayWith,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let (own, credits, on_credits) = (pay.own.clone(), pay.credits.clone(), pay.on_credits);
        let switch = segments("model-detail-pay-with", "Pay with", theme)
            .child(
                segment_choice(
                    "model-detail-pay-account",
                    pay.account().to_owned(),
                    !on_credits,
                    theme,
                )
                .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                    cx.stop_propagation();
                    if on_credits {
                        this.pay_with_account(&own, cx);
                    }
                })),
            )
            .child(
                segment_choice(
                    "model-detail-pay-credits",
                    "Credits".to_owned(),
                    on_credits,
                    theme,
                )
                .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                    cx.stop_propagation();
                    if !on_credits {
                        this.pay_with_credits(&credits, cx);
                    }
                })),
            );
        let row = setting_row("Pay with", theme).child(switch);
        if !matches!(pay.own, own_copy::OwnCopy::NewChat(_)) {
            return row;
        }
        let note = if on_credits {
            format!("{} opens in a new chat", pay.account())
        } else {
            "Opens in a new chat".to_owned()
        };
        div().flex().flex_col().child(row).child(
            div()
                .pb(px(6.))
                .text_size(crate::typography::text_xs())
                .text_color(theme.text_muted)
                .child(note),
        )
    }

    /// The spring track shares the model card's existing pointer and keyboard actions.
    fn detail_slider(
        &self,
        effort: &compact::CompactEffort,
        harness: HarnessId,
        model: SharedString,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = effort.labels.len();
        let selected = effort.selected;
        let width = CARD_WIDTH - 2. * PAD;
        let fraction = if self.effort_dragging {
            self.compact_motion.drag_fraction.unwrap_or(0.)
        } else {
            selected as f32 / count.saturating_sub(1).max(1) as f32
        };
        let height = preview_slider::SLIDER_HEIGHT;
        let label = effort.labels.get(selected).cloned().unwrap_or_default();
        let entity = cx.entity().downgrade();
        let down_model = model.clone();
        let key_model = model.clone();
        div()
            .id("model-detail-effort")
            .role(gpui::Role::Slider)
            .tab_index(0)
            .aria_label(SharedString::from(format!("Reasoning: {label}")))
            .aria_numeric_value(selected as f64)
            .aria_min_numeric_value(0.)
            .aria_max_numeric_value(count.saturating_sub(1) as f64)
            .relative()
            .w(px(width))
            .h(px(height))
            .cursor_pointer()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if this.select_detail_model(harness, &down_model, cx) {
                        this.effort_dragging = true;
                        this.pick_effort_at(event.position.x, cx);
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                if this.effort_dragging && event.pressed_button == Some(gpui::MouseButton::Left) {
                    this.pick_effort_at(event.position.x, cx);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.effort_dragging = false;
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.effort_dragging = false;
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                let Some(detail) = this.model_detail(cx) else {
                    return;
                };
                let Some(effort) = detail.effort else {
                    return;
                };
                let last = effort.labels.len().saturating_sub(1);
                let index = match event.keystroke.key.as_str() {
                    "left" | "down" => effort.selected.saturating_sub(1),
                    "right" | "up" => (effort.selected + 1).min(last),
                    "home" => 0,
                    "end" => last,
                    _ => return,
                };
                cx.stop_propagation();
                this.set_detail_effort(harness, &key_model, index, cx);
            }))
            .child(
                gpui::canvas(
                    move |bounds, _, cx| {
                        let _ = entity.update(cx, |this, _| this.effort_bounds = Some(bounds));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(preview_slider::PreviewTrack {
                fraction,
                preview: self.effort_dragging,
                overshoot: if self.effort_dragging {
                    self.compact_motion.overshoot
                } else {
                    0.
                },
                steps: count,
                theme: theme.clone(),
            })
            .into_any_element()
    }

    /// One more option of the card's model: a switch for an on/off option,
    /// otherwise a compact segmented choice (a context window reads
    /// "200K | 1M", not a switch).
    fn detail_option(
        &self,
        gx: usize,
        group: &SettingGroup,
        harness: HarnessId,
        model: &SharedString,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ModelSetting::Option(option) = group.id.clone() else {
            return gpui::Empty.into_any_element();
        };
        let label = div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_color(theme.text_muted)
            .child(SharedString::from(group.label.clone()));
        if is_toggle(group) && is_on_off(group) {
            let on = toggle_group_is_on(group);
            let next = zuse_protocol::presentation::model_option_switch_values(
                &option,
                group.choices.iter().map(|c| c.value.as_str()),
            )
            .map(|(on_value, off_value)| if on { off_value } else { on_value }.to_owned());
            let next_default = next
                .as_ref()
                .is_some_and(|next| group.choices.iter().any(|c| c.default && c.value == *next));
            let model = model.clone();
            return div()
                .id(("model-detail-option", gx))
                .role(gpui::Role::Switch)
                .aria_label(SharedString::from(group.label.clone()))
                .aria_toggled(if on {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .tab_index(0)
                .h(px(ROW))
                .flex()
                .items_center()
                .gap(px(8.))
                .cursor_pointer()
                .text_size(crate::typography::text_xs())
                .when_some(next, |el, next| {
                    el.on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.set_detail_option(
                            harness,
                            &model,
                            option.clone(),
                            next.clone(),
                            next_default,
                            cx,
                        );
                    }))
                })
                .child(label)
                .child(crate::settings::widgets::toggle_switch(
                    theme,
                    on,
                    SharedString::from(format!("model-detail-option-switch-{gx}")),
                ))
                .into_any_element();
        }
        if group.choices.len() <= 2 {
            // Two choices sit beside the label (Context window  200K | 1M).
            let segments = group.choices.iter().enumerate().map(|(cx_ix, choice)| {
                let model = model.clone();
                let option = option.clone();
                let value = choice.value.clone();
                let default = choice.default;
                div()
                    .id(SharedString::from(format!(
                        "model-detail-option-{gx}-{cx_ix}"
                    )))
                    .role(gpui::Role::RadioButton)
                    .aria_label(SharedString::from(choice.label.clone()))
                    .aria_selected(choice.selected)
                    .tab_index(0)
                    .flex_none()
                    .min_w(px(52.))
                    .h(px(22.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(if choice.selected {
                        theme.text
                    } else {
                        theme.text_muted
                    })
                    .when(choice.selected, |el| model_selected(el, theme))
                    .when(!choice.selected, |el| {
                        el.hover(|s| s.bg(theme.muted_fill().opacity(0.8)))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.set_detail_option(
                            harness,
                            &model,
                            option.clone(),
                            value.clone(),
                            default,
                            cx,
                        );
                    }))
                    .child(
                        div()
                            .truncate()
                            .child(SharedString::from(choice.label.clone())),
                    )
            });
            return div()
                .flex()
                .h(px(ROW))
                .items_center()
                .gap(px(12.))
                .text_size(crate::typography::text_xs())
                .child(label)
                .child(
                    div()
                        .flex_none()
                        .p(px(2.))
                        .rounded(px(8.))
                        .bg(theme.muted_fill().opacity(0.45))
                        .flex()
                        .gap(px(2.))
                        .children(segments),
                )
                .into_any_element();
        }
        // More than two choices (Devin Fusion's lead and sidekick lists)
        // can never squeeze into one segmented row: every segment would
        // shrink to a few pixels and truncate to nothing. They read as a
        // select instead — the current value beside the label — opening
        // inline into one readable row per choice.
        let open = self
            .model_menu
            .open_option
            .as_ref()
            .is_some_and(|(open_model, id)| open_model.as_str() == model.as_ref() && *id == option);
        let current = group
            .choices
            .iter()
            .find(|choice| choice.selected)
            .map(|choice| choice.label.clone())
            .unwrap_or_default();
        // A few short choices (context sizes) are a regular select; long
        // lists (Fusion's lead and sidekick) open a submenu beside the card.
        let inline =
            group.choices.len() <= 5 && group.choices.iter().all(|c| c.label.chars().count() <= 5);
        if inline {
            return self.detail_select(gx, group, label, open, harness, model, theme, cx);
        }
        let click_option = option.clone();
        let select_model = model.clone();
        let mut select = div()
            .id(SharedString::from(format!("model-detail-select-{gx}")))
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(group.label.clone()))
            .aria_expanded(open)
            .tab_index(0)
            .h(px(ROW))
            .flex()
            .items_center()
            .gap(px(12.))
            .cursor_pointer()
            .text_size(crate::typography::text_xs())
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_detail_option_list(&select_model, &click_option, cx);
            }))
            .child(label);
        select = select.child(
            div()
                .flex_none()
                .max_w(px(CARD_WIDTH - 2. * PAD - 90.))
                .flex()
                .items_center()
                .gap(px(4.))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.text_strong)
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(SharedString::from(current)),
                )
                .child(
                    crate::icons::icon(crate::icons::ALT_ARROW_RIGHT)
                        .size(px(10.))
                        .flex_none()
                        .text_color(theme.text_muted),
                ),
        );
        let mut container = div().relative().flex().flex_col().child(select);
        if open {
            let rows = group.choices.iter().enumerate().map(|(cx_ix, choice)| {
                let model = model.clone();
                let option = option.clone();
                let value = choice.value.clone();
                let default = choice.default;
                div()
                    .id(SharedString::from(format!(
                        "model-detail-choice-{gx}-{cx_ix}"
                    )))
                    .role(gpui::Role::RadioButton)
                    .aria_label(SharedString::from(choice.label.clone()))
                    .aria_selected(choice.selected)
                    .tab_index(0)
                    .h(px(26.))
                    .flex_shrink_0()
                    .px(px(8.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .text_color(if choice.selected {
                        theme.text_strong
                    } else {
                        theme.text
                    })
                    .hover(|s| s.bg(theme.muted_fill().opacity(0.7)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.model_menu.open_option = None;
                        this.set_detail_option(
                            harness,
                            &model,
                            option.clone(),
                            value.clone(),
                            default,
                            cx,
                        );
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(SharedString::from(choice.label.clone())),
                    )
                    .when(choice.selected, |el| el.child(model_check(theme)))
            });
            // The choices open beside the card, away from the model list,
            // as a submenu of their own.
            let menu = popover::popover_card(theme)
                .w(px(220.))
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .px(px(8.))
                        .pt(px(2.))
                        .pb(px(6.))
                        .text_size(crate::typography::text_xs())
                        .text_color(theme.text_muted)
                        .child(SharedString::from(group.label.clone())),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("model-detail-choices-{gx}")))
                        .role(gpui::Role::RadioGroup)
                        .aria_label(SharedString::from(group.label.clone()))
                        .max_h(px(8. * 26.))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .text_size(crate::typography::text_xs())
                        .children(rows),
                );
            // Anchor at the card's edge rather than the padded row's.
            container = container.child(
                div()
                    .absolute()
                    .top(px(-6.))
                    .left(px(-PAD))
                    .right(px(-PAD))
                    .h(px(0.))
                    .child(popover::nested_menu(
                        format!("model-detail-option-menu-{gx}"),
                        menu.into_any_element(),
                        self.model_menu.card_left,
                    )),
            );
        }
        container.into_any_element()
    }

    /// A regular select for an option with a few short choices: the
    /// settings' filled trigger beside the label, its list dropping below.
    #[allow(clippy::too_many_arguments)]
    fn detail_select(
        &self,
        gx: usize,
        group: &SettingGroup,
        label: gpui::Div,
        open: bool,
        harness: HarnessId,
        model: &SharedString,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::settings::widgets;
        let ModelSetting::Option(option) = group.id.clone() else {
            return gpui::Empty.into_any_element();
        };
        let current = group
            .choices
            .iter()
            .find(|choice| choice.selected)
            .map(|choice| choice.label.clone())
            .unwrap_or_default();
        let click_option = option.clone();
        let click_model = model.clone();
        let mut trigger = widgets::select_trigger(theme, format!("model-detail-select-{gx}"), open)
            .aria_label(SharedString::from(group.label.clone()))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_detail_option_list(&click_model, &click_option, cx);
            }))
            .child(widgets::select_value(SharedString::from(current)))
            .child(widgets::select_chevron(theme, open));
        if open {
            let rows = group.choices.iter().enumerate().map(|(n, choice)| {
                let model = model.clone();
                let option = option.clone();
                let value = choice.value.clone();
                let default = choice.default;
                widgets::select_row(
                    theme,
                    choice.selected,
                    false,
                    format!("model-detail-choice-{gx}-{n}"),
                )
                .id(SharedString::from(format!("model-detail-choice-{gx}-{n}")))
                .role(gpui::Role::MenuItemRadio)
                .aria_label(SharedString::from(choice.label.clone()))
                .aria_selected(choice.selected)
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.model_menu.open_option = None;
                    this.set_detail_option(
                        harness,
                        &model,
                        option.clone(),
                        value.clone(),
                        default,
                        cx,
                    );
                }))
                .child(
                    div()
                        .flex_1()
                        .child(SharedString::from(choice.label.clone())),
                )
                .child(widgets::select_check(theme, choice.selected))
            });
            let menu = widgets::select_menu(theme)
                .w(px(120.))
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .children(rows);
            // The card usually sits above the composer, near the window's
            // bottom: a list dropped below would be pushed back up over its
            // own trigger. Open toward the room instead, edge-aligned.
            let id = format!("model-detail-select-menu-{gx}");
            trigger = trigger.child(if self.menu_geometry().below {
                popover::nested_menu_below_end(id, menu.into_any_element())
            } else {
                popover::nested_menu_above_end(id, menu.into_any_element())
            });
        }
        div()
            .h(px(ROW))
            .flex()
            .items_center()
            .gap(px(12.))
            .text_size(crate::typography::text_xs())
            .child(label)
            .child(trigger)
            .into_any_element()
    }
}

/// Whether an option's two choices read as off and on, so a switch says it
/// all; named values (sizes, tiers) stay visible as segments.
fn is_on_off(group: &SettingGroup) -> bool {
    group.choices.iter().all(|choice| {
        matches!(
            choice.label.trim().to_ascii_lowercase().as_str(),
            "on" | "off" | "enabled" | "disabled" | "true" | "false" | "yes" | "no"
        )
    })
}
