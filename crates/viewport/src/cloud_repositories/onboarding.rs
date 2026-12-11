//! What the unified onboarding (`crate::onboarding`) borrows from this panel:
//! one section at a time (GitHub and repositories, or agent accounts), the
//! connected repositories for the first task, and the `StartChat` request
//! the first task sends. The flow itself lives in `crate::onboarding`.
use super::*;

/// What this workspace's cloud setup already has, from loaded account state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CloudSetup {
    pub loaded: bool,
    pub github: bool,
    pub repositories: usize,
    pub agents: bool,
}

impl RepositoryPanel {
    /// Shows one section on its own while onboarding embeds this panel
    /// (`Repositories` or `Agents`); `None` returns to the host's page.
    pub fn set_onboarding_section(&mut self, section: Option<CloudPage>, cx: &mut Context<Self>) {
        if self.onboarding_section != section {
            self.onboarding_section = section;
            self.picker = false;
            cx.notify();
        }
    }
    pub(super) fn onboarding_section(&self) -> Option<CloudPage> {
        self.onboarding_section
    }
    /// GitHub, repositories and agent accounts as they stand now.
    pub fn cloud_setup(&self) -> CloudSetup {
        CloudSetup {
            loaded: self.loaded && self.github.is_some(),
            github: self.github_connected(),
            repositories: self.projects.len(),
            agents: self.agents.any_connected(),
        }
    }
    /// A first cloud chat needs a repository and an agent account.
    pub(super) fn setup_ready(&self) -> bool {
        self.github_connected() && !self.projects.is_empty() && self.agents.any_connected()
    }
    /// The first setup page still missing, for "Continue setup".
    pub(super) fn first_missing_page(&self) -> CloudPage {
        if !self.github_connected() || self.projects.is_empty() {
            CloudPage::Repositories
        } else {
            CloudPage::Agents
        }
    }
    /// The connected repositories a first task can start on, newest first.
    pub fn first_task_repositories(&self) -> Vec<FirstChatRepository> {
        let mut projects: Vec<&CloudProject> = self.projects.iter().collect();
        projects.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        projects
            .into_iter()
            .map(|p| FirstChatRepository {
                project_id: p.project_id.clone(),
                repository_identity: p.repository_identity.clone(),
                repository_url: p.repository_url.clone(),
                display_name: p.display_name.clone(),
                default_branch: p.default_branch.clone(),
            })
            .collect()
    }
    /// What is known about the machine image a first chat starts from.
    pub fn first_task_image(&self) -> ImageReadiness {
        self.image_readiness()
    }
}

/// The repository a first chat opens on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FirstChatRepository {
    pub project_id: String,
    pub repository_identity: String,
    pub repository_url: String,
    pub display_name: String,
    pub default_branch: String,
}

/// Asks the host to start a new chat: on Cloud with `repository` when one is
/// given, otherwise a plain new chat. `prompt` is drafted into the composer.
#[derive(Clone, Debug, Default)]
pub struct StartChat {
    pub repository: Option<FirstChatRepository>,
    pub image: super::ImageReadiness,
    pub prompt: Option<String>,
}
