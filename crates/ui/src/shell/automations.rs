//! The Automations page, ported from the automations PR's
//! `automations-page.tsx`, `automation-history.tsx` and
//! `automation-agent-dialog.tsx`: a main-area library with templates, a run
//! history sheet, an agent dialog and the delete confirmation. The editor
//! sheet lives in `editor.rs`; wording in `format.rs`; shared controls in
//! `controls.rs`.
use super::*;
use std::collections::{HashMap, HashSet};
use zuse_protocol::automation as a;
mod controls;
mod editor;
mod format;
pub(in crate::shell) mod intern;
use crate::settings::plugins::catalog_ui;
mod hosts;
use controls::{NoticeTone, Variant};
use editor::Editor;

/// Endpoint triggers whose URL and token the user copies after creating.
const ENDPOINT_TRIGGERS: &[&str] = &["webhook", "security_scan", "snapshot_build"];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Pending {
    Toggle,
    Run,
    Open,
    Delete,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum AgentIntent {
    Generate,
    Suggest,
    /// Asks for an account through the connect card an agent shows in a chat.
    Connect(&'static str),
}

pub(super) struct HistorySheet {
    automation: a::Automation,
    runs: Option<Vec<a::AutomationRun>>,
    error: Option<String>,
    cancelling: HashSet<String>,
    scroll: gpui::ScrollHandle,
    _poll: Option<Task<()>>,
}

#[derive(Default)]
pub(super) struct AutomationsUi {
    /// The project new automations belong to, and its host device.
    project: Option<(String, String)>,
    /// The project the page was asked to show (a project menu entry).
    requested: Option<String>,
    /// `None` while the first list loads.
    rows: Option<Vec<a::Automation>>,
    load_error: Option<String>,
    retrying: bool,
    capabilities: serde_json::Value,
    templates: Vec<serde_json::Value>,
    category: String,
    search: Option<Entity<ComposerInput>>,
    selects: HashMap<SharedString, crate::settings::widgets::SelectState>,
    /// Each agent's model list per device, loaded on first use by the editor.
    pending: HashMap<String, Pending>,
    run_requests: HashMap<String, String>,
    new_menu: popover::Popup<()>,
    row_menu: popover::Popup<String>,
    editor: Option<Editor>,
    history: Option<HistorySheet>,
    delete: Option<a::Automation>,
    load_generation: u64,
    page_scroll: gpui::ScrollHandle,
    load_task: Option<Task<()>>,
    poll_task: Option<Task<()>>,
    tasks: HashMap<String, Task<()>>,
    _subscriptions: Vec<Subscription>,
}

fn harness_label(config: &a::AutomationConfig) -> &'static str {
    if config.action == a::AutomationAction::Intern {
        return "Send to Intern";
    }
    crate::pickers::harness_display_name(config.agent.harness)
}

fn provider_label(id: &str) -> String {
    let mut chars = id.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
        .unwrap_or_default()
}

fn friendly(error: impl std::fmt::Display) -> String {
    let raw = error.to_string();
    let mut text = raw.trim();
    while let Some((head, tail)) = text.split_once(": ")
        && !head.is_empty()
        && !head.contains(char::is_whitespace)
    {
        text = tail.trim();
    }
    text.to_owned()
}

fn info_color() -> gpui::Hsla {
    gpui::rgb(0x60a5fa).into()
}

impl Shell {
    // ── Navigation ──────────────────────────────────────────────────────

    /// The sidebar's Automations entry (and a project menu's): the library
    /// in the main area, scoped to `project` when given.
    pub(crate) fn open_automations_page(
        &mut self,
        project: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.command_palette = None;
        self.set_voice_stage_open(false, cx);
        self.close_space_menu(cx);
        self.close_session_info_overlay(cx);
        // The sidebar entry (None) follows the selected project rather than a
        // project chosen earlier from another project's menu.
        self.automations.requested = project;
        self.set_route(Route::Automations, cx);
        self.close_chat_menu(cx);
        if self.nav.current() != &NavEntry::Automations {
            self.nav.push(NavEntry::Automations);
        }
        self.start_automation_polling(cx);
        cx.notify();
    }

    /// Project context-menu entry.
    pub(in crate::shell) fn open_automations(&mut self, project: String, cx: &mut Context<Self>) {
        self.open_automations_page(Some(project), cx);
    }

    fn automation_target(&self, cx: &App) -> Option<(String, String)> {
        let state = self.state.read(cx);
        let id = self
            .automations
            .requested
            .clone()
            .filter(|id| state.space_row(id).is_some())
            .or_else(|| {
                state
                    .selected_space
                    .clone()
                    .filter(|id| state.space_row(id).is_some())
            })
            .or_else(|| state.spaces.first().map(|s| s.id.clone()))?;
        let space = state.space_row(&id)?;
        Some((space.id.clone(), space.device_id.clone()))
    }

    fn project_name(&self, id: &str, cx: &App) -> String {
        if let Some(intern) = a::scoped_intern(id) {
            return self
                .state
                .read(cx)
                .interns
                .iter()
                .find(|z| z.id == intern)
                .map_or_else(|| "Intern".into(), |z| z.config.name.clone());
        }
        self.state
            .read(cx)
            .space_row(id)
            .map(|s| s.display_name().to_owned())
            .unwrap_or_else(|| "Unknown project".into())
    }

    // ── Loading ─────────────────────────────────────────────────────────

    fn ensure_automations_loaded(&mut self, cx: &mut Context<Self>) {
        let target = self.automation_target(cx);
        if target != self.automations.project {
            self.automations.project = target;
            self.automations.rows = None;
            self.automations.load_error = None;
            self.automations.capabilities = serde_json::Value::Null;
            self.automations.templates.clear();
            self.load_all_automations(cx);
        }
    }

    /// Each other computer holding the project, with its engine: their
    /// automations are listed beside this computer's.
    fn remote_automation_lists(
        &self,
        cx: &App,
    ) -> Vec<(crate::state::EngineHandle, String, String)> {
        self.automation_hosts(cx)
            .into_iter()
            .skip(1)
            .filter_map(|host| {
                Some((
                    self.automation_engine(&host.key, cx)?,
                    host.device,
                    host.project,
                ))
            })
            .collect()
    }

    fn load_all_automations(&mut self, cx: &mut Context<Self>) {
        let Some((_, device)) = self.automations.project.clone() else {
            return;
        };
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            self.automations.load_error = Some("Zuse isn't connected to its engine yet.".into());
            return;
        };
        let remotes = self.remote_automation_lists(cx);
        self.automations.load_generation = self.automations.load_generation.wrapping_add(1);
        let generation = self.automations.load_generation;
        let target = self.automations.project.clone();
        self.automations.load_task = Some(cx.spawn(async move |this, cx| {
            let remote_rows = list_remote_automations(remotes).await;
            let result = futures::try_join!(
                engine.client().call_as::<Vec<a::Automation>>(
                    a::LIST,
                    serde_json::json!({"targetDeviceId": device})
                ),
                engine.client().call_as::<Vec<serde_json::Value>>(
                    a::TEMPLATES,
                    serde_json::json!({"targetDeviceId": device})
                ),
                engine.client().call(
                    a::CAPABILITIES,
                    serde_json::json!({"targetDeviceId": device})
                ),
            );
            let _ = this.update(cx, |shell, cx| {
                shell.automations.retrying = false;
                if shell.automations.project != target {
                    return;
                }
                match result {
                    Ok((mut rows, templates, capabilities)) => {
                        if shell.automations.load_generation == generation {
                            rows.extend(remote_rows);
                            shell.automations.rows = Some(rows);
                        }
                        shell.automations.templates = templates;
                        shell.automations.capabilities = capabilities;
                        shell.automations.load_error = None;
                    }
                    Err(error) => shell.automations.load_error = Some(friendly(error)),
                }
                cx.notify();
            });
        }));
    }

    fn reload_automations(&mut self, cx: &mut Context<Self>) {
        let Some((_, device)) = self.automations.project.clone() else {
            return;
        };
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let remotes = self.remote_automation_lists(cx);
        self.automations.load_generation = self.automations.load_generation.wrapping_add(1);
        let generation = self.automations.load_generation;
        self.automations.tasks.insert(
            "reload".into(),
            cx.spawn(async move |this, cx| {
                let remote_rows = list_remote_automations(remotes).await;
                let result = engine
                    .client()
                    .call_as::<Vec<a::Automation>>(
                        a::LIST,
                        serde_json::json!({"targetDeviceId": device}),
                    )
                    .await;
                let _ = this.update(cx, |shell, cx| {
                    // Keep the last good list; the next poll or an action retries.
                    if let Ok(mut rows) = result
                        && shell.automations.load_generation == generation
                    {
                        rows.extend(remote_rows);
                        shell.automations.rows = Some(rows);
                        shell.automations.load_error = None;
                        cx.notify();
                    }
                });
            }),
        );
    }

    /// Refresh the list every 15s while the page is showing.
    fn start_automation_polling(&mut self, cx: &mut Context<Self>) {
        if self.automations.poll_task.is_some() {
            return;
        }
        self.automations.poll_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(15))
                    .await;
                let alive = this
                    .update(cx, |shell, cx| {
                        if !matches!(shell.route, Route::Automations) {
                            return false;
                        }
                        shell.reload_automations(cx);
                        true
                    })
                    .unwrap_or(false);
                if !alive {
                    let _ = this.update(cx, |shell, _| shell.automations.poll_task = None);
                    break;
                }
            }
        }));
    }

    fn set_automation_pending(&mut self, id: &str, value: Option<Pending>) {
        match value {
            Some(value) => {
                self.automations.pending.insert(id.to_owned(), value);
            }
            None => {
                self.automations.pending.remove(id);
            }
        }
    }

    fn replace_automation(&mut self, record: a::Automation) {
        let rows = self.automations.rows.get_or_insert_with(Vec::new);
        if let Some(slot) = rows.iter_mut().find(|r| r.id == record.id) {
            *slot = record;
        } else {
            rows.insert(0, record);
        }
    }

    /// Call the engine of the computer that owns `project`'s automations.
    fn automation_call(
        &mut self,
        key: String,
        project: &str,
        method: &'static str,
        mut params: serde_json::Value,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Shell, anyhow::Result<serde_json::Value>, &mut Context<Shell>) + 'static,
    ) {
        if self.automations.project.is_none() {
            return;
        }
        let host = self.automation_host(project, cx);
        let Some(engine) = self.automation_engine(&host.key, cx) else {
            crate::toast::error(
                cx,
                format!("Connect to {} to manage this automation.", host.label),
            );
            return;
        };
        params["targetDeviceId"] = serde_json::json!(host.device);
        self.automations.tasks.insert(
            key.clone(),
            cx.spawn(async move |this, cx| {
                let result = engine
                    .client()
                    .call(method, params)
                    .await
                    .map_err(|e| anyhow::anyhow!("{e}"));
                let _ = this.update(cx, |shell, cx| {
                    shell.automations.tasks.remove(&key);
                    done(shell, result, cx);
                    cx.notify();
                });
            }),
        );
        cx.notify();
    }

    // ── Actions ─────────────────────────────────────────────────────────

    fn automation_failed(
        &mut self,
        title: &str,
        error: impl std::fmt::Display,
        cx: &mut Context<Self>,
    ) {
        crate::toast::error(cx, format!("{title}. {}", friendly(error)));
    }

    fn open_automation_record(&mut self, record: a::Automation, cx: &mut Context<Self>) {
        self.close_automation_menus(cx);
        self.set_automation_pending(&record.id, Some(Pending::Open));
        let id = record.id.clone();
        self.automation_call(
            format!("open:{id}"),
            &record.config.project_id,
            a::GET,
            serde_json::json!({"id": id}),
            cx,
            move |shell, result, cx| {
                shell.set_automation_pending(&id, None);
                match result
                    .and_then(|v| serde_json::from_value::<a::Automation>(v).map_err(Into::into))
                {
                    Ok(latest) => {
                        shell.open_automation_editor(latest.config.clone(), Some(latest), cx)
                    }
                    Err(error) => {
                        shell.automation_failed("Could not open the automation", error, cx)
                    }
                }
            },
        );
    }

    fn toggle_automation(&mut self, record: a::Automation, enabled: bool, cx: &mut Context<Self>) {
        if self.automations.pending.contains_key(&record.id) {
            return;
        }
        self.set_automation_pending(&record.id, Some(Pending::Toggle));
        let mut config = record.config.clone();
        config.enabled = enabled;
        let id = record.id.clone();
        self.automation_call(
            format!("toggle:{id}"),
            &record.config.project_id,
            a::SAVE,
            serde_json::json!({"id": record.id, "expectedRevision": record.revision, "config": config}),
            cx,
            move |shell, result, cx| {
                shell.set_automation_pending(&id, None);
                match result.and_then(|v| serde_json::from_value::<a::Automation>(v).map_err(Into::into)) {
                    Ok(saved) => shell.replace_automation(saved),
                    Err(error) => shell.automation_failed(
                        if enabled {
                            "Could not enable the automation"
                        } else {
                            "Could not pause the automation"
                        },
                        error,
                        cx,
                    ),
                }
            },
        );
    }

    fn run_automation(&mut self, record: a::Automation, cx: &mut Context<Self>) {
        self.close_automation_menus(cx);
        if self.automations.pending.contains_key(&record.id) {
            return;
        }
        // A retried run reuses its request ID so it can't start twice.
        let request = self
            .automations
            .run_requests
            .entry(record.id.clone())
            .or_insert_with(|| uuid::Uuid::new_v4().to_string())
            .clone();
        self.set_automation_pending(&record.id, Some(Pending::Run));
        let id = record.id.clone();
        let name = record.config.name.clone();
        self.automation_call(
            format!("run:{id}"),
            &record.config.project_id,
            a::RUN,
            serde_json::json!({"id": record.id, "requestId": request}),
            cx,
            move |shell, result, cx| {
                shell.set_automation_pending(&id, None);
                match result
                    .and_then(|v| serde_json::from_value::<a::AutomationRun>(v).map_err(Into::into))
                {
                    Ok(run) => {
                        shell.automations.run_requests.remove(&id);
                        if run.status == a::AutomationRunStatus::Skipped {
                            let detail = run.error.map(|e| format!(". {e}")).unwrap_or_default();
                            crate::toast::info(cx, format!("{name} was skipped{detail}"));
                        } else {
                            crate::toast::success(cx, format!("{name} started"));
                        }
                        if shell
                            .automations
                            .history
                            .as_ref()
                            .is_some_and(|h| h.automation.id == id)
                        {
                            shell.load_automation_runs(cx);
                        }
                    }
                    Err(error) => shell.automation_failed("Could not start the run", error, cx),
                }
            },
        );
    }

    fn delete_automation(&mut self, record: a::Automation, cx: &mut Context<Self>) {
        self.set_automation_pending(&record.id, Some(Pending::Delete));
        let id = record.id.clone();
        let name = record.config.name.clone();
        self.automation_call(
            format!("delete:{id}"),
            &record.config.project_id,
            a::DELETE,
            serde_json::json!({"id": id}),
            cx,
            move |shell, result, cx| {
                shell.set_automation_pending(&id, None);
                match result {
                    Ok(_) => {
                        if let Some(rows) = shell.automations.rows.as_mut() {
                            rows.retain(|r| r.id != id);
                        }
                        shell.automations.delete = None;
                        crate::toast::success(cx, format!("Deleted {name}"));
                    }
                    Err(error) => {
                        shell.automation_failed("Could not delete the automation", error, cx)
                    }
                }
            },
        );
    }

    /// Open the editor on a new automation, starting from `patch`.
    fn create_automation(
        &mut self,
        patch: impl FnOnce(&mut a::AutomationConfig),
        cx: &mut Context<Self>,
    ) {
        self.close_automation_menus(cx);
        let Some((project, _)) = self.automations.project.clone() else {
            crate::toast::error(cx, "Add a project before creating an automation.");
            return;
        };
        let mut config = self.default_automation_config(project, cx);
        patch(&mut config);
        self.open_automation_editor(config, None, cx);
    }

    fn create_from_template(&mut self, template: serde_json::Value, cx: &mut Context<Self>) {
        self.create_automation(
            move |config| {
                config.name = template["name"].as_str().unwrap_or("").to_owned();
                config.description = template["description"].as_str().unwrap_or("").to_owned();
                config.prompt = template["prompt"].as_str().unwrap_or("").to_owned();
                if let Ok(mut trigger) =
                    serde_json::from_value::<a::AutomationTrigger>(template["trigger"].clone())
                {
                    // Templates use UTC; schedule them in the user's own timezone.
                    if let a::AutomationTrigger::Schedule { timezone, .. } = &mut trigger {
                        *timezone = format::local_timezone();
                    }
                    config.triggers = vec![trigger];
                }
                if let Ok(action) =
                    serde_json::from_value::<a::AutomationAction>(template["action"].clone())
                {
                    config.action = action;
                    // Read-only scans are enforced only on this computer.
                    if action == a::AutomationAction::CodeScan {
                        config.cloud_machine = None;
                    }
                }
            },
            cx,
        );
    }

    fn duplicate_automation(&mut self, record: a::Automation, cx: &mut Context<Self>) {
        self.create_automation(
            move |config| {
                *config = record.config.clone();
                config.name = format!("{} (copy)", record.config.name);
                config.enabled = false;
            },
            cx,
        );
    }

    /// The editor's save completed: show the row and confirm.
    pub(super) fn automation_saved(
        &mut self,
        saved: a::Automation,
        created: bool,
        cx: &mut Context<Self>,
    ) {
        let needs_endpoint = created
            && saved
                .config
                .triggers
                .iter()
                .any(|t| ENDPOINT_TRIGGERS.contains(&format::trigger_kind(t)));
        let title = if created {
            format!("Created {}", saved.config.name)
        } else {
            format!("Saved {}", saved.config.name)
        };
        let description = if needs_endpoint {
            "Copy the endpoint URL and token into the event source."
        } else if saved.config.enabled {
            "It now accepts triggers."
        } else {
            "It stays paused until you enable it."
        };
        self.replace_automation(saved);
        crate::toast::success(cx, format!("{title}. {description}"));
        cx.notify();
    }

    fn show_templates(&mut self, cx: &mut Context<Self>) {
        self.close_automation_menus(cx);
        self.automations.page_scroll.scroll_to_bottom();
        cx.notify();
    }

    fn close_automation_menus(&mut self, cx: &mut Context<Self>) {
        if self.automations.new_menu.begin_close() {
            popover::reap_popup(cx, |shell: &mut Self| &mut shell.automations.new_menu);
        }
        if self.automations.row_menu.begin_close() {
            popover::reap_popup(cx, |shell: &mut Self| &mut shell.automations.row_menu);
        }
        cx.notify();
    }

    // ── History ─────────────────────────────────────────────────────────

    fn open_automation_history(&mut self, record: a::Automation, cx: &mut Context<Self>) {
        self.close_automation_menus(cx);
        self.automations.history = Some(HistorySheet {
            automation: record,
            runs: None,
            error: None,
            cancelling: HashSet::new(),
            scroll: gpui::ScrollHandle::new(),
            _poll: None,
        });
        self.load_automation_runs(cx);
        self.schedule_history_poll(cx);
    }

    fn load_automation_runs(&mut self, cx: &mut Context<Self>) {
        let Some((id, project)) = self.automations.history.as_ref().map(|h| {
            (
                h.automation.id.clone(),
                h.automation.config.project_id.clone(),
            )
        }) else {
            return;
        };
        self.automation_call(
            format!("runs:{id}"),
            &project,
            a::RUNS,
            serde_json::json!({"id": id, "limit": 50}),
            cx,
            move |shell, result, _| {
                let Some(history) = shell
                    .automations
                    .history
                    .as_mut()
                    .filter(|h| h.automation.id == id)
                else {
                    return;
                };
                match result.and_then(|v| {
                    serde_json::from_value::<Vec<a::AutomationRun>>(v).map_err(Into::into)
                }) {
                    Ok(runs) => {
                        history.runs = Some(runs);
                        history.error = None;
                    }
                    Err(error) => history.error = Some(friendly(error)),
                }
            },
        );
    }

    /// Poll quickly only while a run can still change.
    fn schedule_history_poll(&mut self, cx: &mut Context<Self>) {
        let Some(history) = self.automations.history.as_mut() else {
            return;
        };
        let id = history.automation.id.clone();
        history._poll = Some(cx.spawn(async move |this, cx| {
            loop {
                let active = this
                    .update(cx, |shell, _| {
                        shell
                            .automations
                            .history
                            .as_ref()
                            .filter(|h| h.automation.id == id)
                            .map(|h| {
                                h.runs
                                    .as_ref()
                                    .is_some_and(|runs| runs.iter().any(format::run_is_active))
                            })
                    })
                    .ok()
                    .flatten();
                let Some(active) = active else { break };
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(if active { 3 } else { 15 }))
                    .await;
                let open = this
                    .update(cx, |shell, cx| {
                        let open = shell
                            .automations
                            .history
                            .as_ref()
                            .is_some_and(|h| h.automation.id == id);
                        if open {
                            shell.load_automation_runs(cx);
                        }
                        open
                    })
                    .unwrap_or(false);
                if !open {
                    break;
                }
            }
        }));
    }

    fn cancel_automation_run(&mut self, run: String, cx: &mut Context<Self>) {
        if let Some(history) = self.automations.history.as_mut() {
            history.cancelling.insert(run.clone());
        }
        let key = run.clone();
        let Some(project) = self
            .automations
            .history
            .as_ref()
            .map(|h| h.automation.config.project_id.clone())
        else {
            return;
        };
        self.automation_call(
            format!("cancel:{run}"),
            &project,
            a::CANCEL,
            serde_json::json!({"runId": run}),
            cx,
            move |shell, result, cx| {
                if let Some(history) = shell.automations.history.as_mut() {
                    history.cancelling.remove(&key);
                }
                match result {
                    Ok(_) => shell.load_automation_runs(cx),
                    Err(error) => shell.automation_failed("Could not cancel the run", error, cx),
                }
            },
        );
    }

    fn open_automation_run(&mut self, run: &a::AutomationRun, cx: &mut Context<Self>) {
        if let Some(cloud) = &run.cloud {
            // Cloud runs live in the cloud agent's own chat.
            let state = self.state.read(cx);
            if let (Some(controller), Some(subject)) = (
                crate::computers::local_controller(cx),
                state.cloud_user_id(),
            ) {
                let target = crate::state::CloudTarget {
                    organization: None,
                    controller,
                    subject: subject.to_owned(),
                    workspace: cloud.workspace_id.clone(),
                    initial_session: cloud.chat_id.clone(),
                };
                self.automations.history = None;
                crate::open_cloud_window(target, cx);
            } else {
                crate::toast::error(
                    cx,
                    "Could not open the cloud agent. Sign in to open this run.",
                );
            }
        } else if !run.chat_id.is_empty() {
            let project = self
                .automations
                .history
                .as_ref()
                .map(|h| h.automation.config.project_id.clone())
                .unwrap_or_default();
            self.automations.history = None;
            self.open_automation_chat(&project, run.chat_id.clone(), cx);
        }
        cx.notify();
    }
}

impl ChatSurface {
    // ── Agent dialog ────────────────────────────────────────────────────

    /// Describe and Suggest open an ordinary chat in the project. The Zuse
    /// MCP automation tools carry the how-to (catalog first, save paused,
    /// confirm before enabling), so the conversation reads like any other.
    fn open_automation_agent(
        &mut self,
        intent: AgentIntent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_automation_chat(intent, cx);
        if intent == AgentIntent::Generate {
            window.focus(&self.chat.composer().focus_handle(cx), cx);
        }
    }
}

impl Shell {
    pub(super) fn start_automation_chat(&mut self, intent: AgentIntent, cx: &mut Context<Self>) {
        self.close_automation_menus(cx);
        let Some(project) = self.automations.project.as_ref().map(|(p, _)| p.clone()) else {
            return;
        };
        self.open_new_session(Some(project), cx);
        // The canvas swaps its own saved draft in once the selection change
        // settles; seed after that so it isn't overwritten.
        cx.spawn(async move |this, cx| {
            let _ =
                this.update(cx, |this, cx| {
                    this.chat(cx).composer().clone().update(cx, |composer, cx| {
                        match intent {
                    AgentIntent::Generate => {
                        composer.seed_draft("Create an automation that ".into(), cx)
                    }
                    AgentIntent::Connect(tracker) => {
                        composer.start_with_prompt(format!("Connect {tracker}"), cx)
                    }
                    AgentIntent::Suggest => composer.start_with_prompt(
                        "Look at this project's recent work and suggest automations worth setting \
                     up. For each, explain the trigger, what the agent would do and why it helps."
                            .into(),
                        cx,
                    ),
                }
                    })
                });
        })
        .detach();
        cx.notify();
    }

    // ── Page ────────────────────────────────────────────────────────────

    pub(super) fn render_automations_page(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.ensure_automations_loaded(cx);
        self.start_automation_polling(cx);
        let theme = Theme::of(cx).clone();
        let has_project = self.automations.project.is_some();
        let header = self.render_automations_header(&theme, has_project, cx);
        let list = self.render_automation_library(&theme, has_project, cx);
        let templates = self.render_automation_templates(&theme, has_project, cx);
        let error = self.automations.load_error.clone().map(|error| {
            let retrying = self.automations.retrying;
            controls::notice(
                &theme,
                NoticeTone::Error,
                div().child(format!("Couldn’t load automations. {error}")),
                Some(
                    controls::btn(&theme, "automations-retry", Variant::Ghost, None, "Retry")
                        .when(retrying, |b| b.opacity(0.6))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.automations.retrying = true;
                            this.load_all_automations(cx);
                            cx.notify();
                        }))
                        .into_any_element(),
                ),
            )
        });
        // Same column, gutter and top inset as the Plugins page.
        let padding = catalog_ui::page_padding(
            f32::from(window.viewport_size().width) - crate::shell::page_sidebar_inset(cx),
        );
        div()
            .id("automations-page")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .overflow_y_scroll()
            .track_scroll(&self.automations.page_scroll)
            .text_color(theme.text)
            .child(
                div()
                    .mx_auto()
                    .w_full()
                    .max_w(px(catalog_ui::PAGE_MAX_WIDTH))
                    .flex()
                    .flex_col()
                    .gap(px(32.0))
                    .px(px(padding))
                    .pt(px(32.0))
                    .pb(px(40.0))
                    .text_size(controls::xs())
                    .child(header)
                    .children(error)
                    .child(list)
                    .child(templates),
            )
            .into_any_element()
    }

    fn render_automations_header(
        &mut self,
        theme: &Theme,
        has_project: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let open = self.automations.new_menu.get().is_some();
        let mut trigger = controls::btn(
            theme,
            "automations-new",
            Variant::Primary,
            Some(icons::PLUS),
            "New",
        )
        .aria_expanded(open)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, window, _| {
                window.prevent_default();
                this.automations.new_menu.note_trigger_press();
            }),
        )
        .on_click(cx.listener(|this, _, _, cx| {
            if this.automations.new_menu.take_press_was_open() {
                this.close_automation_menus(cx);
            } else {
                this.automations.new_menu.open(());
                cx.notify();
            }
        }));
        if open {
            let card = self.render_new_menu(theme, has_project, cx);
            trigger = trigger.relative().child(popover::anchored_menu_below_end(
                "automations-new-menu",
                card,
                self.automations.new_menu.closing_since(),
            ));
        }
        div()
            .flex()
            .items_start()
            .justify_between()
            .gap(px(16.0))
            // The Plugins page's heading, so the two library pages read alike.
            .child(
                catalog_ui::page_heading(
                    theme,
                    "Automations",
                    "Run agents on a schedule or when something happens.",
                )
                .flex_1(),
            )
            .child(trigger)
    }

    fn menu_item(
        theme: &Theme,
        id: &'static str,
        path: &'static str,
        label: &'static str,
        disabled: bool,
        destructive: bool,
    ) -> gpui::Stateful<gpui::Div> {
        let color = if destructive {
            theme.danger
        } else {
            theme.text
        };
        popover::menu_row(theme, false, id)
            .id(id)
            .h(px(28.0))
            .py(px(0.0))
            .gap(px(8.0))
            .text_size(controls::xs())
            .when(destructive, |el| el.text_color(color))
            .when(disabled, |el| el.opacity(0.5).cursor_default())
            .child(icon(path).size(px(14.0)).text_color(if destructive {
                color
            } else {
                theme.text_muted
            }))
            .child(label)
    }

    fn render_new_menu(
        &mut self,
        theme: &Theme,
        has_project: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = theme.for_popup();
        popover::popover_card(&theme)
            .w(px(208.0))
            .flex()
            .flex_col()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_automation_menus(cx)))
            .child(
                Self::menu_item(
                    &theme,
                    "automations-new-blank",
                    icons::AUTOMATION_EDIT,
                    "Blank automation",
                    !has_project,
                    false,
                )
                .when(has_project, |el| {
                    el.on_click(cx.listener(|this, _, _, cx| this.create_automation(|_| {}, cx)))
                }),
            )
            .child(
                Self::menu_item(
                    &theme,
                    "automations-new-template",
                    icons::AUTOMATION_TEMPLATES,
                    "From a template",
                    false,
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| this.show_templates(cx))),
            )
            .child(popover::menu_separator())
            .child(
                Self::menu_item(
                    &theme,
                    "automations-new-describe",
                    icons::AUTOMATION_DESCRIBE,
                    "Describe to an agent",
                    !has_project,
                    false,
                )
                .when(has_project, |el| {
                    el.on_click(cx.listener(|this, _, window, cx| {
                        this.open_automation_agent(AgentIntent::Generate, window, cx)
                    }))
                }),
            )
            .child(
                Self::menu_item(
                    &theme,
                    "automations-new-suggest",
                    icons::AUTOMATION_SUGGEST,
                    "Suggest automations",
                    !has_project,
                    false,
                )
                .when(has_project, |el| {
                    el.on_click(cx.listener(|this, _, window, cx| {
                        this.open_automation_agent(AgentIntent::Suggest, window, cx)
                    }))
                }),
            )
            .into_any_element()
    }

    fn render_automation_library(
        &mut self,
        theme: &Theme,
        has_project: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut section = div().flex().flex_col().gap(px(4.0));
        let Some(rows) = self.automations.rows.clone() else {
            if self.automations.load_error.is_none() {
                section = section
                    .child(controls::skeleton(theme, 48.0))
                    .child(controls::skeleton(theme, 48.0));
            }
            return section;
        };
        if rows.is_empty() {
            if self.automations.load_error.is_some() {
                return section;
            }
            return section.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .rounded(px(12.0))
                    .bg(theme.ink(0.03))
                    .px(px(24.0))
                    .py(px(40.0))
                    .text_center()
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child("No automations yet"),
                    )
                    .child(
                        div()
                            .mt(px(4.0))
                            .max_w(px(320.0))
                            .text_color(theme.text_muted)
                            .child("Pick a template below, or describe what you want and let an agent set it up."),
                    )
                    .child(
                        div()
                            .mt(px(16.0))
                            .flex()
                            .gap(px(6.0))
                            .child(
                                controls::btn(theme, "automations-empty-describe", Variant::Outline, Some(icons::AUTOMATION_DESCRIBE), "Describe to an agent")
                                    .when(!has_project, |b| b.opacity(0.5))
                                    .when(has_project, |b| {
                                        b.on_click(cx.listener(|this, _, window, cx| this.open_automation_agent(AgentIntent::Generate, window, cx)))
                                    }),
                            )
                            .child(
                                controls::btn(theme, "automations-empty-suggest", Variant::Ghost, None, "Suggest for me")
                                    .when(!has_project, |b| b.opacity(0.5))
                                    .when(has_project, |b| {
                                        b.on_click(cx.listener(|this, _, window, cx| this.open_automation_agent(AgentIntent::Suggest, window, cx)))
                                    }),
                            ),
                    ),
            );
        }
        if rows.len() > 6 && self.automations.search.is_none() {
            let input = cx.new(|cx| ComposerInput::new("Search", cx));
            self.automations._subscriptions.push(cx.subscribe(
                &input,
                |_: &mut Shell, _, _: &crate::composer::ComposerInputEvent, cx| cx.notify(),
            ));
            self.automations.search = Some(input);
        }
        let query = self
            .automations
            .search
            .as_ref()
            .filter(|_| rows.len() > 6)
            .map(|input| input.read(cx).text().to_owned())
            .unwrap_or_default();
        let search = self
            .automations
            .search
            .clone()
            .filter(|_| rows.len() > 6)
            .map(|input| {
                div()
                    .h(px(28.0))
                    .w(px(192.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .rounded(px(6.0))
                    .bg(theme.ink(0.055))
                    .px(px(10.0))
                    .child(
                        icon(icons::MAGNIFER)
                            .size(px(14.0))
                            .text_color(theme.text_muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(18.0))
                            .overflow_hidden()
                            .child(input),
                    )
            });
        let projects: HashSet<&str> = rows.iter().map(|r| r.config.project_id.as_str()).collect();
        // Name the project on each row whenever this host has several: new
        // automations default to the selected project, so a single-project
        // list must still say which one it is.
        let device = self.automations.project.as_ref().map(|(_, d)| d.as_str());
        let host_projects = self
            .state
            .read(cx)
            .spaces
            .iter()
            .filter(|s| Some(s.device_id.as_str()) == device)
            .count();
        let many_projects = projects.len() > 1 || host_projects > 1;
        section = section.child(
            div()
                .h(px(28.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .px(px(8.0))
                .pb(px(4.0))
                .child(catalog_ui::section_label(theme, "Your automations").p_0())
                .children(search),
        );
        let filtered: Vec<a::Automation> = format::filter_automations(&rows, &query)
            .into_iter()
            .cloned()
            .collect();
        if filtered.is_empty() {
            return section.child(
                div()
                    .px(px(8.0))
                    .py(px(16.0))
                    .text_color(theme.text_muted)
                    .child("Nothing matches."),
            );
        }
        let mut list = div().flex().flex_col().gap(px(2.0));
        for record in filtered {
            let project = many_projects.then(|| self.project_name(&record.config.project_id, cx));
            list = list.child(self.render_automation_row(theme, record, project, cx));
        }
        section.child(list)
    }

    fn render_automation_row(
        &mut self,
        theme: &Theme,
        record: a::Automation,
        project: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let config = record.config.clone();
        let pending = self.automations.pending.get(&record.id).copied();
        let status: SharedString = if pending == Some(Pending::Run) {
            "Starting…".into()
        } else {
            format::status(&record).into()
        };
        let note = format::attention(&record);
        let connect = format::connect_target(&record).filter(|_| pending.is_none());
        let paused = note.is_some();
        let mut detail = format!(
            "{} · {}",
            format::describe_triggers(&config.triggers),
            harness_label(&config)
        );
        if let Some(machine) = &config.cloud_machine {
            detail.push_str(&format!(" on {}", provider_label(&machine.provider_id)));
        }
        if let Some(project) = project {
            detail.push_str(&format!(" · {project}"));
        }
        let kind = config
            .triggers
            .first()
            .map(format::trigger_kind)
            .unwrap_or("manual");
        let wash = theme.ink(0.045);
        let edit = record.clone();
        let toggle = record.clone();
        let menu_open = self
            .automations
            .row_menu
            .get()
            .is_some_and(|id| *id == record.id);
        let menu_id = record.id.clone();
        let menu_press = record.id.clone();
        let mut more = controls::icon_btn(
            theme,
            SharedString::from(format!("automation-more-{}", record.id)),
            icons::MORE_HORIZONTAL,
            "More actions",
        )
        .aria_expanded(menu_open)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, window, _| {
                window.prevent_default();
                let id = menu_press.clone();
                this.automations
                    .row_menu
                    .note_trigger_press_matching(|open| *open == id);
            }),
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            if this.automations.row_menu.take_press_was_open() {
                this.close_automation_menus(cx);
            } else {
                this.automations.row_menu.open(menu_id.clone());
                cx.notify();
            }
        }));
        if menu_open {
            let card = self.render_row_menu(theme, record.clone(), pending, cx);
            more = more.relative().child(popover::anchored_menu_below_end(
                SharedString::from(format!("automation-row-menu-{}", record.id)),
                card,
                self.automations.row_menu.closing_since(),
            ));
        }
        div()
            .id(SharedString::from(format!("automation-row-{}", record.id)))
            .flex()
            .items_center()
            .gap(px(12.0))
            .rounded(px(8.0))
            .px(px(8.0))
            .py(px(8.0))
            .hover(move |s| s.bg(wash))
            .when(pending == Some(Pending::Delete), |el| el.opacity(0.5))
            .child(
                div()
                    .id(SharedString::from(format!("automation-edit-{}", record.id)))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .cursor_pointer()
                    .role(gpui::Role::Button)
                    .aria_label(SharedString::from(format!("Edit {}", config.name)))
                    .when(pending != Some(Pending::Open), |el| {
                        el.on_click(cx.listener(move |this, _, _, cx| {
                            this.open_automation_record(edit.clone(), cx)
                        }))
                    })
                    .child(controls::trigger_glyph(theme, kind))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(13.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .when(!config.enabled, |el| el.text_color(theme.text_muted))
                                    .child(SharedString::from(config.name.clone())),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_color(theme.text_muted)
                                    .child(SharedString::from(detail)),
                            ),
                    ),
            )
            .when_some(connect, |el, tracker| {
                el.child(
                    controls::btn(
                        theme,
                        SharedString::from(format!("automation-connect-{}", record.id)),
                        Variant::Outline,
                        None,
                        format!("Connect {tracker}"),
                    )
                    .when_some(note.clone(), |el, note| {
                        el.tooltip(crate::settings::widgets::text_tooltip(note))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_automation_agent(AgentIntent::Connect(tracker), window, cx)
                    })),
                )
            })
            .when(connect.is_none(), |el| {
                el.child(
                    div()
                        .id(SharedString::from(format!(
                            "automation-status-{}",
                            record.id
                        )))
                        .when_some(note, |el, note| {
                            el.tooltip(crate::settings::widgets::text_tooltip(note))
                        })
                        .flex_none()
                        .w(px(128.0))
                        .truncate()
                        .text_right()
                        .text_size(controls::xxs())
                        .text_color(if record.needs_approval {
                            theme.text
                        } else if paused {
                            theme.danger
                        } else {
                            theme.text_muted
                        })
                        .child(status),
                )
            })
            .child(
                controls::switch(
                    theme,
                    format!("automation-switch-{}", record.id),
                    config.enabled,
                    if config.enabled {
                        format!("Turn off {}", config.name)
                    } else {
                        format!("Turn on {}", config.name)
                    },
                )
                .when(pending.is_some(), |el| el.opacity(0.6).cursor_default())
                .when(pending.is_none(), |el| {
                    let enabled = !config.enabled;
                    el.on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_automation(toggle.clone(), enabled, cx)
                    }))
                }),
            )
            .child(more)
            .into_any_element()
    }

    fn render_row_menu(
        &mut self,
        theme: &Theme,
        record: a::Automation,
        pending: Option<Pending>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = theme.for_popup();
        let (run, history, edit, duplicate, delete) = (
            record.clone(),
            record.clone(),
            record.clone(),
            record.clone(),
            record.clone(),
        );
        popover::popover_card(&theme)
            .w(px(160.0))
            .flex()
            .flex_col()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_automation_menus(cx)))
            .child(
                Self::menu_item(
                    &theme,
                    "automation-menu-run",
                    icons::ACTION_PLAY,
                    "Run now",
                    pending.is_some(),
                    false,
                )
                .when(pending.is_none(), |el| {
                    el.on_click(
                        cx.listener(move |this, _, _, cx| this.run_automation(run.clone(), cx)),
                    )
                }),
            )
            .child(
                Self::menu_item(
                    &theme,
                    "automation-menu-runs",
                    icons::AUTOMATION_RUNS,
                    "Runs",
                    false,
                    false,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_automation_history(history.clone(), cx)
                })),
            )
            .child(
                Self::menu_item(
                    &theme,
                    "automation-menu-edit",
                    icons::AUTOMATION_EDIT,
                    "Edit",
                    false,
                    false,
                )
                .on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.open_automation_record(edit.clone(), cx)
                    }),
                ),
            )
            .child(
                Self::menu_item(
                    &theme,
                    "automation-menu-duplicate",
                    icons::COPY,
                    "Duplicate",
                    false,
                    false,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.duplicate_automation(duplicate.clone(), cx)
                })),
            )
            .child(popover::menu_separator())
            .child(
                Self::menu_item(
                    &theme,
                    "automation-menu-delete",
                    icons::TRASH_BIN_MINIMALISTIC,
                    "Delete",
                    false,
                    true,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.close_automation_menus(cx);
                    this.automations.delete = Some(delete.clone());
                    cx.notify();
                })),
            )
            .into_any_element()
    }

    fn render_automation_templates(
        &mut self,
        theme: &Theme,
        has_project: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let templates = self.automations.templates.clone();
        let mut categories: Vec<String> = vec!["All".into()];
        for template in &templates {
            if let Some(category) = template["category"].as_str()
                && !categories.iter().any(|c| c == category)
            {
                categories.push(category.to_owned());
            }
        }
        if self.automations.category.is_empty() || !categories.contains(&self.automations.category)
        {
            self.automations.category = "All".into();
        }
        let selected = categories
            .iter()
            .position(|c| *c == self.automations.category)
            .unwrap_or(0);
        let key: SharedString = "template-category".into();
        self.automations.selects.entry(key.clone()).or_default();
        let select = (categories.len() > 1).then(|| {
            let options = categories.iter().map(|c| {
                crate::settings::widgets::SelectOption::new(if c == "All" {
                    "All categories".to_owned()
                } else {
                    c.clone()
                })
            });
            let picks = categories.clone();
            let reach_key = key.clone();
            crate::settings::widgets::select(
                "automation-template-category",
                "Template category",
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
            .width(176.0)
            .dense()
            .on_select(move |shell, ix, _, cx| {
                if let Some(category) = picks.get(ix) {
                    shell.automations.category = category.clone();
                    cx.notify();
                }
            })
            .render(&self.automations.selects[&key], cx)
            .h(px(28.0))
            .text_size(controls::xs())
        });
        let header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .px(px(8.0))
            .pb(px(4.0))
            .child(catalog_ui::section_label(theme, "Templates").p_0())
            .children(select);
        let mut section = div().flex().flex_col().gap(px(4.0)).child(header);
        if templates.is_empty()
            && self.automations.rows.is_none()
            && self.automations.load_error.is_none()
        {
            let column = || {
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(controls::skeleton(theme, 48.0))
                    .child(controls::skeleton(theme, 48.0))
            };
            return section.child(div().flex().gap(px(4.0)).child(column()).child(column()));
        }
        let category = self.automations.category.clone();
        let visible: Vec<serde_json::Value> = templates
            .into_iter()
            .filter(|t| category == "All" || t["category"].as_str() == Some(category.as_str()))
            .collect();
        let mut left = div().flex_1().min_w_0().flex().flex_col().gap(px(2.0));
        let mut right = div().flex_1().min_w_0().flex().flex_col().gap(px(2.0));
        for (index, template) in visible.into_iter().enumerate() {
            let button = self.render_template_button(theme, template, has_project, cx);
            if index % 2 == 0 {
                left = left.child(button);
            } else {
                right = right.child(button);
            }
        }
        section = section.child(div().flex().gap(px(16.0)).child(left).child(right));
        section
    }

    fn render_template_button(
        &mut self,
        theme: &Theme,
        template: serde_json::Value,
        has_project: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = template["id"].as_str().unwrap_or("template").to_owned();
        let kind = template["trigger"]["_tag"]
            .as_str()
            .unwrap_or("manual")
            .to_owned();
        let name = template["name"].as_str().unwrap_or("").to_owned();
        let description = template["description"].as_str().unwrap_or("").to_owned();
        let wash = theme.ink(0.045);
        div()
            .id(SharedString::from(format!("automation-template-{id}")))
            .flex()
            .items_center()
            .gap(px(12.0))
            .rounded(px(8.0))
            .px(px(8.0))
            .py(px(8.0))
            .cursor_pointer()
            .role(gpui::Role::Button)
            .tab_index(0)
            .hover(move |s| s.bg(wash))
            .when(!has_project, |el| el.opacity(0.6))
            .when(has_project, |el| {
                el.on_click(cx.listener(move |this, _, _, cx| {
                    this.create_from_template(template.clone(), cx)
                }))
            })
            .child(controls::trigger_glyph(theme, &kind))
            .child(catalog_ui::title_block(
                theme,
                name,
                description,
                crate::typography::TEXT_SM,
                crate::typography::TEXT_XS,
            ))
            .into_any_element()
    }

    // ── Overlays ────────────────────────────────────────────────────────

    pub(super) fn render_automation_overlay(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.automations.delete.is_some() {
            return Some(self.render_automation_delete(viewport, cx));
        }
        if self.automations.history.is_some() {
            return Some(self.render_automation_history(viewport, cx));
        }
        if self.automations.editor.is_some() {
            return self.render_automation_editor(viewport, window, cx);
        }
        None
    }

    fn render_automation_delete(
        &mut self,
        viewport: gpui::Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let record = self.automations.delete.clone().unwrap();
        let deleting = self.automations.pending.get(&record.id) == Some(&Pending::Delete);
        let card = popover::dialog_card(&theme)
            .w(px(384.0))
            .gap(px(8.0))
            .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && !deleting {
                    this.automations.delete = None;
                    cx.notify();
                }
            }))
            .child(popover::dialog_title(
                &theme,
                &format!("Delete {}?", record.config.name),
            ))
            .child(popover::dialog_body(
                &theme,
                "Future triggers stop immediately. Sessions from earlier runs are kept.",
            ))
            .child(
                div()
                    .mt(px(12.0))
                    .flex()
                    .justify_end()
                    .gap(px(6.0))
                    .child(
                        controls::btn(
                            &theme,
                            "automation-delete-cancel",
                            Variant::Ghost,
                            None,
                            "Cancel",
                        )
                        .when(!deleting, |b| {
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.automations.delete = None;
                                cx.notify();
                            }))
                        }),
                    )
                    .child(
                        controls::btn(
                            &theme,
                            "automation-delete-confirm",
                            Variant::Destructive,
                            None,
                            "Delete",
                        )
                        .when(deleting, |b| b.opacity(0.6))
                        .when(!deleting, |b| {
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.delete_automation(record.clone(), cx)
                            }))
                        }),
                    ),
            );
        popover::modal("automation-delete", viewport, card.into_any_element())
    }

    fn render_automation_history(
        &mut self,
        viewport: gpui::Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let history = self.automations.history.as_ref().unwrap();
        let automation = history.automation.clone();
        let runs = history.runs.clone();
        let error = history.error.clone();
        let cancelling = history.cancelling.clone();
        let scroll = history.scroll.clone();
        let running = self.automations.pending.get(&automation.id) == Some(&Pending::Run);
        let now = chrono::Utc::now().timestamp_millis();
        let run_record = automation.clone();
        let header = controls::sheet_header()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(controls::sheet_title(
                        &theme,
                        automation.config.name.clone(),
                    ))
                    .child(
                        div()
                            .truncate()
                            .text_size(controls::xxs())
                            .text_color(theme.text_muted)
                            .child(format::describe_triggers(&automation.config.triggers)),
                    ),
            )
            .child(
                controls::btn(
                    &theme,
                    "automation-history-run",
                    Variant::Outline,
                    Some(icons::ACTION_PLAY),
                    "Run now",
                )
                .when(running, |b| b.opacity(0.6))
                .when(!running, |b| {
                    b.on_click(cx.listener(move |this, _, _, cx| {
                        this.run_automation(run_record.clone(), cx)
                    }))
                }),
            )
            .child(
                controls::icon_btn(&theme, "automation-history-close", icons::CLOSE, "Close")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.automations.history = None;
                        cx.notify();
                    })),
            );
        let loading_error = error.is_some();
        let mut body =
            controls::sheet_body("automation-history-body", &scroll).text_size(controls::xs());
        if let Some(error) = error {
            body = body.child(
                controls::notice(
                    &theme,
                    NoticeTone::Error,
                    div().child(format!("Couldn’t load runs. {error}")),
                    None,
                )
                .mb(px(8.0)),
            );
        }
        match runs {
            None => {
                if !loading_error {
                    body = body.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(controls::skeleton(&theme, 40.0).rounded(px(6.0)))
                            .child(controls::skeleton(&theme, 40.0).rounded(px(6.0)))
                            .child(controls::skeleton(&theme, 40.0).rounded(px(6.0))),
                    );
                }
            }
            Some(runs) if runs.is_empty() => {
                body = body.child(
                    div()
                        .py(px(40.0))
                        .flex()
                        .justify_center()
                        .text_color(theme.text_muted)
                        .child("No runs yet."),
                );
            }
            Some(runs) => {
                let mut list = div().flex().flex_col();
                let count = runs.len();
                for (index, run) in runs.into_iter().enumerate() {
                    let (label, tone) = format::run_status(run.status);
                    let dot = match tone {
                        format::RunTone::Success => theme.success,
                        format::RunTone::Error => theme.danger,
                        format::RunTone::Info => info_color(),
                        format::RunTone::Warning => theme.warning,
                        format::RunTone::Outline => theme.text_muted.opacity(0.5),
                    };
                    let title = match (&run.cloud, run.status) {
                        (Some(cloud), a::AutomationRunStatus::Completed) => {
                            format!("Started on {}", provider_label(&cloud.provider_id))
                        }
                        (None, a::AutomationRunStatus::Completed)
                            if run.revision == automation.revision
                                && automation.config.action == a::AutomationAction::Intern =>
                        {
                            "Delivered to Intern".to_owned()
                        }
                        _ => label.to_owned(),
                    };
                    let mut time = format::format_time(run.created_at);
                    if let Some(duration) = format::run_duration(&run, now) {
                        time.push_str(&format!(" · {duration}"));
                    }
                    let active = matches!(
                        run.status,
                        a::AutomationRunStatus::Queued | a::AutomationRunStatus::Running
                    );
                    let cancel_id = run.id.clone();
                    let busy = cancelling.contains(&run.id);
                    let open = run.clone();
                    let has_chat = !run.chat_id.is_empty() || run.cloud.is_some();
                    list =
                        list.child(
                            div()
                                .py(px(10.0))
                                .when(index + 1 < count, |el| {
                                    el.border_b_1().border_color(theme.border.opacity(0.5))
                                })
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(10.0))
                                        .child(
                                            div().flex_none().size(px(6.0)).rounded_full().bg(dot),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .child(
                                                    div()
                                                        .flex()
                                                        .min_w_0()
                                                        .child(div().flex_none().child(title))
                                                        .child(
                                                            div()
                                                                .min_w_0()
                                                                .truncate()
                                                                .text_color(theme.text_muted)
                                                                .child(format!(
                                                                    " · {}",
                                                                    format::run_source(&run)
                                                                )),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(controls::xxs())
                                                        .text_color(theme.text_muted)
                                                        .child(time),
                                                ),
                                        )
                                        .when(active, |row| {
                                            row.child(
                                                controls::btn(
                                                    &theme,
                                                    SharedString::from(format!(
                                                        "automation-run-cancel-{}",
                                                        run.id
                                                    )),
                                                    Variant::Ghost,
                                                    None,
                                                    "Cancel",
                                                )
                                                .text_color(theme.text_muted)
                                                .when(busy, |b| b.opacity(0.6))
                                                .when(!busy, |b| {
                                                    b.on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.cancel_automation_run(
                                                                cancel_id.clone(),
                                                                cx,
                                                            )
                                                        },
                                                    ))
                                                }),
                                            )
                                        })
                                        .when(has_chat, |row| {
                                            row.child(
                                                controls::btn(
                                                    &theme,
                                                    SharedString::from(format!(
                                                        "automation-run-open-{}",
                                                        run.id
                                                    )),
                                                    Variant::Ghost,
                                                    None,
                                                    "Open",
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.open_automation_run(&open, cx)
                                                })),
                                            )
                                        }),
                                )
                                .when_some(run.error.clone(), |el, error| {
                                    el.child(
                                        div()
                                            .mt(px(4.0))
                                            .pl(px(16.0))
                                            .max_h(px(48.0))
                                            .overflow_hidden()
                                            .text_size(controls::xxs())
                                            .text_color(theme.danger)
                                            .child(error),
                                    )
                                })
                                .when_some(
                                    run.error
                                        .is_none()
                                        .then(|| format::output_preview(run.output.as_deref()))
                                        .flatten(),
                                    |el, preview| {
                                        el.child(
                                            div()
                                                .mt(px(4.0))
                                                .pl(px(16.0))
                                                .max_h(px(34.0))
                                                .overflow_hidden()
                                                .text_size(controls::xxs())
                                                .text_color(theme.text_muted)
                                                .child(preview),
                                        )
                                    },
                                ),
                        );
                }
                body = body.child(list);
            }
        }
        controls::sheet(
            "automation-history-sheet",
            &theme,
            viewport,
            controls::HISTORY_WIDTH,
            header,
            body,
            None,
            cx.listener(|this, _, _, cx| {
                this.automations.history = None;
                cx.notify();
            }),
        )
    }

    // ── Fixtures ────────────────────────────────────────────────────────

    #[cfg(feature = "browser-fixture")]
    pub(in crate::shell) fn fixture_automations(&mut self, variant: &str, cx: &mut Context<Self>) {
        // Variants: page, empty, menu, row-menu, history, delete, agent,
        // editor, editor-new.
        let project = {
            let state = self.state.read(cx);
            state
                .spaces
                .iter()
                .find(|s| s.id == "zuse")
                .or_else(|| state.spaces.first())
                .map(|s| (s.id.clone(), s.device_id.clone()))
        };
        let Some((project_id, device)) = project else {
            return;
        };
        self.automations.requested = Some(project_id.clone());
        self.automations.project = Some((project_id.clone(), device));
        self.automations.editor = None;
        self.automations.history = None;
        self.automations.delete = None;
        self.automations.load_error = None;
        // Each fixture route starts with every menu closed.
        self.automations.new_menu = popover::Popup::default();
        self.automations.row_menu = popover::Popup::default();
        self.automations.capabilities = serde_json::json!({"environment":"cloud","cloudWake":true,"slackConfigured":true,"slackTeams":[{"id":"T0ACME"}],"cloudMachines":true,"emailNotifications":true,"slackNotifications":true});
        self.automations.templates = zuse_automations::templates()
            .as_array()
            .cloned()
            .unwrap_or_default();
        let now = chrono::Utc::now().timestamp_millis();
        let agent = zuse_protocol::ChatConfig {
            plan: false,
            harness: zuse_protocol::HarnessId::ClaudeCode,
            model: None,
            reasoning: None,
            model_options: Default::default(),
            sandbox: zuse_protocol::SandboxLevel::WorkspaceWrite,
        };
        let rule = |id: &str,
                    name: &str,
                    trigger: serde_json::Value,
                    action: &str,
                    enabled: bool,
                    next: Option<i64>| a::Automation {
            id: id.into(),
            revision: 1,
            config: serde_json::from_value(serde_json::json!({
                "projectId": project_id, "name": name, "enabled": enabled, "action": action,
                "prompt": "Investigate and report.", "agent": agent, "triggers": [trigger]
            }))
            .unwrap(),
            created_at: 0,
            updated_at: 0,
            next_run_at: next,
            needs_approval: false,
            paused_reason: None,
            problem: None,
            problem_account: None,
        };
        let triage = rule(
            "triage",
            "Production alert triage",
            serde_json::json!({"_tag":"slack","events":["message"],"channelIds":["C0ALERTS"],"keywords":[],"includeBotMessages":true,"botIds":["B0STACK"],"alertsOnly":true}),
            "auto_triage",
            true,
            None,
        );
        self.automations.rows = Some(vec![
            triage.clone(),
            rule(
                "review",
                "Daily code review",
                serde_json::json!({"_tag":"schedule","cron":"0 9 * * 1","timezone":"Europe/London"}),
                "code_scan",
                true,
                zuse_automations::schedule::next(
                    &a::AutomationTrigger::Schedule {
                        cron: "0 9 * * 1".into(),
                        timezone: "Europe/London".into(),
                        once_at: None,
                    },
                    now,
                )
                .unwrap(),
            ),
            rule(
                "issues",
                "Fix new GitHub issues",
                serde_json::json!({"_tag":"github","events":["issues"],"repositories":["opcodehq/zuse"],"actions":["opened"]}),
                "new_session",
                true,
                None,
            ),
            rule(
                "changelog",
                "Weekly changelog",
                serde_json::json!({"_tag":"schedule","cron":"0 16 * * 5","timezone":"UTC"}),
                "new_session",
                false,
                None,
            ),
        ]);
        self.set_route(Route::Automations, cx);
        match variant {
            "empty" => self.automations.rows = Some(vec![]),
            "attention" => {
                let rows = self.automations.rows.as_mut().unwrap();
                rows[2].config.enabled = false;
                rows[2].needs_approval = true;
                rows[3].paused_reason =
                    Some("Turned off after 3 failed runs. The project folder is missing".into());
            }
            "menu" => self.automations.new_menu.open(()),
            "row-menu" => self.automations.row_menu.open("triage".into()),
            "delete" => self.automations.delete = Some(triage.clone()),
            "agent" => self.start_automation_chat(AgentIntent::Generate, cx),
            "editor" => {
                self.open_automation_editor(triage.config.clone(), Some(triage.clone()), cx)
            }
            "editor-cloud" | "editor-cloud-picker" => {
                self.state.update(cx, |state, cx| {
                    state.apply_cloud_account(serde_json::json!({"user":{"id":"automation-fixture"},"orgId":null}));
                    state.apply_cloud_sidebar_catalog(
                        &serde_json::json!({"accountId":"automation-fixture","organizationId":null,"ownerId":"automation-fixture","projects":[
                            {"projectId":"fixture-zuse","displayName":"Zuse","repositoryIdentity":"github.com/opcodehq/zuse","defaultBranch":"main","canCreate":true},
                            {"projectId":"fixture-docs","displayName":"Documentation","repositoryIdentity":"github.com/opcodehq/docs","defaultBranch":"main","canCreate":true}
                        ]}),
                        &serde_json::json!({"accountId":"automation-fixture","organizationId":null,"workspaces":[]}),
                        cx,
                    );
                });
                let mut config = self.default_automation_config(project_id.clone(), cx);
                config.name = "Daily website review".into();
                config.prompt = "Review the website and documentation. Report the top 5–10 improvements ranked by expected impact, with the page, concrete fix, and effort. Keep it short and skip anything already fine. Do not commit, push, merge, or deploy.".into();
                self.open_automation_editor(config, None, cx);
                self.set_automation_cloud(cx);
                if variant == "editor-cloud-picker" {
                    self.automations
                        .selects
                        .entry("automation-select-cloud-project".into())
                        .or_default()
                        .open(0);
                }
            }
            "editor-new" => {
                let config = self.default_automation_config(project_id.clone(), cx);
                self.open_automation_editor(config, None, cx);
            }
            "history" => {
                let run = |id: &str,
                           source: &str,
                           status: a::AutomationRunStatus,
                           ago: i64,
                           secs: i64,
                           error: Option<&str>| a::AutomationRun {
                    id: id.into(),
                    automation_id: "triage".into(),
                    revision: 1,
                    event_id: id.into(),
                    source: source.into(),
                    status,
                    chat_id: "chat-0".into(),
                    created_at: now - ago,
                    started_at: (status != a::AutomationRunStatus::Skipped).then_some(now - ago),
                    finished_at: (status != a::AutomationRunStatus::Running)
                        .then_some(now - ago + secs * 1000),
                    error: error.map(str::to_owned),
                    output: None,
                    cloud: None,
                    issue: None,
                };
                self.automations.history = Some(HistorySheet {
                    automation: triage,
                    runs: Some(vec![
                        run(
                            "r1",
                            "slack",
                            a::AutomationRunStatus::Running,
                            90_000,
                            0,
                            None,
                        ),
                        run(
                            "r2",
                            "slack",
                            a::AutomationRunStatus::Completed,
                            3 * 3_600_000,
                            64,
                            None,
                        ),
                        run(
                            "r3",
                            "manual",
                            a::AutomationRunStatus::Failed,
                            26 * 3_600_000,
                            12,
                            Some("The project directory is unavailable on this host."),
                        ),
                        run(
                            "r4",
                            "slack",
                            a::AutomationRunStatus::Skipped,
                            2 * 86_400_000,
                            0,
                            Some("Rate limit reached"),
                        ),
                    ]),
                    error: None,
                    cancelling: HashSet::new(),
                    scroll: gpui::ScrollHandle::new(),
                    _poll: None,
                });
            }
            _ => {}
        }
        cx.notify();
    }
}

/// The window's calls into its chat area (see `Shell::with_chat`).
impl Shell {
    pub(super) fn open_automation_agent(
        &mut self,
        intent: AgentIntent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.with_chat(cx, |chat, cx| {
            chat.open_automation_agent(intent, window, cx)
        })
    }
}

/// The automations other computers hold for the project. A computer that
/// doesn't answer only leaves its rows out; this computer's list still loads.
async fn list_remote_automations(
    remotes: Vec<(crate::state::EngineHandle, String, String)>,
) -> Vec<a::Automation> {
    let lists = futures::future::join_all(remotes.into_iter().map(
        |(engine, device, project)| async move {
            engine
                .client()
                .call_as::<Vec<a::Automation>>(
                    a::LIST,
                    serde_json::json!({"targetDeviceId": device}),
                )
                .await
                .map(|rows| {
                    rows.into_iter()
                        .filter(|row| row.config.project_id == project)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        },
    ))
    .await;
    lists.into_iter().flatten().collect()
}
