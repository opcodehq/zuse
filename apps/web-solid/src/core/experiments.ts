import { createSignal } from "solid-js";
import { state } from "./store";

export function experimentScope() {
  if (state.accountEpoch !== state.epoch) return null;
  const user = state.account?.user as { id?: string } | null | undefined;
  if (user) return user.id ? `user:${user.id}` : null;
  return state.localDeviceId ? `device:${state.localDeviceId}` : null;
}

// `zappers` is the pre-rename name, so the opt-in survives the rename and works in older builds.
type Experiment = "zappers" | "lead";
const preferenceKey = (experiment: Experiment) => {
  const scope = experimentScope();
  return scope && `zuse.web.experimental.${experiment}:${scope}`;
};

const [revision, refresh] = createSignal(0);
const preferences = new Map<string, boolean>();
function enabled(experiment: Experiment) {
  const key = preferenceKey(experiment);
  if (!key) return false;
  revision();
  if (!preferences.has(key)) {
    try {
      preferences.set(key, localStorage.getItem(key) === "true");
    } catch {
      preferences.set(key, false);
    }
  }
  return preferences.get(key)!;
}

function setEnabled(experiment: Experiment, on: boolean) {
  const key = preferenceKey(experiment);
  if (!key) return;
  try {
    if (on) localStorage.setItem(key, "true");
    else localStorage.removeItem(key);
  } catch {
    // As with other view preferences, private browsing may allow only a tab-local change.
  }
  preferences.set(key, on);
  refresh(value => value + 1);
}

export const internsEnabled = () => enabled("zappers");
/** The lead is an Intern, so it needs both. */
export const leadEnabled = () => internsEnabled() && enabled("lead");
export function setInternsEnabled(on: boolean) {
  setEnabled("zappers", on);
  if (!on) setEnabled("lead", false);
}
export function setLeadEnabled(on: boolean) {
  if (on) setEnabled("zappers", true);
  setEnabled("lead", on);
}

if (typeof window !== "undefined") window.addEventListener("storage", event => {
  if (event.key === null) preferences.clear();
  else if (!preferences.delete(event.key)) return;
  refresh(value => value + 1);
});
