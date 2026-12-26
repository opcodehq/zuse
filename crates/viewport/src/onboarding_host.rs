//! The browser's side of onboarding: shown until the account is ready (a
//! signed-in account without a workspace, or a signed-out one on an empty
//! computer), driving the same workspace card and cloud setup panel as
//! Settings.
use super::*;
use crate::onboarding::{Event, Onboarding, Step};

/// Onboarding on this page: whether it is up, and whether it was finished
/// or skipped through this session.
#[derive(Default)]
pub(super) struct OnboardingRoute {
    pub(super) open: bool,
    pub(super) done: bool,
}

impl WorkspaceView {
    pub(super) fn new_onboarding(
        team: &Entity<workspace_team::TeamCard>,
        repositories: &Entity<cloud_repositories::RepositoryPanel>,
        slack: &Entity<slack_settings::SlackPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Onboarding> {
        let onboarding = cx.new(|cx| {
            let mut view = Onboarding::new(false, window, cx);
            view.set_team(Some(team.clone()), cx);
            view.set_repositories(Some(repositories.clone()), cx);
            view.set_slack(Some(slack.clone()), cx);
            view
        });
        cx.observe(&onboarding, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(
            &onboarding,
            window,
            |this, _, event: &Event, window, cx| match event {
                Event::SignIn => {
                    if this.connected
                        && !this
                            .pending
                            .values()
                            .any(|method| method == methods::CLOUD_ACCOUNT_SIGN_IN)
                    {
                        this.account_action_error = None;
                        this.call(methods::CLOUD_ACCOUNT_SIGN_IN, json!({}));
                    }
                }
                Event::SignOut => {
                    if this.connected {
                        this.call(methods::CLOUD_ACCOUNT_SIGN_OUT, json!({}));
                    }
                }
                Event::ConnectLinear => {
                    if let Some(linear) =
                        plugin_catalog::catalog(&this.plugin_state.snapshot, "", false)
                            .into_iter()
                            .find(|plugin| plugin.id == "linear")
                    {
                        this.connect_plugin(linear, window, cx);
                    }
                }
                Event::ConnectDiscord => {
                    if this.connected {
                        this.call(methods::DISCORD_CONNECT, json!({ "install": true }));
                    }
                }
                Event::Finished { pair_phone } => {
                    this.onboarding_route.open = false;
                    this.onboarding_route.done = true;
                    if *pair_phone {
                        this.settings = true;
                        this.select_settings_section(settings_view::Section::Devices, cx);
                    }
                    cx.notify();
                }
                // The browser never offers this computer's agents or folders.
                Event::SetLocalAgent { .. } | Event::AddFolder | Event::ImportT3 => {}
            },
        )
        .detach();
        cx.subscribe(
            &onboarding,
            |this, _, start: &cloud_repositories::StartChat, cx| {
                this.settings = false;
                if let Some(prompt) = start.prompt.clone() {
                    this.input
                        .update(cx, |input, cx| input.set_value(prompt, cx));
                }
                cx.notify();
            },
        )
        .detach();
        onboarding
    }

    /// Opens onboarding at `step`, for a workspace created from the switcher.
    pub(super) fn open_onboarding_at(&mut self, step: &str, cx: &mut Context<Self>) {
        self.onboarding_route.open = true;
        self.onboarding_route.done = false;
        self.onboarding
            .update(cx, |view, cx| view.open_at(Some(step), cx));
        cx.notify();
    }

    /// The account isn't ready: signed in without a workspace, or signed out
    /// on a computer with nothing on it yet.
    fn account_needs_onboarding(&self, cx: &App) -> bool {
        if !cloud_gate::enabled()
            || !self.connected
            || self.cloud.guest
            || !self.cloud_account.is_object()
        {
            return false;
        }
        if self.cloud_account["user"]["id"].is_string() {
            self.team_card.read(cx).needs_team()
        } else {
            self.chats.is_empty() && self.spaces.is_empty()
        }
    }

    /// The onboarding page, while it is up. Once shown it stays until it is
    /// finished, even as the account becomes ready underneath it.
    pub(super) fn render_onboarding(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.onboarding_route.open
            && !self.onboarding_route.done
            && self.account_needs_onboarding(cx)
        {
            self.onboarding_route.open = true;
        }
        if !self.onboarding_route.open {
            return None;
        }
        let status = self.cloud_account.clone();
        self.onboarding
            .update(cx, |view, cx| view.set_account(&status, cx));
        // The first task is a dialog over the app instead.
        if self.onboarding.read(cx).step() == Step::FirstTask {
            return None;
        }
        Some(
            div()
                .size_full()
                .child(self.onboarding.clone())
                .into_any_element(),
        )
    }

    /// The first task, as a dialog over the app.
    pub(super) fn onboarding_overlay(&self, cx: &App) -> Option<AnyElement> {
        (self.onboarding_route.open && self.onboarding.read(cx).step() == Step::FirstTask).then(
            || {
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .child(self.onboarding.clone())
                    .into_any_element()
            },
        )
    }
}
