import { toast } from "@/ui/primitives";
import { rememberSidebarUndo } from "@/features/sidebar/undo";
import { createEffect, createRoot, snapshot } from "solid-js";
import { createStore, reconcile } from "solid-js";
import { hostedBrowser } from "@/core/auth";
import { onConnected, rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { keepLists, savedLists } from "@/core/saved-start";
import { bound, boundReply, errorText, newId, openExternal, owner, ownerKey, type Owner } from "../account";
import { changesLive, followChanges } from "../changes";
import { verifying } from "./agent-model";
import { capDollars, capMicros, cloudSubscribed } from "./money";
import { phoneErrorText, phonesMissing, readPhoneSettings } from "./phones";
import { cloudErrorText, defaultProvider, readCatalog } from "./plans";
import { launchFields, serverAdmits, serverRefusal, type LaunchChoice, type LaunchContext } from "@/features/composer/cloudLaunch";
import { describeFiles, pendingAttachments, type UploadFile } from "@/features/composer/cloudUpload";
import type { Attachment } from "@/features/composer/drafts";
import { startUpload } from "@/features/composer/launchUploads";
import type {
  AccountImage,
  BillingSummary,
  BillingUsageItem,
  CloudAgent,
  CloudCapabilities,
  CloudContextProject,
  CloudProject,
  GithubCatalog,
  GithubRepository,
  Head,
  PhoneSettings,
  PlanCatalog,
  PrepaidBalance,
  Workspace,
} from "./types";

interface Billing {
  loaded: boolean;
  loading: boolean;
  subscribed: boolean | null;
  subscriptionLoading: boolean;
  /** Plans for sale; the static plans until entitlements load. */
  catalog: PlanCatalog | null;
  /** Offer whose checkout is opening. */
  checkoutBusy: string | null;
  summary: BillingSummary | null;
  usage: BillingUsageItem[];
  cursor: string | null;
  error: string | null;
  notice: string | null;
  portalBusy: boolean;
  credits: PrepaidBalance | null;
  creditsBusy: boolean;
  creditAmount: number;
  creditError: string | null;
  capInput: string;
  capBusy: boolean;
}
/** Hosted phones for agents. The card stays hidden until settings load, and for good when the service has none. */
interface Phones {
  loading: boolean;
  settings: PhoneSettings | null;
  missing: boolean;
  busy: PhoneAction | null;
  error: string | null;
}
export type PhoneAction = "enabled" | "connect" | "disconnect";
interface Repositories {
  loaded: boolean;
  projects: CloudProject[];
  github: GithubCatalog | null;
  listing: boolean;
  githubLoading: boolean;
  connecting: string[];
  removing: string | null;
  error: string | null;
  notice: string | null;
}
/** One GitHub connection in progress: authorize in a browser tab, pick an installation, then confirm. */
export interface GithubOperation {
  operationId: string;
  state: string;
  expiresAt?: number | null;
  user?: { login?: string } | null;
  installations?: { installationId: number; accountLogin: string; suspended?: boolean }[];
  installUrl?: string | null;
}
interface GithubConnect {
  operation: GithubOperation | null;
  busy: "start" | "status" | "select" | "confirm" | "cancel" | "disconnect" | null;
  error: string | null;
}
interface Image {
  value: AccountImage | null;
  loading: boolean;
  building: boolean;
  deleting: boolean;
  error: string | null;
}
interface Workspaces {
  loaded: boolean;
  loading: boolean;
  rows: Workspace[];
  error: string | null;
  /** Workspace id → the action in flight. Settled entries are removed by setting them undefined. */
  pending: Record<string, WorkspaceAction | undefined>;
  rowError: { id: string; message: string } | null;
}
export interface Launch {
  key: string;
  createdAt?: number;
  text: string;
  repository: string;
  /** The repository's cloud project, so the sidebar can list the chat under it before the cloud accepts it. */
  projectId: string;
  state: "sending" | "accepted" | "failed" | "uncertain";
  message: string | null;
  workspaceId: string | null;
}
interface Context {
  loaded: boolean;
  loading: boolean;
  projects: CloudContextProject[];
  agents: CloudAgent[];
  capabilities: CloudCapabilities | null;
  /** What a launch is decided from: offers, computers and sizes, as the server sent them. */
  launch: LaunchContext | null;
  error: string | null;
}
interface History {
  workspaceId: string | null;
  sessionId: string | null;
  head: Head | null;
  loading: boolean;
  error: string | null;
}

const initial = () => ({
  billing: {
    loaded: false,
    loading: false,
    subscribed: null,
    subscriptionLoading: false,
    catalog: null,
    checkoutBusy: null,
    summary: null,
    usage: [],
    cursor: null,
    error: null,
    notice: null,
    portalBusy: false,
    credits: null,
    creditsBusy: false,
    creditAmount: 2500,
    creditError: null,
    capInput: "",
    capBusy: false,
  } as Billing,
  phones: { loading: false, settings: null, missing: false, busy: null, error: null } as Phones,
  repos: { loaded: false, projects: [], github: null, listing: false, githubLoading: false, connecting: [], removing: null, error: null, notice: null } as Repositories,
  image: { value: null, loading: false, building: false, deleting: false, error: null } as Image,
  githubConnect: { operation: null, busy: null, error: null } as GithubConnect,
  workspaces: { loaded: false, loading: false, rows: [], error: null, pending: {}, rowError: null } as Workspaces,
  context: { loaded: false, loading: false, projects: [], agents: [], capabilities: null, launch: null, error: null } as Context,
  launches: [] as Launch[],
  history: { workspaceId: null, sessionId: null, head: null, loading: false, error: null } as History,
});

const [cloud, setCloud] = createStore(initial());
export { cloud };

let generation = 0;
// Ignore catalog rows older than a confirmed workspace change.
const workspaceWrites = new Map<string, { row: Workspace; until: number }>();
// A refresh must not overwrite a cap the user is still editing.
let capEdited = false;
const timers = new Set<ReturnType<typeof setTimeout>>();
const later = (ms: number, run: () => void) => {
  const timer = setTimeout(() => {
    timers.delete(timer);
    run();
  }, ms);
  timers.add(timer);
};

function reset() {
  generation++;
  workspaceWrites.clear();
  historyCache.clear();
  capEdited = false;
  for (const timer of timers) clearTimeout(timer);
  timers.clear();
  const next = initial();
  const who = hostedBrowser() ? owner() : null;
  if (who) {
    const lists = savedLists(who.accountId, who.organizationId);
    next.workspaces.rows = structuredClone(lists.chats) as Workspace[];
    if (lists.context) Object.assign(next.context, readContext(lists.context as ContextReply));
  }
  setCloud(draft => { reconcile(next)(draft); });
}

createRoot(() => {
  createEffect(() => ownerKey(owner()), (key, previous) => { if (key !== previous) reset(); });
});
onConnected(() => {
  // A dropped connection fails in-flight work; clear busy flags so the user can check and retry.
  generation++;
  setCloud(draft => {
    (() => { Object.assign(draft["billing"], { loading: false, subscriptionLoading: false, checkoutBusy: null, portalBusy: false, creditsBusy: false, capBusy: false }); })();
    (() => { Object.assign(draft["phones"], { loading: false, busy: null }); })();
    (() => { Object.assign(draft["repos"], { listing: false, githubLoading: false, connecting: [], removing: null }); })();
    (() => { Object.assign(draft["image"], { loading: false, building: false, deleting: false }); })();
    (() => { Object.assign(draft["workspaces"], { loading: false, pending: {} }); })();
    (() => { draft["context"]["loading"] = false; })();
    (() => { draft["history"]["loading"] = false; })();
    (() => { draft["githubConnect"]["busy"] = null; })();
  });
});
if (typeof window !== "undefined") followChanges(["billing"], () => {
  if (!owner() || cloud.billing.subscribed === null) return;
  void loadSubscription();
  if (cloud.billing.loaded) void loadBilling(false);
  void import("@/features/sidebar/account").then((m) => m.loadPlan(true));
}, 5 * 60_000);

/** Calls an account-bound method; resolves to null when the owner changed meanwhile. */
async function call<T>(method: string, params: Record<string, unknown>, who: Owner, verify = true): Promise<{ value: T } | { error: string } | null> {
  const mine = generation;
  try {
    const reply = await rpc.call<unknown>(method, bound(who, params));
    if (mine !== generation || ownerKey(owner()) !== ownerKey(who)) return null;
    if (verify && !boundReply(reply, who)) return { error: "Your account changed. Reopen this view." };
    return { value: reply as T };
  } catch (error) {
    if (mine !== generation || ownerKey(owner()) !== ownerKey(who)) return null;
    return { error: cloudErrorText(errorText(error)) };
  }
}

const data = <T>(reply: unknown) => (reply as { data?: T }).data;

// Billing ----------------------------------------------------------------------------------------

export async function loadBilling(more = false) {
  const who = owner();
  if (!who || cloud.billing.loading) return;
  if (!more) {
    void loadSubscription();
    void loadCredits(false);
    void loadPhones();
  }
  setCloud(draft => { Object.assign(draft["billing"], { loaded: true, loading: true, error: null }); });
  const [summary, page] = await Promise.all([
    call<unknown>(M.CLOUD_BILLING_SUMMARY, {}, who),
    call<unknown>(M.CLOUD_BILLING_USAGE, { limit: 100, cursor: more ? cloud.billing.cursor : null }, who),
  ]);
  if (!summary || !page) return;
  setCloud(draft => { draft["billing"]["loading"] = false; });
  if ("error" in summary || "error" in page) {
    const message = "error" in summary ? summary.error : (page as { error: string }).error;
    // Unsubscribed accounts have no billing period; the hosting card already says so.
    if (cloud.billing.subscribed !== false || message !== "An active cloud billing period is required.") setCloud(draft => { draft["billing"]["error"] = message; });
    return;
  }
  const parsed = data<BillingSummary>(summary.value);
  const usage = data<{ items?: BillingUsageItem[]; nextCursor?: string | null }>(page.value);
  if (!parsed || typeof parsed.overageCapMicros !== "number" || !usage || !Array.isArray(usage.items)) {
    setCloud(draft => { draft["billing"]["error"] = "Cloud billing returned an invalid response. Refresh to retry."; });
    return;
  }
  setCloud(draft => {
    if (!more) (() => { Object.assign(draft["billing"], capEdited ? { usage: [] } : { usage: [], capInput: capDollars(parsed.overageCapMicros) }); })();
    const seen = new Set(draft.billing.usage.map((item) => item.entryId));
    (() => { draft["billing"]["usage"] = ((list) => [...list, ...usage.items!.filter((item) => !seen.has(item.entryId))])(draft["billing"]["usage"]); })();
    (() => { Object.assign(draft["billing"], { cursor: usage.nextCursor ?? null, summary: parsed }); })();
  });
}

export async function loadSubscription() {
  const who = owner();
  if (!who || cloud.billing.subscriptionLoading) return;
  setCloud(draft => { draft["billing"]["subscriptionLoading"] = true; });
  const result = await call<unknown>(M.CLOUD_BILLING_ENTITLEMENTS, {}, who);
  if (!result) return;
  setCloud(draft => { draft["billing"]["subscriptionLoading"] = false; });
  if ("error" in result) return setCloud(draft => { draft["billing"]["error"] = result.error; });
  const value = data(result.value);
  const subscribed = cloudSubscribed(value, Date.now());
  setCloud(draft => {
    (() => { draft["billing"]["subscribed"] = subscribed; })();
    (() => { (() => { const next = readCatalog(value); if (draft["billing"]["catalog"] == null) draft["billing"]["catalog"] = next; else reconcile(next)(draft["billing"]["catalog"]); })(); })();
    if (subscribed === false && draft.billing.error === "An active cloud billing period is required.") (() => { draft["billing"]["error"] = null; })();
    if (subscribed === null) (() => { draft["billing"]["error"] = "Could not read the subscription. Refresh to retry."; })();
  });
}

/** Opens the billing portal, where the subscription, payment details and invoices are managed. */
export async function openBilling() {
  const who = owner();
  if (!who || cloud.billing.portalBusy) return;
  setCloud(draft => { Object.assign(draft["billing"], { portalBusy: true, error: null }); });
  const result = await call<unknown>(M.CLOUD_BILLING_PORTAL, {}, who);
  if (!result) return;
  setCloud(draft => { draft["billing"]["portalBusy"] = false; });
  if ("error" in result) return setCloud(draft => { draft["billing"]["error"] = result.error; });
  const url = data<{ portalUrl?: unknown }>(result.value)?.portalUrl;
  if (typeof url === "string" && url.startsWith("https://")) openExternal(url);
  else setCloud(draft => { draft["billing"]["error"] = "The billing portal returned an invalid link."; });
}

/** A purchase in progress. The provider confirms payment to the server, so this waits for the plan to arrive. */
export type CheckoutPhase =
  | { kind: "idle" } | { kind: "opening"; offerId: string } | { kind: "waiting"; offerId: string; url: string | null; polls: number }
  | { kind: "active" } | { kind: "failed"; offerId: string; error: string };
const [purchase, setPurchase] = createStore<{ phase: CheckoutPhase }>({ phase: { kind: "idle" } });
export const checkoutPhase = () => purchase.phase;
const setPhase = (phase: CheckoutPhase) => setPurchase(draft => { draft.phase = phase; });
/** About five minutes of three-second checks: long enough that the tab was probably closed. */
export const checkoutSlow = () => purchase.phase.kind === "waiting" && purchase.phase.polls >= 100;
let checkoutKey: { offerId: string; key: string } | null = null;
let checkoutTimer: ReturnType<typeof setTimeout> | undefined;
export function cancelCheckout() {
  clearTimeout(checkoutTimer);
  checkoutKey = null;
  setPhase({ kind: "idle" });
}
export function reopenCheckout() {
  const phase = purchase.phase;
  if (phase.kind === "waiting" && phase.url) openExternal(phase.url);
}
function watchCheckout(offerId: string, url: string | null, polls = 0) {
  clearTimeout(checkoutTimer);
  setPhase({ kind: "waiting", offerId, url, polls });
  const mine = generation;
  checkoutTimer = setTimeout(() => void (async () => {
    await loadSubscription();
    await Promise.resolve();
    if (mine !== generation || purchase.phase.kind !== "waiting") return;
    if (cloud.billing.subscribed === true) {
      checkoutKey = null;
      setPhase({ kind: "active" });
      void loadBilling();
    } else watchCheckout(offerId, url, polls + 1);
  })(), 3000);
}

/**
 * Buys or switches to a plan. New subscriptions open checkout and wait for the plan; a plan change opens the billing
 * portal link the server returns. Starting Cloud during a trial ends the trial at once and returns no link.
 */
export async function checkout(offerId: string) {
  const who = owner();
  if (!who || cloud.billing.checkoutBusy) return;
  // The same key is sent until the provider answers, so a retry never opens a second order.
  if (checkoutKey?.offerId !== offerId) checkoutKey = { offerId, key: newId() };
  const changing = cloud.billing.subscribed === true;
  // Opened during the click: a tab opened after the reply is blocked as a popup.
  const tab = window.open("about:blank", "_blank");
  if (tab) tab.opener = null;
  setCloud(draft => { Object.assign(draft["billing"], { checkoutBusy: offerId, error: null, notice: null }); });
  setPhase({ kind: "opening", offerId });
  const result = await call<unknown>(M.CLOUD_BILLING_CHECKOUT, { offerId, idempotencyKey: checkoutKey.key }, who);
  if (!result) return void tab?.close();
  setCloud(draft => { draft["billing"]["checkoutBusy"] = null; });
  const refuse = (error: string) => {
    tab?.close();
    setCloud(draft => { draft["billing"]["error"] = error; });
    setPhase({ kind: "failed", offerId, error });
  };
  if ("error" in result) return refuse(cloudErrorText(result.error));
  const reply = data<{ checkoutUrl?: unknown; portalUrl?: unknown; trialConverted?: unknown }>(result.value);
  const url = [reply?.checkoutUrl, reply?.portalUrl].find((value): value is string => typeof value === "string" && value.startsWith("https://"));
  if (url) {
    if (tab && !tab.closed) tab.location.href = url;
    else openExternal(url);
    if (changing) { checkoutKey = null; setPhase({ kind: "idle" }); }
    else watchCheckout(offerId, url);
  } else if (reply?.trialConverted === true) {
    tab?.close();
    checkoutKey = null;
    setCloud(draft => { draft["billing"]["notice"] = "Cloud has started."; });
    setPhase({ kind: "idle" });
    void loadBilling();
  } else refuse("Checkout returned an invalid link. Try again.");
}

export async function loadCredits(buy: boolean) {
  const who = owner();
  if (!who || cloud.billing.creditsBusy) return;
  if (buy && !cloud.billing.credits?.available) return;
  setCloud(draft => { Object.assign(draft["billing"], { creditsBusy: true, creditError: null }); });
  const result = await call<unknown>(buy ? M.CLOUD_PREPAID_CHECKOUT : M.CLOUD_PREPAID_BALANCE, buy ? { amountCents: cloud.billing.creditAmount } : {}, who);
  if (!result) return;
  setCloud(draft => { draft["billing"]["creditsBusy"] = false; });
  if ("error" in result) return setCloud(draft => { draft["billing"]["creditError"] = result.error; });
  if (buy) {
    const url = data<{ checkoutUrl?: unknown }>(result.value)?.checkoutUrl;
    if (typeof url === "string" && url.startsWith("https://")) openExternal(url);
    else setCloud(draft => { draft["billing"]["creditError"] = "The provider returned an invalid credit checkout link."; });
    return;
  }
  const balance = data<PrepaidBalance>(result.value);
  if (balance && typeof balance.available === "boolean" && typeof balance.creditCents === "number") setCloud(draft => { (() => { const next = balance; if (draft["billing"]["credits"] == null) draft["billing"]["credits"] = next; else reconcile(next)(draft["billing"]["credits"]); })(); });
  else setCloud(draft => { draft["billing"]["creditError"] = "Could not read the prepaid balance. Refresh to retry."; });
}

export const selectCredit = (amount: number) => setCloud(draft => { draft["billing"]["creditAmount"] = amount; });
export const setCapInput = (value: string) => {
  capEdited = true;
  setCloud(draft => { draft["billing"]["capInput"] = value; });
};

// The same idempotency key is reused while the requested amount is unchanged, so a retry is safe.
let capRequest: { amount: number; key: string } | null = null;
export async function saveCap() {
  const who = owner();
  if (!who || cloud.billing.capBusy || cloud.billing.loading) return;
  const amount = capMicros(cloud.billing.capInput);
  if (amount === null) return setCloud(draft => { draft["billing"]["error"] = "Enter a nonnegative dollar amount with up to six decimal places."; });
  if (capRequest?.amount !== amount) capRequest = { amount, key: newId() };
  setCloud(draft => { Object.assign(draft["billing"], { capBusy: true, error: null, notice: null }); });
  const result = await call<unknown>(M.CLOUD_BILLING_CAP, { overageCapMicros: amount, idempotencyKey: capRequest.key }, who);
  if (!result) return;
  setCloud(draft => { draft["billing"]["capBusy"] = false; });
  if ("error" in result) {
    setCloud(draft => { draft["billing"]["error"] = result.error; });
    return;
  }
  const summary = data<BillingSummary>(result.value);
  if (!summary || typeof summary.overageCapMicros !== "number") {
    return setCloud(draft => { draft["billing"]["error"] = "Could not verify the saved cap. Refresh before changing it again."; });
  }
  capRequest = null;
  capEdited = false;
  setCloud(draft => { Object.assign(draft["billing"], { summary, capInput: capDollars(summary.overageCapMicros), notice: "Monthly overage cap saved." }); });
}

// Cloud phones -----------------------------------------------------------------------------------

function receivePhones(value: unknown) {
  const settings = readPhoneSettings(data(value));
  if (!settings) return false;
  setCloud(draft => { (() => { if (draft["phones"]["settings"] == null) draft["phones"]["settings"] = settings; else reconcile(settings)(draft["phones"]["settings"]); })(); });
  return true;
}

export async function loadPhones() {
  const who = owner();
  if (!who || cloud.phones.loading || cloud.phones.missing) return;
  setCloud(draft => { draft["phones"]["loading"] = true; });
  const result = await call<unknown>(M.CLOUD_PHONE_SETTINGS, {}, who);
  if (!result) return;
  setCloud(draft => { draft["phones"]["loading"] = false; });
  if ("error" in result) {
    if (phonesMissing(result.error)) setCloud(draft => { Object.assign(draft["phones"], { missing: true, settings: null, error: null }); });
    // Without loaded settings the card stays hidden; with them, the failure shows under the last known state.
    else if (cloud.phones.settings) setCloud(draft => { draft["phones"]["error"] = phoneErrorText(result.error); });
    return;
  }
  if (!receivePhones(result.value)) setCloud(draft => { draft["phones"]["error"] = "Could not read cloud phone settings. Refresh to retry."; });
  else setCloud(draft => { draft["phones"]["error"] = null; });
}

/** Admin changes. Each reply carries the updated settings; resolves true when the change was applied. */
async function changePhones(action: PhoneAction, method: string, params: Record<string, unknown>) {
  const who = owner();
  if (!who || cloud.phones.busy || !cloud.phones.settings?.canManage) return false;
  setCloud(draft => { Object.assign(draft["phones"], { busy: action, error: null }); });
  const result = await call<unknown>(method, params, who);
  if (!result) return false;
  setCloud(draft => { draft["phones"]["busy"] = null; });
  if ("error" in result) {
    setCloud(draft => { draft["phones"]["error"] = phoneErrorText(result.error); });
    return false;
  }
  if (!receivePhones(result.value)) void loadPhones();
  return true;
}

export const setPhonesEnabled = (enabled: boolean) => changePhones("enabled", M.CLOUD_PHONE_SETTINGS_UPDATE, { enabled });
export const disconnectPhoneKey = () => changePhones("disconnect", M.CLOUD_PHONE_KEY_DISCONNECT, {});
/** The key goes straight to the server, which checks it with Revyl; it is never stored or logged here. */
export function connectPhoneKey(apiKey: string) {
  const key = apiKey.trim();
  if (!key) {
    setCloud(draft => { draft["phones"]["error"] = phoneErrorText("cloud_phones_key_invalid"); });
    return Promise.resolve(false);
  }
  return changePhones("connect", M.CLOUD_PHONE_KEY_CONNECT, { apiKey: key });
}

// Workspaces -------------------------------------------------------------------------------------

export const workspaceLabel = (row: Workspace) => (row.title?.trim() ? row.title : row.branch);
export const isArchived = (row: Workspace) => ["archiving", "archived"].includes(row.state) || row.desiredState === "archived";
export const isDeleting = (row: Workspace) => row.desiredState === "deleted" && row.state !== "deleted";
export const cleanupPending = (row: Workspace) => row.localMirrorCleanup?.state === "pending";
export const cleanupFailed = (row: Workspace) => row.localMirrorCleanup?.state === "error";
export const deleteFailed = (row: Workspace) => isDeleting(row) && row.statusCode.startsWith("cloud_");
export function archiveStatus(row: Workspace) {
  const status = row.archiveStatus;
  return status && status.workspaceId === row.workspaceId && status.archived && isArchived(row) && !isDeleting(row) ? status : null;
}
const recoveryPending = (row: Workspace) => {
  const status = archiveStatus(row);
  return !!status && !status.errorCode && ["uploading", "verifying", "retiring", "restoring"].includes(status.phase ?? "");
};
const STARTING = new Set(["starting", "provisioning", "creating"]);
const needsPoll = (rows: Workspace[]) =>
  rows.some((row) => row.state === "archiving" || isDeleting(row) || cleanupPending(row) || recoveryPending(row) || ["starting", "pausing", "provisioning", "creating"].includes(row.state));

/** Pages on screen that show archived chats. The list leaves them out for every other one. */
let archivedShown = 0;
/** Lists archived chats too until the returned function is called. */
export function withArchived() {
  archivedShown++;
  void loadWorkspaces(true);
  return () => { archivedShown--; };
}

/** A change told while the list was being read: that answer may predate it. */
let changedMeanwhile = false;
export async function loadWorkspaces(changed = false) {
  const who = owner();
  if (!who) return;
  if (cloud.workspaces.loading) { changedMeanwhile ||= changed; return; }
  changedMeanwhile = false;
  await readWorkspaces(who);
  if (changedMeanwhile) void loadWorkspaces();
}
async function readWorkspaces(who: Owner) {
  setCloud(draft => { Object.assign(draft["workspaces"], { loaded: true, loading: true, error: null }); });
  const archived = archivedShown > 0;
  const result = await call<{ workspaces?: Workspace[] }>(M.CLOUD_WORKSPACES, archived ? { archived } : {}, who, false);
  if (!result) return;
  setCloud(draft => { draft["workspaces"]["loading"] = false; });
  if ("error" in result) return setCloud(draft => { draft["workspaces"]["error"] = result.error; });
  const reply = result.value as { accountId?: string | null; workspaces?: Workspace[] };
  if (reply.accountId !== who.accountId || !Array.isArray(reply.workspaces)) {
    return setCloud(draft => { draft["workspaces"]["error"] = "Could not load cloud workspaces. Refresh to retry."; });
  }
  // Titles arrive with saved history; keep ones already read when the list omits them.
  const titles = new Map(cloud.workspaces.rows.map((row) => [row.workspaceId, row.title]));
  const rows = reply.workspaces.map(raw => {
    const saved = workspaceWrites.get(raw.workspaceId);
    const agrees = saved && raw.revision >= saved.row.revision && isArchived(raw) === isArchived(saved.row);
    const newer = saved && raw.revision > saved.row.revision;
    if (saved && (newer || saved.until <= Date.now())) workspaceWrites.delete(raw.workspaceId);
    const row = saved && !newer && !agrees && saved.until > Date.now() ? saved.row : raw;
    return row.title == null && titles.get(row.workspaceId) ? { ...row, title: titles.get(row.workspaceId) } : row;
  });
  for (const [id, saved] of workspaceWrites) {
    if (saved.until > Date.now() && !isArchived(saved.row) && !rows.some(row => row.workspaceId === id)) rows.push(saved.row);
  }
  setCloud(draft => {
    (() => { (() => { const next = rows; if (draft["workspaces"]["rows"] == null) draft["workspaces"]["rows"] = next; else reconcile(next, "workspaceId")(draft["workspaces"]["rows"]); })(); })();
    // An accepted first message leaves the queue once its workspace has started; the chats list carries it from there.
    const started = new Set(rows.filter((row) => !STARTING.has(row.state)).map((row) => row.workspaceId));
    if (draft.launches.some((item) => item.state === "accepted" && item.workspaceId && started.has(item.workspaceId))) {
      (() => { draft["launches"] = ((list) => list.filter((item) => !(item.state === "accepted" && item.workspaceId && started.has(item.workspaceId))))(draft["launches"]); })();
    }
  });
  if (hostedBrowser()) keepLists(who.accountId, who.organizationId, { chats: structuredClone(snapshot(rows)) });
  if (archived && cloud.history.workspaceId && !rows.some((row) => row.workspaceId === cloud.history.workspaceId)) closeHistory();
  if (needsPoll(rows)) {
    const mine = generation;
    // Each step is a change of its own; without the feed they are asked for.
    later(3000, () => mine === generation && !changesLive() && void loadWorkspaces());
  }
}

function updateRow(row: Workspace) {
  setCloud(draft => { draft["workspaces"]["rows"] = ((rows) => {
    const index = rows.findIndex((old) => old.workspaceId === row.workspaceId);
    if (index < 0) return [row, ...rows];
    const next = rows.slice();
    next[index] = { ...row, title: row.title ?? rows[index]!.title };
    return next;
  })(draft["workspaces"]["rows"]); });
}

// One command id per workspace action, kept until it resolves, so a retry repeats the same request.
const commands = new Map<string, string>();
export type WorkspaceAction = "archive" | "restore" | "delete" | "cleanup" | "pause";
export const workspaceBusy = () => Object.values(cloud.workspaces.pending).some(Boolean);
async function workspaceAction(id: string, action: WorkspaceAction) {
  const who = owner();
  if (!who || cloud.workspaces.pending[id]) return;
  const method = { archive: M.CLOUD_ARCHIVE, restore: M.CLOUD_UNARCHIVE, delete: M.CLOUD_DELETE, cleanup: M.CLOUD_CLEANUP_MIRROR, pause: M.CLOUD_PAUSE }[action];
  const commandKey = `${action}:${id}`;
  let command = commands.get(commandKey);
  if (!command) commands.set(commandKey, (command = newId()));
  setCloud(draft => { Object.assign(draft["workspaces"], { rowError: null }); });
  setCloud(draft => { draft["workspaces"]["pending"][id] = action; });
  const params = action === "cleanup" ? { workspaceId: id } : { workspaceId: id, commandId: command };
  const result = await call<{ workspace?: Workspace }>(method, params, who, false);
  if (!result) return false;
  // Store setters merge objects, so a removed key must be cleared explicitly.
  setCloud(draft => { draft["workspaces"]["pending"][id] = undefined; });
  if ("error" in result) { setCloud(draft => { draft["workspaces"]["rowError"] = { id, message: result.error }; }); return false; }
  const workspace = (result.value as { workspace?: Workspace } | null)?.workspace;
  if ((action === "archive" || action === "restore") && (!boundReply(result.value, who) || workspace?.workspaceId !== id)) {
    setCloud(draft => { draft.workspaces.rowError = { id, message: "The workspace change could not be verified. Refresh to check its state." }; });
    return false;
  }
  commands.delete(commandKey);
  if (workspace && typeof workspace.workspaceId === "string") {
    if (action === "archive" || action === "restore") workspaceWrites.set(id, { row: structuredClone(snapshot(workspace)), until: Date.now() + 60_000 });
    updateRow(workspace);
  }
  if (action === "restore" && cloud.history.workspaceId === id) closeHistory();
  void loadWorkspaces();
  return true;
}

export function archiveWorkspace(id: string) {
  const who = owner();
  if (!who || cloud.workspaces.pending[id]) return;
  const mine = generation;
  const valid = () => generation === mine && ownerKey(owner()) === ownerKey(who);
  const pending = workspaceAction(id, "archive");
  void pending.then(applied => { if (!applied && valid()) toast(cloud.workspaces.rowError?.message ?? "Could not archive this cloud chat", "danger"); });
  rememberSidebarUndo("Cloud chat archived", () => {
    void pending.then(applied => { if (applied && valid()) void workspaceAction(id, "restore").then(restored => { if (!restored && valid()) toast(cloud.workspaces.rowError?.message ?? "Could not restore this cloud chat", "danger"); }); });
  }, valid);
}

export const restoreWorkspace = (id: string) => workspaceAction(id, "restore");
export const deleteWorkspace = (id: string) => workspaceAction(id, "delete");
export const retryCleanup = (id: string) => workspaceAction(id, "cleanup");
export const pauseWorkspace = (id: string) => workspaceAction(id, "pause");

// Saved history ----------------------------------------------------------------------------------

interface HistoryCursor {
  runtimeGeneration: number;
  epoch: string;
  version: number;
}
interface CachedHistory {
  head: Head;
  cursor: HistoryCursor | null;
}
const MAX_HISTORY_CACHE = 32;
const historyCache = new Map<string, CachedHistory>();

function historyCacheKey(who: Owner, workspaceId: string, sessionId: string | null): string {
  return `${ownerKey(who)}:${workspaceId}:${sessionId ?? ""}`;
}
function touchHistoryCache(key: string): CachedHistory | undefined {
  const entry = historyCache.get(key);
  if (!entry) return undefined;
  historyCache.delete(key);
  historyCache.set(key, entry);
  return entry;
}
function storeHistoryCache(key: string, entry: CachedHistory) {
  historyCache.delete(key);
  historyCache.set(key, entry);
  while (historyCache.size > MAX_HISTORY_CACHE) {
    const oldest = historyCache.keys().next().value;
    if (oldest === undefined) break;
    historyCache.delete(oldest);
  }
}
function extractHistoryCursor(value: Record<string, unknown>, head?: Head | null): HistoryCursor | null {
  const headRecord = head as (Head & { runtimeGeneration?: unknown; cursor?: { epoch?: unknown; version?: unknown } }) | null | undefined;
  const cursorObj = (headRecord?.cursor ?? value.cursor) as { epoch?: unknown; version?: unknown; runtimeGeneration?: unknown } | undefined;
  const generation =
    typeof headRecord?.runtimeGeneration === "number"
      ? headRecord.runtimeGeneration
      : typeof value.runtimeGeneration === "number"
        ? value.runtimeGeneration
        : typeof cursorObj?.runtimeGeneration === "number"
          ? cursorObj.runtimeGeneration
          : null;
  const epoch = typeof cursorObj?.epoch === "string" && cursorObj.epoch ? cursorObj.epoch : null;
  const version = typeof cursorObj?.version === "number" ? cursorObj.version : null;
  return generation !== null && epoch !== null && version !== null
    ? { runtimeGeneration: generation, epoch, version }
    : null;
}

let historyRevision = 0;
export async function openHistory(workspaceId: string, sessionId: string | null = null) {
  const who = owner();
  if (!who) return;
  const mine = ++historyRevision;
  const requestedKey = historyCacheKey(who, workspaceId, sessionId);
  const cached = touchHistoryCache(requestedKey);
  setCloud(draft => {
    Object.assign(draft["history"], {
      workspaceId,
      sessionId: cached ? cached.head.sessionId : sessionId,
      head: cached ? structuredClone(cached.head) : sessionId ? cloud.history.head : null,
      loading: !cached,
      error: null,
    });
  });
  const params: Record<string, unknown> = sessionId ? { workspaceId, sessionId } : { workspaceId };
  if (cached?.cursor) params.knownCursor = cached.cursor;
  const result = await call<{
    head?: Head;
    workspace?: Workspace;
    notModified?: boolean;
    queuePaused?: boolean;
    runtimeGeneration?: number;
    cursor?: { epoch?: string; version?: number };
  }>(M.CLOUD_HISTORY, params, who, false);
  if (!result || mine !== historyRevision) return;
  setCloud(draft => { draft["history"]["loading"] = false; });
  if ("error" in result) {
    historyCache.delete(requestedKey);
    setCloud(draft => { draft["history"]["error"] = result.error; });
    return;
  }
  const reply = result.value;
  if (reply.notModified === true && cached) {
    const nextCursor = extractHistoryCursor(reply as Record<string, unknown>) ?? cached.cursor;
    const nextHead: Head = typeof reply.queuePaused === "boolean" && cached.head.queuePaused !== reply.queuePaused
      ? { ...cached.head, queuePaused: reply.queuePaused }
      : cached.head;
    const entry = { head: structuredClone(nextHead), cursor: nextCursor };
    storeHistoryCache(requestedKey, entry);
    storeHistoryCache(historyCacheKey(who, workspaceId, nextHead.sessionId), entry);
    setCloud(draft => {
      if (typeof reply.queuePaused === "boolean" && draft["history"]["head"]) {
        draft["history"]["head"]["queuePaused"] = reply.queuePaused;
      }
      const row = draft.workspaces.rows.find((r) => r.workspaceId === workspaceId);
      const title = reply.workspace?.title ?? nextHead.chat?.title;
      if (row && title) updateRow({ ...row, title });
    });
    return;
  }
  const head = reply.head;
  if (!head || head.workspaceId !== workspaceId || !Array.isArray(head.transcript?.reset)) {
    historyCache.delete(requestedKey);
    setCloud(draft => { draft["history"]["error"] = "Saved cloud history is invalid."; });
    return;
  }
  const cursor = extractHistoryCursor(reply as Record<string, unknown>, head);
  const entry = { head: structuredClone(head), cursor };
  storeHistoryCache(requestedKey, entry);
  storeHistoryCache(historyCacheKey(who, workspaceId, head.sessionId), entry);
  setCloud(draft => {
    (() => { (() => { const next = structuredClone(head); if (draft["history"]["head"] == null) draft["history"]["head"] = next; else reconcile(next)(draft["history"]["head"]); })(); })();
    (() => { draft["history"]["sessionId"] = head.sessionId; })();
    const row = draft.workspaces.rows.find((r) => r.workspaceId === workspaceId);
    if (row && head.chat?.title) updateRow({ ...row, title: head.chat.title });
  });
}
export function closeHistory() {
  historyRevision++;
  setCloud(draft => { (() => { const next = { workspaceId: null, sessionId: null, head: null, loading: false, error: null }; if (draft["history"] == null) draft["history"] = next; else reconcile(next)(draft["history"]); })(); });
}

// Launching cloud chats --------------------------------------------------------------------------

export async function loadContext() {
  const who = owner();
  if (!who || cloud.context.loading) return;
  setCloud(draft => { Object.assign(draft["context"], { loaded: true, loading: true, error: null }); });
  const result = await call<unknown>(M.CLOUD_CONTEXT, {}, who, false);
  if (!result) return;
  setCloud(draft => { draft["context"]["loading"] = false; });
  if ("error" in result) return setCloud(draft => { draft["context"]["error"] = result.error; });
  const value = result.value as ContextReply;
  if (value.accountId !== who.accountId) return setCloud(draft => { draft["context"]["error"] = "Your account changed. Reopen this view."; });
  if (hostedBrowser()) keepLists(who.accountId, who.organizationId, { context: structuredClone(value) });
  setCloud(draft => { Object.assign(draft["context"], readContext(value)); });
}
interface ContextReply { accountId?: string; projects?: CloudContextProject[]; agentCatalog?: { providers?: CloudAgent[] }; computerCapabilities?: CloudCapabilities | null }
function readContext(value: ContextReply) {
  return {
    projects: Array.isArray(value.projects) ? value.projects : [],
    agents: Array.isArray(value.agentCatalog?.providers) ? value.agentCatalog!.providers! : [],
    capabilities: value.computerCapabilities && typeof value.computerCapabilities === "object" ? value.computerCapabilities : null,
    launch: structuredClone(value) as LaunchContext,
  };
}

export interface LaunchDraft {
  project: CloudContextProject;
  agent: string;
  model: string;
  branch: string;
  runtimeMode: "approval-required" | "auto" | "full-access";
  text: string;
  /** A setup chat configures the account's machine image (crates/protocol machine_setup.rs PURPOSE). */
  purpose?: "machine-setup" | "intern";
  /** What the model picker decided. Without it only the agent and model are named. */
  choice?: LaunchChoice;
  providerId?: string;
  sizeId?: string;
  baseRef?: string;
  files?: Attachment[];
}
const launchFiles = new Map<string, { staged: Attachment[]; files?: UploadFile[] }>();
/** The server answers a create within this; after it, Retry checks the same request. */
const CREATE_DEADLINE = 90_000;
const UNCONFIRMED = "Cloud didn't confirm this chat in time. Retry checks the same request.";
const drafts = new Map<string, Record<string, unknown>>();

/** Starts a cloud chat. A failed or uncertain launch keeps its idempotency key for a safe retry. */
export async function launch(draft: LaunchDraft | null, retryKey?: string) {
  const who = owner();
  if (!who) return;
  let key = retryKey;
  if (!key) {
    if (!draft) return;
    key = newId();
    const project = draft.project;
    // New computers run where the server says; the project's bound provider is the fallback.
    const providerId = draft.providerId ?? defaultProvider(cloud.context.capabilities) ?? project.providerId;
    if (draft.files?.length) launchFiles.set(key, { staged: draft.files });
    drafts.set(key, {
      projectId: project.projectId,
      providerId,
      baseRef: draft.baseRef?.trim() || (project.defaultBranch ?? "main"),
      ...(draft.sizeId ? { sizeId: draft.sizeId } : {}),
      // Messages after the first only reach a chat that started this way.
      ...(serverAdmits(cloud.context.launch, providerId) ? { initialMessageDelivery: "server-admitted-v2" } : {}),
      ...(draft.branch.trim() ? { branch: draft.branch.trim() } : {}),
      ...(draft.choice ? launchFields(draft.choice) : { agent: draft.agent, model: draft.model }),
      runtimeMode: draft.runtimeMode,
      idempotencyKey: key,
      firstMessage: draft.text,
      ...(draft.purpose ? { purpose: draft.purpose } : {}),
    });
    setCloud(storeDraft => { storeDraft["launches"] = ((list) => [
      { key: key!, createdAt: Date.now(), projectId: project.projectId, text: draft.text, repository: project.displayName ?? project.name ?? "Repository", state: "sending", message: "Accepting first message…", workspaceId: null },
      ...list,
    ])(storeDraft["launches"]); });
  } else {
    setCloud(draft => { for (const row of draft["launches"]) if (((row) => row.key === key)(row)) Object.assign(row, { state: "sending", message: "Accepting first message…" }); });
  }
  const body = drafts.get(key);
  if (!body) return;
  const mine = generation;
  try {
    const held = launchFiles.get(key);
    if (held && !held.files) {
      held.files = await describeFiles(held.staged);
      Object.assign(body, { attachmentTransfers: [], pendingAttachments: pendingAttachments(held.files) });
    }
    if (mine !== generation) return;
    const reply = await rpc.call<{ accountId?: string; workspace?: Workspace | { workspace?: Workspace } }>(M.CLOUD_CREATE, bound(who, body), { timeoutMs: CREATE_DEADLINE });
    if (mine !== generation) return;
    if (reply?.accountId !== who.accountId) throw new Error("Your account changed. Reopen this view.");
    const raw = reply.workspace as (Workspace & { workspace?: Workspace }) | undefined;
    const workspace = raw?.workspace ?? raw;
    drafts.delete(key);
    launchFiles.delete(key);
    if (held?.files && workspace?.workspaceId) startUpload(workspace.workspaceId, { who, files: held.files, staged: held.staged, text: String(body.firstMessage ?? "") });
    setCloud(draft => { for (const row of draft["launches"]) if (((row) => row.key === key)(row)) Object.assign(row, { state: "accepted", message: "Preparing cloud workspace…", workspaceId: workspace?.workspaceId ?? null }); });
    if (workspace?.workspaceId) updateRow(workspace as Workspace);
    void loadWorkspaces();
  } catch (error) {
    if (mine !== generation) return;
    const uncertain = (error as { outcomeUnknown?: boolean }).outcomeUnknown === true;
    setCloud(draft => { for (const row of draft["launches"]) if (((row) => row.key === key)(row)) Object.assign(row, {
      state: uncertain ? "uncertain" : "failed",
      message: uncertain
        ? errorText(error).startsWith("Request timed out") ? UNCONFIRMED : "The connection dropped before the cloud confirmed this chat. Retry sends the same request, so it cannot start twice."
        : serverRefusal(errorText(error)) ?? cloudErrorText(errorText(error)),
    }); });
  }
}

export function dismissLaunch(key: string) {
  const row = cloud.launches.find(row => row.key === key);
  if (!row || row.state === "sending") return;
  const saved = structuredClone(snapshot(row));
  const body = drafts.get(key);
  const mine = generation;
  drafts.delete(key);
  setCloud(draft => { draft.launches = draft.launches.filter(row => row.key !== key); });
  // eslint-disable-next-line solid/reactivity -- Undo restores this snapshot only when the user invokes it.
  rememberSidebarUndo("Draft dismissed", () => {
    if (cloud.launches.some(row => row.key === key)) return;
    if (body) drafts.set(key, body);
    setCloud(draft => { draft.launches = [saved, ...draft.launches]; });
  }, () => generation === mine);
}

// Repositories and image -------------------------------------------------------------------------

export function canManageRepositories() {
  const who = owner();
  return !!who && (!who.organizationId || cloud.repos.github?.canManageInstallations === true);
}

export async function loadRepositories() {
  const who = owner();
  if (!who || cloud.repos.listing || cloud.repos.githubLoading) return;
  setCloud(draft => { Object.assign(draft["repos"], { loaded: true, listing: true, githubLoading: true, error: null }); });
  void loadImage();
  // Image builds send the provider new computers run on.
  if (!cloud.context.loaded) void loadContext();
  const [list, github] = await Promise.all([call<unknown>(M.CLOUD_PROJECTS, {}, who), call<unknown>(M.CLOUD_GITHUB, {}, who)]);
  if (!list || !github) return;
  setCloud(draft => {
    (() => { Object.assign(draft["repos"], { listing: false, githubLoading: false }); })();
    if ("error" in list) (() => { draft["repos"]["error"] = list.error; })();
    else {
      const projects = data<{ projects?: CloudProject[] }>(list.value)?.projects;
      if (Array.isArray(projects)) (() => { (() => { const next = projects; if (draft["repos"]["projects"] == null) draft["repos"]["projects"] = next; else reconcile(next, "projectId")(draft["repos"]["projects"]); })(); })();
      else (() => { draft["repos"]["error"] = "Repository list is unavailable. Refresh and try again."; })();
    }
    if ("error" in github) (() => { draft["repos"]["error"] = github.error; })();
    else {
      const catalog = data<GithubCatalog>(github.value);
      if (catalog && Array.isArray(catalog.installations) && Array.isArray(catalog.repositories)) (() => { (() => { const next = catalog; if (draft["repos"]["github"] == null) draft["repos"]["github"] = next; else reconcile(next)(draft["repos"]["github"]); })(); })();
      else (() => { draft["repos"]["error"] = "GitHub repository list is unavailable. Refresh and try again."; })();
    }
  });
}

const connectKeys = new Map<string, string>();
/** Connects repositories one at a time, as desktop does, so each result is verified before the next. */
export async function connectRepositories(repos: GithubRepository[]) {
  const who = owner();
  if (!who || cloud.repos.connecting.length || !canManageRepositories()) return;
  setCloud(draft => { Object.assign(draft["repos"], { connecting: repos.map((r) => r.nameWithOwner), error: null, notice: null }); });
  for (const repo of repos) {
    const name = repo.nameWithOwner.toLowerCase();
    let key = connectKeys.get(name);
    if (!key) connectKeys.set(name, (key = newId()));
    const result = await call<unknown>(
      M.CLOUD_PROJECT_CONNECT,
      { repositoryUrl: repo.httpsUrl, defaultBranch: repo.defaultBranch, visibility: repo.isPrivate ? "private" : "public", idempotencyKey: key },
      who,
    );
    if (!result) return;
    if ("error" in result) {
      setCloud(draft => { Object.assign(draft["repos"], { connecting: [], error: result.error }); });
      return;
    }
    const project = data<CloudProject>(result.value);
    if (!project?.projectId) {
      setCloud(draft => { Object.assign(draft["repos"], { connecting: [], error: "The repository result could not be verified. Refresh before retrying." }); });
      return;
    }
    connectKeys.delete(name);
    setCloud(draft => {
      (() => { draft["repos"]["projects"] = ((list) => [...list.filter((p) => p.projectId !== project.projectId), project])(draft["repos"]["projects"]); })();
      (() => { draft["repos"]["connecting"] = ((list) => list.filter((n) => n !== repo.nameWithOwner))(draft["repos"]["connecting"]); })();
      (() => { draft["repos"]["notice"] = "Repository added."; })();
    });
  }
  void loadImage();
}

export async function removeRepository(projectId: string) {
  const who = owner();
  if (!who || cloud.repos.removing || !canManageRepositories()) return;
  setCloud(draft => { Object.assign(draft["repos"], { removing: projectId, error: null, notice: null }); });
  const result = await call<unknown>(M.CLOUD_PROJECT_REMOVE, { projectId }, who);
  if (!result) return;
  setCloud(draft => { draft["repos"]["removing"] = null; });
  if ("error" in result) return setCloud(draft => { draft["repos"]["error"] = result.error; });
  const project = data<CloudProject>(result.value);
  if (!project?.projectId) return setCloud(draft => { draft["repos"]["error"] = "The repository result could not be verified. Refresh before retrying."; });
  setCloud(draft => {
    (() => { draft["repos"]["projects"] = ((list) => list.filter((p) => p.projectId !== project.projectId))(draft["repos"]["projects"]); })();
    (() => { draft["repos"]["notice"] = "Repository removed. Existing chats are preserved."; })();
  });
  void loadImage();
}

let imageFailures = 0;
export async function loadImage() {
  const who = owner();
  // The hosted controller has no saved images: the base computer replaced them.
  if (!who || hostedBrowser() || cloud.image.loading || cloud.image.building || cloud.image.deleting) return;
  setCloud(draft => { draft["image"]["loading"] = true; });
  receiveImage(await call<unknown>(M.CLOUD_IMAGE, {}, who), "image");
}

function receiveImage(result: { value: unknown } | { error: string } | null, kind: "image" | "build" | "delete") {
  if (!result) return;
  setCloud(draft => { Object.assign(draft["image"], { loading: false, building: false, deleting: false }); });
  if ("error" in result) {
    imageFailures++;
    setCloud(draft => { draft["image"]["error"] = result.error; });
  } else {
    const image = data<AccountImage>(result.value);
    if (!image || typeof image.state !== "string" || !Array.isArray(image.builds)) {
      imageFailures++;
      setCloud(draft => { draft["image"]["error"] = "Image status could not be verified. Refresh and try again."; });
    } else {
      imageFailures = 0;
      if (kind === "build") buildKey = null;
      setCloud(draft => {
        (() => { (() => { const next = image; if (draft["image"]["value"] == null) draft["image"]["value"] = next; else reconcile(next)(draft["image"]["value"]); })(); })();
        (() => { draft["image"]["error"] = null; })();
      });
    }
  }
  const value = result && "value" in result ? data<AccountImage>(result.value) : cloud.image.value;
  if (value && (value.state === "building" || value.storage?.state === "deleting") && imageFailures < 3) {
    const mine = generation;
    later(2000, () => mine === generation && void loadImage());
  }
}

let buildKey: { mode: string; key: string } | null = null;
export const buildRetry = () => buildKey !== null;
export async function buildImage(mode: "update" | "rebuild") {
  const who = owner();
  const value = cloud.image.value;
  if (!who || cloud.image.loading || cloud.image.building || cloud.image.deleting || !canManageRepositories() || !cloud.repos.projects.length) return;
  if (!value || value.state === "building" || value.state === "auth-broken") return;
  if (!buildKey) buildKey = { mode, key: newId() };
  setCloud(draft => { Object.assign(draft["image"], { building: true, error: null }); });
  // Without a known provider the server builds for its default.
  const providerId = defaultProvider(cloud.context.capabilities) ?? value.providerId ?? null;
  receiveImage(
    await call<unknown>(M.CLOUD_IMAGE_BUILD, { mode: buildKey.mode, ...(providerId ? { providerId } : {}), idempotencyKey: buildKey.key }, who),
    "build",
  );
}

export async function deleteImage(snapshotId: string) {
  const who = owner();
  if (!who || cloud.image.loading || cloud.image.building || cloud.image.deleting || !canManageRepositories()) return;
  if (cloud.image.value?.storage?.snapshotId !== snapshotId) return;
  setCloud(draft => { Object.assign(draft["image"], { deleting: true, error: null }); });
  receiveImage(await call<unknown>(M.CLOUD_IMAGE_DELETE, { snapshotId }, who), "delete");
}

export const clearRepoNotice = () => setCloud(draft => { Object.assign(draft["repos"], { notice: null, error: null }); });
export const clearBillingNotice = () => setCloud(draft => { Object.assign(draft["billing"], { notice: null, error: null }); });

// GitHub connection ------------------------------------------------------------------------------

const operationLive = (op: GithubOperation | null) => !!op && ["created", "authorizing", "exchanging"].includes(op.state);
function pollGithub() {
  const mine = generation;
  later(2000, () => {
    if (mine !== generation || !operationLive(cloud.githubConnect.operation)) return;
    const expiry = cloud.githubConnect.operation?.expiresAt;
    if (typeof expiry === "number" && expiry <= Date.now()) return setCloud(draft => { if (draft["githubConnect"]["operation"]) draft["githubConnect"]["operation"]["state"] = "expired"; });
    void githubAction("status");
  });
}

/** Opens GitHub in a new tab; the operation then moves through authorizing, choosing and confirming. */
export async function connectGithub() {
  const who = owner();
  if (!who || cloud.githubConnect.busy || !canManageRepositories()) return;
  setCloud(draft => { Object.assign(draft["githubConnect"], { busy: "start", error: null, operation: null }); });
  const result = await call<unknown>(M.CLOUD_GITHUB_INSTALL, {}, who);
  if (!result) return;
  setCloud(draft => { draft["githubConnect"]["busy"] = null; });
  if ("error" in result) return setCloud(draft => { draft["githubConnect"]["error"] = result.error; });
  const reply = data<{ url?: unknown; operationId?: unknown; expiresAt?: unknown }>(result.value);
  if (typeof reply?.url !== "string" || !reply.url.startsWith("https://")) return setCloud(draft => { draft["githubConnect"]["error"] = "GitHub returned an invalid connection link. Try again."; });
  openExternal(reply.url);
  if (typeof reply.operationId === "string") {
    const operation: GithubOperation = { operationId: reply.operationId, state: "authorizing", expiresAt: typeof reply.expiresAt === "number" ? reply.expiresAt : null };
    setCloud(draft => { draft["githubConnect"]["operation"] = operation; });
    pollGithub();
  }
}

export async function githubAction(action: "status" | "select" | "confirm" | "cancel", extra: { installationId?: number; confirmationCode?: string } = {}) {
  const who = owner();
  const operation = cloud.githubConnect.operation;
  if (!who || !operation || (cloud.githubConnect.busy && cloud.githubConnect.busy !== "status")) return;
  if (action === "confirm" && !extra.confirmationCode?.trim()) return setCloud(draft => { draft["githubConnect"]["error"] = "Enter the code shown in the GitHub tab."; });
  setCloud(draft => { Object.assign(draft["githubConnect"], { busy: action, error: null }); });
  const result = await call<unknown>(M.CLOUD_GITHUB_INSTALL, { action, operationId: operation.operationId, installationId: extra.installationId ?? null, ...(extra.confirmationCode ? { confirmationCode: extra.confirmationCode.trim() } : {}) }, who);
  if (!result) return;
  // A status reply that lands after a cancel (or a newer connection) describes an operation that is gone.
  if (action === "status" && cloud.githubConnect.operation?.operationId !== operation.operationId) return;
  setCloud(draft => { if (draft["githubConnect"]["busy"] === action) draft["githubConnect"]["busy"] = null; });
  if ("error" in result) {
    setCloud(draft => { draft["githubConnect"]["error"] = result.error; });
    if (action === "status") pollGithub();
    return;
  }
  if (action !== "status") {
    setCloud(draft => { draft["githubConnect"]["operation"] = null; });
    if (action !== "cancel") void loadRepositories();
    return;
  }
  const next = data<GithubOperation>(result.value);
  if (!next || next.operationId !== operation.operationId) return;
  if (next.state === "complete") {
    setCloud(draft => { draft["githubConnect"]["operation"] = null; });
    void loadRepositories();
    return;
  }
  setCloud(draft => { draft["githubConnect"]["operation"] = next; });
  if (operationLive(next)) pollGithub();
}

/** Revokes the person's GitHub authorization; retried while GitHub hasn't confirmed it. */
export async function disconnectGithub() {
  const who = owner();
  if (!who || cloud.githubConnect.busy) return false;
  setCloud(draft => { Object.assign(draft["githubConnect"], { busy: "disconnect", error: null }); });
  const result = await call<unknown>(M.CLOUD_GITHUB_INSTALL, { action: "disconnect" }, who);
  if (!result) return false;
  setCloud(draft => { draft["githubConnect"]["busy"] = null; });
  void loadRepositories();
  if ("error" in result) { setCloud(draft => { draft["githubConnect"]["error"] = result.error; }); return false; }
  toast("GitHub disconnected.");
  return true;
}

export const dismissGithubOperation = () => setCloud(draft => { Object.assign(draft["githubConnect"], { operation: null, error: null }); });

// Agent connections -------------------------------------------------------------------------------

export type AgentId = "claude" | "codex" | "grok" | "antigravity";
export interface AgentConnection { connectionId: string; agent: AgentId; method: string; state: string; accountLabel?: string | null; errorCode?: string | null; ownerScope?: "personal" | "workspace" | null; credentialUpdate?: AgentLogin | null }
export type AgentScope = "personal" | "workspace";
export interface AgentLogin { operationId: string; connectionId: string; agent: AgentId; state: string; verificationUrl?: string | null; verificationCode?: string | null; expiresAt: number; errorCode?: string | null; awaitingCode?: boolean }
const [agentState, setAgentState] = createStore({
  loaded: false,
  loading: false,
  connections: [] as AgentConnection[],
  /** Which existing accounts this server can renew in place. */
  supports: { device: false, credential: false },
  login: null as AgentLogin | null,
  /** Sign-ins finished since the page opened, so a dialog knows its own one ended. */
  completed: 0,
  busy: null as AgentId | null,
  error: null as string | null,
});
export { agentState };
createRoot(() => {
  createEffect(() => ownerKey(owner()), (key, previous) => {
    if (key !== previous) setAgentState(draft => { Object.assign(draft, { loaded: false, loading: false, connections: [], login: null, busy: null, error: null }); });
  });
});
export const agentConnected = (agent?: AgentId) => agentState.connections.some(row => row.state === "connected" && (!agent || row.agent === agent));

export async function loadAgents() {
  const who = owner();
  if (!who || agentState.loading) return;
  setAgentState(draft => { Object.assign(draft, { loaded: true, loading: true }); });
  const result = await call<unknown>(M.CLOUD_AGENT_CONNECTIONS, {}, who);
  if (!result) return;
  setAgentState(draft => { draft.loading = false; });
  if ("error" in result) return setAgentState(draft => { draft.error = result.error; });
  const reply = data<{ connections?: AgentConnection[]; supportsDeviceReconnect?: boolean; supportsCredentialReconfiguration?: boolean }>(result.value);
  const rows = reply?.connections;
  if (!Array.isArray(rows)) return setAgentState(draft => { draft.error = "Agent connections could not be verified. Refresh to retry."; });
  setAgentState(draft => { draft.connections = rows.filter(row => row.state !== "revoked"); draft.supports = { device: reply?.supportsDeviceReconnect === true, credential: reply?.supportsCredentialReconfiguration === true }; draft.error = null; });
  // A key is checked after it is saved; follow it until the check ends.
  if (rows.some(verifying)) { const mine = generation; later(2000, () => mine === generation && void loadAgents()); }
}

const loginLive = (login: AgentLogin | null) => !!login && ["queued", "authorizing"].includes(login.state);
function pollAgentLogin() {
  const mine = generation;
  later(2000, async () => {
    const login = agentState.login;
    const who = owner();
    if (mine !== generation || !who || !loginLive(login)) return;
    const result = await call<unknown>(M.CLOUD_AGENT_LOGIN_STATUS, { operationId: login!.operationId }, who);
    // A reply for a login that was cancelled or replaced meanwhile is ignored.
    if (!result || agentState.login?.operationId !== login!.operationId) return;
    if ("error" in result) { setAgentState(draft => { draft.error = result.error; }); return pollAgentLogin(); }
    const next = data<AgentLogin>(result.value);
    if (!next || next.operationId !== login!.operationId) return;
    setAgentState(draft => { draft.login = next; });
    if (next.state === "connected") { setAgentState(draft => { draft.login = null; draft.completed++; }); void loadAgents(); }
    else if (loginLive(next)) pollAgentLogin();
  });
}

/** Device-code sign-in (Codex, Grok): the reply carries the code and the page where it is approved. */
export async function startAgentLogin(agent: AgentId, connectionId: string | null = null) {
  const who = owner();
  if (!who || agentState.busy) return;
  setAgentState(draft => { Object.assign(draft, { busy: agent, error: null, login: null }); });
  const result = await call<unknown>(M.CLOUD_AGENT_LOGIN, { agent, connectionId, connectionScope: "personal", idempotencyKey: newId() }, who);
  if (!result) return;
  setAgentState(draft => { draft.busy = null; });
  if ("error" in result) return setAgentState(draft => { draft.error = result.error; });
  const login = data<AgentLogin>(result.value);
  if (!login?.operationId) return setAgentState(draft => { draft.error = "The sign-in could not be started. Try again."; });
  setAgentState(draft => { draft.login = login; });
  if (loginLive(login)) pollAgentLogin();
  else if (login.state === "connected") { setAgentState(draft => { draft.login = null; draft.completed++; }); void loadAgents(); }
}

/** The code Google's page showed, for agents that sign in with Google. */
export async function submitAgentCode(code: string) {
  const who = owner();
  const login = agentState.login;
  if (!who || !login || agentState.busy || !code.trim()) return;
  setAgentState(draft => { Object.assign(draft, { busy: login.agent, error: null }); });
  const result = await call<unknown>(M.CLOUD_AGENT_LOGIN_CODE, { operationId: login.operationId, code: code.trim() }, who);
  if (!result) return;
  setAgentState(draft => {
    draft.busy = null;
    if ("error" in result) draft.error = result.error;
    else if (draft.login) draft.login.awaitingCode = false;
  });
}

export async function cancelAgentLogin() {
  const who = owner();
  const login = agentState.login;
  setAgentState(draft => { Object.assign(draft, { login: null, error: null }); });
  if (who && login && loginLive(login)) await call<unknown>(M.CLOUD_AGENT_LOGIN_CANCEL, { operationId: login.operationId }, who);
}

/** Token sign-in (Claude setup token, or any agent's API key). */
export async function configureAgent(agent: AgentId, method: "setup-token" | "api-key", secret: string, connectionId: string | null = null, connectionScope: AgentScope = "personal") {
  const who = owner();
  const value = method === "setup-token" ? secret.replace(/\s+/g, "") : secret.trim();
  if (!who || agentState.busy || !value) return false;
  setAgentState(draft => { Object.assign(draft, { busy: agent, error: null }); });
  const result = await call<unknown>(M.CLOUD_AGENT_CONFIGURE, { agent, method, secret: value, connectionId, connectionScope, idempotencyKey: newId() }, who);
  if (!result) return false;
  setAgentState(draft => { draft.busy = null; });
  if ("error" in result) { setAgentState(draft => { draft.error = result.error; }); return false; }
  void loadAgents();
  return true;
}
export async function disconnectAgent(row: AgentConnection) {
  const who = owner();
  if (!who || agentState.busy) return false;
  setAgentState(draft => { Object.assign(draft, { busy: row.agent, error: null }); });
  const result = await call<unknown>(M.CLOUD_AGENT_DISCONNECT, { connectionId: row.connectionId }, who);
  if (!result) return false;
  setAgentState(draft => { draft.busy = null; });
  if ("error" in result) { setAgentState(draft => { draft.error = result.error; }); return false; }
  setAgentState(draft => { draft.connections = draft.connections.filter(other => other.connectionId !== row.connectionId); });
  return true;
}
export const clearAgentError = () => setAgentState(draft => { draft.error = null; });
