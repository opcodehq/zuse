//! Where people say what a model costs: a dialog that knows nothing about
//! computers, and the dashboard's part, which tells all of them.
use super::{Action, Kind as Call, UsageDashboard};
use crate::{
    connect_dialog::{self as dialog, Kind, Tone},
    input::{Changed, Submitted, TextInput},
    localization::message as tr,
    onboarding::look,
    settings_style as style,
};
use gpui::{prelude::*, *};
use serde_json::Value;
use zuse_i18n::{
    Localizer,
    messages::{common, usage as text},
};
use zuse_protocol::{
    usage::{CostStatus, Overview},
    usage_prices::{CustomPrice, SET_PRICE, SetPrice, TokenPrices, parse_price},
};

const SUGGESTIONS: usize = 4;

pub(super) enum PriceEvent {
    Save(SetPrice),
    Close,
}
impl EventEmitter<PriceEvent> for PriceDialog {}

/// The models to choose from.
#[derive(Default)]
pub(super) struct Choices {
    /// Those without a price, the most used first, then those the user priced.
    models: Vec<(String, Option<CustomPrice>)>,
    /// Those with a price to borrow, the most used first.
    known: Vec<String>,
}
impl Choices {
    pub fn of(report: &Overview) -> Self {
        let custom = report.custom_prices.clone().unwrap_or_default();
        let mut used: Vec<_> = report.by_model.iter().collect();
        used.sort_by_key(|model| std::cmp::Reverse(model.summary.tokens.total()));
        let (known, unpriced): (Vec<_>, Vec<_>) = used
            .into_iter()
            .partition(|model| model.summary.cost_status == CostStatus::Known);
        let names = |models: Vec<&zuse_protocol::usage::Group>| {
            models.into_iter().map(|model| model.key.clone()).collect()
        };
        let unpriced: Vec<String> = names(unpriced);
        let models = unpriced
            .into_iter()
            .filter(|model| !custom.contains_key(model))
            .map(|model| (model, None))
            .chain(
                custom
                    .iter()
                    .map(|(model, price)| (model.clone(), Some(price.clone()))),
            )
            .collect();
        Self {
            models,
            known: names(known),
        }
    }
    fn price(&self, model: &str) -> Option<&CustomPrice> {
        let (_, price) = self.models.iter().find(|(name, _)| name == model)?;
        price.as_ref()
    }
}

enum Status {
    Idle,
    Saving,
    Saved,
    Failed(String),
}

pub(super) struct PriceDialog {
    choices: Choices,
    /// Whether the price is saved on more than this computer.
    several: bool,
    model: String,
    /// Costs the same as another model, instead of rates of its own.
    borrows: bool,
    /// Input, output and cached input.
    rates: [Entity<TextInput>; 3],
    other: Entity<TextInput>,
    status: Status,
    focus: FocusHandle,
    _inputs: Vec<Subscription>,
}

impl PriceDialog {
    pub fn new(
        choices: Choices,
        several: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let rates = std::array::from_fn(|_| cx.new(|cx| TextInput::new("0.00", window, cx)));
        let name = tr(cx, text::prices_other);
        let other = cx.new(|cx| TextInput::new(&name, window, cx));
        let mut inputs = Vec::new();
        for input in rates.iter().chain([&other]) {
            inputs.push(cx.subscribe(input, |this, _, _: &Changed, cx| {
                if !matches!(this.status, Status::Saving) {
                    this.status = Status::Idle;
                }
                cx.notify();
            }));
            inputs.push(cx.subscribe(input, |this, _, _: &Submitted, cx| this.save(cx)));
        }
        let model = choices.models.first().map(|(model, _)| model.clone());
        let mut this = Self {
            choices,
            several,
            model: String::new(),
            borrows: false,
            rates,
            other,
            status: Status::Idle,
            focus: cx.focus_handle(),
            _inputs: inputs,
        };
        this.choose(model.unwrap_or_default(), cx);
        this
    }

    /// Shows what a newer report says, without touching what is being typed.
    pub fn refresh(&mut self, choices: Choices, cx: &mut Context<Self>) {
        self.choices = choices;
        cx.notify();
    }

    /// The computers have answered; `failure` says which of them refused.
    pub fn saved(&mut self, failure: Option<String>, cx: &mut Context<Self>) {
        self.status = failure.map_or(Status::Saved, Status::Failed);
        cx.notify();
    }

    fn choose(&mut self, model: String, cx: &mut Context<Self>) {
        let price = self.choices.price(&model);
        self.borrows = matches!(price, Some(CustomPrice::SameAs { .. }));
        let mut rates = [const { String::new() }; 3];
        let mut other = String::new();
        match price {
            Some(CustomPrice::Rates(prices)) => {
                rates = [Some(prices.input), Some(prices.output), prices.cached]
                    .map(|price| price.map(|price| price.to_string()).unwrap_or_default());
            }
            Some(CustomPrice::SameAs { model }) => other = model.clone(),
            None => {}
        }
        for (input, value) in self.rates.iter().zip(rates) {
            input.update(cx, |input, cx| input.set_value(value, cx));
        }
        self.other
            .update(cx, |input, cx| input.set_value(other, cx));
        self.model = model;
        self.status = Status::Idle;
        self.focus_first(cx);
        cx.notify();
    }

    fn borrow(&mut self, borrows: bool, cx: &mut Context<Self>) {
        self.borrows = borrows;
        self.status = Status::Idle;
        self.focus_first(cx);
        cx.notify();
    }

    fn focus_first(&self, cx: &mut Context<Self>) {
        let first = if self.borrows {
            &self.other
        } else {
            &self.rates[0]
        };
        first.update(cx, |input, cx| input.focus(cx));
    }

    /// The price as typed, once it is complete.
    fn typed(&self, cx: &App) -> Option<CustomPrice> {
        if self.borrows {
            let model = self.other.read(cx).value(cx).trim().to_owned();
            return (!model.is_empty()).then_some(CustomPrice::SameAs { model });
        }
        let [input, output, cached] = self.rates.each_ref().map(|rate| rate.read(cx).value(cx));
        Some(CustomPrice::Rates(TokenPrices {
            input: parse_price(&input)?,
            output: parse_price(&output)?,
            cached: if cached.trim().is_empty() {
                None
            } else {
                Some(parse_price(&cached)?)
            },
        }))
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if let Some(price) = self.typed(cx) {
            self.send(Some(price), cx);
        }
    }

    fn send(&mut self, price: Option<CustomPrice>, cx: &mut Context<Self>) {
        if matches!(self.status, Status::Saving) {
            return;
        }
        self.status = Status::Saving;
        let model = self.model.clone();
        cx.emit(PriceEvent::Save(SetPrice { model, price }));
        cx.notify();
    }

    fn models(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.choices.models.iter().enumerate();
        div()
            .id("usage-price-models")
            .role(Role::ListBox)
            .aria_label(tr(cx, text::prices_title))
            .max_h(px(172.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(2.))
            .children(rows.map(|(index, (model, price))| {
                let chosen = *model == self.model;
                let pick = model.clone();
                div()
                    .id(("usage-price-model", index))
                    .role(Role::ListBoxOption)
                    .aria_selected(chosen)
                    .aria_label(model.clone())
                    .tab_index(0)
                    .flex_none()
                    .h(px(32.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .rounded(px(7.))
                    .text_size(px(12.))
                    .cursor_pointer()
                    .when(chosen, |row| row.bg(style::frame_bg()))
                    .hover(|row| row.bg(style::frame_bg()))
                    .child(div().min_w_0().truncate().child(model.clone()))
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(180.))
                            .truncate()
                            .text_color(look::muted())
                            .child(in_words(price.as_ref(), cx)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.choose(pick.clone(), cx)))
            }))
    }

    fn rates(&self, cx: &App) -> Div {
        let labels: [fn(&Localizer) -> String; 3] =
            [text::prices_input, text::prices_output, text::prices_cached];
        let fields = labels.into_iter().zip(&self.rates).map(|(label, input)| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(dialog::hint(tr(cx, label)))
                .child(field(input, cx))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(div().flex().gap(px(8.)).children(fields))
            .child(dialog::hint(tr(cx, text::prices_unit)))
    }

    fn same_as(&self, cx: &mut Context<Self>) -> Div {
        let typed = self.other.read(cx).value(cx).trim().to_lowercase();
        let known = self.choices.known.iter();
        let fitting = known
            .filter(|name| **name != self.model && name.to_lowercase() != typed)
            .filter(|name| name.to_lowercase().contains(&typed))
            .take(SUGGESTIONS);
        let suggestions: Vec<_> = fitting.cloned().collect();
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(field(&self.other, cx))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .children(suggestions.into_iter().map(|name| {
                        let id = SharedString::from(format!("usage-price-same-{name}"));
                        dialog::button(id, name.clone(), Kind::Secondary, true)
                            .h(px(26.))
                            .font_weight(FontWeight::NORMAL)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let name = name.clone();
                                this.other.update(cx, |input, cx| input.set_value(name, cx));
                                this.status = Status::Idle;
                                cx.notify();
                            }))
                    })),
            )
    }

    fn form(&self, cx: &mut Context<Self>) -> Div {
        let way =
            |id: &'static str, label: fn(&Localizer) -> String, borrows, cx: &mut Context<Self>| {
                let on = self.borrows == borrows;
                let kind = if on { Kind::Secondary } else { Kind::Quiet };
                dialog::button(id, tr(cx, label), kind, true)
                    .role(Role::RadioButton)
                    .aria_selected(on)
                    .on_click(cx.listener(move |this, _, _, cx| this.borrow(borrows, cx)))
            };
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .gap(px(4.))
                    .child(way("usage-price-own", text::prices_own, false, cx))
                    .child(way("usage-price-same", text::prices_same, true, cx)),
            )
            .child(if self.borrows {
                self.same_as(cx)
            } else {
                self.rates(cx)
            })
    }
}

impl Render for PriceDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let saving = matches!(self.status, Status::Saving);
        let ready = !saving && self.typed(cx).is_some();
        let priced = self.choices.price(&self.model).is_some();
        let title = tr(cx, text::prices_title);
        let note = match &self.status {
            Status::Failed(error) => {
                Some(dialog::notice(Tone::Error, error.clone(), None).into_any_element())
            }
            Status::Saved => Some(dialog::hint(tr(cx, text::prices_saved)).into_any_element()),
            _ if self.several => {
                Some(dialog::hint(tr(cx, text::prices_computers)).into_any_element())
            }
            _ => None,
        };
        let save = tr(
            cx,
            if saving {
                text::prices_saving
            } else {
                common::save
            },
        );
        let card = dialog::card("usage-prices", title.clone())
            .w(px(440.))
            .track_focus(&self.focus)
            .tab_group()
            .tab_stop(false)
            .max_h(viewport.height - px(32.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => cx.emit(PriceEvent::Close),
                    "tab" => {
                        if event.keystroke.modifiers.shift {
                            window.focus_prev(cx);
                        } else {
                            window.focus_next(cx);
                        }
                        if !this.focus.contains_focused(window, cx) {
                            this.focus_first(cx);
                        }
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(dialog::header(
                None,
                title,
                tr(cx, text::prices_detail),
                Some(
                    dialog::close("usage-prices-close")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(PriceEvent::Close))),
                ),
            ))
            .child(
                dialog::body()
                    .child(self.models(cx))
                    .child(self.form(cx))
                    .children(note),
            )
            .child(dialog::footer(
                priced.then(|| {
                    dialog::link("usage-price-remove", tr(cx, text::prices_remove))
                        .on_click(cx.listener(|this, _, _, cx| this.send(None, cx)))
                        .into_any_element()
                }),
                vec![
                    dialog::button("usage-price-save", save, Kind::Primary, ready)
                        .on_click(cx.listener(|this, _, _, cx| this.save(cx)))
                        .into_any_element(),
                ],
            ));
        dialog::modal_dismissable(
            "usage-prices-backdrop",
            viewport,
            card,
            cx.listener(|_, _, _, cx| {
                cx.emit(PriceEvent::Close);
                cx.stop_propagation();
            }),
        )
    }
}

fn field(input: &Entity<TextInput>, cx: &App) -> Div {
    let focus = input.read(cx).focus_handle(cx);
    dialog::field(input.clone())
        .cursor_text()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            window.focus(&focus, cx)
        })
}

fn in_words(price: Option<&CustomPrice>, cx: &App) -> String {
    match price {
        None => tr(cx, text::prices_none),
        Some(CustomPrice::Rates(prices)) => tr(cx, |l| {
            text::prices_rates(l, prices.input.to_string(), prices.output.to_string())
        }),
        Some(CustomPrice::SameAs { model }) => tr(cx, |l| text::prices_same_as(l, model.clone())),
    }
}

impl UsageDashboard {
    /// The way to the prices, beside the cost they change. Engines that cannot
    /// keep any do not offer it.
    pub(super) fn prices_link(
        &mut self,
        report: &Overview,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let choices = Choices::of(report);
        if report.custom_prices.is_none() || choices.models.is_empty() {
            return None;
        }
        let label = if choices.models.iter().any(|(_, price)| price.is_none()) {
            tr(cx, text::prices_set)
        } else {
            tr(cx, text::prices_edit)
        };
        let link = self
            .text_button("usage-prices-open", &label, false, Action::Prices, cx)
            .h(px(16.))
            .px(px(4.))
            .text_color(look::text())
            .underline();
        Some(link.into_any_element())
    }
    pub(super) fn open_prices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(report) = &self.report else {
            return;
        };
        let choices = Choices::of(report);
        let several = self.online_computers().len() > 1;
        let dialog = cx.new(|cx| PriceDialog::new(choices, several, window, cx));
        cx.subscribe_in(&dialog, window, |this, _, event, window, cx| match event {
            PriceEvent::Save(change) => this.save_price(change, cx),
            PriceEvent::Close => {
                this.prices = None;
                let link = this.focus.get("usage-prices-open");
                window.focus(link.unwrap_or(&this.root_focus), cx);
                cx.notify();
            }
        })
        .detach();
        self.prices = Some(dialog);
    }
    pub(super) fn refresh_choices(&mut self, cx: &mut Context<Self>) {
        if let (Some(dialog), Some(report)) = (&self.prices, &self.report) {
            let choices = Choices::of(report);
            dialog.update(cx, |dialog, cx| dialog.refresh(choices, cx));
        }
    }
    fn online_computers(&self) -> Vec<String> {
        let computers = self.properties.computers.iter();
        computers
            .filter(|computer| computer.online)
            .map(|computer| computer.id.clone())
            .collect()
    }
    /// A model costs the same on every computer, so all of them are told, also
    /// those the report leaves out.
    fn save_price(&mut self, change: &SetPrice, cx: &mut Context<Self>) {
        self.price_errors.clear();
        for computer in self.online_computers() {
            let change = serde_json::to_value(change).unwrap_or_default();
            self.request(Call::Price, Some(&computer), SET_PRICE, change, cx);
        }
        if !self.pending(Call::Price) {
            self.price_saved(cx);
        }
    }
    pub(super) fn receive_price(
        &mut self,
        computer: String,
        result: Result<Value, String>,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = result {
            let mut computers = self.properties.computers.iter();
            let label = computers
                .find(|known| known.id == computer)
                .map(|known| known.label.clone())
                .unwrap_or_default();
            self.price_errors.push(if error.contains("unknown method") {
                tr(cx, |l| text::prices_outdated(l, label))
            } else if self.properties.computers.len() > 1 {
                format!("{label}: {error}")
            } else {
                error
            });
        }
        if !self.pending(Call::Price) {
            self.price_saved(cx);
        }
    }
    /// Every report so far was estimated with the old price.
    fn price_saved(&mut self, cx: &mut Context<Self>) {
        let errors = std::mem::take(&mut self.price_errors);
        let failure = (!errors.is_empty()).then(|| errors.join("\n"));
        if let Some(dialog) = &self.prices {
            dialog.update(cx, |dialog, cx| dialog.saved(failure, cx));
        }
        self.report_cache.clear();
        self.refresh(false, cx);
    }
}
