// The questions asked before an Intern goes: deleting it, or archiving it with its threads.
import { Show } from "solid-js";
import { openChat, view } from "@/core/view";
import type { Intern } from "@/core/intern-types";
import { Button, Dialog } from "@/ui/primitives";
import { clearCloudInternError, cloudInterns, computerOf, deleteCloudIntern } from "./cloud";
import { command, commandState, selectedIntern } from "./state";

export type Removal = "delete" | "archive";

/** Resolves true once the Intern is gone; a failure stays in the shared alert. */
export async function removeIntern(intern: Intern, kind: Removal): Promise<boolean> {
  const open = selectedIntern()?.id === intern.id || (view.route.kind === "interns" && view.route.internId === intern.id);
  // A cloud Intern goes with its computer, so the service deletes both.
  if (kind === "delete" && computerOf(intern.id) !== null) {
    if (!(await deleteCloudIntern(intern.id))) return false;
  } else {
    try {
      await command(intern.id, kind === "delete" ? { type: "delete" } : { type: "setStatus", status: "archived" });
    } catch {
      return false;
    }
  }
  if (open) openChat(null);
  return true;
}
export const removalNote = (intern: Intern, kind: Removal) =>
  kind === "archive" ? "The Intern and its threads are archived."
    : computerOf(intern.id) !== null ? "Its cloud computer is deleted with it."
      : `“${intern.config.name}” stops and is removed. Its threads, documents and repository files are kept.`;

export function RemoveIntern(props: { intern: Intern; kind: Removal; onClose: () => void }) {
  const close = () => { clearCloudInternError(); props.onClose(); };
  const busy = () => commandState.busy || !!cloudInterns.deleting;
  const title = () => (props.kind === "delete" ? "Delete Intern?" : "Archive Intern?");
  const run = async () => { if (await removeIntern(props.intern, props.kind)) props.onClose(); };
  return (
    <Dialog open title={title()} description={removalNote(props.intern, props.kind)} onOpenChange={open => { if (!open) close(); }}
      footer={<>
        <Button onClick={close}>Cancel</Button>
        <Button variant="danger" disabled={busy()} onClick={() => void run()}>{cloudInterns.deleting ? "Deleting…" : props.kind === "delete" ? "Delete Intern" : "Archive Intern"}</Button>
      </>}>
      <Show when={cloudInterns.deleteError ?? commandState.error}>{text => <p class="zp-error" role="alert">{text()}</p>}</Show>
    </Dialog>
  );
}
