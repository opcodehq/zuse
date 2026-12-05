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

mod options;
mod triggers;

/// Agents offered in the Agent select. Every entry must be one the engine
/// registers, or saved automations fail at run time with "binary not found".
const HARNESSES: &[HarnessId] = &[
    HarnessId::ClaudeCode,
    HarnessId::Codex,
    HarnessId::Cursor,
    HarnessId::Opencode,
    HarnessId::Grok,
    HarnessId::Devin,
    HarnessId::Kiro,
    HarnessId::Antigravity,
    HarnessId::Pi,
    HarnessId::OhMyPi,
    HarnessId::Hermes,
    HarnessId::Muse,
];

/// Permissions select (the PR's runtime modes, as this engine's sandboxes).
const PERMISSIONS: &[(SandboxLevel, &str)] = &[
    (SandboxLevel::WorkspaceWrite, "Workspace edits"),
    (SandboxLevel::Auto, "Auto"),
    (SandboxLevel::DangerFullAccess, "Full access"),
];

const ENDPOINT_TRIGGERS: &[&str] = &["webhook", "security_scan", "snapshot_build"];

/// One agent's model list on one device, as the engine reports it.
#[derive(Clone)]
pub(super) enum ModelCatalog {
    Loading,
    Ready(Vec<zuse_protocol::Model>),
    Failed,
}

/// The automation title's type size and line height in the dialog header.
const TITLE_TEXT: f32 = 17.0;
const TITLE_LINE: f32 = 24.0;

/// Which input changed, so its value lands in the right config field.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Field {
    Name,
    Description,
    Prompt,
    Model,
    CloudProject,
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
    pub(super) record: Option<a::Automation>,
    config: a::AutomationConfig,
    initial: a::AutomationConfig,
    name: Entity<ComposerInput>,
    description: Entity<ComposerInput>,
    prompt: Entity<ComposerInput>,
    model: Entity<ComposerInput>,
    cloud_project: Entity<ComposerInput>,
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

fn harness_label(harness: &HarnessId) -> &'static str {
    crate::pickers::harness_display_name(*harness)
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
            _ => {}
        }
        let (a_placeholder, b_placeholder) = match trigger {
            a::AutomationTrigger::Slack { .. } => ("All channels", "Any message"),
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
        let device = self
            .automations
            .project
            .as_ref()
            .filter(|(project, _)| *project == initial.project_id)
            .map(|(_, device)| device.clone())
            .or_else(|| {
                self.state
                    .read(cx)
                    .space_row(&initial.project_id)
                    .map(|s| s.device_id.clone())
            })
            .unwrap_or_default();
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
        let model = self.automation_input(
            "Default",
            true,
            c.agent.model.as_deref().unwrap_or(""),
            Field::Model,
            &mut subs,
            cx,
        );
        let cloud_project = self.automation_input(
            "Cloud project ID",
            true,
            c.cloud_machine
                .as_ref()
                .map(|m| m.project_id.as_str())
                .unwrap_or(""),
            Field::CloudProject,
            &mut subs,
            cx,
        );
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
            focus_pending: record.is_none(),
            record,
            more_open: !c.notifications.is_empty(),
            config: initial.clone(),
            initial,
            name,
            description,
            prompt,
            model,
            cloud_project,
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
        let Some(engine) = self.state.read(cx).engine().cloned() else {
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
            Field::Model => {
                let model = text(&e.model).trim().to_owned();
                let model = (!model.is_empty()).then_some(model);
                if model != e.config.agent.model {
                    e.config.agent.model_options.clear();
                    e.config.agent.reasoning = None;
                }
                e.config.agent.model = model;
            }
            Field::CloudProject => {
                let project = text(&e.cloud_project).trim().to_owned();
                if let Some(machine) = e.config.cloud_machine.as_mut() {
                    machine.project_id = project;
                }
            }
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
        if editor.dirty() && !editor.confirm_discard {
            editor.confirm_discard = true;
            cx.notify();
            return;
        }
        self.automations.editor = None;
        cx.notify();
    }

    fn save_automation(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            if let Some(editor) = self.automations.editor.as_mut() {
                editor.error = Some("Zuse isn't connected to its engine yet.".into());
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

    /// Load `harness`'s models on `device` once; the editor re-renders when
    /// they land.
    fn ensure_automation_models(
        &mut self,
        device: &str,
        harness: HarnessId,
        cx: &mut Context<Self>,
    ) {
        let key = (device.to_owned(), harness);
        if self.automations.models.contains_key(&key) {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        self.automations
            .models
            .insert(key.clone(), ModelCatalog::Loading);
        let params = serde_json::json!({
            "harness": harness,
            "force": false,
            "targetDeviceId": device,
        });
        cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(zuse_rpc::methods::LIST_MODELS, params)
                .await;
            let catalog = match result
                .ok()
                .and_then(|value| serde_json::from_value::<Vec<zuse_protocol::Model>>(value).ok())
            {
                Some(models) if !models.is_empty() => {
                    ModelCatalog::Ready(crate::pickers::normalize_model_rows(harness, models))
                }
                _ => ModelCatalog::Failed,
            };
            let _ = this.update(cx, |shell, cx| {
                shell.automations.models.insert(key, catalog);
                cx.notify();
            });
        })
        .detach();
    }

    /// The model dropdown: the agent's default first, then its catalog. A
    /// saved id the catalog no longer lists stays selectable as itself.
    fn render_model_select(
        &mut self,
        theme: &Theme,
        models: &[zuse_protocol::Model],
        config: &a::AutomationConfig,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut ids: Vec<Option<String>> = vec![None];
        let mut options = vec![SelectOption::new("Default")];
        for model in models {
            ids.push(Some(model.id.clone()));
            options.push(SelectOption::new(model.label.clone()));
        }
        if let Some(saved) = &config.agent.model
            && !models.iter().any(|m| &m.id == saved)
        {
            ids.push(Some(saved.clone()));
            options.push(SelectOption::new(saved.clone()));
        }
        let selected = ids
            .iter()
            .position(|id| *id == config.agent.model)
            .unwrap_or(0);
        self.editor_select(
            theme,
            "model".into(),
            "Model",
            options,
            selected,
            move |this, index, _, cx| {
                let Some(id) = ids.get(index).cloned() else {
                    return;
                };
                this.update_editor(cx, |e, cx| {
                    if e.config.agent.model != id {
                        e.config.agent.reasoning = None;
                        e.config.agent.model_options.clear();
                    }
                    e.model.update(cx, |input, cx| {
                        input.set_text(id.clone().unwrap_or_default(), cx)
                    });
                    e.config.agent.model = id;
                })
            },
            cx,
        )
    }

    /// The reasoning dropdown for an explicitly selected model's ladder.
    fn render_reasoning_select(
        &mut self,
        theme: &Theme,
        models: &[zuse_protocol::Model],
        config: &a::AutomationConfig,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ladder = reasoning_levels(models, config.agent.model.as_deref());
        if ladder.is_empty() {
            return disabled_select(theme, &unavailable_reasoning(config.agent.reasoning));
        }
        let saved = config.agent.reasoning;
        let choices = reasoning_choices(&ladder, saved);
        let selected = choices
            .iter()
            .position(|(level, _)| *level == saved)
            .unwrap_or(0);
        let options = choices
            .iter()
            .map(|(_, label)| SelectOption::new(label.clone()))
            .collect();
        let levels: Vec<_> = choices.into_iter().map(|(level, _)| level).collect();
        self.editor_select(
            theme,
            "reasoning".into(),
            "Reasoning",
            options,
            selected,
            move |this, index, _, cx| {
                let Some(level) = levels.get(index).copied() else {
                    return;
                };
                this.update_editor(cx, move |e, _| e.config.agent.reasoning = level)
            },
            cx,
        )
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
        .menu_width(240.0)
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
        let project = editor.project.clone();
        let model_input = editor.model.clone();
        let cloud_project = editor.cloud_project.clone();
        let existing = config.action == a::AutomationAction::ExistingSession;
        let machine = config.cloud_machine.clone();
        let show_machine =
            self.automations.capabilities["cloudMachines"] == true || machine.is_some();
        let slack_only = slack_only(&config);

        let mut cells: Vec<AnyElement> = Vec::new();
        let project_control = self.render_editor_project(theme, cx);
        cells.push(c::field(theme, "Project", project_control, None).into_any_element());
        if show_machine {
            let runs_on = self.editor_select(
                theme,
                "machine".into(),
                "Runs on",
                vec![
                    SelectOption::new("This computer"),
                    SelectOption::new("Boxd"),
                ],
                usize::from(machine.is_some()),
                |this, index, _, cx| {
                    this.update_editor(cx, |e, cx| {
                        e.config.cloud_machine = (index == 1).then(|| a::AutomationCloudMachine {
                            project_id: e.cloud_project.read(cx).text().trim().to_owned(),
                            provider_id: "boxd".into(),
                            base_ref: e
                                .config
                                .cloud_machine
                                .as_ref()
                                .map(|m| m.base_ref.clone())
                                .unwrap_or_else(|| "main".into()),
                        });
                    })
                },
                cx,
            );
            cells.push(c::field(theme, "Runs on", runs_on, None).into_any_element());
            if machine.is_some() {
                cells.push(
                    c::field(
                        theme,
                        "Cloud project",
                        c::input_frame(theme, &cloud_project, false),
                        None,
                    )
                    .into_any_element(),
                );
            }
        }
        // Where it runs fills its own rows; what runs starts on a fresh row.
        if cells.len() % 2 == 1 {
            cells.push(div().into_any_element());
        }

        let action_index = f::ACTIONS
            .iter()
            .position(|(action, ..)| *action == config.action)
            .unwrap_or(0);
        let action_select = self.editor_select(
            theme,
            "action".into(),
            "Action",
            f::ACTIONS
                .iter()
                .map(|(action, label, _)| {
                    let option = SelectOption::new(*label);
                    if *action == a::AutomationAction::AutoTriage && !slack_only {
                        option.detail("Slack triggers only")
                    } else {
                        option
                    }
                })
                .collect(),
            action_index,
            move |this, index, _, cx| {
                let Some((action, ..)) = f::ACTIONS.get(index).copied() else {
                    return;
                };
                this.update_editor(cx, |e, _| {
                    if action == a::AutomationAction::AutoTriage
                        && !slack_only_config(&e.config)
                        && e.config.action != action
                    {
                        return;
                    }
                    e.config.action = action;
                    if action != a::AutomationAction::ExistingSession {
                        e.config.session_id = None;
                    }
                })
            },
            cx,
        );
        cells.push(c::field(theme, "Action", action_select, None).into_any_element());

        if existing {
            let sessions: Vec<(String, String, Option<ChatConfig>)> = self
                .state
                .read(cx)
                .chats_in_space(&project)
                .into_iter()
                .filter(|chat| {
                    chat.device_id == device
                        && (!chat.archived || Some(&chat.id) == config.session_id.as_ref())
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
                .collect();
            let selected = config
                .session_id
                .as_ref()
                .and_then(|id| sessions.iter().position(|(sid, ..)| sid == id));
            let session = if sessions.is_empty() {
                disabled_select(theme, "No sessions yet")
            } else {
                let offset = usize::from(selected.is_none());
                let mut options: Vec<SelectOption> = Vec::new();
                if selected.is_none() {
                    options.push(SelectOption::new("Choose a session…"));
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
                    "session".into(),
                    "Session",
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
                        this.update_editor(cx, |e, cx| {
                            e.config.session_id = Some(id);
                            if let Some(agent) = chat_config {
                                e.model.update(cx, |input, cx| {
                                    input.set_text(agent.model.clone().unwrap_or_default(), cx)
                                });
                                e.config.agent = agent;
                            }
                        })
                    },
                    cx,
                )
            };
            cells.push(c::field(theme, "Session", session, None).into_any_element());
        } else {
            let mut harnesses: Vec<HarnessId> = HARNESSES.to_vec();
            if !harnesses.contains(&config.agent.harness) {
                harnesses.insert(0, config.agent.harness);
            }
            let selected = harnesses
                .iter()
                .position(|h| *h == config.agent.harness)
                .unwrap_or(0);
            let options = harnesses
                .iter()
                .map(|harness| {
                    let mark = harness_mark(*harness, theme);
                    SelectOption::new(harness_label(harness)).leading(mark)
                })
                .collect();
            let agent = self.editor_select(
                theme,
                "agent".into(),
                "Agent",
                options,
                selected,
                move |this, index, _, cx| {
                    let Some(harness) = harnesses.get(index).cloned() else {
                        return;
                    };
                    this.update_editor(cx, |e, cx| {
                        if e.config.agent.harness != harness {
                            e.config.agent.harness = harness;
                            e.config.agent.model = None;
                            e.config.agent.model_options.clear();
                            e.config.agent.reasoning = None;
                            e.model
                                .update(cx, |input, cx| input.set_text(String::new(), cx));
                        }
                    })
                },
                cx,
            );
            cells.push(c::field(theme, "Agent", agent, None).into_any_element());
        }

        // Model and reasoning come from the agent's own catalog on the host
        // device, like the composer's picker. A failed or empty catalog
        // falls back to typing a model id.
        let catalog = if existing {
            None
        } else {
            self.ensure_automation_models(&device, config.agent.harness, cx);
            self.automations
                .models
                .get(&(device.clone(), config.agent.harness))
                .cloned()
        };
        let (model, reasoning) = match (existing, catalog) {
            (true, _) => (
                disabled_select(theme, config.agent.model.as_deref().unwrap_or("Default")),
                disabled_select(
                    theme,
                    config
                        .agent
                        .reasoning
                        .map(crate::pickers::reasoning_label)
                        .unwrap_or("Default"),
                ),
            ),
            (false, Some(ModelCatalog::Ready(models))) => {
                let model = self.render_model_select(theme, &models, &config, cx);
                let reasoning = self.render_reasoning_select(theme, &models, &config, cx);
                (model, reasoning)
            }
            (false, Some(ModelCatalog::Loading)) => (
                disabled_select(theme, "Loading models…"),
                disabled_select(theme, &unavailable_reasoning(config.agent.reasoning)),
            ),
            (false, _) => (
                c::input_frame(theme, &model_input, false).into_any_element(),
                disabled_select(theme, &unavailable_reasoning(config.agent.reasoning)),
            ),
        };
        cells.push(c::field(theme, "Model", model, None).into_any_element());
        cells.push(c::field(theme, "Reasoning", reasoning, None).into_any_element());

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

fn reasoning_levels(
    models: &[zuse_protocol::Model],
    model_id: Option<&str>,
) -> Vec<zuse_protocol::ReasoningLevel> {
    model_id
        .and_then(|id| models.iter().find(|model| model.id == id))
        .map(|model| model.reasoning_levels.clone())
        .unwrap_or_default()
}

/// The Reasoning dropdown's rows: Default (no explicit level), then the
/// model's ladder. A saved level the ladder doesn't offer stays listed last
/// as unavailable, so it's visible and kept until the user picks another row.
fn reasoning_choices(
    ladder: &[zuse_protocol::ReasoningLevel],
    saved: Option<zuse_protocol::ReasoningLevel>,
) -> Vec<(Option<zuse_protocol::ReasoningLevel>, String)> {
    let mut choices = vec![(None, "Default".to_owned())];
    choices.extend(ladder.iter().map(|level| {
        (
            Some(*level),
            crate::pickers::reasoning_label(*level).to_owned(),
        )
    }));
    if let Some(level) = saved
        && !ladder.contains(&level)
    {
        choices.push((Some(level), unavailable_reasoning(Some(level))));
    }
    choices
}

fn unavailable_reasoning(reasoning: Option<zuse_protocol::ReasoningLevel>) -> String {
    reasoning
        .map(|level| format!("{} (unavailable)", crate::pickers::reasoning_label(level)))
        .unwrap_or_else(|| "Default".to_owned())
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
    fn reasoning_requires_a_known_explicit_model() {
        use zuse_protocol::ReasoningLevel;

        let models = vec![zuse_protocol::Model {
            id: "visible-model".into(),
            label: "Visible model".into(),
            description: None,
            reasoning_levels: vec![ReasoningLevel::High],
            options: vec![],
        }];
        assert!(reasoning_levels(&models, None).is_empty());
        assert!(reasoning_levels(&models, Some("missing")).is_empty());
        assert_eq!(
            reasoning_levels(&models, Some("visible-model")),
            [ReasoningLevel::High]
        );
        assert_eq!(
            unavailable_reasoning(Some(ReasoningLevel::High)),
            "High (unavailable)"
        );
        assert_eq!(unavailable_reasoning(None), "Default");
    }

    #[test]
    fn unsupported_saved_reasoning_keeps_the_ladder_selectable() {
        use zuse_protocol::ReasoningLevel;

        let ladder = [ReasoningLevel::High];
        // A saved Medium the model doesn't offer: Default and High stay
        // pickable, and Medium is listed as unavailable rather than lost.
        assert_eq!(
            reasoning_choices(&ladder, Some(ReasoningLevel::Medium)),
            [
                (None, "Default".to_owned()),
                (Some(ReasoningLevel::High), "High".to_owned()),
                (
                    Some(ReasoningLevel::Medium),
                    "Medium (unavailable)".to_owned()
                ),
            ]
        );
        // Supported or absent levels add no extra row.
        assert_eq!(
            reasoning_choices(&ladder, Some(ReasoningLevel::High)).len(),
            2
        );
        assert_eq!(reasoning_choices(&ladder, None).len(), 2);
    }

    #[test]
    fn offered_agents_are_registered_by_the_engine() {
        let registered: Vec<HarnessId> = zuse_engine::registry::default_registry()
            .descriptors()
            .into_iter()
            .map(|d| d.id)
            .collect();
        for harness in HARNESSES {
            assert!(
                registered.contains(harness),
                "{harness:?} is not registered"
            );
        }
        for harness in registered {
            assert!(
                harness == HarnessId::Mock || HARNESSES.contains(&harness),
                "{harness:?} is registered but not offered"
            );
        }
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
