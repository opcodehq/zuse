//! How budgets read. The engine and the cloud own the arithmetic
//! (`zuse_protocol::budget`).
use zuse_protocol::budget::*;

/// A chosen amount, without cents nobody typed: "$200", "$2.50".
pub fn amount(micros: i64) -> String {
    let text = dollars(micros);
    text.strip_suffix(".00").map(str::to_owned).unwrap_or(text)
}
/// "January 1".
pub fn reset_day(status: &BudgetStatus) -> String {
    chrono::DateTime::from_timestamp_millis(status.resets_at)
        .map(|at| at.format("%B %-d").to_string())
        .unwrap_or_else(|| "next month".into())
}
/// One line under a name: what happens at the limit, or why it is lower than
/// it says.
pub fn detail(row: &BudgetRow, status: &BudgetStatus) -> String {
    if row.limit_micros.is_none() {
        "No budget of their own".into()
    } else if row.paused() {
        match row.scope {
            BudgetScope::Intern => "New work is paused until tomorrow".into(),
            _ => format!("New work is paused until {}", reset_day(status)),
        }
    } else if let Some(capped) = row.capped_micros {
        format!(
            "Stops at {}, where the workspace budget ends",
            dollars(capped)
        )
    } else if row.reached() {
        "Over budget. Work continues".into()
    } else if row.at_limit == AtLimit::Pause {
        "Pauses new work at the limit".into()
    } else {
        "Notifies at the limit".into()
    }
}
/// The composer's one notice: its title and what it means.
pub fn notice_copy(status: &BudgetStatus) -> Option<(String, String)> {
    let notice = status.notice.as_ref()?;
    let name = match notice.scope {
        BudgetScope::Workspace if status.local => "Monthly budget",
        BudgetScope::Workspace => "Workspace budget",
        BudgetScope::Member => "Your budget",
        BudgetScope::Intern => "Daily limit",
    };
    let used = format!(
        "{} of {} this month.",
        dollars(notice.spent_micros),
        amount(notice.limit_micros)
    );
    if !notice.reached {
        let percent =
            i128::from(notice.spent_micros) * 100 / i128::from(notice.limit_micros.max(1));
        return Some((format!("{name} is {}% used", percent.min(99)), used));
    }
    let next = match (notice.paused, status.can_edit) {
        (false, _) => "Work continues.".to_owned(),
        (true, true) => format!(
            "New messages wait until you raise it or {}.",
            reset_day(status)
        ),
        (true, false) => format!(
            "New messages wait. Ask a workspace owner or admin to raise it, or wait until {}.",
            reset_day(status)
        ),
    };
    Some((format!("{name} reached"), format!("{used} {next}")))
}
/// What Usage lists: the workspace, the caller, the rest by spend, then
/// Interns. Nothing without a budget.
pub fn usage_rows<'a>(
    status: &'a BudgetStatus,
    intern: impl Fn(&str) -> Option<String>,
) -> Vec<(String, &'a BudgetRow)> {
    let mut rows = vec![];
    if status.any() {
        if status.workspace.limit_micros.is_some() {
            let name = if status.local {
                "This computer"
            } else {
                "Workspace"
            };
            rows.push((name.to_owned(), &status.workspace));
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
                "You".to_owned()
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
            notice_copy(&warned),
            Some((
                "Monthly budget is 82% used".into(),
                "$16.50 of $20 this month.".into()
            ))
        );
        let mut paused = status(20_000_000, 20_700_000, AtLimit::Pause);
        let (title, text) = notice_copy(&paused).unwrap();
        assert_eq!(title, "Monthly budget reached");
        assert!(text.contains("wait until you raise it"), "{text}");
        paused.can_edit = false;
        assert!(notice_copy(&paused).unwrap().1.contains("owner or admin"));
        let told = status(20_000_000, 20_700_000, AtLimit::Notify);
        assert!(notice_copy(&told).unwrap().1.ends_with("Work continues."));
    }

    #[std::prelude::v1::test]
    fn usage_lists_nothing_until_a_budget_exists() {
        let now = chrono::DateTime::from_timestamp_millis(1_797_000_000_000).unwrap();
        assert!(usage_rows(&BudgetStatus::empty(now), |_| None).is_empty());
        let set = status(20_000_000, 0, AtLimit::Notify);
        assert_eq!(usage_rows(&set, |_| None)[0].0, "This computer");
    }
}
