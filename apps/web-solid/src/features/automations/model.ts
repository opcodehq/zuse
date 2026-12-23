// Project automations as the engine stores them, and how this page words them
// (crates/ui/src/shell/automations/format.rs).
import { describeTriggers, formatTime, localTimezone, type Trigger } from "@/features/interns/automations-model";

export type { Trigger };
export type IssueTrigger = Extract<Trigger, { _tag: "linear" | "jira" }>;
export type TriggerKind = Trigger["_tag"];
export interface AgentConfig { harness: string; model?: string | null; reasoning?: string | null; modelOptions?: Record<string, unknown>; sandbox: string; plan?: boolean }
export interface AutomationConfig {
  projectId: string;
  name: string;
  description: string;
  enabled: boolean;
  triggers: Trigger[];
  action: string;
  reuseSession?: boolean;
  worktree?: boolean;
  prompt: string;
  agent: AgentConfig;
  queue: { enabled: boolean; maxConcurrency: number };
  rateLimit: { count: number; windowSeconds: number };
  [key: string]: unknown;
}
export interface Automation {
  id: string;
  revision: number;
  config: AutomationConfig;
  nextRunAt?: number | null;
  needsApproval?: boolean;
  pausedReason?: string | null;
  /** What keeps it from working while it stays on. */
  problem?: string | null;
}
export interface Run { id: string; source: string; status: string; chatId: string; createdAt: number; startedAt?: number | null; finishedAt?: number | null; error?: string | null; output?: string | null }
export interface Template { id: string; name: string; description: string; category: string; integrations: string[]; trigger: Trigger; prompt: string; action: string }

export const TRIGGER_LABELS: Record<TriggerKind, string> = {
  schedule: "Schedule", linear: "Linear", jira: "Jira", github: "GitHub", slack: "Slack", webhook: "Webhook",
  security_scan: "Security scan", snapshot_build: "Snapshot build", manual: "Manual",
};
export const TRIGGER_ICONS: Record<TriggerKind, string> = {
  schedule: "calendar", linear: "site-linear", jira: "site-jira", github: "site-github", slack: "slack-mark", webhook: "automation-webhook",
  security_scan: "automation-security", snapshot_build: "action-build", manual: "automation-manual",
};
export const ISSUE_EVENTS = [
  { value: "assigned", label: "Assigned to me" },
  { value: "labeled", label: "Label added" },
  { value: "status", label: "Moved to a status" },
];
export const GITHUB_EVENTS = [
  { value: "issue_comment", label: "Issue comment" }, { value: "issues", label: "Issue" }, { value: "pull_request", label: "Pull request" },
  { value: "pull_request_review", label: "PR review" }, { value: "pull_request_review_comment", label: "PR review comment" },
  { value: "check_run", label: "Check run" }, { value: "push", label: "Push" },
];
export const SLACK_EVENTS = [{ value: "mention", label: "Mentions" }, { value: "message", label: "Channel messages" }, { value: "reaction", label: "Reactions" }];

export function newTrigger(kind: TriggerKind): Trigger {
  switch (kind) {
    case "schedule": return { _tag: kind, cron: "0 9 * * *", timezone: localTimezone(), onceAt: null };
    case "linear":
    case "jira": return { _tag: kind, events: ["assigned"], projects: [], labels: [], statuses: [], comment: true };
    case "github": return { _tag: kind, events: ["issues"], repositories: [], actions: [] };
    case "slack": return { _tag: kind, events: ["mention"], channelIds: [], keywords: [], includeBotMessages: false };
    default: return { _tag: kind };
  }
}
export const newConfig = (projectId: string, agent: AgentConfig): AutomationConfig => ({
  projectId, name: "", description: "", enabled: true, triggers: [newTrigger("schedule")], action: "new_session", prompt: "", agent,
  queue: { enabled: true, maxConcurrency: 1 }, rateLimit: { count: 50, windowSeconds: 3600 },
});
export const fromTemplate = (template: Template, projectId: string, agent: AgentConfig): AutomationConfig => ({
  ...newConfig(projectId, agent),
  name: template.name, description: template.description, prompt: template.prompt, action: template.action,
  triggers: [template.trigger._tag === "schedule" ? { ...template.trigger, timezone: localTimezone() } : structuredClone(template.trigger)],
});

export const splitList = (text: string) => text.split(",").map(part => part.trim()).filter(Boolean);
/** Field problems, by `name`, `prompt`, `triggers` or `trigger-<index>`. The engine checks the rest. */
export function formErrors(config: AutomationConfig): Record<string, string> {
  const errors: Record<string, string> = {};
  if (!config.name.trim()) errors.name = "Name the automation.";
  if (!config.prompt.trim()) errors.prompt = "Describe what the agent should do.";
  if (!config.triggers.length) errors.triggers = "Add at least one trigger.";
  config.triggers.forEach((trigger, index) => {
    const problem = triggerError(trigger);
    if (problem) errors[`trigger-${index}`] = problem;
  });
  return errors;
}
function triggerError(trigger: Trigger): string | null {
  if (trigger._tag === "schedule") return trigger.onceAt || trigger.cron.trim().split(/\s+/).length === 5 ? null : "Use five fields: minute hour day month weekday.";
  if (!("events" in trigger)) return null;
  if (!trigger.events.length) return "Choose at least one event.";
  if (trigger._tag !== "linear" && trigger._tag !== "jira") return null;
  if (trigger.events.includes("labeled") && !trigger.labels.length) return "Enter the labels that start a run.";
  if (trigger.events.includes("status") && !trigger.statuses.length) return "Enter the statuses that start a run.";
  return null;
}

export function statusText(row: Automation): string {
  if (row.needsApproval) return "Review";
  if (!row.config.enabled) return row.pausedReason ? "Paused" : "Off";
  if (row.problem) return "Needs attention";
  return row.nextRunAt ? `Next ${formatTime(row.nextRunAt)}` : "On";
}
/** The tracker a chat can connect or sign in to again, when that is the problem. */
export function connectTarget(row: Automation): string | null {
  const match = /(Linear|Jira) (?:isn't connected|needs you to sign in again)/.exec(row.config.enabled ? row.problem ?? "" : "");
  return match?.[1] ?? null;
}
export const describe = (row: Automation, project?: string) =>
  [describeTriggers(row.config.triggers), project].filter(Boolean).join(" · ");

const SOURCES: Record<string, string> = {
  manual: "Manual run", schedule: "Schedule", github: "GitHub event", slack: "Slack event", linear: "Linear issue", jira: "Jira issue",
  webhook: "Webhook", security_scan: "Security scan", snapshot_build: "Snapshot build",
};
export const sourceLabel = (source: string) => SOURCES[source] ?? source.replaceAll("_", " ");
export const runTone = (status: string) => ({ completed: "ready", failed: "error", cancelling: "warning", skipped: "warning" })[status] ?? "";
export function runTime(run: Run, now = Date.now()): string {
  const time = formatTime(run.createdAt);
  if (!run.startedAt) return time;
  const seconds = Math.round(Math.max(0, (run.finishedAt ?? now) - run.startedAt) / 1000);
  const minutes = Math.floor(seconds / 60);
  return `${time} · ${minutes ? `${minutes}m ${seconds % 60}s` : `${seconds}s`}`;
}
