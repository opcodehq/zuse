// The audit log of the open workspace: filters, pages and the export.
import { M } from "@/core/methods";
import { owner, ownerKey } from "@/features/plugins-cloud/account";
import { saveBlob } from "@/features/export/save";
import { createEffect, createRoot, createStore } from "solid-js";
import { auditQuery, type AuditEntry, type AuditFilter, type AuditPage } from "./security-model";
import { call, currentWorkspaceName } from "./state";

const initial = () => ({
  entries: [] as AuditEntry[], next: null as string | null, groups: [] as { id: string; label: string }[], retentionDays: 365,
  loaded: false, loading: false, exporting: false, error: null as string | null,
  filter: { actor: "", action: "", days: 30 } as AuditFilter,
});
const [audit, setAudit] = createStore(initial());
export { audit };
/** Replies to an older filter are dropped. */
let asked = 0;

createRoot(() => {
  createEffect(() => ownerKey(owner()), () => { asked++; setAudit(draft => { Object.assign(draft, initial()); }); });
});

export async function loadAudit(more = false) {
  const who = owner();
  if (!who?.organizationId || (more && (audit.loading || !audit.next))) return;
  const mine = ++asked;
  const before = more ? { before: audit.next } : {};
  setAudit(draft => { Object.assign(draft, { loading: true, error: null }); });
  const result = await call<AuditPage>(M.CLOUD_WORKSPACE_AUDIT, { ...auditQuery(audit.filter), ...before, limit: 50 }, who);
  if (!result || mine !== asked) return;
  setAudit(draft => {
    draft.loading = false;
    if ("error" in result) { draft.error = result.error; return; }
    const page = result.value;
    Object.assign(draft, {
      loaded: true, entries: more ? [...draft.entries, ...page.events] : page.events, next: page.nextCursor,
      groups: page.groups ?? draft.groups, retentionDays: page.retentionDays ?? draft.retentionDays,
    });
  });
}

export async function filterAudit(change: Partial<AuditFilter>) {
  setAudit(draft => { Object.assign(draft.filter, change); });
  await Promise.resolve();
  return loadAudit();
}

/** Everything that matches the filters, as one CSV file. */
export async function exportAudit(): Promise<boolean> {
  const who = owner();
  if (!who?.organizationId || audit.exporting) return false;
  const query = auditQuery(audit.filter), name = currentWorkspaceName();
  setAudit(draft => { Object.assign(draft, { exporting: true, error: null }); });
  const parts: string[] = [];
  let before: string | null = null;
  do {
    const result: Awaited<ReturnType<typeof call<{ csv: string; nextCursor: string | null }>>> = await call(M.CLOUD_WORKSPACE_AUDIT_EXPORT, before === null ? query : { ...query, before }, who);
    if (!result) return false;
    if ("error" in result) { setAudit(draft => { Object.assign(draft, { exporting: false, error: result.error }); }); return false; }
    parts.push(result.value.csv);
    before = result.value.nextCursor;
  } while (before !== null);
  setAudit(draft => { draft.exporting = false; });
  const slug = name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "") || "workspace";
  saveBlob(`${slug}-audit-log-${new Date().toISOString().slice(0, 10)}.csv`, new Blob(parts, { type: "text/csv;charset=utf-8" }));
  return true;
}
