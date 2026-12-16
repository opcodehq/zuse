// The server's own record of the open cloud chat's computer, read while it starts.
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { preparationProgress, rejectedStart, type PreparationStatus } from "@/features/composer/cloudPreparation";
import { createEffect, createRoot, createStore } from "solid-js";
import { view } from "@/core/view";
import { bound, boundReply, errorText, newId, owner, ownerKey } from "../account";
import { cloud, loadWorkspaces } from "./state";

interface TaskStatus { workspaceId: string; status: PreparationStatus | null; late: boolean; retrying: boolean; error: string | null }
const empty = (workspaceId = ""): TaskStatus => ({ workspaceId, status: null, late: false, retrying: false, error: null });
const [task, setTask] = createStore<TaskStatus>(empty());
export { task };
const POLL = 2000;
/** A computer that isn't ready by now won't be soon. */
const READY_DEADLINE = 20 * 60_000;
export const NOT_STARTED = "The computer didn't start in time. Retry to check it again.";

let run = 0;
let timer: ReturnType<typeof setTimeout> | undefined;
function watch(workspaceId: string) {
  const mine = ++run;
  const who = owner();
  clearTimeout(timer);
  if (!who || !workspaceId) return;
  const since = Date.now();
  const current = () => mine === run && ownerKey(owner()) === ownerKey(who);
  const read = async () => {
    let starting = true;
    try {
      const reply = await rpc.call<{ workspace?: PreparationStatus & { workspaceId?: string } }>(M.CLOUD_WORKSPACE, bound(who, { workspaceId }));
      if (!current()) return;
      if (boundReply(reply, who) && reply.workspace) {
        const status = reply.workspace;
        setTask(draft => { draft.status = structuredClone(status); });
        const progress = preparationProgress(status);
        starting = progress.visible && !progress.failed;
      }
    } catch { /* The next read tries again. */ }
    if (!current() || !starting) return;
    if (Date.now() - since > READY_DEADLINE) return void setTask(draft => { draft.late = true; });
    timer = setTimeout(() => void read(), POLL);
  };
  void read();
}
export function recheck() {
  setTask(draft => { Object.assign(draft, { late: false, error: null }); });
  watch(task.workspaceId);
  void loadWorkspaces();
}

// One command per rejected start, so an uncertain answer is asked for again and never starts two computers.
const commands = new Map<string, string>();
export async function retryStart() {
  const who = owner();
  const { workspaceId } = task;
  const operationId = task.status && rejectedStart(task.status);
  if (!who || !operationId || task.retrying) return;
  const commandId = commands.get(operationId) ?? newId();
  commands.set(operationId, commandId);
  setTask(draft => { Object.assign(draft, { retrying: true, error: null }); });
  let error: string | null = null;
  try { await rpc.call(M.CLOUD_ALLOCATION_RETRY, bound(who, { workspaceId, operationId, commandId })); commands.delete(operationId); } catch (cause) { error = errorText(cause); }
  if (task.workspaceId !== workspaceId) return;
  setTask(draft => { Object.assign(draft, { retrying: false, error }); });
  if (!error) recheck();
}

createRoot(() => {
  createEffect(() => {
    const id = view.route.kind === "cloudTask" ? view.route.workspaceId : "";
    // The chat list learns of a pause, a wake or a failure first.
    return `${id}|${ownerKey(owner())}|${cloud.workspaces.rows.find(row => row.workspaceId === id)?.state ?? ""}`;
  }, key => {
    const id = key.split("|")[0]!;
    if (task.workspaceId !== id) setTask(draft => { Object.assign(draft, empty(id)); });
    watch(id);
  });
});
