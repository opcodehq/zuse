//! Settings → Workspace → Budgets: the month's budget, each member's part of
//! it, and what happens when one is used up. Only people who may change
//! budgets see it; everyone sees their own on the Usage page.
use super::style::{avatar, list_row, section, small_primary, text_button};
use super::*;
use crate::budgets as copy;
use crate::cloud_settings::kit;
use crate::onboarding::look;
use zuse_protocol::budget::*;

const TIP: &str = "Counts cloud computers, models and what agents use on members' own computers, estimated at published prices. Use on a subscription counts at the same prices. Budgets reset on the first of each month.";
const LOCAL_TIP: &str = "Counts what agents use on this computer, estimated at published prices. Use on a subscription counts at the same prices. The budget resets on the first of each month.";
const INVALID: &str = "Enter an amount in dollars, or leave it blank for no budget.";

struct Editing {
    member: String,
    at_limit: AtLimit,
}

pub(super) struct BudgetCard {
    status: Option<BudgetStatus>,
    /// Active members and their names, from the team's roster.
    pub(super) members: Vec<(String, String)>,
    sequence: u64,
    request: Option<(u64, bool)>,
    error: Option<String>,
    amount: Entity<TextInput>,
    at_limit: AtLimit,
    editing: Option<Editing>,
    member_amount: Entity<TextInput>,
    menu: Option<String>,
}
impl EventEmitter<Request> for BudgetCard {}

fn amount_text(micros: Option<i64>) -> String {
    micros.map_or_else(String::new, |micros| {
        copy::amount(micros).trim_start_matches('$').to_owned()
    })
}

impl BudgetCard {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut input = || {
            let input = cx.new(|cx| TextInput::new("No budget", window, cx));
            cx.observe(&input, |_, _, cx| cx.notify()).detach();
            input
        };
        let (amount, member_amount) = (input(), input());
        Self {
            status: None,
            members: vec![],
            sequence: 0,
            request: None,
            error: None,
            amount,
            at_limit: AtLimit::Notify,
            editing: None,
            member_amount,
            menu: None,
        }
    }
    /// Another account or workspace: nothing here is theirs.
    pub(super) fn clear(&mut self, cx: &mut Context<Self>) {
        self.status = None;
        self.request = None;
        self.error = None;
        self.reset(cx);
    }
    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.call(methods::BUDGETS, json!({}), false, cx);
    }
    fn call(&mut self, method: &'static str, params: Value, save: bool, cx: &mut Context<Self>) {
        // A save replaces a read in flight; nothing replaces a save.
        if self.request.is_some_and(|(_, saving)| saving || !save) {
            return;
        }
        self.sequence += 1;
        self.request = Some((self.sequence, save));
        cx.emit(Request {
            id: self.sequence,
            method,
            params,
        });
        cx.notify();
    }
    pub(super) fn receive(
        &mut self,
        id: u64,
        result: Result<Value, String>,
        cx: &mut Context<Self>,
    ) {
        let Some((_, saving)) = self.request.filter(|(expected, _)| *expected == id) else {
            return;
        };
        self.request = None;
        match result
            .and_then(|v| serde_json::from_value::<BudgetStatus>(v).map_err(|e| e.to_string()))
        {
            Ok(status) => {
                // Spend moves all the time; only a changed budget starts the
                // form over.
                let changed = saving
                    || self.status.as_ref().is_none_or(|old| {
                        (
                            old.revision,
                            old.workspace.limit_micros,
                            old.workspace.at_limit,
                        ) != (
                            status.revision,
                            status.workspace.limit_micros,
                            status.workspace.at_limit,
                        )
                    });
                self.status = Some(status);
                if changed {
                    self.reset(cx);
                }
            }
            Err(error) if saving => {
                self.refresh(cx);
                self.error = Some(error);
            }
            // An older computer has no budgets; the section stays away.
            Err(_) => {}
        }
        cx.notify();
    }
    fn reset(&mut self, cx: &mut Context<Self>) {
        let saved = self.status.as_ref().map(|s| &s.workspace);
        let text = amount_text(saved.and_then(|row| row.limit_micros));
        self.at_limit = saved.map(|row| row.at_limit).unwrap_or_default();
        self.amount
            .update(cx, |input, cx| input.set_value(text, cx));
        self.editing = None;
        self.error = None;
        self.menu = None;
        cx.notify();
    }
    fn typed(&self, cx: &App) -> Result<Option<i64>, ()> {
        parse_dollars(&self.amount.read(cx).value(cx))
    }
    fn dirty(&self, cx: &App) -> bool {
        let Some(saved) = self.status.as_ref().map(|s| &s.workspace) else {
            return false;
        };
        let typed = self.typed(cx);
        self.editing.is_some()
            || typed != Ok(saved.limit_micros)
            || (typed != Ok(None) && self.at_limit != saved.at_limit)
    }
    fn edit(&mut self, id: String, cx: &mut Context<Self>) {
        let row = self.row(&id);
        let text = amount_text(row.limit_micros);
        self.editing = Some(Editing {
            member: id,
            at_limit: match row.limit_micros {
                Some(_) => row.at_limit,
                None => AtLimit::Pause,
            },
        });
        self.menu = None;
        self.member_amount.update(cx, |input, cx| {
            input.set_value(text, cx);
            input.focus(cx);
        });
        cx.notify();
    }
    fn row(&self, id: &str) -> BudgetRow {
        self.status
            .iter()
            .flat_map(|status| &status.members)
            .find(|row| row.id.as_deref() == Some(id))
            .cloned()
            .unwrap_or_else(|| BudgetRow::new(BudgetScope::Member, Some(id.into()), 0, None))
    }
    /// Saves the form, or only a member's new budget.
    fn save(&mut self, removed: Option<&str>, cx: &mut Context<Self>) {
        let Some(status) = &self.status else { return };
        let workspace = if removed.is_some() {
            Ok(status.workspace.limit_micros.map(|limit_micros| Budget {
                limit_micros,
                at_limit: status.workspace.at_limit,
            }))
        } else {
            self.typed(cx).map(|typed| {
                typed.map(|limit_micros| Budget {
                    limit_micros,
                    at_limit: self.at_limit,
                })
            })
        };
        let own = match self.editing.as_ref().filter(|_| removed.is_none()) {
            Some(editing) => parse_dollars(&self.member_amount.read(cx).value(cx))
                .map(|typed| Some((editing.member.clone(), typed, editing.at_limit))),
            None => Ok(removed.map(|id| (id.to_owned(), None, AtLimit::Notify))),
        };
        let (Ok(workspace), Ok(own)) = (workspace, own) else {
            self.error = Some(INVALID.into());
            cx.notify();
            return;
        };
        let changed = own.as_ref().map(|(id, _, _)| id.as_str());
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
        if let Some((membership_id, Some(limit_micros), at_limit)) = own {
            members.push(MemberBudget {
                membership_id,
                limit_micros,
                at_limit,
            });
        }
        let update = BudgetsUpdate {
            expected_revision: status.revision,
            workspace,
            members,
        };
        self.error = None;
        self.menu = None;
        self.call(methods::BUDGETS_UPDATE, json!(update), true, cx);
    }
    /// Said while typing a member budget the workspace can't cover.
    fn over_workspace(&self, cx: &App) -> Option<String> {
        let own = parse_dollars(&self.member_amount.read(cx).value(cx)).ok()??;
        let above = self.typed(cx).ok()??;
        (self.at_limit == AtLimit::Pause && own > above).then(|| {
            format!(
                "The workspace budget is {}, so work stops there first.",
                copy::amount(above)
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
    fn member_menu(&self, id: &str, name: &str, limited: bool, cx: &mut Context<Self>) -> Div {
        let open = self.menu.as_deref() == Some(id);
        let toggled = id.to_owned();
        let trigger = div().relative().child(
            kit::icon_button(
                SharedString::from(format!("budget-menu-{id}")),
                "more-horizontal",
                format!("Budget options for {name}"),
                false,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.menu = (!open).then(|| toggled.clone());
                cx.notify();
            })),
        );
        if !open {
            return trigger;
        }
        let set = id.to_owned();
        let removed = id.to_owned();
        let menu = kit::menu_surface()
            .id(SharedString::from(format!("budget-menu-list-{id}")))
            .role(Role::Menu)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }))
            .child(
                kit::menu_item("budget-set", "pen", "Set budget…", false)
                    .on_click(cx.listener(move |this, _, _, cx| this.edit(set.clone(), cx))),
            )
            .when(limited, |menu| {
                menu.child(
                    kit::menu_item("budget-remove", "close", "Remove budget", false)
                        .on_click(cx.listener(move |this, _, _, cx| this.save(Some(&removed), cx))),
                )
            });
        trigger.child(
            div().absolute().right(px(0.)).top(relative(1.)).child(
                deferred(
                    anchored()
                        .anchor(Anchor::TopRight)
                        .offset(point(px(0.), px(4.)))
                        .snap_to_window_with_margin(px(8.))
                        .child(menu),
                )
                .priority(2),
            ),
        )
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
        .child(unit("/ month"))
}

/// "$61.40 / $70" over its meter, or only what was spent without a budget.
fn meter(row: &BudgetRow) -> Div {
    let spent = dollars(row.spent_micros);
    let figure = match row.limit_micros {
        Some(limit) => format!("{spent} / {}", copy::amount(limit)),
        None => spent,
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
                .child(figure),
        )
        .when_some(row.limit_micros, |v, limit| {
            let fraction = match limit {
                0 => 1.,
                limit => (row.spent_micros as f32 / limit as f32).clamp(0., 1.),
            };
            let tone = if row.reached() {
                s::destructive_text()
            } else {
                kit::accent()
            };
            v.child(div().w_full().child(kit::meter_colored(fraction, 4., tone)))
        })
}

impl Render for BudgetCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(status) = self.status.clone().filter(|status| status.can_edit) else {
            return div().into_any_element();
        };
        let saving = self.request.is_some_and(|(_, saving)| saving);
        let title = if status.local {
            "Monthly budget"
        } else {
            "Workspace budget"
        };
        let mut rows = vec![
            list_row(
                true,
                None,
                title,
                match status.workspace.limit_micros {
                    Some(_) => {
                        format!("{} used this month", dollars(status.workspace.spent_micros))
                    }
                    None => "Off. Leave it blank to work without one.".into(),
                },
                Some(amount_field(&self.amount).into_any_element()),
            )
            .into_any_element(),
        ];
        if self.typed(cx) != Ok(None) {
            rows.push(
                list_row(
                    false,
                    None,
                    "When it's used up",
                    match self.at_limit {
                        AtLimit::Pause => "Running turns finish. New messages wait until it's raised or the month ends.",
                        AtLimit::Notify => "Everyone keeps working. A notice at 80% and at 100%.",
                    },
                    Some(
                        self.at_limit_choice(
                            "budget-at-limit",
                            self.at_limit,
                            |this, value| this.at_limit = value,
                            cx,
                        )
                        .into_any_element(),
                    ),
                )
                .into_any_element(),
            );
        }
        let members = if status.local {
            vec![]
        } else {
            self.members.clone()
        };
        for (id, name) in members {
            let row = self.row(&id);
            let editing = self
                .editing
                .as_ref()
                .filter(|editing| editing.member == id)
                .map(|editing| editing.at_limit);
            let mut detail = copy::detail(&row, &status);
            let trailing = match editing {
                Some(at_limit) => {
                    if let Some(note) = self.over_workspace(cx) {
                        detail = note;
                    }
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(self.at_limit_choice(
                            "budget-member-at-limit",
                            at_limit,
                            |this, value| {
                                if let Some(editing) = &mut this.editing {
                                    editing.at_limit = value;
                                }
                            },
                            cx,
                        ))
                        .child(amount_field(&self.member_amount))
                }
                None => div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(meter(&row))
                    .child(self.member_menu(&id, &name, row.limit_micros.is_some(), cx)),
            };
            rows.push(
                list_row(
                    false,
                    Some(avatar(&id, &name, 32.).into_any_element()),
                    name,
                    detail,
                    Some(trailing.into_any_element()),
                )
                .into_any_element(),
            );
        }
        let mut body = div().flex().flex_col().gap(px(10.)).child(look::card(rows));
        if let Some(error) = &self.error {
            body = body.child(look::error(error.clone()));
        }
        if self.dirty(cx) {
            body = body.child(
                div()
                    .flex()
                    .justify_end()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        text_button("budget-reset", "Reset")
                            .on_click(cx.listener(|this, _, _, cx| this.reset(cx))),
                    )
                    .child(
                        small_primary(
                            "budget-save",
                            if saving { "Saving…" } else { "Save" },
                            !saving,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.save(None, cx))),
                    ),
            );
        }
        let tip = if status.local { LOCAL_TIP } else { TIP };
        section(
            "Budgets",
            Some(kit::info_tip("Budgets", tip).into_any_element()),
            body,
        )
        .into_any_element()
    }
}
