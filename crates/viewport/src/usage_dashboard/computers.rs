//! Usage of several computers as one report. Each computer is asked for its
//! own usage, answers are added up as they arrive, and one that is offline or
//! slow never holds back the others.
use super::*;
use zuse_protocol::{
    AgentAccount,
    usage::{Group, Summary},
};

/// Sessions read from a computer at a time. Several pages fit, so paging the
/// merged list rarely waits.
const SESSION_CHUNK: usize = 50;
pub(super) const SESSION_PAGE: usize = 10;

/// A computer whose recorded usage can be read, this computer first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Computer {
    /// Its device id; empty while this computer's own is not known yet.
    pub id: String,
    pub label: String,
    /// Offline computers are not asked.
    pub online: bool,
    /// The current project's id on this computer, if it has the project.
    pub project: Option<String>,
}

/// The sessions read from one computer so far, in the listed order.
pub(super) struct SessionRows {
    rows: Vec<Group>,
    total: usize,
    next: Option<usize>,
}

/// One list over every computer's sessions, cut to a page.
fn merge_sessions(
    computers: &[(&str, &SessionRows)],
    sort: SessionSort,
    offset: usize,
) -> SessionsPage {
    let named = computers.len() > 1;
    let total = computers.iter().map(|(_, rows)| rows.total).sum();
    let mut rows: Vec<Group> = computers
        .iter()
        .flat_map(|(label, sessions)| {
            sessions.rows.iter().cloned().map(move |mut row| {
                if named {
                    row.label = format!("{label} · {}", row.label);
                }
                row
            })
        })
        .collect();
    rows.sort_by(|a, b| sort.compare(a, b));
    let end = offset.saturating_add(SESSION_PAGE).min(total);
    SessionsPage {
        rows: rows.into_iter().skip(offset).take(SESSION_PAGE).collect(),
        total,
        next_offset: (end < total).then_some(end),
    }
}

/// Every computer's agent accounts, with one signed in on several computers
/// listed once: its allowance is shared, so the newest reading stands for it.
fn merge_accounts<'a>(
    snapshots: impl Iterator<Item = &'a AgentAccountsSnapshot>,
) -> AgentAccountsSnapshot {
    let mut merged = AgentAccountsSnapshot::default();
    let newness = |account: &AgentAccount| {
        (
            !account.usage_windows.is_empty(),
            account.usage_fetched_at.unwrap_or_default(),
        )
    };
    for (index, snapshot) in snapshots.enumerate() {
        merged.warnings.extend(snapshot.warnings.iter().cloned());
        let earlier = if index == 0 { 0 } else { merged.accounts.len() };
        for account in &snapshot.accounts {
            // An agent with nothing active is not in use on that computer.
            if !snapshot
                .accounts
                .iter()
                .any(|other| other.harness == account.harness && other.active)
            {
                continue;
            }
            let same = account.email.as_deref().and_then(|email| {
                merged.accounts[..earlier].iter().position(|known| {
                    known.harness == account.harness
                        && known.provider == account.provider
                        && known.organization == account.organization
                        && known
                            .email
                            .as_deref()
                            .is_some_and(|known| known.eq_ignore_ascii_case(email))
                })
            });
            match same {
                Some(known) => {
                    let known = &mut merged.accounts[known];
                    let active = known.active || account.active;
                    if newness(account) > newness(known) {
                        *known = account.clone();
                    }
                    known.active = active;
                }
                None => merged.accounts.push(account.clone()),
            }
        }
    }
    merged
}

impl UsageDashboard {
    /// The computers the scope covers: every one, or those with the project.
    pub(super) fn computers(&self) -> impl Iterator<Item = &Computer> {
        self.properties
            .computers
            .iter()
            .filter(|computer| !self.project_scope || computer.project.is_some())
    }
    /// Whether there is more than one computer to choose from.
    pub(super) fn several(&self) -> bool {
        self.computers().nth(1).is_some()
    }
    /// The computers shown: the picked one, or all in scope.
    pub(super) fn shown(&self) -> impl Iterator<Item = &Computer> {
        self.computers().filter(|computer| {
            self.computer
                .as_ref()
                .is_none_or(|picked| *picked == computer.id)
        })
    }
    /// Show every computer again when the picked one is no longer in scope.
    pub(super) fn drop_missing_computer(&mut self) -> bool {
        let missing = self
            .computer
            .as_ref()
            .is_some_and(|picked| !self.computers().any(|computer| computer.id == *picked));
        if missing {
            self.computer = None;
            self.report = None;
        }
        missing
    }
    fn online(&self) -> Vec<Computer> {
        self.shown().filter(|c| c.online).cloned().collect()
    }
    /// The report saved for each shown computer in the current period.
    pub(super) fn reports(&self) -> Vec<(&Computer, &Arc<Overview>)> {
        let key = self.report_key();
        let Some(saved) = self.report_cache.get(&key) else {
            return Vec::new();
        };
        self.shown()
            .filter_map(|computer| Some((computer, saved.get(&computer.id)?)))
            .collect()
    }
    /// Read recorded usage and plan limits from every shown computer.
    pub(super) fn refresh_computers(&mut self, force: bool, cx: &mut Context<Self>) {
        self.cancel(Kind::Report, cx);
        self.cancel(Kind::Limits, cx);
        self.report_errors.clear();
        self.limits_error = None;
        self.rebuild_report();
        self.rebuild_accounts();
        let online = self.online();
        if online.is_empty() || !self.properties.available {
            self.report_error = Some(self.unavailable());
            self.limits_error = Some("Computer unavailable.".into());
        } else {
            for computer in &online {
                self.read_usage(computer, force, cx);
            }
        }
        if self.sessions_open {
            self.load_sessions(cx);
        }
    }
    fn unavailable(&self) -> String {
        match self
            .computer
            .as_ref()
            .and_then(|id| self.properties.computers.iter().find(|c| &c.id == id))
        {
            Some(computer) if self.properties.available => {
                format!("{} is offline.", computer.label)
            }
            _ => "Computer unavailable. Reconnect and refresh usage.".into(),
        }
    }
    /// Read the shown computers that came online since the last look.
    pub(super) fn read_arrivals(&mut self, before: &[Computer], cx: &mut Context<Self>) {
        let arrived: Vec<_> = self
            .online()
            .into_iter()
            .filter(|now| {
                !before.iter().any(|was| {
                    was.id == now.id && was.online && (!self.project_scope || was.project.is_some())
                })
            })
            .collect();
        if arrived.is_empty() {
            // One that left (or was renamed) changes what the totals name.
            self.rebuild_report();
            self.rebuild_accounts();
            self.rebuild_page();
            return;
        }
        self.report_error = None;
        self.limits_error = None;
        for computer in &arrived {
            self.read_usage(computer, false, cx);
            if self.sessions_open {
                self.read_sessions(computer, cx);
            }
        }
    }
    fn read_usage(&mut self, computer: &Computer, force: bool, cx: &mut Context<Self>) {
        let mut request = self.query_request(Some(computer), cx);
        request.force_refresh = force;
        self.request(
            Kind::Report,
            Some(&computer.id),
            zuse_protocol::usage::OVERVIEW,
            serde_json::to_value(request).unwrap(),
            cx,
        );
        self.request(
            Kind::Limits,
            Some(&computer.id),
            methods::LIST_AGENT_ACCOUNTS,
            json!({"forceUsage":force,"manual":force}),
            cx,
        );
    }
    /// Read the session list again from the start, from every shown computer.
    pub(super) fn load_sessions(&mut self, cx: &mut Context<Self>) {
        if !self.visible || !self.sessions_open {
            return;
        }
        self.cancel(Kind::Sessions, cx);
        self.page_error = None;
        self.sessions.clear();
        let online = self.online();
        if online.is_empty() || !self.properties.available {
            self.page_error = Some(self.unavailable());
        }
        for computer in &online {
            self.read_sessions(computer, cx);
        }
        cx.notify();
    }
    /// Read on from computers whose rows do not reach the end of the page.
    pub(super) fn fill_sessions(&mut self, cx: &mut Context<Self>) {
        for computer in self.online() {
            if self.sessions.get(&computer.id).is_some_and(|sessions| {
                sessions.next.is_some() && sessions.rows.len() < self.offset + SESSION_PAGE
            }) {
                self.read_sessions(&computer, cx);
            }
        }
        self.rebuild_page();
        cx.notify();
    }
    fn read_sessions(&mut self, computer: &Computer, cx: &mut Context<Self>) {
        let mut request = self.query_request(Some(computer), cx);
        request.offset = self
            .sessions
            .get(&computer.id)
            .and_then(|sessions| sessions.next)
            .unwrap_or(0);
        request.limit = Some(SESSION_CHUNK);
        self.request(
            Kind::Sessions,
            Some(&computer.id),
            zuse_protocol::usage::SESSIONS,
            serde_json::to_value(request).unwrap(),
            cx,
        );
    }
    pub(super) fn receive_report(&mut self, computer: String, result: Result<Value, String>) {
        match result.and_then(|v| {
            serde_json::from_value::<Overview>(v)
                .map_err(|_| "Usage report could not be read. Refresh to try again.".into())
        }) {
            Ok(report) => {
                self.report_errors.remove(&computer);
                self.report_cache
                    .entry(self.report_key())
                    .or_default()
                    .insert(computer, Arc::new(report));
                self.rebuild_report();
            }
            Err(error) => {
                self.report_errors.insert(computer, error);
            }
        }
    }
    pub(super) fn receive_sessions(
        &mut self,
        computer: String,
        result: Result<Value, String>,
        cx: &mut Context<Self>,
    ) {
        match result.and_then(|v| {
            serde_json::from_value::<SessionsPage>(v)
                .map_err(|_| "Saved sessions could not be read. Retry to load them.".into())
        }) {
            Ok(page) => {
                let sessions = self.sessions.entry(computer).or_insert(SessionRows {
                    rows: Vec::new(),
                    total: 0,
                    next: None,
                });
                // An empty page would be asked for again forever.
                sessions.next = page.next_offset.filter(|_| !page.rows.is_empty());
                sessions.rows.extend(page.rows);
                sessions.total = page.total;
                self.fill_sessions(cx);
            }
            Err(error) => self.page_error = Some(error),
        }
    }
    pub(super) fn receive_limits(&mut self, computer: String, result: Result<Value, String>) {
        match result.and_then(|v| {
            serde_json::from_value::<AgentAccountsSnapshot>(v)
                .map_err(|_| "Usage limits are unavailable.".into())
        }) {
            Ok(accounts) => {
                self.computer_accounts.insert(computer, accounts);
                self.rebuild_accounts();
            }
            Err(error) => self.limits_error = Some(error),
        }
    }
    /// Add up the saved reports. With none yet for the period, the last
    /// report stays until one arrives.
    fn rebuild_report(&mut self) {
        let reports = self.reports();
        let merged = Overview::merge(
            &reports
                .iter()
                .map(|(computer, report)| (computer.id.as_str(), report.as_ref()))
                .collect::<Vec<_>>(),
        );
        if let Some(merged) = merged {
            self.report = Some(Arc::new(merged));
        }
    }
    fn rebuild_accounts(&mut self) {
        self.accounts = merge_accounts(
            self.shown()
                .filter_map(|computer| self.computer_accounts.get(&computer.id)),
        );
    }
    fn rebuild_page(&mut self) {
        let sessions: Vec<_> = self
            .shown()
            .filter_map(|computer| {
                Some((computer.label.as_str(), self.sessions.get(&computer.id)?))
            })
            .collect();
        if !sessions.is_empty() {
            self.page = Some(merge_sessions(&sessions, self.sort, self.offset));
        }
    }
    /// Each shown computer's own totals, now and in the period before.
    pub(super) fn by_computer(&self) -> (Vec<Group>, Vec<Group>) {
        let group = |computer: &Computer, summary: &Summary| Group {
            key: computer.id.clone(),
            label: computer.label.clone(),
            started_at: None,
            ended_at: None,
            source_ids: Vec::new(),
            summary: summary.clone(),
        };
        let reports = self.reports();
        (
            reports
                .iter()
                .map(|(computer, report)| group(computer, &report.summary))
                .collect(),
            reports
                .iter()
                .filter_map(|(computer, report)| {
                    Some(group(computer, report.previous_summary.as_ref()?))
                })
                .collect(),
        )
    }
    /// Why a shown computer's usage could not be read, naming it when there
    /// are several.
    pub(super) fn failure(&self) -> Option<String> {
        if self.report_error.is_some() {
            return self.report_error.clone();
        }
        let failed: Vec<_> = self
            .shown()
            .filter_map(|computer| {
                let error = self.report_errors.get(&computer.id)?;
                Some(if self.several() {
                    format!("{}: {error}", computer.label)
                } else {
                    error.clone()
                })
            })
            .collect();
        (!failed.is_empty()).then(|| failed.join(" · "))
    }
    /// Which computers the totals cover, when there are several.
    pub(super) fn coverage(&self) -> Option<String> {
        if !self.several() {
            return None;
        }
        let reports = self.reports();
        let mut text = match reports.as_slice() {
            [] => return None,
            [(only, _)] => only.label.clone(),
            _ => format!("{} computers", reports.len()),
        };
        let offline: Vec<_> = self
            .shown()
            .filter(|computer| {
                !computer.online && !reports.iter().any(|(with, _)| with.id == computer.id)
            })
            .map(|computer| computer.label.as_str())
            .collect();
        if !offline.is_empty() {
            text.push_str(&format!(" · Offline, not counted: {}", offline.join(", ")));
        }
        Some(text)
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: gpui's own `test` macro comes with it.
    use super::{SessionRows, merge_accounts, merge_sessions};
    use serde_json::{Value, json};
    use zuse_protocol::{
        AgentAccountsSnapshot,
        usage::{Group, SessionSort, Summary, TokenCounts},
    };

    fn rows(tokens: &[u64], total: usize) -> SessionRows {
        SessionRows {
            rows: tokens
                .iter()
                .map(|count| Group {
                    key: format!("s{count}"),
                    label: format!("s{count}"),
                    started_at: None,
                    ended_at: None,
                    source_ids: vec![],
                    summary: Summary {
                        tokens: TokenCounts {
                            input_tokens: *count,
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                })
                .collect(),
            total,
            next: None,
        }
    }

    #[test]
    fn sessions_of_several_computers_are_one_sorted_list() {
        let laptop = rows(&[90, 70, 50, 30, 10, 8, 6], 7);
        let studio = rows(&[80, 60, 40, 20, 9], 5);
        let both = [("Laptop", &laptop), ("Studio", &studio)];
        let first = merge_sessions(&both, SessionSort::Tokens, 0);
        assert_eq!(first.total, 12);
        assert_eq!(first.next_offset, Some(10));
        assert_eq!(first.rows[0].label, "Laptop · s90");
        assert_eq!(first.rows[1].label, "Studio · s80");
        let last = merge_sessions(&both, SessionSort::Tokens, 10);
        assert_eq!(last.rows.len(), 2);
        assert_eq!(last.next_offset, None);
        // One computer needs no name.
        let alone = merge_sessions(&[("Laptop", &laptop)], SessionSort::Tokens, 0);
        assert_eq!(alone.rows[0].label, "s90");
    }

    fn accounts(rows: Value) -> AgentAccountsSnapshot {
        serde_json::from_value(json!({"accounts": rows, "warnings": []})).unwrap()
    }

    #[test]
    fn an_account_on_two_computers_is_listed_once_with_its_newest_limits() {
        let account = |id: &str, email: &str, active: bool, at: i64, used: f64| {
            json!({"id":id,"harness":"codex","email":email,"planLabel":null,"active":active,
                "usageFetchedAt":at,"usageWindows":[{"label":"Weekly","usedFraction":used,"resetsAt":null}]})
        };
        let laptop = accounts(json!([account("a", "me@example.com", true, 1, 0.2)]));
        let studio = accounts(json!([
            account("b", "Me@example.com", false, 2, 0.6),
            account("c", "work@example.com", true, 2, 0.1),
        ]));
        let merged = merge_accounts([&laptop, &studio].into_iter()).accounts;
        assert_eq!(merged.len(), 2);
        assert!(merged[0].active);
        assert!((merged[0].usage_windows[0].used_fraction - 0.6).abs() < 1e-6);
        // Nothing active: that agent is not in use there.
        let idle = accounts(json!([account("d", "x@example.com", false, 1, 0.)]));
        assert!(merge_accounts([&idle].into_iter()).accounts.is_empty());
    }
}
