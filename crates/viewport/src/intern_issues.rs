//! The same issue surface is embedded by the browser and native Intern inspectors.
use crate::intern_avatar::{InternFace, intern_face, known_face, person_avatar, unassigned_avatar};
pub use crate::intern_issue_timeline::RunState;
use crate::intern_issue_timeline::{self as timeline, Item, Target};
use crate::tooltip::TooltipExt as _;
use crate::{assets::icon, input::TextInput, palette::rgb, privacy::SensitiveText};
use gpui::{prelude::*, *};
use std::collections::{HashMap, HashSet};
use zuse_protocol::interns::*;
use zuse_protocol::presentation::intern_panel::{ThreadRank, ordered_intern_threads};
pub use zuse_protocol::presentation::intern_threads::{ThreadGlyph, ThreadMark};
use zuse_protocol::presentation::intern_threads::{thread_label, thread_mark};

/// When multiple workers share an issue, identify the assignment instead
/// of repeating the same issue title on every row and reply.
pub fn desktop_thread_label(intern: &Intern, id: &str, title: Option<&str>) -> String {
    if let Some(issue) = zuse_protocol::presentation::intern_threads::thread_issue(intern, id)
        && issue.threads.len() > 1
        && let Some(index) = issue.threads.iter().position(|chat| chat == id)
    {
        let objective = intern
            .workers
            .iter()
            .find(|w| w.chat_id == id)
            .map(|w| w.objective.trim())
            .filter(|s| !s.is_empty())
            .or(title)
            .unwrap_or(&issue.details.title);
        let name = objective.split_whitespace().collect::<Vec<_>>().join(" ");
        return format!(
            "{} · #{} · {}",
            issue.code(),
            index + 1,
            name.chars().take(80).collect::<String>()
        );
    }
    thread_label(intern, id, title)
}

/// A row's padding on each side.
const ROW_INSET: f32 = 10.;
const TEXT: u32 = 0xe5e5e5;
const MUTED: u32 = 0x777777;
const BORDER: u32 = 0x343434;
const FAINT: u32 = 0x5c5c5c;
/// Section and group headings.
const HEADING: u32 = 0xa4a8a3;
const HOVER: u32 = 0x1f211f;
const MENU: u32 = 0x1c1d19;
#[derive(Clone)]
pub enum IssueEvent {
    Command(InternAction, u32),
    OpenThread(String),
    OpenDocument(InternFile),
    OpenPullRequest(String),
    /// The overview asks the host to start a thread for this Intern.
    NewThread,
    /// The overview's "View all" asks the host to switch to the Issues page.
    ShowIssues,
    /// A Needs you row asks the host to open this decision's answer form.
    OpenDecision(String),
}
/// How an Intern thread is doing, as the host sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadState {
    Working,
    NeedsYou,
    Failed,
    /// Its chat exists, but no turn has run yet.
    NotStarted,
    /// Settled after running: done.
    Idle,
    /// Archived threads leave the overview.
    Archived,
}
pub struct IssuePanel {
    desktop: bool,
    intern: Intern,
    thread_titles: HashMap<String, String>,
    overview: bool,
    selected: Option<String>,
    needs_you_only: bool,
    collapsed: HashSet<String>,
    thread_states: HashMap<String, ThreadState>,
    /// Confirmed run state per chat (threads and the coordinator), for the
    /// line above the comment box. Absent means nothing is confirmed.
    run_states: HashMap<String, RunState>,
    /// The signed-in person's name, for their avatar on comments.
    user_name: Option<String>,
    menu: Option<&'static str>,
    editor: Option<Editor>,
    search: Option<Entity<TextInput>>,
    searching: bool,
    pending: bool,
    error: Option<String>,
    repository: Option<InternRepository>,
    files: Vec<InternFile>,
    activity_filter: u8,
    /// Expanded issue details, groups and long activity cards.
    expanded: HashSet<String>,
}
struct Editor {
    kind: EditorKind,
    fields: Vec<Entity<TextInput>>,
    create_id: String,
    /// What the new issue's owner and priority chips are set to.
    draft: InternIssueDetails,
    _submit: Vec<Subscription>,
}
/// One issue property edited in place.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Title,
    Description,
    DueDate,
    Labels,
    DoneCriteria,
    OutOfScope,
}
#[derive(Clone)]
enum EditorKind {
    Create,
    Field(String, Field),
    Comment(String),
    /// Issue, then the activity entry being answered.
    Reply(String, String),
    PullRequest(String),
    Delegate(String),
}
impl EditorKind {
    /// Inline editors render inside the issue page instead of replacing it.
    fn inline(&self) -> bool {
        matches!(self, Self::Field(..) | Self::Comment(_) | Self::Reply(..))
    }
}
impl EventEmitter<IssueEvent> for IssuePanel {}
impl IssuePanel {
    pub fn desktop(intern: Intern, overview: bool) -> Self {
        Self {
            desktop: true,
            ..Self::new(intern, overview)
        }
    }

    pub fn new(intern: Intern, overview: bool) -> Self {
        Self {
            desktop: false,
            intern,
            thread_titles: HashMap::new(),
            overview,
            selected: None,
            needs_you_only: false,
            thread_states: HashMap::new(),
            run_states: HashMap::new(),
            user_name: None,
            collapsed: ["Done".to_owned(), "Canceled".to_owned()]
                .into_iter()
                .collect(),
            menu: None,
            editor: None,
            search: None,
            searching: false,
            pending: false,
            error: None,
            repository: None,
            files: vec![],
            activity_filter: 0,
            expanded: HashSet::new(),
        }
    }
    pub fn sync(&mut self, intern: Intern, overview: bool, pending: bool, cx: &mut Context<Self>) {
        if self.intern != intern || self.overview != overview || self.pending != pending {
            // Tab switches reset the page through `show_list`; only a
            // different Intern drops the open issue here, so "Answer" in
            // the Threads page's Needs you list can open an issue.
            if self.intern.id != intern.id {
                self.selected = None;
                self.editor = None;
                self.menu = None;
            } else if self.overview != overview {
                self.menu = None;
            }
            self.intern = intern;
            self.overview = overview;
            self.pending = pending;
            cx.notify();
        }
    }
    pub fn intern_id(&self) -> &str {
        &self.intern.id
    }
    pub fn selected_code(&self) -> Option<String> {
        self.selected
            .as_ref()
            .and_then(|id| self.intern.issues.iter().find(|i| i.id == *id))
            .map(InternIssue::code)
    }
    /// The issue on show, by id. Hosts that open issues as tabs follow it.
    pub fn selected_id(&self) -> Option<&str> {
        self.selected.as_deref()
    }
    pub fn show_issue(&mut self, id: String, cx: &mut Context<Self>) {
        self.selected = Some(id);
        self.editor = None;
        self.menu = None;
        cx.notify();
    }
    pub fn show_list(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        self.editor = None;
        self.menu = None;
        cx.notify();
    }
    pub fn files(&mut self, files: Vec<InternFile>, cx: &mut Context<Self>) {
        if self.files != files {
            self.files = files;
            cx.notify();
        }
    }
    pub fn thread_titles(&mut self, titles: HashMap<String, String>, cx: &mut Context<Self>) {
        if self.thread_titles != titles {
            self.thread_titles = titles;
            cx.notify();
        }
    }
    pub fn thread_states(&mut self, states: HashMap<String, ThreadState>, cx: &mut Context<Self>) {
        if self.thread_states != states {
            self.thread_states = states;
            cx.notify();
        }
    }
    pub fn run_states(&mut self, states: HashMap<String, RunState>, cx: &mut Context<Self>) {
        if self.run_states != states {
            self.run_states = states;
            cx.notify();
        }
    }
    pub fn user_name(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        if self.user_name != name {
            self.user_name = name;
            cx.notify();
        }
    }
    fn thread_state(&self, id: &str) -> ThreadState {
        self.thread_states
            .get(id)
            .copied()
            .unwrap_or(ThreadState::Idle)
    }
    /// The owner's picture: you, this Intern's face (also for its threads),
    /// or an empty ring.
    fn owner_avatar(&self, owner: Option<&InternIssueOwner>, size: f32) -> Div {
        match owner {
            Some(InternIssueOwner::User) => {
                person_avatar(self.user_name.as_deref().unwrap_or("You"), size)
            }
            Some(InternIssueOwner::Intern | InternIssueOwner::Thread { .. }) => {
                intern_face(&self.avatar(), size)
            }
            None => unassigned_avatar(size),
        }
    }
    fn owner_name(&self, owner: Option<&InternIssueOwner>) -> String {
        match owner {
            Some(InternIssueOwner::User) => "You".into(),
            Some(InternIssueOwner::Intern) => self.intern.config.name.clone(),
            Some(InternIssueOwner::Thread { chat_id }) => self.thread_title(chat_id),
            None => "No owner".into(),
        }
    }
    fn avatar(&self) -> InternFace {
        InternFace::of(&self.intern)
    }
    /// A thread's name, the same everywhere: `CODE · issue title`, else its
    /// conversation's title, else its objective.
    fn thread_title(&self, id: &str) -> String {
        let label = if self.desktop {
            desktop_thread_label
        } else {
            thread_label
        };
        label(
            &self.intern,
            id,
            self.thread_titles.get(id).map(String::as_str),
        )
    }
    pub fn failed(&mut self, message: String, cx: &mut Context<Self>) {
        self.error = Some(message);
        self.pending = false;
        cx.notify();
    }
    pub fn selected_status(&self) -> Option<InternIssueStatus> {
        self.selected
            .as_ref()
            .and_then(|id| self.intern.issues.iter().find(|i| i.id == *id))
            .map(|i| i.details.status)
    }
    fn emit(&mut self, action: InternAction, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.error = None;
        cx.emit(IssueEvent::Command(action, self.intern.revision));
        cx.notify();
    }
    fn open(&mut self, kind: EditorKind, window: &mut Window, cx: &mut Context<Self>) {
        let issue_id = match &kind {
            EditorKind::Create => None,
            EditorKind::Field(id, _)
            | EditorKind::Comment(id)
            | EditorKind::Reply(id, _)
            | EditorKind::PullRequest(id)
            | EditorKind::Delegate(id) => Some(id),
        };
        let issue = issue_id.and_then(|id| self.intern.issues.iter().find(|i| i.id == *id));
        let fields: Vec<(&str, String, bool)> = match &kind {
            EditorKind::Create => vec![
                (
                    if self.desktop {
                        "Task title"
                    } else {
                        "Issue title"
                    },
                    String::new(),
                    false,
                ),
                ("Add details…", String::new(), true),
            ],
            EditorKind::Field(_, field) => {
                let Some(i) = issue else {
                    return;
                };
                vec![match field {
                    Field::Title => ("Issue title", i.details.title.clone(), false),
                    Field::Description => {
                        ("Add a description…", i.details.description.clone(), true)
                    }
                    Field::DueDate => (
                        "YYYY-MM-DD",
                        i.details.due_date.clone().unwrap_or_default(),
                        false,
                    ),
                    Field::Labels => ("bug, ux", i.details.labels.join(", "), false),
                    Field::DoneCriteria => (
                        "What must be true for this to be done…",
                        i.details.done_criteria.clone(),
                        true,
                    ),
                    Field::OutOfScope => (
                        "What this issue leaves alone…",
                        i.details.out_of_scope.clone(),
                        true,
                    ),
                }]
            }
            EditorKind::Comment(_) => vec![("Leave a comment…", String::new(), true)],
            EditorKind::Reply(..) => vec![("Reply…", String::new(), true)],
            EditorKind::PullRequest(_) => vec![
                (
                    "https://github.com/owner/repository/pull/123",
                    String::new(),
                    false,
                ),
                ("Pull request title", String::new(), false),
            ],
            EditorKind::Delegate(_) => vec![
                (
                    "Assignment",
                    issue
                        .map(|i| format!("{}\n\n{}", i.details.title, i.details.description))
                        .unwrap_or_default(),
                    true,
                ),
                ("Base branch", "HEAD".into(), false),
            ],
        };
        let inputs: Vec<_> = fields
            .into_iter()
            .map(|(label, value, multi)| {
                let title = matches!(kind, EditorKind::Field(_, Field::Title));
                let create = matches!(kind, EditorKind::Create);
                let input = cx.new(|cx| {
                    if multi && create {
                        // Details are prose: Enter starts a new line.
                        TextInput::script(label, window, cx).proportional()
                    } else if multi {
                        TextInput::multiline(label, window, cx)
                    } else if create {
                        TextInput::new(label, window, cx).with_single_line_metrics(16., 22.)
                    } else if title {
                        // The title edits at the size it reads at.
                        TextInput::new(label, window, cx).with_single_line_metrics(20., 25.)
                    } else {
                        TextInput::new(label, window, cx)
                    }
                });
                input.update(cx, |i, cx| i.set_value(value, cx));
                input
            })
            .collect();
        if let Some(first) = inputs.first() {
            first.update(cx, |i, cx| i.focus(cx));
        }
        // Inline fields save on Enter (Shift+Enter keeps a newline). A new
        // issue is created from its title, or from its details with the
        // platform modifier.
        let create = matches!(kind, EditorKind::Create);
        let mut submit: Vec<_> = inputs
            .iter()
            .enumerate()
            .filter(|(index, _)| create || (kind.inline() && *index == 0))
            .map(|(index, input)| {
                cx.subscribe(
                    input,
                    move |this, _, event: &crate::input::Submitted, cx| {
                        if !create || index == 0 || event.secondary {
                            this.submit(cx)
                        }
                    },
                )
            })
            .collect();
        // Create follows whether there is a title yet.
        if let Some(title) = inputs.first().filter(|_| create) {
            submit.push(cx.observe(title, |_, _, cx| cx.notify()));
        }
        self.editor = Some(Editor {
            kind,
            fields: inputs,
            create_id: uuid::Uuid::new_v4().to_string(),
            draft: Default::default(),
            _submit: submit,
        });
        self.menu = None;
        self.error = None;
        cx.notify();
    }
    fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else {
            return;
        };
        let values: Vec<_> = editor.fields.iter().map(|i| i.read(cx).value(cx)).collect();
        let kind = editor.kind.clone();
        let action = match kind {
            EditorKind::Create => {
                if values[0].trim().is_empty() || self.pending {
                    return;
                }
                let id = editor.create_id.clone();
                self.selected = Some(id.clone());
                InternAction::CreateIssue {
                    issue_id: id,
                    details: InternIssueDetails {
                        title: values[0].trim().into(),
                        description: values[1].trim_end().into(),
                        ..editor.draft.clone()
                    },
                }
            }
            EditorKind::Field(id, field) => {
                let Some(issue) = self.intern.issues.iter().find(|i| i.id == id) else {
                    return;
                };
                let value = values[0].trim();
                let mut details = issue.details.clone();
                match field {
                    Field::Title => {
                        if value.is_empty() {
                            self.error = Some("Give the issue a title".into());
                            cx.notify();
                            return;
                        }
                        details.title = value.into();
                    }
                    Field::Description => details.description = values[0].trim_end().into(),
                    Field::DoneCriteria => details.done_criteria = values[0].trim_end().into(),
                    Field::OutOfScope => details.out_of_scope = values[0].trim_end().into(),
                    Field::DueDate => {
                        if !value.is_empty()
                            && chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d").is_err()
                        {
                            self.error = Some("Use a date like 2026-12-31".into());
                            cx.notify();
                            return;
                        }
                        details.due_date = (!value.is_empty()).then(|| value.into());
                    }
                    Field::Labels => {
                        details.labels = value
                            .split(',')
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                            .collect();
                    }
                }
                if details == issue.details {
                    // Nothing changed: just close the field.
                    self.editor = None;
                    cx.notify();
                    return;
                }
                InternAction::EditIssue {
                    issue_id: id,
                    details,
                }
            }
            EditorKind::Comment(_) | EditorKind::Reply(..) if values[0].trim().is_empty() => {
                return;
            }
            EditorKind::Comment(id) => InternAction::CommentIssue {
                issue_id: id,
                text: values[0].clone(),
                reply_to: None,
            },
            EditorKind::Reply(id, parent) => InternAction::CommentIssue {
                issue_id: id,
                text: values[0].clone(),
                reply_to: Some(parent),
            },
            EditorKind::PullRequest(id) => InternAction::LinkIssuePullRequest {
                issue_id: id,
                url: values[0].clone(),
                title: values[1].clone(),
            },
            EditorKind::Delegate(id) => {
                if !self
                    .intern
                    .issues
                    .iter()
                    .any(|i| i.id == id && i.details.assigned && !i.details.status.terminal())
                {
                    self.error =
                        Some("Assign and reopen this issue before starting a thread".into());
                    cx.notify();
                    return;
                }
                if self.intern.status != InternStatus::Active {
                    self.error =
                        Some("Resume this Intern from Threads before starting work".into());
                    cx.notify();
                    return;
                }
                let Some(repo) = self
                    .repository
                    .as_ref()
                    .filter(|r| self.intern.config.repositories.contains(r))
                    .or(self.intern.config.repositories.first())
                else {
                    self.error = Some("Add a repository to this Intern first".into());
                    cx.notify();
                    return;
                };
                InternAction::Delegate {
                    issue_id: Some(id),
                    worker: InternWorker {
                        chat_id: String::new(),
                        device_id: repo.device_id.clone(),
                        space_id: repo.space_id.clone(),
                        objective: values[0].clone(),
                        followups: 0,
                        queue_position: None,
                    },
                    model: self.intern.config.coordinator_model.clone(),
                    reasoning: None,
                    // Same fallback as the other delegation paths.
                    base: match values[1].trim() {
                        "" => "HEAD".into(),
                        base => base.into(),
                    },
                }
            }
        };
        // Keep the draft until the authoritative watch confirms its write.
        self.emit(action, cx);
    }
    fn issue_row(&self, issue: &InternIssue, cx: &mut Context<Self>) -> AnyElement {
        let id = issue.id.clone();
        let owner = issue.details.current_owner();
        let assignee = self.owner_name(owner.as_ref());
        // Its thread waits for a slot: show Queued, not a running status.
        let queued = self.intern.issue_queued_worker(issue).is_some();
        // The desktop row stays a status, a title and an age. It adds only
        // what is out of the ordinary: high priority, someone else's work,
        // or a thread that stopped.
        let raised = matches!(
            issue.details.priority,
            InternIssuePriority::Urgent | InternIssuePriority::High
        );
        let own = matches!(
            owner,
            None | Some(InternIssueOwner::Intern | InternIssueOwner::Thread { .. })
        );
        let stopped = self.desktop && !queued && !issue.details.status.terminal() && {
            issue.threads.iter().any(|thread| {
                thread_dot(&self.intern, thread, self.thread_state(thread)) == ThreadMark::Failed
            })
        };
        row()
            .id(SharedString::from(format!("issue-row-{id}")))
            .debug_selector({
                let id = id.clone();
                move || format!("issue-row-{id}")
            })
            .role(Role::Button)
            .aria_label(SharedString::from(format!(
                "{} {}",
                issue.code(),
                issue.details.title
            )))
            .w_full()
            .h(px(34.))
            .gap(px(10.))
            .px(px(10.))
            .rounded(px(6.))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(HOVER)))
            .when(!self.desktop, |d| {
                d.child(priority_icon(issue.details.priority))
            })
            .child(status_icon(if queued {
                InternIssueStatus::Todo
            } else {
                issue.details.status
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(SensitiveText::new(issue.details.title.clone())),
            )
            .when(queued, |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(px(11.5))
                        .text_color(rgb(MUTED))
                        .child("Queued"),
                )
            })
            .when(stopped, |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(px(11.5))
                        .text_color(rgb(MUTED))
                        .child(ThreadMark::Failed.label()),
                )
            })
            .when(self.desktop && raised, |d| {
                d.child(priority_icon(issue.details.priority))
            })
            .when_some(issue.pull_requests.first(), |d, pr| d.child(pr_badge(pr)))
            .when(!self.desktop || !own, |d| {
                d.child(
                    div()
                        .id(SharedString::from(format!("issue-row-assignee-{id}")))
                        .tip(assignee)
                        .child(self.owner_avatar(owner.as_ref(), 16.)),
                )
            })
            .child(
                div()
                    .w(px(30.))
                    .flex_none()
                    .flex()
                    .justify_end()
                    .text_size(px(11.5))
                    .text_color(rgb(FAINT))
                    .child(short_time(issue.updated_at)),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.selected = Some(id.clone());
                this.editor = None;
                this.menu = None;
                cx.notify();
            }))
            .into_any_element()
    }
    fn matches_query(&self, issue: &InternIssue, query: &str) -> bool {
        query.is_empty()
            || format!(
                "{} {} {}",
                issue.code(),
                issue.details.title,
                issue.details.description
            )
            .to_lowercase()
            .contains(query)
    }
    /// The Issues page: filter tabs, then issues grouped by status.
    fn list(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.overview {
            return self.overview_page(cx);
        }
        let mut body = column().gap(px(2.));
        let waiting = self
            .intern
            .issues
            .iter()
            .filter(|i| i.details.status == InternIssueStatus::NeedsYou)
            .count();
        let mut tabs = row().gap(px(2.));
        for (index, label, count) in [
            (0, "All", self.intern.issues.len()),
            (1, "Needs you", waiting),
        ] {
            let selected = (index == 1) == self.needs_you_only;
            tabs = tabs.child(
                button(format!("issues-filter-{index}"), "")
                    .aria_label(label)
                    .h(px(28.))
                    .py(px(0.))
                    .px(px(10.))
                    .gap(px(6.))
                    .text_size(px(12.5))
                    .when(selected, |d| d.bg(rgb(HOVER)).text_color(rgb(TEXT)))
                    .when(!selected, |d| d.text_color(rgb(MUTED)))
                    .when(index == 1, |d| {
                        d.child(self.owner_avatar(Some(&InternIssueOwner::User), 14.))
                    })
                    .child(label)
                    .child(
                        div()
                            .text_color(rgb(FAINT))
                            .text_size(px(11.5))
                            .child(count.to_string()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.needs_you_only = index == 1;
                        cx.notify();
                    })),
            );
        }
        let icon_button = |id: &'static str, label: &'static str, glyph: &'static str| {
            plain_button(id, "")
                .aria_label(label)
                .tip(label)
                .size(px(28.))
                .p(px(0.))
                .justify_center()
                .text_color(rgb(MUTED))
                .hover(|d| d.bg(rgb(HOVER)).text_color(rgb(TEXT)))
                .child(icon(glyph).size(px(14.)))
        };
        body = body.child(
            row()
                .pb(px(8.))
                .child(tabs)
                .child(div().flex_1())
                .child(
                    icon_button(
                        "issues-search",
                        if self.desktop {
                            "Search work"
                        } else {
                            "Search issues"
                        },
                        "magnifer",
                    )
                    .when(self.searching, |d| d.bg(rgb(HOVER)).text_color(rgb(TEXT)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.searching = !this.searching;
                        if this.searching {
                            if let Some(input) = &this.search {
                                input.update(cx, |i, cx| i.focus(cx));
                            }
                        }
                        cx.notify();
                    })),
                )
                .child(
                    icon_button(
                        "issues-create",
                        if self.desktop {
                            "New task"
                        } else {
                            "New issue"
                        },
                        "plus",
                    )
                    .on_click(cx.listener(|this, _, w, cx| this.open(EditorKind::Create, w, cx))),
                ),
        );
        if self.searching {
            if let Some(search) = &self.search {
                body = body.child(div().pb(px(8.)).child(input_box(search.clone(), 34.)));
            }
        }
        if self.intern.issues.is_empty() {
            return body
                .child(self.empty_state(
                    if self.desktop {"No tasks yet"}else{"No issues yet"},
                    if self.desktop {"Ask in chat or add a task here. You can follow each outcome as work progresses."}else{"Write down what needs doing and assign it to this Intern. It starts a thread for each issue and reports back here."},
                    false,
                    cx,
                ))
                .into_any_element();
        }
        let query = self
            .search
            .as_ref()
            .filter(|_| self.searching)
            .map(|i| i.read(cx).value(cx).to_lowercase())
            .unwrap_or_default();
        for status in InternIssueStatus::BOARD {
            if self.needs_you_only && status != InternIssueStatus::NeedsYou {
                continue;
            }
            let issues: Vec<_> = self
                .intern
                .issues
                .iter()
                .filter(|i| i.details.status == status && self.matches_query(i, &query))
                .collect();
            // Done and Canceled keep a header so finished work stays findable.
            if issues.is_empty() && !status.terminal() {
                continue;
            }
            let key = status.label().to_owned();
            let closed = self.collapsed.contains(&key);
            body = body.child(section(
                status,
                issues.len(),
                &key,
                closed,
                self.desktop,
                cx,
            ));
            if !closed {
                for i in issues {
                    body = body.child(self.issue_row(i, cx));
                }
            }
        }
        if self.needs_you_only && waiting == 0 {
            body = body.child(
                div()
                    .px(px(10.))
                    .py(px(20.))
                    .text_color(rgb(MUTED))
                    .child("Nothing needs you right now. When the Intern needs a decision, it hands the issue to you here."),
            );
        }
        body.when(self.desktop, |d| d.mx(px(-ROW_INSET)))
            .into_any_element()
    }
    /// A calm placeholder with the next step as a button.
    fn empty_state(
        &self,
        title: &'static str,
        body: &'static str,
        with_thread: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        if self.desktop && with_thread {
            let action = |id: &'static str, glyph: &'static str, label: &'static str| {
                button(id, "")
                    .aria_label(label)
                    .flex_1()
                    .justify_center()
                    .h(px(32.))
                    .gap(px(6.))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .text_size(px(12.5))
                    .child(icon(glyph).size(px(13.)))
                    .child(label)
            };
            return row()
                .gap(px(8.))
                .child(
                    action("empty-new-issue", "plus", "New task").on_click(
                        cx.listener(|this, _, w, cx| this.open(EditorKind::Create, w, cx)),
                    ),
                )
                .child(
                    action("empty-new-thread", "chat-round-line", "New thread")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(IssueEvent::NewThread))),
                );
        }
        column()
            .items_center()
            .gap(px(6.))
            .px(px(24.))
            .py(px(36.))
            .rounded(px(10.))
            .border_1()
            .border_dashed()
            .border_color(rgb(0x2a2a2a))
            .child(intern_face(&self.avatar(), 36.).mb(px(6.)))
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(TEXT))
                    .child(title),
            )
            .child(
                div()
                    .max_w(px(320.))
                    .text_center()
                    .text_size(px(12.5))
                    .line_height(px(18.))
                    .text_color(rgb(MUTED))
                    .child(body),
            )
            .child(
                row()
                    .gap(px(8.))
                    .pt(px(10.))
                    .child(
                        plain_button("empty-new-issue", "")
                            .aria_label(if self.desktop {
                                "New task"
                            } else {
                                "New issue"
                            })
                            .h(px(28.))
                            .px(px(12.))
                            .py(px(0.))
                            .gap(px(6.))
                            .bg(rgb(0xe8e9e7))
                            .text_color(rgb(0x111111))
                            .hover(|d| d.bg(rgb(0xebebeb)))
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .child(icon("plus").size(px(12.)).text_color(rgb(0x111111)))
                            .child(if self.desktop {
                                "New task"
                            } else {
                                "New issue"
                            })
                            .on_click(
                                cx.listener(|this, _, w, cx| this.open(EditorKind::Create, w, cx)),
                            ),
                    )
                    .when(with_thread, |d| {
                        d.child(
                            button("empty-new-thread", "")
                                .aria_label("New thread")
                                .h(px(28.))
                                .px(px(12.))
                                .py(px(0.))
                                .gap(px(6.))
                                .border_1()
                                .border_color(rgb(BORDER))
                                .text_size(px(12.5))
                                .child(icon("chat-round-line").size(px(12.)))
                                .child("New thread")
                                .on_click(
                                    cx.listener(|_, _, _, cx| cx.emit(IssueEvent::NewThread)),
                                ),
                        )
                    }),
            )
    }
    /// The key `collapsed` holds while an Overview section is folded.
    fn overview_key(title: &str) -> String {
        format!("overview:{title}")
    }
    /// Whether the Overview section `title` is folded.
    pub fn overview_collapsed(&self, title: &str) -> bool {
        self.collapsed.contains(&Self::overview_key(title))
    }
    /// Folds or unfolds the Overview section `title`.
    pub fn toggle_overview_section(&mut self, title: &str, cx: &mut Context<Self>) {
        let key = Self::overview_key(title);
        if !self.collapsed.remove(&key) {
            self.collapsed.insert(key);
        }
        cx.notify();
    }
    /// A section of the overview: a grey rounded bar with its title, count
    /// and a chevron that folds it, plus an optional trailing action. The
    /// rows follow unless it is folded; `rows` is only called when open.
    fn block(
        &self,
        title: &'static str,
        count: usize,
        action: Option<AnyElement>,
        cx: &mut Context<Self>,
        rows: impl FnOnce(&Self, Div, &mut Context<Self>) -> Div,
    ) -> Div {
        let closed = self.overview_collapsed(title);
        let slug = title.to_lowercase().replace(' ', "-");
        let header = row()
            .w_full()
            .rounded(px(7.))
            .map(|d| {
                if self.desktop {
                    d.h(px(28.))
                } else {
                    d.h(px(32.)).pr(px(6.)).bg(rgb(0x1c1c1c))
                }
            })
            .child(
                row()
                    .id(SharedString::from(format!("overview-section-{slug}")))
                    .debug_selector({
                        let slug = slug.clone();
                        move || format!("overview-section-{slug}")
                    })
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!("{title} {count}")))
                    .aria_expanded(!closed)
                    .flex_1()
                    .h_full()
                    .pl(px(if self.desktop { 0. } else { 10. }))
                    .gap(px(7.))
                    .cursor_pointer()
                    .text_size(px(12.5))
                    .child(
                        div()
                            .text_color(rgb(if self.desktop { HEADING } else { 0xc9ccc8 }))
                            .child(title),
                    )
                    .child(
                        div()
                            .debug_selector(move || {
                                format!("overview-section-{slug}-count-{count}")
                            })
                            .text_color(rgb(FAINT))
                            .child(count.to_string()),
                    )
                    .child(
                        icon(if closed {
                            "alt-arrow-right"
                        } else {
                            "alt-arrow-down"
                        })
                        .size(px(11.))
                        .text_color(rgb(FAINT)),
                    )
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.toggle_overview_section(title, cx)),
                    ),
            )
            .children(action);
        let list = column().gap(px(2.));
        if closed {
            return list.child(header);
        }
        if self.desktop {
            // Titles and rows share the panel's left edge; a row's hover
            // reaches past it.
            let rows = rows(self, column().gap(px(2.)).mx(px(-ROW_INSET)), cx);
            return list.child(header).child(rows);
        }
        rows(self, list.child(header), cx)
    }
    /// A Needs you row: its glyph, the title, then `CODE · for <person>`,
    /// with priority and age on the right. Opens the issue or decision.
    fn needs_you_row(&self, item: NeedsYouRow<'_>, cx: &mut Context<Self>) -> AnyElement {
        let key = item.key();
        let (glyph, title, code, owner, priority, age) = match item {
            NeedsYouRow::Issue(issue) => (
                status_icon(InternIssueStatus::NeedsYou),
                issue.details.title.clone(),
                issue.code(),
                issue.details.current_owner(),
                Some(issue.details.priority),
                Some(short_time(issue.updated_at)),
            ),
            NeedsYouRow::Decision(decision) => (
                div()
                    .size(px(12.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        icon("info-circle")
                            .size(px(13.))
                            .text_color(rgb(status_color(InternIssueStatus::NeedsYou))),
                    ),
                decision.question.clone(),
                "Decision".to_owned(),
                Some(InternIssueOwner::User),
                None,
                None,
            ),
        };
        let person = match &owner {
            Some(InternIssueOwner::User) => self.user_name.clone().unwrap_or_else(|| "you".into()),
            other => self.owner_name(other.as_ref()),
        };
        // Everything here waits on the reader, so the desktop row shows the
        // question itself instead of repeating who it is for.
        let question = match item {
            NeedsYouRow::Issue(issue) if self.desktop => issue
                .activity
                .iter()
                .rev()
                .find(|a| a.kind == "question")
                .map(|a| a.text.split_whitespace().collect::<Vec<_>>().join(" "))
                .filter(|text| !text.is_empty()),
            _ => None,
        };
        let desktop = self.desktop;
        let priority = priority.filter(|_| !desktop);
        let selector = format!("overview-needs-you-{key}");
        row()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .role(Role::Button)
            .aria_label(SharedString::from(format!("{code} {title}")))
            .w_full()
            .items_start()
            .gap(px(10.))
            .px(px(10.))
            .py(px(7.))
            .rounded(px(6.))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(HOVER)))
            .child(div().pt(px(4.5)).child(glyph))
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        div()
                            .truncate()
                            .text_color(rgb(TEXT))
                            .child(SensitiveText::new(title)),
                    )
                    .when_some(question, |d, question| {
                        d.child(
                            div()
                                .truncate()
                                .text_size(px(11.5))
                                .text_color(rgb(MUTED))
                                .child(SensitiveText::new(question)),
                        )
                    })
                    .when(!desktop, |d| {
                        d.child(
                            row()
                                .gap(px(5.))
                                .min_w_0()
                                .text_size(px(11.5))
                                .text_color(rgb(MUTED))
                                .child(div().flex_none().child(format!("{code} · for")))
                                .child(self.owner_avatar(owner.as_ref(), 13.).flex_none())
                                .child(div().truncate().child(SensitiveText::new(person))),
                        )
                    }),
            )
            .child(
                column()
                    .flex_none()
                    .items_end()
                    .gap(px(4.))
                    .pt(px(1.))
                    .children(priority.map(priority_icon))
                    .children(
                        age.map(|age| div().text_size(px(11.5)).text_color(rgb(FAINT)).child(age)),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(id) = key.strip_prefix("issue-") {
                    this.selected = Some(id.to_owned());
                    this.editor = None;
                    this.menu = None;
                    cx.notify();
                } else if let Some(id) = key.strip_prefix("decision-") {
                    cx.emit(IssueEvent::OpenDecision(id.to_owned()));
                }
            }))
            .into_any_element()
    }
    fn link(&self, id: &'static str, label: &'static str) -> Stateful<Div> {
        plain_button(id, label)
            .h(px(22.))
            .py(px(0.))
            .px(px(6.))
            .text_size(px(12.))
            .text_color(rgb(MUTED))
            .hover(|d| d.bg(rgb(HOVER)).text_color(rgb(TEXT)))
    }
    /// The overview: what waits on the user first, then open work, live
    /// threads, pull requests and documents. Each section folds from its
    /// header; empty ones are left out instead of showing a zero.
    fn overview_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let needs_you = overview_needs_you(&self.intern);
        let open = open_issues(&self.intern.issues);
        let finished = self
            .intern
            .issues
            .iter()
            .filter(|i| i.details.status.terminal())
            .count();
        let threads = ordered_intern_threads(
            self.intern.workers.iter().filter(|w| {
                // On desktop a thread working on open work is that row above.
                let listed =
                    self.desktop
                        && self.intern.issues.iter().any(|i| {
                            !i.details.status.terminal() && i.threads.contains(&w.chat_id)
                        });
                !listed
                    && overview_thread_shown(thread_dot(
                        &self.intern,
                        &w.chat_id,
                        self.thread_state(&w.chat_id),
                    ))
            }),
            |w| match self.thread_state(&w.chat_id) {
                ThreadState::Working => ThreadRank::Working,
                ThreadState::NeedsYou | ThreadState::Failed => ThreadRank::NeedsYou,
                ThreadState::NotStarted | ThreadState::Idle | ThreadState::Archived => {
                    ThreadRank::Idle
                }
            },
        );
        let prs: Vec<_> = self
            .intern
            .issues
            .iter()
            .filter(|i| !i.details.status.terminal())
            .flat_map(|i| i.pull_requests.iter())
            .collect();
        let files: Vec<_> = self
            .files
            .iter()
            .filter(|f| {
                (f.path != "INSTRUCTIONS.md" || f.version > 1) && !f.content.trim().is_empty()
            })
            .collect();
        let mut body = column().gap(px(14.));
        if needs_you.is_empty() && open.is_empty() && threads.is_empty() {
            body = body.child(self.empty_state(
                if finished > 0 { "All caught up" } else { "Nothing on the board yet" },
                if finished > 0 {
                    "Every issue is done. Add the next one, or start a thread for something quick."
                } else {
                    "Add an issue for this Intern to pick up, or start a thread for something quick."
                },
                true,
                cx,
            ));
        }
        if !needs_you.is_empty() {
            let count = needs_you.len();
            body = body.child(
                self.block("Needs you", count, None, cx, |this, mut list, cx| {
                    for item in needs_you {
                        list = list.child(this.needs_you_row(item, cx));
                    }
                    list
                }),
            );
        }
        if !open.is_empty() {
            const SHOWN: usize = 8;
            let more = open.len() > SHOWN;
            let waiting = self.intern.issues.len() - open.len() - finished;
            let action = row()
                .gap(px(2.))
                .when(more || finished > 0 || waiting > 0, |d| {
                    d.child(
                        self.link("overview-all-issues", "View all")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(IssueEvent::ShowIssues))),
                    )
                })
                .child(
                    plain_button("overview-new-issue", "")
                        .aria_label(if self.desktop {
                            "New task"
                        } else {
                            "New issue"
                        })
                        .tip(if self.desktop {
                            "New task"
                        } else {
                            "New issue"
                        })
                        .size(px(22.))
                        .p(px(0.))
                        .justify_center()
                        .text_color(rgb(MUTED))
                        .hover(|d| d.bg(rgb(HOVER)).text_color(rgb(TEXT)))
                        .child(icon("plus").size(px(12.)))
                        .on_click(
                            cx.listener(|this, _, w, cx| this.open(EditorKind::Create, w, cx)),
                        ),
                )
                .into_any_element();
            let count = open.len();
            body = body.child(self.block(
                if self.desktop { "Work" } else { "Open issues" },
                count,
                Some(action),
                cx,
                |this, mut list, cx| {
                    for issue in open.into_iter().take(SHOWN) {
                        list = list.child(this.issue_row(issue, cx));
                    }
                    list
                },
            ));
        }
        if !threads.is_empty() {
            let count = threads.len();
            body = body.child(
                self.block("Threads", count, None, cx, |this, mut list, cx| {
                    for worker in threads {
                        list = list.child(this.overview_thread_row(&worker.chat_id, cx));
                    }
                    list
                }),
            );
        }
        if !prs.is_empty() {
            let count = prs.len();
            body = body.child(
                self.block("Pull requests", count, None, cx, |_, mut list, cx| {
                    for pr in prs {
                        let url = pr.url.clone();
                        list = list.child(
                            row()
                                .id(SharedString::from(format!("overview-pr-{url}")))
                                .h(px(34.))
                                .gap(px(10.))
                                .px(px(10.))
                                .rounded(px(6.))
                                .cursor_pointer()
                                .hover(|d| d.bg(rgb(HOVER)))
                                .child(icon("git-branch").size(px(13.)).text_color(rgb(0xd9bf60)))
                                .child(div().flex_1().min_w_0().truncate().child(pr_title(pr)))
                                .child(
                                    div()
                                        .flex_none()
                                        .text_size(px(11.5))
                                        .text_color(rgb(FAINT))
                                        .child(pr_label(pr)),
                                )
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(IssueEvent::OpenPullRequest(url.clone()))
                                })),
                        );
                    }
                    list
                }),
            );
        }
        // Desktop has a dedicated Drive tab adjacent to the overview.
        if !self.desktop && !files.is_empty() {
            let count = files.len();
            body = body.child(self.block("Drive", count, None, cx, |_, mut list, cx| {
                for file in files {
                    let f = file.clone();
                    let preview = file
                        .content
                        .lines()
                        .map(|l| l.trim_start_matches('#').trim())
                        .find(|l| !l.is_empty())
                        .unwrap_or_default()
                        .to_owned();
                    list = list.child(
                        row()
                            .id(SharedString::from(format!("issue-document-{}", file.path)))
                            .debug_selector({
                                let path = file.path.clone();
                                move || format!("issue-document-{path}")
                            })
                            .h(px(34.))
                            .gap(px(10.))
                            .px(px(10.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(|d| d.bg(rgb(HOVER)))
                            .child(icon("document").size(px(13.)).text_color(rgb(MUTED)))
                            .child(
                                div()
                                    .flex_none()
                                    .child(SensitiveText::new(file.path.clone())),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(rgb(FAINT))
                                    .child(SensitiveText::new(preview)),
                            )
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(IssueEvent::OpenDocument(f.clone()))
                            })),
                    );
                }
                list
            }));
        }
        body.into_any_element()
    }
    /// A live thread in the Overview: its shared mark and name, the issue
    /// codes it works on, and its state.
    fn overview_thread_row(&self, id: &str, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = id.to_owned();
        let state = self.thread_state(&id);
        let primary = self
            .desktop
            .then(|| zuse_protocol::presentation::intern_threads::thread_issue(&self.intern, &id))
            .flatten();
        let codes = self
            .intern
            .issues
            .iter()
            .filter(|i| i.threads.contains(&id) && primary.is_none_or(|p| p.id != i.id))
            .map(InternIssue::code)
            .collect::<Vec<_>>()
            .join(", ");
        let mark = thread_dot(&self.intern, &id, state);
        let label = mark.label();
        row()
            .id(SharedString::from(format!("overview-thread-{id}")))
            .debug_selector({
                let id = id.clone();
                move || format!("overview-thread-{id}")
            })
            .h(px(34.))
            .gap(px(10.))
            .px(px(10.))
            .rounded(px(6.))
            .cursor_pointer()
            .hover(|d| d.bg(rgb(HOVER)))
            .child(thread_mark_icon(format!("overview-thread-mark-{id}"), mark))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(SensitiveText::new(self.thread_title(&id))),
            )
            .when(!codes.is_empty(), |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(px(11.5))
                        .text_color(rgb(FAINT))
                        .child(codes),
                )
            })
            .child(
                div()
                    .flex_none()
                    .text_size(px(11.5))
                    .text_color(rgb(MUTED))
                    .child(label),
            )
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(IssueEvent::OpenThread(id.clone()))))
    }
    fn detail(&self, issue: &InternIssue, cx: &mut Context<Self>) -> AnyElement {
        // Nothing floats above the title: linked threads live in the Thread row.
        let mut body = column()
            .debug_selector(|| "issue-detail".into())
            .gap(px(8.))
            .pt(px(10.));
        let edit = issue.id.clone();
        // Click the title to edit it in place.
        let title = match self.editing(&issue.id, Field::Title) {
            Some(input) => inline_field(input, true, false, cx).into_any_element(),
            None => div()
                .id("issue-title")
                .debug_selector(|| "issue-title".into())
                .role(Role::Button)
                .aria_label("Edit title")
                .mx(px(-6.))
                .px(px(6.))
                .rounded(px(6.))
                .cursor_text()
                .hover(|d| d.bg(rgb(0x181818)))
                .text_size(px(20.))
                .line_height(px(25.))
                .font_weight(FontWeight::MEDIUM)
                .child(SensitiveText::new(issue.details.title.clone()))
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.open(EditorKind::Field(edit.clone(), Field::Title), w, cx)
                }))
                .into_any_element(),
        };
        body = body.child(
            column().gap(px(8.)).child(title).child(
                div()
                    .text_color(rgb(MUTED))
                    .text_size(px(12.))
                    .child(format!(
                        "{}  |  {}",
                        issue.code(),
                        relative_time(issue.created_at)
                    )),
            ),
        );
        let details_key = format!("details:{}", issue.id);
        let expanded = !self.desktop || self.expanded.contains(&details_key);
        let mut properties = column()
            .gap(px(0.))
            .mt(px(if self.desktop { 4. } else { 18. }));
        for (glyph, label, value, menu) in [
            (
                "clock-circle",
                "Status",
                self.intern.issue_status_label(issue).to_owned(),
                "status",
            ),
            (
                "star",
                "Priority",
                issue.details.priority.label().to_owned(),
                "priority",
            ),
            (
                "calendar",
                "Due date",
                issue
                    .details
                    .due_date
                    .clone()
                    .unwrap_or_else(|| "No due date".into()),
                "due",
            ),
            (
                "bot",
                "Owner",
                self.owner_name(issue.details.current_owner().as_ref()),
                "assignee",
            ),
            (
                "tag",
                "Labels",
                if issue.details.labels.is_empty() {
                    "No labels".into()
                } else {
                    issue.details.labels.join(", ")
                },
                "labels",
            ),
        ] {
            let id = issue.id.clone();
            if !expanded && menu != "status" {
                continue;
            }
            let field = match menu {
                "due" => Some(Field::DueDate),
                "labels" => Some(Field::Labels),
                _ => None,
            };
            let inline = field.and_then(|f| self.editing(&issue.id, f));
            let mut content = row().min_w_0().gap(px(6.));
            if menu == "status" {
                content = content.child(status_icon(issue.details.status));
            }
            if menu == "priority" {
                content = content.child(priority_icon(issue.details.priority));
            }
            if menu == "assignee" {
                content =
                    content.child(self.owner_avatar(issue.details.current_owner().as_ref(), 16.));
            }
            content = content
                .child(
                    div()
                        .truncate()
                        .when(value.starts_with("No "), |d| d.text_color(rgb(0x898989)))
                        .child(SensitiveText::new(value.clone())),
                )
                .child(icon("alt-arrow-down").size(px(10.)).text_color(rgb(MUTED)));
            let mut property = row()
                .relative()
                .min_h(px(28.))
                .gap(px(8.))
                .text_size(px(12.))
                .line_height(px(18.))
                .child(if menu == "status" {
                    status_icon(InternIssueStatus::Todo).into_any_element()
                } else {
                    icon(glyph)
                        .size(px(12.))
                        .text_color(rgb(MUTED))
                        .into_any_element()
                })
                .child(
                    div()
                        .w(px(84.))
                        .flex_none()
                        .text_color(rgb(MUTED))
                        .child(label),
                )
                .child(match inline {
                    Some(input) => div()
                        .flex_1()
                        .min_w_0()
                        .child(inline_field(input, false, false, cx))
                        .into_any_element(),
                    None => button(format!("issue-property-{label}"), "")
                        .aria_label(SharedString::from(format!("{label}: {value}")))
                        .flex_1()
                        .min_w_0()
                        .py(px(4.))
                        .child(content)
                        .on_click(cx.listener(move |this, _, w, cx| {
                            if let Some(field) = field {
                                this.open(EditorKind::Field(id.clone(), field), w, cx);
                            } else {
                                this.menu = if this.menu == Some(menu) {
                                    None
                                } else {
                                    Some(menu)
                                };
                                cx.notify();
                            }
                        }))
                        .into_any_element(),
                });
            if self.menu == Some(menu) && field.is_none() {
                let mut options = menu_card(format!("issue-menu-{menu}"), 220.).on_mouse_down_out(
                    cx.listener(|this, _, _, cx| {
                        this.menu = None;
                        cx.notify();
                    }),
                );
                // Owners: nobody, you, the Intern, then threads on this issue.
                let owners: Vec<Option<InternIssueOwner>> = [
                    None,
                    Some(InternIssueOwner::User),
                    Some(InternIssueOwner::Intern),
                ]
                .into_iter()
                .chain(
                    issue
                        .threads
                        .iter()
                        .filter(|id| self.intern.workers.iter().any(|w| w.chat_id == **id))
                        .map(|id| {
                            Some(InternIssueOwner::Thread {
                                chat_id: id.clone(),
                            })
                        }),
                )
                .collect();
                let count = match menu {
                    "status" => InternIssueStatus::ALL.len(),
                    "priority" => InternIssuePriority::ALL.len(),
                    _ => owners.len(),
                };
                for index in 0..count {
                    let mut details = issue.details.clone();
                    let (lead, label): (AnyElement, String) = match menu {
                        "status" => {
                            let status = InternIssueStatus::ALL[index];
                            details.status = status;
                            (
                                status_icon(status).into_any_element(),
                                status.label().into(),
                            )
                        }
                        "priority" => {
                            let priority = InternIssuePriority::ALL[index];
                            details.priority = priority;
                            (
                                priority_icon(priority).into_any_element(),
                                priority.label().into(),
                            )
                        }
                        _ => {
                            let owner = owners[index].clone();
                            details.assigned = matches!(
                                owner,
                                Some(InternIssueOwner::Intern | InternIssueOwner::Thread { .. })
                            );
                            details.owner = owner.clone();
                            (
                                self.owner_avatar(owner.as_ref(), 18.).into_any_element(),
                                self.owner_name(owner.as_ref()),
                            )
                        }
                    };
                    let current = if menu == "assignee" {
                        details.current_owner() == issue.details.current_owner()
                    } else {
                        details == issue.details
                    };
                    let id = issue.id.clone();
                    options = options.child(
                        menu_option(format!("issue-option-{menu}-{index}"), lead, label, current)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.menu = None;
                                if current {
                                    cx.notify();
                                    return;
                                }
                                this.emit(
                                    InternAction::EditIssue {
                                        issue_id: id.clone(),
                                        details: details.clone(),
                                    },
                                    cx,
                                );
                            })),
                    );
                }
                property = property.child(deferred(options).priority(3));
            }
            properties = properties.child(property);
        }
        body = body.child(properties);
        let mut links = column().gap(px(0.));
        for (label, glyph, kind) in [
            ("Pull request", "git-branch", 0),
            ("Thread", "chat-round-line", 1),
            ("Relations", "link", 2),
        ] {
            if !expanded
                && match kind {
                    0 => issue.pull_requests.is_empty(),
                    1 => issue.threads.is_empty(),
                    _ => issue.details.relations.is_empty(),
                }
            {
                continue;
            }
            let mut values = column().flex_1().min_w_0().gap(px(0.));
            if kind == 0 {
                for pr in &issue.pull_requests {
                    let url = pr.url.clone();
                    let remove = InternAction::UnlinkIssuePullRequest {
                        issue_id: issue.id.clone(),
                        url: pr.url.clone(),
                    };
                    values = values.child(
                        row()
                            .gap(px(2.))
                            .child(
                                button(format!("issue-pr-{url}"), "")
                                    .aria_label(SharedString::from(format!(
                                        "Open pull request {}",
                                        pr.title
                                    )))
                                    .flex_1()
                                    .min_w_0()
                                    .py(px(4.))
                                    .child(
                                        row()
                                            .gap(px(6.))
                                            .min_w_0()
                                            .child(
                                                icon("git-branch")
                                                    .size(px(13.))
                                                    .text_color(rgb(0xd9bf60)),
                                            )
                                            .child(
                                                div()
                                                    .text_color(rgb(MUTED))
                                                    .flex_none()
                                                    .child(pr_label(pr)),
                                            )
                                            .child(div().truncate().child(pr_title(pr))),
                                    )
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(IssueEvent::OpenPullRequest(url.clone()))
                                    })),
                            )
                            .when(expanded, |r| {
                                r.child(remove_link(
                                    format!("unlink-pr-{}", pr.url),
                                    "Unlink pull request",
                                    remove,
                                    cx,
                                ))
                            }),
                    );
                }
            }
            if kind == 1 {
                for chat in &issue.threads {
                    let id = chat.clone();
                    let name = if self.desktop && issue.threads.len() == 1 {
                        "Open thread".to_owned()
                    } else {
                        self.thread_title(&id)
                    };
                    values = values.child(
                        row()
                            .gap(px(2.))
                            .child(
                                button(format!("issue-thread-{id}"), "")
                                    .aria_label(SharedString::from(name.clone()))
                                    .flex_1()
                                    .min_w_0()
                                    .py(px(4.))
                                    .child(
                                        row()
                                            .min_w_0()
                                            .gap(px(6.))
                                            .child(thread_mark_icon(
                                                format!("issue-thread-dot-{id}"),
                                                thread_dot(
                                                    &self.intern,
                                                    &id,
                                                    self.thread_state(&id),
                                                ),
                                            ))
                                            .child(
                                                div().truncate().child(SensitiveText::new(name)),
                                            ),
                                    )
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(IssueEvent::OpenThread(id.clone()))
                                    })),
                            )
                            .when(expanded, |r| {
                                r.child(remove_link(
                                    format!("unlink-thread-{chat}"),
                                    "Unlink thread",
                                    InternAction::UnlinkIssueThread {
                                        issue_id: issue.id.clone(),
                                        chat_id: chat.clone(),
                                    },
                                    cx,
                                ))
                            }),
                    );
                }
            }
            if kind == 2 {
                for id in &issue.details.relations {
                    if let Some(related) = self.intern.issues.iter().find(|i| i.id == *id) {
                        let target = id.clone();
                        let mut details = issue.details.clone();
                        details.relations.retain(|r| r != id);
                        values = values.child(
                            row()
                                .gap(px(2.))
                                .child(
                                    button(
                                        format!("issue-relation-{id}"),
                                        format!("{} {}", related.code(), related.details.title),
                                    )
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .py(px(4.))
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.selected = Some(target.clone());
                                            this.menu = None;
                                            cx.notify();
                                        },
                                    )),
                                )
                                .when(expanded, |r| {
                                    r.child(remove_link(
                                        format!("unlink-relation-{id}"),
                                        "Remove relation",
                                        InternAction::EditIssue {
                                            issue_id: issue.id.clone(),
                                            details,
                                        },
                                        cx,
                                    ))
                                }),
                        );
                    }
                }
            }
            let id = issue.id.clone();
            if expanded {
                values = values.child(
                    button(
                        format!("issue-link-{kind}"),
                        format!(
                            "+ {}",
                            match kind {
                                0 => "Link pull request",
                                1 => "Link thread",
                                _ => "Add relation",
                            }
                        ),
                    )
                    .py(px(4.))
                    .text_color(rgb(MUTED))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if kind == 0 {
                            this.open(EditorKind::PullRequest(id.clone()), w, cx);
                        } else {
                            this.menu = if this.menu
                                == Some(if kind == 1 { "threads" } else { "relations" })
                            {
                                None
                            } else {
                                Some(if kind == 1 { "threads" } else { "relations" })
                            };
                            cx.notify();
                        }
                    })),
                );
            }
            let mut line = row()
                .relative()
                .items_start()
                .gap(px(8.))
                .text_size(px(12.))
                .line_height(px(18.))
                .py(px(0.))
                .child(icon(glyph).size(px(12.)).mt(px(6.)).text_color(rgb(MUTED)))
                .child(
                    div()
                        .w(px(84.))
                        .flex_none()
                        .pt(px(4.))
                        .text_color(rgb(MUTED))
                        .child(label),
                )
                .child(values);
            if (kind == 1 && self.menu == Some("threads"))
                || (kind == 2 && self.menu == Some("relations"))
            {
                let mut options = menu_card(format!("issue-links-{kind}"), 310.)
                    .max_h(px(300.))
                    .overflow_y_scroll()
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        this.menu = None;
                        cx.notify();
                    }));
                if kind == 1 {
                    for worker in &self.intern.workers {
                        let id = issue.id.clone();
                        let chat = worker.chat_id.clone();
                        if issue.threads.contains(&chat) {
                            continue;
                        }
                        options = options.child(
                            menu_option(
                                format!("link-thread-{chat}"),
                                icon("chat-round-line")
                                    .size(px(13.))
                                    .text_color(rgb(MUTED))
                                    .into_any_element(),
                                self.thread_title(&chat),
                                false,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.menu = None;
                                    this.emit(
                                        InternAction::LinkIssueThread {
                                            issue_id: id.clone(),
                                            chat_id: chat.clone(),
                                        },
                                        cx,
                                    );
                                },
                            )),
                        )
                    }
                    let id = issue.id.clone();
                    options = options.child(
                        menu_option(
                            "issue-start-thread",
                            icon("plus")
                                .size(px(13.))
                                .text_color(rgb(MUTED))
                                .into_any_element(),
                            "Start a new thread".into(),
                            false,
                        )
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.open(EditorKind::Delegate(id.clone()), w, cx)
                        })),
                    );
                } else {
                    for other in &self.intern.issues {
                        if other.id == issue.id || issue.details.relations.contains(&other.id) {
                            continue;
                        }
                        let mut details = issue.details.clone();
                        details.relations.push(other.id.clone());
                        let id = issue.id.clone();
                        options = options.child(
                            menu_option(
                                format!("link-relation-{}", other.id),
                                status_icon(other.details.status).into_any_element(),
                                format!("{}  {}", other.code(), other.details.title),
                                false,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.menu = None;
                                    this.emit(
                                        InternAction::EditIssue {
                                            issue_id: id.clone(),
                                            details: details.clone(),
                                        },
                                        cx,
                                    );
                                },
                            )),
                        );
                    }
                }
                line = line.child(deferred(options).priority(3));
            }
            links = links.child(line);
        }
        let edit = issue.id.clone();
        let description = match self.editing(&issue.id, Field::Description) {
            Some(input) => inline_field(input, false, true, cx).into_any_element(),
            None => div()
                .id("issue-description")
                .role(Role::Button)
                .aria_label("Edit description")
                .mx(px(-6.))
                .px(px(6.))
                .py(px(2.))
                .rounded(px(6.))
                .cursor_text()
                .hover(|d| d.bg(rgb(0x181818)))
                .text_size(px(13.))
                .line_height(px(19.))
                .when(issue.details.description.is_empty(), |d| {
                    d.text_color(rgb(0x6a6a6a))
                })
                .child(SensitiveText::new(
                    if issue.details.description.is_empty() {
                        "Add a description…".into()
                    } else {
                        issue.details.description.clone()
                    },
                ))
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.open(EditorKind::Field(edit.clone(), Field::Description), w, cx)
                }))
                .into_any_element(),
        };
        body = body.child(links);
        if self.desktop
            && !matches!(
                self.editor.as_ref().map(|editor| &editor.kind),
                Some(EditorKind::Field(..))
            )
        {
            body = body.child(
                row().ml(px(-8.)).child(
                    button(
                        "issue-details",
                        if expanded { "Hide details" } else { "Details" },
                    )
                    .gap(px(6.))
                    .text_color(rgb(MUTED))
                    .child(
                        icon(if expanded {
                            "alt-arrow-up"
                        } else {
                            "alt-arrow-down"
                        })
                        .size(px(11.)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.expanded.remove(&details_key) {
                            this.expanded.insert(details_key.clone());
                        }
                        this.menu = None;
                        cx.notify();
                    })),
                ),
            );
        }
        if expanded {
            body = body
                .child(
                    column()
                        .pt(px(14.))
                        .gap(px(8.))
                        .child(div().text_color(rgb(MUTED)).child("Description"))
                        .child(description),
                )
                .child(self.text_section(
                    issue,
                    Field::DoneCriteria,
                    "Done when",
                    "Add what must be true for this to be done…",
                    &issue.details.done_criteria,
                    cx,
                ))
                .child(self.text_section(
                    issue,
                    Field::OutOfScope,
                    "Out of scope",
                    "Add what this issue leaves alone…",
                    &issue.details.out_of_scope,
                    cx,
                ));
        } else if !issue.details.description.trim().is_empty()
            || self.editing(&issue.id, Field::Description).is_some()
        {
            body = body.child(description);
        }
        let mut filters = row().gap(px(6.));
        for (filter, name) in [(0, "All"), (1, "Comments"), (2, "Agents & bots")] {
            filters = filters.child(
                button(format!("issue-activity-filter-{filter}"), name)
                    .h(px(26.))
                    .min_w(px(if self.desktop { 36. } else { 48. }))
                    .justify_center()
                    .px(px(if self.desktop { 8. } else { 12. }))
                    .py(px(3.))
                    .text_size(px(11.))
                    .when(self.activity_filter == filter, |d| d.bg(rgb(0x232323)))
                    .when(self.activity_filter != filter, |d| d.text_color(rgb(MUTED)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.activity_filter = filter;
                        cx.notify();
                    })),
            );
        }
        body = body.child(
            row()
                .pt(px(14.))
                .justify_between()
                .child(div().text_color(rgb(MUTED)).child("Activity"))
                .child(filters),
        );
        // Replies nest under the entry they answer.
        let mut replies: HashMap<&str, Vec<&InternIssueActivity>> = HashMap::new();
        for event in &issue.activity {
            if let Some(parent) = &event.reply_to {
                replies.entry(parent.as_str()).or_default().push(event);
            }
        }
        let shown = |e: &InternIssueActivity| match self.activity_filter {
            1 => e.kind == "comment" || replies.contains_key(e.id.as_str()),
            2 => e.actor.is_some(),
            _ => true,
        };
        for item in timeline::timeline(&issue.activity) {
            match item {
                Item::Card(event) if shown(event) => {
                    let (actor, text) = self.activity_text(issue, event);
                    let thread = replies
                        .get(event.id.as_str())
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    body = body.child(self.activity_card(
                        issue,
                        event,
                        actor,
                        text,
                        activity_glyph(event),
                        thread,
                        cx,
                    ));
                }
                Item::Event(event) if self.activity_filter != 1 && shown(event) => {
                    body = body.child(self.event_row(issue, event, cx));
                }
                Item::Group(events) if self.activity_filter != 1 => {
                    let events: Vec<_> = events.into_iter().filter(|e| shown(e)).collect();
                    let Some(first) = events.first() else {
                        continue;
                    };
                    let key = format!("group:{}", first.id);
                    let open = self.expanded.contains(&key);
                    let summary = timeline::summary(&events, |url| {
                        issue
                            .pull_requests
                            .iter()
                            .find(|pr| pr.url == url)
                            .map(pr_label)
                            .unwrap_or_else(|| url.to_owned())
                    });
                    body = body.child(
                        row()
                            .w_full()
                            .gap(px(10.))
                            .py(px(4.))
                            .child(div().flex_1().h(px(1.)).bg(rgb(0x222222)))
                            .child(
                                button(SharedString::from(key.clone()), "")
                                    .aria_label(SharedString::from(format!(
                                        "{summary}. {}",
                                        if open { "Collapse" } else { "Expand" }
                                    )))
                                    .when(!self.desktop, |d| d.flex_none())
                                    .when(self.desktop, |d| d.min_w_0())
                                    .gap(px(6.))
                                    .px(px(8.))
                                    .py(px(3.))
                                    .text_size(px(12.))
                                    .text_color(rgb(0xa3a3a3))
                                    .child(pixel_glyph(GLYPH_PENCIL, 0x8a8a8a))
                                    .map(|d| {
                                        if self.desktop {
                                            d.child(
                                                div()
                                                    .min_w_0()
                                                    .line_height(px(17.))
                                                    .child(SensitiveText::new(summary)),
                                            )
                                        } else {
                                            d.child(SensitiveText::new(summary))
                                        }
                                    })
                                    .child(
                                        icon(if open {
                                            "alt-arrow-up"
                                        } else {
                                            "alt-arrow-down"
                                        })
                                        .size(px(10.))
                                        .when(self.desktop, |d| d.flex_none())
                                        .text_color(rgb(MUTED)),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if !this.expanded.remove(&key) {
                                            this.expanded.insert(key.clone());
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(div().flex_1().h(px(1.)).bg(rgb(0x222222))),
                    );
                    if open {
                        for event in events {
                            body = body.child(self.event_row(issue, event, cx));
                        }
                    }
                }
                _ => {}
            }
        }
        let names = |chat: &str| self.name_of(chat);
        let status = timeline::indicator(
            &self.intern,
            issue,
            |chat| self.run_states.get(chat).copied(),
            names,
        );
        let id = issue.id.clone();
        body.when_some(status, |d, status| {
            d.child(
                row().w_full().justify_center().pt(px(14.)).child(
                    row()
                        .id("issue-run-state")
                        .when(self.desktop, |d| d.min_w_0().max_w_full())
                        .role(Role::Status)
                        .aria_label(SharedString::from(status.text()))
                        .gap(px(8.))
                        .px(px(12.))
                        .py(px(6.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(0x2a2a2a))
                        .bg(rgb(0x141414))
                        .text_size(px(12.5))
                        .text_color(rgb(0xd0d0d0))
                        .child(pixel_glyph(
                            GLYPH_DOTS,
                            match &status {
                                timeline::Indicator::Working(_) => 0xd9bf60,
                                timeline::Indicator::Failed(_)
                                | timeline::Indicator::ReplyRetrying(_) => 0xe5736b,
                                timeline::Indicator::NeedsInput(_) => NEEDS_YOU,
                                _ => 0x777777,
                            },
                        ))
                        .map(|d| {
                            if self.desktop {
                                d.child(
                                    div()
                                        .min_w_0()
                                        .line_height(px(18.))
                                        .child(SensitiveText::new(status.text())),
                                )
                            } else {
                                d.child(SensitiveText::new(status.text()))
                            }
                        }),
                ),
            )
        })
        .child(
            match self.inline_input(|k| matches!(k, EditorKind::Comment(i) if *i == issue.id)) {
                Some(input) => inline_composer(input, "Comment", None, cx)
                    .mt(px(6.))
                    .into_any_element(),
                None if self.desktop
                    && matches!(
                        self.editor.as_ref().map(|e| &e.kind),
                        Some(EditorKind::Reply(..))
                    ) =>
                {
                    div().into_any_element()
                }
                None => button("issue-comment", "Leave a comment…")
                    .w_full()
                    .mt(px(6.))
                    .px(px(14.))
                    .py(px(11.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(0x2a2a2a))
                    .text_size(px(12.5))
                    .text_color(rgb(0x6a6a6a))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.open(EditorKind::Comment(id.clone()), w, cx)
                    }))
                    .into_any_element(),
            },
        )
        .into_any_element()
    }
    /// A person, the Intern or a thread, by a change value or chat id.
    fn name_of(&self, id: &str) -> String {
        match id {
            "user" => self.user_name.clone().unwrap_or_else(|| "you".into()),
            // Owner tags: `zapper` as written, `intern` from a pre-release build.
            "intern" | "zapper" => self.intern.config.name.clone(),
            id if id == self.intern.coordinator_chat_id
                || self
                    .intern
                    .previous_coordinator_chats
                    .iter()
                    .any(|c| c == id) =>
            {
                self.intern.config.name.clone()
            }
            id => self.thread_title(id),
        }
    }
    /// One quiet event: glyph, actor, what changed, a linked target, when.
    fn event_row(
        &self,
        issue: &InternIssue,
        event: &InternIssueActivity,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (actor, text) = self.activity_text(issue, event);
        let phrase = timeline::phrase(
            event,
            |id| self.name_of(id),
            |url| {
                issue
                    .pull_requests
                    .iter()
                    .find(|pr| pr.url == url)
                    .map(pr_label)
                    .unwrap_or_else(|| url.to_owned())
            },
        );
        let (glyph, color) = activity_glyph(event);
        let lead = match phrase.as_ref().and_then(|p| p.status) {
            Some(status) => status_icon(status)
                .when(self.desktop, |icon| icon.flex_none())
                .into_any_element(),
            None => pixel_glyph(glyph, color).into_any_element(),
        };
        let action = phrase
            .as_ref()
            .map(|p| p.action.clone())
            .unwrap_or_else(|| text.replace('\n', " · "));
        let tail = phrase
            .as_ref()
            .map(|p| p.tail.clone())
            .filter(|t| !t.is_empty());
        let target = phrase.and_then(|p| p.target).map(|(target, label)| {
            let key = format!("issue-event-target-{}", event.id);
            button(SharedString::from(key), label)
                .px(px(2.))
                .text_color(rgb(0x8fb4ff))
                .on_click(cx.listener(move |_, _, _, cx| match &target {
                    Target::Thread(chat) => cx.emit(IssueEvent::OpenThread(chat.clone())),
                    Target::PullRequest(url) => cx.emit(IssueEvent::OpenPullRequest(url.clone())),
                }))
        });
        row()
            .w_full()
            .min_h(px(26.))
            .gap(px(8.))
            .text_size(px(12.))
            .child(lead)
            .when_some(self.actor_avatar(event, 14.), |d, avatar| d.child(avatar))
            .child(
                div()
                    .flex_none()
                    .when(self.desktop, |d| d.max_w(relative(0.25)).truncate())
                    .text_color(rgb(0xa3a3a3))
                    .child(SensitiveText::new(actor)),
            )
            .child(
                div()
                    .text_color(rgb(MUTED))
                    .when(target.is_some(), |d| d.flex_none())
                    .when(target.is_none(), |d| d.min_w_0().truncate())
                    .child(SensitiveText::new(action)),
            )
            .when_some(target, |d, target| d.child(target.min_w_0().truncate()))
            .when_some(tail, |d, tail| {
                d.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(MUTED))
                        .child(SensitiveText::new(tail)),
                )
            })
            .child(div().flex_none().text_color(rgb(0x4a4a4a)).child("·"))
            .child(
                div()
                    .flex_none()
                    .text_color(rgb(0x6a6a6a))
                    .child(relative_time(event.created_at)),
            )
            .into_any_element()
    }
    /// A titled block of issue text that edits in place on click.
    fn text_section(
        &self,
        issue: &InternIssue,
        field: Field,
        label: &'static str,
        placeholder: &'static str,
        value: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = issue.id.clone();
        let content = match self.editing(&issue.id, field) {
            Some(input) => inline_field(input, false, true, cx).into_any_element(),
            None => div()
                .id(SharedString::from(format!("issue-{label}")))
                .role(Role::Button)
                .aria_label(SharedString::from(format!("Edit {label}")))
                .mx(px(-6.))
                .px(px(6.))
                .py(px(2.))
                .rounded(px(6.))
                .cursor_text()
                .hover(|d| d.bg(rgb(0x181818)))
                .text_size(px(13.))
                .line_height(px(19.))
                .when(value.is_empty(), |d| d.text_color(rgb(0x6a6a6a)))
                .child(SensitiveText::new(if value.is_empty() {
                    placeholder.to_owned()
                } else {
                    value.to_owned()
                }))
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.open(EditorKind::Field(id.clone(), field), w, cx)
                }))
                .into_any_element(),
        };
        column()
            .pt(px(14.))
            .gap(px(8.))
            .child(div().text_color(rgb(MUTED)).child(label))
            .child(content)
    }
    /// A face for comments: this Intern's, or the signed-in person's initial.
    /// Worker threads keep their activity glyph.
    fn actor_avatar(&self, event: &InternIssueActivity, size: f32) -> Option<Div> {
        match &event.actor {
            None => Some(person_avatar(
                self.user_name.as_deref().unwrap_or("You"),
                size,
            )),
            Some(id)
                if *id == self.intern.coordinator_chat_id
                    || self.intern.previous_coordinator_chats.contains(id)
                    || *id == self.intern.config.name =>
            {
                Some(intern_face(&self.avatar(), size))
            }
            Some(_) => None,
        }
    }
    /// Who did it and what, with chat IDs and PR URLs swapped for readable names.
    fn activity_text(&self, issue: &InternIssue, event: &InternIssueActivity) -> (String, String) {
        let actor = event
            .actor
            .as_ref()
            .map(|id| {
                if *id == self.intern.coordinator_chat_id
                    || self.intern.previous_coordinator_chats.contains(id)
                    || *id == self.intern.config.name
                {
                    self.intern.config.name.clone()
                } else if self.desktop
                    && let Some(index) = issue.threads.iter().position(|c| c == id)
                {
                    if issue.threads.len() == 1 {
                        "Worker".into()
                    } else {
                        format!("Worker #{}", index + 1)
                    }
                } else if self.intern.workers.iter().any(|w| w.chat_id == *id)
                    || self.thread_titles.contains_key(id)
                {
                    self.thread_title(id)
                } else {
                    id.clone()
                }
            })
            .unwrap_or_else(|| "You".into());
        let mut text = event.text.clone();
        // Older reports began "Thread <chat id> · <kind>"; the actor already
        // names the thread, so keep only the report itself.
        if event.kind == "workerReport" {
            if let Some((first, rest)) = text.split_once('\n') {
                if first.starts_with("Thread ") && first.contains(" · ") {
                    text = rest.to_owned();
                }
            }
        }
        // Longest IDs first, whole IDs only, so "issue-worker" never
        // rewrites the start of "issue-worker-attribution".
        let mut workers: Vec<_> = self.intern.workers.iter().map(|w| &w.chat_id).collect();
        workers.sort_by_key(|id| std::cmp::Reverse(id.len()));
        for id in workers {
            text = replace_whole_id(&text, id, &self.thread_title(id));
        }
        for pr in &issue.pull_requests {
            text = text.replace(&pr.url, &pr_label(pr));
        }
        (actor, text)
    }
    /// Where a person's comment went, as a quiet footnote.
    fn delivery_line(&self, event: &InternIssueActivity) -> Option<Div> {
        let delivery = event.delivery.as_ref()?;
        let (text, attention) = timeline::delivery_note(delivery, &self.name_of(&delivery.chat_id));
        Some(
            row()
                .gap(px(6.))
                .text_size(px(11.5))
                .text_color(rgb(if attention { 0xe5a0a0 } else { 0x777777 }))
                .child(pixel_glyph(
                    if attention { GLYPH_PROMPT } else { GLYPH_REPLY },
                    if attention { 0xe5736b } else { 0x6f7a8a },
                ))
                .child(div().min_w_0().child(SensitiveText::new(text))),
        )
    }
    /// A comment or worker report, its replies, and an inline reply box.
    #[allow(clippy::too_many_arguments)]
    fn activity_card(
        &self,
        issue: &InternIssue,
        event: &InternIssueActivity,
        actor: String,
        mut text: String,
        (glyph, color): (&'static [&'static str], u32),
        thread: &[&InternIssueActivity],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // A routine "Worker update" label repeats the header; failures and
        // questions stay visible as a tag.
        let mut tag = (event.kind == "question").then(|| {
            if issue.details.status == InternIssueStatus::NeedsYou {
                "Needs your answer".to_owned()
            } else {
                "Question".to_owned()
            }
        });
        if event.kind == "workerReport" {
            if let Some((first, rest)) = text.split_once('\n') {
                if first == "Worker update" {
                    text = rest.to_owned();
                } else if first.starts_with("Worker ") {
                    tag = Some(first.trim_start_matches("Worker ").to_owned());
                    text = rest.to_owned();
                }
            }
        }
        let text = text.trim().to_owned();
        const PREVIEW: usize = 480;
        let long = text.chars().count() > PREVIEW;
        let open = self.expanded.contains(&event.id);
        let shown = if long && !open {
            format!(
                "{}…",
                text.chars().take(PREVIEW).collect::<String>().trim_end()
            )
        } else {
            text.clone()
        };
        let key = event.id.clone();
        // Desktop has an action on each message. The single-action card
        // in other hosts continues with the most recent worker.
        let parent = if self.desktop {
            event.id.clone()
        } else {
            thread
                .iter()
                .rev()
                .find(|r| {
                    r.kind == "workerReport"
                        || r.actor
                            .as_ref()
                            .is_some_and(|a| self.intern.workers.iter().any(|w| w.chat_id == *a))
                })
                .map_or_else(|| event.id.clone(), |r| r.id.clone())
        };
        let issue_id = issue.id.clone();
        let replying = self.editor.as_ref().and_then(|editor| {
            let EditorKind::Reply(i, p) = &editor.kind else {
                return None;
            };
            if i != &issue.id {
                return None;
            }
            let target = std::iter::once(event)
                .chain(thread.iter().copied())
                .find(|r| r.id == *p)?;
            Some((editor.fields.first()?.clone(), target))
        });
        let lead = match self.actor_avatar(event, 18.) {
            Some(avatar) => avatar.into_any_element(),
            None => pixel_glyph(glyph, color).into_any_element(),
        };
        let header = row()
            .gap(px(8.))
            .text_size(px(12.))
            .line_height(px(16.))
            .child(lead)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(TEXT))
                    .child(SensitiveText::new(actor)),
            )
            .when_some(tag, |d, tag| {
                d.child(
                    div()
                        .flex_none()
                        .px(px(5.))
                        .rounded(px(4.))
                        .bg(rgb(0x2a2414))
                        .text_size(px(11.))
                        .text_color(rgb(0xd9bf60))
                        .child(tag),
                )
            })
            .child(
                div()
                    .flex_none()
                    .text_color(rgb(0x6a6a6a))
                    .child(relative_time(event.created_at)),
            )
            .child(div().flex_1())
            .child(
                button(format!("issue-copy-{key}"), "")
                    .aria_label("Copy")
                    .p(px(4.))
                    .text_color(rgb(0x6a6a6a))
                    .child(icon("copy").size(px(12.)))
                    .on_click({
                        let text = text.clone();
                        move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
                        }
                    }),
            )
            .child(
                button(format!("issue-reply-{key}"), "")
                    .aria_label("Reply")
                    .p(px(4.))
                    .text_color(rgb(0x6a6a6a))
                    .child(icon("return").size(px(12.)))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.open(EditorKind::Reply(issue_id.clone(), parent.clone()), w, cx)
                    })),
            );
        let mut card = column()
            .w_full()
            .my(px(4.))
            .rounded(px(10.))
            .bg(rgb(0x141414))
            .border_1()
            .border_color(rgb(0x222222))
            .child(
                column()
                    .px(px(14.))
                    .pt(px(10.))
                    .pb(px(12.))
                    .gap(px(6.))
                    .child(header)
                    .child(
                        div()
                            .text_size(px(12.5))
                            .line_height(px(19.))
                            .text_color(rgb(TEXT))
                            .child(SensitiveText::new(shown)),
                    )
                    .when_some(self.delivery_line(event), |d, line| d.child(line))
                    .when(long, |d| {
                        let key = key.clone();
                        d.child(
                            div()
                                .id(SharedString::from(format!("issue-activity-more-{key}")))
                                .role(Role::Button)
                                .cursor_pointer()
                                .text_size(px(12.))
                                .text_color(rgb(MUTED))
                                .hover(|d| d.text_color(rgb(TEXT)))
                                .child(if open { "Show less" } else { "Show more" })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.expanded.remove(&key) {
                                        this.expanded.insert(key.clone());
                                    }
                                    cx.notify();
                                })),
                        )
                    }),
            );
        for reply in thread {
            let (who, mut said) = self.activity_text(issue, reply);
            // A routine "Worker update" label repeats the author.
            if reply.kind == "workerReport" {
                if let Some(rest) = said.strip_prefix("Worker update\n") {
                    said = rest.to_owned();
                }
            }
            card = card.child(
                column()
                    .px(px(14.))
                    .py(px(10.))
                    .gap(px(4.))
                    .border_t_1()
                    .border_color(rgb(0x1e1e1e))
                    .child(
                        row()
                            .gap(px(8.))
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .child(match self.actor_avatar(reply, 16.) {
                                Some(avatar) => avatar.into_any_element(),
                                None => pixel_glyph(GLYPH_REPLY, 0x6f7a8a).into_any_element(),
                            })
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(TEXT))
                                    .child(SensitiveText::new(who)),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(rgb(0x6a6a6a))
                                    .child(relative_time(reply.created_at)),
                            )
                            .when(self.desktop, |header| {
                                let parent = reply.id.clone();
                                let issue_id = issue.id.clone();
                                header.child(div().flex_1()).child(
                                    button(format!("issue-reply-{parent}"), "")
                                        .aria_label("Reply")
                                        .p(px(4.))
                                        .text_color(rgb(MUTED))
                                        .child(icon("return").size(px(12.)))
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            this.open(
                                                EditorKind::Reply(issue_id.clone(), parent.clone()),
                                                w,
                                                cx,
                                            )
                                        })),
                                )
                            }),
                    )
                    .child(
                        div()
                            .pl(px(20.))
                            .text_size(px(12.5))
                            .line_height(px(19.))
                            .text_color(rgb(TEXT))
                            .child(SensitiveText::new(said.trim().to_owned())),
                    )
                    .when_some(self.delivery_line(reply), |d, line| {
                        d.child(line.pl(px(20.)))
                    }),
            );
        }
        if let Some((input, target)) = replying {
            let quote = self.desktop.then(|| {
                let (name, text) = self.activity_text(issue, target);
                let text = text.strip_prefix("Worker update\n").unwrap_or(&text);
                let preview = text
                    .split_whitespace()
                    .take(24)
                    .collect::<Vec<_>>()
                    .join(" ");
                div()
                    .w_full()
                    .truncate()
                    .mt(px(4.))
                    .pl(px(7.))
                    .border_l_2()
                    .border_color(rgb(BORDER))
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .text_color(rgb(0xababab))
                    .child(SensitiveText::new(format!("{name} · {preview}")))
            });
            card = card.child(
                column()
                    .px(px(10.))
                    .pt(px(2.))
                    .pb(px(10.))
                    .child(inline_composer(input, "Reply", quote, cx)),
            );
        }
        card.into_any_element()
    }
    /// The open inline editor's input, when it matches.
    fn inline_input(&self, matches: impl Fn(&EditorKind) -> bool) -> Option<Entity<TextInput>> {
        self.editor
            .as_ref()
            .filter(|e| matches(&e.kind))
            .and_then(|e| e.fields.first().cloned())
    }
    fn editing(&self, issue: &str, field: Field) -> Option<Entity<TextInput>> {
        self.inline_input(|k| matches!(k, EditorKind::Field(i, f) if i == issue && *f == field))
    }
    fn editor_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let editor = self.editor.as_ref().unwrap();
        let title = match editor.kind {
            EditorKind::Create => return self.create_view(editor, cx),
            EditorKind::Field(..) | EditorKind::Comment(_) | EditorKind::Reply(..) => "",
            EditorKind::PullRequest(_) => "Link pull request",
            EditorKind::Delegate(_) => "Start issue thread",
        };
        let mut body = column()
            .gap(px(14.))
            .child(div().text_size(px(20.)).child(title));
        let labels: &[&str] = match editor.kind {
            EditorKind::Create
            | EditorKind::Field(..)
            | EditorKind::Comment(_)
            | EditorKind::Reply(..) => &[],
            EditorKind::PullRequest(_) => &["Pull request URL", "Title"],
            EditorKind::Delegate(_) => &["Assignment", "Base branch"],
        };
        for (index, input) in editor.fields.iter().enumerate() {
            let multiline = matches!(editor.kind, EditorKind::Delegate(_)) && index == 0;
            body = body.child(
                column()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(MUTED))
                            .child(labels[index]),
                    )
                    .child(input_box(input.clone(), if multiline { 120. } else { 36. })),
            );
        }
        if matches!(editor.kind, EditorKind::Delegate(_)) {
            body=body.child(div().text_color(rgb(MUTED)).text_size(px(12.)).child("Assign this issue to the Intern first. The thread starts in the repository selected below."));
            // Put the chosen repository first without changing the Intern config.
            for repo in &self.intern.config.repositories {
                let selected = self
                    .repository
                    .as_ref()
                    .or(self.intern.config.repositories.first())
                    == Some(repo);
                let r = repo.clone();
                body = body.child(
                    button(
                        format!("issue-repo-{}", repo.space_id),
                        format!("{}{}", if selected { "✓ " } else { "" }, repo.space_id),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.repository = Some(r.clone());
                        cx.notify();
                    })),
                );
            }
        }
        body = body.child(
            row()
                .justify_end()
                .gap(px(8.))
                .child(
                    button("issue-editor-cancel", "Cancel").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.editor = None;
                            cx.notify();
                        },
                    )),
                )
                .child(
                    button(
                        "issue-editor-save",
                        if self.pending { "Saving…" } else { "Save" },
                    )
                    .bg(rgb(0x232323))
                    .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                ),
        );
        body.into_any_element()
    }
    /// Whether a new issue is being written.
    pub fn creating(&self) -> bool {
        self.editor
            .as_ref()
            .is_some_and(|e| matches!(e.kind, EditorKind::Create))
    }
    /// A new issue: title, details, two chips and Create in one frame.
    fn create_view(&self, editor: &Editor, cx: &mut Context<Self>) -> AnyElement {
        let empty = editor.fields[0].read(cx).value(cx).trim().is_empty();
        let blocked = empty || self.pending;
        let owner = editor.draft.owner.clone();
        let priority = editor.draft.priority;
        let owners = [
            None,
            Some(InternIssueOwner::Intern),
            Some(InternIssueOwner::User),
        ];
        let owner_options = owners
            .into_iter()
            .map(|choice| {
                let mut draft = editor.draft.clone();
                draft.owner = choice.clone();
                // Handing it to the Intern is asking for it, not filing it.
                draft.status = if matches!(choice, Some(InternIssueOwner::Intern)) {
                    InternIssueStatus::Todo
                } else {
                    InternIssueStatus::default()
                };
                draft.normalize(false);
                (
                    self.owner_avatar(choice.as_ref(), 18.).into_any_element(),
                    self.owner_name(choice.as_ref()),
                    choice == owner,
                    draft,
                )
            })
            .collect();
        let priority_options = InternIssuePriority::ALL
            .into_iter()
            .map(|choice| {
                let draft = InternIssueDetails {
                    priority: choice,
                    ..editor.draft.clone()
                };
                (
                    priority_icon(choice).into_any_element(),
                    choice.label().to_owned(),
                    choice == priority,
                    draft,
                )
            })
            .collect();
        let fill = crate::palette::action_fill();
        column()
            .debug_selector(|| "issue-create".into())
            .w_full()
            .rounded(px(12.))
            .border_1()
            .border_color(rgb(BORDER))
            .px(px(14.))
            .pt(px(14.))
            .pb(px(10.))
            .gap(px(8.))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key != "escape" {
                    return;
                }
                let written = this.editor.as_ref().is_some_and(|e| {
                    e.fields
                        .iter()
                        .any(|f| !f.read(cx).value(cx).trim().is_empty())
                });
                // Escape closes a menu, then an empty draft; never words.
                if this.menu.take().is_none() && !written {
                    this.editor = None;
                    this.error = None;
                }
                cx.notify();
            }))
            .child(editor.fields[0].clone())
            .child(div().min_h(px(64.)).child(editor.fields[1].clone()))
            .child(
                row()
                    .gap(px(2.))
                    .ml(px(-6.))
                    .text_size(px(12.))
                    .child(self.draft_chip(
                        "create-owner",
                        "Owner",
                        self.owner_avatar(owner.as_ref(), 16.).into_any_element(),
                        self.owner_name(owner.as_ref()),
                        owner_options,
                        cx,
                    ))
                    .child(self.draft_chip(
                        "create-priority",
                        "Priority",
                        priority_icon(priority).into_any_element(),
                        priority.label().to_owned(),
                        priority_options,
                        cx,
                    ))
                    .child(div().flex_1())
                    .child(
                        button("issue-editor-cancel", "Cancel")
                            .text_color(rgb(MUTED))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.editor = None;
                                this.menu = None;
                                this.error = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        plain_button(
                            "issue-editor-save",
                            if self.pending {
                                "Creating…"
                            } else {
                                "Create"
                            },
                        )
                        .ml(px(4.))
                        .px(px(12.))
                        .py(px(5.))
                        .font_weight(FontWeight::MEDIUM)
                        .bg(fill)
                        .text_color(gpui::rgb(0x111111))
                        .when(blocked, |d| d.opacity(0.4).cursor_default())
                        .when(!blocked, |d| {
                            d.on_click(cx.listener(|this, _, _, cx| this.submit(cx)))
                        }),
                    ),
            )
            .into_any_element()
    }
    /// A quiet property of the new issue that opens its choices.
    fn draft_chip(
        &self,
        id: &'static str,
        name: &'static str,
        lead: AnyElement,
        value: String,
        options: Vec<(AnyElement, String, bool, InternIssueDetails)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let open = self.menu == Some(id);
        let chip = button(id, "")
            .debug_selector(move || id.into())
            .aria_label(SharedString::from(format!("{name}: {value}")))
            .px(px(6.))
            // The button's empty label already takes one gap on the left.
            .pl(px(0.))
            .py(px(4.))
            .gap(px(6.))
            .text_color(rgb(MUTED))
            .when(open, |d| d.bg(rgb(0x232323)))
            .child(lead)
            .child(
                div()
                    .max_w(px(84.))
                    .truncate()
                    .child(SensitiveText::new(value)),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.menu = (this.menu != Some(id)).then_some(id);
                cx.notify();
            }));
        let menu = open.then(|| {
            let mut card = menu_card(format!("{id}-menu"), 170.)
                .left(px(0.))
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.menu = None;
                    cx.notify();
                }));
            for (index, (lead, label, current, draft)) in options.into_iter().enumerate() {
                card = card.child(
                    menu_option(format!("{id}-{index}"), lead, label, current).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.menu = None;
                            if let Some(editor) = &mut this.editor {
                                editor.draft = draft.clone();
                            }
                            cx.notify();
                        }),
                    ),
                );
            }
            deferred(card).priority(3)
        });
        div().relative().child(chip).children(menu)
    }
    /// Visual fixtures: open every folded event group (`events`), or show a
    /// failed write (`error`).
    pub fn fixture_show(&mut self, what: &str, cx: &mut Context<Self>) {
        match what {
            "events" => {
                if let Some(issue) = self.selected.as_ref().and_then(|id| self.intern.issues.iter().find(|i| i.id == *id)) {
                    for item in timeline::timeline(&issue.activity) {
                        if let Item::Group(events) = item {
                            self.expanded.insert(format!("group:{}", events[0].id));
                        }
                    }
                }
            }
            "error" => {
                self.error = Some(
                    "Couldn't save your comment: the connection closed before the engine confirmed it. Your text is kept; retrying reuses the same comment.".into(),
                )
            }
            _ => {}
        }
        cx.notify();
    }
    /// Called by the shell when a command succeeds; a failed write preserves the draft.
    pub fn committed(&mut self, cx: &mut Context<Self>) {
        self.editor = None;
        self.menu = None;
        cx.notify();
    }
}
impl Render for IssuePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.search.is_none() {
            let search = cx.new(|cx| TextInput::new("Search issues…", window, cx));
            cx.observe(&search, |_, _, cx| cx.notify()).detach();
            self.search = Some(search);
        }
        // Inline editors (fields, comments, replies) live inside the issue page.
        let body = if self.editor.as_ref().is_some_and(|e| !e.kind.inline()) {
            self.editor_view(cx)
        } else if let Some(issue) = self
            .selected
            .as_ref()
            .and_then(|id| self.intern.issues.iter().find(|i| i.id == *id))
            .cloned()
        {
            self.detail(&issue, cx)
        } else {
            self.list(cx)
        };
        column()
            .w_full()
            .min_w_0()
            .gap(px(12.))
            .text_size(px(13.))
            .text_color(rgb(TEXT))
            .child(body)
            .when_some(self.error.clone(), |d, e| {
                d.child(div().text_color(rgb(0xe5a0a0)).child(SensitiveText::new(e)))
            })
    }
}
/// The mark for `chat`, from the shared mapping: a thread waiting in the
/// start queue has no chat yet, so the queue decides first; otherwise the
/// host's live state.
pub fn thread_dot(intern: &Intern, chat: &str, state: ThreadState) -> ThreadMark {
    use zuse_protocol::ChatIndicator as C;
    let queued = intern
        .workers
        .iter()
        .any(|w| w.chat_id == chat && w.queued());
    let (indicator, started) = match state {
        ThreadState::Working => (Some(C::Working), true),
        ThreadState::NeedsYou => (Some(C::AwaitingInput), true),
        ThreadState::Failed => (Some(C::Errored), true),
        ThreadState::NotStarted => (None, false),
        ThreadState::Idle | ThreadState::Archived => (Some(C::Idle), true),
    };
    thread_mark(queued, indicator, started)
}
/// A thread's mark in a 12px slot, drawn the same on every surface: a dot
/// in the matching issue status's colour, the clock while queued, the Done
/// check, or a hollow ring before the first turn.
pub fn thread_mark_icon(selector: String, mark: ThreadMark) -> Div {
    let selector = format!("{selector}-{}", mark.key());
    let slot = div()
        .debug_selector(move || selector.clone())
        .size(px(12.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center();
    let tone = mark.tone().map(status_color);
    match mark.glyph() {
        ThreadGlyph::Dot => slot.child(
            div()
                .size(px(7.))
                .rounded_full()
                .bg(rgb(tone.unwrap_or(MUTED))),
        ),
        ThreadGlyph::Clock => slot.child(icon("clock-circle").size(px(12.)).text_color(rgb(MUTED))),
        ThreadGlyph::Check => slot.child(
            icon("check")
                .size(px(11.))
                .text_color(rgb(tone.unwrap_or(FAINT))),
        ),
        ThreadGlyph::Ring => slot.child(
            div()
                .size(px(7.))
                .rounded_full()
                .border_1()
                .border_color(rgb(FAINT)),
        ),
    }
}

/// The Overview's Open issues, in board order: live work, then queued.
/// Issues waiting on the user (Needs you) have their own section above, so
/// they are left out here.
pub fn open_issues(issues: &[InternIssue]) -> Vec<&InternIssue> {
    InternIssueStatus::BOARD
        .iter()
        .filter(|s| !s.terminal() && **s != InternIssueStatus::NeedsYou)
        .flat_map(|s| issues.iter().filter(move |i| i.details.status == *s))
        .collect()
}

/// One row of the Overview's Needs you section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NeedsYouRow<'a> {
    Issue(&'a InternIssue),
    Decision(&'a InternDecision),
}

impl NeedsYouRow<'_> {
    /// The row's id, also its debug selector suffix.
    pub fn key(&self) -> String {
        match self {
            Self::Issue(issue) => format!("issue-{}", issue.id),
            Self::Decision(decision) => format!("decision-{}", decision.id),
        }
    }
}

/// What waits on the user, for the Overview's Needs you section: every issue
/// with the Needs you status, most urgent first, then each decision with no
/// answer yet. Empty means the section is hidden.
pub fn overview_needs_you(intern: &Intern) -> Vec<NeedsYouRow<'_>> {
    let mut issues: Vec<_> = intern
        .issues
        .iter()
        .filter(|i| i.details.status == InternIssueStatus::NeedsYou)
        .collect();
    issues.sort_by_key(|i| priority_rank(i.details.priority));
    issues
        .into_iter()
        .map(NeedsYouRow::Issue)
        .chain(
            intern
                .decisions
                .iter()
                .filter(|d| d.answer.is_none())
                .map(NeedsYouRow::Decision),
        )
        .collect()
}

fn priority_rank(priority: InternIssuePriority) -> u8 {
    match priority {
        InternIssuePriority::Urgent => 0,
        InternIssuePriority::High => 1,
        InternIssuePriority::Normal => 2,
        InternIssuePriority::Low => 3,
    }
}

/// Whether the Overview's Threads section lists a thread with this mark:
/// only live ones (working, needs you, queued, failed). Finished and
/// not-started threads stay in the Threads tab.
pub fn overview_thread_shown(mark: ThreadMark) -> bool {
    matches!(
        mark,
        ThreadMark::Working | ThreadMark::NeedsYou | ThreadMark::Queued | ThreadMark::Failed
    )
}

fn row() -> Div {
    div().flex().items_center()
}
fn column() -> Div {
    div().flex().flex_col()
}
/// A clickable control with no hover style, for callers that set their own.
fn plain_button(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id.into())
        .role(Role::Button)
        .aria_label(label.clone())
        .flex()
        .items_center()
        .line_height(px(18.))
        .px(px(8.))
        .py(px(6.))
        .rounded(px(6.))
        .cursor_pointer()
        .child(SensitiveText::new(label))
}
fn button(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id.into())
        .role(Role::Button)
        .aria_label(label.clone())
        .flex()
        .items_center()
        .line_height(px(18.))
        .px(px(8.))
        .py(px(6.))
        .rounded(px(6.))
        .cursor_pointer()
        .hover(|d| d.bg(rgb(0x232323)))
        .child(SensitiveText::new(label))
}
/// A status group's header: its icon, name and count, folding on click.
fn section(
    status: InternIssueStatus,
    count: usize,
    key: &str,
    closed: bool,
    desktop: bool,
    cx: &Context<IssuePanel>,
) -> Stateful<Div> {
    let key = key.to_owned();
    row()
        .id(SharedString::from(format!("issue-group-{key}")))
        .role(Role::Button)
        .aria_label(SharedString::from(format!("{} {count}", status.label())))
        .aria_expanded(!closed)
        .w_full()
        .h(px(30.))
        .mt(px(6.))
        .px(px(10.))
        .gap(px(8.))
        .rounded(px(6.))
        .when(!desktop, |d| d.bg(rgb(0x151515)))
        .cursor_pointer()
        .text_size(px(12.))
        .child(status_icon(status))
        .child(div().text_color(rgb(HEADING)).child(status.label()))
        .child(div().text_color(rgb(FAINT)).child(count.to_string()))
        .child(div().flex_1())
        .child(
            icon(if closed {
                "alt-arrow-right"
            } else {
                "alt-arrow-down"
            })
            .size(px(11.))
            .text_color(rgb(FAINT)),
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            if !this.collapsed.remove(&key) {
                this.collapsed.insert(key.clone());
            }
            cx.notify();
        }))
}
/// A dropdown under a property: dark card, small radius, soft shadow.
fn menu_card(id: impl Into<SharedString>, width: f32) -> Stateful<Div> {
    column()
        .id(id.into())
        .absolute()
        .left(px(100.))
        .top(px(30.))
        .w(px(width))
        .occlude()
        .p(px(4.))
        .gap(px(1.))
        .rounded(px(8.))
        .bg(rgb(MENU))
        .border_1()
        .border_color(rgb(0x2a2a2a))
        .shadow_lg()
}
/// One menu choice: its picture, label and a check on the current one.
fn menu_option(
    id: impl Into<SharedString>,
    lead: AnyElement,
    label: String,
    current: bool,
) -> Stateful<Div> {
    row()
        .id(id.into())
        .role(Role::MenuItem)
        .aria_label(SharedString::from(label.clone()))
        .w_full()
        .h(px(30.))
        .px(px(8.))
        .gap(px(8.))
        .rounded(px(5.))
        .cursor_pointer()
        .text_size(px(12.5))
        .hover(|d| d.bg(rgb(0x2a2a2a)))
        .child(
            div()
                .size(px(18.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(lead),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(SensitiveText::new(label)),
        )
        .when(current, |d| {
            d.child(icon("check").size(px(12.)).text_color(rgb(TEXT)))
        })
}
fn input_box(input: Entity<TextInput>, height: f32) -> Div {
    div()
        .w_full()
        .min_h(px(height))
        .p(px(10.))
        .rounded(px(7.))
        .border_1()
        .border_color(rgb(BORDER))
        .child(input)
}
/// The Needs you orange, shared by its status, question cards and badges.
pub const NEEDS_YOU: u32 = 0xf2a14a;
/// Every issue status's glyph colour, as `(dark, light)`: one entry per
/// status, each distinct, so a glyph's colour alone tells the statuses
/// apart. The greys are palette tokens, so a custom theme's muted and
/// faint ink replace them.
pub const STATUS_COLORS: [(InternIssueStatus, u32, u32); 8] = [
    (InternIssueStatus::Backlog, 0x6b716a, 0x6b716a),
    (InternIssueStatus::Todo, 0xa4a8a3, 0xa4a8a3),
    (InternIssueStatus::InProgress, 0xe2c541, 0xa8870a),
    (InternIssueStatus::NeedsYou, NEEDS_YOU, 0xc8680e),
    (InternIssueStatus::Blocked, 0xe5534b, 0xc0362f),
    (InternIssueStatus::InReview, 0xa78bfa, 0x7c4ddb),
    (InternIssueStatus::Done, 0x3fb950, 0x1f8a35),
    (InternIssueStatus::Canceled, 0xb07a86, 0x9a5a68),
];
/// The status's glyph colour for the current theme. Pass it to `rgb`, which
/// maps the grey tokens to the light palette or a custom theme.
pub fn status_color(status: InternIssueStatus) -> u32 {
    let light = crate::palette::is_light();
    STATUS_COLORS
        .iter()
        .find(|(s, _, _)| *s == status)
        .map(|&(_, dark, day)| if light { day } else { dark })
        .unwrap_or(MUTED)
}
pub fn status_icon(status: InternIssueStatus) -> Div {
    let color = status_color(status);
    div()
        .size(px(12.))
        .rounded_full()
        .border_2()
        .border_color(rgb(color))
        .when(
            matches!(
                status,
                InternIssueStatus::InProgress
                    | InternIssueStatus::InReview
                    | InternIssueStatus::Done
                    | InternIssueStatus::NeedsYou
            ),
            |d| d.child(div().size(px(5.)).bg(rgb(color))),
        )
}
fn pr_badge(pr: &InternIssuePullRequest) -> Div {
    row()
        .flex_none()
        .gap(px(4.))
        .h(px(20.))
        .px(px(6.))
        .rounded(px(5.))
        .bg(rgb(0x24251f))
        .text_size(px(11.5))
        .text_color(rgb(TEXT))
        .child(icon("git-branch").size(px(11.)).text_color(rgb(0xd9bf60)))
        .child(format!("#{}", pr.url.rsplit('/').next().unwrap_or("")))
}
/// A report sent back to the Intern, shown like a chat-to-chat reply: a quiet
/// "Sent by <thread>" bubble. The model-facing evidence label stays hidden.
pub fn activity_notice(
    sender: &zuse_protocol::presentation::intern_message::InternSender,
    body: &str,
    timestamp: i64,
) -> Div {
    let mut sender = sender.clone();
    // Notices saved before the source was recorded read "<Intern> · Activity".
    if let Some(name) = sender.name.strip_suffix(" · Activity") {
        sender.name = name.to_owned();
    }
    let text = match body.split_once('\n') {
        Some((first, rest)) if first.starts_with("Activity update") => rest,
        _ => body,
    }
    .trim()
    .to_owned();
    // Worker reports can be long; the copy action keeps the full text.
    const SHOWN: usize = 1200;
    let shown = if text.chars().count() > SHOWN {
        format!(
            "{}…",
            text.chars().take(SHOWN).collect::<String>().trim_end()
        )
    } else {
        text.clone()
    };
    column()
        .w_full()
        .child(
            div()
                .w_full()
                .px(px(14.))
                .py(px(10.))
                .rounded(px(12.))
                .bg(rgb(0x1d1d1d))
                .text_size(px(13.))
                .line_height(px(20.))
                .text_color(rgb(TEXT))
                .child(sender_header(&sender, timestamp))
                .child(SensitiveText::new(shown)),
        )
        .child(sender_footer(text, timestamp))
}

/// Saved Intern identity above an agent-authored message, shared by both clients.
pub fn sender_header(
    sender: &zuse_protocol::presentation::intern_message::InternSender,
    timestamp: i64,
) -> Div {
    let _ = timestamp;
    sender_header_labeled(sender, &format!("Sent by {}", sender.name))
}

/// The same header with its own wording, such as "Sent from Intern".
pub fn sender_header_labeled(
    sender: &zuse_protocol::presentation::intern_message::InternSender,
    label: &str,
) -> Div {
    // The Intern's own messages carry its face; relayed thread activity
    // keeps the terminal mark so the two never read as the same author.
    let lead = match sender.avatar.as_ref().filter(|_| !sender.activity) {
        Some(avatar) => intern_face(&known_face(&sender.intern_id, avatar), 14.).into_any_element(),
        None => icon("terminal").size(px(12.)).into_any_element(),
    };
    let header = row()
        .gap(px(6.))
        .pb(px(5.))
        .text_size(px(12.))
        .text_color(rgb(0x959595));
    match &sender.person {
        // A teammate in a shared chat: their photo (or initials) and name.
        Some(person) => header
            .child(member_avatar(
                &sender.name,
                person.image_url.as_deref(),
                16.,
            ))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(crate::shell::TEXT))
                    .child(SensitiveText::new(sender.name.clone())),
            ),
        None => header
            .child(lead)
            .child(SensitiveText::new(label.to_owned())),
    }
}

/// The quiet line at the top of a bubble in an Intern's chat: who is speaking,
/// and where from when it wasn't typed here.
pub fn speaker_label(lead: Option<AnyElement>, name: Option<SharedString>, text: Hsla) -> Div {
    row()
        .gap(px(6.))
        .text_size(px(12.))
        .line_height(px(16.))
        .children(lead)
        .children(name.map(|name| {
            div()
                .font_weight(FontWeight::MEDIUM)
                .text_color(text)
                .child(SensitiveText::new(name))
        }))
}

/// A teammate's photo or initials, for [`speaker_label`].
pub fn speaker_photo(
    sender: &zuse_protocol::presentation::intern_message::InternSender,
) -> Option<AnyElement> {
    sender.person.as_ref().map(|person| {
        member_avatar(&sender.name, person.image_url.as_deref(), 16.).into_any_element()
    })
}

/// Round profile photo for a workspace member, or their initials.
fn member_avatar(name: &str, image_url: Option<&str>, size: f32) -> Div {
    match image_url {
        Some(url) => div()
            .size(px(size))
            .flex_none()
            .rounded_full()
            .overflow_hidden()
            .child(
                img(SharedString::from(url.to_owned()))
                    .size_full()
                    .object_fit(ObjectFit::Cover),
            ),
        None => person_avatar(name, size),
    }
}

/// The signed-in account, so transcripts skip "sent by" on the viewer's own
/// messages. Hosts set it when the account changes.
#[derive(Clone, Default)]
pub struct ViewerAccount(pub Option<String>);
impl Global for ViewerAccount {}

/// Attribution worth showing to this viewer: agents and Slack always, a
/// workspace member only when it isn't the viewer.
pub fn visible_sender(
    sender: Option<zuse_protocol::presentation::intern_message::InternSender>,
    cx: &App,
) -> Option<zuse_protocol::presentation::intern_message::InternSender> {
    let viewer = cx
        .try_global::<ViewerAccount>()
        .and_then(|v| v.0.as_deref());
    sender.filter(|sender| {
        sender
            .person
            .as_ref()
            .is_none_or(|person| Some(person.subject.as_str()) != viewer)
    })
}

pub fn sender_footer(body: String, timestamp: i64) -> Div {
    let time = chrono::DateTime::from_timestamp_millis(timestamp)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%-I:%M %p")
                .to_string()
        })
        .unwrap_or_default();
    row()
        .justify_end()
        .gap(px(10.))
        .pt(px(6.))
        .text_size(px(11.))
        .text_color(rgb(0x858585))
        .child(
            div()
                .id(SharedString::from(format!(
                    "copy-intern-message-{timestamp}"
                )))
                .role(Role::Button)
                .aria_label("Copy message")
                .cursor_pointer()
                .child(icon("copy").size(px(12.)))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(body.clone()))
                }),
        )
        .child(time)
}

fn remove_link(
    id: impl Into<SharedString>,
    label: &'static str,
    action: InternAction,
    cx: &Context<IssuePanel>,
) -> Stateful<Div> {
    button(id, "")
        .aria_label(label)
        .px(px(4.))
        .py(px(4.))
        .text_color(rgb(MUTED))
        .child(icon("close").size(px(11.)))
        .on_click(cx.listener(move |this, _, _, cx| this.emit(action.clone(), cx)))
}
/// A property edited where it sits: the field, then a quiet save/cancel line.
fn inline_field(
    input: Entity<TextInput>,
    large: bool,
    multiline: bool,
    cx: &Context<IssuePanel>,
) -> Div {
    column()
        .w_full()
        .gap(px(4.))
        .child(
            div()
                .w_full()
                .mx(px(-6.))
                .px(px(6.))
                .py(px(if large { 2. } else { 1. }))
                .rounded(px(6.))
                .border_1()
                .border_color(rgb(0x363636))
                .bg(rgb(0x121212))
                .child(input),
        )
        .child(inline_actions("Save", multiline, cx))
}
/// A comment or reply box with its send action inside the frame.
fn inline_composer(
    input: Entity<TextInput>,
    verb: &'static str,
    quote: Option<Div>,
    cx: &Context<IssuePanel>,
) -> Div {
    column()
        .w_full()
        .gap(px(4.))
        .px(px(10.))
        .pt(px(4.))
        .pb(px(8.))
        .rounded(px(10.))
        .border_1()
        .border_color(rgb(0x2e2e2e))
        .bg(rgb(0x121212))
        .children(quote)
        .child(input)
        .child(inline_actions(verb, true, cx))
}
fn inline_actions(verb: &'static str, multiline: bool, cx: &Context<IssuePanel>) -> Div {
    row()
        .gap(px(4.))
        .text_size(px(11.))
        .child(
            div()
                .flex_1()
                .text_color(rgb(0x555555))
                .child(if multiline {
                    "Enter to save · Shift+Enter for a new line"
                } else {
                    "Enter to save"
                }),
        )
        .child(
            button("issue-inline-cancel", "Cancel")
                .py(px(3.))
                .text_color(rgb(MUTED))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.editor = None;
                    this.error = None;
                    cx.notify();
                })),
        )
        .child(
            button("issue-inline-save", verb)
                .py(px(3.))
                .bg(rgb(0x262626))
                .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
        )
}

// Activity glyphs: tiny 5×5 pixel marks, drawn rather than loaded, for a
// quiet retro feel next to the regular line icons.
const GLYPH_PLUS: &[&str] = &["..#..", "..#..", "#####", "..#..", "..#.."];
const GLYPH_DOT: &[&str] = &[".###.", "#####", "#####", "#####", ".###."];
const GLYPH_BRANCH: &[&str] = &["#...#", "#...#", "#..#.", "#.#..", "##..."];
const GLYPH_CHAT: &[&str] = &["#####", "#...#", "#...#", "#####", ".#..."];
const GLYPH_PERSON: &[&str] = &[".###.", ".###.", "..#..", "#####", "#...#"];
const GLYPH_PROMPT: &[&str] = &["#....", ".#...", "..#..", ".#...", "#.###"];
const GLYPH_BARS: &[&str] = &["....#", "..#.#", "..#.#", "#.#.#", "#.#.#"];
const GLYPH_PENCIL: &[&str] = &["...##", "..##.", ".##..", "##...", "#...."];
const GLYPH_REPLY: &[&str] = &["#....", "#....", "#...#", "#####", "....#"];
const GLYPH_DOTS: &[&str] = &["#.#.#", ".....", "#.#.#", ".....", "#.#.#"];

fn activity_glyph(event: &InternIssueActivity) -> (&'static [&'static str], u32) {
    let text = event.text.as_str();
    match event.kind.as_str() {
        "created" => (GLYPH_PLUS, 0x8a8a8a),
        "pullRequest" if text.starts_with("Unlinked") => (GLYPH_BRANCH, 0x6a6a6a),
        "pullRequest" => (GLYPH_BRANCH, 0xd9bf60),
        "thread" if text.starts_with("Unlinked") => (GLYPH_CHAT, 0x6a6a6a),
        "thread" => (GLYPH_CHAT, 0x7aa2f7),
        "comment" => (GLYPH_CHAT, 0x9aa3b2),
        "question" => (GLYPH_PERSON, NEEDS_YOU),
        "closed" if text.starts_with("Merged") => (GLYPH_DOT, 0x00b80a),
        "closed" => (GLYPH_DOT, 0x6a6a6a),
        "workerReport" if text.starts_with("Worker failed") => (GLYPH_PROMPT, 0xe5736b),
        "workerReport" if text.starts_with("Worker needs input") => (GLYPH_PROMPT, 0xd9bf60),
        "workerReport" => (GLYPH_PROMPT, 0x4fc1b0),
        "updated" if text.starts_with("Status changed to ") => {
            let status = InternIssueStatus::ALL
                .iter()
                .find(|s| text["Status changed to ".len()..].starts_with(s.label()))
                .copied()
                .unwrap_or(InternIssueStatus::Todo);
            (GLYPH_DOT, status_color(status))
        }
        "updated" if text.starts_with("Priority") => (GLYPH_BARS, 0xe0965a),
        "updated" if text.starts_with("Assigned") || text.starts_with("Removed assignee") => {
            (GLYPH_PERSON, 0xa78bfa)
        }
        _ => (GLYPH_PENCIL, 0x8a8a8a),
    }
}
fn pixel_glyph(rows: &'static [&'static str], color: u32) -> Div {
    const CELL: f32 = 2.;
    div().size(px(12.)).flex_none().child(
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let cols = rows.iter().map(|r| r.len()).max().unwrap_or(0) as f32;
                let x0 = bounds.origin.x + (bounds.size.width - px(cols * CELL)) / 2.;
                let y0 = bounds.origin.y + (bounds.size.height - px(rows.len() as f32 * CELL)) / 2.;
                for (y, line) in rows.iter().enumerate() {
                    for (x, c) in line.bytes().enumerate() {
                        if c == b'#' {
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(x0 + px(x as f32 * CELL), y0 + px(y as f32 * CELL)),
                                    size(px(CELL), px(CELL)),
                                ),
                                rgb(color),
                            ));
                        }
                    }
                }
            },
        )
        .size(px(12.)),
    )
}
/// Replaces `id` only where it stands alone, not inside a longer ID.
fn replace_whole_id(text: &str, id: &str, with: &str) -> String {
    if id.is_empty() {
        return text.to_owned();
    }
    let part = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(id) {
        let before = rest[..at].chars().next_back();
        let after = rest[at + id.len()..].chars().next();
        out.push_str(&rest[..at]);
        if before.is_some_and(part) || after.is_some_and(part) {
            out.push_str(id);
        } else {
            out.push_str(with);
        }
        rest = &rest[at + id.len()..];
    }
    out.push_str(rest);
    out
}
fn pr_title(pr: &InternIssuePullRequest) -> SensitiveText {
    SensitiveText::new(if pr.title.is_empty() {
        "Pull request".to_owned()
    } else {
        pr.title.clone()
    })
}
fn pr_label(pr: &InternIssuePullRequest) -> String {
    let parts: Vec<_> = pr.url.trim_end_matches('/').rsplit('/').collect();
    format!(
        "{}#{}",
        parts.get(2).unwrap_or(&""),
        parts.first().unwrap_or(&"")
    )
}
fn priority_icon(priority: InternIssuePriority) -> Div {
    let count = match priority {
        InternIssuePriority::Low => 1,
        InternIssuePriority::Normal => 2,
        _ => 3,
    };
    let mut bars = row().items_end().h(px(12.)).gap(px(2.));
    for i in 0..3 {
        bars = bars.child(
            div()
                .w(px(2.5))
                .h(px(4. + i as f32 * 3.))
                .rounded(px(1.))
                .bg(rgb(if i < count { 0x929292 } else { 0x343434 })),
        );
    }
    bars
}
/// "now", "5m", "3h", "2d": the row's narrow time column.
fn short_time(millis: i64) -> String {
    let seconds = (chrono::Utc::now().timestamp_millis() - millis).max(0) / 1000;
    match seconds {
        s if s < 60 => "now".into(),
        s if s < 3600 => format!("{}m", s / 60),
        s if s < 86400 => format!("{}h", s / 3600),
        s if s < 86400 * 7 => format!("{}d", s / 86400),
        s => format!("{}w", s / (86400 * 7)),
    }
}
fn relative_time(millis: i64) -> String {
    let seconds = (chrono::Utc::now().timestamp_millis() - millis).max(0) / 1000;
    if seconds < 60 {
        "Just now".into()
    } else if seconds < 3600 {
        format!("{}m ago", seconds / 60)
    } else if seconds < 86400 {
        format!("{}h ago", seconds / 3600)
    } else {
        format!("{}d ago", seconds / 86400)
    }
}
