// How budgets read, and what a change to them sends. The engine and the cloud own the arithmetic
// (crates/protocol/src/budget.rs); amounts are millionths of a dollar.
export type AtLimit = "notify" | "pause";
export type BudgetScope = "workspace" | "member" | "intern";
export interface BudgetRow {
  scope: BudgetScope;
  id?: string;
  name?: string;
  spentMicros: number;
  limitMicros?: number;
  /** The most this level can reach while the workspace has less left. */
  cappedMicros?: number;
  atLimit: AtLimit;
}
export interface BudgetNotice { id: string; scope: BudgetScope; spentMicros: number; limitMicros: number; reached: boolean; paused: boolean }
export interface BudgetStatus {
  revision: number;
  month: string;
  resetsAt: number;
  canEdit: boolean;
  /** No shared workspace: the budget covers this computer. */
  local?: boolean;
  workspace: BudgetRow;
  members: BudgetRow[];
  membershipId?: string;
  interns: BudgetRow[];
  partial?: boolean;
  notice?: BudgetNotice;
}
export interface MemberBudget { membershipId: string; limitMicros: number; atLimit: AtLimit }
export interface BudgetsUpdate { expectedRevision: number; workspace: { limitMicros: number; atLimit: AtLimit } | null; members: MemberBudget[] }

const MICROS = 1_000_000;
const MAX_MICROS = 1_000_000 * MICROS;
const money = (micros: number, locale: string, digits: number) => new Intl.NumberFormat(locale, { style: "currency", currency: "USD", currencyDisplay: "narrowSymbol", minimumFractionDigits: digits, maximumFractionDigits: digits }).format(micros / MICROS);
export const spent = (micros: number, locale = "en-US") => money(micros, locale, 2);
/** A chosen amount, without cents nobody typed. */
export const amount = (micros: number, locale = "en-US") => money(micros, locale, micros % MICROS ? 2 : 0);
/** `null` is no budget, `undefined` isn't an amount. */
export function parseAmount(text: string): number | null | undefined {
  const value = text.trim().replace(/^\$/, "").replace(/,/g, "");
  if (!value) return null;
  if (!/^(\d+(\.\d{0,2})?|\.\d{1,2})$/.test(value)) return undefined;
  const micros = Math.round(Number(value) * 100) * 10_000;
  return micros <= MAX_MICROS ? micros : undefined;
}
export const asText = (micros: number | null | undefined) => (typeof micros === "number" ? String(micros / MICROS) : "");

export function readStatus(value: unknown): BudgetStatus | null {
  const status = value as Partial<BudgetStatus> | null;
  if (!status || typeof status.revision !== "number" || !status.workspace) return null;
  return { ...status, members: status.members ?? [], interns: status.interns ?? [] } as BudgetStatus;
}
const limited = (row: BudgetRow) => typeof row.limitMicros === "number";
export const reached = (row: BudgetRow) => limited(row) && row.spentMicros >= row.limitMicros!;
export const paused = (row: BudgetRow) => reached(row) && row.atLimit === "pause";
export const nearLimit = (row: BudgetRow) => limited(row) && row.spentMicros * 100 >= row.limitMicros! * 80;
export const fraction = (row: BudgetRow) => (!limited(row) ? 0 : row.limitMicros ? Math.min(1, row.spentMicros / row.limitMicros) : 1);
export const anyBudget = (status: BudgetStatus) => limited(status.workspace) || status.members.some(limited);

/** The language a page speaks; Usage is translated, the rest is English. */
export interface Copy { locale: string; t: (id: string, fallback: string, args?: Record<string, string>) => string }
const ENGLISH: Copy = { locale: "en-US", t: (_, text, args) => text.replace(/\{ \$(\w+) \}/g, (_match, name: string) => args?.[name] ?? "") };

export interface Row { key: string; name: string; detail: string; row: BudgetRow }
/** What Usage lists: the workspace, the caller, then the rest by spend. Nothing without a budget. */
export function usageRows(status: BudgetStatus | null, internName: (id: string) => string | undefined, copy = ENGLISH): Row[] {
  if (!status) return [];
  const { t } = copy;
  const rows: Row[] = [];
  if (anyBudget(status)) {
    if (limited(status.workspace)) rows.push({ key: "workspace", name: status.local ? t("usage-usage_dashboard_budgets_this_computer", "This computer") : t("usage-usage_dashboard_budgets_workspace", "Workspace"), detail: detail(status.workspace, status, copy), row: status.workspace });
    const mine = (row: BudgetRow) => !!row.id && row.id === status.membershipId;
    const members = [...status.members].filter(row => limited(row) || (mine(row) && !status.canEdit) || (status.canEdit && row.spentMicros > 0));
    members.sort((a, b) => Number(mine(b)) - Number(mine(a)) || b.spentMicros - a.spentMicros);
    for (const row of members) rows.push({ key: row.id!, name: mine(row) ? t("usage-usage_dashboard_budgets_you", "You") : (row.name ?? "Member"), detail: detail(row, status, copy), row });
  }
  for (const row of status.interns) {
    const name = internName(row.id!);
    if (name) rows.push({ key: `intern:${row.id}`, name, detail: detail(row, status, copy), row });
  }
  return rows;
}
export const resetDay = (status: BudgetStatus, locale = "en-US") => new Date(status.resetsAt).toLocaleDateString(locale, { month: "long", day: "numeric", timeZone: "UTC" });

/** One line under a name: what happens at the limit, or why it is lower than it says. */
export function detail(row: BudgetRow, status: BudgetStatus, { t, locale } = ENGLISH): string {
  if (!limited(row)) return t("usage-usage_dashboard_budgets_none", "No member budget");
  if (paused(row)) return row.scope === "intern" ? t("usage-usage_dashboard_budgets_paused_day", "New work is paused until tomorrow") : t("usage-usage_dashboard_budgets_paused", "New work is paused until { $date }", { date: resetDay(status, locale) });
  if (typeof row.cappedMicros === "number") return t("usage-usage_dashboard_budgets_left", "Workspace budget leaves { $amount }", { amount: spent(Math.max(0, row.cappedMicros - row.spentMicros), locale) });
  if (reached(row)) return t("usage-usage_dashboard_budgets_over", "Over budget. Work continues");
  return row.atLimit === "pause" ? t("usage-usage_dashboard_budgets_pauses", "Pauses new work at the limit") : t("usage-usage_dashboard_budgets_notifies", "Notifies at the limit");
}

const NAMES: Record<BudgetScope, string> = { workspace: "Workspace budget", member: "Your budget", intern: "Daily limit" };
/** The composer's one notice: 80% and a passed notify-only budget can be dismissed; a pause explains why nothing starts.
 * A computer keeps new messages in the queue; the cloud refuses them. */
export function noticeCopy(status: BudgetStatus, cloud = false): { title: string; subtitle: string } | null {
  const notice = status.notice;
  if (!notice) return null;
  const name = notice.scope === "workspace" && status.local ? "Monthly budget" : NAMES[notice.scope];
  const used = `${spent(notice.spentMicros)} of ${amount(notice.limitMicros)}`;
  if (!notice.reached) return { title: `${name} is ${Math.min(99, Math.floor((notice.spentMicros / notice.limitMicros) * 100))}% used`, subtitle: `${used} this month.` };
  if (!notice.paused) return { title: `${name} reached`, subtitle: `${used} this month. Work continues.` };
  const held = `${cloud ? "No new messages" : "New messages wait"} until ${resetDay(status)}`;
  return { title: `${name} reached`, subtitle: `${used}. ${held}${status.canEdit ? "" : " or an admin raises it"}.` };
}

const memberBudgets = (status: BudgetStatus): MemberBudget[] =>
  status.members.filter(limited).map(row => ({ membershipId: row.id!, limitMicros: row.limitMicros!, atLimit: row.atLimit }));
export const withWorkspace = (status: BudgetStatus, limitMicros: number | null, atLimit: AtLimit): BudgetsUpdate =>
  ({ expectedRevision: status.revision, workspace: limitMicros === null ? null : { limitMicros, atLimit }, members: memberBudgets(status) });
export function withMember(status: BudgetStatus, membershipId: string, limitMicros: number | null, atLimit: AtLimit): BudgetsUpdate {
  const { workspace, members } = withWorkspace(status, status.workspace.limitMicros ?? null, status.workspace.atLimit);
  const rest = members.filter(row => row.membershipId !== membershipId);
  return { expectedRevision: status.revision, workspace, members: limitMicros === null ? rest : [...rest, { membershipId, limitMicros, atLimit }] };
}
/** Said while typing a member budget the workspace can't cover. */
export function overWorkspace(status: BudgetStatus, limitMicros: number | null | undefined): string | null {
  const above = status.workspace;
  if (typeof limitMicros !== "number" || !limited(above) || above.atLimit !== "pause" || limitMicros <= above.limitMicros!) return null;
  return `The workspace budget is ${amount(above.limitMicros!)}, so work stops there first.`;
}
