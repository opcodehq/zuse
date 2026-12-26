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
            Request::ImportT3 => self.open_t3_import(cx),
            Request::ConnectLinear => {
                let plugins = settings::plugins::PluginsCard::shared(self.state.clone(), cx);
                plugins.update(cx, |plugins, cx| {
                    plugins.connect_from_chat("linear", cx);
                });
            }
            Request::ConnectDiscord => {
                let Some(engine) = crate::computers::local_engine(cx) else {
                    return;
                };
                let job = gpui_tokio::Tokio::spawn(cx, async move {
                    engine
                        .client()
                        .call_scoped(
                            zuse_rpc::methods::DISCORD_CONNECT,
                            serde_json::json!({ "install": true }),
                        )
                        .await
                });
                cx.spawn(async move |_, cx| {
                    if let Ok(Ok(value)) = job.await
                        && let Some(url) = value["data"]["url"].as_str()
                    {
                        let url = url.to_owned();
                        let _ = cx.update(|cx| cx.open_url(&url));
                    }
                })
                .detach();
            }
            Request::StartSetupChat(start) => {
                if self.open_setup_chat(start, cx) {
                    self.tour_setup_chat = true;
                }
            }
            Request::StartChat(start) => {
                self.start_first_cloud_chat(start, cx);
                // When onboarding finished without adding a project, open the
                // composer in no-project mode so the chosen starter prompt is
                // visible and ready to send instead of hidden behind the
                // empty-workspace screen.
                let needs_no_project = {
                    let state = self.state.read(cx);
                    start_chat_needs_no_project(
                        state.cloud_project.is_some(),
                        !state.spaces.is_empty(),
                        state.has_cloud_sidebar_projects(cx),
                    )
                };
                if needs_no_project {
                    self.state
                        .update(cx, |state, cx| state.select_space(None, cx));
                }
                if let Some(prompt) = start.prompt.clone() {
                    self.chat(cx)
                        .composer()
                        .clone()
                        .update(cx, |composer, cx| composer.suggest_prompt(&prompt, cx));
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
            if state.cloud_account().is_none() {
                state.apply_cloud_account(serde_json::json!({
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

/// One-click starter prompts for a user's first local chat in a project.
pub(super) const FIRST_LOCAL_PROJECT_PROMPTS: [&str; 3] = [
    "Explain this codebase",
    "Find and fix a failing test",
    "Suggest a small first improvement",
];

/// One-click starter prompts for a user's first chat without a project.
pub(super) const FIRST_GENERAL_PROMPTS: [&str; 3] = [
    "Brainstorm an idea",
    "Write a quick script",
    "Debug an error",
];

/// What extra guidance the local new-chat landing state should show to help a
/// newly onboarded user send their first message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FirstChatGuidance {
    /// No runnable local agent is installed or enabled yet.
    SetupAgent,
    /// First chat in a project: offer codebase starter prompts.
    ProjectPrompts,
    /// First chat without a project: offer general starter prompts.
    GeneralPrompts,
}

pub(super) fn first_chat_guidance(
    has_cloud_project: bool,
    has_chats: bool,
    has_project: bool,
    no_agents: bool,
) -> Option<FirstChatGuidance> {
    if has_cloud_project {
        return None;
    }
    if no_agents {
        return Some(FirstChatGuidance::SetupAgent);
    }
    if has_chats {
        return None;
    }
    Some(if has_project {
        FirstChatGuidance::ProjectPrompts
    } else {
        FirstChatGuidance::GeneralPrompts
    })
}

/// Whether onboarding's `StartChat` needs to enter no-project mode so the
/// composer is visible for a user who skipped adding a project.
pub(super) fn start_chat_needs_no_project(
    has_cloud_project: bool,
    has_local_spaces: bool,
    has_cloud_projects: bool,
) -> bool {
    !has_cloud_project && !has_local_spaces && !has_cloud_projects
}

fn starter_prompt_chip(
    id: impl Into<gpui::ElementId>,
    prompt: &'static str,
    theme: &Theme,
    ink_strong: gpui::Hsla,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(prompt)
        .tab_index(0)
        .h(px(28.))
        .px(px(12.))
        .flex()
        .items_center()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.border)
        .cursor_pointer()
        .text_size(crate::typography::text_xs())
        .text_color(ink_strong)
        .hover(|v| v.bg(theme.element_hover))
        .child(prompt)
}

fn secondary_action_button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    theme: &Theme,
    ink_strong: gpui::Hsla,
) -> gpui::Stateful<gpui::Div> {
    let label = label.into();
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(label.clone())
        .tab_index(0)
        .px(px(12.))
        .py(px(5.))
        .rounded(px(popover::ACTION_RADIUS))
        .border_1()
        .border_color(theme.border)
        .cursor_pointer()
        .text_size(crate::typography::text_sm())
        .text_color(ink_strong)
        .hover(|v| v.bg(theme.element_hover))
        .child(label)
}

impl ChatSurface {
    /// Empty-workspace landing state when no project has been added yet:
    /// guide the user to set up an agent (if none is available), add a
    /// project, or jump straight into a first chat with one-click prompts.
    pub(super) fn render_no_spaces_canvas(
        &self,
        theme: &Theme,
        no_agents: bool,
        ink_strong: gpui::Hsla,
        ink_muted: gpui::Hsla,
        ink_hover: gpui::Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let heading = if no_agents {
            "Set up an agent to get started"
        } else {
            "Where should agents work?"
        };
        let subtitle = if no_agents {
            "Install or enable a local coding agent, then add a project or start a chat right away."
        } else {
            "Add a project folder to work on a codebase, or start a chat right away."
        };
        let actions = if no_agents {
            div()
                .mt(px(20.0))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    popover::btn_primary(theme, "Set up local agents")
                        .id("onboarding-setup-agents")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_settings(SettingsSection::Harnesses, cx);
                        })),
                )
                .child(
                    secondary_action_button(
                        "onboarding-add-space",
                        "Add a project",
                        theme,
                        ink_strong,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.open_add_space(cx))),
                )
        } else {
            div()
                .mt(px(20.0))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    popover::btn_primary(theme, "Add a project")
                        .id("onboarding-add-space")
                        .on_click(cx.listener(|this, _, _, cx| this.open_add_space(cx))),
                )
                .child(
                    secondary_action_button(
                        "onboarding-without-project",
                        tr(cx, msg::chat::start_without_project),
                        theme,
                        ink_strong,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.source()
                            .update(cx, |state, cx| state.select_space(None, cx));
                        this.focus_composer(cx);
                    })),
                )
        };
        let starter_prompts = (!no_agents).then(|| {
            let mut chips = div()
                .mt(px(8.))
                .flex()
                .flex_wrap()
                .justify_center()
                .gap(px(6.));
            for (i, prompt) in FIRST_GENERAL_PROMPTS.iter().enumerate() {
                chips = chips.child(
                    starter_prompt_chip(
                        ("onboarding-starter-prompt", i),
                        prompt,
                        theme,
                        ink_strong,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.source()
                            .update(cx, |state, cx| state.select_space(None, cx));
                        this.chat
                            .composer()
                            .update(cx, |composer, cx| composer.suggest_prompt(prompt, cx));
                    })),
                );
            }
            div()
                .mt(px(20.))
                .flex()
                .flex_col()
                .items_center()
                .child(
                    div()
                        .text_size(crate::typography::text_xs())
                        .text_color(ink_muted)
                        .child("Or try a prompt"),
                )
                .child(chips)
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .child(motion::fade_in(
                "no-spaces-canvas",
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        icon(icons::ZUSE_LOGO)
                            .w(px(41.9))
                            .h(px(48.0))
                            .text_color(theme.text.opacity(0.09)),
                    )
                    .child(
                        div()
                            .mt(px(24.0))
                            .text_size(crate::typography::text_lg())
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(ink_strong)
                            .child(SharedString::from(heading)),
                    )
                    .child(
                        div()
                            .mt(px(6.0))
                            .max_w(px(380.))
                            .text_center()
                            .text_size(crate::typography::text_sm())
                            .text_color(ink_muted)
                            .child(SharedString::from(subtitle)),
                    )
                    .child(actions)
                    .when(no_agents, |view| {
                        view.child(
                            div()
                                .id("onboarding-without-project")
                                .mt(px(12.))
                                .cursor_pointer()
                                .text_size(crate::typography::text_sm())
                                .text_color(ink_muted)
                                .hover(move |view| view.text_color(ink_hover))
                                .child(tr(cx, msg::chat::start_without_project))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.source()
                                        .update(cx, |state, cx| state.select_space(None, cx));
                                    this.focus_composer(cx);
                                })),
                        )
                    })
                    .children(starter_prompts),
            ))
            .into_any_element()
    }

    /// Guidance on the local new-chat landing canvas: either a one-click path
    /// to Local agents settings when no agent is ready, or starter prompt
    /// chips for a user who has not sent their first message yet.
    pub(super) fn first_local_chat_guide(
        &self,
        theme: &Theme,
        has_project: bool,
        no_agents: bool,
        ink_strong: gpui::Hsla,
        ink_muted: gpui::Hsla,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = self.source().read(cx);
        let has_chats = !state.chats.is_empty() || state.has_cloud_sidebar_workspaces(cx);
        let guidance = first_chat_guidance(
            state.cloud_project.is_some(),
            has_chats,
            has_project,
            no_agents,
        )?;
        match guidance {
            FirstChatGuidance::SetupAgent => Some(
                div()
                    .id("first-local-agent-setup")
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .max_w(px(400.))
                            .text_center()
                            .text_size(crate::typography::text_sm())
                            .text_color(ink_muted)
                            .child("No local agent is ready yet. Install or enable one to send your first message."),
                    )
                    .child(
                        popover::btn_primary(theme, "Set up local agents")
                            .id("landing-setup-agents")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_settings(SettingsSection::Harnesses, cx);
                            })),
                    )
                    .into_any_element(),
            ),
            FirstChatGuidance::ProjectPrompts | FirstChatGuidance::GeneralPrompts => {
                let prompts = match guidance {
                    FirstChatGuidance::ProjectPrompts => &FIRST_LOCAL_PROJECT_PROMPTS,
                    FirstChatGuidance::GeneralPrompts => &FIRST_GENERAL_PROMPTS,
                    FirstChatGuidance::SetupAgent => unreachable!(),
                };
                let mut row = div()
                    .id("first-local-chat-guide")
                    .mt(px(4.))
                    .flex()
                    .flex_wrap()
                    .justify_center()
                    .gap(px(6.));
                for (i, prompt) in prompts.iter().enumerate() {
                    row = row.child(
                        starter_prompt_chip(("first-local-chat-prompt", i), prompt, theme, ink_strong)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.chat.composer().update(cx, |composer, cx| {
                                    composer.suggest_prompt(prompt, cx);
                                });
                            })),
                    );
                }
                Some(row.into_any_element())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_chat_guidance_skips_cloud_projects() {
        assert_eq!(first_chat_guidance(true, false, true, false), None);
        assert_eq!(first_chat_guidance(true, false, false, true), None);
    }

    #[test]
    fn first_chat_guidance_prioritizes_missing_agent_setup() {
        assert_eq!(
            first_chat_guidance(false, false, false, true),
            Some(FirstChatGuidance::SetupAgent)
        );
        assert_eq!(
            first_chat_guidance(false, true, true, true),
            Some(FirstChatGuidance::SetupAgent)
        );
    }

    #[test]
    fn first_chat_guidance_offers_starter_prompts_only_before_first_chat() {
        assert_eq!(
            first_chat_guidance(false, false, true, false),
            Some(FirstChatGuidance::ProjectPrompts)
        );
        assert_eq!(
            first_chat_guidance(false, false, false, false),
            Some(FirstChatGuidance::GeneralPrompts)
        );
        assert_eq!(first_chat_guidance(false, true, true, false), None);
        assert_eq!(first_chat_guidance(false, true, false, false), None);
    }

    #[test]
    fn start_chat_enters_no_project_only_when_workspace_has_no_projects() {
        assert!(start_chat_needs_no_project(false, false, false));
        assert!(!start_chat_needs_no_project(true, false, false));
        assert!(!start_chat_needs_no_project(false, true, false));
        assert!(!start_chat_needs_no_project(false, false, true));
    }
}
