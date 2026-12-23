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
const cents = new Intl.NumberFormat("en-US", { style: "currency", currency: "USD" });
const whole = new Intl.NumberFormat("en-US", { style: "currency", currency: "USD", maximumFractionDigits: 0 });
export const spent = (micros: number) => cents.format(micros / MICROS);
/** A chosen amount, without cents nobody typed. */
export const amount = (micros: number) => (micros % MICROS ? cents : whole).format(micros / MICROS);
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

export interface Row { key: string; name: string; detail: string; row: BudgetRow }
/** What Usage lists: the workspace, the caller, then the rest by spend. Nothing without a budget. */
export function usageRows(status: BudgetStatus | null, internName: (id: string) => string | undefined): Row[] {
  if (!status) return [];
  const rows: Row[] = [];
  if (anyBudget(status)) {
    if (limited(status.workspace)) rows.push({ key: "workspace", name: status.local ? "This computer" : "Workspace", detail: detail(status.workspace, status), row: status.workspace });
    const mine = (row: BudgetRow) => !!row.id && row.id === status.membershipId;
    const members = [...status.members].filter(row => limited(row) || (mine(row) && !status.canEdit) || (status.canEdit && row.spentMicros > 0));
    members.sort((a, b) => Number(mine(b)) - Number(mine(a)) || b.spentMicros - a.spentMicros);
    for (const row of members) rows.push({ key: row.id!, name: mine(row) ? "You" : (row.name ?? "Member"), detail: detail(row, status), row });
  }
  for (const row of status.interns) {
    const name = internName(row.id!);
    if (name) rows.push({ key: `intern:${row.id}`, name, detail: detail(row, status), row });
  }
  return rows;
}
export const resetDay = (status: BudgetStatus) => new Date(status.resetsAt).toLocaleDateString("en-US", { month: "long", day: "numeric", timeZone: "UTC" });

/** One line under a name: what happens at the limit, or why it is lower than it says. */
export function detail(row: BudgetRow, status: BudgetStatus): string {
  if (!limited(row)) return "No budget of their own";
  if (paused(row)) return `New work is paused until ${row.scope === "intern" ? "tomorrow" : resetDay(status)}`;
  if (typeof row.cappedMicros === "number") return `Stops at ${spent(row.cappedMicros)}, where the workspace budget ends`;
  if (reached(row)) return "Over budget. Work continues";
  return row.atLimit === "pause" ? "Pauses new work at the limit" : "Notifies at the limit";
}

const NAMES: Record<BudgetScope, string> = { workspace: "Workspace budget", member: "Your budget", intern: "Daily limit" };
/** The composer's one notice: 80% and a passed notify-only budget can be dismissed; a pause explains why nothing starts. */
export function noticeCopy(status: BudgetStatus): { title: string; subtitle: string } | null {
  const notice = status.notice;
  if (!notice) return null;
  const name = notice.scope === "workspace" && status.local ? "Monthly budget" : NAMES[notice.scope];
  const used = `${spent(notice.spentMicros)} of ${amount(notice.limitMicros)}`;
  if (!notice.reached) return { title: `${name} is ${Math.min(99, Math.floor((notice.spentMicros / notice.limitMicros) * 100))}% used`, subtitle: `${used} this month.` };
  if (!notice.paused) return { title: `${name} reached`, subtitle: `${used} this month. Work continues.` };
  const next = status.canEdit ? `New messages wait until you raise it or ${resetDay(status)}.` : `New messages wait. Ask a workspace owner or admin to raise it, or wait until ${resetDay(status)}.`;
  return { title: `${name} reached`, subtitle: `${used} this month. ${next}` };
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
