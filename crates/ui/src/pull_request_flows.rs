//! Stacks and the merge queue on the pull request surfaces. The engine
//! hosting the repository does the work; these follow it and send requests.
use crate::tooltip::TooltipExt as _;
use crate::{state::AppState, theme::Theme};
use gpui::{
    AnyElement, App, Context, Entity, SharedString, Subscription, Task, Window, div, prelude::*, px,
};
use std::time::Duration;
use zuse_protocol::{
    ChangeRequestMergeMethod as Method,
    pull_request_flows::{
        CAPABILITY, MergeQueueEntry, MergeQueueState, MergeService, PullRequestFlows,
        PullRequestStack, RestackState, RestackStep, StartedPullRequest,
    },
};
use zuse_rpc::methods;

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

fn queue_status(entry: &MergeQueueEntry) -> (String, Tone) {
    let tone = match entry.state {
        MergeQueueState::Merged => Tone::Merged,
        MergeQueueState::Removed => Tone::Bad,
        MergeQueueState::Updating | MergeQueueState::Merging => Tone::Running,
        _ => Tone::Quiet,
    };
    let label = match (entry.state, entry.position) {
        (MergeQueueState::Queued, Some(place)) => format!("Queued, number {place}"),
        _ => entry.state.label().to_owned(),
    };
    (label, tone)
}

fn service_name(service: MergeService) -> &'static str {
    match service {
        MergeService::Github => "GitHub's merge queue",
        MergeService::Zuse => "Zuse merge queue",
    }
}

/// What a stack's row says about `url`.
fn stack_status(
    stack: Option<&PullRequestStack>,
    flows: &PullRequestFlows,
    url: &str,
) -> Option<(String, Tone)> {
    let queued = flows.queued(url);
    if let Some(entry) = queued.filter(|entry| !entry.state.finished()) {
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
    if stack.is_some_and(|stack| {
        stack
            .entries
            .iter()
            .any(|pr| pr.url == url && pr.needs_restack.is_some())
    }) {
        return Some(("Needs restack".into(), Tone::Attention));
    }
    queued.map(queue_status)
}

/// The one sentence under a stack: why it needs attention, or how far a merge
/// has come.
fn stack_note(
    stack: &PullRequestStack,
    flows: &PullRequestFlows,
    url: &str,
) -> Option<(String, Tone)> {
    let restack = flows.stack_restack(Some(stack), url);
    if restack.is_some_and(|restack| restack.state == RestackState::Running) {
        return None;
    }
    let group = flows.queued(url).and_then(|entry| entry.stack.as_ref());
    let members: Vec<_> = flows
        .queue
        .iter()
        .filter(|entry| group.is_some() && entry.stack.as_ref() == group)
        .collect();
    if members.iter().any(|entry| !entry.state.finished()) {
        let merged = members
            .iter()
            .filter(|entry| entry.state == MergeQueueState::Merged)
            .count();
        return Some((
            format!(
                "Merging from the bottom up. {merged} of {} merged.",
                members.len()
            ),
            Tone::Quiet,
        ));
    }
    let newest = members
        .iter()
        .map(|entry| entry.updated_at)
        .max()
        .unwrap_or_default();
    if let Some(restack) = restack
        && restack.state != RestackState::Done
        && restack.updated_at >= newest
        && let Some(message) = &restack.message
    {
        return Some((message.clone(), Tone::Bad));
    }
    // The first that couldn't merge explains the rest, which left with it.
    if let Some(stopped) = members
        .iter()
        .filter(|entry| entry.state == MergeQueueState::Removed)
        .min_by_key(|entry| entry.number)
        && restack.is_none_or(|restack| newest > restack.updated_at)
    {
        return Some((
            format!(
                "Stopped at #{}: {}",
                stopped.number,
                stopped.reason.as_deref().unwrap_or("It left the queue.")
            ),
            Tone::Bad,
        ));
    }
    stack.entries.iter().rev().find_map(|pr| {
        let why = pr.needs_restack.as_deref()?;
        Some((
            format!("#{} needs a restack: {why}.", pr.number),
            Tone::Attention,
        ))
    })
}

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
    starting: bool,
    merge_open: bool,
    busy: bool,
    error: Option<String>,
    watch: Option<Task<()>>,
    read: Option<Task<()>>,
    action: Option<Task<()>>,
    engine: Option<crate::state::EngineHandle>,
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
        let title = cx.new(|cx| {
            crate::composer::ComposerInput::new("Title", cx)
                .with_single_line()
                .with_text_metrics(crate::typography::TEXT_XS, 16.0)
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
            starting: false,
            merge_open: false,
            busy: false,
            error: None,
            watch: None,
            read: None,
            action: None,
            engine: None,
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
            let result = crate::pull_request_detail::read_request(
                &engine,
                methods::GET_PULL_REQUEST_STACK,
                params,
                cx.background_executor().clone(),
            )
            .await;
            // The page still reads without it.
            let stack = result
                .ok()
                .and_then(|value| serde_json::from_value(value).ok());
            let _ = this.update(cx, |control, cx| {
                if stack.is_some() {
                    control.stack = stack;
                }
                cx.notify();
            });
        }));
    }

    /// Read the stack even though nothing here changed.
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        if let Some((detail, _)) = self.stack_key.split_once('\n') {
            let detail = detail.to_owned();
            self.stack_key.clear();
            self.read_stack(Some(detail), cx);
        }
    }

    fn params(&self, mut extra: serde_json::Value) -> serde_json::Value {
        extra["url"] = self.url.clone().into();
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
        self.merge_open = false;
        self.action = Some(cx.spawn(async move |this, cx| {
            let result = engine.client().call(method, params).await;
            let _ = this.update(cx, |control, cx| {
                control.busy = false;
                match result {
                    Ok(value) => done(control, value, cx),
                    Err(error) => control.error = Some(error.to_string()),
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
        self.available() && !self.busy && self.entry().is_none_or(|entry| entry.state.finished())
    }

    /// What "Merge when ready" goes through.
    pub(crate) fn service(&self) -> MergeService {
        self.stack
            .as_ref()
            .map(|stack| stack.merge_service)
            .unwrap_or_default()
    }

    pub(crate) fn queue(&mut self, method: Method, cx: &mut Context<Self>) {
        self.send(
            methods::ADD_TO_MERGE_QUEUE,
            serde_json::json!({ "method": method }),
            cx,
            |_, _, _| {},
        );
    }

    pub(crate) fn status(&self, url: &str) -> Option<(String, Tone)> {
        stack_status(self.stack.as_ref(), self.flows.as_ref()?, url)
    }

    pub(crate) fn begin_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.starting = true;
        self.error = None;
        window.focus(&gpui::Focusable::focus_handle(self.title.read(cx), cx), cx);
        cx.notify();
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let title = self.title.read(cx).text().trim().to_owned();
        if title.is_empty() {
            return;
        }
        self.send(
            methods::START_STACKED_PULL_REQUEST,
            serde_json::json!({ "title": title }),
            cx,
            |control, value, cx| {
                control.starting = false;
                control.title.update(cx, |input, cx| input.set_text("", cx));
                control.refresh(cx);
                if let Ok(started) = serde_json::from_value::<StartedPullRequest>(value) {
                    control
                        .state
                        .update(cx, |state, cx| state.select_chat(Some(started.chat_id), cx));
                }
            },
        );
    }

    /// The queue's word on this pull request, for the status card.
    pub(crate) fn queue_line(&self) -> Option<(String, Tone, Option<String>)> {
        let entry = self.entry()?;
        let (label, tone) = queue_status(entry);
        let line = match &entry.reason {
            Some(reason) => format!("{label}: {reason}"),
            None => format!("{label} · {}", service_name(entry.service)),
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
        if entry.state == MergeQueueState::Merging || control.busy {
            return None;
        }
        let label = if entry.state.finished() {
            "Clear"
        } else {
            "Remove from the merge queue"
        };
        let entity = entity.clone();
        Some(
            crate::card::icon_button("pr-queue-remove", crate::icons::CLOSE, theme)
                .debug_selector(|| "pr-queue-remove".into())
                .aria_label(label)
                .tip(label)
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

    /// Restack, merge and start-on-top, for the stack section's heading.
    pub(crate) fn stack_actions(entity: &Entity<Self>, theme: &Theme, cx: &App) -> AnyElement {
        let control = entity.read(cx);
        let (Some(flows), Some(stack)) = (&control.flows, &control.stack) else {
            return gpui::Empty.into_any_element();
        };
        let active = |url: &str| flows.queued(url).is_some_and(|e| !e.state.finished());
        let running = flows
            .stack_restack(Some(stack), &control.url)
            .is_some_and(|restack| restack.state == RestackState::Running);
        let merging = stack.entries.iter().any(|pr| active(&pr.url));
        let restack = stack.needs_restack() && !running && !merging;
        let merge =
            stack.entries.len() > 1 && !running && !stack.entries.iter().all(|pr| active(&pr.url));
        let draft = stack.entries.iter().rev().find(|pr| pr.is_draft);
        let busy = control.busy;
        let button = |id: &'static str, glyph: &'static str, label: &'static str, off: bool| {
            crate::card::pill_button(id, theme)
                .debug_selector(move || id.into())
                .aria_label(label)
                .child(
                    crate::icons::icon(glyph)
                        .size(px(12.0))
                        .flex_none()
                        .text_color(theme.text_muted),
                )
                .child(label)
                .when(off, |el| el.opacity(0.5).cursor_default())
        };
        let menu = control.merge_open.then(|| {
            let outside = entity.clone();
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
                    .on_mouse_down_out(move |_, _, cx| {
                        outside.update(cx, |control, cx| {
                            control.merge_open = false;
                            cx.notify();
                        })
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
                                entity.update(cx, |control, cx| {
                                    control.send(
                                        methods::MERGE_PULL_REQUEST_STACK,
                                        serde_json::json!({ "method": method }),
                                        cx,
                                        |_, _, _| {},
                                    )
                                })
                            })
                    })),
            )
        });
        let (for_restack, for_merge, for_start) = (entity.clone(), entity.clone(), entity.clone());
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .when(restack, |el| {
                el.child(
                    button("pr-stack-restack", crate::icons::REFRESH, "Restack", busy).when(
                        !busy,
                        |el| {
                            el.on_click(move |_, _, cx| {
                                for_restack.update(cx, |control, cx| {
                                    control.send(
                                        methods::RESTACK_PULL_REQUESTS,
                                        serde_json::json!({}),
                                        cx,
                                        |_, _, _| {},
                                    )
                                })
                            })
                        },
                    ),
                )
            })
            .when(merge, |el| {
                let off = busy || draft.is_some();
                el.child(
                    div()
                        .relative()
                        .child(
                            button(
                                "pr-stack-merge",
                                crate::icons::GIT_MERGE,
                                "Merge stack",
                                off,
                            )
                            .tip(match draft {
                                Some(pr) => format!("#{} is a draft", pr.number),
                                None => {
                                    "Merge from the bottom up, each once its checks pass".to_owned()
                                }
                            })
                            .when(!off, |el| {
                                el.on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation()
                                })
                                .on_click(move |_, _, cx| {
                                    for_merge.update(cx, |control, cx| {
                                        control.merge_open = !control.merge_open;
                                        cx.notify();
                                    })
                                })
                            }),
                        )
                        .children(menu),
                )
            })
            .child(
                crate::card::icon_button("pr-stack-start", crate::icons::PLUS, theme)
                    .debug_selector(|| "pr-stack-start".into())
                    .aria_label("Start a pull request on top")
                    .tip("Start a pull request on top")
                    .on_click(move |_, window, cx| {
                        for_start.update(cx, |control, cx| control.begin_start(window, cx))
                    }),
            )
            .into_any_element()
    }

    /// Under the stack: the title for a new pull request on top, then what
    /// needs attention or how far a merge has come.
    pub(crate) fn footer(entity: &Entity<Self>, theme: &Theme, cx: &App) -> Option<AnyElement> {
        let control = entity.read(cx);
        let flows = control.flows.as_ref()?;
        let note = control
            .error
            .clone()
            .map(|error| (error, Tone::Bad))
            .or_else(|| stack_note(control.stack.as_ref()?, flows, &control.url));
        if note.is_none() && !control.starting {
            return None;
        }
        let ready = !control.busy && !control.title.read(cx).text().trim().is_empty();
        let (for_start, for_cancel) = (entity.clone(), entity.clone());
        let form = control.starting.then(|| {
            use crate::settings::widgets::{ActionTone, text_action};
            div()
                .id("pr-stack-start-form")
                .debug_selector(|| "pr-stack-start-form".into())
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(div().text_color(theme.text_muted).child(
                    "Opens a draft pull request into this branch, with its own worktree and chat.",
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .px(px(8.0))
                                .py(px(5.0))
                                .rounded(px(7.0))
                                .border_1()
                                .border_color(theme.border)
                                .bg(theme.input_glass_bg())
                                .child(control.title.clone()),
                        )
                        .child(
                            text_action(theme, ActionTone::Quiet, "Cancel")
                                .id("pr-stack-start-cancel")
                                .role(gpui::Role::Button)
                                .tab_index(0)
                                .on_click(move |_, _, cx| {
                                    for_cancel.update(cx, |control, cx| {
                                        control.starting = false;
                                        control.error = None;
                                        cx.notify();
                                    })
                                }),
                        )
                        .child(
                            text_action(
                                theme,
                                ActionTone::Solid,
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
                        ),
                )
        });
        Some(
            div()
                .mt(px(8.0))
                .px(px(8.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .text_size(crate::typography::text_xs())
                .line_height(px(16.0))
                .children(form)
                .children(note.map(|(text, tone)| {
                    div()
                        .id("pr-stack-note")
                        .debug_selector(|| "pr-stack-note".into())
                        .text_color(tone.color(theme))
                        .child(text)
                }))
                .into_any_element(),
        )
    }
}

/// A repository's queue, above its pull requests on the board.
pub(crate) struct MergeQueueList {
    state: Entity<AppState>,
    target: Option<String>,
    repository: Option<String>,
    flows: Option<PullRequestFlows>,
    error: Option<String>,
    busy: bool,
    engine: Option<crate::state::EngineHandle>,
    watch: Option<Task<()>>,
    action: Option<Task<()>>,
}

impl MergeQueueList {
    pub(crate) fn new(state: Entity<AppState>) -> Self {
        Self {
            state,
            target: None,
            repository: None,
            flows: None,
            error: None,
            busy: false,
            engine: None,
            watch: None,
            action: None,
        }
    }

    pub(crate) fn show(
        &mut self,
        target: Option<String>,
        repository: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.repository = repository;
        let engine = self.state.read(cx).engine().cloned();
        let same = match (&self.engine, &engine) {
            (Some(a), Some(b)) => a.same_connection(b),
            (None, None) => true,
            _ => false,
        };
        if same && self.target == target && self.watch.is_some() {
            return;
        }
        self.target = target.clone();
        self.engine = engine;
        self.flows = None;
        self.watch = follow(&self.state, target, cx, |list: &mut Self, flows, cx| {
            list.flows = flows;
            cx.notify();
        });
    }

    fn remove(&mut self, url: String, cx: &mut Context<Self>) {
        let Some(engine) = self.engine.clone().filter(|_| !self.busy) else {
            return;
        };
        let params = serde_json::json!({ "url": url, "targetDeviceId": self.target });
        self.busy = true;
        self.error = None;
        self.action = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::REMOVE_FROM_MERGE_QUEUE, params)
                .await;
            let _ = this.update(cx, |list, cx| {
                list.busy = false;
                list.error = result.err().map(|error| error.to_string());
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for MergeQueueList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        let entries: Vec<MergeQueueEntry> = match (&self.flows, &self.repository) {
            (Some(flows), Some(repository)) => flows
                .queue
                .iter()
                .filter(|entry| entry.repository.eq_ignore_ascii_case(repository))
                .cloned()
                .collect(),
            _ => Vec::new(),
        };
        let Some(first) = entries.first() else {
            return div().into_any_element();
        };
        let heading = match first.service {
            MergeService::Github => "GitHub's merge queue",
            MergeService::Zuse => "Merge queue",
        };
        let device = self
            .target
            .clone()
            .or_else(|| self.state.read(cx).local_device_id.clone());
        let last = entries.len() - 1;
        let rows: Vec<_> = entries
            .into_iter()
            .enumerate()
            .map(|(ix, entry)| {
                let (label, tone) = queue_status(&MergeQueueEntry {
                    position: None,
                    ..entry.clone()
                });
                let url = entry.url.clone();
                let device = device.clone();
                let finished = entry.state.finished();
                div()
                    .id(SharedString::from(format!("merge-queue-{}", entry.number)))
                    .debug_selector({
                        let number = entry.number;
                        move || format!("merge-queue-{number}")
                    })
                    .role(gpui::Role::Link)
                    .tab_index(0)
                    .min_w_0()
                    .px(px(12.0))
                    .py(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .cursor_pointer()
                    .when(ix < last, |el| el.border_b_1().border_color(theme.border))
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
                            .w(px(14.0))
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
                            .child(
                                div()
                                    .truncate()
                                    .text_size(crate::typography::text_sm())
                                    .text_color(if finished {
                                        theme.text_muted
                                    } else {
                                        theme.text
                                    })
                                    .child(entry.title.clone()),
                            )
                            .child(div().truncate().text_color(theme.text_muted).child(
                                match &entry.reason {
                                    Some(reason) => format!("#{} · {reason}", entry.number),
                                    None => format!("#{}", entry.number),
                                },
                            )),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(tone.color(&theme))
                            .child(label),
                    )
                    .child(div().w(px(24.0)).flex_none().when(
                        entry.state != MergeQueueState::Merging,
                        |el| {
                            let url = entry.url.clone();
                            let label = if finished {
                                "Clear from the list"
                            } else {
                                "Remove from the merge queue"
                            };
                            el.child(
                                crate::card::icon_button(
                                    SharedString::from(format!("merge-queue-remove-{ix}")),
                                    crate::icons::CLOSE,
                                    &theme,
                                )
                                .aria_label(label)
                                .tip(label)
                                .on_click(cx.listener(
                                    move |list, _, _, cx| {
                                        cx.stop_propagation();
                                        list.remove(url.clone(), cx)
                                    },
                                )),
                            )
                        },
                    ))
            })
            .collect();
        div()
            .id("merge-queue-block")
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .pb(px(Theme::SPACE_LG))
            .text_size(crate::typography::text_xs())
            .child(crate::settings::widgets::section_label(&theme, heading).px_0())
            .child(
                div()
                    .id("merge-queue")
                    .debug_selector(|| "merge-queue".into())
                    .max_h(px(260.0))
                    .overflow_y_scroll()
                    .rounded(px(12.0))
                    .bg(crate::settings::widgets::block_fill(&theme))
                    .children(rows),
            )
            .children(
                self.error
                    .clone()
                    .map(|error| div().text_color(theme.danger).child(error)),
            )
            .into_any_element()
    }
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
            stack_note(&stack(Some(2)), &flows, &url(3)).unwrap().0,
            "#2 needs a restack: #1 below it changed."
        );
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
        assert_eq!(
            stack_note(&stack(None), &flows, &url(3)).unwrap().0,
            "Merging from the bottom up. 1 of 3 merged."
        );
        flows.queue[0] = entry(2, MergeQueueState::Removed, Some("build failed."));
        flows.queue[1] = entry(
            3,
            MergeQueueState::Removed,
            Some("#2 below it left the queue without merging."),
        );
        assert_eq!(
            stack_note(&stack(None), &flows, &url(3)).unwrap(),
            ("Stopped at #2: build failed.".into(), Tone::Bad)
        );
    }
}
