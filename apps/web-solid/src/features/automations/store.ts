// The automations of this computer's engine. Reads repeat while the page is open.
import { rpc } from "@/core/connection";
import { state } from "@/core/store";
import { errorText } from "@/core/util";
import { friendlyError } from "@/features/interns/automations-model";
import { createStore, reconcile } from "solid-js";
import type { Automation, AutomationConfig, Capabilities, Run, Template } from "./model";

export const [automations, setAutomations] = createStore({
  rows: null as Automation[] | null,
  templates: null as Template[] | null,
  capabilities: {} as Capabilities,
  error: null as string | null,
  pending: {} as Record<string, boolean>,
});
export const failure = (error: unknown) => friendlyError(errorText(error));
export const automationCall = <T>(method: string, params: Record<string, unknown> = {}) =>
  rpc.call<T>(`automation.${method}`, state.localDeviceId ? { ...params, targetDeviceId: state.localDeviceId } : params);

export async function loadAutomations() {
  try {
    const rows = (await automationCall<Automation[]>("list")).filter(row => !/^(zapper|intern):/.test(row.config.projectId));
    // The engine lists by random ID; a stable name order keeps rows from jumping.
    rows.sort((a, b) => a.config.name.localeCompare(b.config.name) || a.id.localeCompare(b.id));
    setAutomations(draft => {
      if (draft.rows) reconcile(rows, "id")(draft.rows);
      else draft.rows = rows;
      draft.error = null;
    });
  } catch (error) {
    setAutomations(draft => { draft.error = failure(error); });
  }
  if (!automations.templates) {
    const templates = await automationCall<Template[]>("templates").catch(() => null);
    if (templates) setAutomations(draft => { draft.templates = templates; });
    const capabilities = await automationCall<Capabilities>("capabilities").catch(() => null);
    if (capabilities) setAutomations(draft => { draft.capabilities = capabilities; });
  }
}
/** Run one change of a row and read the list again. Throws what went wrong. */
export async function change(id: string, work: () => Promise<unknown>) {
  if (automations.pending[id]) return;
  setAutomations(draft => { draft.pending[id] = true; });
  try { await work(); }
  finally {
    await loadAutomations();
    setAutomations(draft => { delete draft.pending[id]; });
  }
}
export const saveAutomation = (config: AutomationConfig, old?: Automation) =>
  automationCall<Automation>("save", old ? { id: old.id, expectedRevision: old.revision, config } : { config });
export const readRuns = (id: string) => automationCall<Run[]>("runs", { id, limit: 50 });
