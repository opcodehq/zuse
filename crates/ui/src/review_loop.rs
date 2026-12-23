//! The review loop's controls: the composer chip with its menu, and the
//! default for new chats in Settings. The engine hosting the chat owns the loop.
use crate::localization::message as tr;
use crate::settings::widgets;
use crate::{icons, motion, popover, state::AppState, theme::Theme};
use gpui::{prelude::*, *};
use std::time::Duration;
use zuse_engine::HarnessDescriptor;
use zuse_i18n::messages as msg;
use zuse_protocol::Model;
use zuse_protocol::review_loop::{
    MAX_ROUNDS, ReviewLoopPhase, ReviewLoopSettings, ReviewLoopStatus, Reviewer, can_review,
};
use zuse_rpc::methods;

/// Whose settings a control edits.
#[derive(Clone, PartialEq)]
pub(crate) enum Scope {
    Chat(String),
    /// The new-chat canvas: kept here until its chat is created.
    Draft,
    /// What new chats on this computer start with.
    Default,
}

pub(crate) struct ReviewLoopControl {
    state: Entity<AppState>,
    scope: Scope,
    target: Option<String>,
    status: ReviewLoopStatus,
    /// The engine answered, so the settings shown are the saved ones.
    loaded: bool,
    /// The canvas's own choice was made; otherwise the engine's default applies.
    chosen: bool,
    /// Every reviewer on the chat's computer, with its name.
    reviewers: Vec<(Reviewer, SharedString)>,
    menu: popover::Popup<()>,
    menu_scroll: ScrollHandle,
    reviewer_select: widgets::SelectState,
    rounds_select: widgets::SelectState,
    engine: Option<crate::state::EngineHandle>,
    _load: Option<Task<()>>,
    _reviewers: Option<Task<()>>,
    _state: Subscription,
}

fn reviewer_label(reviewer: &Reviewer) -> String {
    zuse_doc::parts::AgentIdentity {
        harness: reviewer.harness,
        model: reviewer.model.clone(),
    }
    .label()
}

impl ReviewLoopControl {
    pub(crate) fn new(
        state: Entity<AppState>,
        scope: Scope,
        target: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let observe = cx.observe(&state, |control, state, cx| {
            let engine = state.read(cx).engine().cloned();
            let same = match (&control.engine, &engine) {
                (Some(a), Some(b)) => a.same_connection(b),
                (None, None) => true,
                _ => false,
            };
            if !same {
                control.engine = engine;
                control.connect(cx);
            }
        });
        let mut control = Self {
            engine: state.read(cx).engine().cloned(),
            state,
            status: ReviewLoopStatus {
                chat_id: String::new(),
                settings: Default::default(),
                phase: Default::default(),
                round: 0,
                automatic_reviewer: None,
                reviewer_chat_id: None,
                unavailable: None,
            },
            scope,
            target,
            loaded: false,
            chosen: false,
            reviewers: Vec::new(),
            menu: Default::default(),
            menu_scroll: Default::default(),
            reviewer_select: Default::default(),
            rounds_select: Default::default(),
            _load: None,
            _reviewers: None,
            _state: observe,
        };
        control.connect(cx);
        control
    }

    pub(crate) fn is_for(&self, scope: &Scope, target: &Option<String>) -> bool {
        self.scope == *scope && self.target == *target
    }

    pub(crate) fn enabled(&self) -> bool {
        self.status.settings.enabled
    }

    pub(crate) fn unavailable(&self) -> bool {
        !self.loaded || self.status.unavailable.is_some()
    }

    /// The canvas's own choice, for the chat it is about to create.
    pub(crate) fn draft(&self) -> Option<ReviewLoopSettings> {
        (self.scope == Scope::Draft && self.chosen).then(|| self.status.settings.clone())
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        self.loaded = false;
        let Some(engine) = self.engine.clone() else {
            return;
        };
        self.load_reviewers(&engine, cx);
        let target = self.target.clone();
        let chat = match &self.scope {
            Scope::Chat(chat) => Some(chat.clone()),
            Scope::Draft | Scope::Default => None,
        };
        let executor = cx.background_executor().clone();
        self._load = Some(cx.spawn(async move |this, cx| {
            let mut delay = 1;
            loop {
                let (method, params) = match &chat {
                    Some(chat) => (
                        methods::OBSERVE_REVIEW_LOOP,
                        serde_json::json!({"chatId": chat, "targetDeviceId": target}),
                    ),
                    None => (
                        methods::GET_REVIEW_LOOP_DEFAULTS,
                        serde_json::json!({"targetDeviceId": target}),
                    ),
                };
                let read = crate::pull_request_detail::read_request(
                    &engine,
                    method,
                    params,
                    executor.clone(),
                )
                .await;
                match read {
                    Err(zuse_rpc::RpcError::UnknownMethod(_)) => return,
                    Ok(value) => {
                        let applied = this.update(cx, |control, cx| control.receive(value, cx));
                        if applied.is_err() || chat.is_none() {
                            return;
                        }
                        let watch = engine
                            .client()
                            .subscribe_checked(
                                methods::WATCH_REVIEW_LOOPS,
                                serde_json::json!({"targetDeviceId": target}),
                            )
                            .await;
                        if let Ok(mut rows) = watch {
                            while let Some(value) = rows.recv().await {
                                let Ok(rows) =
                                    serde_json::from_value::<Vec<ReviewLoopStatus>>(value)
                                else {
                                    break;
                                };
                                delay = 1;
                                let row =
                                    rows.into_iter().find(|r| Some(&r.chat_id) == chat.as_ref());
                                let updated = this.update(cx, |control, cx| {
                                    if let Some(row) = row {
                                        control.follow(row, cx);
                                    }
                                });
                                if updated.is_err() {
                                    return;
                                }
                            }
                        }
                    }
                    Err(_) => {}
                }
                executor.timer(Duration::from_secs(delay)).await;
                delay = (delay * 2).min(60);
            }
        }));
    }

    /// A reply that carries everything: a chat's status, or the default.
    fn receive(&mut self, value: serde_json::Value, cx: &mut Context<Self>) {
        match &self.scope {
            Scope::Chat(_) => {
                if let Ok(status) = serde_json::from_value(value) {
                    self.status = status;
                    self.loaded = true;
                }
            }
            Scope::Draft | Scope::Default => {
                if let Ok(settings) = serde_json::from_value(value) {
                    if !self.chosen {
                        self.status.settings = settings;
                    }
                    self.loaded = true;
                }
            }
        }
        cx.notify();
    }

    /// The watch leaves out why a chat can't use the loop.
    fn follow(&mut self, row: ReviewLoopStatus, cx: &mut Context<Self>) {
        self.status = ReviewLoopStatus {
            unavailable: self.status.unavailable.take(),
            automatic_reviewer: row
                .automatic_reviewer
                .clone()
                .or(self.status.automatic_reviewer.take()),
            ..row
        };
        cx.notify();
    }

    fn load_reviewers(&mut self, engine: &crate::state::EngineHandle, cx: &mut Context<Self>) {
        let engine = engine.clone();
        let target = self.target.clone();
        self._reviewers = Some(cx.spawn(async move |this, cx| {
            let agents = engine
                .client()
                .call(
                    methods::LIST_HARNESSES,
                    serde_json::json!({"targetDeviceId": target}),
                )
                .await
                .ok()
                .and_then(|v| serde_json::from_value::<Vec<HarnessDescriptor>>(v).ok())
                .unwrap_or_default();
            for agent in crate::pickers::offered_harnesses(&agents) {
                if !can_review(agent.id) || agent.id == zuse_protocol::HarnessId::ClaudeProxy {
                    continue;
                }
                let models = engine
                    .client()
                    .call(
                        methods::LIST_MODELS,
                        serde_json::json!({"harness": agent.id, "force": false, "targetDeviceId": target}),
                    )
                    .await
                    .ok()
                    .and_then(|v| serde_json::from_value::<Vec<Model>>(v).ok())
                    .unwrap_or_default();
                let added = this.update(cx, |control, cx| {
                    control.reviewers.retain(|(r, _)| r.harness != agent.id);
                    control.reviewers.extend(models.into_iter().map(|model| {
                        (
                            Reviewer {
                                harness: agent.id,
                                model: Some(model.id),
                                reasoning: None,
                            },
                            model.label.into(),
                        )
                    }));
                    cx.notify();
                });
                if added.is_err() {
                    return;
                }
            }
        }));
    }

    /// Automatic first, then every reviewer; the saved one is always listed.
    fn choices(&self) -> (Vec<(Option<Reviewer>, SharedString)>, usize) {
        let automatic = match &self.status.automatic_reviewer {
            Some(reviewer) => format!("Automatic ({})", reviewer_label(reviewer)),
            None => "Automatic".into(),
        };
        let mut choices = vec![(None, automatic.into())];
        choices.extend(
            self.reviewers
                .iter()
                .map(|(reviewer, label)| (Some(reviewer.clone()), label.clone())),
        );
        let chosen = self.status.settings.reviewer.as_ref();
        let same = |choice: &Option<Reviewer>| match (choice, chosen) {
            (Some(a), Some(b)) => a.harness == b.harness && a.model == b.model,
            (None, None) => true,
            _ => false,
        };
        let selected = choices
            .iter()
            .position(|(c, _)| same(c))
            .unwrap_or_else(|| {
                choices.push((
                    chosen.cloned(),
                    chosen.map(reviewer_label).unwrap_or_default().into(),
                ));
                choices.len() - 1
            });
        (choices, selected)
    }

    pub(crate) fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.change(|settings| settings.enabled = enabled, cx);
        // The chip's menu is where the reviewer is chosen.
        if enabled && self.scope != Scope::Default {
            self.menu.open(());
        }
    }

    fn change(&mut self, edit: impl FnOnce(&mut ReviewLoopSettings), cx: &mut Context<Self>) {
        if !self.loaded {
            return;
        }
        edit(&mut self.status.settings);
        self.chosen = true;
        cx.notify();
        let method = match &self.scope {
            Scope::Draft => return,
            Scope::Chat(_) => methods::SET_REVIEW_LOOP,
            Scope::Default => methods::SET_REVIEW_LOOP_DEFAULTS,
        };
        let params = serde_json::to_value(&self.status.settings).unwrap_or_default();
        self.send(method, params, cx);
    }

    fn send(
        &mut self,
        method: &'static str,
        mut params: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        if let Scope::Chat(chat) = &self.scope {
            params["chatId"] = chat.clone().into();
        }
        params["targetDeviceId"] = self.target.clone().into();
        cx.spawn(async move |this, cx| {
            let result = engine.client().call(method, params).await;
            let _ = this.update(cx, |control, cx| match result {
                Ok(value) => {
                    let unavailable = control.status.unavailable.take();
                    control.receive(value, cx);
                    control.status.unavailable = unavailable;
                }
                Err(error) => {
                    tracing::warn!(%error, method, "review loop change failed");
                    // Show what the engine kept.
                    control.chosen = false;
                    control.connect(cx);
                }
            });
        })
        .detach();
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) {
        if self.menu.begin_close() {
            popover::reap_popup(cx, |control: &mut Self| &mut control.menu);
        }
        cx.notify();
    }

    fn chip_label(&self) -> String {
        let round = self.status.round.max(1);
        let of = self.status.settings.max_rounds;
        match self.status.phase {
            ReviewLoopPhase::Idle => "Review".into(),
            ReviewLoopPhase::Reviewing => format!("Reviewing {round} of {of}"),
            ReviewLoopPhase::Fixing => format!("Fixing {round} of {of}"),
        }
    }

    fn render_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let theme = theme.for_popup();
        let row = |id: ElementId, label: SharedString, checked: Option<bool>| {
            let key = format!("review-loop-row-{id}");
            popover::menu_row(&theme, checked == Some(true), key)
                .id(id)
                .role(if checked.is_some() {
                    Role::MenuItemRadio
                } else {
                    Role::MenuItem
                })
                .aria_label(label.clone())
                .tab_index(0)
                .child(div().flex_1().min_w_0().truncate().child(label))
                .when(checked == Some(true), |row| {
                    row.child(
                        icons::icon(icons::CHECK)
                            .flex_none()
                            .size(px(14.))
                            .text_color(theme.accent),
                    )
                })
        };
        let (choices, selected) = self.choices();
        let reviewers = choices
            .into_iter()
            .enumerate()
            .map(|(index, (reviewer, label))| {
                row(
                    ("review-loop-reviewer", index).into(),
                    label,
                    Some(index == selected),
                )
                .on_click(cx.listener(move |control, _, _, cx| {
                    let reviewer = reviewer.clone();
                    control.change(|settings| settings.reviewer = reviewer, cx);
                }))
            })
            .collect::<Vec<_>>();
        let rounds = (1..=MAX_ROUNDS).map(|rounds| {
            let on = self.status.settings.max_rounds == rounds;
            div()
                .id(("review-loop-rounds", rounds as usize))
                .role(Role::RadioButton)
                .aria_label(rounds.to_string())
                .tab_index(0)
                .flex_1()
                .py(px(4.))
                .rounded(px(6.))
                .text_center()
                .text_size(crate::typography::text_xs())
                .cursor_pointer()
                .text_color(if on { theme.text } else { theme.text_muted })
                .when(on, |el| el.bg(theme.accent.opacity(0.12)))
                .child(rounds.to_string())
                .on_click(cx.listener(move |control, _, _, cx| {
                    control.change(|settings| settings.max_rounds = rounds, cx);
                }))
        });
        let busy = self.status.phase != ReviewLoopPhase::Idle;
        let menu = popover::popover_card(&theme)
            .id("review-loop-menu")
            .debug_selector(|| "review-loop-menu".into())
            .role(Role::Menu)
            .w(px(240.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .on_mouse_down_out(cx.listener(|control, _, _, cx| control.close_menu(cx)))
            .child(popover::menu_heading(
                &theme,
                &tr(cx, msg::native::review_loop_reviewer),
            ))
            .child(
                popover::menu_scroll_host("review-loop-reviewers").child(
                    popover::menu_scroll_list("review-loop-reviewer-list", &self.menu_scroll)
                        .max_h(px(220.))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .children(reviewers),
                ),
            )
            .child(popover::menu_heading(
                &theme,
                &tr(cx, msg::native::review_loop_rounds),
            ))
            .child(div().px(px(4.)).flex().gap(px(2.)).children(rounds))
            .child(popover::menu_separator())
            .when(busy, |menu| {
                let label = tr(cx, msg::native::review_loop_stop);
                menu.child(row("review-loop-stop".into(), label.into(), None).on_click(
                    cx.listener(|control, _, _, cx| {
                        control.send(methods::STOP_REVIEW_LOOP, serde_json::json!({}), cx);
                        control.close_menu(cx);
                    }),
                ))
            })
            .child({
                let label = tr(cx, msg::native::review_loop_off);
                row("review-loop-off".into(), label.into(), None).on_click(cx.listener(
                    |control, _, _, cx| {
                        control.set_enabled(false, cx);
                        control.close_menu(cx);
                    },
                ))
            });
        popover::anchored_menu_above(
            "review-loop-popup",
            menu.into_any_element(),
            self.menu.closing_since(),
        )
    }

    /// Settings' rows for the default, for the Chat defaults card.
    pub(crate) fn render_default_rows(
        control: &Entity<Self>,
        theme: &Theme,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        control.update(cx, |control, cx| {
            if !control.loaded {
                return Vec::new();
            }
            let on = control.enabled();
            let label = tr(cx, msg::native::review_loop);
            let accent = theme.accent;
            let switch = div()
                .id("default-review-loop")
                .debug_selector(|| "default-review-loop".into())
                .flex_none()
                .role(Role::Switch)
                .aria_label(label.clone())
                .aria_toggled(if on { Toggled::True } else { Toggled::False })
                .tab_index(0)
                .focus_visible(move |style| style.border_2().border_color(accent))
                .cursor_pointer()
                .child(widgets::toggle_switch(theme, on, "default-review-loop"))
                .on_click(cx.listener(move |control, _, _, cx| control.set_enabled(!on, cx)));
            let row = |title: &str, description: &str| {
                widgets::card_row(theme, false)
                    .items_start()
                    .child(widgets::row_copy(theme, title, description))
            };
            let mut rows = vec![
                row(&label, &tr(cx, msg::native::review_loop_default))
                    .child(switch)
                    .into_any_element(),
            ];
            if !on {
                return rows;
            }
            let (choices, selected) = control.choices();
            let labels = choices
                .iter()
                .map(|(_, label)| widgets::SelectOption::new(label.clone()))
                .collect::<Vec<_>>();
            let reviewer_title = tr(cx, msg::native::review_loop_reviewer);
            let reviewer = widgets::select(
                "default-reviewer",
                reviewer_title.clone(),
                theme,
                |control: &mut Self| &mut control.reviewer_select,
            )
            .options(labels, selected)
            .width(256.)
            .on_select(move |control, index, _, cx| {
                if let Some((reviewer, _)) = choices.get(index).cloned() {
                    control.change(|settings| settings.reviewer = reviewer, cx);
                }
            })
            .render(&control.reviewer_select, cx);
            rows.push(
                row(
                    &reviewer_title,
                    &tr(cx, msg::native::review_loop_reviewer_default),
                )
                .child(reviewer)
                .into_any_element(),
            );
            let rounds_title = tr(cx, msg::native::review_loop_rounds);
            let rounds = widgets::select(
                "default-review-rounds",
                rounds_title.clone(),
                theme,
                |control: &mut Self| &mut control.rounds_select,
            )
            .options(
                (1..=MAX_ROUNDS).map(|n| widgets::SelectOption::new(n.to_string())),
                control.status.settings.max_rounds.saturating_sub(1) as usize,
            )
            .width(256.)
            .on_select(|control, index, _, cx| {
                control.change(|settings| settings.max_rounds = index as u32 + 1, cx);
            })
            .render(&control.rounds_select, cx);
            rows.push(
                row(
                    &rounds_title,
                    &tr(cx, msg::native::review_loop_rounds_default),
                )
                .child(rounds)
                .into_any_element(),
            );
            rows
        })
    }

    pub(crate) fn dismiss_select(&mut self, cx: &mut Context<Self>) -> bool {
        if self.reviewer_select.is_open() {
            widgets::close_select(self, |control| &mut control.reviewer_select, cx);
        } else if self.rounds_select.is_open() {
            widgets::close_select(self, |control| &mut control.rounds_select, cx);
        } else {
            return false;
        }
        true
    }
}

impl Render for ReviewLoopControl {
    /// The composer's chip; nothing while the loop is off.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.enabled() {
            return div().into_any_element();
        }
        let theme = Theme::of(cx).clone();
        let label = SharedString::from(self.chip_label());
        let hover_key: SharedString = format!("composer-review-loop-{}", cx.entity_id()).into();
        let chip = div()
            .id("composer-review-loop")
            .debug_selector(|| "composer-review-loop".into())
            .role(Role::Button)
            .aria_label(label.clone())
            .aria_expanded(self.menu.is_open())
            .tab_index(0)
            .h(px(28.))
            .px(px(9.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .rounded(px(7.))
            .text_size(crate::typography::text_xs())
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.accent)
            .cursor_pointer()
            .bg(motion::hover_blend(
                &hover_key,
                theme.accent.opacity(0.10),
                theme.accent.opacity(0.18),
            ))
            .on_hover(motion::hover_listener(hover_key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|control, _, _, cx| {
                    cx.stop_propagation();
                    control.menu.note_trigger_press();
                }),
            )
            .on_click(cx.listener(|control, _, _, cx| {
                if control.menu.take_press_was_open() || control.menu.is_open() {
                    control.close_menu(cx);
                } else {
                    control.menu.open(());
                    cx.notify();
                }
            }))
            .child(
                icons::icon(icons::GIT_COMPARE)
                    .size(px(13.))
                    .text_color(theme.accent),
            )
            .child(label);
        let menu = self
            .menu
            .get()
            .is_some()
            .then(|| self.render_menu(&theme, cx));
        div()
            .relative()
            .flex_none()
            .child(chip)
            .when_some(menu, |el, menu| {
                el.child(div().absolute().top_0().left_0().size_0().child(menu))
            })
            .into_any_element()
    }
}
