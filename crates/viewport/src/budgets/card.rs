//! The form behind the monthly budget and members' parts of it. Settings →
//! General shows this computer's; Billing shows a shared workspace's, with
//! each member's on their Member limits row. The host saves what it emits.
use super::{amount, detail};
use crate::cloud_settings::kit;
use crate::input::TextInput;
use crate::onboarding::look;
use crate::settings_style as s;
use gpui::{prelude::*, *};
use zuse_protocol::budget::*;

const INVALID: &str = "Enter an amount in dollars, or leave it blank for no budget.";

struct Editing {
    member: String,
    at_limit: AtLimit,
}

/// Budgets to save; the host answers with [`BudgetCard::saved`].
pub struct Save(pub BudgetsUpdate);

/// One row of the workspace's or computer's own budget.
pub struct Line {
    pub title: &'static str,
    pub description: SharedString,
    pub control: AnyElement,
}

pub struct BudgetCard {
    status: Option<BudgetStatus>,
    saving: bool,
    error: Option<String>,
    amount: Entity<TextInput>,
    at_limit: AtLimit,
    editing: Option<Editing>,
    member_amount: Entity<TextInput>,
}
impl EventEmitter<Save> for BudgetCard {}

fn amount_text(micros: Option<i64>) -> String {
    micros.map_or_else(String::new, |micros| {
        amount(micros).trim_start_matches('$').to_owned()
    })
}

impl BudgetCard {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut input = || {
            let input = cx.new(|cx| TextInput::new("No budget", window, cx));
            cx.observe(&input, |_, _, cx| cx.notify()).detach();
            input
        };
        let (amount, member_amount) = (input(), input());
        Self {
            status: None,
            saving: false,
            error: None,
            amount,
            at_limit: AtLimit::Notify,
            editing: None,
            member_amount,
        }
    }
    /// The latest spend. It moves all the time; only a changed budget starts
    /// the form over.
    pub fn set_status(&mut self, status: Option<BudgetStatus>, cx: &mut Context<Self>) {
        if self.status == status {
            return;
        }
        let saved = |status: &Option<BudgetStatus>| {
            status.as_ref().map(|status| {
                (
                    status.local,
                    status.membership_id.clone(),
                    status.workspace.limit_micros,
                    status.workspace.at_limit,
                )
            })
        };
        let changed = saved(&self.status) != saved(&status);
        self.status = status;
        if changed {
            self.reset(cx);
        }
        cx.notify();
    }
    pub fn saved(&mut self, result: Result<BudgetStatus, String>, cx: &mut Context<Self>) {
        self.saving = false;
        match result {
            Ok(status) => {
                self.status = Some(status);
                self.reset(cx);
            }
            Err(error) => self.error = Some(error),
        }
        cx.notify();
    }
    /// The budgets, for someone who may change them.
    pub fn editable(&self) -> Option<&BudgetStatus> {
        self.status.as_ref().filter(|status| status.can_edit)
    }
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    pub fn saving(&self) -> bool {
        self.saving
    }
    pub fn reset(&mut self, cx: &mut Context<Self>) {
        let saved = self.status.as_ref().map(|status| &status.workspace);
        let text = amount_text(saved.and_then(|row| row.limit_micros));
        self.at_limit = saved.map(|row| row.at_limit).unwrap_or_default();
        self.amount
            .update(cx, |input, cx| input.set_value(text, cx));
        self.editing = None;
        self.error = None;
        cx.notify();
    }
    fn typed(&self, cx: &App) -> Result<Option<i64>, ()> {
        parse_dollars(&self.amount.read(cx).value(cx))
    }
    /// Something was typed, chosen or opened that isn't saved.
    pub fn dirty(&self, cx: &App) -> bool {
        let Some(saved) = self.status.as_ref().map(|status| &status.workspace) else {
            return false;
        };
        let typed = self.typed(cx);
        self.editing.is_some()
            || typed != Ok(saved.limit_micros)
            || (typed != Ok(None) && self.at_limit != saved.at_limit)
    }
    /// Saves the form, with the member's budget being edited.
    pub fn save(&mut self, cx: &mut Context<Self>) {
        let budget = |typed: Option<i64>, at_limit| {
            typed.map(|limit_micros| Budget {
                limit_micros,
                at_limit,
            })
        };
        let workspace = self.typed(cx).map(|typed| budget(typed, self.at_limit));
        let member = match &self.editing {
            Some(edit) => parse_dollars(&self.member_amount.read(cx).value(cx))
                .map(|typed| Some((edit.member.clone(), budget(typed, edit.at_limit)))),
            None => Ok(None),
        };
        match (workspace, member) {
            (Ok(workspace), Ok(member)) => self.send(workspace, member, cx),
            _ => {
                self.error = Some(INVALID.into());
                cx.notify();
            }
        }
    }
    fn send(
        &mut self,
        workspace: Option<Budget>,
        member: Option<(String, Option<Budget>)>,
        cx: &mut Context<Self>,
    ) {
        let Some(status) = self.editable().filter(|_| !self.saving) else {
            return;
        };
        let changed = member.as_ref().map(|(id, _)| id.as_str());
        let mut members: Vec<MemberBudget> = status
            .members
            .iter()
            .filter(|row| row.id.as_deref() != changed)
            .filter_map(|row| {
                Some(MemberBudget {
                    membership_id: row.id.clone()?,
                    limit_micros: row.limit_micros?,
                    at_limit: row.at_limit,
                })
            })
            .collect();
        if let Some((membership_id, Some(budget))) = member {
            members.push(MemberBudget {
                membership_id,
                limit_micros: budget.limit_micros,
                at_limit: budget.at_limit,
            });
        }
        let update = BudgetsUpdate {
            expected_revision: status.revision,
            workspace,
            members,
        };
        self.saving = true;
        self.error = None;
        cx.emit(Save(update));
        cx.notify();
    }

    /// The amount and, once there is one, what happens when it is used up.
    pub fn lines(&self, cx: &mut Context<Self>) -> Vec<Line> {
        let Some(status) = self.editable() else {
            return vec![];
        };
        let mut lines = vec![Line {
            title: "Budget",
            description: match status.workspace.limit_micros {
                Some(_) => {
                    format!("{} used this month", dollars(status.workspace.spent_micros)).into()
                }
                None => "Blank for no budget.".into(),
            },
            control: amount_field(&self.amount).into_any_element(),
        }];
        if self.typed(cx) != Ok(None) {
            lines.push(Line {
                title: "When it's used up",
                description: match self.at_limit {
                    AtLimit::Pause => {
                        "Running turns finish. No new work until it's raised or the month ends."
                    }
                    AtLimit::Notify => "Work continues. You get a notice at 80% and 100%.",
                }
                .into(),
                control: self
                    .at_limit_choice(
                        "budget-at-limit",
                        self.at_limit,
                        |this, value| this.at_limit = value,
                        cx,
                    )
                    .into_any_element(),
            });
        }
        lines
    }

    fn member(&self, id: &str) -> Option<&BudgetRow> {
        self.editable()?
            .members
            .iter()
            .find(|row| row.id.as_deref() == Some(id) && row.limit_micros.is_some())
    }
    pub(crate) fn has_budget(&self, id: &str) -> bool {
        self.member(id).is_some()
    }
    /// What a member's row says about their budget.
    pub(crate) fn member_detail(&self, id: &str, cx: &App) -> Option<String> {
        if self.editing.as_ref().is_some_and(|edit| edit.member == id) {
            return self.over_workspace(cx);
        }
        Some(detail(
            &zuse_i18n::Localizer::default(),
            self.member(id)?,
            self.status.as_ref()?,
        ))
    }
    /// The meter on a member's row, or the fields while their budget is edited.
    pub(crate) fn member_control(&self, id: &str, cx: &mut Context<Self>) -> Option<Div> {
        let Some(editing) = self.editing.as_ref().filter(|edit| edit.member == id) else {
            return self.member(id).map(meter);
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(self.at_limit_choice(
                    "budget-member-at-limit",
                    editing.at_limit,
                    |this, value| {
                        if let Some(editing) = &mut this.editing {
                            editing.at_limit = value;
                        }
                    },
                    cx,
                ))
                .child(amount_field(&self.member_amount)),
        )
    }
    pub(crate) fn edits(&self, id: &str) -> bool {
        self.editing.as_ref().is_some_and(|edit| edit.member == id)
    }
    pub(crate) fn edit_member(&mut self, id: String, cx: &mut Context<Self>) {
        let saved = self
            .member(&id)
            .map(|row| (row.limit_micros, row.at_limit))
            .unwrap_or((None, AtLimit::Pause));
        self.editing = Some(Editing {
            member: id,
            at_limit: saved.1,
        });
        self.error = None;
        self.member_amount.update(cx, |input, cx| {
            input.set_value(amount_text(saved.0), cx);
            input.focus(cx);
        });
        cx.notify();
    }
    pub(crate) fn remove_member(&mut self, id: String, cx: &mut Context<Self>) {
        self.send(self.saved_workspace(), Some((id, None)), cx);
    }
    fn saved_workspace(&self) -> Option<Budget> {
        let row = &self.status.as_ref()?.workspace;
        Some(Budget {
            limit_micros: row.limit_micros?,
            at_limit: row.at_limit,
        })
    }
    /// Said while typing a member budget the workspace can't cover.
    fn over_workspace(&self, cx: &App) -> Option<String> {
        let own = parse_dollars(&self.member_amount.read(cx).value(cx)).ok()??;
        let above = self.typed(cx).ok()??;
        (self.at_limit == AtLimit::Pause && own > above).then(|| {
            format!(
                "The workspace budget is {}, so work stops there first.",
                amount(above)
            )
        })
    }

    fn at_limit_choice(
        &self,
        id: &'static str,
        current: AtLimit,
        choose: impl Fn(&mut Self, AtLimit) + Copy + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut choices = div()
            .id(id)
            .role(Role::RadioGroup)
            .aria_label("When it's used up")
            .flex_none()
            .flex()
            .items_center()
            .p(px(2.))
            .rounded(px(8.))
            .border_1()
            .border_color(look::hairline())
            .bg(s::frame_bg());
        for (value, label) in [
            (AtLimit::Notify, "Notify only"),
            (AtLimit::Pause, "Pause new work"),
        ] {
            let selected = value == current;
            choices = choices.child(
                s::choice(SharedString::from(format!("{id}-{label}")), label, selected)
                    .flex()
                    .items_center()
                    .when(selected, |v| v.bg(s::card_bg()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        choose(this, value);
                        cx.notify();
                    })),
            );
        }
        choices
    }
}

fn amount_field(input: &Entity<TextInput>) -> Div {
    let unit = |text: &'static str| {
        div()
            .flex_none()
            .text_size(px(11.))
            .text_color(look::muted())
            .child(text)
    };
    div()
        .w(px(150.))
        .h(px(28.))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .px(px(9.))
        .rounded(px(7.))
        .border_1()
        .border_color(look::hairline())
        .bg(s::card_bg())
        .child(unit("$"))
        .child(div().flex_1().min_w_0().child(input.clone()))
        .child(unit("/ mo"))
}

/// "$61.40 / $70" over its meter.
fn meter(row: &BudgetRow) -> Div {
    let limit = row.limit_micros.unwrap_or_default();
    let fraction = match limit {
        0 => 1.,
        limit => (row.spent_micros as f32 / limit as f32).clamp(0., 1.),
    };
    let tone = if row.reached() {
        s::destructive_text()
    } else {
        kit::accent()
    };
    div()
        .w(px(150.))
        .flex_none()
        .flex()
        .flex_col()
        .items_end()
        .gap(px(4.))
        .child(
            div()
                .text_size(px(12.))
                .line_height(px(16.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(look::text())
                .child(format!("{} / {}", dollars(row.spent_micros), amount(limit))),
        )
        .child(div().w_full().child(kit::meter_colored(fraction, 4., tone)))
}

const TIP: &str = "Counts cloud computers, models and what agents use on members' own computers, estimated at published prices. Resets on the first of each month.";

/// Billing → Workspace budget. Only people who may change budgets see it.
pub(crate) fn section<T: 'static>(card: &Entity<BudgetCard>, cx: &mut Context<T>) -> Option<Div> {
    let (lines, error) = card.update(cx, |card, cx| (card.lines(cx), card.error.clone()));
    if lines.is_empty() {
        return None;
    }
    let mut body = div().flex().flex_col();
    for (index, line) in lines.into_iter().enumerate() {
        body = body.child(kit::row_item(
            index == 0,
            None,
            if index == 0 {
                "Monthly budget"
            } else {
                line.title
            },
            line.description,
            Some(line.control),
        ));
    }
    let mut section = kit::section("Workspace budget", TIP, None, body);
    if let Some(error) = error {
        section = section.child(look::error(error));
    }
    Some(section)
}
