//! The automation editor: the PR's right-side Sheet (`automation-editor.tsx`)
//! with borderless name/description, trigger cards, instructions and the
//! agent grid, the collapsed "More options" panel, and a footer that guards
//! unsaved changes. Triggers live in `editor/triggers.rs`, More options in
//! `editor/options.rs`.
use super::controls::{self as c, Variant};
use super::format as f;
use super::*;
use crate::settings::widgets::{self as w, SelectOption};
use std::collections::BTreeMap;
use zuse_protocol::{ChatConfig, HarnessId, SandboxLevel};

mod cloud_project;
mod options;
mod triggers;

/// Permissions select (the PR's runtime modes, as this engine's sandboxes).
const PERMISSIONS: &[(SandboxLevel, &str)] = &[
    (SandboxLevel::WorkspaceWrite, "Workspace edits"),
    (SandboxLevel::Auto, "Auto"),
    (SandboxLevel::DangerFullAccess, "Full access"),
];

const ENDPOINT_TRIGGERS: &[&str] = &["webhook", "security_scan", "snapshot_build"];

/// The automation title's type size and line height in the dialog header.
const TITLE_TEXT: f32 = 17.0;
const TITLE_LINE: f32 = 24.0;

/// Which input changed, so its value lands in the right config field.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Field {
    Name,
    Description,
    Prompt,
    Rate,
    Concurrency,
    Trigger(u64),
    Notification(u64),
}

/// Per-trigger inputs, keyed so removing one trigger keeps the others'
/// drafts in place (the PR's `triggerKeys`).
struct TriggerDraft {
    key: u64,
    minute: Entity<ComposerInput>,
    time: Entity<ComposerInput>,
    once: Entity<ComposerInput>,
    cron: Entity<ComposerInput>,
    timezone: Entity<ComposerInput>,
    /// Repositories (GitHub) or channel IDs (Slack).
    list_a: Entity<ComposerInput>,
    /// Actions (GitHub) or keywords (Slack).
    list_b: Entity<ComposerInput>,
    /// Linear and Jira: what starts a run and where it moves the issue.
    statuses: Entity<ComposerInput>,
    start_status: Entity<ComposerInput>,
    review_status: Entity<ComposerInput>,
    /// The user chose "Custom schedule". A preset-shaped cron (such as the
    /// daily default) would otherwise read back as that preset and hide the
    /// cron input, so the choice is remembered here.
    custom: bool,
}

/// The schedule form the editor shows, honouring an explicit custom choice.
fn schedule_form(trigger: &a::AutomationTrigger, custom: bool) -> Option<f::ScheduleForm> {
    let a::AutomationTrigger::Schedule { cron, once_at, .. } = trigger else {
        return None;
    };
    let mut form = f::schedule_form(cron, once_at.as_deref());
    if custom && form.kind != f::ScheduleKind::Once {
        form.kind = f::ScheduleKind::Custom;
    }
    Some(form)
}

struct NotificationDraft {
    key: u64,
    input: Entity<ComposerInput>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Menu {
    /// The trigger "Add" menu, with an open submenu (github/schedule/slack).
    AddTrigger(Option<&'static str>),
    Notify,
    /// The events multi-select of the trigger with this key.
    Events(u64),
}

pub(super) struct Editor {
    pub(super) project: String,
    pub(super) device: String,
    /// The computer the automation is saved on ([`crate::computers::LOCAL`]
    /// or another computer's key).
    host: String,
    pub(super) record: Option<a::Automation>,
    config: a::AutomationConfig,
    initial: a::AutomationConfig,
    name: Entity<ComposerInput>,
    description: Entity<ComposerInput>,
    prompt: Entity<ComposerInput>,
    /// The composer's model menu, bound to this draft's agent.
    model_picker: Entity<crate::pickers::Pickers>,
    rate: Entity<ComposerInput>,
    concurrency: Entity<ComposerInput>,
    triggers: Vec<TriggerDraft>,
    notifications: Vec<NotificationDraft>,
    next_key: u64,
    more_open: bool,
    attempted: bool,
    saving: bool,
    confirm_discard: bool,
    error: Option<String>,
    focus_pending: bool,
    menu: Option<Menu>,
    /// The menu an outside press just closed, so its own trigger's click
    /// doesn't reopen it.
    menu_closed: Option<Menu>,
    hook: Option<(String, String)>,
    reveal_token: bool,
    scroll: gpui::ScrollHandle,
    task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Editor {
    fn trigger_index(&self, key: u64) -> Option<usize> {
        self.triggers.iter().position(|t| t.key == key)
    }

    fn dirty(&self) -> bool {
        serde_json::to_value(&self.config).ok() != serde_json::to_value(&self.initial).ok()
    }

    fn errors(&self) -> BTreeMap<String, String> {
        form_errors(&self.config)
    }

    fn shown(&self, key: &str) -> Option<String> {
        if self.attempted {
            self.errors().get(key).cloned()
        } else {
            None
        }
    }
}

/// Field problems the host would reject regardless of policy (the PR's
/// `formErrors`, minus fields this contract does not have).
fn form_errors(config: &a::AutomationConfig) -> BTreeMap<String, String> {
    let mut errors = BTreeMap::new();
    if config.name.trim().is_empty() {
        errors.insert("name".into(), "Name the automation.".into());
    }
    if config.prompt.trim().is_empty() {
        errors.insert("prompt".into(), "Describe what the agent should do.".into());
    }
    if config
        .cloud_machine
        .as_ref()
        .is_some_and(|machine| machine.project_id.trim().is_empty())
    {
        errors.insert("cloudProject".into(), "Choose a cloud project.".into());
    }
    if config.triggers.is_empty() {
        errors.insert("triggers".into(), "Add at least one trigger.".into());
    }
    for (index, trigger) in config.triggers.iter().enumerate() {
        let issue = f::schedule_error(trigger).or_else(|| match trigger {
            a::AutomationTrigger::Github { events, .. }
            | a::AutomationTrigger::Slack { events, .. }
                if events.is_empty() =>
            {
                Some("Choose at least one event.".into())
            }
            a::AutomationTrigger::Linear(rules) | a::AutomationTrigger::Jira(rules) => {
                f::issue_error(rules).map(Into::into)
            }
            _ => None,
        });
        if let Some(issue) = issue {
            errors.insert(format!("trigger-{index}"), issue);
        }
    }
    for (index, notification) in config.notifications.iter().enumerate() {
        if notification.destination.trim().is_empty() {
            errors.insert(
                format!("notification-{index}"),
                match notification.channel {
                    a::NotificationChannel::Email => "Enter an email address.",
                    a::NotificationChannel::Slack => "Enter a Slack channel ID.",
                }
                .into(),
            );
        }
    }
    if !(1..=10_000).contains(&config.rate_limit.count) {
        errors.insert(
            "rateLimit".into(),
            "Allow between 1 and 10,000 runs.".into(),
        );
    }
    if !(1..=20).contains(&config.queue.max_concurrency) {
        errors.insert(
            "queue".into(),
            "Allow between 1 and 20 concurrent runs.".into(),
        );
    }
    errors
}

/// Apply a schedule's visible inputs: only the one the current frequency
/// shows is the source of truth.
fn apply_schedule_inputs(
    trigger: &mut a::AutomationTrigger,
    custom: bool,
    minute: &str,
    time: &str,
    once: &str,
    cron_text: &str,
    zone: &str,
) {
    let a::AutomationTrigger::Schedule {
        cron,
        timezone,
        once_at,
    } = trigger
    else {
        return;
    };
    let mut form = f::schedule_form(cron, once_at.as_deref());
    if custom && form.kind != f::ScheduleKind::Once {
        form.kind = f::ScheduleKind::Custom;
    }
    match form.kind {
        f::ScheduleKind::Hourly => {
            if let Ok(minute) = minute.trim().parse::<u32>()
                && minute <= 59
            {
                *cron = f::preset_cron(f::ScheduleForm { minute, ..form });
            }
        }
        f::ScheduleKind::Daily | f::ScheduleKind::Weekly => {
            if let Some((hour, minute)) = parse_clock(time) {
                *cron = f::preset_cron(f::ScheduleForm {
                    hour,
                    minute,
                    ..form
                });
            }
        }
        f::ScheduleKind::Once => {
            if let Some(at) = f::from_datetime_local(once) {
                *once_at = Some(at);
            }
        }
        f::ScheduleKind::Custom => *cron = cron_text.trim().to_owned(),
    }
    if form.kind != f::ScheduleKind::Once {
        *timezone = zone.trim().to_owned();
    }
}

fn parse_clock(text: &str) -> Option<(u32, u32)> {
    let (hour, minute) = text.trim().split_once(':')?;
    let hour: u32 = hour.trim().parse().ok().filter(|h| *h <= 23)?;
    let minute: u32 = minute.trim().parse().ok().filter(|m| *m <= 59)?;
    Some((hour, minute))
}

/// The PR's `setKind`: switch a schedule's frequency, keeping what carries.
fn set_schedule_kind(
    trigger: &a::AutomationTrigger,
    kind: f::ScheduleKind,
) -> a::AutomationTrigger {
    let a::AutomationTrigger::Schedule {
        cron,
        timezone,
        once_at,
    } = trigger
    else {
        return trigger.clone();
    };
    let form = f::schedule_form(cron, once_at.as_deref());
    if kind == form.kind {
        return trigger.clone();
    }
    match kind {
        f::ScheduleKind::Once => a::AutomationTrigger::Schedule {
            cron: cron.clone(),
            timezone: timezone.clone(),
            once_at: Some(
                (chrono::Utc::now() + chrono::Duration::hours(1))
                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            ),
        },
        f::ScheduleKind::Custom => a::AutomationTrigger::Schedule {
            cron: if form.kind == f::ScheduleKind::Once {
                "30 9 * * 1-5".into()
            } else {
                cron.clone()
            },
            timezone: timezone.clone(),
            once_at: None,
        },
        kind => a::AutomationTrigger::Schedule {
            cron: f::preset_cron(f::ScheduleForm { kind, ..form }),
            timezone: timezone.clone(),
            once_at: None,
        },
    }
}

fn slack_only(config: &a::AutomationConfig) -> bool {
    !config.triggers.is_empty()
        && config
            .triggers
            .iter()
            .all(|t| matches!(t, a::AutomationTrigger::Slack { .. }))
}

impl Shell {
    pub(super) fn default_automation_config(
        &self,
        project_id: String,
        cx: &App,
    ) -> a::AutomationConfig {
        let device = self.automations.project.as_ref().map(|(_, d)| d.clone());
        let agent = self
            .state
            .read(cx)
            .selected_chat_row()
            .filter(|c| {
                c.space_id.as_deref() == Some(project_id.as_str())
                    && device.as_ref().is_none_or(|d| *d == c.device_id)
            })
            .and_then(|c| c.config.clone())
            .unwrap_or(ChatConfig {
                plan: false,
                harness: HarnessId::ClaudeCode,
                model: None,
                reasoning: None,
                model_options: Default::default(),
                sandbox: SandboxLevel::WorkspaceWrite,
            });
        a::AutomationConfig {
            project_id,
            name: String::new(),
            description: String::new(),
            enabled: false,
            triggers: vec![a::AutomationTrigger::Schedule {
                cron: "0 9 * * *".into(),
                timezone: f::local_timezone(),
                once_at: None,
            }],
            action: a::AutomationAction::NewSession,
            session_id: None,
            intern_id: None,
            worktree: false,
            reuse_session: false,
            prompt: String::new(),
            agent,
            queue: a::AutomationQueue {
                enabled: true,
                max_concurrency: 1,
            },
            rate_limit: a::AutomationRateLimit {
                count: 50,
                window_seconds: 3600,
            },
            notifications: vec![],
            cloud_machine: None,
            only_when_new: false,
        }
    }

    fn automation_input(
        &mut self,
        placeholder: &str,
        single_line: bool,
        text: &str,
        field: Field,
        subscriptions: &mut Vec<Subscription>,
        cx: &mut Context<Self>,
    ) -> Entity<ComposerInput> {
        let placeholder: SharedString = placeholder.to_owned().into();
        // Size each field to its frame: the title leads, the description
        // and prompt read as body copy, and the compact controls match
        // their 12px labels instead of the chat composer's 14px.
        let (size, line_height) = match field {
            Field::Name => (TITLE_TEXT, TITLE_LINE),
            Field::Description => (13.0, 18.0),
            Field::Prompt => (13.0, 20.0),
            _ => (12.0, 18.0),
        };
        let input = cx.new(|cx| {
            let input = ComposerInput::new(placeholder, cx).with_text_metrics(size, line_height);
            let input = if field == Field::Description {
                input.with_muted_text()
            } else {
                input
            };
            if single_line {
                input.with_single_line()
            } else {
                input
            }
        });
        input.update(cx, |input, cx| input.set_text(text.to_owned(), cx));
        subscriptions.push(cx.subscribe(
            &input,
            move |this: &mut Shell, _, event: &crate::composer::ComposerInputEvent, cx| {
                if matches!(event, crate::composer::ComposerInputEvent::Edited) {
                    this.automation_input_edited(field, cx);
                }
            },
        ));
        input
    }

    fn trigger_draft(
        &mut self,
        key: u64,
        trigger: &a::AutomationTrigger,
        subscriptions: &mut Vec<Subscription>,
        cx: &mut Context<Self>,
    ) -> TriggerDraft {
        let (mut minute, mut time, mut once, mut cron, mut zone) = (
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
        );
        let (mut list_a, mut list_b) = (String::new(), String::new());
        let (mut statuses, mut start, mut review) = (String::new(), String::new(), String::new());
        match trigger {
            a::AutomationTrigger::Schedule {
                cron: expr,
                timezone,
                once_at,
            } => {
                let form = f::schedule_form(expr, once_at.as_deref());
                minute = form.minute.to_string();
                time = f::format_clock(form.hour, form.minute);
                once = once_at
                    .as_deref()
                    .map(f::to_datetime_local)
                    .unwrap_or_default();
                cron = expr.clone();
                zone = timezone.clone();
            }
            a::AutomationTrigger::Github {
                repositories,
                actions,
                ..
            } => {
                list_a = repositories.join(", ");
                list_b = actions.join(", ");
            }
            a::AutomationTrigger::Slack {
                channel_ids,
                keywords,
                ..
            } => {
                list_a = channel_ids.join(", ");
                list_b = keywords.join(", ");
            }
            a::AutomationTrigger::Linear(rules) | a::AutomationTrigger::Jira(rules) => {
                list_a = rules.projects.join(", ");
                list_b = rules.labels.join(", ");
                statuses = rules.statuses.join(", ");
                start = rules.start_status.clone().unwrap_or_default();
                review = rules.review_status.clone().unwrap_or_default();
            }
            _ => {}
        }
        let (a_placeholder, b_placeholder) = match trigger {
            a::AutomationTrigger::Slack { .. } => ("All channels", "Any message"),
            a::AutomationTrigger::Linear(_) => ("All teams", "bug, agent"),
            a::AutomationTrigger::Jira(_) => ("All projects", "bug, agent"),
            _ => ("All repositories", "All actions"),
        };
        let field = Field::Trigger(key);
        TriggerDraft {
            key,
            minute: self.automation_input("0", true, &minute, field, subscriptions, cx),
            time: self.automation_input("09:00", true, &time, field, subscriptions, cx),
            once: self.automation_input("YYYY-MM-DD HH:MM", true, &once, field, subscriptions, cx),
            cron: self.automation_input(
                "min hour day month weekday",
                true,
                &cron,
                field,
                subscriptions,
                cx,
            ),
            timezone: self.automation_input("Timezone", true, &zone, field, subscriptions, cx),
            list_a: self.automation_input(a_placeholder, true, &list_a, field, subscriptions, cx),
            list_b: self.automation_input(b_placeholder, true, &list_b, field, subscriptions, cx),
            statuses: self.automation_input("To Do", true, &statuses, field, subscriptions, cx),
            start_status: self.automation_input(
                "Don’t change it",
                true,
                &start,
                field,
                subscriptions,
                cx,
            ),
            review_status: self.automation_input(
                "Don’t change it",
                true,
                &review,
                field,
                subscriptions,
                cx,
            ),
            custom: false,
        }
    }

    fn notification_draft(
        &mut self,
        key: u64,
        notification: &a::AutomationNotification,
        subscriptions: &mut Vec<Subscription>,
        cx: &mut Context<Self>,
    ) -> NotificationDraft {
        let placeholder = match notification.channel {
            a::NotificationChannel::Email => "name@example.com",
            a::NotificationChannel::Slack => "Slack channel ID",
        };
        let input = self.automation_input(
            placeholder,
            true,
            &notification.destination,
            Field::Notification(key),
            subscriptions,
            cx,
        );
        NotificationDraft { key, input }
    }

    pub(super) fn open_automation_editor(
        &mut self,
        initial: a::AutomationConfig,
        record: Option<a::Automation>,
        cx: &mut Context<Self>,
    ) {
        let host = self.automation_host(&initial.project_id, cx);
        let device = host.device.clone();
        let mut subs = Vec::new();
        let c = initial.clone();
        let name = self.automation_input(
            "Untitled automation",
            true,
            &c.name,
            Field::Name,
            &mut subs,
            cx,
        );
        let description = self.automation_input(
            "Add a description",
            true,
            &c.description,
            Field::Description,
            &mut subs,
            cx,
        );
        let prompt = self.automation_input(
            "What should the agent do each time this runs?",
            false,
            &c.prompt,
            Field::Prompt,
            &mut subs,
            cx,
        );
        let model_picker =
            self.automation_model_picker(&c.agent, &host.key, &device, &mut subs, cx);
        let rate = self.automation_input(
            "50",
            true,
            &c.rate_limit.count.to_string(),
            Field::Rate,
            &mut subs,
            cx,
        );
        let concurrency = self.automation_input(
            "1",
            true,
            &c.queue.max_concurrency.to_string(),
            Field::Concurrency,
            &mut subs,
            cx,
        );
        let mut next_key = 0;
        let mut triggers = Vec::new();
        for trigger in &c.triggers {
            next_key += 1;
            triggers.push(self.trigger_draft(next_key, trigger, &mut subs, cx));
        }
        let mut notifications = Vec::new();
        for notification in &c.notifications {
            next_key += 1;
            notifications.push(self.notification_draft(next_key, notification, &mut subs, cx));
        }
        let wants_hook = record.as_ref().is_some_and(|r| {
            r.config
                .triggers
                .iter()
                .any(|t| ENDPOINT_TRIGGERS.contains(&f::trigger_kind(t)))
        });
        let record_id = record.as_ref().map(|r| r.id.clone());
        let editor = Editor {
            project: c.project_id.clone(),
            device: device.clone(),
            host: host.key.clone(),
            focus_pending: record.is_none(),
            record,
            more_open: !c.notifications.is_empty(),
            config: initial.clone(),
            initial,
            name,
            description,
            prompt,
            model_picker,
            rate,
            concurrency,
            triggers,
            notifications,
            next_key,
            attempted: false,
            saving: false,
            confirm_discard: false,
            error: None,
            menu: None,
            menu_closed: None,
            hook: None,
            reveal_token: false,
            scroll: gpui::ScrollHandle::new(),
            task: None,
            _subscriptions: subs,
        };
        self.automations.editor = Some(editor);
        cx.notify();
        if wants_hook && let Some(id) = record_id {
            self.load_automation_hook(id, device, cx);
        }
    }

    /// Fetch the saved endpoint URL and token (only `get` returns them).
    fn load_automation_hook(&mut self, id: String, device: String, cx: &mut Context<Self>) {
        let Some(engine) = self
            .automations
            .editor
            .as_ref()
            .and_then(|e| self.automation_engine(&e.host, cx))
        else {
            return;
        };
        let task = cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(a::GET, serde_json::json!({"id":id,"targetDeviceId":device}))
                .await;
            let _ = this.update(cx, |shell, cx| {
                if let Some(editor) = shell.automations.editor.as_mut()
                    && editor.record.as_ref().is_some_and(|r| r.id == id)
                    && let Ok(value) = result
                    && let (Some(url), Some(token)) = (
                        value["webhook"]["url"].as_str(),
                        value["webhook"]["token"].as_str(),
                    )
                {
                    editor.hook = Some((url.to_owned(), token.to_owned()));
                    cx.notify();
                }
            });
        });
        if let Some(editor) = self.automations.editor.as_mut() {
            editor.task = Some(task);
        }
    }

    fn automation_input_edited(&mut self, field: Field, cx: &mut Context<Self>) {
        let Some(e) = self.automations.editor.as_mut() else {
            return;
        };
        e.error = None;
        let text = |input: &Entity<ComposerInput>| input.read(cx).text().to_owned();
        match field {
            Field::Name => e.config.name = text(&e.name),
            Field::Description => e.config.description = text(&e.description),
            Field::Prompt => e.config.prompt = text(&e.prompt),
            Field::Rate => e.config.rate_limit.count = text(&e.rate).trim().parse().unwrap_or(0),
            Field::Concurrency => {
                e.config.queue.max_concurrency = text(&e.concurrency).trim().parse().unwrap_or(0)
            }
            Field::Trigger(key) => {
                let Some(index) = e.trigger_index(key) else {
                    return;
                };
                let d = &e.triggers[index];
                let custom = d.custom;
                let (minute, time, once, cron, zone, list_a, list_b) = (
                    text(&d.minute),
                    text(&d.time),
                    text(&d.once),
                    text(&d.cron),
                    text(&d.timezone),
                    text(&d.list_a),
                    text(&d.list_b),
                );
                let (statuses, start, review) = (
                    text(&d.statuses),
                    text(&d.start_status),
                    text(&d.review_status),
                );
                let trigger = &mut e.config.triggers[index];
                match trigger {
                    a::AutomationTrigger::Schedule { .. } => {
                        apply_schedule_inputs(trigger, custom, &minute, &time, &once, &cron, &zone)
                    }
                    a::AutomationTrigger::Github {
                        repositories,
                        actions,
                        ..
                    } => {
                        *repositories = f::split_list(&list_a);
                        *actions = f::split_list(&list_b);
                    }
                    a::AutomationTrigger::Slack {
                        channel_ids,
                        keywords,
                        ..
                    } => {
                        *channel_ids = f::split_list(&list_a);
                        *keywords = f::split_list(&list_b);
                    }
                    a::AutomationTrigger::Linear(rules) | a::AutomationTrigger::Jira(rules) => {
                        let status = |text: &str| {
                            Some(text.trim().to_owned()).filter(|status| !status.is_empty())
                        };
                        rules.projects = f::split_list(&list_a);
                        rules.labels = f::split_list(&list_b);
                        rules.statuses = f::split_list(&statuses);
                        rules.start_status = status(&start);
                        rules.review_status = status(&review);
                    }
                    _ => {}
                }
            }
            Field::Notification(key) => {
                if let Some(index) = e.notifications.iter().position(|n| n.key == key) {
                    e.config.notifications[index].destination = text(&e.notifications[index].input);
                }
            }
        }
        cx.notify();
    }

    fn automation_picker_state(&self, host: &str, cx: &App) -> Entity<AppState> {
        self.computer_sources(cx)
            .into_iter()
            .find(|source| source.key == host)
            .map(|source| source.data.client(cx))
            .unwrap_or_else(|| self.state.clone())
    }

    fn automation_model_picker(
        &mut self,
        agent: &zuse_protocol::ChatConfig,
        host: &str,
        device: &str,
        subscriptions: &mut Vec<Subscription>,
        cx: &mut Context<Self>,
    ) -> Entity<crate::pickers::Pickers> {
        let target = self.catalog_target(host, device, cx);
        let state = self.automation_picker_state(host, cx);
        let agent = agent.clone();
        let picker =
            cx.new(|cx| crate::pickers::Pickers::new_for_automation(state, agent, target, cx));
        subscriptions.push(cx.subscribe(
            &picker,
            |this, _, picked: &crate::pickers::AutomationModelPicked, cx| {
                let choice = picked.0.clone();
                this.update_editor(cx, move |e, _| {
                    // The menu owns agent, model, reasoning and options; the
                    // form keeps its own permissions.
                    let agent = &mut e.config.agent;
                    agent.harness = choice.harness;
                    agent.model = choice.model;
                    agent.reasoning = choice.reasoning;
                    agent.model_options = choice.model_options;
                });
            },
        ));
        picker
    }

    /// The device a catalog request targets: only a project reached through
    /// this computer's engine on another device needs one.
    fn catalog_target(&self, host: &str, device: &str, cx: &App) -> Option<String> {
        (host == crate::computers::LOCAL
            && self.state.read(cx).local_device_id.as_deref() != Some(device))
        .then(|| device.to_owned())
    }

    /// Runs on: another computer holding the project. The automation then
    /// lives in that computer's engine, against its copy of the project.
    fn set_automation_host(&mut self, host: super::hosts::AutomationHost, cx: &mut Context<Self>) {
        self.update_editor(cx, |e, _| {
            e.config.cloud_machine = None;
            if e.host != host.key || e.project != host.project {
                e.host = host.key.clone();
                e.project = host.project.clone();
                e.device = host.device.clone();
                e.config.project_id = host.project.clone();
                e.config.session_id = None;
                e.config.intern_id = None;
            }
        });
    }

    /// Runs on: a new cloud agent for each run.
    pub(super) fn set_automation_cloud(&mut self, cx: &mut Context<Self>) {
        if self
            .automations
            .editor
            .as_ref()
            .is_some_and(|e| e.config.cloud_machine.is_some())
        {
            return;
        }
        let project = self.default_automation_cloud_project(cx);
        self.update_editor(cx, |e, _| {
            e.config.cloud_machine = Some(a::AutomationCloudMachine {
                project_id: project.as_ref().map(|p| p.id.clone()).unwrap_or_default(),
                provider_id: "boxd".into(),
                base_ref: project.map(|p| p.branch).unwrap_or_else(|| "main".into()),
            });
            // A cloud agent always starts fresh in its own machine.
            e.config.worktree = false;
            e.config.reuse_session = false;
            if matches!(
                e.config.action,
                a::AutomationAction::ExistingSession
                    | a::AutomationAction::Intern
                    | a::AutomationAction::CodeScan
            ) {
                e.config.action = a::AutomationAction::NewSession;
                e.config.session_id = None;
                e.config.intern_id = None;
            }
        });
    }

    fn update_editor(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Editor, &mut Context<Self>),
    ) {
        if let Some(editor) = self.automations.editor.as_mut() {
            editor.error = None;
            f(editor, cx);
        }
        cx.notify();
    }

    /// Cancel/Escape/scrim: a dirty draft asks before discarding.
    fn close_automation_editor(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.automations.editor.as_mut() else {
            return;
        };
        if editor.saving {
            return;
        }
        if editor.menu.is_some() {
            editor.menu = None;
            cx.notify();
            return;
        }
        let picker = editor.model_picker.clone();
        if picker.update(cx, |picker, cx| picker.dismiss_settings_menu(true, cx)) {
            return;
        }
        let Some(editor) = self.automations.editor.as_mut() else {
            return;
        };
        if editor.dirty() && !editor.confirm_discard {
            editor.confirm_discard = true;
            cx.notify();
            return;
        }
        self.automations.editor = None;
        cx.notify();
    }

    fn save_automation(&mut self, cx: &mut Context<Self>) {
        let host = self.automations.editor.as_ref().map(|e| e.host.clone());
        let Some(engine) = host.and_then(|host| self.automation_engine(&host, cx)) else {
            if let Some(editor) = self.automations.editor.as_mut() {
                editor.error = Some("That computer isn't connected right now.".into());
            }
            cx.notify();
            return;
        };
        let Some(editor) = self.automations.editor.as_mut() else {
            return;
        };
        if editor.saving {
            return;
        }
        editor.attempted = true;
        editor.error = None;
        editor.confirm_discard = false;
        let errors = editor.errors();
        if !errors.is_empty() {
            if errors
                .keys()
                .any(|k| k.starts_with("notification-") || k == "rateLimit" || k == "queue")
            {
                editor.more_open = true;
            }
            editor.scroll.set_offset(gpui::point(px(0.0), px(0.0)));
            cx.notify();
            return;
        }
        let mut config = editor.config.clone();
        config.name = config.name.trim().to_owned();
        config.description = config.description.trim().to_owned();
        if let Err(error) = zuse_automations::validate_config(&config) {
            editor.error = Some(error);
            cx.notify();
            return;
        }
        editor.saving = true;
        let record = editor.record.clone();
        let device = editor.device.clone();
        let params = serde_json::json!({
            "id": record.as_ref().map(|r| &r.id),
            "expectedRevision": record.as_ref().map(|r| r.revision),
            "config": config,
            "targetDeviceId": device,
        });
        editor.task = Some(cx.spawn(async move |this, cx| {
            let created = record.is_none();
            let saved = match engine
                .client()
                .call_as::<a::Automation>(a::SAVE, params)
                .await
            {
                Ok(saved) => saved,
                Err(error) => {
                    let _ = this.update(cx, |shell, cx| {
                        if let Some(editor) = shell.automations.editor.as_mut() {
                            editor.saving = false;
                            editor.error = Some(error.to_string());
                        }
                        cx.notify();
                    });
                    return;
                }
            };
            let endpoint = created
                && saved
                    .config
                    .triggers
                    .iter()
                    .any(|t| ENDPOINT_TRIGGERS.contains(&f::trigger_kind(t)));
            let hook = if endpoint {
                engine
                    .client()
                    .call(
                        a::GET,
                        serde_json::json!({"id":saved.id,"targetDeviceId":device}),
                    )
                    .await
                    .ok()
                    .and_then(|v| {
                        Some((
                            v["webhook"]["url"].as_str()?.to_owned(),
                            v["webhook"]["token"].as_str()?.to_owned(),
                        ))
                    })
            } else {
                None
            };
            let _ = this.update(cx, |shell, cx| {
                // Keep a new event automation open so its endpoint can be
                // copied right away.
                if let Some(hook) = hook {
                    shell.open_automation_editor(saved.config.clone(), Some(saved.clone()), cx);
                    if let Some(editor) = shell.automations.editor.as_mut() {
                        editor.hook = Some(hook);
                        editor.task = None;
                    }
                } else {
                    shell.automations.editor = None;
                }
                shell.automation_saved(saved, created, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// A select bound to `self.automations.selects[key]`, 28px and full width.
    fn editor_select(
        &mut self,
        theme: &Theme,
        key: String,
        label: &str,
        options: Vec<SelectOption>,
        selected: usize,
        on_select: impl Fn(&mut Shell, usize, &mut Window, &mut Context<Shell>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.editor_select_sized(theme, key, label, options, selected, 240.0, on_select, cx)
    }

    /// [`Self::editor_select`] with a menu sized to short options.
    #[allow(clippy::too_many_arguments)]
    fn editor_select_sized(
        &mut self,
        theme: &Theme,
        key: String,
        label: &str,
        options: Vec<SelectOption>,
        selected: usize,
        menu_width: f32,
        on_select: impl Fn(&mut Shell, usize, &mut Window, &mut Context<Shell>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key: SharedString = format!("automation-select-{key}").into();
        self.automations.selects.entry(key.clone()).or_default();
        let reach_key = key.clone();
        let select = w::select(
            key.clone(),
            label.to_owned(),
            theme,
            move |shell: &mut Shell| {
                shell
                    .automations
                    .selects
                    .entry(reach_key.clone())
                    .or_default()
            },
        )
        .options(options, selected)
        .menu_width(menu_width)
        .dense()
        .on_select(on_select);
        let Some(state) = self.automations.selects.get(&key) else {
            return div().into_any_element();
        };
        select
            .render(state, cx)
            .w_full()
            .h(px(28.0))
            .text_size(c::xs())
            .into_any_element()
    }

    /// Escape closes (asking first when there are edits); ⌘/Ctrl-Enter saves.
    fn automation_editor_keys(
        &mut self,
        event: &gpui::KeyDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keystroke = &event.keystroke;
        if keystroke.key == "escape" {
            cx.stop_propagation();
            self.close_automation_editor(cx);
        } else if keystroke.key == "enter"
            && (keystroke.modifiers.platform || keystroke.modifiers.control)
        {
            cx.stop_propagation();
            self.save_automation(cx);
        }
    }

    pub(super) fn render_automation_editor(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).clone();
        self.resolve_automation_cloud_project(cx);
        let editor = self.automations.editor.as_mut()?;
        if std::mem::take(&mut editor.focus_pending) {
            window.focus(&editor.name.focus_handle(cx), cx);
        }
        let editing = editor.record.is_some();
        let enabled = editor.config.enabled;
        let scroll = editor.scroll.clone();
        let name = editor.name.clone();
        let description = editor.description.clone();
        let name_error = editor.shown("name");

        // Header: a quiet eyebrow, the title, then the muted description —
        // three steps of hierarchy that stay put while the form scrolls.
        let header = c::sheet_header()
            .on_key_down(cx.listener(Self::automation_editor_keys))
            .items_start()
            .border_b_1()
            .border_color(theme.hairline(0.08))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(c::xxs())
                            .line_height(px(16.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text_muted)
                            .child(if editing {
                                "Edit automation"
                            } else {
                                "New automation"
                            }),
                    )
                    .child(
                        div()
                            .mt(px(4.0))
                            .h(px(TITLE_LINE))
                            .w_full()
                            .overflow_hidden()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(name),
                    )
                    .child(
                        div()
                            .mt(px(2.0))
                            .h(px(18.0))
                            .w_full()
                            .overflow_hidden()
                            .child(description),
                    )
                    .when_some(name_error, |el, e| {
                        el.child(c::field_error(&theme, e).mt(px(4.0)))
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(c::xxs())
                            .text_color(theme.text_muted)
                            .child(if enabled { "On" } else { "Off" }),
                    )
                    .child(
                        c::switch(&theme, "automation-enabled", enabled, "Enabled").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.update_editor(cx, |e, _| e.config.enabled = !e.config.enabled)
                            }),
                        ),
                    )
                    .child(
                        c::icon_btn(&theme, "automation-editor-close", icons::CLOSE, "Close")
                            .ml(px(4.0))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.close_automation_editor(cx)),
                            ),
                    ),
            );

        let triggers = self.render_editor_triggers(&theme, cx);
        let instructions = self.render_editor_instructions(&theme, cx);
        let options = self.render_editor_options(&theme, cx);
        let body = c::sheet_body("automation-editor-body", &scroll)
            .pt(px(18.0))
            .on_key_down(cx.listener(Self::automation_editor_keys))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(24.0))
                    .text_size(c::xs())
                    .child(triggers)
                    .child(instructions)
                    .child(options),
            );

        let footer = self.render_editor_footer(&theme, cx);
        Some(c::sheet(
            "automation-editor",
            &theme,
            viewport,
            c::SHEET_WIDTH,
            header,
            body,
            Some(footer),
            cx.listener(|this, _, _, cx| this.close_automation_editor(cx)),
        ))
    }

    fn render_editor_footer(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let editor = self.automations.editor.as_ref().unwrap();
        let mut footer = c::sheet_footer(theme);
        if editor.confirm_discard {
            footer = footer
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .text_size(c::xs())
                        .child("Discard unsaved changes?"),
                )
                .child(
                    c::btn(
                        theme,
                        "automation-keep-editing",
                        Variant::Ghost,
                        None,
                        "Keep editing",
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.update_editor(cx, |e, _| e.confirm_discard = false)
                    })),
                )
                .child(
                    c::btn(
                        theme,
                        "automation-discard",
                        Variant::Destructive,
                        None,
                        "Discard",
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.automations.editor = None;
                        cx.notify();
                    })),
                );
            return footer.into_any_element();
        }
        let blocked = (editor.attempted && !editor.errors().is_empty())
            .then(|| "Fix the highlighted fields to save.".to_owned());
        let status = editor.error.clone().or(blocked);
        let saving = editor.saving;
        let editing = editor.record.is_some();
        footer
            .child(
                div()
                    .id("automation-editor-status")
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_size(c::xxs())
                    .text_color(if status.is_some() {
                        theme.danger
                    } else {
                        theme.text_muted
                    })
                    .when_some(status, |el, status| {
                        el.tooltip(w::text_tooltip(status.clone()))
                            .child(SharedString::from(status))
                    }),
            )
            .child(
                c::btn(
                    theme,
                    "automation-editor-cancel",
                    Variant::Ghost,
                    None,
                    "Cancel",
                )
                .when(saving, |b| b.opacity(0.5))
                .on_click(cx.listener(|this, _, _, cx| this.close_automation_editor(cx))),
            )
            .child(
                c::btn(
                    theme,
                    "automation-editor-save",
                    Variant::Primary,
                    None,
                    if saving {
                        "Saving…"
                    } else if editing {
                        "Save"
                    } else {
                        "Create"
                    },
                )
                .when(saving, |b| b.opacity(0.6))
                .on_click(cx.listener(|this, _, _, cx| this.save_automation(cx))),
            )
            .into_any_element()
    }

    /// "Instructions" (the prompt), then "Run settings": Project / Runs on,
    /// Action / Agent or Session, Model / Reasoning, Permissions.
    fn render_editor_instructions(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let editor = self.automations.editor.as_ref().unwrap();
        let prompt = editor.prompt.clone();
        let prompt_error = editor.shown("prompt");
        let config = editor.config.clone();
        let device = editor.device.clone();
        let host = editor.host.clone();
        let project = editor.project.clone();
        let model_picker = editor.model_picker.clone();
        let cloud_project_error = editor.shown("cloudProject");
        let intern = config.action == a::AutomationAction::Intern;
        let existing = intern || config.action == a::AutomationAction::ExistingSession;
        let machine = config.cloud_machine.clone();

        let mut cells: Vec<AnyElement> = Vec::new();
        let project_control = self.render_editor_project(theme, cx);
        cells.push(c::field(theme, "Project", project_control, None).into_any_element());
        if !intern {
            cells.push(div().into_any_element());
        }
        let runs_on = self.render_runs_on(theme, cx);
        cells.push(c::field(theme, "Runs on", runs_on, None).into_any_element());
        if !intern {
            cells.push(if machine.is_some() {
                let picker = self.render_automation_cloud_project(theme, cx);
                c::field(theme, "Cloud project", picker, None)
                    .when_some(cloud_project_error, |el, error| {
                        el.child(c::field_error(theme, error))
                    })
                    .into_any_element()
            } else if existing {
                div().into_any_element()
            } else {
                let run_in = self.render_run_in(theme, &config, cx);
                c::field(theme, "Run in", run_in, None).into_any_element()
            });
        }
        let action = self.render_action_select(theme, &config, cx);
        cells.push(c::field(theme, "Action", action, None).into_any_element());

        if existing {
            let saved = if intern {
                &config.intern_id
            } else {
                &config.session_id
            };
            let label = if intern { "Intern" } else { "Session" };
            let sessions =
                self.automation_destinations(&project, &device, intern, saved.as_deref(), cx);
            let selected = saved
                .as_ref()
                .and_then(|id| sessions.iter().position(|(sid, ..)| sid == id));
            let session = if sessions.is_empty() {
                disabled_select(
                    theme,
                    if intern {
                        "No Interns for this project"
                    } else {
                        "No sessions yet"
                    },
                )
            } else {
                let offset = usize::from(selected.is_none());
                let mut options: Vec<SelectOption> = Vec::new();
                if selected.is_none() {
                    options.push(SelectOption::new(if intern {
                        "Choose an Intern…"
                    } else {
                        "Choose a session…"
                    }));
                }
                for (_, title, chat_config) in &sessions {
                    let mut option = SelectOption::new(title.clone());
                    if let Some(config) = chat_config {
                        let mark = harness_mark(config.harness, theme);
                        option = option.leading(mark);
                    }
                    options.push(option);
                }
                self.editor_select(
                    theme,
                    if intern { "intern" } else { "session" }.into(),
                    label,
                    options,
                    selected.map(|i| i + offset).unwrap_or(0),
                    move |this, index, _, cx| {
                        let Some((id, _, chat_config)) = index
                            .checked_sub(offset)
                            .and_then(|i| sessions.get(i))
                            .cloned()
                        else {
                            return;
                        };
                        this.update_editor(cx, |e, _| {
                            if intern {
                                e.config.intern_id = Some(id);
                            } else {
                                e.config.session_id = Some(id);
                            }
                            if let Some(agent) = chat_config {
                                e.config.agent = agent;
                            }
                        })
                    },
                    cx,
                )
            };
            cells.push(c::field(theme, label, session, None).into_any_element());
        }

        if !intern {
            // The prompt box's own model menu: agent, model and reasoning in one
            // trigger, the same rows and brand marks, from the host's catalog.
            let model = if existing {
                disabled_select(theme, &saved_model_label(&config.agent))
            } else {
                let target = self.catalog_target(&host, &device, cx);
                let state = self.automation_picker_state(&host, cx);
                model_picker.update(cx, |picker, cx| {
                    picker.set_automation_state(state, config.agent.clone(), target, cx)
                });
                div().w_full().child(model_picker).into_any_element()
            };
            cells.push(c::field(theme, "Model", model, None).into_any_element());

            let permission_index = PERMISSIONS
                .iter()
                .position(|(level, _)| *level == config.agent.sandbox)
                .unwrap_or(1);
            let permissions = if existing {
                disabled_select(theme, PERMISSIONS[permission_index].1)
            } else {
                self.editor_select(
                    theme,
                    "permissions".into(),
                    "Permissions",
                    PERMISSIONS
                        .iter()
                        .map(|(_, label)| SelectOption::new(*label))
                        .collect(),
                    permission_index,
                    |this, index, _, cx| {
                        if let Some((level, _)) = PERMISSIONS.get(index).copied() {
                            this.update_editor(cx, move |e, _| e.config.agent.sandbox = level);
                        }
                    },
                    cx,
                )
            };
            cells.push(c::field(theme, "Permissions", permissions, None).into_any_element());
        }
        let mut grid = div().flex().flex_col().gap(px(10.0));
        let mut cells = cells.into_iter();
        while let Some(first) = cells.next() {
            let second = cells.next().unwrap_or_else(|| div().into_any_element());
            grid = grid.child(
                div()
                    .flex()
                    .gap(px(12.0))
                    .child(div().flex_1().min_w_0().child(first))
                    .child(div().flex_1().min_w_0().child(second)),
            );
        }

        if intern {
            grid = grid.child(
                div()
                    .text_size(c::xs())
                    .text_color(theme.text_muted)
                    .child("Uses the Intern’s model and permissions. The run ends on delivery."),
            );
        }

        // The prompt only spans its text lines; clicks anywhere in the box
        // should still place focus in it, as a multi-line field does.
        let focus_prompt = prompt.clone();
        let instructions = c::section(theme, "Instructions", None)
            .child(
                div()
                    .id("automation-prompt-frame")
                    .cursor_text()
                    .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
                        window.focus(&focus_prompt.focus_handle(cx), cx);
                    })
                    .min_h(px(96.0))
                    .w_full()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(7.0))
                    .border_1()
                    .border_color(if prompt_error.is_some() {
                        theme.danger.opacity(0.7)
                    } else {
                        theme.border
                    })
                    .bg(theme.ink(0.02))
                    .text_size(c::xs())
                    .child(div().min_h(px(78.0)).child(prompt)),
            )
            .when_some(prompt_error, |el, e| el.child(c::field_error(theme, e)));
        // What the agent does, then where and with what it runs.
        div()
            .flex()
            .flex_col()
            .gap(px(24.0))
            .child(instructions)
            .child(c::section(theme, "Run settings", None).child(grid))
            .into_any_element()
    }
}

impl Shell {
    /// Project Interns or unarchived sessions on the selected computer.
    fn automation_destinations(
        &self,
        project: &str,
        device: &str,
        intern: bool,
        saved: Option<&str>,
        cx: &App,
    ) -> Vec<(String, String, Option<ChatConfig>)> {
        let host = self.automations.editor.as_ref().map(|e| e.host.clone());
        let state = match host.as_deref() {
            Some(key) if key != crate::computers::LOCAL => self
                .computer_sources(cx)
                .into_iter()
                .find(|source| source.key == key)
                .map(|source| source.data.client(cx))
                .unwrap_or_else(|| self.state.clone()),
            _ => self.state.clone(),
        };
        if intern {
            return state
                .read(cx)
                .interns
                .iter()
                .filter(|z| {
                    z.hosts_project(device, project)
                        && z.status != zuse_protocol::interns::InternStatus::Archived
                })
                .map(|z| (z.id.clone(), z.config.name.clone(), None))
                .collect();
        }
        state
            .read(cx)
            .chats_in_space(project)
            .into_iter()
            .filter(|chat| {
                chat.device_id == device && (!chat.archived || Some(chat.id.as_str()) == saved)
            })
            .map(|chat| {
                (
                    chat.id.clone(),
                    chat.title
                        .clone()
                        .filter(|t| !t.is_empty())
                        .unwrap_or_else(|| "Untitled session".into()),
                    chat.config.clone(),
                )
            })
            .collect()
    }

    /// Runs on: this computer, every other computer holding the project,
    /// then a cloud agent. A saved automation stays on its computer.
    fn render_runs_on(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let editor = self.automations.editor.as_ref().unwrap();
        let host_key = editor.host.clone();
        let project = editor.project.clone();
        let locked = editor.record.is_some();
        let machine = editor.config.cloud_machine.is_some();
        let cloud = self.automations.capabilities["cloudMachines"] == true || machine;
        let mut hosts = self.automation_hosts(cx);
        if locked {
            hosts.retain(|h| h.key == host_key && h.project == project);
        }
        if hosts.is_empty() {
            hosts.push(self.automation_host(&project, cx));
        }
        let selected = if machine {
            hosts.len()
        } else {
            hosts
                .iter()
                .position(|h| h.key == host_key && h.project == project)
                .unwrap_or(0)
        };
        let mut options: Vec<SelectOption> = hosts
            .iter()
            .map(|h| {
                let option = SelectOption::new(h.label.clone());
                if h.online {
                    option
                } else {
                    option.detail("Offline")
                }
            })
            .collect();
        if cloud {
            options.push(SelectOption::new("Cloud agent (Boxd)").detail("A new machine each run"));
        }
        if options.len() == 1 {
            return disabled_select(theme, &hosts[0].label);
        }
        self.editor_select(
            theme,
            "machine".into(),
            "Runs on",
            options,
            selected,
            move |this, index, _, cx| match hosts.get(index).cloned() {
                Some(host) => this.set_automation_host(host, cx),
                None => this.set_automation_cloud(cx),
            },
            cx,
        )
    }

    /// Run in: a fresh git worktree for each new session, or the project
    /// folder itself. Triage always works in a worktree.
    fn render_run_in(
        &mut self,
        theme: &Theme,
        config: &a::AutomationConfig,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if config.action == a::AutomationAction::AutoTriage {
            return disabled_select(theme, "New worktree");
        }
        let detail = if config.reuse_session {
            "Made on the first run"
        } else {
            "A new one each run"
        };
        self.editor_select(
            theme,
            "run-in".into(),
            "Run in",
            vec![
                SelectOption::new("Project folder").detail("Works in your checkout"),
                SelectOption::new("New worktree").detail(detail),
            ],
            usize::from(config.worktree),
            |this, index, _, cx| this.update_editor(cx, |e, _| e.config.worktree = index == 1),
            cx,
        )
    }

    fn render_action_select(
        &mut self,
        theme: &Theme,
        config: &a::AutomationConfig,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let slack_only = slack_only(config);
        let cloud = config.cloud_machine.is_some();
        let show_interns =
            config.action == a::AutomationAction::Intern || self.state.read(cx).interns_enabled(cx);
        let actions: Vec<_> = f::ACTIONS
            .iter()
            .copied()
            .filter(|(action, ..)| show_interns || *action != a::AutomationAction::Intern)
            .collect();
        let selected = actions
            .iter()
            .position(|(action, reuse, ..)| {
                *action == config.action
                    && (*reuse == config.reuse_session
                        || config.action != a::AutomationAction::NewSession)
            })
            .unwrap_or(0);
        let blocked = move |action: a::AutomationAction, reuse: bool| {
            if action == a::AutomationAction::AutoTriage && !slack_only {
                Some("Slack triggers only")
            } else if cloud
                && (reuse
                    || matches!(
                        action,
                        a::AutomationAction::ExistingSession
                            | a::AutomationAction::Intern
                            | a::AutomationAction::CodeScan
                    ))
            {
                Some("Not on cloud agents")
            } else {
                None
            }
        };
        let options = actions
            .iter()
            .map(|(action, reuse, label, _)| {
                let option = SelectOption::new(*label);
                match blocked(*action, *reuse) {
                    Some(note) => option.detail(note),
                    None => option,
                }
            })
            .collect();
        self.editor_select(
            theme,
            "action".into(),
            "Action",
            options,
            selected,
            move |this, index, _, cx| {
                let Some((action, reuse, ..)) = actions.get(index).copied() else {
                    return;
                };
                this.update_editor(cx, |e, cx| {
                    let slack_only = slack_only_config(&e.config);
                    let cloud = e.config.cloud_machine.is_some();
                    let unchanged = e.config.action == action && e.config.reuse_session == reuse;
                    if !unchanged
                        && ((action == a::AutomationAction::AutoTriage && !slack_only)
                            || (cloud
                                && (reuse
                                    || matches!(
                                        action,
                                        a::AutomationAction::ExistingSession
                                            | a::AutomationAction::Intern
                                            | a::AutomationAction::CodeScan
                                    ))))
                    {
                        return;
                    }
                    e.config.action = action;
                    e.config.reuse_session = reuse;
                    if action != a::AutomationAction::ExistingSession {
                        e.config.session_id = None;
                    }
                    if action != a::AutomationAction::Intern {
                        e.config.intern_id = None;
                    }
                    if matches!(
                        action,
                        a::AutomationAction::ExistingSession | a::AutomationAction::Intern
                    ) {
                        e.config.worktree = false;
                    }
                    // One chat takes one run at a time.
                    if reuse && e.config.queue.max_concurrency != 1 {
                        e.config.queue.max_concurrency = 1;
                        e.concurrency
                            .update(cx, |input, cx| input.set_text("1".to_owned(), cx));
                    }
                })
            },
            cx,
        )
    }
}

/// An agent's brand mark for a select row, drawn as the composer's agent
/// picker draws it (monochrome marks in the popup's muted ink, which
/// otherwise draw invisibly), in a fixed 16px slot so labels align.
fn harness_mark(harness: HarnessId, theme: &Theme) -> impl Fn() -> AnyElement + 'static {
    let (mark, tint) = crate::pickers::harness_brand_icon(harness);
    let ink = tint.unwrap_or(theme.for_popup().text_muted);
    // `brand_icon` is what the composer's agent picker draws: the full-colour
    // Codex and Oh My Pi artwork, tinted glyphs for the rest.
    move || popover::picker_icon_slot(crate::icons::brand_icon(mark, 14.0, ink)).into_any_element()
}

fn slack_only_config(config: &a::AutomationConfig) -> bool {
    slack_only(config)
}

/// A saved agent as text, for a session-bound automation's locked field.
fn saved_model_label(agent: &zuse_protocol::ChatConfig) -> String {
    let model = agent
        .model
        .as_deref()
        .map_or_else(|| "Agent default".to_owned(), crate::pickers::model_name);
    match agent.reasoning {
        Some(level) => format!("{model} · {}", crate::pickers::reasoning_label(level)),
        None => model.to_owned(),
    }
}

/// A select-shaped value that can't be changed here.
fn disabled_select(theme: &Theme, value: &str) -> AnyElement {
    div()
        .h(px(28.0))
        .w_full()
        .pl(px(10.0))
        .pr(px(8.0))
        .rounded(px(7.0))
        .bg(theme.wash(0.06))
        .opacity(0.6)
        .flex()
        .items_center()
        .gap(px(8.0))
        .text_size(c::xs())
        .child(w::select_value(value.to_owned()))
        .child(w::select_chevron(theme, false))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> a::AutomationConfig {
        serde_json::from_value(serde_json::json!({
            "projectId":"p","name":"Daily","enabled":false,"action":"new_session","prompt":"Do it",
            "agent":{"harness":"claude-code","model":null,"reasoning":null,"modelOptions":{},"sandbox":"workspace-write"},
            "triggers":[{"_tag":"schedule","cron":"0 9 * * *","timezone":"UTC"}],
            "rateLimit":{"count":50,"windowSeconds":3600},"queue":{"enabled":true,"maxConcurrency":1}
        }))
        .unwrap()
    }

    #[test]
    fn form_errors_use_the_pr_copy_and_keys() {
        let mut c = config();
        assert!(form_errors(&c).is_empty());
        c.name = "  ".into();
        c.prompt.clear();
        c.triggers = vec![
            a::AutomationTrigger::Schedule {
                cron: "* *".into(),
                timezone: "UTC".into(),
                once_at: None,
            },
            a::AutomationTrigger::Slack {
                events: vec![],
                channel_ids: vec![],
                keywords: vec![],
                include_bot_messages: false,
                bot_ids: vec![],
                alerts_only: false,
            },
        ];
        c.notifications = vec![a::AutomationNotification {
            channel: a::NotificationChannel::Email,
            destination: " ".into(),
        }];
        c.rate_limit.count = 0;
        c.queue.max_concurrency = 21;
        let errors = form_errors(&c);
        assert_eq!(errors["name"], "Name the automation.");
        assert_eq!(errors["prompt"], "Describe what the agent should do.");
        assert!(errors.contains_key("trigger-0"));
        assert_eq!(errors["trigger-1"], "Choose at least one event.");
        assert_eq!(errors["notification-0"], "Enter an email address.");
        assert_eq!(errors["rateLimit"], "Allow between 1 and 10,000 runs.");
        assert_eq!(errors["queue"], "Allow between 1 and 20 concurrent runs.");
        c.triggers.clear();
        assert_eq!(form_errors(&c)["triggers"], "Add at least one trigger.");
    }

    #[test]
    fn custom_choice_on_a_preset_cron_edits_the_cron() {
        let mut t = a::AutomationTrigger::Schedule {
            cron: "0 9 * * *".into(),
            timezone: "UTC".into(),
            once_at: None,
        };
        let custom = set_schedule_kind(&t, f::ScheduleKind::Custom);
        assert_eq!(
            schedule_form(&custom, false).unwrap().kind,
            f::ScheduleKind::Daily
        );
        assert_eq!(
            schedule_form(&custom, true).unwrap().kind,
            f::ScheduleKind::Custom
        );
        apply_schedule_inputs(&mut t, true, "", "09:00", "", "*/5 * * * *", "UTC");
        assert!(matches!(&t, a::AutomationTrigger::Schedule { cron, .. } if cron == "*/5 * * * *"));
    }

    #[test]
    fn schedule_inputs_follow_the_visible_frequency() {
        let mut t = a::AutomationTrigger::Schedule {
            cron: "0 9 * * *".into(),
            timezone: "UTC".into(),
            once_at: None,
        };
        apply_schedule_inputs(&mut t, false, "15", "18:30", "", "ignored", "Europe/London");
        assert!(
            matches!(&t, a::AutomationTrigger::Schedule { cron, timezone, .. }
            if cron == "30 18 * * *" && timezone == "Europe/London")
        );
        // An invalid time keeps the previous cron.
        apply_schedule_inputs(&mut t, false, "", "25:00", "", "", "UTC");
        assert!(matches!(&t, a::AutomationTrigger::Schedule { cron, .. } if cron == "30 18 * * *"));
        let hourly = set_schedule_kind(&t, f::ScheduleKind::Hourly);
        assert!(
            matches!(&hourly, a::AutomationTrigger::Schedule { cron, .. } if cron == "30 * * * *")
        );
        let weekly = set_schedule_kind(&t, f::ScheduleKind::Weekly);
        assert!(
            matches!(&weekly, a::AutomationTrigger::Schedule { cron, .. } if cron == "30 18 * * 1")
        );
        let once = set_schedule_kind(&t, f::ScheduleKind::Once);
        assert!(matches!(
            &once,
            a::AutomationTrigger::Schedule {
                once_at: Some(_),
                ..
            }
        ));
        let mut custom = set_schedule_kind(&once, f::ScheduleKind::Custom);
        assert!(
            matches!(&custom, a::AutomationTrigger::Schedule { cron, once_at: None, .. } if cron == "30 9 * * 1-5")
        );
        apply_schedule_inputs(&mut custom, false, "", "", "", " 0 7 * * 2 ", "UTC");
        assert!(
            matches!(&custom, a::AutomationTrigger::Schedule { cron, .. } if cron == "0 7 * * 2")
        );
    }

    #[gpui::test]
    fn single_line_list_inputs_split_like_the_pr(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let input = cx.new(|cx| ComposerInput::new("x", cx).with_single_line());
            input.update(cx, |input, cx| input.set_text("C1, C2 ,".to_owned(), cx));
            assert_eq!(f::split_list(input.read(cx).text()), ["C1", "C2"]);
        });
    }
}
