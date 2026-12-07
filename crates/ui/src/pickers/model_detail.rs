//! The model menu's detail card: what the hovered (or keyboard-highlighted)
//! model offers, and its reasoning, fast mode and other options.
//!
//! The card always describes one row. Its values are what picking that row
//! would run with; changing any of them applies to that model and selects it,
//! so a click on the row afterwards (or closing the menu) keeps them.
use super::*;
use crate::tooltip::TooltipExt as _;

pub(super) const CARD_WIDTH: f32 = 240.;
const PAD: f32 = 12.;
const HEADER: f32 = 40.;
/// Option rows and toggle chips share one height.
const ROW: f32 = 30.;
const TOGGLE: f32 = 28.;
/// The reasoning slider: a pill track, a soft pill knob and dot stops.
const TRACK: f32 = 20.;
const KNOB_W: f32 = 22.;
const KNOB_H: f32 = 14.;
const DOT: f32 = 3.;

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
    pub is_default: bool,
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

/// An icon-only toggle in the card: the pixel icon, muted when off and in
/// the accent on a faint wash when on. The tooltip names it and its state.
fn icon_toggle(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    on: bool,
    tip: &'static str,
    theme: &Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let hover = theme.muted_fill().opacity(0.8);
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(label)
        .aria_toggled(if on {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .tab_index(0)
        .size(px(TOGGLE))
        .flex_none()
        .rounded(px(7.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(on, |el| el.bg(theme.accent.opacity(0.12)))
        .when(!on, |el| el.hover(move |s| s.bg(hover)))
        .tip(tip)
        .on_click(on_click)
        .child(
            crate::icons::icon(icon)
                .size(px(16.))
                .flex_none()
                .text_color(if on { theme.accent } else { theme.text_muted }),
        )
        .into_any_element()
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

impl Pickers {
    /// The reasoning level the model trigger names after the model, for
    /// every model that has one (a reasoning ladder or an effort option).
    pub(super) fn chip_reasoning_label(&self, cx: &App) -> Option<SharedString> {
        if self.is_settings_model() {
            return None;
        }
        let effort = self.compact_effort(cx)?;
        effort.labels.get(effort.selected).cloned()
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

    fn row_ladder(&self, row: &ModelRowData, cx: &App) -> Vec<ReasoningLevel> {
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
        let configurable = self.model_configuration_available(cx);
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
            favorite: self.defaults.is_favorite(row.harness, &row.model.id),
            is_default: crate::settings::default_model(cx).is_some_and(|m| {
                super::entry(m.provider, &m.model_options) == row.harness && m.model == row.model.id
            }),
            effort,
            fast,
            long_context: long,
            options: groups,
            row,
        })
    }

    /// Keep the highlight on the same account and model after the list re-sorts.
    fn follow_row(&mut self, harness: HarnessId, model: &str, account_id: Option<&str>, cx: &App) {
        if let Some(ix) = self.model_rows(cx).iter().position(|row| {
            row.harness == harness
                && row.model.id == model
                && row.account_id.as_deref() == account_id
        }) {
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
        let row = self
            .model_rows(cx)
            .iter()
            .find(|row| {
                row.harness == harness
                    && row.model.id == model
                    && self
                        .model_rows(cx)
                        .get(self.active)
                        .is_none_or(|active| row.account_id == active.account_id)
            })
            .cloned();
        let Some(row) = row else {
            return false;
        };
        if self.row_is_selected(&row, cx) {
            return true;
        }
        if self.selection(cx).harness != Some(harness) {
            if self.harness_locked(cx) {
                return false;
            }
            self.pick_harness(harness, cx);
        }
        self.pick_row_account(&row, cx);
        self.pick_model(model.to_owned(), cx);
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
        self.defaults.toggle_favorite(harness, model);
        self.persist_defaults();
        self.catalog_rev += 1;
        self.follow_row(harness, model, account_id.as_deref(), cx);
        self.scroll_to_model_row(self.active, gpui::ScrollStrategy::Nearest, cx);
        cx.notify();
    }

    /// Make the card's model the default for new chats (Settings → Default
    /// models).
    pub(super) fn set_detail_default(
        &mut self,
        harness: HarnessId,
        model: &str,
        label: &str,
        cx: &mut Context<Self>,
    ) {
        let mut selection = zuse_protocol::presentation::DefaultModelSelection {
            provider: harness,
            model: model.to_owned(),
            label: label.to_owned(),
            model_options: Default::default(),
        };
        super::to_wire(&mut selection.provider, &mut selection.model_options);
        crate::settings::update(crate::settings::SavePolicy::Immediate, cx, |settings| {
            settings.default_model = Some(selection);
        });
        self.catalog_rev += 1;
        cx.refresh_windows();
        cx.notify();
    }

    /// Stop starting new chats with a particular model.
    pub(super) fn clear_detail_default(&mut self, cx: &mut Context<Self>) {
        crate::settings::update(crate::settings::SavePolicy::Immediate, cx, |settings| {
            settings.default_model = None;
        });
        self.catalog_rev += 1;
        cx.refresh_windows();
        cx.notify();
    }

    pub(super) fn render_model_detail(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let detail = self.model_detail(cx)?;
        let theme = Theme::of(cx).for_popup();
        let ink = popover::dither_ink(&theme);
        let harness = detail.row.harness;
        let model_id: SharedString = detail.row.model.id.clone().into();
        let label: SharedString = detail.row.model.label.clone().into();
        let (path, tint) = harness_brand_icon(harness);
        let divider = || div().h(px(1.)).flex_none().bg(theme.border.opacity(0.5));
        let header = div()
            .relative()
            .h(px(HEADER))
            .px(px(PAD))
            .flex()
            .items_center()
            .child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .w(px(130.))
                    .h(px(HEADER))
                    .child(zuse_viewport::dither::corner(
                        ink.opacity(0.55),
                        popover::CARD_RADIUS,
                    )),
            )
            .child(
                div()
                    .id("model-detail-name")
                    .relative()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(crate::icons::brand_icon(
                        path,
                        16.,
                        tint.unwrap_or(theme.text),
                    ))
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(CARD_WIDTH - 2. * PAD - 96.))
                            .truncate()
                            .text_size(crate::typography::text_sm())
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text_strong)
                            .child(label.clone()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::typography::text_xs())
                            .text_color(theme.text_muted)
                            .child(detail.row.harness_name.clone()),
                    )
                    .when_some(card_note(&detail.row), |el, note| el.tip(note)),
            );

        let mut body = div()
            .px(px(PAD))
            .pt(px(10.))
            .pb(px(PAD))
            .flex()
            .flex_col()
            .gap(px(8.));
        if let Some(effort) = detail.effort.as_ref() {
            let current = effort
                .labels
                .get(effort.selected)
                .cloned()
                .unwrap_or_default();
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(crate::typography::text_xs())
                    .child(div().text_color(theme.text_muted).child("Reasoning"))
                    .child(div().text_color(theme.text).child(current)),
            );
            if effort.labels.len() > 1 {
                body =
                    body.child(self.detail_slider(effort, harness, model_id.clone(), &theme, cx));
            }
            body = body.child(div().h(px(1.)));
        }

        // One row under the slider: icon toggles on the left, the context
        // window switch on the right. Hover names each toggle.
        let mut toggles = div().flex().items_center().gap(px(2.));
        if let Some(on) = detail.fast {
            let model = model_id.clone();
            toggles = toggles.child(icon_toggle(
                "model-detail-fast",
                crate::icons::DITHER_BOLT,
                "Fast mode",
                on,
                if on {
                    "Fast mode · On"
                } else {
                    "Fast mode · Off"
                },
                &theme,
                cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.set_detail_fast(harness, &model, !on, cx);
                }),
            ));
        }
        let favorite = detail.favorite;
        let favorite_model = model_id.clone();
        toggles = toggles.child(icon_toggle(
            "model-detail-favorite",
            crate::icons::DITHER_BOOKMARK,
            "Favorite",
            favorite,
            if favorite {
                "Remove from favorites"
            } else {
                "Add to favorites"
            },
            &theme,
            cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                cx.stop_propagation();
                this.toggle_detail_favorite(harness, &favorite_model, cx);
            }),
        ));
        let is_default = detail.is_default;
        let default_model = model_id.clone();
        let default_label = label.clone();
        toggles = toggles.child(icon_toggle(
            "model-detail-default",
            crate::icons::DITHER_FLAG,
            "Default model",
            is_default,
            if is_default {
                "Default model · New chats start here"
            } else {
                "Set as default"
            },
            &theme,
            cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                cx.stop_propagation();
                if is_default {
                    this.clear_detail_default(cx);
                } else {
                    this.set_detail_default(harness, &default_model, &default_label, cx);
                }
            }),
        ));
        let context = detail.long_context.clone().map(|long| {
            let segment =
                |id: &'static str, text: String, value: String, default: bool, on: bool| {
                    let model = model_id.clone();
                    let option = long.option.clone();
                    div()
                        .id(id)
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
                        .when(on, |el| model_selected(el, &theme))
                        .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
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
                        }))
                        .child(text)
                };
            div()
                .id("model-detail-context")
                .role(gpui::Role::RadioGroup)
                .aria_label("Context window")
                .tip("Context window")
                .flex_none()
                .p(px(2.))
                .rounded(px(8.))
                .bg(theme.muted_fill().opacity(0.45))
                .flex()
                .gap(px(2.))
                .text_size(crate::typography::text_xs())
                .font_weight(gpui::FontWeight::MEDIUM)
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
        body = body.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(toggles)
                .children(context),
        );
        for (gx, group) in detail.options.iter().enumerate() {
            body = body.child(self.detail_option(gx, group, harness, &model_id, &theme, cx));
        }

        let entity = cx.entity().downgrade();
        Some(
            popover::popover_card_flush(&theme)
                .id("model-detail-card")
                .w(px(CARD_WIDTH))
                .flex()
                .flex_col()
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(header)
                .child(divider())
                .child(body)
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

    /// The reasoning slider: a rounded track with a dithered fill up to a
    /// knob that rests on the model's reasoning levels.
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
        let inset = compact::THUMB_INSET;
        let stop_x = |index: usize| {
            inset + index as f32 / count.saturating_sub(1).max(1) as f32 * (width - 2. * inset)
        };
        let knob_x = stop_x(selected);
        let (track, knob_w, knob_h) = (TRACK, KNOB_W, KNOB_H);
        let radius = track / 2.;
        // The hit area stays comfortable when the track is slim.
        let height = track.max(knob_h) + 4.;
        let top = (height - track) / 2.;
        let ink = popover::dither_ink(theme);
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
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(top))
                    .w(px(width))
                    .h(px(track))
                    .rounded_full()
                    .bg(theme.muted_fill().opacity(0.55)),
            )
            // The filled span: a faint accent wash with a light dither
            // texture, rounded at both ends like the track.
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(top))
                    .h(px(track))
                    .w(px((knob_x + radius.max(knob_w / 2.)).min(width)))
                    .rounded_full()
                    .bg(theme.accent.opacity(0.12))
                    .child(zuse_viewport::dither::ramp(ink.opacity(0.32), radius)),
            )
            .children(((selected + 1)..count).map(|index| {
                div()
                    .absolute()
                    .left(px(stop_x(index) - DOT / 2.))
                    .top(px((height - DOT) / 2.))
                    .size(px(DOT))
                    .rounded_full()
                    .bg(theme.text_muted.opacity(0.5))
            }))
            .child(
                div()
                    .absolute()
                    .left(px(knob_x - knob_w / 2.))
                    .top(px((height - knob_h) / 2.))
                    .w(px(knob_w))
                    .h(px(knob_h))
                    .rounded_full()
                    .bg(gpui::white())
                    .shadow_sm(),
            )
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
            .text_color(theme.text)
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
                .h(px(22.))
                .max_w(px(CARD_WIDTH - 2. * PAD - 90.))
                .px(px(8.))
                .rounded(px(6.))
                .bg(theme.muted_fill().opacity(0.45))
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.text)
                        .child(SharedString::from(current)),
                )
                .child(
                    crate::icons::icon(if open {
                        crate::icons::ALT_ARROW_UP
                    } else {
                        crate::icons::ALT_ARROW_DOWN
                    })
                    .size(px(10.))
                    .flex_none()
                    .text_color(theme.text_muted),
                ),
        );
        let mut container = div().flex().flex_col().child(select);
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
                    .h(px(24.))
                    .flex_shrink_0()
                    .px(px(8.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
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
                            .min_w_0()
                            .truncate()
                            .child(SharedString::from(choice.label.clone())),
                    )
            });
            container = container.child(
                div()
                    .id(SharedString::from(format!("model-detail-choices-{gx}")))
                    .role(gpui::Role::RadioGroup)
                    .aria_label(SharedString::from(group.label.clone()))
                    .max_h(px(7. * 24. + 8.))
                    .overflow_y_scroll()
                    .mt(px(2.))
                    .p(px(2.))
                    .rounded(px(8.))
                    .bg(theme.muted_fill().opacity(0.25))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .children(rows),
            );
        }
        container.into_any_element()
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
