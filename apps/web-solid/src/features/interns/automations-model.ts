// How an Intern's automations read (crates/ui/src/shell/automations/{intern,format}.rs).
import { spent } from "@/features/budgets/model";

export type Trigger =
  | { _tag: "schedule"; cron: string; timezone: string; onceAt?: string | null }
  | { _tag: "github"; events: string[]; repositories: string[]; actions?: string[] }
  | { _tag: "slack"; events: string[]; channelIds: string[] }
  | { _tag: "manual" } | { _tag: "webhook" } | { _tag: "security_scan" } | { _tag: "snapshot_build" };
export interface AutomationRun { status: string; createdAt: number; startedAt?: number | null; finishedAt?: number | null; error?: string | null; spentMicros?: number }
/** Estimated dollars, in millionths, one run and one day of runs may reach. */
export interface SpendLimit { perRunMicros?: number; perDayMicros?: number }
export interface InternAutomation {
  id: string;
  revision: number;
  config: { name: string; prompt: string; triggers: Trigger[]; enabled: boolean; onlyWhenNew?: boolean; spendLimit?: SpendLimit };
  nextRunAt?: number | null;
  /** Written by its Intern, and off until the person turns it on. */
  needsApproval?: boolean;
  pausedReason?: string | null;
  lastRun?: AutomationRun | null;
}

export const localTimezone = () => Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
export const checkIn = (timezone = localTimezone()) => ({
  name: "Check-ins",
  prompt: "Check in on what's new and on your open work. Do what is useful within your responsibilities, or nothing.",
  description: "",
  triggers: [{ _tag: "schedule" as const, cron: "0 9,15 * * MON-FRI", timezone, onceAt: null }],
  onlyWhenNew: true,
  enabled: true,
});
export const hasCheckIns = (rows: readonly InternAutomation[]) => rows.some(r => r.config.onlyWhenNew);
/** Check-ins keep the first place whether or not they are on. */
export function inOrder(rows: readonly InternAutomation[]) {
  const first = (r: InternAutomation) => !!r.config.onlyWhenNew && !r.needsApproval;
  return [...rows.filter(first), ...rows.filter(r => !first(r))];
}

const DAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const GITHUB: Record<string, string> = { issue_comment: "Issue comment", issues: "Issue", pull_request: "Pull request", pull_request_review: "PR review", pull_request_review_comment: "PR review comment", check_run: "Check run", push: "Push" };
const SLACK: Record<string, string> = { mention: "Mentions", message: "Channel messages", reaction: "Reactions" };
const clock = (hour: number, minute: number) => `${String(hour).padStart(2, "0")}:${String(minute).padStart(2, "0")}`;
const number = (value: string | undefined, max: number) => (value && /^\d{1,2}$/.test(value) && Number(value) <= max ? Number(value) : null);

type Form = { kind: "hourly"; minute: number } | { kind: "daily"; hour: number; minute: number } | { kind: "weekly"; hour: number; minute: number; day: number } | { kind: "custom" };
function scheduleForm(cron: string): Form {
  const [m, h, dom, month, dow, ...rest] = cron.trim().split(/\s+/);
  const minute = number(m, 59);
  if (minute === null || rest.length || dom !== "*" || month !== "*" || !dow) return { kind: "custom" };
  if (h === "*" && dow === "*") return { kind: "hourly", minute };
  const hour = number(h, 23);
  if (hour === null) return { kind: "custom" };
  if (dow === "*") return { kind: "daily", hour, minute };
  const named = DAYS.findIndex(day => day.slice(0, 3).toUpperCase() === dow.toUpperCase());
  const day = named >= 0 ? named : number(dow, 7);
  return day === null ? { kind: "custom" } : { kind: "weekly", hour, minute, day: day % 7 };
}
/** "Weekdays at 09:00 and 15:00" for up to four fixed times. */
function daysAndHours(cron: string): string | null {
  const [m, h, dom, month, dow, ...rest] = cron.trim().split(/\s+/);
  const days = dow === "*" ? "Every day" : dow === "1-5" || dow === "MON-FRI" ? "Weekdays" : null;
  const minute = number(m, 59);
  if (!days || minute === null || dom !== "*" || month !== "*" || rest.length) return null;
  const hours = (h ?? "").split(",").map(value => number(value, 23));
  if (hours.length > 4 || hours.some(value => value === null)) return null;
  const times = hours.map(hour => clock(hour!, minute));
  const last = times.pop()!;
  return `${days} at ${times.length ? `${times.join(", ")} and ${last}` : last}`;
}
function minuteInterval(cron: string): number | null {
  const [m, ...rest] = cron.trim().split(/\s+/);
  if (rest.length !== 4 || rest.some(value => value !== "*")) return null;
  if (m === "*") return 1;
  const step = m?.startsWith("*/") ? number(m.slice(2), 59) : null;
  return step || null;
}

/** "Nov 16, 9:00 AM". */
export function formatTime(ms: number): string {
  const at = new Date(ms);
  if (Number.isNaN(at.getTime())) return "";
  return `${at.toLocaleString("en-US", { month: "short" })} ${at.getDate()}, ${at.getHours() % 12 || 12}:${String(at.getMinutes()).padStart(2, "0")} ${at.getHours() < 12 ? "AM" : "PM"}`;
}

function describeSchedule(trigger: Extract<Trigger, { _tag: "schedule" }>, here: string): string {
  if (trigger.onceAt) return `Once on ${formatTime(Date.parse(trigger.onceAt)) || trigger.onceAt}`;
  const zone = trigger.timezone === here ? "" : ` (${trigger.timezone})`;
  const form = scheduleForm(trigger.cron);
  if (form.kind === "hourly") return `Every hour at :${String(form.minute).padStart(2, "0")}`;
  if (form.kind === "daily") return `Every day at ${clock(form.hour, form.minute)}${zone}`;
  if (form.kind === "weekly") return `Every ${DAYS[form.day]} at ${clock(form.hour, form.minute)}${zone}`;
  const interval = minuteInterval(trigger.cron);
  if (interval) return interval === 1 ? "Every minute" : `Every ${interval} minutes`;
  return `${daysAndHours(trigger.cron) ?? `Cron ${trigger.cron}`}${zone}`;
}
const names = (values: string[], table: Record<string, string>) => values.map(v => table[v] ?? v).join(", ");
function describeTrigger(trigger: Trigger, here: string): string {
  switch (trigger._tag) {
    case "schedule": return describeSchedule(trigger, here);
    case "github": return `GitHub ${(names(trigger.events, GITHUB) + (trigger.repositories.length ? ` in ${trigger.repositories.join(", ")}` : "")).toLowerCase()}`;
    case "slack": {
      const channels = trigger.channelIds.length;
      return `Slack ${names(trigger.events, SLACK).toLowerCase()}${channels ? ` in ${channels} ${channels === 1 ? "channel" : "channels"}` : ""}`;
    }
    case "webhook": return "Webhook events";
    case "security_scan": return "Security scan events";
    case "snapshot_build": return "Snapshot build events";
    default: return "Manual runs only";
  }
}
export const describeTriggers = (triggers: readonly Trigger[], here = localTimezone()) => triggers.map(t => describeTrigger(t, here)).join(" or ");

/** The shortest useful answer to "when": "Daily 08:00", "Weekdays", "Mon 10:00". */
export function shortTriggers(triggers: readonly Trigger[], here = localTimezone()): string {
  const only = triggers.length === 1 ? triggers[0]! : null;
  if (only?._tag !== "schedule" || only.onceAt) return describeTriggers(triggers, here);
  const form = scheduleForm(only.cron);
  if (form.kind === "hourly") return "Hourly";
  if (form.kind === "daily") return `Daily ${clock(form.hour, form.minute)}`;
  if (form.kind === "weekly") return `${DAYS[form.day]!.slice(0, 3)} ${clock(form.hour, form.minute)}`;
  const fixed = daysAndHours(only.cron);
  return fixed ? (fixed.startsWith("Weekdays") ? "Weekdays" : "Daily") : describeSchedule(only, here);
}

/** "Completed Dec 15, 9:00 AM", with what went wrong. */
export function lastRun(run: AutomationRun): string {
  const status = run.status ? run.status[0]!.toUpperCase() + run.status.slice(1) : "";
  const line = `${status} ${formatTime(run.finishedAt ?? run.startedAt ?? run.createdAt)}`;
  const cost = typeof run.spentMicros === "number" ? `, ${spent(run.spentMicros)} spent` : "";
  return run.error?.trim() ? `${line}${cost}. ${run.error}` : line + cost;
}
/** The limit after one of its two amounts changed; `null` once neither is set. */
export function withLimit(old: SpendLimit | undefined, change: { perRunMicros: number | null } | { perDayMicros: number | null }): SpendLimit | null {
  const next = Object.fromEntries(Object.entries({ ...old, ...change }).filter(([, micros]) => typeof micros === "number"));
  return Object.keys(next).length ? next : null;
}
/** Error text without the layers that passed it on ("rpc: intern: …"). */
export function friendlyError(text: string): string {
  let rest = text.trim();
  for (let match = /^[a-z_]+: /.exec(rest); match; match = /^[a-z_]+: /.exec(rest)) rest = rest.slice(match[0].length);
  return rest;
}
