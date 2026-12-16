//! Settings → Cloud computer and Plan & usage. The Cloud page entity also
//! backs the Cloud view in Usage, alongside the shared token dashboard.
use super::*;
use settings::cloud_billing::{CloudBillingPage, CloudView, Navigate};

impl Shell {
    pub(super) fn ensure_cloud_page(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<CloudBillingPage> {
        if let Some(page) = self.cloud_billing_page.clone() {
            self.sync_cloud_page_identity(&page, cx);
            return page;
        }
        let state = self.state.clone();
        let page = cx.new(|cx| CloudBillingPage::new(state, window, cx));
        self.cloud_page_sub = Some(cx.subscribe(
            &page,
            |this, _, event: &Navigate, cx| match event {
                Navigate::Cloud(view) => {
                    if *view == CloudView::Compute {
                        this.usage_settings_tokens = false;
                    }
                    this.open_settings(SettingsSection::from_cloud_view(*view), cx)
                }
                Navigate::StartSetupChat(start) => {
                    this.open_setup_chat(start, cx);
                }
            },
        ));
        self.cloud_billing_page = Some(page.clone());
        self.sync_cloud_page_identity(&page, cx);
        page
    }

    /// Links this person's own GitHub: Settings → GitHub & repositories,
    /// with the same GitHub sign-in its Connect GitHub button starts.
    pub(super) fn link_github(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = self.ensure_cloud_page(window, cx);
        self.open_settings(SettingsSection::CloudRepositories, cx);
        let panel = page.read(cx).repository_panel().clone();
        panel.update(cx, |panel, cx| panel.link_github(cx));
    }

    fn usage_view_switch(
        &self,
        title: SharedString,
        tokens: SharedString,
        cloud: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut tabs = div()
            .id("usage-view-switch")
            .role(gpui::Role::TabList)
            .aria_label(title)
            .flex()
            .items_center()
            .gap(px(4.));
        for (is_tokens, label, glyph, selector) in [
            (
                false,
                SharedString::from("Cloud"),
                icons::CLOUD,
                "usage-view-cloud",
            ),
            (true, tokens, icons::TAG, "usage-view-tokens"),
        ] {
            let active = is_tokens != cloud;
            let color = if active {
                super::tabs::active_tab_text_color(theme)
            } else {
                theme.text_muted
            };
            let tab = crate::surface_chrome::workspace_tab(selector, active, theme)
                .debug_selector(move || selector.into())
                .role(gpui::Role::Tab)
                .aria_label(label.clone())
                .aria_selected(active)
                .tab_index(0)
                .focus_visible(|style| style.border_1().border_color(theme.accent))
                .cursor_pointer()
                .h(px(28.))
                .px(px(9.))
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(crate::typography::text_md())
                .text_color(color)
                .when(active, |tab| tab.font_weight(gpui::FontWeight::MEDIUM))
                .child(icon(glyph).size(px(14.)).text_color(color))
                .child(label)
                .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        this.usage_settings_tokens = is_tokens;
                        cx.notify();
                        cx.stop_propagation();
                    }
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.usage_settings_tokens = is_tokens;
                    cx.notify();
                }));
            tabs = tabs.child(tab);
        }
        tabs.into_any_element()
    }

    pub(super) fn usage_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::of(cx).for_settings_surface();
        zuse_viewport::palette::set_light(theme.appearance.is_light());
        let subscribed = self.state.read(cx).cloud_access().subscribed();
        let cloud = subscribed && !self.usage_settings_tokens;
        let title = tr(cx, msg::usage::usage_dashboard_usage);
        let tokens = tr(cx, msg::usage::usage_dashboard_tokens);
        let toggle = subscribed.then(|| {
            self.usage_view_switch(
                SharedString::from(title.as_str()),
                SharedString::from(tokens),
                cloud,
                &theme,
                cx,
            )
        });
        let description = if cloud {
            "Machine minutes your cloud computers used this cycle."
        } else {
            "Model tokens, estimated costs, and provider plan limits."
        };
        let header = settings::widgets::settings_page_column(window)
            .flex_none()
            .pb_0()
            .child(
                settings::widgets::section_title_with_action(
                    &theme,
                    &title,
                    None,
                    description,
                    toggle,
                )
                .items_start(),
            );
        let content = if cloud {
            self.hide_usage_dashboard(cx);
            let page = self.ensure_cloud_page(window, cx);
            page.update(cx, |page, cx| page.set_view(CloudView::Compute, cx));
            page.into_any_element()
        } else {
            settings::widgets::settings_page_column(window)
                .h_full()
                .pt_0()
                .pb_0()
                .child(self.usage_view(window, cx))
                .into_any_element()
        };
        div()
            .id("usage-settings")
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(div().flex_1().min_h_0().child(content))
            .into_any_element()
    }

    /// The end of onboarding: a new chat on Cloud with the repository picked
    /// in the last step, the composer focused and a short guide above it.
    /// Without a pick, the first cloud repository that can start one; with
    /// none at all, the plain new-chat canvas.
    pub(super) fn start_first_cloud_chat(
        &mut self,
        start: &zuse_viewport::cloud_repositories::StartChat,
        cx: &mut Context<Self>,
    ) {
        let project = first_chat_project(self.state.read(cx), start.repository.as_ref(), cx);
        match project {
            Some(project) => {
                self.cloud_first_chat = Some(FirstCloudChat {
                    project_id: project["projectId"].as_str().unwrap_or_default().to_owned(),
                    image: start.image,
                });
                // The same repository's checkout here, if any, stays the
                // Local alternative.
                let local_space = {
                    let state = self.state.read(cx);
                    let identity = project["repositoryIdentity"].as_str().unwrap_or_default();
                    state
                        .spaces
                        .iter()
                        .find(|space| {
                            space.remote_repository.as_deref().is_some_and(|remote| {
                                crate::cloud_destination::normalize(remote)
                                    == crate::cloud_destination::normalize(identity)
                            })
                        })
                        .map(|space| space.id.clone())
                };
                self.start_cloud_canvas(project, local_space, cx);
            }
            None => self.open_new_session(None, cx),
        }
    }

    /// "Configure with an agent": a new cloud chat on `start`'s repository
    /// marked as a setup chat, so its computer and agent configure the
    /// account's machine image (see `zuse_protocol::machine_setup`).
    /// Returns whether the setup canvas opened.
    pub(super) fn start_machine_setup_chat(
        &mut self,
        start: &zuse_viewport::cloud_repositories::StartSetupChat,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(mut project) =
            first_chat_project(self.state.read(cx), Some(&start.repository), cx)
        else {
            return false;
        };
        project[SETUP_PROJECT_FLAG] = serde_json::json!(true);
        self.cloud_first_chat = None;
        self.start_cloud_canvas(project, None, cx)
    }

    /// Opens the setup chat with its first message drafted, as onboarding
    /// does. Settings' repository rows and the sidebar checklist use it.
    /// The draft is seeded only into a canvas that opened: a refused
    /// navigation leaves the composer in front, and its unsent text, alone.
    pub(super) fn open_setup_chat(
        &mut self,
        start: &zuse_viewport::cloud_repositories::StartSetupChat,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.start_machine_setup_chat(start, cx) {
            return false;
        }
        if let Some(prompt) = start.prompt.clone() {
            self.chat(cx)
                .composer()
                .clone()
                .update(cx, |composer, cx| composer.seed_draft(prompt, cx));
        }
        true
    }
}

impl ChatSurface {
    /// The empty first cloud chat's guide: what happens when you send, a
    /// line about the image while it builds, and prompts to start from.
    /// Shown for the chat onboarding opened, and for any new chat on Cloud
    /// before the account has run one.
    pub(super) fn first_cloud_chat_guide(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = self.local_state.read(cx);
        let project = state.cloud_project.as_ref()?;
        if project[SETUP_PROJECT_FLAG] == true {
            return Some(self.machine_setup_guide(theme, cx));
        }
        let opened = self
            .chrome
            .cloud_first_chat
            .as_ref()
            .filter(|guide| project["projectId"] == guide.project_id.as_str());
        if opened.is_none() && !state.cloud_sidebar_workspaces(cx).is_empty() {
            return None;
        }
        let building = opened.is_some_and(|guide| {
            guide.image == zuse_viewport::cloud_repositories::ImageReadiness::Building
        });
        let line = |text: &'static str| {
            div()
                .max_w(px(440.))
                .text_center()
                .text_size(crate::typography::text_sm())
                .text_color(theme.text_muted)
                .child(text)
        };
        let mut prompts = div()
            .mt(px(6.))
            .flex()
            .flex_wrap()
            .justify_center()
            .gap(px(6.));
        for (i, prompt) in FIRST_CHAT_PROMPTS.iter().enumerate() {
            prompts = prompts.child(
                div()
                    .id(("first-cloud-chat-prompt", i))
                    .role(gpui::Role::Button)
                    .aria_label(*prompt)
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
                    .text_color(theme.text)
                    .hover(|v| v.bg(theme.element_hover))
                    .child(*prompt)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.chat
                            .composer()
                            .update(cx, |composer, cx| composer.suggest_prompt(prompt, cx));
                    })),
            );
        }
        Some(
            div()
                .id("first-cloud-chat-guide")
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.))
                .child(line(
                    "A cloud computer starts from your image with this repository, and your agent signs in with your connected account.",
                ))
                .when(building, |v| {
                    v.child(line(
                        "Your image is still building, so this chat starts without it and takes a little longer.",
                    ))
                })
                .child(prompts)
                .into_any_element(),
        )
    }
}

impl Shell {
    /// Billing names the active workspace; Usage names members who spent.
    fn sync_cloud_page_identity(&self, page: &Entity<CloudBillingPage>, cx: &mut Context<Self>) {
        let (name, members, billing_restricted) = self
            .workspace_card
            .as_ref()
            .map(|card| {
                let card = card.read(cx);
                (
                    card.selected_workspace_name(),
                    card.members(),
                    card.billing_restricted(),
                )
            })
            .unwrap_or_default();
        page.update(cx, |page, cx| {
            page.set_identity(name, members, billing_restricted, cx)
        });
    }

    /// Subscribing, or a subscription ending, applies at once: the Settings
    /// menu re-renders from [`AppState::cloud_access`], and a page that is no
    /// longer offered gives way to Billing (Cloud pages) or General. Waits
    /// for a settled answer so start-up and engine restarts never bounce the
    /// user off a Cloud page.
    pub(super) fn follow_cloud_access(&mut self, cx: &mut Context<Self>) {
        let access = self.state.read(cx).cloud_access();
        if !access.settled() {
            return;
        }
        // Subscribing while Billing is open (the checkout tab returning)
        // continues straight into first-run setup on Cloud computer.
        let subscribed_now = access.subscribed() && self.cloud_seen_unsubscribed;
        self.cloud_seen_unsubscribed = access.signed_in() && !access.subscribed();
        if subscribed_now && self.route == Route::Settings(SettingsSection::Billing) {
            self.open_settings(SettingsSection::Cloud, cx);
            return;
        }
        if let Route::Settings(section) = self.route
            && !section.reachable(access)
            && !self.workspace_setup_reachable(section, access)
        {
            self.open_settings(section, cx);
        }
    }
}

/// Marks the new-chat project of a setup chat; the composer sends it as
/// the chat's purpose.
pub(crate) const SETUP_PROJECT_FLAG: &str = "machineSetup";

/// One-click starts for a setup chat.
const SETUP_CHAT_PROMPTS: [&str; 3] = [
    "Read my repositories and set up what they need",
    "Install Rust and cargo",
    "Add bun and pnpm",
];

/// What a setup chat's agent does, in order.
const SETUP_CHAT_STEPS: [&str; 3] = [
    "Reads your repositories",
    "Proposes what to install",
    "You review, then Rebuild",
];

impl ChatSurface {
    /// Above a setup chat's composer: what the base computer is, how its
    /// build is going and what this chat's agent does with it.
    fn machine_setup_guide(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        use zuse_viewport::cloud_repositories::BaseBuild;
        let base = self.chrome.base_computer.clone();
        let mut prompts = div().flex().flex_wrap().justify_center().gap(px(6.));
        for (i, prompt) in SETUP_CHAT_PROMPTS.iter().enumerate() {
            prompts = prompts.child(
                div()
                    .id(("machine-setup-prompt", i))
                    .role(gpui::Role::Button)
                    .aria_label(*prompt)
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
                    .text_color(theme.text)
                    .hover(|v| v.bg(theme.element_hover))
                    .child(*prompt)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.chat
                            .composer()
                            .update(cx, |composer, cx| composer.suggest_prompt(prompt, cx));
                    })),
            );
        }
        let mut steps = div().flex().items_center().justify_center().gap(px(8.));
        for (i, step) in SETUP_CHAT_STEPS.iter().enumerate() {
            if i > 0 {
                steps = steps.child(
                    icon(icons::ALT_ARROW_RIGHT)
                        .size(px(11.))
                        .text_color(theme.text_faint),
                );
            }
            steps = steps.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .size(px(16.))
                            .flex_none()
                            .rounded_full()
                            .border_1()
                            .border_color(theme.border)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(9.))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text_muted)
                            .child(format!("{}", i + 1)),
                    )
                    .child(
                        div()
                            .text_size(crate::typography::text_xs())
                            .text_color(theme.text)
                            .child(*step),
                    ),
            );
        }
        // How the build is going, with every repository it carries.
        let status = base.as_ref().map(|base| {
            let count = base.repositories.len();
            let carries = match count {
                0 => String::new(),
                1 => " · 1 repository".into(),
                n => format!(" · {n} repositories"),
            };
            let (dot, label, fraction) = match &base.build {
                BaseBuild::Loading => (theme.text_faint, "Checking the build…".to_owned(), None),
                BaseBuild::Starting | BaseBuild::Queued => (
                    theme.busy,
                    format!("Waiting for a build machine{carries}"),
                    Some(0.04),
                ),
                BaseBuild::Building { phase, fraction } => (
                    theme.busy,
                    format!("Building · {phase}{carries}"),
                    Some(*fraction),
                ),
                BaseBuild::Ready => (theme.success, format!("Ready{carries}"), None),
                BaseBuild::Failed(reason) => (theme.danger, (*reason).to_owned(), None),
            };
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(8.))
                .px(px(12.))
                .py(px(10.))
                .rounded(px(10.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface_card)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(div().size(px(7.)).flex_none().rounded_full().bg(dot))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(crate::typography::text_xs())
                                .text_color(theme.text)
                                .child(label),
                        ),
                )
                .when_some(fraction, |v, fraction| {
                    v.child(
                        div()
                            .w_full()
                            .h(px(4.))
                            .rounded_full()
                            .bg(theme.border)
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(fraction.clamp(0.02, 1.)))
                                    .rounded_full()
                                    .bg(theme.accent),
                            ),
                    )
                })
                .when(count > 0, |v| {
                    let mut names = base
                        .repositories
                        .iter()
                        .take(3)
                        .cloned()
                        .collect::<Vec<_>>();
                    if count > 3 {
                        names.push(format!("{} more", count - 3));
                    }
                    v.child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.text_muted)
                            .truncate()
                            .child(names.join(" · ")),
                    )
                })
        });
        div()
            .id("machine-setup-guide")
            .relative()
            .w_full()
            .max_w(px(520.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .size(px(36.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.surface_card)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(icons::MONITOR).size(px(18.)).text_color(theme.text)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text_strong)
                            .child("Your base computer"),
                    )
                    .child(
                        div()
                            .max_w(px(480.))
                            .text_center()
                            .text_size(crate::typography::text_sm())
                            .text_color(theme.text_muted)
                            .child("Every cloud chat starts from it. This chat's agent reads your repositories, tells you what it wants to install and why, and tests a setup script. Nothing changes until you press Rebuild."),
                    ),
            )
            .children(status)
            .child(steps)
            .child(prompts)
            .child(crate::tour::anchor(crate::tour::Anchor::SetupChat))
            .into_any_element()
    }
}

/// One-click starts for a first chat on a repository.
const FIRST_CHAT_PROMPTS: [&str; 3] = [
    "Explain this codebase",
    "Find and fix a failing test",
    "Suggest a small first improvement",
];

/// The guide a first cloud chat shows until its first message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FirstCloudChat {
    pub project_id: String,
    pub image: zuse_viewport::cloud_repositories::ImageReadiness,
}

/// The cloud repository a first chat opens on: the listed row for the one
/// picked in onboarding (or, before the list catches up, that repository as
/// the panel saw it), else the first listed repository that can start a chat.
pub(crate) fn first_chat_project(
    state: &AppState,
    picked: Option<&zuse_viewport::cloud_repositories::FirstChatRepository>,
    cx: &App,
) -> Option<serde_json::Value> {
    let projects = state.cloud_sidebar_projects(cx);
    if let Some(repo) = picked {
        if let Some(row) = projects
            .iter()
            .find(|row| row["projectId"] == repo.project_id.as_str())
        {
            return Some(row.clone());
        }
        let owner = state
            .cloud_organization_id()
            .map(|org| format!("organization:{org}"))
            .or_else(|| state.cloud_user_id().map(str::to_owned))?;
        return Some(serde_json::json!({
            "projectId": repo.project_id,
            "repositoryIdentity": repo.repository_identity,
            "repositoryUrl": repo.repository_url,
            "displayName": repo.display_name,
            "defaultBranch": repo.default_branch,
            "accountId": owner,
            "providerId": "boxd",
        }));
    }
    projects
        .into_iter()
        .find(|project| project["canCreate"] != false)
}

/// The window's calls into its chat area (see `Shell::with_chat`).
impl Shell {
    /// Opens onboarding at its cloud steps, optionally at one of them
    /// (`repositories`, `agents`, `first-task`; the earlier `setup` and
    /// `start` still work). The "Set up Cloud" button and review fixtures
    /// use it.
    pub fn open_cloud_onboarding(
        &mut self,
        step: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.onboarding
            .update(cx, |onboarding, cx| onboarding.open_at(step, cx));
        self.attach_onboarding(window, cx);
        cx.notify();
    }
}
