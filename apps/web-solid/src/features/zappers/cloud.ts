// The account's Zappers that run in the cloud, each on a computer of its own. The hosted app lists them from the
// service, since their chats and notes live on those computers; opening one shows its computer's own page.
// Follows crates/ui/src/state/cloud_zappers: read every 15 seconds while the page is visible.
import { hostedBrowser } from "@/core/auth";
import { onConnected, rpc } from "@/core/connection";
import { zappersEnabled } from "@/core/experiments";
import { M } from "@/core/methods";
import { navigate, setView } from "@/core/view";
import type { ZapperConfig } from "@/core/zapper-types";
import { bound, boundReply, errorText, owner, ownerKey, type Owner } from "@/features/plugins-cloud/account";
import { offersIn, selectProvider, type LaunchContext, type Offer } from "@/features/composer/cloudLaunch";
import { cloudErrorText } from "@/features/plugins-cloud/cloud/plans";
import { loadWorkspaces } from "@/features/plugins-cloud/cloud/state";
import type { CloudContextProject } from "@/features/plugins-cloud/cloud/types";
import { toast } from "@/ui/primitives";
import { createEffect, createRoot, createStore, reconcile, snapshot } from "solid-js";
import { computerStatus, createBody, mergeZappers, type CloudZapper, type ComputerRow, type ComputerStatus, type LaunchModel, type ZapperSnapshot } from "./cloud-model";

const POLL = 15_000;
export const inCloudComputer = () => location.hash.startsWith("#cloud=");
/** The hosted app itself, not a computer it shows in a frame. Only cloud Zappers exist there. */
export const hostedZappers = () => hostedBrowser() && !inCloudComputer();

const initial = () => ({
  rows: [] as CloudZapper[],
  computers: [] as ComputerRow[],
  loaded: false,
  error: null as string | null,
  creating: false,
  createError: null as string | null,
  deleting: null as string | null,
  deleteError: null as string | null,
  /** What a new Zapper can run on and work in. */
  launch: { loaded: false, loading: false, error: null as string | null, projects: [] as CloudContextProject[], offers: [] as Offer[], provider: null as string | null, /** Why no computer can start now. */ unavailable: null as string | null },
});
const [cloudZappers, setCloudZappers] = createStore(initial());
export { cloudZappers };

let generation = 0;
let timer: ReturnType<typeof setTimeout> | undefined;
let reading = false;
// A Zapper the service hasn't listed yet, or one already deleted, must not flicker back from an older read.
const deleted = new Set<string>();

const active = () => zappersEnabled() && !!owner() && (hostedZappers() || inCloudComputer());
export const cloudZapper = (id: string) => cloudZappers.rows.find(row => row.zapper.id === id);
/** The state of the computer a Zapper lives on; null for one on a computer of the person's own. */
export function computerOf(id: string): ComputerStatus | null {
  const row = cloudZappers.computers.find(item => item.zapperId === id);
  return row ? computerStatus(row.workspace) : null;
}

export async function refreshCloudZappers() {
  const who = owner();
  if (!who || !active() || reading) return;
  const mine = generation;
  reading = true;
  clearTimeout(timer);
  try {
    const reply = await rpc.call<{ zapperComputers?: ComputerRow[] }>(M.CLOUD_ZAPPER_COMPUTERS, bound(who));
    if (mine !== generation) return;
    if (!boundReply(reply, who)) throw new Error("Your workspace changed. Refresh to continue.");
    const listed = (reply as { zapperComputers?: ComputerRow[] }).zapperComputers;
    const computers = (Array.isArray(listed) ? listed : []).filter(row => row?.zapperId && row.workspace?.workspaceId && !deleted.has(row.zapperId));
    // Inside a computer's frame its own engine streams the Zapper; only the computer's state comes from here.
    const snapshots = hostedZappers() ? await readSnapshots(computers, who) : {};
    if (mine !== generation) return;
    show(computers.filter(row => !deleted.has(row.zapperId)), snapshots);
    setCloudZappers(draft => {
      draft.loaded = true;
      draft.error = null;
    });
  } catch (error) {
    if (mine === generation) setCloudZappers(draft => { draft.loaded = true; draft.error = cloudErrorText(errorText(error)); });
  } finally {
    if (mine === generation) { reading = false; schedule(); }
  }
}
/** Rows keep their identity across reads, so an open menu or frame survives the poll. */
function show(computers: ComputerRow[], snapshots: Parameters<typeof mergeZappers>[2]) {
  const rows = mergeZappers(snapshot(cloudZappers.rows) as CloudZapper[], computers, snapshots);
  const key = (item: { workspaceId?: string; id?: string; chatId?: string }) => item.workspaceId ?? item.id ?? item.chatId;
  setCloudZappers(draft => {
    draft.computers = computers;
    reconcile(rows, key)(draft.rows);
  });
}
async function readSnapshots(computers: ComputerRow[], who: Owner) {
  const entries = await Promise.all(computers.filter(row => computerStatus(row.workspace)).map(async row => {
    const id = row.workspace.workspaceId;
    try {
      const reply = await rpc.call<{ accountId?: string; zappers?: ZapperSnapshot[] }>(M.CLOUD_ZAPPERS, bound(who, { workspaceId: id }));
      return [id, reply?.accountId === who.accountId && Array.isArray(reply.zappers) ? reply.zappers : null] as const;
    } catch { return [id, null] as const; }
  }));
  return Object.fromEntries(entries);
}
function schedule() {
  clearTimeout(timer);
  if (active() && !document.hidden) timer = setTimeout(() => void refreshCloudZappers(), POLL);
}

/** Reads the repositories and the models this account can start a Zapper with. */
export async function loadLaunchOptions() {
  const who = owner();
  if (!who || cloudZappers.launch.loading) return;
  const mine = generation;
  setCloudZappers(draft => { draft.launch.loading = true; draft.launch.error = null; });
  try {
    const context = await rpc.call<LaunchContext & { accountId?: string; projects?: CloudContextProject[] }>(M.CLOUD_CONTEXT, bound(who));
    if (mine !== generation) return;
    if (context?.accountId !== who.accountId) throw new Error("Your account changed. Reopen this view.");
    const projects = Array.isArray(context.projects) ? context.projects : [];
    const host = selectProvider(context);
    const provider = "provider" in host ? host.provider : null;
    setCloudZappers(draft => { Object.assign(draft.launch, { loaded: true, loading: false, projects, provider, unavailable: "reason" in host ? host.reason : null, offers: offersIn(context, provider) }); });
  } catch (error) {
    if (mine === generation) setCloudZappers(draft => { Object.assign(draft.launch, { loaded: true, loading: false, error: cloudErrorText(errorText(error)) }); });
  }
}

/** Starts a Zapper's computer. Sending the same id again never starts a second one. */
export async function createCloudZapper(id: string, config: ZapperConfig, project: CloudContextProject, model: LaunchModel) {
  const who = owner();
  if (!who || cloudZappers.creating) return false;
  const mine = generation;
  const body = createBody(id, config, project, cloudZappers.launch.provider, model);
  setCloudZappers(draft => { draft.creating = true; draft.createError = null; });
  try {
    const reply = await rpc.call<{ accountId?: string; workspace?: ComputerRow["workspace"] & { workspace?: ComputerRow["workspace"] } }>(M.CLOUD_CREATE, bound(who, body));
    if (mine !== generation) return false;
    if (reply?.accountId !== who.accountId) throw new Error("Your account changed. Reopen this view.");
    const workspace = reply.workspace?.workspace ?? reply.workspace;
    setCloudZappers(draft => { draft.creating = false; });
    if (workspace?.workspaceId) {
      const row: ComputerRow = { zapperId: id, workspace: { workspaceId: workspace.workspaceId, state: workspace.state ?? "starting", desiredState: workspace.desiredState ?? "running" }, launch: body.zapper as ComputerRow["launch"] };
      show([...(snapshot(cloudZappers.computers) as ComputerRow[]).filter(item => item.zapperId !== id), row], {});
    }
    void refreshCloudZappers();
    return true;
  } catch (error) {
    if (mine !== generation) return false;
    const uncertain = (error as { outcomeUnknown?: boolean }).outcomeUnknown === true;
    setCloudZappers(draft => {
      draft.creating = false;
      draft.createError = uncertain ? "The connection dropped before Cloud confirmed this Zapper. Create it again: the same request can't start two." : cloudErrorText(errorText(error));
    });
    return false;
  }
}

/** Deletes the Zapper together with its computer. */
export async function deleteCloudZapper(id: string) {
  const who = owner();
  if (!who || cloudZappers.deleting) return false;
  const mine = generation;
  setCloudZappers(draft => { draft.deleting = id; draft.deleteError = null; });
  try {
    const reply = await rpc.call<unknown>(M.CLOUD_ZAPPER_COMPUTER_DELETE, bound(who, { zapperId: id }));
    if (mine !== generation) return false;
    if (!boundReply(reply, who)) throw new Error("Your workspace changed. Refresh to continue.");
    forget(id);
    tellHost({ kind: "deleted", zapperId: id });
    return true;
  } catch (error) {
    if (mine === generation) setCloudZappers(draft => { draft.deleting = null; draft.deleteError = cloudErrorText(errorText(error)); });
    return false;
  }
}
function forget(id: string) {
  deleted.add(id);
  setCloudZappers(draft => {
    draft.deleting = null;
    draft.computers = draft.computers.filter(row => row.zapperId !== id);
    draft.rows = draft.rows.filter(row => row.zapper.id !== id);
  });
}
export const clearCloudZapperError = () => setCloudZappers(draft => { draft.createError = null; draft.deleteError = null; });

export function openCloudZapper(id: string) {
  setView(draft => { draft.selectedChatId = null; });
  navigate({ kind: "zappers", zapperId: id });
}
/** A cloud Zapper's thread has a computer of its own; it never opens on the Zapper's. */
export async function openCloudThread(zapperId: string, chatId: string) {
  let thread = cloudZapper(zapperId)?.threads[chatId];
  if (!thread) { await refreshCloudZappers(); await Promise.resolve(); thread = cloudZapper(zapperId)?.threads[chatId]; }
  if (!thread) return toast("Thread is starting…");
  void loadWorkspaces();
  setView(draft => { draft.selectedChatId = null; });
  navigate({ kind: "cloudTask", workspaceId: thread.workspaceId });
}

// ── A computer's frame and the app around it ─────────────────────────────
type HostMessage = { kind: "deleted"; zapperId: string } | { kind: "thread"; zapperId: string; chatId: string };
const CHANNEL = "zuse.cloud-zapper";
export function tellHost(message: HostMessage) {
  if (inCloudComputer() && window.parent !== window) window.parent.postMessage({ channel: CHANNEL, ...message }, location.origin);
}
if (typeof window !== "undefined") window.addEventListener("message", event => {
  const message = event.data as (HostMessage & { channel?: string }) | null;
  if (event.origin !== location.origin || message?.channel !== CHANNEL || !hostedZappers() || !cloudZapper(message.zapperId)) return;
  if (message.kind === "thread" && typeof message.chatId === "string") void openCloudThread(message.zapperId, message.chatId);
  if (message.kind === "deleted") {
    forget(message.zapperId);
    navigate({ kind: "zappers", zapperId: "" });
  }
});

const restart = () => { generation++; reading = false; clearTimeout(timer); };
createRoot(() => {
  createEffect(() => [ownerKey(owner()), active()] as const, ([key, on], previous) => {
    if (key !== previous?.[0]) { restart(); deleted.clear(); setCloudZappers(draft => { Object.assign(draft, initial()); }); }
    if (on) void refreshCloudZappers();
  });
});
onConnected(() => {
  restart();
  setCloudZappers(draft => { draft.creating = false; draft.deleting = null; draft.launch.loading = false; });
  void refreshCloudZappers();
});
if (typeof document !== "undefined") document.addEventListener("visibilitychange", () => { if (document.hidden) clearTimeout(timer); else void refreshCloudZappers(); });
