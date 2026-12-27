//! Stacks and the merge queue on the pull request surfaces. The engine
//! hosting the repository does the work; these follow it and send requests.
use crate::pull_request_detail::OpenPullRequestChat;
use crate::tooltip::TooltipExt as _;
use crate::{state::AppState, theme::Theme};
use gpui::{
    AnyElement, App, Context, Entity, SharedString, Subscription, Task, Window, div, prelude::*, px,
};
use std::time::Duration;
use zuse_protocol::{
    ChangeRequestMergeMethod as Method, ChangeRequestStackEntry,
    pull_request_flows::{
        CAPABILITY, MergeQueueEntry, MergeQueueState, MergeService, PullRequestFlows,
        PullRequestStack, RestackState, RestackStep, StartedPullRequest,
    },
};
use zuse_rpc::{RpcError, methods};
use zuse_viewport::privacy::SensitiveText;

const METHODS: [(&str, Method); 3] = [
    ("Squash and merge", Method::Squash),
    ("Merge commit", Method::Merge),
    ("Rebase and merge", Method::Rebase),
];

/// How a few words of status read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Tone {
    Quiet,
    Running,
    Good,
    Attention,
    Bad,
    Merged,
}

impl Tone {
    pub(crate) fn color(self, theme: &Theme) -> gpui::Hsla {
        match self {
            Self::Quiet | Self::Running => theme.text_muted,
            Self::Good => theme.success,
            Self::Attention => theme.warning,
            Self::Bad => theme.danger,
            Self::Merged => theme.merged(),
        }
    }
}

/// "2nd in queue".
fn place(position: usize) -> String {
    let suffix = match (position % 100, position % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    };
    format!("{position}{suffix} in queue")
}

fn queue_status(entry: &MergeQueueEntry) -> (String, Tone) {
    let tone = match entry.state {
        MergeQueueState::Merged => Tone::Merged,
        MergeQueueState::Removed => Tone::Bad,
        MergeQueueState::Updating | MergeQueueState::Merging => Tone::Running,
        _ => Tone::Quiet,
    };
    let label = match (entry.state, entry.position) {
        (MergeQueueState::Queued, Some(position)) => place(position),
        _ => entry.state.label().to_owned(),
    };
    (label, tone)
}

fn active(flows: &PullRequestFlows, url: &str) -> bool {
    flows
        .queued(url)
        .is_some_and(|entry| !entry.state.finished())
}

fn merged(flows: &PullRequestFlows, url: &str) -> bool {
    flows
        .queued(url)
        .is_some_and(|entry| entry.state == MergeQueueState::Merged)
}

/// A chat has the conflict and is working on it, so there is nothing else to
/// do here.
fn handed_over(stack: &PullRequestStack, flows: &PullRequestFlows, url: &str) -> bool {
    flows
        .stack_restack(Some(stack), url)
        .filter(|restack| restack.state == RestackState::Conflict && restack.chat_id.is_some())
        .and_then(|restack| {
            restack
                .items
                .iter()
                .find(|item| item.step == RestackStep::Conflict)
        })
        .is_some_and(|item| stack.entries.iter().any(|pr| pr.url == item.url))
}

/// The first of `members` that couldn't merge. The rest left with it.
fn stopped<'a>(
    members: impl IntoIterator<Item = &'a MergeQueueEntry>,
) -> Option<&'a MergeQueueEntry> {
    members
        .into_iter()
        .filter(|entry| entry.state == MergeQueueState::Removed)
        .min_by_key(|entry| (entry.added_at, entry.number))
}

/// What the stack's heading offers.
#[derive(Debug, Default, PartialEq)]
struct StackActions {
    /// Why it is needed.
    restack: Option<String>,
    merge: MergeAction,
}

/// The one button for merging the stack. It stays in place through all of
/// this rather than coming and going.
#[derive(Debug, Default, PartialEq)]
enum MergeAction {
    #[default]
    None,
    Merge,
    /// Not now, and why when the stack itself doesn't say.
    Off(Option<String>),
    /// Take out the lowest one still waiting, and the rest with it. `None`
    /// while the last one is merging.
    Stop(Option<String>),
}

fn stack_actions(stack: &PullRequestStack, flows: &PullRequestFlows, url: &str) -> StackActions {
    let busy = flows
        .stack_restack(Some(stack), url)
        .is_some_and(|restack| restack.state == RestackState::Running)
        || handed_over(stack, flows, url);
    let waiting = stack
        .entries
        .iter()
        .filter(|pr| active(flows, &pr.url))
        .count();
    let group = flows.queued(url).and_then(|entry| entry.stack.as_ref());
    let mut merging = flows
        .queue
        .iter()
        .filter(|entry| {
            !entry.state.finished()
                && entry.stack.is_some()
                && (entry.stack.as_ref() == group
                    || stack.entries.iter().any(|pr| pr.url == entry.url))
        })
        .peekable();
    let draft = stack.entries.iter().rev().find(|pr| pr.is_draft);
    let merge = if merging.peek().is_some() {
        MergeAction::Stop(
            merging
                .find(|entry| entry.state != MergeQueueState::Merging)
                .map(|entry| entry.url.clone()),
        )
    } else if stack.entries.len() < 2 {
        MergeAction::None
    } else if let Some(draft) = draft {
        MergeAction::Off(Some(format!("#{} is a draft", draft.number)))
    } else if busy || waiting == stack.entries.len() {
        MergeAction::Off(None)
    } else {
        MergeAction::Merge
    };
    StackActions {
        restack: stack
            .entries
            .iter()
            .rev()
            .find_map(|pr| pr.needs_restack.clone())
            .filter(|_| !busy && waiting == 0),
        merge,
    }
}

/// A pull request left alone in its stack still shows it while it needs a
/// restack, or one is under way or stopped.
fn restack_pending(stack: Option<&PullRequestStack>, flows: &PullRequestFlows, url: &str) -> bool {
    stack.is_some_and(|stack| stack.entries.iter().any(|pr| pr.needs_restack.is_some()))
        || flows
            .stack_restack(stack, url)
            .is_some_and(|restack| restack.state != RestackState::Done)
}

/// What a stack's row says about `url`.
fn stack_status(
    stack: Option<&PullRequestStack>,
    flows: &PullRequestFlows,
    url: &str,
) -> Option<(String, Tone)> {
    let queued = flows
        .queued(url)
        .filter(|entry| entry.state != MergeQueueState::Removed);
    if let Some(entry) = queued {
        return Some(queue_status(entry));
    }
    if let Some(restack) = flows.restack(url)
        && let Some(item) = restack.items.iter().find(|item| item.url == url)
    {
        let running = restack.state == RestackState::Running;
        match item.step {
            RestackStep::Conflict if restack.state == RestackState::Conflict => {
                return Some(("Conflict".into(), Tone::Bad));
            }
            RestackStep::Waiting if running => return Some(("Waiting".into(), Tone::Quiet)),
            RestackStep::Rebasing if running => return Some(("Rebasing".into(), Tone::Running)),
            RestackStep::Done if running => return Some(("Restacked".into(), Tone::Good)),
            _ => {}
        }
    }
    stack?
        .entries
        .iter()
        .any(|pr| pr.url == url && pr.needs_restack.is_some())
        .then(|| ("Needs restack".into(), Tone::Attention))
}

/// What is under a stack.
#[derive(Debug, Clone, PartialEq)]
struct Note {
    text: String,
    tone: Tone,
    /// The chat a conflict went to.
    chat_id: Option<String>,
    /// The pull request it can be cleared through, once nobody is on it.
    clear: Option<String>,
}

/// Why a restack or a merge of the stack stopped. How far one has come shows
/// on the rows themselves.
fn stack_note(stack: &PullRequestStack, flows: &PullRequestFlows, url: &str) -> Option<Note> {
    let restack = flows.stack_restack(Some(stack), url);
    let group = flows.queued(url).and_then(|entry| entry.stack.as_ref());
    let members: Vec<_> = flows
        .queue
        .iter()
        .filter(|entry| group.is_some() && entry.stack.as_ref() == group)
        .collect();
    if members.iter().any(|entry| !entry.state.finished()) {
        return None;
    }
    let stopped = stopped(members);
    if let Some(restack) = restack
        && stopped.is_none_or(|stopped| restack.updated_at >= stopped.updated_at)
    {
        let resolving = handed_over(stack, flows, url);
        let item = restack
            .items
            .iter()
            .find(|item| item.step == RestackStep::Conflict)
            .or(restack.items.first());
        return Some(Note {
            text: restack.message.clone()?,
            tone: if resolving { Tone::Quiet } else { Tone::Bad },
            chat_id: restack.chat_id.clone(),
            clear: item.filter(|_| !resolving).map(|item| item.url.clone()),
        });
    }
    let stopped = stopped?;
    Some(Note {
        text: format!(
            "Stopped at #{}: {}.",
            stopped.number,
            stopped.reason.as_deref().unwrap_or("It left the queue")
        ),
        tone: Tone::Bad,
        chat_id: None,
        clear: Some(stopped.url.clone()),
    })
}

/// Whether `url` can queue on its own: what it is stacked on merges first.
fn can_queue(stack: &PullRequestStack, flows: &PullRequestFlows, url: &str) -> bool {
    stack
        .entries
        .iter()
        .skip_while(|pr| pr.url != url)
        .nth(1)
        .is_none_or(|below| active(flows, &below.url) || merged(flows, &below.url))
}

/// One line of a stack.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StackRow {
    pub pull: ChangeRequestStackEntry,
    pub merged: bool,
}

/// `stack` top first, each pull request once: the open ones, then those its
/// merge already landed, in the order they were stacked.
fn stack_rows(
    stack: &[ChangeRequestStackEntry],
    flows: &PullRequestFlows,
    url: &str,
) -> Vec<StackRow> {
    let mut rows: Vec<_> = stack
        .iter()
        // GitHub's list can still have one that has just merged.
        .filter(|pull| !merged(flows, &pull.url))
        .map(|pull| StackRow {
            pull: pull.clone(),
            merged: false,
        })
        .collect();
    let Some(group) = flows.queued(url).and_then(|entry| entry.stack.as_ref()) else {
        return rows;
    };
    let mut members: Vec<_> = flows
        .queue
        .iter()
        .filter(|entry| entry.stack.as_ref() == Some(group))
        .collect();
    // They were added from the bottom up.
    members.sort_by_key(|entry| std::cmp::Reverse((entry.added_at, entry.number)));
    let row = |entry: &MergeQueueEntry, merged| StackRow {
        pull: stack
            .iter()
            .find(|pull| pull.url == entry.url)
            .cloned()
            .unwrap_or_else(|| ChangeRequestStackEntry {
                number: entry.number,
                title: entry.title.clone(),
                url: entry.url.clone(),
                head_ref_name: entry.head_ref_name.clone(),
                ..Default::default()
            }),
        merged,
    };
    // Once this one merged, GitHub no longer lists those above it.
    if merged(flows, url) {
        for entry in members.iter().filter(|entry| !entry.state.finished()) {
            if rows.iter().all(|row| row.pull.url != entry.url) {
                rows.push(row(entry, false));
            }
        }
    }
    rows.extend(
        members
            .iter()
            .filter(|entry| entry.state == MergeQueueState::Merged)
            .map(|entry| row(entry, true)),
    );
    rows
}

/// A word or two of text that acts, quiet enough to sit in a heading or a row.
fn quiet_action(
    id: impl Into<SharedString>,
    glyph: Option<&'static str>,
    label: &'static str,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let id = id.into();
    let hover = theme.text;
    div()
        .id(id.clone())
        .debug_selector(move || id.to_string())
        .role(gpui::Role::Button)
        .aria_label(label)
        .tab_index(0)
        .flex_none()
        .flex()
        .items_center()
        .gap(px(5.0))
        .text_size(crate::typography::text_xs())
        .text_color(theme.text_muted)
        .cursor_pointer()
        .hover(move |style| style.text_color(hover))
        .children(glyph.map(|glyph| {
            crate::icons::icon(glyph)
                .size(px(12.0))
                .flex_none()
                .text_color(theme.text_muted)
        }))
        .child(label)
}

/// Takes a pull request out of the queue, at the end of its row like the
/// card's other buttons.
fn row_button(
    id: impl Into<SharedString>,
    label: &'static str,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let id = id.into();
    crate::card::pill_button(id.clone(), theme)
        .debug_selector(move || id.to_string())
        .aria_label(label)
        .h(px(24.0))
        .px(px(10.0))
        .text_size(crate::typography::text_xs())
        .child(label)
}

/// Another pull request of the stack can change without this one hearing of it.
const STACK_REFRESH: Duration = Duration::from_secs(2 * 60);

/// Nothing else reads a stack again after GitHub or the engine failed once.
const STACK_TRIES: u32 = 3;
const STACK_RETRY: Duration = Duration::from_secs(3);

/// Keeps `flows` current from the engine on `target`, reconnecting quietly.
fn follow<T: 'static>(
    state: &Entity<AppState>,
    target: Option<String>,
    cx: &mut Context<T>,
    apply: impl Fn(&mut T, Option<PullRequestFlows>, &mut Context<T>) + 'static,
) -> Option<Task<()>> {
    let state = state.read(cx);
    let engine = state.engine().cloned()?;
    let device = target
        .clone()
        .unwrap_or_else(|| engine.engine_info().device_id.clone());
    if !state.device_supports(&device, CAPABILITY) {
        return None;
    }
    Some(cx.spawn(async move |this, cx| {
        let mut delay = 1;
        loop {
            if let Ok(mut stream) = engine
                .client()
                .subscribe_checked(
                    methods::WATCH_PULL_REQUEST_FLOWS,
                    serde_json::json!({ "targetDeviceId": target }),
                )
                .await
            {
                while let Some(value) = stream.recv().await {
                    let Ok(flows) = serde_json::from_value(value) else {
                        break;
                    };
                    if this
                        .update(cx, |this, cx| apply(this, Some(flows), cx))
                        .is_err()
                    {
                        return;
                    }
                    delay = 1;
                }
            }
            if this.update(cx, |this, cx| apply(this, None, cx)).is_err() {
                return;
            }
            cx.background_executor()
                .timer(Duration::from_secs(delay))
                .await;
            delay = (delay * 2).min(60);
        }
    }))
}

/// One pull request's stack and its place in the queue.
pub(crate) struct PullRequestFlowControl {
    state: Entity<AppState>,
    url: String,
    target: Option<String>,
    chat_id: Option<String>,
    flows: Option<PullRequestFlows>,
    stack: Option<PullRequestStack>,
    /// The state the stack was last read for.
    stack_key: String,
    /// The last finished restack already shown in `stack`.
    settled: Option<String>,
    title: Entity<crate::composer::ComposerInput>,
    /// The dialog for a new pull request on top: this one's number and branch.
    starting: Option<(u64, String)>,
    /// GitHub didn't open it: what to say, and the chat its branch has.
    refused: Option<(String, String)>,
    /// The connection dropped during a request, so it may have gone through.
    uncertain: bool,
    /// One was just started on top; the page takes note.
    pub(crate) started_on_top: bool,
    /// Where the dialog is, so the new chat opens there.
    window: Option<gpui::AnyWindowHandle>,
    merge_open: bool,
    menu_focus: gpui::FocusHandle,
    busy: bool,
    error: Option<String>,
    watch: Option<Task<()>>,
    read: Option<Task<()>>,
    action: Option<Task<()>>,
    engine: Option<crate::state::EngineHandle>,
    _refresh: Task<()>,
    _state: Subscription,
    _title: Subscription,
}

impl PullRequestFlowControl {
    pub(crate) fn new(
        state: Entity<AppState>,
        url: String,
        target: Option<String>,
        chat_id: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let observe = cx.observe(&state, |control, _, cx| control.connect(cx));
        let refresh = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(STACK_REFRESH).await;
                let read = this.update(cx, |control: &mut Self, cx| {
                    let stacked = |stack: &PullRequestStack| stack.entries.len() > 1;
                    if control.stack.as_ref().is_some_and(stacked) {
                        control.refresh(cx);
                    }
                });
                if read.is_err() {
                    return;
                }
            }
        });
        let title = cx.new(|cx| {
            crate::composer::ComposerInput::new("Title", cx)
                .with_single_line()
                .with_tab_stop()
        });
        let title_events = cx.subscribe(&title, |control: &mut Self, _, event, cx| match event {
            crate::composer::ComposerInputEvent::Submitted => control.start(cx),
            crate::composer::ComposerInputEvent::Edited => cx.notify(),
            _ => {}
        });
        let mut control = Self {
            state,
            url,
            target,
            chat_id,
            flows: None,
            stack: None,
            stack_key: String::new(),
            settled: None,
            title,
            starting: None,
            refused: None,
            uncertain: false,
            started_on_top: false,
            window: None,
            merge_open: false,
            menu_focus: cx.focus_handle(),
            busy: false,
            error: None,
            watch: None,
            read: None,
            action: None,
            engine: None,
            _refresh: refresh,
            _state: observe,
            _title: title_events,
        };
        control.connect(cx);
        control
    }

    pub(crate) fn set_chat(&mut self, chat_id: String) {
        self.chat_id = Some(chat_id);
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        let engine = self.state.read(cx).engine().cloned();
        let same = match (&self.engine, &engine) {
            (Some(a), Some(b)) => a.same_connection(b),
            (None, None) => true,
            _ => false,
        };
        if same && (self.watch.is_some() || engine.is_none()) {
            return;
        }
        self.watch = follow(
            &self.state,
            self.target.clone(),
            cx,
            |control: &mut Self, flows, cx| {
                control.flows = flows;
                control.read_stack(None, cx);
                cx.notify();
            },
        );
        self.engine = engine;
    }

    /// Read the stack again when this pull request (`detail`) or the work on
    /// its stack changed.
    pub(crate) fn read_stack(&mut self, detail: Option<String>, cx: &mut Context<Self>) {
        let Some(flows) = &self.flows else { return };
        let shown = detail.unwrap_or_else(|| {
            self.stack_key
                .split_once('\n')
                .map_or(String::new(), |(detail, _)| detail.to_owned())
        });
        let group = flows.queued(&self.url).and_then(|e| e.stack.clone());
        let work: Vec<_> = flows
            .queue
            .iter()
            .filter(|e| e.url == self.url || (group.is_some() && e.stack == group))
            .map(|e| (e.number, e.state.finished().then_some(e.state)))
            .collect();
        let restack = flows
            .stack_restack(self.stack.as_ref(), &self.url)
            .map(|r| (&r.id, r.state));
        let key = format!("{shown}\n{work:?}{restack:?}");
        if key == self.stack_key {
            return;
        }
        let ended = flows
            .stack_restack(self.stack.as_ref(), &self.url)
            .filter(|r| r.state == RestackState::Done && self.settled.as_ref() != Some(&r.id))
            .cloned();
        if let Some(restack) = ended {
            if let Some(stack) = &mut self.stack {
                stack.restacked(&restack);
            }
            self.settled = Some(restack.id);
        }
        self.stack_key = key;
        let Some(engine) = self.engine.clone() else {
            return;
        };
        let params = self.params(serde_json::json!({}));
        self.read = Some(cx.spawn(async move |this, cx| {
            let mut stack = None;
            for tries in 1..=STACK_TRIES {
                let result = crate::pull_request_detail::read_request(
                    &engine,
                    methods::GET_PULL_REQUEST_STACK,
                    params.clone(),
                    cx.background_executor().clone(),
                )
                .await;
                // The page still reads without it.
                stack = result
                    .ok()
                    .and_then(|value| serde_json::from_value(value).ok());
                if stack.is_some() || tries == STACK_TRIES {
                    break;
                }
                cx.background_executor().timer(STACK_RETRY).await;
            }
            let _ = this.update(cx, |control, cx| {
                control.read = None;
                if stack.is_some() {
                    control.stack = stack;
                }
                cx.notify();
            });
        }));
    }

    /// Someone asked to see it as it is now, not what was refused earlier.
    pub(crate) fn reload(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.refresh(cx);
        cx.notify();
    }

    /// Read the stack even though nothing here changed.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if let Some((detail, _)) = self.stack_key.split_once('\n') {
            let detail = detail.to_owned();
            self.stack_key.clear();
            self.read_stack(Some(detail), cx);
        }
    }

    fn params(&self, mut extra: serde_json::Value) -> serde_json::Value {
        if extra["url"].is_null() {
            extra["url"] = self.url.clone().into();
        }
        extra["chatId"] = self.chat_id.clone().into();
        extra["targetDeviceId"] = self.target.clone().into();
        extra
    }

    fn send(
        &mut self,
        method: &'static str,
        extra: serde_json::Value,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, serde_json::Value, &mut Context<Self>) + 'static,
    ) {
        let Some(engine) = self.engine.clone().filter(|_| !self.busy) else {
            return;
        };
        let params = self.params(extra);
        self.busy = true;
        self.error = None;
        self.uncertain = false;
        self.merge_open = false;
        self.action = Some(cx.spawn(async move |this, cx| {
            let result = engine.client().call(method, params).await;
            let _ = this.update(cx, |control, cx| {
                control.busy = false;
                match result {
                    Ok(value) => done(control, value, cx),
                    Err(error) => {
                        control.uncertain =
                            matches!(error, RpcError::Transport(_) | RpcError::Closed);
                        control.error = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The host manages stacks and the queue, and has answered.
    pub(crate) fn available(&self) -> bool {
        self.flows.is_some()
    }

    pub(crate) fn entry(&self) -> Option<&MergeQueueEntry> {
        self.flows.as_ref()?.queued(&self.url)
    }

    pub(crate) fn can_queue(&self) -> bool {
        !self.busy
            && !self.queued()
            && matches!((&self.stack, &self.flows), (Some(stack), Some(flows))
                if can_queue(stack, flows, &self.url))
    }

    /// A chat is resolving this one's conflict.
    pub(crate) fn resolving(&self) -> bool {
        self.flows
            .as_ref()
            .and_then(|flows| flows.restack(&self.url))
            .is_some_and(|restack| {
                restack.state == RestackState::Conflict
                    && restack.chat_id.is_some()
                    && restack
                        .items
                        .iter()
                        .any(|item| item.url == self.url && item.step == RestackStep::Conflict)
            })
    }

    /// The queue merges it, or just did and the page hasn't read that yet, so
    /// merging it by hand isn't the next step.
    pub(crate) fn queued(&self) -> bool {
        self.entry()
            .is_some_and(|entry| entry.state != MergeQueueState::Removed)
    }

    /// What "Merge when ready" goes through.
    pub(crate) fn service(&self) -> MergeService {
        self.stack
            .as_ref()
            .map(|stack| stack.merge_service)
            .unwrap_or_default()
    }

    /// Queue it to merge the way the repository merges.
    pub(crate) fn queue(&mut self, cx: &mut Context<Self>) {
        let method = self
            .stack
            .as_ref()
            .and_then(|stack| stack.merge_method)
            .unwrap_or(Method::Squash);
        self.send(
            methods::ADD_TO_MERGE_QUEUE,
            serde_json::json!({ "method": method }),
            cx,
            |_, _, _| {},
        );
    }

    pub(crate) fn status(&self, url: &str) -> Option<(String, Tone)> {
        // On its own in the queue, the card says so.
        if url == self.url && self.entry().is_some_and(|entry| entry.stack.is_none()) {
            return None;
        }
        stack_status(self.stack.as_ref(), self.flows.as_ref()?, url)
    }

    /// `stack`, as GitHub has it, with what its merge already landed.
    pub(crate) fn stack_rows(&self, stack: &[ChangeRequestStackEntry]) -> Vec<StackRow> {
        match &self.flows {
            Some(flows) => stack_rows(stack, flows, &self.url),
            None => stack_rows(stack, &PullRequestFlows::default(), &self.url),
        }
    }

    pub(crate) fn restack_pending(&self) -> bool {
        self.flows
            .as_ref()
            .is_some_and(|flows| restack_pending(self.stack.as_ref(), flows, &self.url))
    }

    /// The branch the whole stack merges into.
    pub(crate) fn trunk(&self) -> Option<&str> {
        self.stack
            .as_ref()
            .map(|stack| stack.base.as_str())
            .filter(|base| !base.is_empty())
    }

    /// When the queue merged this pull request, if it did.
    pub(crate) fn merged_at(&self) -> Option<i64> {
        self.entry()
            .filter(|entry| entry.state == MergeQueueState::Merged)
            .map(|entry| entry.updated_at)
    }

    pub(crate) fn begin_start(
        &mut self,
        number: u64,
        branch: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.starting = Some((number, branch));
        self.refused = None;
        self.uncertain = false;
        self.window = Some(window.window_handle());
        self.error = None;
        window.focus(&gpui::Focusable::focus_handle(self.title.read(cx), cx), cx);
        cx.notify();
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let title = self.title.read(cx).text().trim().to_owned();
        if title.is_empty() || self.starting.is_none() || self.refused.is_some() || self.uncertain {
            return;
        }
        self.send(
            methods::START_STACKED_PULL_REQUEST,
            serde_json::json!({ "title": title }),
            cx,
            |control, value, cx| {
                control.title.update(cx, |input, cx| input.set_text("", cx));
                let started = serde_json::from_value::<StartedPullRequest>(value).ok();
                if let Some(started) = &started
                    && let Some(reason) = &started.refused
                {
                    let text = format!(
                        "GitHub didn't open the pull request: {}. Its branch is pushed and has its own chat.",
                        reason.trim_end_matches('.')
                    );
                    control.refused = Some((text, started.chat_id.clone()));
                    let focus = control.menu_focus.clone();
                    if let Some(window) = control.window {
                        let _ = window.update(cx, |_, window, cx| window.focus(&focus, cx));
                    }
                    return;
                }
                control.starting = None;
                control.started_on_top = true;
                control.refresh(cx);
                if let Some(started) = started
                    && let Some(window) = control.window
                {
                    let open = Box::new(OpenPullRequestChat(started.chat_id, started.url));
                    let _ = window.update(cx, |_, window, cx| window.dispatch_action(open, cx));
                }
            },
        );
    }

    /// The queue's word on this pull request, for the status card. Why its
    /// stack stopped is under the stack.
    pub(crate) fn queue_line(&self) -> Option<(String, Tone, Option<String>)> {
        let entry = self
            .entry()
            .filter(|entry| entry.stack.is_none() || entry.state != MergeQueueState::Removed)?;
        let (label, tone) = queue_status(entry);
        let about = entry
            .reason
            .as_deref()
            .or_else(|| (entry.service == MergeService::Github).then_some("GitHub's merge queue"));
        let line = match about {
            Some(about) => format!("{label} · {about}"),
            None => label,
        };
        Some((line, tone, entry.reason.clone()))
    }

    pub(crate) fn remove_button(
        entity: &Entity<Self>,
        theme: &Theme,
        cx: &App,
    ) -> Option<AnyElement> {
        let control = entity.read(cx);
        let entry = control.entry()?;
        // A stack has its own way to stop.
        if entry.stack.is_some()
            || matches!(
                entry.state,
                MergeQueueState::Merging | MergeQueueState::Merged
            )
        {
            return None;
        }
        let label = if entry.state.finished() {
            "Clear"
        } else {
            "Remove"
        };
        let entity = entity.clone();
        Some(
            row_button("pr-queue-remove", label, theme)
                .when(control.busy, |el| el.opacity(0.5))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    entity.update(cx, |control, cx| {
                        control.send(
                            methods::REMOVE_FROM_MERGE_QUEUE,
                            serde_json::json!({}),
                            cx,
                            |_, _, _| {},
                        )
                    })
                })
                .into_any_element(),
        )
    }

    /// Restack and merge, for the stack section's heading. The merge button
    /// keeps its place, dimmed, while the stack is read and while it can't
    /// merge.
    pub(crate) fn stack_actions(
        entity: &Entity<Self>,
        stacked: bool,
        theme: &Theme,
        cx: &App,
    ) -> AnyElement {
        let control = entity.read(cx);
        let merge_button = || {
            quiet_action(
                "pr-stack-merge",
                Some(crate::icons::GIT_MERGE),
                "Merge stack",
                theme,
            )
        };
        let off = |why: Option<String>| {
            merge_button()
                .opacity(0.5)
                .cursor_default()
                .when_some(why, |el, why| el.tip(why))
                .into_any_element()
        };
        let (Some(flows), Some(stack)) = (&control.flows, &control.stack) else {
            let reading =
                control.read.is_some() || (control.flows.is_none() && control.watch.is_some());
            return if stacked && reading && control.stack.is_none() {
                off(None)
            } else {
                gpui::Empty.into_any_element()
            };
        };
        let StackActions { restack, merge } = stack_actions(stack, flows, &control.url);
        let busy = control.busy;
        // GitHub's queue picks the method itself.
        let direct = stack.merge_service == MergeService::Github;
        let menu = control.merge_open.then(|| {
            let (outside, escape) = (entity.clone(), entity.clone());
            gpui::deferred(
                crate::popover::popover_card(theme)
                    .id("pr-stack-merge-menu")
                    .absolute()
                    .top_full()
                    .right_0()
                    .mt(px(4.0))
                    .w(px(180.0))
                    .flex()
                    .flex_col()
                    .bg(crate::popover::surface_bg(theme))
                    .occlude()
                    .track_focus(&control.menu_focus)
                    .on_key_down(move |event: &gpui::KeyDownEvent, _, cx| {
                        if event.keystroke.key == "escape" {
                            cx.stop_propagation();
                            escape.update(cx, |control, cx| control.close_merge(cx));
                        }
                    })
                    .on_mouse_down_out(move |_, _, cx| {
                        outside.update(cx, |control, cx| control.close_merge(cx))
                    })
                    .children(METHODS.map(|(label, method)| {
                        let entity = entity.clone();
                        crate::popover::menu_row(theme, false, label)
                            .id(label)
                            .role(gpui::Role::MenuItem)
                            .tab_index(0)
                            .text_size(crate::typography::text_xs())
                            .child(label)
                            .on_click(move |_, _, cx| {
                                entity.update(cx, |control, cx| control.merge_stack(method, cx))
                            })
                    })),
            )
        });
        let (for_restack, for_merge) = (entity.clone(), entity.clone());
        div()
            .flex()
            .items_center()
            .gap(px(12.0))
            .when(busy, |el| el.opacity(0.5))
            .children(restack.map(|why| {
                quiet_action(
                    "pr-stack-restack",
                    Some(crate::icons::REFRESH),
                    "Restack",
                    theme,
                )
                .tip(why)
                .on_click(move |_, _, cx| {
                    for_restack.update(cx, |control, cx| {
                        control.send(
                            methods::RESTACK_PULL_REQUESTS,
                            serde_json::json!({}),
                            cx,
                            |_, _, _| {},
                        )
                    })
                })
            }))
            .child(match merge {
                MergeAction::None => gpui::Empty.into_any_element(),
                MergeAction::Off(why) => off(why),
                MergeAction::Stop(None) => {
                    quiet_action("pr-stack-stop", None, "Stop merging", theme)
                        .opacity(0.5)
                        .cursor_default()
                        .into_any_element()
                }
                MergeAction::Stop(Some(url)) => {
                    quiet_action("pr-stack-stop", None, "Stop merging", theme)
                        .on_click(move |_, _, cx| {
                            for_merge.update(cx, |control, cx| {
                                control.send(
                                    methods::REMOVE_FROM_MERGE_QUEUE,
                                    serde_json::json!({ "url": url }),
                                    cx,
                                    |_, _, _| {},
                                )
                            })
                        })
                        .into_any_element()
                }
                MergeAction::Merge => div()
                    .relative()
                    .child(
                        merge_button()
                            // Not over the open menu.
                            .when(!control.merge_open, |el| {
                                el.tip("Merge from the bottom up, each once its checks pass")
                            })
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation()
                            })
                            .on_click(move |_, window, cx| {
                                for_merge.update(cx, |control, cx| {
                                    if direct {
                                        control.merge_stack(Method::Squash, cx);
                                    } else {
                                        control.merge_open = !control.merge_open && !control.busy;
                                        if control.merge_open {
                                            window.focus(&control.menu_focus, cx);
                                        }
                                        cx.notify();
                                    }
                                })
                            }),
                    )
                    .children(menu)
                    .into_any_element(),
            })
            .into_any_element()
    }

    fn close_merge(&mut self, cx: &mut Context<Self>) {
        self.merge_open = false;
        cx.notify();
    }

    fn merge_stack(&mut self, method: Method, cx: &mut Context<Self>) {
        self.send(
            methods::MERGE_PULL_REQUEST_STACK,
            serde_json::json!({ "method": method }),
            cx,
            |_, _, _| {},
        );
    }

    /// Under the stack: why the last thing asked of it stopped.
    pub(crate) fn footer(entity: &Entity<Self>, theme: &Theme, cx: &App) -> Option<AnyElement> {
        let control = entity.read(cx);
        let flows = control.flows.as_ref()?;
        let note = control
            .error
            .clone()
            // The dialog shows its own.
            .filter(|_| control.starting.is_none())
            .map(|text| Note {
                text,
                tone: Tone::Bad,
                chat_id: None,
                clear: Some(control.url.clone()),
            })
            .or_else(|| stack_note(control.stack.as_ref()?, flows, &control.url))?;
        let chat = note.chat_id.filter(|id| {
            control.chat_id.as_ref() != Some(id)
                && control
                    .state
                    .read(cx)
                    .chats
                    .iter()
                    .any(|chat| chat.id == *id)
        });
        Some(
            div()
                .mt(px(4.0))
                .px(px(8.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_size(crate::typography::text_xs())
                .line_height(px(16.0))
                .child(
                    div()
                        .id("pr-stack-note")
                        .debug_selector(|| "pr-stack-note".into())
                        .flex_1()
                        .min_w_0()
                        .text_color(note.tone.color(theme))
                        .child(SensitiveText::new(note.text)),
                )
                .children(chat.map(|id| {
                    quiet_action("pr-stack-open-chat", None, "Open chat", theme).on_click(
                        move |_, window, cx| {
                            window.dispatch_action(
                                Box::new(OpenPullRequestChat(id.clone(), None)),
                                cx,
                            )
                        },
                    )
                }))
                .children(note.clear.map(|url| {
                    let entity = entity.clone();
                    quiet_action("pr-stack-clear", None, "Clear", theme).on_click(
                        move |_, _, cx| {
                            entity.update(cx, |control, cx| control.clear(url.clone(), cx))
                        },
                    )
                }))
                .into_any_element(),
        )
    }

    fn clear(&mut self, url: String, cx: &mut Context<Self>) {
        if self.error.take().is_some() {
            cx.notify();
            return;
        }
        self.send(
            methods::REMOVE_FROM_MERGE_QUEUE,
            serde_json::json!({ "url": url }),
            cx,
            |_, _, _| {},
        );
    }

    fn close_start(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            self.starting = None;
            self.error = None;
            cx.notify();
        }
    }

    /// Asks only for the title of a new pull request on top: the branch,
    /// worktree, draft pull request and chat follow from it.
    pub(crate) fn start_dialog(
        entity: &Entity<Self>,
        window: &Window,
        cx: &App,
    ) -> Option<AnyElement> {
        use crate::popover;
        let control = entity.read(cx);
        let (number, branch) = control.starting.as_ref()?;
        let theme = Theme::of(cx).for_popup();
        let ready =
            !control.busy && !control.uncertain && !control.title.read(cx).text().trim().is_empty();
        let (for_key, for_cancel, for_start) = (entity.clone(), entity.clone(), entity.clone());
        let problem = |text: String| {
            div()
                .text_size(crate::typography::text_xs())
                .text_color(theme.danger)
                .child(SensitiveText::new(text))
        };
        let refused = control.refused.clone();
        let card = popover::dialog_card(&theme)
            .w(px(420.0))
            .gap(px(12.0))
            .track_focus(&control.menu_focus)
            .on_key_down(move |event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    for_key.update(cx, |control, cx| control.close_start(cx));
                }
            })
            .child(popover::dialog_title(
                &theme,
                &format!("Start a pull request on top of #{number}"),
            ))
            .map(|card| match &refused {
                Some((text, _)) => card.child(problem(text.clone())),
                None => card
                    .child(popover::dialog_body(
                        &theme,
                        format!(
                            "Creates a branch and worktree from {branch}, opens a draft pull request into it, and starts a chat there."
                        ),
                    ))
                    .child(popover::dialog_field(control.title.clone().into_any_element()))
                    .children(control.error.clone().map(|error| {
                        // Starting again could make a second one.
                        problem(if control.uncertain {
                            "The connection dropped, so this may have started. Look for its chat before starting it again.".into()
                        } else {
                            error
                        })
                    })),
            })
            .child(
                popover::dialog_footer(&theme)
                    .mt(px(8.0))
                    .child(
                        popover::btn_ghost(
                            &theme,
                            if refused.is_some() { "Close" } else { "Cancel" },
                            "pr-stack-start-cancel",
                        )
                            .id("pr-stack-start-cancel")
                            .role(gpui::Role::Button)
                            .tab_index(0)
                            .on_click(move |_, _, cx| {
                                for_cancel.update(cx, |control, cx| control.close_start(cx))
                            }),
                    )
                    .child(match refused {
                        // Starting again would make a second branch and chat.
                        Some((_, chat)) => popover::btn_primary(&theme, "Open chat")
                            .id("pr-stack-start-open")
                            .debug_selector(|| "pr-stack-start-open".into())
                            .role(gpui::Role::Button)
                            .tab_index(0)
                            .on_click(move |_, window, cx| {
                                for_start.update(cx, |control, cx| control.close_start(cx));
                                window.dispatch_action(
                                    Box::new(OpenPullRequestChat(chat.clone(), None)),
                                    cx,
                                )
                            }),
                        None => popover::btn_primary(
                            &theme,
                            if control.busy { "Starting…" } else { "Start" },
                        )
                        .id("pr-stack-start-submit")
                        .debug_selector(|| "pr-stack-start-submit".into())
                        .role(gpui::Role::Button)
                        .tab_index(0)
                        .when(!ready, |el| el.opacity(0.5).cursor_default())
                        .when(ready, |el| {
                            el.on_click(move |_, _, cx| {
                                for_start.update(cx, |control, cx| control.start(cx))
                            })
                        }),
                    }),
            );
        Some(popover::modal(
            "pr-stack-start",
            window.viewport_size(),
            card.into_any_element(),
        ))
    }
}

/// The merge queue as lists of pull requests show it.
pub(crate) struct MergeQueue {
    state: Entity<AppState>,
    target: Option<String>,
    flows: Option<PullRequestFlows>,
    busy: bool,
    engine: Option<crate::state::EngineHandle>,
    watch: Option<Task<()>>,
    action: Option<Task<()>>,
}

impl MergeQueue {
    pub(crate) fn new(state: Entity<AppState>) -> Self {
        Self {
            state,
            target: None,
            flows: None,
            busy: false,
            engine: None,
            watch: None,
            action: None,
        }
    }

    /// Follow the engine on `target`, through `state`'s connection.
    pub(crate) fn show(
        &mut self,
        state: &Entity<AppState>,
        target: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let engine = state.read(cx).engine().cloned();
        let same = match (&self.engine, &engine) {
            (Some(a), Some(b)) => a.same_connection(b),
            (None, None) => true,
            _ => false,
        };
        if same && self.target == target && self.watch.is_some() {
            return;
        }
        self.state = state.clone();
        self.target = target.clone();
        self.engine = engine;
        self.flows = None;
        self.watch = follow(&self.state, target, cx, |queue: &mut Self, flows, cx| {
            queue.flows = flows;
            cx.notify();
        });
    }

    /// What is waiting to merge in `repository`. Finished ones show on the
    /// pull request itself.
    pub(crate) fn waiting(&self, repository: &str) -> Vec<MergeQueueEntry> {
        self.flows
            .iter()
            .flat_map(|flows| &flows.queue)
            .filter(|entry| {
                !entry.state.finished() && entry.repository.eq_ignore_ascii_case(repository)
            })
            .cloned()
            .collect()
    }

    pub(crate) fn merged(&self, url: &str) -> bool {
        self.flows.as_ref().is_some_and(|flows| merged(flows, url))
    }

    /// Why `url`, now at `head`, is no longer in the queue.
    pub(crate) fn removal(&self, url: &str, head: &str) -> Option<String> {
        removal(self.flows.as_ref()?, url, head)
    }

    fn remove(&mut self, url: String, cx: &mut Context<Self>) {
        let Some(engine) = self.engine.clone().filter(|_| !self.busy) else {
            return;
        };
        let params = serde_json::json!({ "url": url, "targetDeviceId": self.target });
        self.busy = true;
        self.action = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::REMOVE_FROM_MERGE_QUEUE, params)
                .await;
            let _ = this.update(cx, |queue, cx| {
                queue.busy = false;
                if let Err(error) = result {
                    crate::toast::error(cx, error.to_string());
                }
                cx.notify();
            });
        }));
    }

    /// One waiting pull request, as a row of the board's card.
    pub(crate) fn row(
        entity: &Entity<Self>,
        entry: &MergeQueueEntry,
        (first, last): (bool, bool),
        selected: bool,
        theme: &Theme,
        cx: &App,
    ) -> AnyElement {
        let queue = entity.read(cx);
        let (label, tone) = queue_status(&MergeQueueEntry {
            position: None,
            ..entry.clone()
        });
        let device = queue
            .target
            .clone()
            .or_else(|| queue.state.read(cx).local_device_id.clone());
        let (number, url) = (entry.number, entry.url.clone());
        let remove = (entry.state != MergeQueueState::Merging).then(|| {
            let (entity, url) = (entity.clone(), entry.url.clone());
            // Lit from the row, which changes under the pointer.
            let (fill, hover) = (theme.glass_hover().opacity(0.6), theme.glass_hover());
            div()
                .id(SharedString::from(format!("merge-queue-remove-{number}")))
                .debug_selector(move || format!("merge-queue-remove-{number}"))
                .role(gpui::Role::Button)
                .aria_label("Remove")
                .tab_index(0)
                .flex_none()
                .h(px(24.0))
                .px(px(10.0))
                .flex()
                .items_center()
                .rounded(px(6.0))
                .bg(fill)
                .hover(move |style| style.bg(hover))
                .focus_visible(|style| style.border_1().border_color(theme.accent))
                .text_color(theme.text)
                .cursor_pointer()
                .child("Remove")
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let url = url.clone();
                    entity.update(cx, |queue, cx| queue.remove(url, cx))
                })
        });
        crate::settings::widgets::card_row(theme, first)
            .mx_0()
            .pl(px(16.0))
            .pr(px(16.0))
            .py(px(10.0))
            .when(first, |row| row.rounded_t(px(12.0)))
            .when(last, |row| row.rounded_b(px(12.0)))
            .id(SharedString::from(format!("merge-queue-{number}")))
            .debug_selector(move || format!("merge-queue-{number}"))
            .role(gpui::Role::Link)
            .tab_index(0)
            .min_w_0()
            .flex()
            .flex_nowrap()
            .items_center()
            .gap(px(8.0))
            .text_size(crate::typography::text_xs())
            .when(selected, |row| row.bg(theme.glass_hover()))
            .cursor_pointer()
            .hover(|style| style.bg(theme.glass_hover()))
            .on_click(move |_, window, cx| {
                window.dispatch_action(
                    Box::new(crate::pull_request_detail::OpenPullRequest(
                        url.clone(),
                        device.clone(),
                    )),
                    cx,
                )
            })
            .child(
                div()
                    .w(px(16.0))
                    .flex_none()
                    .text_center()
                    .text_color(theme.text_faint)
                    .children(entry.position.map(|place| place.to_string())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .truncate()
                            .text_size(crate::typography::ui_rems(
                                crate::pull_requests::PR_ROW_TITLE_SIZE,
                            ))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text_strong)
                            .child(SensitiveText::new(entry.title.clone())),
                    )
                    // Under the title, which keeps the width.
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .text_color(theme.text_muted)
                            .child(div().flex_none().child(format!("#{number} · ")))
                            .child(div().flex_none().text_color(tone.color(theme)).child(label))
                            .children(entry.reason.as_ref().map(|reason| {
                                div()
                                    .truncate()
                                    .child(SensitiveText::new(format!(" · {reason}")))
                            })),
                    ),
            )
            .children(remove)
            .into_any_element()
    }
}

/// Those that only left with the one below have nothing of their own to say,
/// and a new commit is a new start.
fn removal(flows: &PullRequestFlows, url: &str, head: &str) -> Option<String> {
    let entry = flows.queued(url)?;
    let members = flows
        .queue
        .iter()
        .filter(|other| other.url == url || (entry.stack.is_some() && other.stack == entry.stack));
    if stopped(members)?.url != url || entry.head_ref_oid != head {
        return None;
    }
    entry.reason.clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use zuse_protocol::pull_request_flows::{PullRequestStackEntry, Restack, RestackItem};

    fn url(number: u64) -> String {
        format!("https://github.com/acme/app/pull/{number}")
    }

    fn stack(behind: Option<u64>) -> PullRequestStack {
        PullRequestStack {
            base: "main".into(),
            entries: [3, 2, 1]
                .map(|number| PullRequestStackEntry {
                    number,
                    url: url(number),
                    needs_restack: (behind == Some(number))
                        .then(|| format!("#{} below it changed", number - 1)),
                    ..Default::default()
                })
                .into(),
            ..Default::default()
        }
    }

    fn entry(number: u64, state: MergeQueueState, reason: Option<&str>) -> MergeQueueEntry {
        MergeQueueEntry {
            url: url(number),
            repository: "acme/app".into(),
            number,
            title: String::new(),
            head_ref_name: format!("change-{number}"),
            head_ref_oid: "a".into(),
            state,
            position: None,
            reason: reason.map(str::to_owned),
            method: Method::Squash,
            service: MergeService::Zuse,
            stack: Some("s".into()),
            added_at: 1,
            updated_at: 5,
        }
    }

    #[test]
    fn a_stack_says_what_needs_a_restack() {
        let flows = PullRequestFlows::default();
        assert_eq!(
            stack_status(Some(&stack(Some(2))), &flows, &url(2)),
            Some(("Needs restack".into(), Tone::Attention))
        );
        assert_eq!(
            stack_actions(&stack(Some(2)), &flows, &url(3)).restack,
            Some("#1 below it changed".into())
        );
        // The row and the button say it already.
        assert_eq!(stack_note(&stack(Some(2)), &flows, &url(3)), None);
    }

    #[test]
    fn the_last_of_a_stack_shows_it_until_it_is_restacked() {
        let mut flows = PullRequestFlows::default();
        let mut alone = stack(Some(3));
        alone.entries.truncate(1);
        assert!(restack_pending(Some(&alone), &flows, &url(3)));
        assert!(stack_actions(&alone, &flows, &url(3)).restack.is_some());
        alone.entries[0].needs_restack = None;
        assert!(!restack_pending(Some(&alone), &flows, &url(3)));
        for (state, pending) in [
            (RestackState::Running, true),
            (RestackState::Conflict, true),
            (RestackState::Done, false),
        ] {
            flows.restacks = vec![Restack {
                state,
                items: vec![RestackItem {
                    number: 3,
                    url: url(3),
                    step: RestackStep::Waiting,
                }],
                ..Default::default()
            }];
            assert_eq!(restack_pending(Some(&alone), &flows, &url(3)), pending);
        }
    }

    #[test]
    fn a_running_restack_outranks_what_it_is_fixing() {
        let flows = PullRequestFlows {
            restacks: vec![Restack {
                items: vec![RestackItem {
                    number: 2,
                    url: url(2),
                    step: RestackStep::Rebasing,
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(
            stack_status(Some(&stack(Some(2))), &flows, &url(2)),
            Some(("Rebasing".into(), Tone::Running))
        );
        assert_eq!(stack_note(&stack(Some(2)), &flows, &url(2)), None);
        // One below it, which the restack doesn't list, says the same.
        assert_eq!(stack_note(&stack(Some(2)), &flows, &url(1)), None);
    }

    #[test]
    fn a_stopped_merge_names_the_first_that_could_not() {
        let mut flows = PullRequestFlows {
            queue: vec![
                entry(2, MergeQueueState::WaitingForChecks, None),
                entry(3, MergeQueueState::Queued, None),
                entry(1, MergeQueueState::Merged, None),
            ],
            ..Default::default()
        };
        assert_eq!(stack_note(&stack(None), &flows, &url(3)), None);
        flows.queue[0] = entry(2, MergeQueueState::Removed, Some("Check build failed"));
        flows.queue[1] = entry(
            3,
            MergeQueueState::Removed,
            Some("#2 below it didn't merge into main"),
        );
        let note = stack_note(&stack(None), &flows, &url(3)).unwrap();
        assert_eq!(
            (note.text.as_str(), note.tone),
            ("Stopped at #2: Check build failed.", Tone::Bad)
        );
        assert_eq!(note.clear, Some(url(2)));
        // The board says it on that one, until its next commit.
        let removal = |number, head| removal(&flows, &url(number), head);
        assert_eq!(removal(2, "a").as_deref(), Some("Check build failed"));
        assert_eq!((removal(2, "b"), removal(3, "a")), (None, None));
        // Said once, not on every row that left with it.
        assert_eq!(stack_status(Some(&stack(None)), &flows, &url(3)), None);
        assert_eq!(
            stack_actions(&stack(None), &flows, &url(3)).merge,
            MergeAction::Merge
        );
    }

    #[test]
    fn a_conflict_a_chat_has_offers_only_that_chat() {
        let mut flows = PullRequestFlows {
            restacks: vec![Restack {
                state: RestackState::Conflict,
                message: Some("Handed over.".into()),
                chat_id: Some("c".into()),
                items: vec![RestackItem {
                    number: 2,
                    url: url(2),
                    step: RestackStep::Conflict,
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        let stack = stack(Some(2));
        assert_eq!(
            stack_actions(&stack, &flows, &url(1)),
            StackActions {
                restack: None,
                merge: MergeAction::Off(None),
            }
        );
        let note = stack_note(&stack, &flows, &url(1)).unwrap();
        assert_eq!(
            (note.tone, note.chat_id.as_deref(), note.clear),
            (Tone::Quiet, Some("c"), None)
        );
        // The chat gave up: it can be tried again.
        flows.restacks[0].state = RestackState::Failed;
        let actions = stack_actions(&stack, &flows, &url(1));
        assert!(actions.restack.is_some() && actions.merge == MergeAction::Merge);
        let note = stack_note(&stack, &flows, &url(1)).unwrap();
        assert_eq!((note.tone, note.clear), (Tone::Bad, Some(url(2))));
    }

    #[test]
    fn one_stacked_on_another_queues_only_after_it() {
        let nothing = PullRequestFlows::default();
        assert!(can_queue(&stack(None), &nothing, &url(1)));
        assert!(!can_queue(&stack(None), &nothing, &url(2)));
        for state in [MergeQueueState::Queued, MergeQueueState::Merged] {
            let flows = PullRequestFlows {
                queue: vec![entry(1, state, None)],
                ..Default::default()
            };
            assert!(can_queue(&stack(None), &flows, &url(2)));
            assert!(!can_queue(&stack(None), &flows, &url(3)));
        }
    }

    #[test]
    fn a_draft_is_named_instead_of_offering_a_merge() {
        let mut stack = stack(None);
        stack.entries[1].is_draft = true;
        let flows = PullRequestFlows::default();
        assert_eq!(
            stack_actions(&stack, &flows, &url(1)).merge,
            MergeAction::Off(Some("#2 is a draft".into()))
        );
    }

    #[test]
    fn a_place_in_the_queue_reads_as_an_ordinal() {
        let words: Vec<_> = [1, 2, 3, 4, 11, 12, 13, 21, 112].map(place).into();
        assert_eq!(words[1], "2nd in queue");
        assert_eq!(words[4], "11th in queue");
        assert_eq!(words[7], "21st in queue");
        assert_eq!(words[8], "112th in queue");
    }

    fn pull(number: u64) -> ChangeRequestStackEntry {
        ChangeRequestStackEntry {
            number,
            url: url(number),
            ..Default::default()
        }
    }

    /// Merged ones come from the engine latest first, whatever their place.
    fn merging(states: [MergeQueueState; 3], finished: [u64; 3]) -> PullRequestFlows {
        let mut queue: Vec<_> = [1, 2, 3]
            .into_iter()
            .zip(states)
            .map(|(number, state)| MergeQueueEntry {
                added_at: number as i64,
                updated_at: finished[number as usize - 1] as i64,
                ..entry(number, state, None)
            })
            .collect();
        queue.sort_by_key(|entry| (entry.state.finished(), std::cmp::Reverse(entry.updated_at)));
        PullRequestFlows {
            queue,
            ..Default::default()
        }
    }

    fn numbers(rows: Vec<StackRow>) -> Vec<(u64, bool)> {
        rows.iter()
            .map(|row| (row.pull.number, row.merged))
            .collect()
    }

    #[test]
    fn a_merging_stack_lists_each_pull_request_once() {
        use MergeQueueState::{Merged, Queued};
        let full = [pull(3), pull(2), pull(1)];
        let flows = merging([Merged, Queued, Queued], [9, 5, 5]);
        // Read before the first one merged, and after.
        for stack in [&full[..], &full[..2]] {
            assert_eq!(
                numbers(stack_rows(stack, &flows, &url(3))),
                [(3, false), (2, false), (1, true)]
            );
        }
        // From the merged one, those above it are still there.
        assert_eq!(
            numbers(stack_rows(&[pull(1)], &flows, &url(1)))
                .iter()
                .map(|(number, _)| *number)
                .collect::<Vec<_>>(),
            [3, 2, 1]
        );
    }

    #[test]
    fn a_merged_stack_keeps_its_order_from_each_of_its_pull_requests() {
        use MergeQueueState::Merged;
        // GitHub can report them out of order.
        let flows = merging([Merged, Merged, Merged], [7, 9, 8]);
        for number in 1..=3 {
            assert_eq!(
                numbers(stack_rows(&[pull(number)], &flows, &url(number))),
                [(3, true), (2, true), (1, true)]
            );
        }
    }

    #[test]
    fn a_merging_stack_cannot_be_merged_again() {
        use MergeQueueState::{Merged, Queued};
        // The stack still has the one that merged.
        let flows = merging([Merged, Queued, Queued], [9, 5, 5]);
        for number in 1..=3 {
            // Stopping starts at the lowest one that can still be taken out.
            assert_eq!(
                stack_actions(&stack(None), &flows, &url(number)).merge,
                MergeAction::Stop(Some(url(2)))
            );
        }
        let last = merging([Merged, Merged, MergeQueueState::Merging], [8, 9, 5]);
        assert_eq!(
            stack_actions(&stack(None), &last, &url(3)).merge,
            MergeAction::Stop(None)
        );
        let alone = PullRequestFlows {
            queue: vec![MergeQueueEntry {
                stack: None,
                ..entry(1, Queued, None)
            }],
            ..Default::default()
        };
        let actions = stack_actions(&stack(None), &alone, &url(2));
        assert_eq!(actions.merge, MergeAction::Merge);
    }
}
