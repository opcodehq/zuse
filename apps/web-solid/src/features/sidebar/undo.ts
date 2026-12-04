import { registerShortcut } from "@/core/keys";
import { toast, dismissToast } from "@/ui/primitives";
import { createSignal } from "solid-js";
import { UndoSlot } from "./undo-slot";

const slot = new UndoSlot();
export const [undoExpires, setUndoExpires] = createSignal(0);
let toastId: number | undefined;
export function clearSidebarUndo() {
  slot.clear();
  setUndoExpires(0);
  if (toastId !== undefined) dismissToast(toastId);
}
export function undoSidebarAction() {
  const run = slot.take(Date.now());
  clearSidebarUndo();
  run?.();
}
export function rememberSidebarUndo(message: string, run: () => void, valid: () => boolean) {
  clearSidebarUndo();
  slot.remember(Date.now(), () => { if (valid()) run(); });
  setUndoExpires(Date.now() + 5000);
  if (!(typeof window !== "undefined" && window.parent !== window && new URL(location.href).searchParams.has("computer-frame"))) toastId = toast(message, "default", { label: "Undo", run: undoSidebarAction }, 5000);
  setTimeout(() => { if (!slot.available(Date.now())) clearSidebarUndo(); }, 5000);
}
registerShortcut({ keys: "mod+z", label: "Undo sidebar action", inInputs: true, when: () => slot.available(Date.now()), run: undoSidebarAction });

// A live sidebar inverse takes priority over the focused editor's local text history.
if (typeof window !== "undefined") window.addEventListener("keydown", event => {
  const mod = /Mac|iPhone|iPad/.test(navigator.platform) ? event.metaKey : event.ctrlKey;
  const bridged = (window.parent !== window && new URL(location.href).searchParams.has("computer-frame")) || !!document.querySelector('.mc-shell[data-multi="true"]');
  if (!bridged && mod && !event.altKey && !event.shiftKey && event.key.toLowerCase() === "z" && slot.available(Date.now())) {
    event.preventDefault();
    event.stopImmediatePropagation();
    undoSidebarAction();
  }
}, true);
