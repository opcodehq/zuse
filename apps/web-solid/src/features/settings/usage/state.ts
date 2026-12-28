// Recorded usage: one controller for the dashboard (crates/viewport/src/usage_dashboard/mod.rs). Each computer's
// engine scans its own agent logs. This asks every computer that is online, adds the answers up as they arrive
// (merge.ts), and keeps the merged overview, a page of sessions and live plan allowances.
import { rpc } from "@/core/connection";
import { unsupported } from "@/core/rpc";
import { M } from "@/core/methods";
import { state } from "@/core/store";
import { projectKey } from "@/core/repository";
import { deviceOnline } from "@/core/util";
import { view } from "@/core/view";
import { createStore, reconcile } from "solid-js";
import type { AccountsSnapshot } from "../data";
import { message } from "../data";
import { t } from "../i18n";
import type { CustomPrice, CustomPrices } from "./custom-prices";
import { mergeAccounts, mergeOverviews, mergeSessions, SESSION_PAGE, type SessionRows, type UsageComputer } from "./merge";

export const OVERVIEW = "UsageOverview";
export const SESSIONS = "UsageSessions";
export const SET_PRICE = "UsageSetPrice";

export type CostStatus = "known" | "partial" | "unknown";
export interface Summary {
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheCreationTokens: number;
  reasoningTokens: number;
  costUsd: number | null;
  costStatus: CostStatus;
  recordCount: number;
  possibleDuplicateCount: number;
}
export interface UsageGroup extends Summary {
  key: string;
  label: string;
  startedAt: string | null;
  endedAt: string | null;
  sourceIds: string[];
}
export interface SourceStatus {
  id: string;
  label: string;
  detected: boolean;
  recordCount: number;
  paths: string[];
  warning: string | null;
}
export interface Overview {
  bucket: string;
  generatedAt: string;
  summary: Summary;
  sessionCount: number;
  previousSummary: Summary | null;
  previousSessionCount: number | null;
  groups: UsageGroup[];
  bySource: UsageGroup[];
  byModel: UsageGroup[];
  byProject: UsageGroup[];
  previousBySource: UsageGroup[];
  previousByModel: UsageGroup[];
  previousByProject: UsageGroup[];
  sources: SourceStatus[];
  /** What the user says models cost, by model; missing from engines that cannot keep prices. */
  customPrices?: CustomPrices | null;
}
export interface SessionsPage {
  rows: UsageGroup[];
  total: number;
  nextOffset: number | null;
}
export type SessionSort = "tokens" | "cost" | "last-active";
export type Period = 7 | 30 | 90;

export const total = (s: Summary) => s.inputTokens + s.outputTokens + s.cacheReadTokens + s.cacheCreationTokens + s.reasoningTokens;

/** Usage sources the session filter offers, with their marks. */
export const PROVIDERS = [
  { id: "claude", name: "Claude Code", mark: "claude-mark" },
  { id: "codex", name: "Codex", mark: "openai-mark" },
  { id: "grok", name: "Grok", mark: "grok-mark" },
  { id: "gemini", name: "Gemini", mark: "gemini-mark" },
  { id: "kiro", name: "Kiro", mark: "kiro-mark" },
] as const;
/** Plan limit cards: usage source and the harness whose active account holds the allowance. */
export const LIMITS = [
  { harness: "claude-code", name: "Claude Code", mark: "claude-mark" },
  { harness: "codex", name: "Codex", mark: "openai-mark" },
  { harness: "grok", name: "Grok", mark: "grok-mark" },
  { harness: "gemini", name: "Gemini", mark: "gemini-mark" },
  { harness: "kiro", name: "Kiro", mark: "kiro-mark" },
] as const;

interface UsageState {
  /** The one computer shown; null for all of them. */
  computer: string | null;
  /** Each shown computer's own report, as far as they have answered. */
  reports: { computer: UsageComputer; report: Overview }[];
  projectScope: boolean;
  period: Period;
  range: { since: string; until: string; label: string } | null;
  report: Overview | null;
  reportError: string | null;
  reportLoading: boolean;
  page: SessionsPage | null;
  pageError: string | null;
  pageLoading: boolean;
  limits: AccountsSnapshot | null;
  limitsError: string | null;
  sessionsOpen: boolean;
  query: string;
  provider: string | null;
  sort: SessionSort;
  offset: number;
  cost: boolean;
  contributor: 0 | 1 | 2 | 3;
  expanded: boolean;
}

export const [usage, setUsage] = createStore<UsageState>({
  computer: null,
  reports: [],
  projectScope: false,
  period: 7,
  range: null,
  report: null,
  reportError: null,
  reportLoading: false,
  page: null,
  pageError: null,
  pageLoading: false,
  limits: null,
  limitsError: null,
  sessionsOpen: false,
  query: "",
  provider: null,
  sort: "tokens",
  offset: 0,
  cost: true,
  contributor: 0,
  expanded: false,
});

/** The project the dashboard can narrow to: the selected chat's, or the one a new chat would use. */
export function currentProject() {
  const chat = view.selectedChatId ? state.chats[view.selectedChatId] : undefined;
  const space =
    (chat?.spaceId ? state.spaces[chat.spaceId] : undefined) ??
    (view.draftProjectPath ? Object.values(state.spaces).find((s) => s.path === view.draftProjectPath) : undefined);
  if (!space) return null;
  return { id: space.id, label: space.name?.trim() || space.path.split(/[/\\]/).filter(Boolean).pop() || space.path, deviceId: space.deviceId, key: projectKey(space) };
}

/** Every computer whose usage counts, this one first. Phones record none, and cloud computers have their own view. */
export function accountComputers(): UsageComputer[] {
  const project = currentProject();
  const local = state.localDeviceId;
  const spaces = project ? Object.values(state.spaces).filter((space) => projectKey(space) === project.key) : [];
  const computer = (id: string, label: string, online: boolean): UsageComputer => ({ id, label, online, project: spaces.find((space) => space.deviceId === id)?.id ?? null });
  const others = Object.values(state.devices)
    .filter((device) => device.id !== local && !device.id.startsWith("cloud:") && !["ios", "ipados", "android"].includes(device.platform))
    .map((device) => computer(device.id, device.name, deviceOnline(device.id)))
    .sort((a, b) => a.label.localeCompare(b.label));
  return [computer(local ?? "", (local && state.devices[local]?.name) || "This computer", true), ...others];
}
/** The computers in scope: every one, or those with the project. */
export const usageComputers = () => accountComputers().filter((entry) => !usage.projectScope || entry.project);
/** The computers shown: the picked one, or all in scope. */
const shown = () => usageComputers().filter((computer) => usage.computer === null || computer.id === usage.computer);
const online = () => shown().filter((computer) => computer.online);

/** Reports by period and scope, then computer. */
const cache = new Map<string, Map<string, Overview>>();
/** Sessions and accounts by computer. */
const sessions = new Map<string, SessionRows>();
const accounts = new Map<string, AccountsSnapshot>();
let owner = "";
const reportKey = () => JSON.stringify([usage.period, usage.projectScope ? currentProject()?.key : null, usage.range?.since, usage.range?.until]);

/** Several session pages at a time, so paging the merged list rarely waits. */
const SESSION_CHUNK = 50;

function request(computer: UsageComputer) {
  const day = new Date();
  day.setHours(0, 0, 0, 0);
  day.setDate(day.getDate() - (usage.period - 1));
  return {
    since: usage.range?.since ?? day.toISOString(),
    until: usage.range?.until ?? null,
    projectId: usage.projectScope ? computer.project : null,
    timezone: Intl.DateTimeFormat().resolvedOptions().timeZone,
    query: usage.query.trim(),
    providerId: usage.provider,
    sort: usage.sort,
    ...target(computer),
  };
}
const target = (computer: UsageComputer) => (computer.id && computer.id !== state.localDeviceId ? { targetDeviceId: computer.id } : {});

/** Adds up what the shown computers have answered. Copies, so the store never writes into the cache. */
function showReport() {
  const saved = cache.get(reportKey());
  const reports = shown().flatMap((computer) => {
    const report = saved?.get(computer.id);
    return report ? [{ computer, report }] : [];
  });
  const next = mergeOverviews(reports.map(({ computer, report }) => ({ id: computer.id, report })));
  setUsage(draft => {
    draft["reports"] = structuredClone(reports);
    if (!next) return;
    if (draft["report"] == null) draft["report"] = structuredClone(next); else reconcile(structuredClone(next))(draft["report"]);
  });
}
function showSessions() {
  const read = shown().flatMap((computer) => {
    const rows = sessions.get(computer.id);
    return rows ? [{ label: computer.label, sessions: rows }] : [];
  });
  if (!read.length) return;
  const next = structuredClone(mergeSessions(read, usage.sort, usage.offset));
  setUsage(draft => { if (draft["page"] == null) draft["page"] = next; else reconcile(next)(draft["page"]); });
}
function showAccounts() {
  const next = structuredClone(mergeAccounts(shown().flatMap((computer) => accounts.get(computer.id) ?? [])));
  setUsage(draft => { if (draft["limits"] == null) draft["limits"] = next; else reconcile(next, "id")(draft["limits"]); });
}

const unavailable = () => state.connection.kind !== "connected";
let reportSeq = 0;
let pageSeq = 0;
let limitsSeq = 0;

/** A different computer or account means different logs: forget what was cached. */
export function checkOwner() {
  const user = (state.account as { user?: { id?: string } } | null)?.user?.id ?? "";
  const next = `${state.localDeviceId ?? ""}|${user}`;
  if (next === owner) return;
  owner = next;
  cache.clear();
  sessions.clear();
  accounts.clear();
  setUsage(draft => { Object.assign(draft, { computer: null, reports: [], report: null, page: null, limits: null, reportError: null, pageError: null, limitsError: null }); });
}

const offline = () => {
  const picked = usage.computer === null ? undefined : usageComputers().find((computer) => computer.id === usage.computer);
  return picked && !unavailable() ? `${picked.label} is offline.` : "Computer unavailable. Reconnect and refresh usage.";
};
/** Names the computer an error came from when there are several. */
const failure = (computer: UsageComputer, error: unknown) => (usageComputers().length > 1 ? `${computer.label}: ${message(error)}` : message(error));

export async function refresh(force = false) {
  checkOwner();
  const seq = ++reportSeq;
  setUsage(draft => { Object.assign(draft, { reportError: null }); });
  showReport();
  // The engine only probes allowances when forced; a first look must, or every card reads unavailable.
  void loadLimits(force);
  queueMicrotask(() => { if (usage.sessionsOpen) void loadSessions(); });
  const computers = online();
  if (unavailable() || !computers.length) {
    setUsage(draft => { Object.assign(draft, { reportError: offline(), reportLoading: false }); });
    return;
  }
  setUsage(draft => { Object.assign(draft, { reportLoading: true }); });
  const key = reportKey();
  const errors: string[] = [];
  await Promise.all(computers.map(async (computer) => {
    try {
      const report = await rpc.call<Overview>(OVERVIEW, { ...request(computer), forceRefresh: force });
      if (seq !== reportSeq) return;
      if (!report || !Array.isArray(report.groups)) throw new Error("Usage report could not be read. Refresh to try again.");
      const saved = cache.get(key) ?? new Map<string, Overview>();
      cache.set(key, saved.set(computer.id, report));
      showReport();
    } catch (error) {
      if (seq !== reportSeq) return;
      errors.push(failure(computer, error));
      setUsage(draft => { Object.assign(draft, { reportError: errors.join(" · ") }); });
    }
  }));
  if (seq === reportSeq) setUsage(draft => { Object.assign(draft, { reportLoading: false }); });
}

export async function loadSessions() {
  sessions.clear();
  await readSessions();
}

/** Reads on from every computer whose rows do not reach the end of the page. */
async function readSessions() {
  if (!usage.sessionsOpen) return;
  const seq = ++pageSeq;
  setUsage(draft => { Object.assign(draft, { pageError: null }); });
  const computers = online();
  if (unavailable() || !computers.length) {
    setUsage(draft => { Object.assign(draft, { pageError: offline(), pageLoading: false }); });
    return;
  }
  const end = usage.offset + SESSION_PAGE;
  setUsage(draft => { Object.assign(draft, { pageLoading: true }); });
  showSessions();
  await Promise.all(computers.map(async (computer) => {
    try {
      let read = sessions.get(computer.id);
      while (!read || (read.next !== null && read.rows.length < end)) {
        const page = await rpc.call<SessionsPage>(SESSIONS, { ...request(computer), offset: read?.next ?? 0, limit: SESSION_CHUNK });
        if (seq !== pageSeq) return;
        if (!page || !Array.isArray(page.rows)) throw new Error("Saved sessions could not be read. Retry to load them.");
        read = { rows: [...(read?.rows ?? []), ...page.rows], total: page.total, next: page.rows.length ? page.nextOffset : null };
        sessions.set(computer.id, read);
      }
      showSessions();
    } catch (error) {
      if (seq === pageSeq) setUsage(draft => { Object.assign(draft, { pageError: failure(computer, error) }); });
    }
  }));
  if (seq === pageSeq) setUsage(draft => { Object.assign(draft, { pageLoading: false }); });
}

async function loadLimits(force: boolean) {
  const seq = ++limitsSeq;
  setUsage(draft => { Object.assign(draft, { limitsError: null }); });
  if (accounts.size) showAccounts();
  const computers = online();
  if (unavailable() || !computers.length) {
    setUsage(draft => { Object.assign(draft, { limitsError: "Computer unavailable." }); });
    return;
  }
  await Promise.all(computers.map(async (computer) => {
    try {
      const snapshot = await rpc.call<AccountsSnapshot>(M.LIST_AGENT_ACCOUNTS, { forceUsage: force || !accounts.has(computer.id), manual: force, ...target(computer) });
      if (seq !== limitsSeq) return;
      accounts.set(computer.id, snapshot);
      showAccounts();
    } catch (error) {
      if (seq === limitsSeq) setUsage(draft => { Object.assign(draft, { limitsError: message(error) || "Usage limits are unavailable." }); });
    }
  }));
}

/** Tells every computer that is online, also those the report leaves out, what a model costs; null goes back to the
 * published price. Reads the reports again, as every one so far was estimated with the old price. Returns what went wrong. */
export async function setPrice(model: string, price: CustomPrice | null): Promise<string | null> {
  if (unavailable()) return offline();
  const failures = await Promise.all(accountComputers().filter((computer) => computer.online).map(async (computer) => {
    try {
      await rpc.call(SET_PRICE, { model, price, ...target(computer) });
      return [];
    } catch (error) {
      const old = error instanceof Error && unsupported(error);
      return [old ? t("usage-prices_outdated", "Update Zuse on { $computer } to set prices there.", { computer: computer.label }) : failure(computer, error)];
    }
  }));
  cache.clear();
  await refresh(false);
  return failures.flat().join(" · ") || null;
}

/** Which computers the totals cover, when there are several. */
export function coverage(): string | null {
  if (usageComputers().length < 2) return null;
  const read = usage.reports.map(({ computer }) => computer);
  if (!read.length) return null;
  const missing = shown().filter((computer) => !computer.online && !read.some(({ id }) => id === computer.id));
  return [read.length === 1 ? read[0]!.label : `${read.length} computers`, ...(missing.length ? [`Offline, not counted: ${missing.map(({ label }) => label).join(", ")}`] : [])].join(" · ");
}

export function setComputer(computer: string | null) {
  if (computer === usage.computer) return;
  setUsage(draft => { Object.assign(draft, { computer, report: null, page: null, offset: 0 }); });
  queueMicrotask(() => void refresh(false));
}

let queryTimer: ReturnType<typeof setTimeout> | undefined;
export function setQuery(value: string) {
  setUsage(draft => { Object.assign(draft, { query: value, offset: 0 }); });
  clearTimeout(queryTimer);
  queryTimer = setTimeout(() => void loadSessions(), 150);
}

/** Opening resets the view the way desktop does, keeping the period. */
export function open() {
  setUsage(draft => {
    // Another computer's numbers must not stand for all of them while those load.
    if (draft.computer !== null) draft.report = null;
    Object.assign(draft, {
      computer: null,
      projectScope: false,
      range: null,
      cost: true,
      contributor: 0,
      expanded: false,
      sessionsOpen: false,
      provider: null,
      sort: "tokens",
      query: "",
      offset: 0,
      page: null,
    });
  });
  queueMicrotask(() => void refresh(false));
}

export function setScope(project: boolean) {
  if (usage.projectScope === project || (project && !currentProject())) return;
  setUsage(draft => { Object.assign(draft, { projectScope: project, page: null, offset: 0 }); });
  queueMicrotask(() => void refresh(false));
}

export function setPeriod(period: Period) {
  setUsage(draft => { Object.assign(draft, { period, range: null, page: null, offset: 0 }); });
  queueMicrotask(() => void refresh(false));
}

export function viewDay(group: UsageGroup) {
  if (!group.startedAt) return;
  const since = group.startedAt;
  const until = group.endedAt ?? new Date(Date.parse(since) + 86_400_000).toISOString();
  setUsage(draft => { Object.assign(draft, { range: { since, until, label: group.label }, page: null, offset: 0 }); });
  queueMicrotask(() => void refresh(false));
}

export function clearDay() {
  setUsage(draft => { Object.assign(draft, { range: null, page: null, offset: 0 }); });
  queueMicrotask(() => void refresh(false));
}

export function toggleSessions() {
  setUsage(draft => { draft["sessionsOpen"] = !usage.sessionsOpen; });
  queueMicrotask(() => { if (usage.sessionsOpen) void loadSessions(); });
}

export function setProvider(provider: string | null) {
  setUsage(draft => { Object.assign(draft, { provider, offset: 0 }); });
  queueMicrotask(() => void loadSessions());
}

export function setSort(sort: SessionSort) {
  setUsage(draft => { Object.assign(draft, { sort, offset: 0 }); });
  queueMicrotask(() => void loadSessions());
}

export function setOffset(offset: number) {
  if (offset === usage.offset || usage.pageLoading) return;
  setUsage(draft => { Object.assign(draft, { offset }); });
  queueMicrotask(() => void readSessions());
}
