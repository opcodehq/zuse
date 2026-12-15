//! What "setup" means on the Repositories page: each repository's place on
//! the base computer, the action that sets it up, and the one next step
//! worth recommending. Everything reads state the panel already loads.
use super::*;
use crate::cloud_settings::kit::{self, Tone};
use crate::tooltip::TooltipExt as _;

/// The Repositories card's subtitle: what setting one up buys.
pub(super) const EXPLANATION: &str =
    "Set up a repository and its cloud chats start with its tools and dependencies installed.";

/// Where one repository stands on the base computer, from the project's
/// catalog state (`connected`, `preparing`, `ready`, `failed`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RepositorySetup {
    NotSetUp,
    Preparing,
    Ready,
    Failed,
}

impl RepositorySetup {
    pub(super) fn of(project: &CloudProject) -> Self {
        match project.state.as_str() {
            "ready" => Self::Ready,
            "preparing" => Self::Preparing,
            "failed" => Self::Failed,
            _ => Self::NotSetUp,
        }
    }

    /// A colored dot and a short muted word.
    pub(super) fn status(self) -> Div {
        match self {
            Self::NotSetUp => kit::status("Not set up", Tone::Neutral),
            Self::Preparing => kit::status("Setting up", Tone::Progress),
            Self::Ready => kit::status("Ready", Tone::Ready),
            Self::Failed => kit::status("Failed", Tone::Error),
        }
    }

    /// What the pill means, for its tooltip.
    pub(super) fn tip(self) -> &'static str {
        match self {
            Self::NotSetUp => {
                "Not on your base computer yet. Chats still work, but install what this repository needs each time."
            }
            Self::Preparing => "Your base computer is being built with this repository.",
            Self::Ready => {
                "On your base computer: chats start with it checked out and its tools installed."
            }
            Self::Failed => {
                "The last base computer build failed. Ask the agent to fix the setup script."
            }
        }
    }

    /// Repositories not set up, or whose setup failed, are best handed to
    /// the agent; the rest only need their script edited.
    pub(super) fn agent_first(self) -> bool {
        matches!(self, Self::NotSetUp | Self::Failed)
    }

    pub(super) fn agent_label(self) -> &'static str {
        if self == Self::Failed {
            "Fix with agent"
        } else {
            "Set up"
        }
    }
}

/// The one recommendation above the list, most urgent first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum NextStep {
    /// The base computer or a repository's setup failed.
    Fix(String),
    /// Nothing is installed beyond the standard machine yet.
    SetUpBaseComputer,
}

impl NextStep {
    /// Title, a short muted reason (its full version in the tooltip) and
    /// the button.
    fn copy(&self) -> (String, &'static str, &'static str, &'static str) {
        match self {
            Self::Fix(name) => (
                format!("Setup failed for {name}"),
                "Chats use the last working build.",
                "Chats keep using your last working base computer. The agent can read the build log and fix the script.",
                "Fix with agent",
            ),
            Self::SetUpBaseComputer => (
                "Your base computer isn’t set up".into(),
                "The agent can do it for you.",
                "The agent reads your repositories, installs what they need (toolchains, package managers, dependencies) and proposes a script for you to review.",
                "Set up with agent",
            ),
        }
    }
}

/// `script_empty` is `None` until the machine settings load.
pub(super) fn next_step(
    script_empty: Option<bool>,
    image_failed: bool,
    failed_repository: Option<&str>,
) -> Option<NextStep> {
    if let Some(name) = failed_repository {
        return Some(NextStep::Fix(name.to_owned()));
    }
    if image_failed {
        return Some(NextStep::Fix("your base computer".into()));
    }
    script_empty?.then_some(NextStep::SetUpBaseComputer)
}

impl RepositoryPanel {
    /// The setup chat on one repository, asking the agent to set it up.
    pub(super) fn repository_setup_chat(project: &CloudProject) -> StartSetupChat {
        let mut start = StartSetupChat::on(project);
        start.prompt = Some(setup_chat_prompt(&[project
            .repository_identity
            .replace("github.com/", "")]));
        start
    }

    /// The recommendation and the setup chat its button opens: on the
    /// failed repository, or on every repository.
    fn repositories_next_step(&self) -> Option<(NextStep, StartSetupChat)> {
        if !self.can_manage() || self.projects.is_empty() {
            return None;
        }
        let version = self.machine.version();
        let failed = self
            .projects
            .iter()
            .find(|p| RepositorySetup::of(p) == RepositorySetup::Failed);
        let step = next_step(
            version.map(|v| v.recipe.setup_script.trim().is_empty()),
            version.is_some_and(|v| v.image_state == "failed"),
            failed.map(|p| p.display_name.as_str()),
        )?;
        let start = match failed {
            Some(project) => Self::repository_setup_chat(project),
            None => self.base_setup_chat()?,
        };
        Some((step, start))
    }

    /// The recommended next step as one slim row at the top of the
    /// Repositories card, when there is one.
    pub(super) fn repositories_next_step_row(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let (step, start) = self.repositories_next_step()?;
        let (title, reason, detail, action) = step.copy();
        let failed = matches!(step, NextStep::Fix(_));
        let tone: Hsla = if failed {
            s::destructive_text()
        } else {
            palette::rgb(MUTED).into()
        };
        Some(
            row()
                .id("cloud-repositories-next-step")
                .h(px(44.))
                .gap(px(10.))
                .px(px(12.))
                .border_b_1()
                .border_color(palette::rgb(BORDER).opacity(0.4))
                .when(failed, |v| v.bg(tone.opacity(0.05)))
                .child(
                    icon(if failed { "danger-triangle" } else { "monitor" })
                        .flex_none()
                        .size(px(14.))
                        .text_color(tone),
                )
                .child(
                    row()
                        .id("cloud-repositories-next-step-copy")
                        .flex_1()
                        .min_w_0()
                        .gap(px(6.))
                        .child(s::title_text(title).flex_none())
                        .child(s::description_text(reason).min_w_0().truncate())
                        .tip(detail),
                )
                // In the rows' action column, the overflow's width spared.
                .child(
                    super::presentation::row_action(
                        "cloud-repositories-next-step-action".into(),
                        action,
                        failed,
                    )
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(start.clone()))),
                )
                .child(div().flex_none().w(px(28.))),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::prelude::v1::test;

    fn project(state: &str) -> CloudProject {
        serde_json::from_value(json!({
            "projectId": "p", "repositoryIdentity": "github.com/acme/api",
            "repositoryUrl": "https://github.com/acme/api", "displayName": "acme/api",
            "defaultBranch": "main", "visibility": "private", "state": state,
            "activeBuilds": {}, "latestBuilds": {}, "createdAt": 1, "updatedAt": 1
        }))
        .unwrap()
    }

    #[test]
    fn repository_status_follows_the_catalog_state() {
        assert_eq!(
            RepositorySetup::of(&project("connected")),
            RepositorySetup::NotSetUp
        );
        assert_eq!(
            RepositorySetup::of(&project("preparing")),
            RepositorySetup::Preparing
        );
        assert_eq!(
            RepositorySetup::of(&project("ready")),
            RepositorySetup::Ready
        );
        assert_eq!(
            RepositorySetup::of(&project("failed")),
            RepositorySetup::Failed
        );
        assert!(RepositorySetup::Failed.agent_first());
        assert!(RepositorySetup::NotSetUp.agent_first());
        assert!(!RepositorySetup::Preparing.agent_first());
        assert!(!RepositorySetup::Ready.agent_first());
        assert_eq!(RepositorySetup::Failed.agent_label(), "Fix with agent");
    }

    #[test]
    fn the_next_step_puts_failures_first() {
        assert_eq!(next_step(None, false, None), None);
        assert_eq!(next_step(Some(false), false, None), None);
        assert_eq!(
            next_step(Some(true), false, None),
            Some(NextStep::SetUpBaseComputer)
        );
        assert_eq!(
            next_step(Some(true), true, None),
            Some(NextStep::Fix("your base computer".into()))
        );
        assert_eq!(
            next_step(Some(false), true, Some("acme/api")),
            Some(NextStep::Fix("acme/api".into()))
        );
    }

    #[test]
    fn a_repository_setup_chat_names_only_that_repository() {
        let start = RepositoryPanel::repository_setup_chat(&project("connected"));
        assert_eq!(start.repository.project_id, "p");
        assert!(
            start
                .prompt
                .unwrap()
                .starts_with("Set up my base computer for acme/api.")
        );
    }
}
