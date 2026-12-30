//! Intern panel tabs shared by the native and browser clients.

/// Pages of an Intern's side panel. Only the active page shows its label; the
/// rest collapse to icons and expand when selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum InternTab {
    #[default]
    Overview,
    Issues,
    Threads,
    Drive,
    History,
}

impl InternTab {
    pub const ALL: [InternTab; 5] = [
        Self::Overview,
        Self::Issues,
        Self::Threads,
        Self::Drive,
        Self::History,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Issues => "Issues",
            Self::Threads => "Threads",
            Self::Drive => "Drive",
            Self::History => "History",
        }
    }

    /// Icon name shared by both clients' asset sets.
    pub fn icon(self) -> &'static str {
        match self {
            Self::Overview => "list",
            Self::Issues => "clock-circle",
            Self::Threads => "chat-round-line",
            Self::Drive => "folder-open",
            Self::History => "history",
        }
    }
}

/// Selection with the previous page kept so both the expanding and the
/// collapsing tab animate; `epoch` restarts the animation on every change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InternTabs {
    pub active: InternTab,
    pub previous: Option<InternTab>,
    pub epoch: u64,
}

impl InternTabs {
    pub fn select(&mut self, tab: InternTab) -> bool {
        if self.active == tab {
            return false;
        }
        self.previous = Some(self.active);
        self.active = tab;
        self.epoch += 1;
        true
    }

    /// Label reveal (0 hidden, 1 shown) for `tab` at animation progress `t`.
    pub fn reveal(&self, tab: InternTab, t: f32) -> f32 {
        if tab == self.active {
            if self.epoch == 0 { 1.0 } else { t }
        } else if Some(tab) == self.previous {
            1.0 - t
        } else {
            0.0
        }
    }
}

/// Section pages that always sit at the head of the native panel's strip.
/// History is not one: it opens from the strip's overflow menu.
pub const INTERN_SECTIONS: [InternTab; 4] = [
    InternTab::Overview,
    InternTab::Issues,
    InternTab::Threads,
    InternTab::Drive,
];

/// One page of the native Intern panel: a section, or a closable tab opened
/// from one (an issue, a Drive document, the version history) or from the
/// coordinator chat (a pull request, a subagent, a diff).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum InternPage {
    Section(InternTab),
    /// An issue, by id.
    Issue(String),
    /// A Drive document, by path.
    File(String),
    /// A pull request, by URL: linked from an issue, or opened from the
    /// coordinator chat.
    PullRequest(String),
    History,
    /// A subagent's transcript opened from the coordinator chat, by the
    /// client's handle for it.
    Subagent(u64),
    /// A diff (the checkout review) opened from the coordinator chat, by the
    /// client's handle for it.
    Diff(u64),
}

impl Default for InternPage {
    fn default() -> Self {
        Self::Section(InternTab::Overview)
    }
}

impl InternPage {
    pub fn closable(&self) -> bool {
        !matches!(self, Self::Section(_))
    }
}

/// The native panel's tab strip: fixed sections followed by closable tabs,
/// like an editor. Closing a tab returns to the page shown before it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InternPanelTabs {
    active: InternPage,
    /// The section last shown. It keeps its label while a closable tab is
    /// active, so the section group never changes width under the pointer.
    section: InternTab,
    /// Closable tabs, in strip order.
    open: Vec<InternPage>,
    /// Pages shown before the active one, most recent last.
    trail: Vec<InternPage>,
}

impl InternPanelTabs {
    pub fn active(&self) -> &InternPage {
        &self.active
    }

    /// The section last shown: the active one, or the one a closable tab
    /// was opened over. Closing tabs falls back to it.
    pub fn section(&self) -> InternTab {
        self.section
    }

    /// The section button that shows its label: only the active section.
    /// With an issue, document, pull request or History tab active, every
    /// section is a plain icon.
    pub fn expanded_section(&self) -> Option<InternTab> {
        match self.active {
            InternPage::Section(tab) => Some(tab),
            _ => None,
        }
    }

    pub fn open_tabs(&self) -> &[InternPage] {
        &self.open
    }

    pub fn is_active(&self, page: &InternPage) -> bool {
        &self.active == page
    }

    /// The issue the active tab shows, if any.
    pub fn active_issue(&self) -> Option<&str> {
        match &self.active {
            InternPage::Issue(id) => Some(id),
            _ => None,
        }
    }

    /// Show `page`, adding it to the strip when it is closable and not open
    /// yet. Returns whether anything changed.
    pub fn show(&mut self, page: InternPage) -> bool {
        if self.active == page {
            return false;
        }
        match &page {
            InternPage::Section(tab) => self.section = *tab,
            _ if !self.open.contains(&page) => self.open.push(page.clone()),
            _ => {}
        }
        let previous = std::mem::replace(&mut self.active, page);
        self.trail.retain(|p| p != &previous && p != &self.active);
        self.trail.push(previous);
        true
    }

    pub fn select(&mut self, tab: InternTab) -> bool {
        self.show(InternPage::Section(tab))
    }

    /// Remove a closable tab. Closing the active one returns to the page
    /// shown before it that is still in the strip.
    pub fn close(&mut self, page: &InternPage) -> bool {
        let Some(index) = self.open.iter().position(|p| p == page) else {
            return false;
        };
        self.open.remove(index);
        self.trail.retain(|p| p != page);
        if &self.active == page {
            self.active = self
                .trail
                .pop()
                .unwrap_or(InternPage::Section(self.section));
            if let InternPage::Section(tab) = self.active {
                self.section = tab;
            }
        }
        true
    }

    /// A section left the strip (Drive with no documents): show Overview in
    /// its place without disturbing an open tab.
    pub fn hide_section(&mut self, gone: InternTab) -> bool {
        let hidden = InternPage::Section(gone);
        self.trail.retain(|p| p != &hidden);
        if self.active == hidden {
            self.active = InternPage::Section(InternTab::Overview);
        }
        let changed = self.section == gone;
        if changed {
            self.section = InternTab::Overview;
        }
        changed
    }

    /// Back to Overview with no tabs, for a different Intern.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Workers of an Intern belong under it, not in project lists.
pub fn intern_owns_chat(interns: &[crate::interns::Intern], chat_id: &str) -> bool {
    interns.iter().any(|z| {
        z.coordinator_chat_id == chat_id
            || z.previous_coordinator_chats.iter().any(|c| c == chat_id)
            || z.workers.iter().any(|w| w.chat_id == chat_id)
    })
}

/// Whether `chat_id` has the shape the engine gives Intern conversations:
/// `zapper-<intern>-<n>` for coordinators and `zapper-worker-<command>` for the
/// threads they start. Lets clients keep a brand-new thread out of project
/// lists before the Intern's own list catches up. Ids minted before the
/// renames (`zot-…`, `intern-…`) still count.
pub fn intern_chat_id(chat_id: &str) -> bool {
    crate::interns::COORDINATOR_CHAT_PREFIXES
        .iter()
        .any(|prefix| chat_id.starts_with(prefix))
}

/// Whether `chat_id` is a thread an Intern started: the engine names every
/// delegated thread `zapper-worker-<command>` and the id never changes, so this
/// still holds after the Intern releases, stops or archives it.
pub fn intern_thread_chat_id(chat_id: &str) -> bool {
    crate::interns::WORKER_CHAT_PREFIXES
        .iter()
        .any(|prefix| chat_id.starts_with(prefix))
}

/// Whether a chat stays out of project lists for good: a conversation a
/// Intern owns right now (coordinator, thread, or a side chat of one), or a
/// thread an Intern started, in any later state. Releasing a thread drops it
/// from the Intern's `workers`, so ownership alone let released threads fall
/// back into their project; the `intern-worker-` id keeps them out, including
/// threads released before this check existed. Threads an Intern adopted from
/// an ordinary chat keep their own id and rejoin their project on release.
pub fn intern_keeps_chat(
    interns: &[crate::interns::Intern],
    chat_id: &str,
    parent_chat_id: Option<&str>,
    thread_id: Option<&str>,
) -> bool {
    std::iter::once(chat_id)
        .chain(parent_chat_id)
        .chain(thread_id)
        .any(|id| intern_owns_chat(interns, id) || intern_thread_chat_id(id))
}

/// Threads an Intern started that are no longer among its workers (released,
/// or dropped when it finished) but are still linked to one of its issues:
/// newest issue first, and within an issue its latest thread first. The Threads tab lists them under "Finished" so they stay
/// reachable from the Intern once they leave the active list.
pub fn finished_intern_threads(intern: &crate::interns::Intern) -> Vec<String> {
    let mut finished: Vec<String> = Vec::new();
    for issue in intern.issues.iter().rev() {
        for id in issue.threads.iter().rev() {
            if intern_thread_chat_id(id)
                && !intern.workers.iter().any(|w| &w.chat_id == id)
                && !finished.contains(id)
            {
                finished.push(id.clone());
            }
        }
    }
    finished
}

/// Where a thread sits in an Intern's Threads lists. Working threads lead,
/// then ones waiting on the user, then queued, then idle or finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ThreadRank {
    Working,
    NeedsYou,
    Queued,
    Idle,
}

/// An Intern's threads in the order its Overview and Threads tab list them:
/// by [`ThreadRank`], newest first within a rank. The engine appends each new
/// thread to `workers`, so newest first is their reverse. A queued thread
/// ranks as queued whatever `rank` says: it has no conversation yet.
pub fn ordered_intern_threads<'a>(
    workers: impl DoubleEndedIterator<Item = &'a crate::interns::InternWorker>,
    rank: impl Fn(&crate::interns::InternWorker) -> ThreadRank,
) -> Vec<&'a crate::interns::InternWorker> {
    let mut threads: Vec<_> = workers.rev().collect();
    threads.sort_by_key(|w| {
        if w.queued() {
            ThreadRank::Queued
        } else {
            rank(w)
        }
    });
    threads
}

/// How much of an Intern's work is done. Canceled work doesn't count; `live`
/// is what is under way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub done: usize,
    pub live: usize,
    pub total: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Segment {
    Done,
    Live,
    Rest,
}

impl Progress {
    pub fn of(issues: &[crate::interns::InternIssue]) -> Self {
        use crate::interns::InternIssueStatus as S;
        let count = |statuses: &[S]| {
            issues
                .iter()
                .filter(|i| statuses.contains(&i.details.status))
                .count()
        };
        Self {
            done: count(&[S::Done]),
            live: count(&[S::InProgress, S::InReview]),
            total: issues.len() - count(&[S::Canceled]),
        }
    }

    /// The progress bar's blocks: one per task, or scaled to `max` blocks
    /// when there are more. A started share never rounds away, and only
    /// finished work fills the bar.
    pub fn segments(self, max: usize) -> Vec<Segment> {
        let size = self.total.min(max);
        let share = |n: usize| {
            if self.total <= max || n == 0 {
                n
            } else if n == self.total {
                size
            } else {
                ((n * size + self.total / 2) / self.total).clamp(1, size - 1)
            }
        };
        let done = share(self.done);
        let live = share(self.live).min(size - done);
        (0..size)
            .map(|i| match i {
                i if i < done => Segment::Done,
                i if i < done + live => Segment::Live,
                _ => Segment::Rest,
            })
            .collect()
    }
}

/// One thing in the browser Threads page's "Needs you" list: something that
/// really waits on the user. Coordinator events (thread reports, linked pull requests,
/// interruptions) are the Intern's inbox and never appear here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NeedsYouItem {
    /// An open decision with no answer yet.
    Decision { id: String, question: String },
    /// An issue the Intern handed to the user.
    Issue {
        id: String,
        code: String,
        title: String,
        /// The latest question the Intern asked on the issue, if any.
        question: Option<String>,
    },
}

/// What Open on a "Needs you" item shows. Never a chat: the items have no
/// chat of their own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NeedsYouTarget {
    /// The issue's tab.
    IssueTab(String),
    /// The answer form of the decision.
    DecisionForm(String),
}

impl NeedsYouItem {
    pub fn target(&self) -> NeedsYouTarget {
        match self {
            Self::Decision { id, .. } => NeedsYouTarget::DecisionForm(id.clone()),
            Self::Issue { id, .. } => NeedsYouTarget::IssueTab(id.clone()),
        }
    }
    /// The row's title.
    pub fn title(&self) -> String {
        match self {
            Self::Decision { question, .. } => question.clone(),
            Self::Issue {
                code,
                title,
                question,
                ..
            } => format!("{code} · {}", question.as_deref().unwrap_or(title)),
        }
    }
}

/// What waits on the user in an Intern's `issues` and `decisions`: open issues owned by the user (with the
/// latest `question` activity) first, then decisions with no answer. Both
/// leave the list once answered or handed back, because they are read from
/// the current owner and answer.
pub fn needs_you_items(
    issues: &[crate::interns::InternIssue],
    decisions: &[crate::interns::InternDecision],
) -> Vec<NeedsYouItem> {
    use crate::interns::{InternIssueOwner, InternIssueStatus};
    let issues = issues
        .iter()
        .filter(|i| {
            i.details.status == InternIssueStatus::NeedsYou
                && i.details.current_owner() == Some(InternIssueOwner::User)
        })
        .map(|i| NeedsYouItem::Issue {
            id: i.id.clone(),
            code: i.code(),
            title: i.details.title.clone(),
            question: i
                .activity
                .iter()
                .rev()
                .find(|a| a.kind == "question" && !a.text.trim().is_empty())
                .map(|a| a.text.trim().to_owned()),
        });
    let decisions =
        decisions
            .iter()
            .filter(|d| d.answer.is_none())
            .map(|d| NeedsYouItem::Decision {
                id: d.id.clone(),
                question: d.question.clone(),
            });
    issues.chain(decisions).collect()
}
