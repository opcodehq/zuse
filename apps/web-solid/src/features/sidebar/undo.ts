import { registerShortcut } from "@/core/keys";
import { inComputerFrame } from "@/features/connection/multi/model";
import { toast, dismissToast } from "@/ui/primitives";
import { createSignal } from "solid-js";
import { UndoSlot } from "./undo-slot";

const slot = new UndoSlot();
/** Opening time of the open Undo window, 0 when none is open. Other windows match their Undo request against it. */
export const [undoToken, setUndoToken] = createSignal(0);
let toastId: number | undefined;
let lastToken = 0;
export function clearSidebarUndo() {
  slot.clear();
  setUndoToken(0);
  if (toastId !== undefined) dismissToast(toastId);
}
/** End the Undo window if `token` still names it. The shell calls this when the Undo toast of a computer frame closes. */
export function closeSidebarUndo(token: number) {
  if (undoToken() === token) clearSidebarUndo();
}
export function undoSidebarAction() {
  const run = slot.take();
  clearSidebarUndo();
  run?.();
}
/**
 * Open the Undo window for the latest sidebar action. A toast owns the window: its countdown pauses on hover,
 * and closing it ends the Undo. A computer frame shows no toast; the shell shows it and calls closeSidebarUndo.
 */
export function rememberSidebarUndo(message: string, run: () => void, valid: () => boolean) {
  clearSidebarUndo();
  slot.remember(() => { if (valid()) run(); });
  lastToken = Math.max(Date.now(), lastToken + 1);
  setUndoToken(lastToken);
  if (inComputerFrame()) return;
  const id = toast(message, "default", { label: "Undo", run: undoSidebarAction }, 5000, () => { if (toastId === id) { toastId = undefined; clearSidebarUndo(); } });
  toastId = id;
}
registerShortcut({ keys: "mod+z", label: "Undo sidebar action", inInputs: true, when: () => slot.available(), run: undoSidebarAction });

// Undo the sidebar action before text edits while its Undo window is open.
if (typeof window !== "undefined") window.addEventListener("keydown", event => {
  const mod = /Mac|iPhone|iPad/.test(navigator.platform) ? event.metaKey : event.ctrlKey;
  const bridged = inComputerFrame() || !!document.querySelector('.mc-shell[data-multi="true"]');
  if (!bridged && mod && !event.altKey && !event.shiftKey && event.key.toLowerCase() === "z" && slot.available()) {
    event.preventDefault();
    event.stopImmediatePropagation();
    undoSidebarAction();
  }
}, true);
