//! The review loop's controls: the composer chip with its menu, and the
//! default for new chats in Settings. The engine hosting the chat owns the loop.
use crate::localization::message as tr;
use crate::settings::widgets;
use crate::tooltip::TooltipExt as _;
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
    scope: Scope,
    target: Option<String>,
    status: ReviewLoopStatus,
    /// The engine answered, so the settings shown are the saved ones.
    loaded: bool,
    /// The canvas's own choice was made; otherwise the engine's default applies.
    chosen: bool,
    /// Every reviewer on the chat's computer.
    reviewers: Vec<Choice>,
    menu: popover::Popup<()>,
    reviewer_select: widgets::SelectState,
    focus: FocusHandle,
    /// Where typing continues when the menu closes: the message field.
    pub(crate) return_focus: Option<FocusHandle>,
    engine: Option<crate::state::EngineHandle>,
    _load: Option<Task<()>>,
    _reviewers: Option<Task<()>>,
    _state: Subscription,
}

/// One entry of the Reviewer list; no reviewer is Automatic.
#[derive(Clone)]
struct Choice {
    reviewer: Option<Reviewer>,
    label: SharedString,
    /// The agent that offers the model.
    agent: Option<SharedString>,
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
            reviewer_select: Default::default(),
            focus: cx.focus_handle(),
            return_focus: None,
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

    /// Why this chat can't use the loop, in the engine's words.
    pub(crate) fn reason(&self) -> Option<SharedString> {
        self.status.unavailable.clone().map(Into::into)
    }

    /// The canvas's own choice, for the chat it is about to create.
    pub(crate) fn draft(&self) -> Option<ReviewLoopSettings> {
        (self.scope == Scope::Draft && self.chosen).then(|| self.status.settings.clone())
    }

    /// A new chat whose loop nobody has set yet.
    pub(crate) fn follows_default(&self) -> bool {
        self.scope == Scope::Draft && !self.chosen
    }

    /// Read the saved settings again, showing the known ones until then.
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        let loaded = self.loaded;
        self.chosen = false;
        self.connect(cx);
        self.loaded = loaded;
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
                                let updated =
                                    this.update(cx, |control, cx| control.follow(row, cx));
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

    /// The watch lists the loops that are on, and leaves out why a chat can't
    /// use one.
    fn follow(&mut self, row: Option<ReviewLoopStatus>, cx: &mut Context<Self>) {
        let Some(row) = row else {
            self.status.settings.enabled = false;
            self.status.phase = ReviewLoopPhase::Idle;
            cx.notify();
            return;
        };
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
                    control
                        .reviewers
                        .retain(|c| c.reviewer.as_ref().is_none_or(|r| r.harness != agent.id));
                    control
                        .reviewers
                        .extend(models.into_iter().map(|model| Choice {
                            reviewer: Some(Reviewer {
                                harness: agent.id,
                                model: Some(model.id),
                                reasoning: None,
                            }),
                            label: model.label.into(),
                            agent: Some(crate::pickers::harness_display_name(agent.id).into()),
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
    fn choices(&self, cx: &App) -> (Vec<Choice>, usize) {
        let label = match &self.status.automatic_reviewer {
            Some(reviewer) => tr(cx, |l| {
                msg::native::review_loop_automatic_named(l, reviewer_label(reviewer))
            }),
            None => tr(cx, msg::native::review_loop_automatic),
        };
        let mut choices = vec![Choice {
            reviewer: None,
            label: label.into(),
            agent: None,
        }];
        choices.extend(self.reviewers.iter().cloned());
        let chosen = self.status.settings.reviewer.as_ref();
        let same = |choice: &Choice| match (&choice.reviewer, chosen) {
            (Some(a), Some(b)) => a.harness == b.harness && a.model == b.model,
            (None, None) => true,
            _ => false,
        };
        let selected = choices.iter().position(same).unwrap_or_else(|| {
            choices.push(Choice {
                reviewer: chosen.cloned(),
                label: chosen.map(reviewer_label).unwrap_or_default().into(),
                agent: chosen.map(|r| crate::pickers::harness_display_name(r.harness).into()),
            });
            choices.len() - 1
        });
        (choices, selected)
    }

    /// Who reviews: the agent's mark, the model, and the agent it runs in.
    /// The chip's menu and Settings use the same list.
    fn reviewer_select(&self, theme: &Theme, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let (choices, selected) = self.choices(cx);
        let options = choices
            .iter()
            .map(|choice| {
                let mut option = widgets::SelectOption::new(choice.label.clone());
                let muted = theme.text_muted;
                if choice.reviewer.is_none() {
                    option = option.leading(move || {
                        icons::icon(icons::BOT)
                            .size(px(14.))
                            .text_color(muted)
                            .into_any_element()
                    });
                }
                if let Some(reviewer) = &choice.reviewer {
                    let (mark, tint) = crate::pickers::agent_brand_icon(
                        reviewer.harness,
                        reviewer.model.as_deref(),
                    );
                    let tint = tint.unwrap_or(theme.text);
                    option = option.leading(move || icons::brand_icon(mark, 14., tint));
                }
                match &choice.agent {
                    Some(agent) => option.detail(agent.clone()),
                    None => option,
                }
            })
            .collect::<Vec<_>>();
        widgets::select(
            "review-loop-reviewer",
            tr(cx, msg::native::review_loop_reviewer),
            theme,
            |control: &mut Self| &mut control.reviewer_select,
        )
        .options(options, selected)
        .width(width)
        .menu_width(280.)
        .on_select(move |control, index, _, cx| {
            if let Some(choice) = choices.get(index).cloned() {
                control.change(|settings| settings.reviewer = choice.reviewer, cx);
            }
        })
        .render(&self.reviewer_select, cx)
        .into_any_element()
    }

    /// One to five, for the chip's menu and Settings. The track matches the
    /// Reviewer dropdown beside it.
    fn rounds_tabs(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let rounds = self.status.settings.max_rounds;
        div()
            .id("review-loop-rounds")
            .role(Role::TabList)
            .aria_label(tr(cx, msg::native::review_loop_rounds))
            .flex_none()
            .h(px(28.))
            .p(px(2.))
            .gap(px(2.))
            .rounded(px(7.))
            .bg(widgets::select_fill(theme, false))
            .flex()
            .items_center()
            .children((1..=MAX_ROUNDS).map(|round| {
                let selected = round == rounds;
                let (text, accent) = (theme.text, theme.accent);
                div()
                    .id(("review-loop-round", round as usize))
                    .role(Role::Tab)
                    .aria_selected(selected)
                    .tab_index(0)
                    .h(px(24.))
                    .px(px(10.))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .text_size(crate::typography::text_xs())
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .focus_visible(move |tab| tab.border_1().border_color(accent))
                    .map(|tab| match selected {
                        true => tab
                            .bg(theme.pill_selected())
                            .text_color(theme.text)
                            .when(!theme.appearance.is_dark(), |tab| {
                                tab.shadow(crate::theme::card_selected_shadows())
                            }),
                        false => tab
                            .text_color(theme.text_muted)
                            .hover(move |tab| tab.text_color(text)),
                    })
                    .child(round.to_string())
                    .on_click(cx.listener(move |control, _, _, cx| {
                        control.change(|settings| settings.max_rounds = round, cx);
                    }))
            }))
            .into_any_element()
    }

    pub(crate) fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.change(|settings| settings.enabled = enabled, cx);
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

    /// Close the menu and go back to typing.
    fn leave_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menu(cx);
        if let Some(focus) = &self.return_focus {
            window.focus(focus, cx);
        }
    }

    fn chip_label(&self, cx: &App) -> String {
        let round = self.status.round.max(1);
        let of = self.status.settings.max_rounds;
        match self.status.phase {
            ReviewLoopPhase::Idle => tr(cx, msg::native::review_loop_chip),
            ReviewLoopPhase::Reviewing => {
                tr(cx, |l| msg::native::review_loop_reviewing(l, of, round))
            }
            ReviewLoopPhase::Fixing => tr(cx, |l| msg::native::review_loop_fixing(l, of, round)),
        }
    }

    fn render_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let theme = theme.for_popup();
        let action = |id: &'static str, label: String| {
            popover::menu_row(&theme, false, format!("{id}-row"))
                .id(id)
                .role(Role::MenuItem)
                .aria_label(label.clone())
                .tab_index(0)
                .child(div().flex_1().min_w_0().truncate().child(label))
        };
        let setting = |label: String, control: AnyElement| {
            div()
                .min_h(px(36.))
                .pl(px(8.))
                .pr(px(4.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .text_size(crate::typography::text_sm())
                .text_color(theme.text)
                .child(label)
                .child(control)
        };
        let reviewer = self.reviewer_select(&theme, 188., cx);
        let rounds = self.rounds_tabs(&theme, cx);
        let menu = popover::popover_card(&theme)
            .id("review-loop-menu")
            .debug_selector(|| "review-loop-menu".into())
            .role(Role::Menu)
            .w(px(300.))
            .flex()
            .flex_col()
            .gap(px(2.))
            // The reviewer list opens over this menu, and a press in it is not
            // one outside.
            .on_mouse_down_out(cx.listener(|control, _, _, cx| {
                if !control.reviewer_select.is_open() {
                    control.close_menu(cx);
                }
            }))
            .child(popover::menu_heading(
                &theme,
                &tr(cx, msg::native::review_loop),
            ))
            .child(setting(tr(cx, msg::native::review_loop_reviewer), reviewer))
            .child(setting(tr(cx, msg::native::review_loop_rounds), rounds))
            .child(popover::menu_separator())
            .when(self.status.phase != ReviewLoopPhase::Idle, |menu| {
                menu.child(
                    action("review-loop-stop", tr(cx, msg::native::review_loop_stop)).on_click(
                        cx.listener(|control, _, window, cx| {
                            control.send(methods::STOP_REVIEW_LOOP, serde_json::json!({}), cx);
                            control.leave_menu(window, cx);
                        }),
                    ),
                )
            })
            .child(
                action("review-loop-off", tr(cx, msg::native::review_loop_off)).on_click(
                    cx.listener(|control, _, window, cx| {
                        control.set_enabled(false, cx);
                        control.leave_menu(window, cx);
                    }),
                ),
            );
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
                widgets::card_row(theme, false).child(widgets::row_copy(theme, title, description))
            };
            let mut rows = vec![
                row(&label, &tr(cx, msg::native::review_loop_default))
                    .child(switch)
                    .into_any_element(),
            ];
            if !on {
                return rows;
            }
            let reviewer = control.reviewer_select(theme, 256., cx);
            rows.push(
                row(
                    &tr(cx, msg::native::review_loop_reviewer),
                    &tr(cx, msg::native::review_loop_reviewer_default),
                )
                .items_start()
                .child(reviewer)
                .into_any_element(),
            );
            let rounds = control.rounds_tabs(theme, cx);
            rows.push(
                row(
                    &tr(cx, msg::native::review_loop_rounds),
                    &tr(cx, msg::native::review_loop_rounds_default),
                )
                .items_start()
                .child(rounds)
                .into_any_element(),
            );
            rows
        })
    }

    pub(crate) fn dismiss_select(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.reviewer_select.is_open();
        if open {
            widgets::close_select(self, |control| &mut control.reviewer_select, cx);
        }
        open
    }
}

impl Render for ReviewLoopControl {
    /// The composer's chip, which it shows only while the loop is on.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        let label = SharedString::from(self.chip_label(cx));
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
            .when(!self.menu.is_open(), |chip| {
                chip.tip(tr(cx, msg::native::review_loop))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|control, _, _, cx| {
                    cx.stop_propagation();
                    control.menu.note_trigger_press();
                }),
            )
            .on_click(cx.listener(|control, _, window, cx| {
                if control.menu.take_press_was_open() || control.menu.is_open() {
                    control.leave_menu(window, cx);
                } else {
                    control.menu.open(());
                    window.focus(&control.focus, cx);
                    cx.notify();
                }
            }))
            .child(
                icons::icon(icons::GIT_STATE_REVIEW)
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
            .track_focus(&self.focus)
            // The reviewer list takes its own Escape first.
            .on_key_down(cx.listener(|control, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && control.menu.is_open() {
                    cx.stop_propagation();
                    control.leave_menu(window, cx);
                }
            }))
            .child(chip)
            .when_some(menu, |el, menu| {
                el.child(div().absolute().top_0().left_0().size_0().child(menu))
            })
    }
}
