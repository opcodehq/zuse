//! How budgets read. The engine and the cloud own the arithmetic
//! (`zuse_protocol::budget`).
pub mod card;
use chrono::Datelike as _;
use zuse_i18n::{Localizer, messages::usage as msg};
use zuse_protocol::budget::*;

/// "January 1".
pub fn reset_day(status: &BudgetStatus) -> String {
    chrono::DateTime::from_timestamp_millis(status.resets_at)
        .map(|at| at.format("%B %-d").to_string())
        .unwrap_or_else(|| "next month".into())
}
/// One line under a name: what happens at the limit, or why it is lower than
/// it says. Usage is translated; settings pass the English default.
pub fn detail(l: &Localizer, row: &BudgetRow, status: &BudgetStatus) -> String {
    if row.limit_micros.is_none() {
        msg::usage_dashboard_budgets_none(l)
    } else if row.paused() {
        match row.scope {
            BudgetScope::Intern => msg::usage_dashboard_budgets_paused_day(l),
            _ => msg::usage_dashboard_budgets_paused(l, reset_date(l, status)),
        }
    } else if let Some(capped) = row.capped_micros {
        msg::usage_dashboard_budgets_left(l, dollars((capped - row.spent_micros).max(0)))
    } else if row.reached() {
        msg::usage_dashboard_budgets_over(l)
    } else if row.at_limit == AtLimit::Pause {
        msg::usage_dashboard_budgets_pauses(l)
    } else {
        msg::usage_dashboard_budgets_notifies(l)
    }
}
/// The day budgets start over, as the language writes dates.
pub fn reset_date(l: &Localizer, status: &BudgetStatus) -> String {
    chrono::DateTime::from_timestamp_millis(status.resets_at)
        .and_then(|at| l.date(at.year(), at.month() as u8, at.day() as u8))
        .unwrap_or_else(|| reset_day(status))
}
/// "$61.40 of $70", with "today" for an Intern's day.
pub fn figure(l: &Localizer, row: &BudgetRow) -> String {
    let spent = dollars(row.spent_micros);
    match row.limit_micros.map(amount) {
        None => spent,
        Some(limit) if row.scope == BudgetScope::Intern => {
            msg::usage_dashboard_budgets_used_today(l, limit, spent)
        }
        Some(limit) => msg::usage_dashboard_budgets_used(l, limit, spent),
    }
}
/// The composer's one notice: its title and what it means. A computer keeps
/// new messages in the queue; the cloud refuses them.
pub fn notice_copy(status: &BudgetStatus, cloud: bool) -> Option<(String, String)> {
    let notice = status.notice.as_ref()?;
    let name = match notice.scope {
        BudgetScope::Workspace if status.local => "Monthly budget",
        BudgetScope::Workspace => "Workspace budget",
        BudgetScope::Member => "Your budget",
        BudgetScope::Intern => "Daily limit",
    };
    let used = format!(
        "{} of {}",
        dollars(notice.spent_micros),
        amount(notice.limit_micros)
    );
    if !notice.reached {
        let percent =
            i128::from(notice.spent_micros) * 100 / i128::from(notice.limit_micros.max(1));
        return Some((
            format!("{name} is {}% used", percent.min(99)),
            format!("{used} this month."),
        ));
    }
    let title = format!("{name} reached");
    if !notice.paused {
        return Some((title, format!("{used} this month. Work continues.")));
    }
    let held = if cloud {
        "No new messages"
    } else {
        "New messages wait"
    };
    let raise = if status.can_edit {
        ""
    } else {
        " or an admin raises it"
    };
    Some((
        title,
        format!("{used}. {held} until {}{raise}.", reset_day(status)),
    ))
}
/// What Usage lists: the workspace, the caller, the rest by spend, then
/// Interns. Nothing without a budget.
pub fn usage_rows<'a>(
    l: &Localizer,
    status: &'a BudgetStatus,
    intern: impl Fn(&str) -> Option<String>,
) -> Vec<(String, &'a BudgetRow)> {
    let mut rows = vec![];
    if status.any() {
        if status.workspace.limit_micros.is_some() {
            let name = if status.local {
                msg::usage_dashboard_budgets_this_computer(l)
            } else {
                msg::usage_dashboard_budgets_workspace(l)
            };
            rows.push((name, &status.workspace));
        }
        let mine = |row: &BudgetRow| row.id.is_some() && row.id == status.membership_id;
        let mut members: Vec<_> = status
            .members
            .iter()
            .filter(|row| {
                row.limit_micros.is_some()
                    || (mine(row) && !status.can_edit)
                    || (status.can_edit && row.spent_micros > 0)
            })
            .collect();
        members.sort_by_key(|row| (!mine(row), std::cmp::Reverse(row.spent_micros)));
        rows.extend(members.into_iter().map(|row| {
            let name = if mine(row) {
                msg::usage_dashboard_budgets_you(l)
            } else {
                row.name.clone().unwrap_or_else(|| "Member".into())
            };
            (name, row)
        }));
    }
    rows.extend(
        status
            .interns
            .iter()
            .filter_map(|row| Some((intern(row.id.as_deref()?)?, row))),
    );
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(limit: i64, spent: i64, at_limit: AtLimit) -> BudgetStatus {
        let mut status = BudgetStatus::empty(
            chrono::DateTime::from_timestamp_millis(1_797_000_000_000).unwrap(),
        );
        status.workspace = BudgetRow::new(
            BudgetScope::Workspace,
            None,
            spent,
            Some(Budget {
                limit_micros: limit,
                at_limit,
            }),
        );
        status.settle(&[]);
        status
    }

    #[std::prelude::v1::test]
    fn a_notice_says_what_happens_next() {
        let warned = status(20_000_000, 16_500_000, AtLimit::Pause);
        assert_eq!(
            notice_copy(&warned, false),
            Some((
                "Monthly budget is 82% used".into(),
                "$16.50 of $20 this month.".into()
            ))
        );
        let mut paused = status(20_000_000, 20_700_000, AtLimit::Pause);
        let (title, text) = notice_copy(&paused, false).unwrap();
        assert_eq!(title, "Monthly budget reached");
        assert!(
            text.starts_with("$20.70 of $20. New messages wait until "),
            "{text}"
        );
        paused.can_edit = false;
        let (_, text) = notice_copy(&paused, true).unwrap();
        assert!(text.ends_with(" or an admin raises it."), "{text}");
        let told = status(20_000_000, 20_700_000, AtLimit::Notify);
        assert!(
            notice_copy(&told, false)
                .unwrap()
                .1
                .ends_with("Work continues.")
        );
    }

    #[std::prelude::v1::test]
    fn usage_lists_nothing_until_a_budget_exists() {
        let l = Localizer::default();
        let plain = |text: String| text.replace(['\u{2068}', '\u{2069}'], "");
        let now = chrono::DateTime::from_timestamp_millis(1_797_000_000_000).unwrap();
        assert!(usage_rows(&l, &BudgetStatus::empty(now), |_| None).is_empty());
        let set = status(20_000_000, 0, AtLimit::Notify);
        assert_eq!(usage_rows(&l, &set, |_| None)[0].0, "This computer");
        assert_eq!(plain(figure(&l, &set.workspace)), "$0.00 of $20");
        let mut capped = BudgetRow::new(
            BudgetScope::Member,
            Some("om".into()),
            5_000_000,
            Some(Budget {
                limit_micros: 50_000_000,
                at_limit: AtLimit::Pause,
            }),
        );
        capped.capped_micros = Some(20_000_000);
        assert_eq!(
            plain(detail(&l, &capped, &set)),
            "Workspace budget leaves $15.00"
        );
    }
}
