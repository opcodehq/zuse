// When the engine compacts a long chat that sits idle, and how that reads.
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { t } from "./i18n";

export type CompactIdleWhen = "onReturn" | "beforeExpiry" | "never";
export interface CompactIdleSettings { when: CompactIdleWhen }

export const readCompactIdle = () => rpc.call<CompactIdleSettings>(M.GET_COMPACT_IDLE);
export const chooseCompactIdle = (when: CompactIdleWhen) => rpc.call<CompactIdleSettings>(M.SET_COMPACT_IDLE, { when });

export const compactIdleOptions = (): { value: CompactIdleWhen; label: string }[] => [
  { value: "onReturn", label: t("native-compact_idle_on_return", "When I return") },
  { value: "beforeExpiry", label: t("native-compact_idle_before_expiry", "Before the cache expires") },
  { value: "never", label: t("native-compact_idle_never", "Never") },
];

/** What the choice does. */
export function compactIdleNow(when: CompactIdleWhen): string | null {
  if (when === "onReturn")
    return t("native-compact_idle_on_return_detail", "A Compact button appears beside Send once Claude no longer has the chat cached.");
  if (when === "beforeExpiry")
    return t("native-compact_idle_before_expiry_detail", "Zuse compacts an idle chat shortly before the cache expires. That is about an hour after its last turn on a subscription, and five minutes with an API key.");
  return null;
}
