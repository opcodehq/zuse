// Starter templates for the New Intern form, matching
// crates/protocol/src/presentation/intern_templates.rs.
import type { InternAvatar, InternConfig } from "@/core/intern-types";

export interface InternTemplate {
  readonly id: string;
  readonly label: string;
  readonly tagline: string;
  readonly name: string;
  readonly purpose: string;
  readonly suggestedSchedule: string;
  readonly avatar: InternAvatar;
}

export const STARTER_TEMPLATES: readonly InternTemplate[] = [
  {
    id: "slack-bug-triager",
    label: "Slack Bug Triager",
    tagline:
      "Triages Slack bug reports, verifies repro steps, and logs actionable issues.",
    name: "Slack Bug Triager",
    purpose:
      "Role: Triage incoming bug reports from Slack and turn unclear reports into actionable, prioritized engineering issues.\n\nRules:\n- Ask for missing repro steps, environment details, or logs before escalating.\n- Search the repository and recent commits to identify likely root causes and affected owners.\n- Deduplicate against existing issues and tag severity (urgent, high, normal).\n- Never deploy fixes or close customer-facing threads without owner confirmation.\n\nSuggested trigger & schedule: Watch configured Slack bug channels on mention, and post a daily 9:00 AM triage summary.",
    suggestedSchedule: "On Slack mentions · Daily 9am",
    avatar: { mascot: "sleuth", color: "coral" },
  },
  {
    id: "pr-reviewer",
    label: "PR Reviewer",
    tagline:
      "Reviews pull requests for correctness, regressions, and missing tests.",
    name: "PR Reviewer",
    purpose:
      "Role: Perform thorough first-pass code reviews on open pull requests before human reviewers spend time on them.\n\nRules:\n- Prioritize correctness bugs, race conditions, security issues, and breaking API changes over style nits.\n- Verify new behavior has focused unit or integration test coverage.\n- Leave concise, actionable comments with concrete suggestions and file/line references.\n- Never merge or approve PRs on behalf of the team.\n\nSuggested trigger & schedule: Check newly opened or updated pull requests every 2 hours on weekdays.",
    suggestedSchedule: "On open PRs · Every 2h",
    avatar: { mascot: "goggles", color: "blue" },
  },
  {
    id: "ci-release-watcher",
    label: "CI & Release Watcher",
    tagline:
      "Monitors failing CI checks, spots flaky tests, and tracks release readiness.",
    name: "CI & Release Watcher",
    purpose:
      "Role: Keep main green and releases smooth by watching CI pipelines, diagnosing failures, and flagging release blockers.\n\nRules:\n- Distinguish genuine regressions from flaky tests and cite the exact failing job, log snippet, and suspected commit.\n- Group related failures into a single concise incident note instead of spamming duplicate alerts.\n- Track open release blockers and summarize changelog highlights before a cut.\n- Ask before reverting commits or triggering production deployments.\n\nSuggested trigger & schedule: Poll CI status every 30 minutes during work hours and run a release-readiness check before tagged releases.",
    suggestedSchedule: "Every 30m · Pre-release",
    avatar: { mascot: "bolt", color: "yellow" },
  },
  {
    id: "docs-keeper",
    label: "Docs Keeper",
    tagline:
      "Keeps READMEs, runbooks, and architecture docs aligned with code changes.",
    name: "Docs Keeper",
    purpose:
      "Role: Keep repository documentation, READMEs, API references, and runbooks accurate as the codebase evolves.\n\nRules:\n- Compare recently merged pull requests against docs, guides, and inline examples to catch drift.\n- Propose small, reviewable doc PRs with verified commands, flags, and file paths.\n- Preserve the team's existing tone and structure; avoid rewriting unaffected sections.\n- Flag undocumented breaking changes or new environment variables for owner review.\n\nSuggested trigger & schedule: Run a weekly Friday documentation audit and check merged PRs that touch public APIs or configuration.",
    suggestedSchedule: "Weekly Fridays · Post-merge",
    avatar: { mascot: "facet", color: "teal" },
  },
];

export function findInternTemplate(id: string): InternTemplate | undefined {
  return STARTER_TEMPLATES.find((template) => template.id === id);
}

/**
 * Pre-fill a New Intern draft from a starter template while preserving
 * device, repository, model, and advanced settings.
 */
export function applyInternTemplate(
  draft: InternConfig,
  template: InternTemplate,
): InternConfig {
  return {
    ...draft,
    name: template.name,
    purpose: template.purpose,
    avatar: { ...template.avatar },
    avatarImage: undefined,
  };
}
