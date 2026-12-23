// Project automations as the engine stores them, and how this page words them
// (crates/ui/src/shell/automations/format.rs).
import { DAYS, describeTriggers, formatTime, localTimezone, scheduleForm, type Form, type Trigger } from "@/features/interns/automations-model";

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
  sessionId?: string | null;
  internId?: string | null;
  cloudMachine?: { providerId: string } | null;
  notifications?: Notification[];
  reuseSession?: boolean;
  worktree?: boolean;
  prompt: string;
  agent: AgentConfig;
  queue: { enabled: boolean; maxConcurrency: number };
  rateLimit: { count: number; windowSeconds: number };
  [key: string]: unknown;
}
export interface Notification { channel: "email" | "slack"; destination: string }
export interface Automation {
  id: string;
  revision: number;
  config: AutomationConfig;
  nextRunAt?: number | null;
  needsApproval?: boolean;
  pausedReason?: string | null;
  /** What keeps it from working while it stays on. */
  problem?: string | null;
  /** The tracker to connect, or sign in to again, to clear `problem`. */
  problemAccount?: "linear" | "jira" | null;
}
export interface Run { id: string; source: string; status: string; chatId: string; createdAt: number; startedAt?: number | null; finishedAt?: number | null; error?: string | null; output?: string | null; issue?: string | null }
export interface Capabilities { environment?: string; emailNotifications?: boolean; slackNotifications?: boolean }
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

export const SCHEDULES: { value: Schedule; label: string }[] = [
  { value: "hourly", label: "Every hour" }, { value: "daily", label: "Every day" }, { value: "weekly", label: "Every week" },
  { value: "once", label: "Run once" }, { value: "custom", label: "Custom schedule" },
];
export type Schedule = Form["kind"] | "once";
/** The Add menu's kinds that open a list of what to wait for. */
export const FAMILIES: Partial<Record<TriggerKind, { value: string; label: string }[]>> = { github: GITHUB_EVENTS, schedule: SCHEDULES, slack: SLACK_EVENTS, linear: ISSUE_EVENTS, jira: ISSUE_EVENTS };

type ScheduleTrigger = Extract<Trigger, { _tag: "schedule" }>;
const clock = (trigger: ScheduleTrigger) => { const form = scheduleForm(trigger.cron); return { minute: "minute" in form ? form.minute : 0, hour: "hour" in form ? form.hour : 9, day: form.kind === "weekly" ? form.day : 1 }; };
export const scheduleOf = (trigger: ScheduleTrigger) => ({ kind: trigger.onceAt ? "once" as const : scheduleForm(trigger.cron).kind, ...clock(trigger) });
/** The cron of a preset; a custom one starts from what is there. */
export function setSchedule(trigger: ScheduleTrigger, kind: Schedule, change: Partial<ReturnType<typeof clock>> = {}) {
  const { minute, hour, day } = { ...clock(trigger), ...change };
  if (kind === "once") { trigger.onceAt ??= new Date(Date.now() + 3_600_000).toISOString(); return; }
  if (kind === "custom") { if (trigger.onceAt) trigger.cron = "30 9 * * 1-5"; }
  else trigger.cron = kind === "hourly" ? `${minute} * * * *` : `${minute} ${hour} * * ${kind === "weekly" ? day : "*"}`;
  trigger.onceAt = null;
}
/** A trigger as the Add menu makes it, waiting for `event` when its kind has several. */
export function addTrigger(kind: TriggerKind, event?: string): Trigger {
  const trigger = newTrigger(kind);
  if (trigger._tag === "schedule" && event) { setSchedule(trigger, event as Schedule); if (event === "custom") trigger.cron = "30 9 * * 1-5"; }
  else if ("events" in trigger && event) trigger.events = [event];
  return trigger;
}
export function newTrigger(kind: TriggerKind): Trigger {
  switch (kind) {
    case "schedule": return { _tag: kind, cron: "0 9 * * *", timezone: localTimezone(), onceAt: null };
    case "linear":
    case "jira": return { _tag: kind, events: ["assigned"], projects: [], labels: [], statuses: [], comment: true };
    case "github": return { _tag: kind, events: ["issues"], repositories: [], actions: [] };
    case "slack": return { _tag: kind, events: ["mention"], channelIds: [], keywords: [], includeBotMessages: false, botIds: [] };
    default: return { _tag: kind };
  }
}
export const newConfig = (projectId: string, agent: AgentConfig): AutomationConfig => ({
  projectId, name: "", description: "", enabled: false, triggers: [newTrigger("schedule")], action: "new_session", prompt: "", agent,
  queue: { enabled: true, maxConcurrency: 1 }, rateLimit: { count: 50, windowSeconds: 3600 },
});
export const fromTemplate = (template: Template, projectId: string, agent: AgentConfig): AutomationConfig => ({
  ...newConfig(projectId, agent),
  name: template.name, description: template.description, prompt: template.prompt, action: template.action,
  triggers: [template.trigger._tag === "schedule" ? { ...template.trigger, timezone: localTimezone() } : structuredClone(template.trigger)],
});

export { DAYS };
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
  (config.notifications ?? []).forEach((row, index) => { if (!row.destination.trim()) errors[`notification-${index}`] = row.channel === "email" ? "Enter an email address." : "Enter a Slack channel ID."; });
  const within = (value: number, max: number) => Number.isInteger(value) && value >= 1 && value <= max;
  if (!within(config.rateLimit.count, 10_000)) errors.rateLimit = "Allow between 1 and 10,000 runs.";
  if (!within(config.queue.maxConcurrency, 20)) errors.queue = "Allow between 1 and 20 concurrent runs.";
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
  return row.config.enabled && row.problemAccount ? TRIGGER_LABELS[row.problemAccount] : null;
}
/** What the owner should know about a row, shown when its status is pointed at. */
export function attention(row: Automation): string | null {
  if (row.needsApproval) return "Its Intern wrote this. Read it before turning it on.";
  return (row.config.enabled ? row.problem : row.pausedReason) ?? null;
}
export function filterRows(rows: readonly Automation[], query: string): Automation[] {
  const search = query.trim().toLowerCase();
  return rows.filter(({ config }) => [config.name, config.description, config.prompt, describeTriggers(config.triggers)].join(" ").toLowerCase().includes(search));
}
export const describe = (row: Automation, project?: string) =>
  [describeTriggers(row.config.triggers), project].filter(Boolean).join(" · ");

const SOURCES: Record<string, string> = {
  manual: "Manual run", schedule: "Schedule", github: "GitHub event", slack: "Slack event", linear: "Linear issue", jira: "Jira issue",
  webhook: "Webhook", security_scan: "Security scan", snapshot_build: "Snapshot build",
};
export const sourceLabel = (source: string) => SOURCES[source] ?? source.replaceAll("_", " ");
/** What started a run: the issue itself when one did. */
export const runSource = (run: Run) => run.issue ?? sourceLabel(run.source);
export const runTone = (status: string) => ({ completed: "ready", failed: "error", cancelling: "warning", skipped: "warning" })[status] ?? "";
export function runTime(run: Run, now = Date.now()): string {
  const time = formatTime(run.createdAt);
  if (!run.startedAt) return time;
  const seconds = Math.round(Math.max(0, (run.finishedAt ?? now) - run.startedAt) / 1000);
  const minutes = Math.floor(seconds / 60);
  return `${time} · ${minutes ? `${minutes}m ${seconds % 60}s` : `${seconds}s`}`;
}
