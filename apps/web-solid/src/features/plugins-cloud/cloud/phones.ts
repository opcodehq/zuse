// Cloud phones copy for the billing page: rate, billing source, running count and error codes in plain language.
import { count, dollars } from "./money";
import type { PhoneSettings } from "./types";

const UNAVAILABLE = "Cloud phones aren't available right now.";
const MESSAGES: [codes: string[], message: string][] = [
  [["cloud_phones_plan_required", "cloud_entitlement_required"], "Cloud phones need a paid Zuse cloud plan."],
  [["cloud_phones_disabled"], "An admin turned off cloud phones for this workspace."],
  [["cloud_billing_hold", "cloud_billing_period_missing"], "Paused: this workspace is out of credit or reached its spending cap."],
  [["cloud_phones_unavailable"], UNAVAILABLE],
  [["cloud_phones_key_rejected"], "Revyl didn't accept that API key."],
  [["cloud_phones_key_invalid"], "Enter a Revyl API key."],
  [["cloud_phones_admin_required"], "Only workspace admins can change this."],
];
const hasCode = (message: string, code: string) => new RegExp(`(^|[^a-z0-9_])${code}([^a-z0-9_]|$)`).test(message);

/** A failed call's message with any known cloud phone code replaced by a sentence; other messages pass through. */
export function phoneErrorText(message: string) {
  return MESSAGES.find(([codes]) => codes.some((code) => hasCode(message, code)))?.[1] ?? message;
}

/** The `reason` code of unavailable phones as a sentence. */
export const phoneReason = (reason: string | null | undefined) => (reason ? MESSAGES.find(([codes]) => codes.includes(reason))?.[1] : null) ?? UNAVAILABLE;

/** The service has no cloud phones at all (`cloud_phones_missing` or a bare `not_found`, not e.g. `cloud_phone_not_found`). */
export const phonesMissing = (message: string) => hasCode(message, "cloud_phones_missing") || hasCode(message, "not_found");

/** "$5.40 an hour per phone, billed per minute from your Zuse credit", or the connected Revyl account. */
export function phoneRateLine(settings: Pick<PhoneSettings, "billing" | "ownKeyHint" | "rateMicrosPerMinute">) {
  if (settings.billing === "own-key") return settings.ownKeyHint ? `Billed to your Revyl account (key ${settings.ownKeyHint})` : "Billed to your Revyl account";
  return `${dollars(settings.rateMicrosPerMinute * 60)} an hour per phone, billed per minute from your Zuse credit`;
}

export const phoneRunningLine = (settings: Pick<PhoneSettings, "running" | "maxPhones">) =>
  `${count(settings.running)} of ${count(settings.maxPhones)} ${settings.maxPhones === 1 ? "phone" : "phones"} running`;

/** Presentation only; a malformed reply is treated as a failed load. */
export function readPhoneSettings(value: unknown): PhoneSettings | null {
  const row = value as Partial<PhoneSettings> | null | undefined;
  if (!row || typeof row.enabled !== "boolean" || typeof row.available !== "boolean" || typeof row.rateMicrosPerMinute !== "number") return null;
  if (row.billing !== "credits" && row.billing !== "own-key") return null;
  return {
    enabled: row.enabled,
    canManage: row.canManage === true,
    available: row.available,
    reason: typeof row.reason === "string" ? row.reason : null,
    billing: row.billing,
    ownKeyHint: typeof row.ownKeyHint === "string" && row.ownKeyHint ? row.ownKeyHint : null,
    rateMicrosPerMinute: row.rateMicrosPerMinute,
    maxPhones: typeof row.maxPhones === "number" ? row.maxPhones : 0,
    running: typeof row.running === "number" ? row.running : 0,
  };
}
