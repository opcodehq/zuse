//! Money budgets: a workspace's month, a member's month inside it, and an
//! Intern's day. The engine and the cloud API share this arithmetic; clients
//! render [`BudgetStatus`] and decide nothing.
//!
//! Amounts are millionths of a US dollar (`micros`). Months and days are UTC,
//! so every computer and the cloud reset together.
use chrono::{DateTime, Datelike, TimeZone, Utc};
use serde::{Deserialize, Serialize};

/// The highest amount any level accepts: $1,000,000.
pub const MAX_MICROS: i64 = 1_000_000_000_000;
/// The share of a budget that raises its one warning.
pub const WARN_PERCENT: i64 = 80;
pub const MAX_MEMBERS: usize = 1_000;

/// Cloud API refusal codes, one per level.
pub const WORKSPACE_REACHED: &str = "workspace_budget_reached";
pub const MEMBER_REACHED: &str = "member_budget_reached";

/// What happens once a budget is used up.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AtLimit {
    /// Say so and keep working.
    #[default]
    Notify,
    /// Running turns finish; new ones wait.
    Pause,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Budget {
    pub limit_micros: i64,
    #[serde(default)]
    pub at_limit: AtLimit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemberBudget {
    pub membership_id: String,
    pub limit_micros: i64,
    #[serde(default)]
    pub at_limit: AtLimit,
}

/// Replaces a workspace's budgets. Leaving one out removes it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BudgetsUpdate {
    pub expected_revision: i64,
    #[serde(default)]
    pub workspace: Option<Budget>,
    #[serde(default)]
    pub members: Vec<MemberBudget>,
}
impl BudgetsUpdate {
    pub fn valid(&self) -> bool {
        let mut ids = std::collections::HashSet::new();
        self.expected_revision >= 0
            && self.workspace.is_none_or(|b| valid_limit(b.limit_micros))
            && self.members.len() <= MAX_MEMBERS
            && self.members.iter().all(|m| {
                (1..=256).contains(&m.membership_id.len())
                    && valid_limit(m.limit_micros)
                    && ids.insert(m.membership_id.as_str())
            })
    }
}
pub fn valid_limit(micros: i64) -> bool {
    (0..=MAX_MICROS).contains(&micros)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BudgetScope {
    Workspace,
    Member,
    /// One Intern's day on its home computer.
    Intern,
}

/// One level's spend against its budget. `limit_micros` is absent without one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetRow {
    pub scope: BudgetScope,
    /// The membership or Intern; absent for the workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub spent_micros: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_micros: Option<i64>,
    /// The most this level can reach when the level above has less left than
    /// this one's own limit allows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capped_micros: Option<i64>,
    #[serde(default)]
    pub at_limit: AtLimit,
}
impl BudgetRow {
    pub fn new(scope: BudgetScope, id: Option<String>, spent: i64, budget: Option<Budget>) -> Self {
        Self {
            scope,
            id,
            name: None,
            spent_micros: spent,
            limit_micros: budget.map(|b| b.limit_micros),
            capped_micros: None,
            at_limit: budget.map(|b| b.at_limit).unwrap_or_default(),
        }
    }
    pub fn left_micros(&self) -> Option<i64> {
        self.limit_micros
            .map(|limit| limit.saturating_sub(self.spent_micros).max(0))
    }
    pub fn reached(&self) -> bool {
        self.limit_micros.is_some_and(|l| self.spent_micros >= l)
    }
    pub fn warned(&self) -> bool {
        self.limit_micros.is_some_and(|limit| {
            i128::from(self.spent_micros) * 100 >= i128::from(limit) * i128::from(WARN_PERCENT)
        })
    }
    /// New turns under this level wait.
    pub fn paused(&self) -> bool {
        self.reached() && self.at_limit == AtLimit::Pause
    }
    /// What this level still lets the one below it spend. A budget that only
    /// notifies never holds anyone below it back.
    fn allows(&self) -> Option<i64> {
        self.left_micros()
            .filter(|_| self.at_limit == AtLimit::Pause)
    }
    fn cap_to(&mut self, above_left: Option<i64>) {
        self.capped_micros = self.limit_micros.zip(above_left).and_then(|(limit, left)| {
            let reach = self.spent_micros.saturating_add(left);
            (reach < limit).then_some(reach)
        });
    }
}

/// The one message a level raises for a threshold. The ID is the same every
/// time it is worked out, on every computer, so a dismissed one stays gone;
/// changing the limit or starting a new month makes a new one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetNotice {
    pub id: String,
    pub scope: BudgetScope,
    pub spent_micros: i64,
    pub limit_micros: i64,
    pub reached: bool,
    pub paused: bool,
}

/// Everything a client shows about budgets, for the person asking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetStatus {
    pub revision: i64,
    /// `2026-12`.
    pub month: String,
    /// When the month's spend starts again from zero.
    pub resets_at: i64,
    /// This person may set workspace and member budgets.
    pub can_edit: bool,
    /// The budget covers only this computer: there is no shared workspace.
    #[serde(default)]
    pub local: bool,
    pub workspace: BudgetRow,
    /// Every member for those who manage budgets, otherwise only the caller.
    #[serde(default)]
    pub members: Vec<BudgetRow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub membership_id: Option<String>,
    #[serde(default)]
    pub interns: Vec<BudgetRow>,
    /// Some use has no known price and isn't counted.
    #[serde(default)]
    pub partial: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<BudgetNotice>,
}
impl BudgetStatus {
    pub fn empty(now: DateTime<Utc>) -> Self {
        let (month, _, resets_at) = month(now);
        Self {
            revision: 0,
            month,
            resets_at,
            can_edit: true,
            local: true,
            workspace: BudgetRow::new(BudgetScope::Workspace, None, 0, None),
            members: vec![],
            membership_id: None,
            interns: vec![],
            partial: false,
            notice: None,
        }
    }
    /// Whether anyone set a workspace or member budget.
    pub fn any(&self) -> bool {
        self.workspace.limit_micros.is_some()
            || self.members.iter().any(|row| row.limit_micros.is_some())
    }
    pub fn mine(&self) -> Option<&BudgetRow> {
        let me = self.membership_id.as_deref()?;
        self.members
            .iter()
            .find(|row| row.id.as_deref() == Some(me))
    }
    /// The workspace, then the member's own budget.
    fn levels(&self) -> impl Iterator<Item = &BudgetRow> {
        std::iter::once(&self.workspace).chain(self.mine())
    }
    /// The highest level that keeps this person's new turns waiting.
    pub fn blocking(&self) -> Option<&BudgetRow> {
        self.levels().find(|row| row.paused())
    }
    /// What the levels above a run still allow it to spend.
    pub fn allows(&self) -> Option<(BudgetScope, i64)> {
        self.levels()
            .filter_map(|row| Some((row.scope, row.allows()?)))
            .min_by_key(|(_, left)| *left)
    }
    /// Work out the caps and the notice from the rows. `dismissed` holds the
    /// IDs already put away; one that explains a pause always shows.
    pub fn settle(&mut self, dismissed: &[String]) {
        let left = self.workspace.allows();
        for row in &mut self.members {
            row.cap_to(left);
        }
        self.notice = self
            .levels()
            .filter_map(|row| self.notice_for(row))
            .filter(|notice| notice.paused || !dismissed.contains(&notice.id))
            // The first of equals: the workspace before the member.
            .reduce(|best, next| {
                if (next.paused, next.reached) > (best.paused, best.reached) {
                    next
                } else {
                    best
                }
            });
    }
    fn notice_for(&self, row: &BudgetRow) -> Option<BudgetNotice> {
        let limit = row.limit_micros?;
        let reached = row.reached();
        let threshold = if reached {
            100
        } else if row.warned() {
            WARN_PERCENT
        } else {
            return None;
        };
        let level = match (row.scope, row.id.as_deref()) {
            (BudgetScope::Workspace, _) => "workspace".to_owned(),
            (_, id) => format!("member:{}", id.unwrap_or_default()),
        };
        Some(BudgetNotice {
            id: format!("{}:{level}:{limit}:{threshold}", self.month),
            scope: row.scope,
            spent_micros: row.spent_micros,
            limit_micros: limit,
            reached,
            paused: row.paused(),
        })
    }
}

/// `now`'s month: its name, start and end in Unix milliseconds.
pub fn month(now: DateTime<Utc>) -> (String, i64, i64) {
    let start = |year, month| {
        Utc.with_ymd_and_hms(year, month, 1, 0, 0, 0)
            .single()
            .map_or(0, |at| at.timestamp_millis())
    };
    let (year, month) = (now.year(), now.month());
    let next = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    (
        now.format("%Y-%m").to_string(),
        start(year, month),
        start(next.0, next.1),
    )
}
/// The start of `now`'s day in Unix milliseconds.
pub fn day_start(now: i64) -> i64 {
    now - now.rem_euclid(DAY_MS)
}
pub const DAY_MS: i64 = 86_400_000;

/// An estimated cost as micros; a missing or impossible cost counts as none.
pub fn cost_micros(usd: Option<f64>) -> i64 {
    usd.filter(|v| v.is_finite() && *v > 0.)
        .map_or(0, |v| (v * 1_000_000.).round() as i64)
}
/// `$1,234.50`.
pub fn dollars(micros: i64) -> String {
    let cents = (i128::from(micros.max(0)) + 5_000) / 10_000;
    let whole = (cents / 100).to_string();
    let mut grouped = String::new();
    for (i, digit) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    format!("${grouped}.{:02}", cents % 100)
}
/// A chosen amount, without cents nobody typed: `$200`, `$2.50`.
pub fn amount(micros: i64) -> String {
    let text = dollars(micros);
    text.strip_suffix(".00").map(str::to_owned).unwrap_or(text)
}
/// A typed dollar amount. Blank is no budget; anything else that isn't a
/// plain amount in range is `Err`.
pub fn parse_dollars(text: &str) -> Result<Option<i64>, ()> {
    let text = text.trim().trim_start_matches('$').replace(',', "");
    if text.is_empty() {
        return Ok(None);
    }
    let (whole, cents) = text.split_once('.').unwrap_or((&text, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if whole.len() + cents.len() == 0 || cents.len() > 2 || !digits(whole) || !digits(cents) {
        return Err(());
    }
    let number = |s: &str| {
        if s.is_empty() {
            Ok(0)
        } else {
            s.parse::<i64>()
        }
    };
    let whole = number(whole).map_err(|_| ())?;
    let cents = number(&format!("{cents:0<2}")).map_err(|_| ())?;
    whole
        .checked_mul(1_000_000)
        .and_then(|w| w.checked_add(cents * 10_000))
        .filter(|micros| valid_limit(*micros))
        .map(Some)
        .ok_or(())
}

/// What the engine tells the cloud about a member's use on one computer.
/// Sent only while the workspace has a budget to count it against.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocalSpend {
    pub device_id: String,
    pub month: String,
    pub spent_micros: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetDismiss {
    pub id: String,
}
/// Set or remove how much one Intern may spend a day.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InternBudgetUpdate {
    pub intern_id: String,
    #[serde(default)]
    pub per_day_micros: Option<i64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    const USD: i64 = 1_000_000;

    fn status(
        workspace: Option<Budget>,
        spent: i64,
        mine: Option<Budget>,
        my: i64,
    ) -> BudgetStatus {
        let mut status = BudgetStatus::empty(Utc::now());
        status.membership_id = Some("om_me".into());
        status.workspace = BudgetRow::new(BudgetScope::Workspace, None, spent, workspace);
        status.members = vec![BudgetRow::new(
            BudgetScope::Member,
            Some("om_me".into()),
            my,
            mine,
        )];
        status.settle(&[]);
        status
    }
    fn budget(usd: i64, at_limit: AtLimit) -> Option<Budget> {
        Some(Budget {
            limit_micros: usd * USD,
            at_limit,
        })
    }

    #[test]
    fn nothing_set_never_pauses_or_notifies() {
        let status = status(None, i64::MAX, None, i64::MAX);
        assert!(!status.any());
        assert_eq!((status.blocking(), status.notice.as_ref()), (None, None));
        assert_eq!(status.allows(), None);
    }
    #[test]
    fn a_member_never_gets_more_than_the_workspace_has_left() {
        let s = status(
            budget(100, AtLimit::Pause),
            90 * USD,
            budget(50, AtLimit::Pause),
            20 * USD,
        );
        // $30 of their own left, $10 of the workspace's: they stop at $30.
        assert_eq!(s.members[0].capped_micros, Some(30 * USD));
        assert_eq!(s.allows(), Some((BudgetScope::Workspace, 10 * USD)));
        assert!(s.blocking().is_none());
        // With room above, their own limit is the one that counts.
        let s = status(
            budget(100, AtLimit::Pause),
            20 * USD,
            budget(50, AtLimit::Pause),
            20 * USD,
        );
        assert_eq!(s.members[0].capped_micros, None);
        assert_eq!(s.allows(), Some((BudgetScope::Member, 30 * USD)));
        // The workspace running out stops a member who has budget left.
        let s = status(
            budget(100, AtLimit::Pause),
            100 * USD,
            budget(50, AtLimit::Notify),
            USD,
        );
        assert_eq!(s.blocking().unwrap().scope, BudgetScope::Workspace);
    }
    #[test]
    fn a_budget_that_only_notifies_holds_nobody_back() {
        let s = status(
            budget(100, AtLimit::Notify),
            120 * USD,
            budget(50, AtLimit::Pause),
            20 * USD,
        );
        assert_eq!(s.members[0].capped_micros, None);
        assert_eq!(s.allows(), Some((BudgetScope::Member, 30 * USD)));
        assert!(s.blocking().is_none());
        let notice = s.notice.unwrap();
        assert!(notice.reached && !notice.paused);
    }
    #[test]
    fn each_threshold_has_one_notice_and_dismissing_it_is_final() {
        let mut s = status(budget(10, AtLimit::Pause), 7_999_999, None, 0);
        assert_eq!(s.notice, None);
        s.workspace.spent_micros = 8 * USD;
        s.settle(&[]);
        let warning = s.notice.clone().unwrap();
        assert!(!warning.reached);
        s.workspace.spent_micros = 9 * USD;
        s.settle(&[]);
        assert_eq!(s.notice.as_ref().unwrap().id, warning.id);
        s.settle(std::slice::from_ref(&warning.id));
        assert_eq!(s.notice, None);
        // Reaching it is a second notice, which a pause keeps in view.
        s.workspace.spent_micros = 10 * USD;
        s.settle(std::slice::from_ref(&warning.id));
        let reached = s.notice.clone().unwrap();
        assert!(reached.paused && reached.id != warning.id);
        s.settle(&[warning.id.clone(), reached.id]);
        assert!(s.notice.is_some());
        // A raised budget warns again at its own 80 percent.
        s.workspace.limit_micros = Some(12 * USD);
        s.settle(std::slice::from_ref(&warning.id));
        assert!(s.blocking().is_none());
        assert_ne!(s.notice.unwrap().id, warning.id);
    }
    #[test]
    fn a_zero_budget_allows_nothing() {
        let s = status(budget(0, AtLimit::Pause), 0, None, 0);
        assert!(s.blocking().is_some());
    }
    #[test]
    fn months_and_days_are_utc_and_december_rolls_over() {
        let at = Utc.with_ymd_and_hms(2026, 12, 31, 23, 59, 59).unwrap();
        let (name, start, end) = month(at);
        assert_eq!(name, "2026-12");
        assert_eq!(month(at + chrono::Duration::seconds(1)).1, end);
        assert_eq!(month(at + chrono::Duration::seconds(1)).0, "2027-01");
        assert!(start < end);
        assert_eq!(
            day_start(at.timestamp_millis()) + DAY_MS,
            end,
            "the last day ends with the month"
        );
    }
    #[test]
    fn amounts_read_and_print_as_dollars() {
        assert_eq!(parse_dollars(" $1,250.5 "), Ok(Some(1_250_500_000)));
        assert_eq!(parse_dollars(""), Ok(None));
        assert_eq!(parse_dollars(".5"), Ok(Some(500_000)));
        for bad in ["-1", "1.234", "ten", ".", "1000001", "1e3"] {
            assert_eq!(parse_dollars(bad), Err(()), "{bad}");
        }
        assert_eq!(dollars(1_250_500_000), "$1,250.50");
        assert_eq!(dollars(4_999), "$0.00");
        assert_eq!(cost_micros(Some(f64::NAN)), 0);
        assert_eq!(cost_micros(Some(0.0125)), 12_500);
    }
    #[test]
    fn updates_reject_duplicates_and_impossible_amounts() {
        let member = |limit_micros| MemberBudget {
            membership_id: "om_a".into(),
            limit_micros,
            at_limit: AtLimit::Notify,
        };
        let update = |members| BudgetsUpdate {
            members,
            ..Default::default()
        };
        assert!(update(vec![member(1)]).valid());
        assert!(!update(vec![member(1), member(2)]).valid());
        assert!(!update(vec![member(-1)]).valid());
        assert!(!update(vec![member(MAX_MICROS + 1)]).valid());
    }
}
