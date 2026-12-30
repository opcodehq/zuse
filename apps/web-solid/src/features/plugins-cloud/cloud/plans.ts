// Cloud plans and vCPU-hour copy (crates/protocol/src/cloud_billing.rs `plans`). Pure, so the copy is testable without a DOM.
import { CLOUD_MAX_2X_OFFER, CLOUD_MAX_4X_OFFER, CLOUD_MAX_OFFER, CLOUD_OFFER, dollars, hours } from "./money";
import type { AddonOffer, AddonStatus, BillingUsageItem, CloudCapabilities, PlanCatalog, PlanId, PlanOffer, PlanUsage } from "./types";

/** Machine minutes the default 4 vCPU / 16 GB machine uses per awake minute. */
export const DEFAULT_RATE = 4;
export const ENTERPRISE_CONTACT_FALLBACK = "mailto:swaraj@zuse.sh?subject=Zuse%20Enterprise";
export const SETUP_CALL_URL = "https://cal.com/swaraj-zuse";

/** Published terms when the server sends no catalog. The trial is never offered without the server saying so. */
export const FALLBACK_CATALOG: PlanCatalog = {
  plans: [
    { offerId: CLOUD_OFFER, planId: "cloud", name: "Cloud", priceMicros: 20_000_000, includedMachineMinutes: 9_600, maxVcpus: 8, maxMemoryMib: 32768, payAsYouGo: true, available: true },
    { offerId: CLOUD_MAX_OFFER, planId: "cloud-max", name: "Cloud Max", priceMicros: 50_000_000, includedMachineMinutes: 24_000, maxVcpus: 8, maxMemoryMib: 32768, payAsYouGo: true, available: true },
    { offerId: CLOUD_MAX_2X_OFFER, planId: "cloud-max-2x", name: "Cloud Max 2x", priceMicros: 100_000_000, includedMachineMinutes: 48_000, maxVcpus: 8, maxMemoryMib: 32768, payAsYouGo: true, available: true },
    { offerId: CLOUD_MAX_4X_OFFER, planId: "cloud-max-4x", name: "Cloud Max 4x", priceMicros: 200_000_000, includedMachineMinutes: 96_000, maxVcpus: 8, maxMemoryMib: 32768, payAsYouGo: true, available: true },
  ],
  trialAvailable: false,
  trialDays: 7,
  trialPriceMicros: 1_000_000,
  trialMachineMinutes: 480,
  enterpriseContactUrl: ENTERPRISE_CONTACT_FALLBACK,
};

const num = (value: unknown, fallback: number) => (typeof value === "number" && Number.isFinite(value) ? value : fallback);

/** Reads `catalog` from the entitlements reply, falling back to the static plans when it is absent or malformed. */
export function readCatalog(value: unknown): PlanCatalog {
  const catalog = (value as { catalog?: Partial<PlanCatalog> } | null)?.catalog;
  if (!catalog || !Array.isArray(catalog.plans)) return FALLBACK_CATALOG;
  const plans = catalog.plans.filter(
    (p): p is PlanOffer => !!p && typeof p.offerId === "string" && typeof p.priceMicros === "number" && typeof p.includedMachineMinutes === "number",
  );
  return {
    plans: plans.length ? plans : FALLBACK_CATALOG.plans,
    trialAvailable: catalog.trialAvailable === true,
    trialDays: num(catalog.trialDays, FALLBACK_CATALOG.trialDays),
    trialPriceMicros: num(catalog.trialPriceMicros, FALLBACK_CATALOG.trialPriceMicros),
    trialMachineMinutes: num(catalog.trialMachineMinutes, FALLBACK_CATALOG.trialMachineMinutes),
    enterpriseContactUrl: typeof catalog.enterpriseContactUrl === "string" && catalog.enterpriseContactUrl ? catalog.enterpriseContactUrl : ENTERPRISE_CONTACT_FALLBACK,
    unlimited: readAddon(catalog.unlimited),
  };
}

/** Add-on offers this app can check out (crates/protocol `BOUNDLESS_OFFERS`). */
export const UNLIMITED_OFFERS = ["boundless-max-v1"];
const ADDON_STATUSES: AddonStatus[] = ["active", "canceling", "suspended"];
/** The add-on as sent, or none when absent or unreadable (an unknown state hides the card, like the desktop). */
function readAddon(value: unknown): AddonOffer | null {
  const addon = value as Partial<AddonOffer> | null | undefined;
  if (!addon || typeof addon.offerId !== "string" || typeof addon.priceMicros !== "number") return null;
  const sub = addon.subscription;
  if (sub != null && (!ADDON_STATUSES.includes(sub.status) || typeof sub.until !== "number")) return null;
  return { offerId: addon.offerId, priceMicros: addon.priceMicros, available: addon.available === true, subscription: sub ?? null };
}

export type UnlimitedCard =
  | { kind: "offer"; offerId: string; priceMicros: number }
  | { kind: "subscribed"; status: AddonStatus; until: number };
/** Its state while subscribed; the offer while the server sells it to an account with a cloud plan; else none. */
export function unlimitedCard(catalog: PlanCatalog | null | undefined, cloudPlan: boolean | null): UnlimitedCard | null {
  const addon = catalog?.unlimited;
  if (!addon) return null;
  if (addon.subscription) return { kind: "subscribed", ...addon.subscription };
  if (!addon.available || cloudPlan !== true || !UNLIMITED_OFFERS.includes(addon.offerId)) return null;
  return { kind: "offer", offerId: addon.offerId, priceMicros: addon.priceMicros };
}
/** The state badge and the line beside it. */
export function unlimitedState(status: AddonStatus, until: number, locale?: string): { label: string; tone: "ok" | "warn" | "error"; line: string } {
  if (status === "canceling") return { label: "Canceling", tone: "warn", line: `Ends ${shortDate(until, locale)}` };
  if (status === "suspended") return { label: "Suspended", tone: "error", line: "Payment needed" };
  return { label: "Active", tone: "ok", line: `Renews ${shortDate(until, locale)}` };
}

export const machine = (vcpus: number, memoryMib: number) => `${vcpus} vCPU / ${Math.round(memoryMib / 1024)} GB`;
/** The machine a rate describes: one vCPU and 4 GB per machine minute per minute. */
const rateMachine = (rate: number) => machine(rate, rate * 4096);
const safeRate = (rate: number | null | undefined) => (typeof rate === "number" && rate > 0 ? rate : DEFAULT_RATE);

/** "about 40 h": awake hours of a machine with `rate` that `machineMinutes` cover. */
export const approxHours = (machineMinutes: number, rate = DEFAULT_RATE) => `about ${hours(machineMinutes / safeRate(rate))}`;

// Keep billing and aggregation in machine minutes. Convert only for display.
const hourFormat = new Intl.NumberFormat("en-US", { maximumFractionDigits: 2 });
export function vcpuHours(minutes: number) {
  if (!Number.isFinite(minutes) || minutes <= 0) return "0";
  return minutes < 0.6 ? "<0.01" : hourFormat.format(minutes / 60);
}
export const vcpuHourUnit = (displayed: string) => displayed === "1" ? "vCPU-hour" : "vCPU-hours";
export function vcpuHoursLabel(minutes: number) {
  const displayed = vcpuHours(minutes);
  return `${displayed} ${vcpuHourUnit(displayed)}`;
}

/** Native checkout cannot replace an existing subscription. Only paying during the first week uses checkout again. */
export function planRoute(subscribed: boolean, trialing: boolean, offerId: string) {
  return !subscribed || (trialing && offerId === CLOUD_OFFER) ? "checkout" : "portal";
}

/** The cloud plan to use when starting or comparing: a trial or legacy subscription compares as Cloud. */
export const tierOf = (planId: PlanId | null | undefined) =>
  planId === "legacy" || planId === "cloud-trial" ? "cloud" : planId ?? null;

export function trialCopy(catalog: PlanCatalog) {
  const cloud = catalog.plans.find((p) => p.planId === "cloud") ?? FALLBACK_CATALOG.plans[0]!;
  const week = catalog.trialDays === 7 ? "a week" : `${catalog.trialDays} days`;
  return (
    `Try Cloud for ${dollars(catalog.trialPriceMicros)} for ${week} — ${vcpuHoursLabel(catalog.trialMachineMinutes)} ` +
    `on Standard or Large, then ${dollars(cloud.priceMicros)}/month for ${vcpuHoursLabel(cloud.includedMachineMinutes)}.`
  );
}
export const TRIAL_COPY = trialCopy(FALLBACK_CATALOG);

export const priceLine = (priceMicros: number) => `${dollars(priceMicros)}/month`;

export const offerAllowance = (offer: Pick<PlanOffer, "includedMachineMinutes">) => vcpuHoursLabel(offer.includedMachineMinutes);

/** "Computers up to 8 vCPU / 32 GB". */
export const offerMachines = (offer: Pick<PlanOffer, "maxVcpus" | "maxMemoryMib">) => `Computers up to ${machine(offer.maxVcpus, offer.maxMemoryMib)}`;

/** "Cloud · $20/month"; a trial reads as its name alone, its price is in the trial line. */
export const planTitle = (p: Pick<PlanUsage, "planName" | "priceMicros" | "trial">) => (p.trial ? p.planName : `${p.planName} · ${priceLine(p.priceMicros)}`);

export const allowanceLine = (p: Pick<PlanUsage, "includedMachineMinutes">) => `${vcpuHoursLabel(p.includedMachineMinutes)} included`;

export const shortDate = (ms: number, locale?: string) => new Date(ms).toLocaleDateString(locale, { month: "short", day: "numeric" });

export const renewLine = (p: Pick<PlanUsage, "renewsAt">, locale?: string) => `Renews ${shortDate(p.renewsAt, locale)}`;

/** "40 of 160 vCPU-hours used · 120 left". */
export const meterLine = (p: Pick<PlanUsage, "usedMachineMinutes" | "includedMachineMinutes" | "remainingMachineMinutes">) =>
  `${vcpuHours(Math.min(p.usedMachineMinutes, p.includedMachineMinutes))} of ${vcpuHoursLabel(p.includedMachineMinutes)} used · ${vcpuHours(p.remainingMachineMinutes)} left`;

export const METER_HINT = "Standard uses 4 vCPU-hours per awake hour, Large uses 8.";

/** Share of the allowance used, 0 to 1. */
export const usedFraction = (p: Pick<PlanUsage, "usedMachineMinutes" | "includedMachineMinutes">) =>
  p.includedMachineMinutes > 0 ? Math.max(0, Math.min(1, p.usedMachineMinutes / p.includedMachineMinutes)) : p.usedMachineMinutes > 0 ? 1 : 0;

/** "48 vCPU-hours extra this month ($6) · cap $25"; null when there is no extra use. */
export function extraLine(p: Pick<PlanUsage, "extraMachineMinutes" | "extraChargeMicros" | "payAsYouGo" | "overageCapMicros">) {
  if (p.extraMachineMinutes <= 0) return null;
  const line = `${vcpuHoursLabel(p.extraMachineMinutes)} extra this month (${dollars(p.extraChargeMicros)})`;
  return p.payAsYouGo ? `${line} · cap ${dollars(p.overageCapMicros)}` : line;
}

/** "Paid. Your first week is on until Nov 26 · 4 of 8 vCPU-hours left", so nobody takes the monthly plan for a step they still have to do. */
export function trialLine(p: Pick<PlanUsage, "trialEndsAt" | "remainingMachineMinutes" | "includedMachineMinutes" | "usageHold">, locale?: string) {
  const until = p.trialEndsAt ? ` until ${shortDate(p.trialEndsAt, locale)}` : "";
  const parts = [p.usageHold ? `First week${until}` : `Paid. Your first week is on${until}`];
  parts.push(`${vcpuHours(p.remainingMachineMinutes)} of ${vcpuHoursLabel(p.includedMachineMinutes)} left`);
  return parts.join(" · ");
}

/** What happens after the first week. */
export const trialNote = (p: Pick<PlanUsage, "usageHold">, price: string) =>
  `${p.usageHold ? "" : "Nothing else to press. "}Cloud continues at ${price}/month after it, unless you cancel. No pay as you go in the first week.`;

export type HoldAction = "start-cloud" | "raise-cap" | "upgrade-cloud-max";
export interface Hold {
  message: string;
  actions: HoldAction[];
}
/** Why cloud computers are paused, and what clears it. Null when nothing is on hold. */
export function holdNotice(p: Pick<PlanUsage, "usageHold" | "holdReason" | "overageCapMicros" | "planId" | "renewsAt">, locale?: string): Hold | null {
  if (!p.usageHold) return null;
  switch (p.holdReason) {
    case "trial-allowance-used":
      return { message: "Your first week's vCPU-hours are used up. Cloud starts by itself when the week ends, or pay now to go on today.", actions: ["start-cloud"] };
    case "trial-unavailable":
      return { message: "This card or account has already used a trial.", actions: ["start-cloud"] };
    case "cap-reached":
      return {
        message: `You reached your ${dollars(p.overageCapMicros)} pay-as-you-go cap. Cloud computers are paused until ${shortDate(p.renewsAt, locale)}.`,
        actions: tierOf(p.planId) === "cloud" ? ["raise-cap", "upgrade-cloud-max"] : ["raise-cap"],
      };
    default:
      return { message: "Cloud computers are paused.", actions: [] };
  }
}

/** Machine minutes a usage entry used; entries without a count fall back to awake time times the rate. */
export function usageMinutes(item: Pick<BillingUsageItem, "machineMinutes" | "machineRate" | "awakeMs">): number | null {
  if (typeof item.machineMinutes === "number") return Math.max(0, item.machineMinutes);
  if (typeof item.awakeMs === "number") return Math.floor((Math.max(0, item.awakeMs) * safeRate(item.machineRate)) / 60_000);
  return null;
}

/** Hover hint for usage: "about 5.2 h on 4 vCPU / 16 GB", with the rate when it is not the default machine. */
export function usageHint(machineMinutes: number, rate: number | null | undefined = DEFAULT_RATE) {
  if (rate === null) return vcpuHoursLabel(machineMinutes);
  const r = safeRate(rate);
  const text = `${approxHours(machineMinutes, r)} on ${rateMachine(r)}`;
  return r === DEFAULT_RATE ? text : `${text} · ${r} vCPU-hours per awake hour`;
}

/** Readable text for cloud error codes the server returns as messages. */
export function cloudErrorText(message: string) {
  if (message.includes("cloud_size_not_available") || message.includes("cloud_size_requires_cloud_max")) return "This computer size is unavailable. Check your Cloud subscription in Billing.";
  if (message.includes("cloud_usage_hold")) return "Cloud computers are paused because this month's vCPU-hours or pay-as-you-go cap are used up. Open Usage to continue.";
  if (message.includes("cloud_trial_unavailable")) return "This card or account has already used a trial.";
  return message;
}

/** The internal provider id new cloud computers run on: the server's default, else the first ready provider. Never shown. */
export function defaultProvider(capabilities: CloudCapabilities | null | undefined): string | null {
  if (!capabilities) return null;
  if (typeof capabilities.defaultProvider === "string" && capabilities.defaultProvider) return capabilities.defaultProvider;
  const ready = capabilities.providers?.find((p) => p.configured && p.managedBaseReady && p.preservesDisk !== false && (p.sizes?.length ?? 1) > 0);
  return ready?.id ?? null;
}

/** Feature lines of a plan card (crates/viewport cloud_billing_view/plans.rs `plan_features`). */
export function offerFeatures(offer: Pick<PlanOffer, "includedMachineMinutes" | "maxVcpus" | "maxMemoryMib" | "payAsYouGo">): string[] {
  return [
    `${vcpuHoursLabel(offer.includedMachineMinutes)} a month`,
    offer.maxVcpus > 4 ? offerMachines(offer) : "Standard 4 vCPU / 16 GB computers",
    ...(offer.payAsYouGo ? ["Pay as you go after, up to your cap"] : []),
    "Asleep computers use nothing",
    "One-on-one setup call with our team",
  ];
}
