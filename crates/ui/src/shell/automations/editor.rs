//! The automation editor: the PR's right-side Sheet (`automation-editor.tsx`)
//! with borderless name/description, trigger cards, instructions and the
//! agent grid, the collapsed "More options" panel, and a footer that guards
//! unsaved changes. Triggers live in `editor/triggers.rs`, More options in
//! `editor/options.rs`.
use super::controls::{self as c, Variant};
use super::format as f;
use super::*;
use crate::settings::widgets::{self as w, SelectOption};
use std::collections::{BTreeMap, HashMap};
use zuse_engine::registry::HarnessDescriptor;
use zuse_protocol::{ChatConfig, HarnessId, Model, SandboxLevel};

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

/// One computer's agents and their models, as the Agent and Model selects
/// offer them. `None` while loading; `Err` when the computer didn't answer.
#[derive(Default)]
struct Catalog {
    harnesses: Option<Result<Vec<HarnessDescriptor>, String>>,
    models: HashMap<HarnessId, Option<Result<Vec<Model>, String>>>,
    tasks: Vec<Task<()>>,
}

pub(super) struct Editor {
    pub(super) project: String,
    pub(super) device: String,
    /// The computer the automation is saved on ([`crate::computers::LOCAL`]
    /// or another computer's key).
    host: String,
    catalog: Catalog,
    pub(super) record: Option<a::Automation>,
    config: a::AutomationConfig,
    initial: a::AutomationConfig,
    name: Entity<ComposerInput>,
    description: Entity<ComposerInput>,
    prompt: Entity<ComposerInput>,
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
    crate::pickers::harness_display_name(harness.clone())
}

/// The agent as the composer names it: Claude Code through CLIProxyAPI is
/// its own entry there, saved as Claude Code with the proxy connection.
fn picked_harness(agent: &ChatConfig) -> HarnessId {
    use zuse_providers::claude::{CONNECTION_OPTION, PROXY_CONNECTION};
    if agent.harness == HarnessId::ClaudeCode
        && agent
            .model_options
            .get(CONNECTION_OPTION)
            .and_then(|v| v.as_str())
            == Some(PROXY_CONNECTION)
    {
        HarnessId::ClaudeProxy
    } else {
        agent.harness
    }
}

/// Run `picked` with `model`, dropping settings that belonged to the old
/// agent or model.
fn set_agent(agent: &mut ChatConfig, picked: HarnessId, model: Option<String>) {
    let mut harness = picked;
    agent.model = model;
    agent.reasoning = None;
    agent.model_options.clear();
    crate::pickers::to_wire(&mut harness, &mut agent.model_options);
    agent.harness = harness;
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
        let input = cx.new(|cx| {
            let input = ComposerInput::new(placeholder, cx);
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
            catalog: Catalog::default(),
            focus_pending: record.is_none(),
            record,
            more_open: !c.notifications.is_empty(),
            config: initial.clone(),
            initial,
            name,
            description,
            prompt,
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
        self.load_automation_catalog(cx);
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

    /// The device a catalog request targets: only a project reached through
    /// this computer's engine on another device needs one.
    fn catalog_target(&self, host: &str, device: &str, cx: &App) -> Option<String> {
        (host == crate::computers::LOCAL
            && self.state.read(cx).local_device_id.as_deref() != Some(device))
        .then(|| device.to_owned())
    }

    /// Load the agents the editor's computer can run, then the picked
    /// agent's models.
    fn load_automation_catalog(&mut self, cx: &mut Context<Self>) {
        let Some((host, device)) = self
            .automations
            .editor
            .as_ref()
            .map(|e| (e.host.clone(), e.device.clone()))
        else {
            return;
        };
        let engine = self.automation_engine(&host, cx);
        let target = self.catalog_target(&host, &device, cx);
        let Some(editor) = self.automations.editor.as_mut() else {
            return;
        };
        editor.catalog = Catalog::default();
        let Some(engine) = engine else {
            editor.catalog.harnesses = Some(Err("This computer isn't connected.".into()));
            return;
        };
        let task = cx.spawn(async move |this, cx| {
            let mut params = serde_json::json!({});
            if let Some(target) = target {
                params["targetDeviceId"] = target.into();
            }
            let result = engine
                .client()
                .call(zuse_protocol::methods::LIST_HARNESSES, params)
                .await
                .map_err(|e| e.to_string())
                .and_then(|v| {
                    serde_json::from_value::<Vec<HarnessDescriptor>>(v).map_err(|e| e.to_string())
                });
            let _ = this.update(cx, |shell, cx| {
                let Some(editor) = shell
                    .automations
                    .editor
                    .as_mut()
                    .filter(|e| e.host == host && e.device == device)
                else {
                    return;
                };
                editor.catalog.harnesses = Some(result);
                let harness = picked_harness(&editor.config.agent);
                shell.load_automation_models(harness, cx);
                cx.notify();
            });
        });
        editor.catalog.tasks.push(task);
    }

    /// Load `harness`'s models on the editor's computer, once.
    fn load_automation_models(&mut self, harness: HarnessId, cx: &mut Context<Self>) {
        let Some((host, device)) = self
            .automations
            .editor
            .as_ref()
            .filter(|e| !e.catalog.models.contains_key(&harness))
            .map(|e| (e.host.clone(), e.device.clone()))
        else {
            return;
        };
        let Some(engine) = self.automation_engine(&host, cx) else {
            return;
        };
        let target = self.catalog_target(&host, &device, cx);
        let Some(editor) = self.automations.editor.as_mut() else {
            return;
        };
        editor.catalog.models.insert(harness, None);
        let task = cx.spawn(async move |this, cx| {
            let mut params = serde_json::json!({"harness": harness, "force": false});
            if let Some(target) = target {
                params["targetDeviceId"] = target.into();
            }
            let result = engine
                .client()
                .call(zuse_protocol::methods::LIST_MODELS, params)
                .await
                .map_err(|e| e.to_string())
                .and_then(|v| serde_json::from_value::<Vec<Model>>(v).map_err(|e| e.to_string()));
            let _ = this.update(cx, |shell, cx| {
                if let Some(editor) = shell
                    .automations
                    .editor
                    .as_mut()
                    .filter(|e| e.host == host && e.device == device)
                {
                    if let Ok(models) = &result {
                        crate::pickers::remember_model_labels(models);
                    }
                    editor.catalog.models.insert(harness, Some(result));
                    cx.notify();
                }
            });
        });
        editor.catalog.tasks.push(task);
    }

    /// Runs on: another computer holding the project. The automation then
    /// lives in that computer's engine, against its copy of the project.
    fn set_automation_host(&mut self, host: super::hosts::AutomationHost, cx: &mut Context<Self>) {
        let mut moved = false;
        self.update_editor(cx, |e, _| {
            e.config.cloud_machine = None;
            if e.host != host.key || e.project != host.project {
                moved = true;
                e.host = host.key.clone();
                e.project = host.project.clone();
                e.device = host.device.clone();
                e.config.project_id = host.project.clone();
                e.config.session_id = None;
            }
        });
        if moved {
            self.load_automation_catalog(cx);
        }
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
                a::AutomationAction::ExistingSession | a::AutomationAction::CodeScan
            ) {
                e.config.action = a::AutomationAction::NewSession;
                e.config.session_id = None;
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

        let header = c::sheet_header()
            .border_b_1()
            .border_color(theme.border.opacity(0.6))
            .child(
                c::sheet_title(
                    &theme,
                    if editing {
                        "Edit automation"
                    } else {
                        "New automation"
                    },
                )
                .flex_1(),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(c::xs())
                    .text_color(theme.text_muted)
                    .child(if enabled { "On" } else { "Off" })
                    .child(
                        c::switch(&theme, "automation-enabled", enabled, "Enabled").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.update_editor(cx, |e, _| e.config.enabled = !e.config.enabled)
                            }),
                        ),
                    ),
            );

        let triggers = self.render_editor_triggers(&theme, cx);
        let instructions = self.render_editor_instructions(&theme, cx);
        let options = self.render_editor_options(&theme, cx);
        let body = c::sheet_body("automation-editor-body", &scroll)
            .pt(px(16.0))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                let keystroke = &event.keystroke;
                if keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_automation_editor(cx);
                } else if keystroke.key == "enter"
                    && (keystroke.modifiers.platform || keystroke.modifiers.control)
                {
                    cx.stop_propagation();
                    this.save_automation(cx);
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(24.0))
                    .text_size(c::xs())
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .h(px(32.0))
                                    .flex()
                                    .items_center()
                                    .text_size(px(16.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(
                                        div().w_full().h(px(22.0)).overflow_hidden().child(name),
                                    ),
                            )
                            .child(
                                div()
                                    .h(px(24.0))
                                    .flex()
                                    .items_center()
                                    .text_size(c::xs())
                                    .text_color(theme.text_muted)
                                    .child(
                                        div()
                                            .w_full()
                                            .h(px(18.0))
                                            .overflow_hidden()
                                            .child(description),
                                    ),
                            )
                            .when_some(name_error, |el, e| el.child(c::field_error(&theme, e))),
                    )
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

    /// "Instructions": the prompt, then the Runs on / Action / Agent or
    /// Session / Model / Permissions grid.
    fn render_editor_instructions(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let editor = self.automations.editor.as_ref().unwrap();
        let prompt = editor.prompt.clone();
        let prompt_error = editor.shown("prompt");
        let config = editor.config.clone();
        let device = editor.device.clone();
        let project = editor.project.clone();
        let cloud_project_error = editor.shown("cloudProject");
        let existing = config.action == a::AutomationAction::ExistingSession;
        let machine = config.cloud_machine.clone();

        let mut cells: Vec<AnyElement> = Vec::new();
        let runs_on = self.render_runs_on(theme, cx);
        cells.push(c::field(theme, "Runs on", runs_on, None).into_any_element());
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

        let action = self.render_action_select(theme, &config, cx);
        cells.push(c::field(theme, "Action", action, None).into_any_element());

        if existing {
            let sessions: Vec<(String, String, Option<ChatConfig>)> =
                self.automation_sessions(&project, &device, config.session_id.as_deref(), cx);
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
                        option = option.leading(harness_mark(config.harness));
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
                        this.update_editor(cx, |e, _| {
                            e.config.session_id = Some(id);
                            if let Some(agent) = chat_config {
                                e.config.agent = agent;
                            }
                        })
                    },
                    cx,
                )
            };
            cells.push(c::field(theme, "Session", session, None).into_any_element());
        } else {
            let agent = self.render_agent_select(theme, &config, cx);
            cells.push(c::field(theme, "Agent", agent, None).into_any_element());
        }

        let model = if existing {
            let model = config.agent.model.as_deref();
            disabled_select(
                theme,
                &model
                    .map(|id| crate::pickers::known_model_label(id).unwrap_or_else(|| id.into()))
                    .unwrap_or_else(|| "Default".into()),
            )
        } else {
            self.render_model_select(theme, &config, cx)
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

        let mut grid = div().flex().flex_col().gap(px(10.0)).pt(px(4.0));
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
        c::section(theme, "Instructions", None)
            .child(
                div()
                    .id("automation-prompt-frame")
                    .cursor_text()
                    .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
                        window.focus(&focus_prompt.focus_handle(cx), cx);
                    })
                    .min_h(px(112.0))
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
                    .child(div().min_h(px(94.0)).child(prompt)),
            )
            .when_some(prompt_error, |el, e| el.child(c::field_error(theme, e)))
            .child(grid)
            .into_any_element()
    }
}

impl Shell {
    /// Unarchived sessions of `project` on its computer, plus the saved one.
    fn automation_sessions(
        &self,
        project: &str,
        device: &str,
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
        let selected = f::ACTIONS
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
                        a::AutomationAction::ExistingSession | a::AutomationAction::CodeScan
                    ))
            {
                Some("Not on cloud agents")
            } else {
                None
            }
        };
        let options = f::ACTIONS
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
                let Some((action, reuse, ..)) = f::ACTIONS.get(index).copied() else {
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
                                            | a::AutomationAction::CodeScan
                                    ))))
                    {
                        return;
                    }
                    e.config.action = action;
                    e.config.reuse_session = reuse;
                    if action != a::AutomationAction::ExistingSession {
                        e.config.session_id = None;
                    } else {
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

    /// Agent: only agents this computer can run now (installed, enabled in
    /// Settings → Providers, and signed in where they need it), as the
    /// composer offers them. A saved agent that no longer qualifies stays
    /// listed so the automation still reads truthfully.
    fn render_agent_select(
        &mut self,
        theme: &Theme,
        config: &a::AutomationConfig,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let editor = self.automations.editor.as_ref().unwrap();
        let picked = picked_harness(&config.agent);
        let list = match &editor.catalog.harnesses {
            None => return disabled_select(theme, "Loading agents…"),
            Some(Err(_)) => return disabled_select(theme, harness_label(&picked)),
            Some(Ok(list)) => crate::pickers::offered_harnesses(list),
        };
        let mut harnesses: Vec<(HarnessId, bool)> = list.iter().map(|d| (d.id, true)).collect();
        if !harnesses.iter().any(|(h, _)| *h == picked) {
            harnesses.insert(0, (picked, false));
        }
        if harnesses.is_empty() {
            return disabled_select(theme, "No agents set up");
        }
        let selected = harnesses
            .iter()
            .position(|(h, _)| *h == picked)
            .unwrap_or(0);
        let options = harnesses
            .iter()
            .map(|(harness, ready)| {
                let option =
                    SelectOption::new(harness_label(harness)).leading(harness_mark(*harness));
                if *ready {
                    option
                } else {
                    option.detail("Not set up on this computer")
                }
            })
            .collect();
        self.editor_select(
            theme,
            "agent".into(),
            "Agent",
            options,
            selected,
            move |this, index, _, cx| {
                let Some((harness, _)) = harnesses.get(index).copied() else {
                    return;
                };
                this.update_editor(cx, |e, _| {
                    if picked_harness(&e.config.agent) != harness {
                        set_agent(&mut e.config.agent, harness, None);
                    }
                });
                this.load_automation_models(harness, cx);
            },
            cx,
        )
    }

    /// Model: the picked agent's models on this computer, after its default.
    fn render_model_select(
        &mut self,
        theme: &Theme,
        config: &a::AutomationConfig,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let editor = self.automations.editor.as_ref().unwrap();
        let picked = picked_harness(&config.agent);
        let current = config.agent.model.clone();
        let label = |id: &str| crate::pickers::known_model_label(id).unwrap_or_else(|| id.into());
        let models: Vec<(String, String)> = match editor.catalog.models.get(&picked) {
            Some(Some(Ok(models))) => models
                .iter()
                .filter(|m| m.id != "default")
                .map(|m| (m.id.clone(), m.label.clone()))
                .collect(),
            Some(Some(Err(_))) => Vec::new(),
            _ if editor
                .catalog
                .harnesses
                .as_ref()
                .is_some_and(|h| h.is_err()) =>
            {
                Vec::new()
            }
            _ => {
                return disabled_select(
                    theme,
                    &current
                        .as_deref()
                        .map(label)
                        .unwrap_or_else(|| "Loading models…".into()),
                );
            }
        };
        let mut choices: Vec<(Option<String>, String)> = vec![(None, "Default".into())];
        choices.extend(models.into_iter().map(|(id, name)| (Some(id), name)));
        if let Some(id) = &current
            && !choices.iter().any(|(c, _)| c.as_ref() == Some(id))
        {
            choices.push((Some(id.clone()), label(id)));
        }
        let selected = choices
            .iter()
            .position(|(id, _)| *id == current)
            .unwrap_or(0);
        self.editor_select(
            theme,
            "model".into(),
            "Model",
            choices
                .iter()
                .map(|(_, name)| SelectOption::new(name.clone()))
                .collect(),
            selected,
            move |this, index, _, cx| {
                let Some((model, _)) = choices.get(index).cloned() else {
                    return;
                };
                this.update_editor(cx, |e, _| {
                    if e.config.agent.model != model {
                        let picked = picked_harness(&e.config.agent);
                        set_agent(&mut e.config.agent, picked, model);
                    }
                });
            },
            cx,
        )
    }
}

fn harness_mark(harness: HarnessId) -> impl Fn() -> AnyElement + 'static {
    move || {
        let (mark, tint) = crate::pickers::harness_brand_icon(harness);
        icon(mark)
            .size(px(14.0))
            .when_some(tint, |el, tint| el.text_color(tint))
            .into_any_element()
    }
}

fn slack_only_config(config: &a::AutomationConfig) -> bool {
    slack_only(config)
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
