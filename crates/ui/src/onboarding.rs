//! Workspace setup on the desktop: the shared onboarding
//! (`zuse_viewport::onboarding`) over the whole app for each new workspace. This side
//! decides when it shows, finds the agent CLIs on this computer, starts the
//! browser sign-in and hands the shell what only it can do (pick a folder,
//! connect Linear, open the first chat). Chat import and personal defaults
//! stay in Settings → General, Appearance and Defaults.
use crate::{
    desktop_import, settings,
    state::{AppState, EngineHandle},
    theme::Theme,
};
use gpui::{prelude::*, *};
use serde_json::{Value, json};
use zuse_engine::registry::{HarnessDescriptor, descriptor_enabled};
use zuse_protocol::{HarnessId, methods};
use zuse_viewport::{
    cloud_repositories::{RepositoryPanel, StartChat, StartSetupChat},
    onboarding::{Event, LocalAgent, Onboarding, Step, T3Threads},
    slack_settings::SlackPanel,
    workspace_team::TeamCard,
};

/// What the shell does for onboarding.
pub enum Request {
    /// Pick a folder on this computer and add it as a project.
    AddFolder,
    /// Pick the computers to import T3 Code threads from.
    ImportT3,
    ConnectLinear,
    ConnectDiscord,
    StartChat(StartChat),
    /// Open the setup chat on the base computer the flow just paid for.
    StartSetupChat(StartSetupChat),
    /// Onboarding closed; `pair_phone` opens Remote access next.
    Finished {
        pair_phone: bool,
    },
}

pub struct FirstRun {
    state: Entity<AppState>,
    desktop: Entity<desktop_import::Onboarding>,
    /// Built on the first frame it shows (its fields need a window).
    view: Option<Entity<Onboarding>>,
    /// A step asked for before the view existed.
    open_at: Option<Option<String>>,
    workspace: Option<String>,
    decided: bool,
    visible: bool,
    recorded: Option<Step>,
    harnesses: Option<Result<Vec<HarnessDescriptor>, String>>,
    harness_task: Option<Task<()>>,
    /// The agent list is being read.
    harnesses_loading: bool,
    sign_in_task: Option<Task<()>>,
    /// What T3 Code on this computer has to import.
    t3_threads: Option<T3Threads>,
    t3_task: Option<Task<()>>,
}

impl EventEmitter<Request> for FirstRun {}

impl FirstRun {
    pub fn new(
        state: Entity<AppState>,
        desktop: Entity<desktop_import::Onboarding>,
        cx: &mut Context<Self>,
    ) -> Self {
        let embedded = true;
        // While onboarding may show, the previous-version import waits for
        // it instead of opening its own dialog.
        desktop.update(cx, |desktop, cx| desktop.set_embedded(embedded, cx));
        cx.observe(&desktop, |this, _, cx| this.decide(cx)).detach();
        cx.observe(&state, |this, _, cx| {
            this.decide(cx);
            // Read the list once an engine is attached, and again if it was
            // refused for a workspace that has since opened.
            if this.visible
                && !this.harnesses_loading
                && match &this.harnesses {
                    None => true,
                    Some(Err(error)) => is_workspace_changed(error),
                    Some(Ok(_)) => false,
                }
            {
                this.load_harnesses(cx);
            }
            this.sync_view(cx);
        })
        .detach();
        let mut this = Self {
            state,
            desktop,
            view: None,
            open_at: None,
            workspace: None,
            decided: false,
            visible: false,
            recorded: None,
            harnesses: None,
            harness_task: None,
            harnesses_loading: false,
            sign_in_task: None,
            t3_threads: None,
            t3_task: None,
        };
        this.decide(cx);
        this
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    /// Re-evaluate on startup and every account/workspace update. A reconnect
    /// without an identity is not a new workspace. Each workspace gets a fresh
    /// flow; completed and skipped workspaces stay closed.
    fn decide(&mut self, cx: &mut Context<Self>) {
        let Some(workspace) = self.state.read(cx).workspace_identity() else {
            return;
        };
        if self.workspace.as_ref() != Some(&workspace) {
            self.workspace = Some(workspace.clone());
            self.decided = false;
            self.visible = false;
            self.view = None;
            self.open_at = None;
            self.recorded = None;
            self.desktop
                .update(cx, |desktop, cx| desktop.set_embedded(true, cx));
            cx.notify();
        }
        if self.decided {
            return;
        }
        if settings::current(cx).onboarding_completed {
            settings::update(settings::SavePolicy::Immediate, cx, |s| {
                s.migrate_onboarding_completion(&workspace);
            });
        }
        if settings::current(cx)
            .onboarding_completed_workspaces
            .contains(&workspace)
        {
            self.decided = true;
            self.desktop
                .update(cx, |desktop, cx| desktop.set_embedded(false, cx));
            return;
        }
        // Account/workspace onboarding must not depend on local CLI discovery
        // after a join/switch. Only local mode waits for the import discovery.
        if workspace == "local" {
            let Some(discovery) = self.desktop.read(cx).discovery() else {
                return;
            };
            if discovery.pending {
                self.decided = true;
                self.finish_silently(cx);
                return;
            }
        }
        self.decided = true;
        self.show(cx);
    }

    fn show(&mut self, cx: &mut Context<Self>) {
        self.visible = true;
        self.load_harnesses(cx);
        cx.notify();
    }

    /// Reopens onboarding at a step (`repositories`, `agents`, `first-task`),
    /// for "Set up Cloud" and a workspace created from the switcher.
    pub fn open_at(&mut self, step: Option<&str>, cx: &mut Context<Self>) {
        match &self.view {
            Some(view) => view.update(cx, |view, cx| view.open_at(step, cx)),
            None => self.open_at = Some(step.map(str::to_owned)),
        }
        self.show(cx);
    }

    /// Lends the shell's workspace card and cloud panels to the flow. Called
    /// each frame onboarding is up; unchanged entities are ignored.
    pub fn attach(
        &mut self,
        team: Option<Entity<TeamCard>>,
        panels: Option<(Entity<RepositoryPanel>, Entity<SlackPanel>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.visible {
            return;
        }
        let view = self.ensure_view(window, cx);
        view.update(cx, |view, cx| {
            view.set_team(team, cx);
            let (repositories, slack) = panels.unzip();
            view.set_repositories(repositories, cx);
            view.set_slack(slack, cx);
        });
    }

    fn ensure_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<Onboarding> {
        if let Some(view) = &self.view {
            return view.clone();
        }
        let view = cx.new(|cx| Onboarding::new(true, window, cx));
        cx.observe(&view, |this, _, cx| this.record_step(cx))
            .detach();
        cx.subscribe(&view, |this, _, event: &Event, cx| this.on_event(event, cx))
            .detach();
        cx.subscribe(&view, |_, _, start: &StartChat, cx| {
            cx.emit(Request::StartChat(start.clone()))
        })
        .detach();
        cx.subscribe(&view, |_, _, start: &StartSetupChat, cx| {
            cx.emit(Request::StartSetupChat(start.clone()))
        })
        .detach();
        self.view = Some(view.clone());
        if let Some(step) = self.open_at.take() {
            view.update(cx, |view, cx| view.open_at(step.as_deref(), cx));
        }
        self.sync_view(cx);
        view
    }

    /// Pushes the account, this computer's agents and the first project
    /// into the flow.
    fn sync_view(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.view.clone() else {
            return;
        };
        let (status, folder) = {
            let state = self.state.read(cx);
            let status = if zuse_viewport::cloud_gate::enabled() {
                state
                    .cloud_account()
                    .map_or(Value::Null, |status| (*status).clone())
            } else {
                Value::Null
            };
            let folder = state.spaces.first().map(|space| {
                space.name.clone().unwrap_or_else(|| {
                    std::path::Path::new(&space.path)
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| space.path.clone())
                })
            });
            (status, folder)
        };
        let agents = self.harnesses.as_ref().map(|result| {
            result.as_ref().map_err(Clone::clone).map(|list| {
                crate::pickers::visible_harnesses(list)
                    .iter()
                    .map(|d| LocalAgent {
                        harness: d.id,
                        name: d.name.clone(),
                        installed: d.installed,
                        enabled: descriptor_enabled(d),
                        signed_in: d.signed_in,
                    })
                    .collect()
            })
        });
        view.update(cx, |view, cx| {
            view.set_account(&status, cx);
            view.set_local_agents(agents, cx);
            view.set_folder(folder, cx);
            view.set_t3_threads(self.t3_threads.clone(), cx);
            // A build without cloud features has no account to sign in to.
            if !zuse_viewport::cloud_gate::enabled() && view.step() == Step::SignIn {
                view.start_locally(cx);
            }
        });
    }

    fn on_event(&mut self, event: &Event, cx: &mut Context<Self>) {
        match event {
            Event::SignIn => self.sign_in(cx),
            Event::SignOut => self.sign_out(cx),
            Event::SetLocalAgent { harness, enabled } => self.set_harness(*harness, *enabled, cx),
            Event::AddFolder => cx.emit(Request::AddFolder),
            Event::ImportT3 => cx.emit(Request::ImportT3),
            Event::ConnectLinear => cx.emit(Request::ConnectLinear),
            Event::ConnectDiscord => cx.emit(Request::ConnectDiscord),
            Event::Finished { pair_phone } => self.complete(*pair_phone, cx),
        }
    }

    fn record_step(&mut self, cx: &mut Context<Self>) {
        use zuse_analytics::desktop::OnboardingStep;
        let Some(view) = &self.view else {
            return;
        };
        let (step, finished) = {
            let view = view.read(cx);
            (view.step(), view.finished())
        };
        if finished || !self.visible || self.recorded == Some(step) {
            return;
        }
        self.recorded = Some(step);
        let step = match step {
            Step::SignIn => OnboardingStep::SignIn,
            // Inviting the team is part of setting up the workspace; the
            // analytics catalog has no step of its own for it.
            Step::Workspace | Step::Invite => OnboardingStep::Workspace,
            Step::LocalAgents => OnboardingStep::Agents,
            Step::Repositories => OnboardingStep::Repositories,
            Step::CloudAgents => OnboardingStep::CloudAgents,
            Step::LinkGithub => OnboardingStep::LinkGithub,
            Step::Anywhere => OnboardingStep::Anywhere,
            Step::Plan => OnboardingStep::Plan,
            Step::BaseComputer => OnboardingStep::BaseComputer,
            Step::FirstTask => OnboardingStep::FirstTask,
        };
        self.state.update(cx, |state, cx| {
            state.desktop_onboarding(Some(step), cx);
        });
    }

    fn complete(&mut self, pair_phone: bool, cx: &mut Context<Self>) {
        use zuse_analytics::desktop::{Event, OnboardingOutcome};
        if !self.visible {
            return;
        }
        self.state.update(cx, |state, cx| {
            state.desktop_onboarding(None, cx);
            state.record_desktop_events(
                vec![Event::OnboardingFinished {
                    outcome: OnboardingOutcome::Completed,
                }],
                cx,
            );
        });
        self.visible = false;
        self.recorded = None;
        self.finish_silently(cx);
        cx.emit(Request::Finished { pair_phone });
        cx.notify();
    }

    fn finish_silently(&mut self, cx: &mut Context<Self>) {
        if let Some(workspace) = self.workspace.clone() {
            settings::update(settings::SavePolicy::Immediate, cx, |s| {
                s.onboarding_completed_workspaces.insert(workspace);
            });
        }
        self.desktop
            .update(cx, |desktop, cx| desktop.set_embedded(false, cx));
    }

    fn engine(&self, cx: &App) -> Option<EngineHandle> {
        crate::computers::serving_engine(self.state.read(cx), cx)
    }

    fn sign_in(&mut self, cx: &mut Context<Self>) {
        if self.sign_in_task.is_some() {
            return;
        }
        let Some(engine) = crate::computers::local_engine(cx) else {
            return;
        };
        let job = gpui_tokio::Tokio::spawn(cx, async move { engine.start_account_sign_in().await });
        self.sign_in_task = Some(cx.spawn(async move |this, cx| {
            let result = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                this.sign_in_task = None;
                match result {
                    Ok(Some(url)) => cx.open_url(&url),
                    Ok(None) => {}
                    // The account status reports a failed sign-in to the view.
                    Err(error) => tracing::warn!("onboarding sign-in failed: {error}"),
                }
            });
        }));
    }

    /// Signs the account out; the account status then returns the flow to
    /// sign-in.
    fn sign_out(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = crate::computers::local_engine(cx) else {
            return;
        };
        let job = gpui_tokio::Tokio::spawn(cx, async move {
            engine
                .client()
                .call_scoped(methods::CLOUD_ACCOUNT_SIGN_OUT, json!({}))
                .await
                .map_err(|e| e.to_string())
        });
        cx.spawn(async move |_, _| {
            if let Err(error) = job.await.unwrap_or_else(|e| Err(e.to_string())) {
                tracing::warn!("onboarding sign-out failed: {error}");
            }
        })
        .detach();
    }

    fn load_harnesses(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.engine(cx) else {
            return;
        };
        self.harnesses_loading = true;
        self.look_for_t3(cx);
        let job = gpui_tokio::Tokio::spawn(cx, async move {
            call_in_open_workspace(&engine, methods::LIST_HARNESSES, json!({})).await
        });
        self.harness_task = Some(cx.spawn(async move |this, cx| {
            let result = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                this.harnesses_loading = false;
                this.harnesses = Some(result.and_then(|v| {
                    serde_json::from_value::<Vec<HarnessDescriptor>>(v).map_err(|e| e.to_string())
                }));
                this.sync_view(cx);
            });
        }));
    }

    /// The import is offered only where there is something to bring over.
    pub(crate) fn look_for_t3(&mut self, cx: &mut Context<Self>) {
        if !self.visible {
            return;
        }
        let Some(device) = self.state.read(cx).local_device_id.clone() else {
            return;
        };
        let computer = crate::t3_import::Computer {
            device,
            name: String::new(),
            state: self.state.clone(),
        };
        let status = crate::t3_import::ask(&computer, zuse_protocol::t3_import::STATUS, cx);
        self.t3_task = Some(cx.spawn(async move |this, cx| {
            let status = status.await.ok().filter(|status| status.threads > 0);
            let _ = this.update(cx, |this, cx| {
                this.t3_threads = status.map(|status| T3Threads {
                    summary: crate::t3_import::found(&status),
                    imported: status.remaining == 0,
                });
                this.sync_view(cx);
            });
        }));
    }

    fn set_harness(&mut self, harness: HarnessId, enabled: bool, cx: &mut Context<Self>) {
        let Some(engine) = self.engine(cx) else {
            return;
        };
        if let Some(Ok(list)) = self.harnesses.as_mut()
            && let Some(row) = list.iter_mut().find(|d| d.id == harness)
        {
            row.enabled = Some(enabled);
        }
        self.sync_view(cx);
        // Replacing the task below drops any list read still in flight.
        self.harnesses_loading = false;
        let job = gpui_tokio::Tokio::spawn(cx, async move {
            call_in_open_workspace(
                &engine,
                methods::SET_HARNESS_ENABLED,
                json!({"harness":harness,"enabled":enabled}),
            )
            .await
        });
        self.harness_task = Some(cx.spawn(async move |this, cx| {
            let result = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                match result.and_then(|v| {
                    serde_json::from_value::<Vec<HarnessDescriptor>>(v).map_err(|e| e.to_string())
                }) {
                    Ok(list) => {
                        this.harnesses = Some(Ok(list));
                        this.sync_view(cx);
                    }
                    // The switch moved optimistically; reload the engine's
                    // real state instead of leaving it wrong.
                    Err(error) => {
                        tracing::warn!("onboarding agent switch failed: {error}");
                        this.load_harnesses(cx);
                    }
                }
                crate::pickers::bump_harness_catalog(cx);
            });
        }));
    }
}

impl Render for FirstRun {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.visible {
            return div().into_any_element();
        }
        let theme = Theme::of(cx).clone();
        zuse_viewport::palette::set_light(theme.appearance.is_light());
        let view = self.ensure_view(window, cx);
        // The first task is a dialog over the app; every other step covers it.
        let covers = view.read(cx).step() != Step::FirstTask;
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .when(covers, |v| v.bg(theme.bg))
            .child(view)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::FirstRun;
    use crate::{desktop_import, settings, state::AppState, theme::Theme};
    use ::core::prelude::v1::test;
    use gpui::{AppContext, TestAppContext};
    use serde_json::json;

    #[gpui::test]
    fn the_tour_after_onboarding_shows_once_per_computer(cx: &mut TestAppContext) {
        use crate::tour::{self, Anchor, Tour};
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            settings::init(Default::default(), dir.path(), cx);
            assert!(tour::starts_after_onboarding(
                settings::current(cx).tour_completed
            ));
            // Finishing or skipping the tour records it for this computer.
            settings::update(settings::SavePolicy::Immediate, cx, |s| {
                s.tour_completed = true
            });
            assert!(!tour::starts_after_onboarding(
                settings::current(cx).tour_completed
            ));
        });
        let saved = settings::UiSettings::load(dir.path());
        assert!(saved.tour_completed);
        let json = serde_json::to_value(&saved).unwrap();
        assert_eq!(json["tourCompleted"], true);
        // The cloud path starts at the setup chat it just opened.
        let cloud = Tour::new(true);
        assert_eq!(cloud.current().anchor, Anchor::SetupChat);
        assert_eq!(cloud.len(), 6);
        let mut local = Tour::new(false);
        assert_eq!(local.current().anchor, Anchor::Sidebar);
        assert_eq!(local.len(), 5);
        local.back();
        assert_eq!(local.index(), 0);
        let mut done = false;
        for _ in 0..local.len() {
            done = local.next();
        }
        assert!(done && local.last());
        assert_eq!(local.current().anchor, Anchor::Settings);
    }

    #[gpui::test]
    fn completed_setup_is_not_reopened_on_first_run(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::default());
            for key in ["onboardingCompleted", "workspaceOnboardingCompleted"] {
                let saved = serde_json::from_value(json!({key: true})).unwrap();
                settings::init(saved, dir.path(), cx);
                let state = cx.new(|_| {
                    let mut state = AppState::new();
                    state.apply_cloud_account(json!({"user":{"id":"alice"},"orgId":"old"}));
                    state
                });
                let desktop = cx.new(|cx| desktop_import::Onboarding::new(state.clone(), cx));
                let first_run = cx.new(|cx| FirstRun::new(state, desktop, cx));
                assert!(first_run.read(cx).decided, "{key}");
                assert!(!first_run.read(cx).visible(), "{key}");
                first_run.update(cx, |this, cx| this.decide(cx));
                assert!(!first_run.read(cx).visible(), "{key}");
            }
        });
    }
    #[gpui::test]
    fn workspace_onboarding_follows_startup_join_switch_and_completion(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::default());
            settings::init(Default::default(), dir.path(), cx);
            let state = cx.new(|_| {
                let mut state = AppState::new();
                state.apply_cloud_account(json!({"user":{"id":"alice"},"orgId":"one"}));
                state
            });
            let desktop = cx.new(|cx| desktop_import::Onboarding::new(state.clone(), cx));
            let first = cx.new(|cx| FirstRun::new(state.clone(), desktop, cx));
            assert!(first.read(cx).visible());
            first.update(cx, |first, cx| first.complete(false, cx));
            assert!(!first.read(cx).visible());
            for org in [Some("two"), Some("one"), None, Some("two")] {
                state.update(cx, |state, cx| {
                    state.apply_cloud_account(json!({"user":{"id":"alice"},"orgId":org}));
                    cx.notify();
                });
                first.update(cx, |first, cx| first.decide(cx));
                assert_eq!(first.read(cx).visible(), org != Some("one"));
            }
            first.update(cx, |first, cx| first.complete(false, cx));
            assert!(
                settings::current(cx)
                    .onboarding_completed_workspaces
                    .contains("workspace:two")
            );
            // Recreating the controller models a restart in the completed workspace.
            let desktop = cx.new(|cx| desktop_import::Onboarding::new(state.clone(), cx));
            let restarted = cx.new(|cx| FirstRun::new(state.clone(), desktop, cx));
            assert!(!restarted.read(cx).visible());
            // A reconnect keeps the account, so it never reopens onboarding.
            state.update(cx, |state, cx| state.start_cloud_watches(cx));
            restarted.update(cx, |first, cx| first.decide(cx));
            assert!(!restarted.read(cx).visible());
        });
    }
}

/// Onboarding can open while the engine is still switching to the selected
/// workspace, so a request stamped with the workspace seen a moment ago is
/// refused. Pick up the open workspace and ask once more.
async fn call_in_open_workspace(
    engine: &EngineHandle,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value, String> {
    ask_in_open_workspace(engine, method, params)
        .await
        .map_err(|e| e.to_string())
}
pub(crate) async fn ask_in_open_workspace(
    engine: &EngineHandle,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value, zuse_rpc::RpcError> {
    let client = engine.client();
    match client.call_scoped(method, params.clone()).await {
        Err(error) if is_workspace_changed(&error.to_string()) => {
            client.refresh_workspace_profile().await?;
            client.call_scoped(method, params).await
        }
        result => result,
    }
}

/// The engine's answer to a request stamped with a workspace that is no
/// longer open.
fn is_workspace_changed(error: &str) -> bool {
    error.contains("Workspace changed")
}

#[cfg(test)]
mod workspace_changed_tests {
    #[::core::prelude::v1::test]
    fn recognises_the_engines_stale_workspace_answer() {
        assert!(super::is_workspace_changed(
            "Workspace changed. Reopen this workspace before continuing."
        ));
        assert!(!super::is_workspace_changed("Choose a workspace."));
    }
}
