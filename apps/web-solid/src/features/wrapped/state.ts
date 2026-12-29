// Asks every computer for its year and this one for the story (crates/ui/src/wrapped/collect.rs).
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { state } from "@/core/store";
import { accountComputers } from "@/features/settings/usage/state";
import { createSignal } from "solid-js";
import { edition, type Story } from "./model";

const HIDDEN = "zuse.web.wrappedHidden.v1";
const readHidden = () => {
  try {
    return Number(localStorage.getItem(HIDDEN)) || null;
  } catch {
    return null;
  }
};
const [hidden, setHidden] = createSignal<number | null>(readHidden());
/** The year whose sidebar card was hidden. */
export { hidden };

export function hideCard() {
  const { year } = edition(new Date());
  setHidden(year);
  try {
    localStorage.setItem(HIDDEN, String(year));
  } catch {
    // Private browsing can block storage; this tab still keeps it hidden.
  }
}

/** The year on screen. */
const [told, setTold] = createSignal<number | null>(null);
export { told };

let returnFocus: HTMLElement | null = null;
export function openWrapped() {
  returnFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  setTold(edition(new Date()).year);
}
export function closeWrapped() {
  setTold(null);
  queueMicrotask(() => returnFocus?.isConnected && returnFocus.focus());
}

/** How long another computer may take. This one is always waited for: its first count may have a lot to read. */
const PATIENCE_MS = 60_000;

/** Rejects only when no computer could be counted; the ones that could not are named in the story. */
export async function loadStory(year: number): Promise<Story> {
  const timezone = Intl.DateTimeFormat().resolvedOptions().timeZone;
  const computers = accountComputers();
  const answers = await Promise.allSettled(computers.map(computer => {
    if (!computer.online) return Promise.reject(new Error(`${computer.label} is offline.`));
    if (!computer.id || computer.id === state.localDeviceId) return rpc.call(M.WRAPPED_YEAR, { year, timezone });
    return rpc.call(M.WRAPPED_YEAR, { year, timezone, targetDeviceId: computer.id }, { timeoutMs: PATIENCE_MS });
  }));
  const years = answers.flatMap(answer => (answer.status === "fulfilled" ? [answer.value] : []));
  const missing = computers.filter((_, index) => answers[index]!.status === "rejected").map(computer => computer.label);
  if (!years.length) throw answers.find(answer => answer.status === "rejected")?.reason ?? new Error("No computer is connected.");
  return rpc.call<Story>(M.WRAPPED_STORY, { year, years, missing });
}
