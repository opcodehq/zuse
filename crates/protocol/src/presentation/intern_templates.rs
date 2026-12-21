//! One-click starter templates for the New Intern form.
//!
//! Shared across clients so desktop and web offer the same starting points.
//! Selecting a template only pre-fills the form — owners can edit any field
//! before creating the Intern.

use crate::interns::{InternAvatar, InternConfig};

/// A pre-configured Intern role that pre-fills the New Intern form in one click.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InternTemplate {
    pub id: &'static str,
    pub label: &'static str,
    pub tagline: &'static str,
    pub name: &'static str,
    pub purpose: &'static str,
    pub suggested_schedule: &'static str,
    pub mascot: &'static str,
    pub color: &'static str,
}

impl InternTemplate {
    /// The mascot and color paired with this template.
    pub fn avatar(&self) -> InternAvatar {
        InternAvatar {
            mascot: self.mascot.to_owned(),
            color: self.color.to_owned(),
        }
    }

    /// Pre-fill an `InternConfig` draft with this template's name, purpose,
    /// and character, preserving machine, repository, and model choices.
    pub fn apply_to(&self, config: &mut InternConfig) {
        config.name = self.name.to_owned();
        config.purpose = self.purpose.to_owned();
        config.avatar = Some(self.avatar());
        config.avatar_image = None;
    }
}

/// The starter templates offered on the New Intern form.
pub const STARTER_TEMPLATES: &[InternTemplate] = &[
    InternTemplate {
        id: "slack-bug-triager",
        label: "Slack Bug Triager",
        tagline: "Triages Slack bug reports, verifies repro steps, and logs actionable issues.",
        name: "Slack Bug Triager",
        purpose: "Role: Triage incoming bug reports from Slack and turn unclear reports into actionable, prioritized engineering issues.\n\nRules:\n- Ask for missing repro steps, environment details, or logs before escalating.\n- Search the repository and recent commits to identify likely root causes and affected owners.\n- Deduplicate against existing issues and tag severity (urgent, high, normal).\n- Never deploy fixes or close customer-facing threads without owner confirmation.\n\nSuggested trigger & schedule: Watch configured Slack bug channels on mention, and post a daily 9:00 AM triage summary.",
        suggested_schedule: "On Slack mentions · Daily 9am",
        mascot: "sleuth",
        color: "coral",
    },
    InternTemplate {
        id: "pr-reviewer",
        label: "PR Reviewer",
        tagline: "Reviews pull requests for correctness, regressions, and missing tests.",
        name: "PR Reviewer",
        purpose: "Role: Perform thorough first-pass code reviews on open pull requests before human reviewers spend time on them.\n\nRules:\n- Prioritize correctness bugs, race conditions, security issues, and breaking API changes over style nits.\n- Verify new behavior has focused unit or integration test coverage.\n- Leave concise, actionable comments with concrete suggestions and file/line references.\n- Never merge or approve PRs on behalf of the team.\n\nSuggested trigger & schedule: Check newly opened or updated pull requests every 2 hours on weekdays.",
        suggested_schedule: "On open PRs · Every 2h",
        mascot: "goggles",
        color: "blue",
    },
    InternTemplate {
        id: "ci-release-watcher",
        label: "CI & Release Watcher",
        tagline: "Monitors failing CI checks, spots flaky tests, and tracks release readiness.",
        name: "CI & Release Watcher",
        purpose: "Role: Keep main green and releases smooth by watching CI pipelines, diagnosing failures, and flagging release blockers.\n\nRules:\n- Distinguish genuine regressions from flaky tests and cite the exact failing job, log snippet, and suspected commit.\n- Group related failures into a single concise incident note instead of spamming duplicate alerts.\n- Track open release blockers and summarize changelog highlights before a cut.\n- Ask before reverting commits or triggering production deployments.\n\nSuggested trigger & schedule: Poll CI status every 30 minutes during work hours and run a release-readiness check before tagged releases.",
        suggested_schedule: "Every 30m · Pre-release",
        mascot: "bolt",
        color: "yellow",
    },
    InternTemplate {
        id: "docs-keeper",
        label: "Docs Keeper",
        tagline: "Keeps READMEs, runbooks, and architecture docs aligned with code changes.",
        name: "Docs Keeper",
        purpose: "Role: Keep repository documentation, READMEs, API references, and runbooks accurate as the codebase evolves.\n\nRules:\n- Compare recently merged pull requests against docs, guides, and inline examples to catch drift.\n- Propose small, reviewable doc PRs with verified commands, flags, and file paths.\n- Preserve the team's existing tone and structure; avoid rewriting unaffected sections.\n- Flag undocumented breaking changes or new environment variables for owner review.\n\nSuggested trigger & schedule: Run a weekly Friday documentation audit and check merged PRs that touch public APIs or configuration.",
        suggested_schedule: "Weekly Fridays · Post-merge",
        mascot: "facet",
        color: "teal",
    },
];

/// Look up a starter template by its stable identifier.
pub fn find(id: &str) -> Option<&'static InternTemplate> {
    STARTER_TEMPLATES.iter().find(|template| template.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interns::{InternModel, InternRepository};
    use crate::presentation::intern_mascots;
    use std::collections::HashSet;

    #[test]
    fn starter_templates_have_unique_ids_valid_avatars_and_non_empty_content() {
        assert_eq!(STARTER_TEMPLATES.len(), 4);
        let mut ids = HashSet::new();
        let mut names = HashSet::new();
        for template in STARTER_TEMPLATES {
            assert!(ids.insert(template.id), "duplicate id: {}", template.id);
            assert!(
                names.insert(template.name),
                "duplicate name: {}",
                template.name
            );
            assert!(!template.label.trim().is_empty());
            assert!(!template.tagline.trim().is_empty());
            assert!(!template.purpose.trim().is_empty());
            assert!(!template.suggested_schedule.trim().is_empty());
            assert!(
                template.purpose.contains("Role:")
                    && template.purpose.contains("Rules:")
                    && template.purpose.contains("Suggested trigger & schedule:"),
                "template {} should include Role, Rules, and Suggested trigger & schedule",
                template.id
            );
            assert!(
                intern_mascots::MASCOTS
                    .iter()
                    .any(|m| m.id == template.mascot),
                "unknown mascot {} in template {}",
                template.mascot,
                template.id
            );
            assert!(
                intern_mascots::COLORS
                    .iter()
                    .any(|c| c.id == template.color),
                "unknown color {} in template {}",
                template.color,
                template.id
            );
            assert_eq!(find(template.id), Some(template));
        }
        assert_eq!(find("non-existent-template"), None);
    }

    #[test]
    fn apply_to_prefills_identity_and_preserves_workspace_settings() {
        let mut config = InternConfig {
            weekly_review: true,
            auto_memory: false,
            collaborators: vec!["peer-1".into()],
            name: "Draft".into(),
            purpose: "Old".into(),
            home_device_id: "device-home".into(),
            repositories: vec![InternRepository {
                device_id: "device-home".into(),
                space_id: "space-1".into(),
            }],
            coordinator_model: InternModel {
                harness: "claude-code".into(),
                model: Some("sonnet".into()),
                model_options: None,
            },
            worker_device_id: "device-worker".into(),
            max_concurrent_workers: 4,
            max_followups: 2,
            avatar: None,
            avatar_image: Some("data:image/png;base64,AAAA".into()),
        };

        let template = find("pr-reviewer").expect("pr-reviewer template exists");
        template.apply_to(&mut config);

        assert_eq!(config.name, template.name);
        assert_eq!(config.purpose, template.purpose);
        assert_eq!(config.avatar, Some(template.avatar()));
        assert_eq!(config.avatar_image, None);
        // Workspace, device, model, and advanced settings stay untouched.
        assert_eq!(config.home_device_id, "device-home");
        assert_eq!(config.worker_device_id, "device-worker");
        assert_eq!(config.repositories.len(), 1);
        assert_eq!(config.coordinator_model.model.as_deref(), Some("sonnet"));
        assert_eq!(config.max_concurrent_workers, 4);
        assert_eq!(config.max_followups, 2);
        assert!(config.weekly_review);
        assert!(!config.auto_memory);
        assert_eq!(config.collaborators, vec!["peer-1".to_string()]);
    }
}
