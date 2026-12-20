import { createSignal } from "solid-js";
import { state } from "./store";

export function experimentScope() {
  if (state.accountEpoch !== state.epoch) return null;
  const user = state.account?.user as { id?: string } | null | undefined;
  if (user) return user.id ? `user:${user.id}` : null;
  return state.localDeviceId ? `device:${state.localDeviceId}` : null;
}

const preferenceKey = () => {
  const scope = experimentScope();
  // The pre-rename key, so the opt-in survives the rename and works in older builds.
  return scope && `zuse.web.experimental.zappers:${scope}`;
};

const [revision, refresh] = createSignal(0);
const preferences = new Map<string, boolean>();
export function internsEnabled() {
  const key = preferenceKey();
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

export function setInternsEnabled(enabled: boolean) {
  const key = preferenceKey();
  if (!key) return;
  try {
    if (enabled) localStorage.setItem(key, "true");
    else localStorage.removeItem(key);
  } catch {
    // As with other view preferences, private browsing may allow only a tab-local change.
  }
  preferences.set(key, enabled);
  refresh(value => value + 1);
}

if (typeof window !== "undefined") window.addEventListener("storage", event => {
  if (event.key === null) preferences.clear();
  else if (!preferences.delete(event.key)) return;
  refresh(value => value + 1);
});
