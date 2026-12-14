//! What onboarding's "Your base computer" step reads from this panel: the
//! image's first build with every connected repository, and the setup chat
//! that configures it. The image is the base computer: every cloud chat
//! starts from it. Its recipe is the setup script plus the workspace's
//! repositories, so building it needs no recipe change; onboarding only
//! makes sure a build is asked for.
use super::image_status::AutoBuild;
use super::*;

/// Where the base computer's build stands, in onboarding's words.
#[derive(Clone, Debug, PartialEq)]
pub enum BaseBuild {
    /// The machine settings are still loading.
    Loading,
    /// Asked for; the server hasn't queued it yet.
    Starting,
    Queued,
    Building {
        phase: &'static str,
        fraction: f32,
    },
    Ready,
    Failed(&'static str),
}

/// The base computer as onboarding shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct BaseComputer {
    pub build: BaseBuild,
    /// The connected repositories it is built with, by display name.
    pub repositories: Vec<String>,
    /// This person may change the shared recipe (and so run its setup chat).
    pub can_edit: bool,
}

/// Whether onboarding should ask for the base computer's build, and how.
/// Unlike the background backstop it also builds an image that was never
/// built ("none"); it still never starts a second build or retries a
/// failure on its own.
pub(crate) fn onboarding_build(
    subscribed: bool,
    repositories: usize,
    revision: Option<i64>,
    state: Option<&str>,
    has_build: bool,
    busy: bool,
) -> Option<AutoBuild> {
    if !subscribed || repositories == 0 || busy {
        return None;
    }
    if revision? == 0 {
        return Some(AutoBuild::SaveFirstVersion);
    }
    match state? {
        "none" => Some(AutoBuild::Rebuild),
        "queued" if !has_build => Some(AutoBuild::Rebuild),
        _ => None,
    }
}

impl RepositoryPanel {
    pub fn base_computer(&self) -> BaseComputer {
        let mut projects: Vec<&CloudProject> = self.projects.iter().collect();
        projects.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        let repositories = projects.iter().map(|p| p.display_name.clone()).collect();
        let version = self.machine.version();
        let build = match version {
            None => BaseBuild::Loading,
            Some(version) => match version.image_state.as_str() {
                "queued" => BaseBuild::Queued,
                "building" => {
                    let phase = version
                        .image
                        .as_ref()
                        .and_then(|b| b.phase.as_deref())
                        .unwrap_or_default();
                    BaseBuild::Building {
                        phase: machine::phase_copy(phase),
                        fraction: machine::build_fraction(phase),
                    }
                }
                "ready" => BaseBuild::Ready,
                "failed" => BaseBuild::Failed(machine::error_copy(
                    version.image_error.as_deref().unwrap_or_default(),
                )),
                _ if self.base_requested => BaseBuild::Starting,
                _ => BaseBuild::Loading,
            },
        };
        BaseComputer {
            build,
            repositories,
            can_edit: self.machine.editable(),
        }
    }
    /// Asks for the base computer's build with every connected repository,
    /// once the plan is active. Safe to call on every render of the step.
    pub fn build_base_computer(&mut self, cx: &mut Context<Self>) {
        if !self.loaded || !self.can_manage() {
            return;
        }
        let version = self.machine.version();
        let action = onboarding_build(
            self.cloud_subscribed(),
            self.projects.len(),
            version.map(|v| v.revision),
            version.map(|v| v.image_state.as_str()),
            version.is_some_and(|v| v.image.is_some()),
            self.pending.values().any(|p| p.kind.starts_with("machine")),
        );
        let Some(action) = action else {
            return;
        };
        if self.base_requested {
            return;
        }
        self.base_requested = true;
        match action {
            AutoBuild::SaveFirstVersion => {
                let Some(recipe) = self.machine.version().map(|v| v.recipe.clone()) else {
                    return;
                };
                self.call(
                    "machine-init",
                    methods::CLOUD_MACHINE_SAVE,
                    json!({"expectedRevision":0,"recipe":recipe}),
                    cx,
                );
            }
            AutoBuild::Rebuild => self.call(
                "machine-auto",
                methods::CLOUD_MACHINE_REBUILD,
                json!({}),
                cx,
            ),
        }
        cx.notify();
    }
    /// Retries a failed build from onboarding.
    pub fn retry_base_computer(&mut self, cx: &mut Context<Self>) {
        self.rebuild_machine(cx);
    }
    /// The setup chat onboarding opens: on the newest connected repository,
    /// with a first message that has the agent read every repository.
    pub fn base_setup_chat(&self) -> Option<StartSetupChat> {
        let mut projects: Vec<&CloudProject> = self.projects.iter().collect();
        projects.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        let first = projects.first()?;
        let names: Vec<String> = projects
            .iter()
            .map(|p| p.repository_identity.replace("github.com/", ""))
            .collect();
        let mut start = StartSetupChat::on(first);
        start.prompt = Some(setup_chat_prompt(&names));
        Some(start)
    }
}

/// The setup chat's first message after onboarding.
pub fn setup_chat_prompt(repositories: &[String]) -> String {
    let list = match repositories {
        [] => "my repositories".to_owned(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    };
    format!(
        "Set up my base computer for {list}. Look through each repository first and tell me what it needs to build and run its tests, what you'll install and why. Then test a setup script and propose it so I can review it and rebuild."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::prelude::v1::test;

    #[test]
    fn onboarding_builds_once_the_plan_is_active() {
        // Not paid, nothing to carry, or a request already out: wait.
        assert_eq!(
            onboarding_build(false, 2, Some(3), Some("none"), false, false),
            None
        );
        assert_eq!(
            onboarding_build(true, 0, Some(3), Some("none"), false, false),
            None
        );
        assert_eq!(
            onboarding_build(true, 2, Some(3), Some("none"), false, true),
            None
        );
        assert_eq!(onboarding_build(true, 2, None, None, false, false), None);
        // Never saved: save the standard recipe, which queues the build.
        assert_eq!(
            onboarding_build(true, 2, Some(0), Some("none"), false, false),
            Some(AutoBuild::SaveFirstVersion)
        );
        // Never built, or queued with nothing behind it: build.
        assert_eq!(
            onboarding_build(true, 2, Some(3), Some("none"), false, false),
            Some(AutoBuild::Rebuild)
        );
        assert_eq!(
            onboarding_build(true, 2, Some(3), Some("queued"), false, false),
            Some(AutoBuild::Rebuild)
        );
        // Building, built, or failed (the person retries): left alone.
        for state in ["building", "ready", "failed"] {
            assert_eq!(
                onboarding_build(true, 2, Some(3), Some(state), true, false),
                None,
                "{state}"
            );
        }
    }

    #[test]
    fn the_setup_chat_starts_by_reading_every_repository() {
        let prompt = setup_chat_prompt(&["acme/api".into(), "acme/web".into(), "acme/cli".into()]);
        assert!(prompt.starts_with("Set up my base computer for acme/api, acme/web and acme/cli."));
        assert!(setup_chat_prompt(&["acme/api".into()]).contains("for acme/api."));
    }
}
