//! The shell's side of onboarding: lends it the workspace card and cloud
//! panels, and does what it asks (add a folder, connect Linear, open the
//! first chat, Remote access after it closes).
use super::*;
use crate::onboarding::Request;

impl Shell {
    pub(super) fn attach_onboarding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let team = self.workspace_card.clone();
        let panels = zuse_viewport::cloud_gate::enabled().then(|| {
            let page = self.ensure_cloud_page(window, cx);
            page.update(cx, |page, cx| page.onboarding_panels(cx))
        });
        self.onboarding.update(cx, |onboarding, cx| {
            onboarding.attach(team, panels, window, cx)
        });
    }

    pub(super) fn on_onboarding_request(&mut self, request: &Request, cx: &mut Context<Self>) {
        match request {
            Request::AddFolder => self.add_folder_from_onboarding(cx),
            Request::ConnectLinear => {
                let plugins = settings::plugins::PluginsCard::shared(self.state.clone(), cx);
                plugins.update(cx, |plugins, cx| {
                    plugins.connect_from_chat("linear", cx);
                });
            }
            Request::StartSetupChat(start) => {
                if self.open_setup_chat(start, cx) {
                    self.tour_setup_chat = true;
                }
            }
            Request::StartChat(start) => {
                self.start_first_cloud_chat(start, cx);
                if let Some(prompt) = start.prompt.clone() {
                    self.chat(cx)
                        .composer()
                        .clone()
                        .update(cx, |composer, cx| composer.seed_draft(prompt, cx));
                }
            }
            Request::Finished { pair_phone } => {
                self.pull_settings(cx);
                // Repositories picked during onboarding: list them now rather
                // than waiting for the next cloud event.
                // Only with a cloud feed to clear the reload; otherwise it
                // would stay loading and hold back the checklist.
                if zuse_viewport::cloud_gate::enabled()
                    && self.state.read(cx).cloud_sidebar_identity().is_some()
                {
                    self.state
                        .update(cx, |state, cx| state.retry_cloud_sidebar(cx));
                }
                self.enroll_setup_checklist(cx);
                let pickers = self.chat(cx).composer().read(cx).pickers().clone();
                pickers.update(cx, |pickers, cx| {
                    pickers.reload_defaults();
                    cx.notify();
                });
                if *pair_phone {
                    self.open_settings(SettingsSection::Devices, cx);
                } else if crate::tour::starts_after_onboarding(self.settings.tour_completed) {
                    self.start_tour(self.tour_setup_chat, cx);
                }
                cx.notify();
            }
        }
    }

    /// Starts the guided tour (after onboarding, or replayed from Settings
    /// or the command palette).
    pub(crate) fn start_tour(&mut self, setup_chat: bool, cx: &mut Context<Self>) {
        if self.route != Route::Chat {
            self.route = Route::Chat;
        }
        self.tour = Some(crate::tour::Tour::new(setup_chat));
        cx.notify();
    }

    pub(super) fn tour_action(&mut self, action: crate::tour::TourAction, cx: &mut Context<Self>) {
        use crate::tour::TourAction;
        let Some(tour) = self.tour.as_mut() else {
            return;
        };
        let done = match action {
            TourAction::Next => tour.next(),
            TourAction::Back => {
                tour.back();
                false
            }
            TourAction::Skip => true,
        };
        if done {
            self.tour = None;
            self.tour_setup_chat = false;
            crate::tour::ended();
            settings::update(settings::SavePolicy::Immediate, cx, |s| {
                s.tour_completed = true;
            });
        }
        cx.notify();
    }

    /// Opens the setup chat onboarding opens after paying, on a scripted
    /// repository with its base computer building. For review fixtures.
    #[doc(hidden)]
    pub fn fixture_setup_chat(&mut self, cx: &mut Context<Self>) {
        use zuse_viewport::cloud_repositories::{
            BaseBuild, BaseComputer, FirstChatRepository, StartSetupChat, setup_chat_prompt,
        };
        let names = ["opcodehq/zuse", "opcodehq/web", "opcodehq/zkit"];
        self.fixture_base_computer = Some(BaseComputer {
            build: BaseBuild::Building {
                phase: "Adding repositories",
                fraction: 0.5,
            },
            repositories: names.iter().map(|n| (*n).to_owned()).collect(),
            can_edit: true,
        });
        let start = StartSetupChat {
            repository: FirstChatRepository {
                project_id: "fixture-project".into(),
                repository_identity: "github.com/opcodehq/zuse".into(),
                repository_url: "https://github.com/opcodehq/zuse".into(),
                display_name: "opcodehq/zuse".into(),
                default_branch: "main".into(),
            },
            prompt: Some(setup_chat_prompt(
                &names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>(),
            )),
        };
        self.state.update(cx, |state, _| {
            if state.cloud_account.is_none() {
                state.cloud_account = Some(serde_json::json!({
                    "user": {"id": "fixture-user", "email": "alex@example.test"},
                    "orgId": null
                }));
            }
        });
        // This account finished onboarding already.
        if let Some(workspace) = self.state.read(cx).workspace_identity() {
            settings::update(settings::SavePolicy::Immediate, cx, |s| {
                s.onboarding_completed_workspaces.insert(workspace);
            });
        }
        self.on_onboarding_request(&Request::StartSetupChat(start), cx);
    }

    /// Shows tour step `index` for review fixtures.
    #[doc(hidden)]
    pub fn fixture_tour(&mut self, setup_chat: bool, index: usize, cx: &mut Context<Self>) {
        self.tour = Some(crate::tour::Tour::new(setup_chat).at(index));
        cx.notify();
    }
}
