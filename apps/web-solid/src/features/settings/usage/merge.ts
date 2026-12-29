// Several computers' usage as one report: the web side of Overview::merge (crates/protocol/src/usage.rs) and
// crates/viewport/src/usage_dashboard/computers.rs. Pure, so the arithmetic is testable without a connection.
import type { AccountsSnapshot, AgentAccount } from "../data";
import type { CostStatus, Overview, SessionSort, SessionsPage, SourceStatus, Summary, UsageGroup } from "./state";

export const SESSION_PAGE = 10;

export interface UsageComputer {
  id: string;
  label: string;
  /** Offline computers are not asked. */
  online: boolean;
  /** The current project's id on this computer, if it has the project. */
  project: string | null;
}
/** The sessions read from one computer so far, in the listed order. */
export interface SessionRows {
  rows: UsageGroup[];
  total: number;
  next: number | null;
}

const total = (s: Summary) => s.inputTokens + s.outputTokens + s.cacheReadTokens + s.cacheCreationTokens + s.reasoningTokens;

/** Adds `b`; records without a cost leave the sum partial, never zero. */
export function addSummary(a: Summary, b: Summary): Summary {
  const costStatus: CostStatus = b.recordCount === 0 ? a.costStatus : a.recordCount === 0 || a.costStatus === b.costStatus ? b.costStatus : "partial";
  return {
    inputTokens: a.inputTokens + b.inputTokens,
    outputTokens: a.outputTokens + b.outputTokens,
    cacheReadTokens: a.cacheReadTokens + b.cacheReadTokens,
    cacheCreationTokens: a.cacheCreationTokens + b.cacheCreationTokens,
    reasoningTokens: a.reasoningTokens + b.reasoningTokens,
    costUsd: a.costUsd == null && b.costUsd == null ? null : (a.costUsd ?? 0) + (b.costUsd ?? 0),
    costStatus,
    recordCount: a.recordCount + b.recordCount,
    possibleDuplicateCount: a.possibleDuplicateCount + b.possibleDuplicateCount,
  };
}

const outer = (a: string | null, b: string | null, later: boolean) => {
  if (!a || !b) return a ?? b;
  return Date.parse(a) > Date.parse(b) === later ? a : b;
};

function mergeGroups(groups: UsageGroup[]): UsageGroup[] {
  const merged = new Map<string, UsageGroup>();
  for (const group of groups) {
    const known = merged.get(group.key);
    merged.set(group.key, known
      ? {
          ...known,
          ...addSummary(known, group),
          startedAt: outer(known.startedAt, group.startedAt, false),
          endedAt: outer(known.endedAt, group.endedAt, true),
          sourceIds: [...new Set([...known.sourceIds, ...group.sourceIds])],
        }
      : group);
  }
  return [...merged.values()].sort((a, b) => (a.key < b.key ? -1 : a.key > b.key ? 1 : 0));
}

/** One report over several computers, whose records are taken as disjoint. */
export function mergeOverviews(reports: { id: string; report: Overview }[]): Overview | null {
  const first = reports[0]?.report;
  if (!first) return null;
  if (reports.length === 1) return first;
  const rows = (pick: (report: Overview) => UsageGroup[]) => mergeGroups(reports.flatMap(({ report }) => pick(report)));
  // Projects are keyed by their folder, which differs between computers. They are matched by name, unless a
  // computer has several of that name.
  const sharedNames = new Set<string>();
  for (const { report } of reports) {
    for (const projects of [report.byProject, report.previousByProject]) {
      const seen = new Set<string>();
      for (const { label } of projects) {
        if (seen.has(label)) sharedNames.add(label);
        seen.add(label);
      }
    }
  }
  const projects = (pick: (report: Overview) => UsageGroup[]) =>
    mergeGroups(reports.flatMap(({ id, report }) => pick(report).map((project) => ({ ...project, key: sharedNames.has(project.label) ? `${id}:${project.key}` : project.label }))));
  const sources = new Map<string, SourceStatus>();
  for (const { report } of reports) {
    for (const source of report.sources) {
      const known = sources.get(source.id);
      sources.set(source.id, known
        ? { ...known, detected: known.detected || source.detected, recordCount: known.recordCount + source.recordCount, paths: [...known.paths, ...source.paths], warning: known.warning ?? source.warning }
        : source);
    }
  }
  const previous = reports.flatMap(({ report }) => (report.previousSummary ? [report.previousSummary] : []));
  // The first computer decides when they disagree.
  const priced = reports.flatMap(({ report }) => (report.customPrices ? [report.customPrices] : []));
  const previousSessions = reports.flatMap(({ report }) => (report.previousSessionCount == null ? [] : [report.previousSessionCount]));
  return {
    bucket: first.bucket,
    generatedAt: reports.map(({ report }) => report.generatedAt).reduce((a, b) => (Date.parse(a) <= Date.parse(b) ? a : b)),
    summary: reports.map(({ report }) => report.summary).reduce(addSummary),
    sessionCount: reports.reduce((sum, { report }) => sum + report.sessionCount, 0),
    previousSummary: previous.length ? previous.reduce(addSummary) : null,
    previousSessionCount: previousSessions.length ? previousSessions.reduce((a, b) => a + b) : null,
    groups: rows((r) => r.groups),
    bySource: rows((r) => r.bySource),
    byModel: rows((r) => r.byModel),
    byProject: projects((r) => r.byProject),
    previousBySource: rows((r) => r.previousBySource),
    previousByModel: rows((r) => r.previousByModel),
    previousByProject: projects((r) => r.previousByProject),
    sources: [...sources.values()],
    customPrices: priced.length ? Object.assign({}, ...priced.reverse()) : null,
  };
}

/** One list over every computer's sessions, cut to a page. */
export function mergeSessions(computers: { label: string; sessions: SessionRows }[], sort: SessionSort, offset: number): SessionsPage {
  const at = (g: UsageGroup) => (g.endedAt ? Date.parse(g.endedAt) : -Infinity);
  const value = sort === "cost" ? (g: UsageGroup) => g.costUsd ?? 0 : sort === "last-active" ? at : total;
  const rows = computers
    .flatMap(({ label, sessions }) => (computers.length > 1 ? sessions.rows.map((row) => ({ ...row, label: `${label} · ${row.label}` })) : sessions.rows))
    .sort((a, b) => {
      const [x, y] = [value(a), value(b)];
      return x === y ? (a.key < b.key ? -1 : a.key > b.key ? 1 : 0) : y > x ? 1 : -1;
    });
  const count = computers.reduce((sum, { sessions }) => sum + sessions.total, 0);
  const end = Math.min(offset + SESSION_PAGE, count);
  return { rows: rows.slice(offset, offset + SESSION_PAGE), total: count, nextOffset: end < count ? end : null };
}

/** Every computer's accounts; one signed in on several is listed once, with its newest limits. */
export function mergeAccounts(snapshots: AccountsSnapshot[]): AccountsSnapshot {
  const accounts: AgentAccount[] = [];
  const newer = (a: AgentAccount, b: AgentAccount) => {
    const [x, y] = [!!a.usageWindows?.length, !!b.usageWindows?.length];
    return x === y ? (a.usageFetchedAt ?? 0) > (b.usageFetchedAt ?? 0) : x;
  };
  for (const snapshot of snapshots) {
    const earlier = accounts.length;
    for (const account of snapshot.accounts) {
      // An agent with nothing active is not in use on that computer.
      if (!snapshot.accounts.some((other) => other.harness === account.harness && other.active)) continue;
      const email = account.email?.toLowerCase();
      const at = email
        ? accounts.findIndex((known, i) => i < earlier && known.harness === account.harness && known.provider === account.provider && known.organization === account.organization && known.email?.toLowerCase() === email)
        : -1;
      const known = accounts[at];
      if (known) accounts[at] = { ...(newer(account, known) ? account : known), active: known.active || account.active };
      else accounts.push(account);
    }
  }
  return { accounts, warnings: snapshots.flatMap((snapshot) => snapshot.warnings) };
}
