// Whether the engine keeps its computer awake while chats work, and how that reads.
import { onConnected, rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { state } from "@/core/store";
import { createSignal } from "solid-js";
import { t } from "./i18n";

export type KeepAwakeWhen = "pluggedIn" | "always" | "never";

interface KeepAwakeStatus {
  when: KeepAwakeWhen;
  unavailable?: "noLoginSession" | "unsupported";
  /** The chats whose work keeps the computer awake now. */
  chats: string[];
  /** A chat in another workspace keeps it awake too. */
  elsewhere: boolean;
  /** Chats work, but the computer may sleep: it runs on battery. */
  onBattery: boolean;
}

const [status, setStatus] = createSignal<KeepAwakeStatus | null>(null);

/** Null until the engine says, and for good from one that has no such setting. */
export const keepAwake = () => (state.connection.kind === "connected" ? status() : null);

onConnected(() => {
  setStatus(null);
  return rpc.subscribe<KeepAwakeStatus>(M.WATCH_KEEP_AWAKE, {}, setStatus);
});

/** `short` is for a row of buttons. */
export const keepAwakeChoices = (): { value: KeepAwakeWhen; label: string; short?: string }[] => [
  { value: "pluggedIn", label: t("native-keep_awake_plugged_in", "While plugged in"), short: t("native-keep_awake_plugged_in_short", "Plugged in") },
  { value: "always", label: t("native-keep_awake_always", "Always") },
  { value: "never", label: t("native-keep_awake_never", "Never") },
];

/** The new choice comes back on the watch. */
export const chooseKeepAwake = (when: KeepAwakeWhen) => rpc.call(M.SET_KEEP_AWAKE, { when });

/** What keeps the computer awake now, naming the chat when it is one. */
export function keptAwakeFor(): string | null {
  const now = keepAwake();
  if (!now || (!now.elsewhere && !now.chats.length)) return null;
  const count = now.chats.length;
  if (!count) return t("native-keep_awake_elsewhere", "Kept awake for a chat in another workspace");
  const title = count === 1 ? state.chats[now.chats[0]!]?.title : null;
  if (title) return t("native-keep_awake_for_chat", 'Kept awake for "{ $chat }"', { chat: title });
  return t("native-keep_awake_for_chats_plural", count === 1 ? "Kept awake for 1 chat" : "Kept awake for { $count } chats", { count });
}

/** Why the setting does not do what it says at the moment, or what it does. */
export function keepAwakeNow(): string | null {
  const now = keepAwake();
  if (now?.unavailable === "noLoginSession")
    return t("native-keep_awake_no_login_session", "Not available here. Linux offers it only in a login session, and Zuse runs without one.");
  if (now?.unavailable) return t("native-keep_awake_unsupported", "Not available here. This computer's system doesn't offer it.");
  if (now?.onBattery) return t("native-keep_awake_on_battery", "A chat is working, but this computer is on battery and may sleep.");
  return keptAwakeFor();
}
