// The account's Interns that run in the cloud, each on a computer of its own. The hosted app lists them from the
// service, since their chats and notes live on those computers; opening one shows its computer's own page.
// Follows crates/ui/src/state/cloud_interns: read when a computer changed, and by timer while the page is visible.
import { hostedBrowser } from "@/core/auth";
import { onConnected, rpc } from "@/core/connection";
import { internsEnabled } from "@/core/experiments";
import { M } from "@/core/methods";
import { navigate, setView } from "@/core/view";
import type { InternConfig } from "@/core/intern-types";
import { bound, boundReply, errorText, owner, ownerKey, type Owner } from "@/features/plugins-cloud/account";
import { offersIn, selectProvider, type LaunchContext, type Offer } from "@/features/composer/cloudLaunch";
import { changesLive, followChanges } from "@/features/plugins-cloud/changes";
import { cloudErrorText } from "@/features/plugins-cloud/cloud/plans";
import { loadWorkspaces } from "@/features/plugins-cloud/cloud/state";
import type { CloudContextProject } from "@/features/plugins-cloud/cloud/types";
import { toast } from "@/ui/primitives";
import { createEffect, createRoot, createStore, reconcile, snapshot } from "solid-js";
import { computerStatus, computersFromWire, createBody, launchFromWire, mergeInterns, snapshotsFromWire, type CloudIntern, type ComputerRow, type ComputerStatus, type LaunchModel } from "./cloud-model";

const POLL = 15_000;
/** Their computers are told as changes; only what an Intern does on one still has to be asked for. */
const POLL_LIVE = 60_000;
export const inCloudComputer = () => location.hash.startsWith("#cloud=");
/** The hosted app itself, not a computer it shows in a frame. Only cloud Interns exist there. */
export const hostedInterns = () => hostedBrowser() && !inCloudComputer();

const initial = () => ({
  rows: [] as CloudIntern[],
  computers: [] as ComputerRow[],
  loaded: false,
  error: null as string | null,
  creating: false,
  createError: null as string | null,
  deleting: null as string | null,
  deleteError: null as string | null,
  /** What a new Intern can run on and work in. */
  launch: { loaded: false, loading: false, error: null as string | null, projects: [] as CloudContextProject[], offers: [] as Offer[], provider: null as string | null, /** Why no computer can start now. */ unavailable: null as string | null },
});
const [cloudInterns, setCloudInterns] = createStore(initial());
export { cloudInterns };

let generation = 0;
let timer: ReturnType<typeof setTimeout> | undefined;
let reading = false;
// An Intern the service hasn't listed yet, or one already deleted, must not flicker back from an older read.
const deleted = new Set<string>();

const active = () => internsEnabled() && !!owner() && (hostedInterns() || inCloudComputer());
export const cloudIntern = (id: string) => cloudInterns.rows.find(row => row.intern.id === id);
/** The state of the computer an Intern lives on; null for one on a computer of the person's own. */
export function computerOf(id: string): ComputerStatus | null {
  const row = cloudInterns.computers.find(item => item.internId === id);
  return row ? computerStatus(row.workspace) : null;
}

export async function refreshCloudInterns() {
  const who = owner();
  if (!who || !active() || reading) return;
  const mine = generation;
  reading = true;
  clearTimeout(timer);
  try {
    const reply = await rpc.call<unknown>(M.CLOUD_INTERN_COMPUTERS, bound(who));
    if (mine !== generation) return;
    if (!boundReply(reply, who)) throw new Error("Your workspace changed. Refresh to continue.");
    const computers = computersFromWire(reply).filter(row => row?.internId && row.workspace?.workspaceId && !deleted.has(row.internId));
    // Inside a computer's frame its own engine streams the Intern; only the computer's state comes from here.
    const snapshots = hostedInterns() ? await readSnapshots(computers, who) : {};
    if (mine !== generation) return;
    show(computers.filter(row => !deleted.has(row.internId)), snapshots);
    setCloudInterns(draft => {
      draft.loaded = true;
      draft.error = null;
    });
  } catch (error) {
    if (mine === generation) setCloudInterns(draft => { draft.loaded = true; draft.error = cloudErrorText(errorText(error)); });
  } finally {
    if (mine === generation) { reading = false; schedule(); }
  }
}
/** Rows keep their identity across reads, so an open menu or frame survives the poll. */
function show(computers: ComputerRow[], snapshots: Parameters<typeof mergeInterns>[2]) {
  const rows = mergeInterns(snapshot(cloudInterns.rows) as CloudIntern[], computers, snapshots);
  const key = (item: { workspaceId?: string; id?: string; chatId?: string }) => item.workspaceId ?? item.id ?? item.chatId;
  setCloudInterns(draft => {
    draft.computers = computers;
    reconcile(rows, key)(draft.rows);
  });
}
async function readSnapshots(computers: ComputerRow[], who: Owner) {
  const entries = await Promise.all(computers.filter(row => computerStatus(row.workspace)).map(async row => {
    const id = row.workspace.workspaceId;
    try {
      const reply = await rpc.call<{ accountId?: string }>(M.CLOUD_INTERNS, bound(who, { workspaceId: id }));
      return [id, reply?.accountId === who.accountId ? snapshotsFromWire(reply) : null] as const;
    } catch { return [id, null] as const; }
  }));
  return Object.fromEntries(entries);
}
function schedule() {
  clearTimeout(timer);
  if (active() && !document.hidden) timer = setTimeout(() => void refreshCloudInterns(), changesLive() ? POLL_LIVE : POLL);
}
if (typeof window !== "undefined") followChanges(["workspace"], () => void refreshCloudInterns(), 5 * 60_000);

/** Reads the repositories and the models this account can start an Intern with. */
export async function loadLaunchOptions() {
  const who = owner();
  if (!who || cloudInterns.launch.loading) return;
  const mine = generation;
  setCloudInterns(draft => { draft.launch.loading = true; draft.launch.error = null; });
  try {
    const context = await rpc.call<LaunchContext & { accountId?: string; projects?: CloudContextProject[] }>(M.CLOUD_CONTEXT, bound(who));
    if (mine !== generation) return;
    if (context?.accountId !== who.accountId) throw new Error("Your account changed. Reopen this view.");
    const projects = Array.isArray(context.projects) ? context.projects : [];
    const host = selectProvider(context);
    const provider = "provider" in host ? host.provider : null;
    setCloudInterns(draft => { Object.assign(draft.launch, { loaded: true, loading: false, projects, provider, unavailable: "reason" in host ? host.reason : null, offers: offersIn(context, provider) }); });
  } catch (error) {
    if (mine === generation) setCloudInterns(draft => { Object.assign(draft.launch, { loaded: true, loading: false, error: cloudErrorText(errorText(error)) }); });
  }
}

/** Starts an Intern's computer. Sending the same id again never starts a second one. */
export async function createCloudIntern(id: string, config: InternConfig, project: CloudContextProject, model: LaunchModel) {
  const who = owner();
  if (!who || cloudInterns.creating) return false;
  const mine = generation;
  const body = createBody(id, config, project, cloudInterns.launch.provider, model);
  setCloudInterns(draft => { draft.creating = true; draft.createError = null; });
  try {
    const reply = await rpc.call<{ accountId?: string; workspace?: ComputerRow["workspace"] & { workspace?: ComputerRow["workspace"] } }>(M.CLOUD_CREATE, bound(who, body));
    if (mine !== generation) return false;
    if (reply?.accountId !== who.accountId) throw new Error("Your account changed. Reopen this view.");
    const workspace = reply.workspace?.workspace ?? reply.workspace;
    setCloudInterns(draft => { draft.creating = false; });
    if (workspace?.workspaceId) {
      const row: ComputerRow = { internId: id, workspace: { workspaceId: workspace.workspaceId, state: workspace.state ?? "starting", desiredState: workspace.desiredState ?? "running" }, launch: launchFromWire(body.zapper) };
      show([...(snapshot(cloudInterns.computers) as ComputerRow[]).filter(item => item.internId !== id), row], {});
    }
    void refreshCloudInterns();
    return true;
  } catch (error) {
    if (mine !== generation) return false;
    const uncertain = (error as { outcomeUnknown?: boolean }).outcomeUnknown === true;
    setCloudInterns(draft => {
      draft.creating = false;
      draft.createError = uncertain ? "The connection dropped before Cloud confirmed this Intern. Create it again: the same request can't start two." : cloudErrorText(errorText(error));
    });
    return false;
  }
}

/** Deletes the Intern together with its computer. */
export async function deleteCloudIntern(id: string) {
  const who = owner();
  if (!who || cloudInterns.deleting) return false;
  const mine = generation;
  setCloudInterns(draft => { draft.deleting = id; draft.deleteError = null; });
  try {
    const reply = await rpc.call<unknown>(M.CLOUD_INTERN_COMPUTER_DELETE, bound(who, { internId: id, zapperId: id }));
    if (mine !== generation) return false;
    if (!boundReply(reply, who)) throw new Error("Your workspace changed. Refresh to continue.");
    forget(id);
    tellHost({ kind: "deleted", internId: id });
    return true;
  } catch (error) {
    if (mine === generation) setCloudInterns(draft => { draft.deleting = null; draft.deleteError = cloudErrorText(errorText(error)); });
    return false;
  }
}
function forget(id: string) {
  deleted.add(id);
  setCloudInterns(draft => {
    draft.deleting = null;
    draft.computers = draft.computers.filter(row => row.internId !== id);
    draft.rows = draft.rows.filter(row => row.intern.id !== id);
  });
}
export const clearCloudInternError = () => setCloudInterns(draft => { draft.createError = null; draft.deleteError = null; });

export function openCloudIntern(id: string) {
  setView(draft => { draft.selectedChatId = null; });
  navigate({ kind: "interns", internId: id });
}
/** A cloud Intern's thread has a computer of its own; it never opens on the Intern's. */
export async function openCloudThread(internId: string, chatId: string) {
  let thread = cloudIntern(internId)?.threads[chatId];
  if (!thread) { await refreshCloudInterns(); await Promise.resolve(); thread = cloudIntern(internId)?.threads[chatId]; }
  if (!thread) return toast("Thread is starting…");
  void loadWorkspaces();
  setView(draft => { draft.selectedChatId = null; });
  navigate({ kind: "cloudTask", workspaceId: thread.workspaceId });
}

// ── A computer's frame and the app around it ─────────────────────────────
type HostMessage = { kind: "deleted"; internId: string } | { kind: "thread"; internId: string; chatId: string };
// The pre-rename channel and id field (`zapperId`), sent beside the current one: a frame and the app
// around it may come from builds on either side of the rename.
const CHANNEL = "zuse.cloud-zapper";
const CHANNELS = [CHANNEL, "zuse.cloud-intern"];
export function tellHost(message: HostMessage) {
  if (inCloudComputer() && window.parent !== window) window.parent.postMessage({ channel: CHANNEL, ...message, zapperId: message.internId }, location.origin);
}
if (typeof window !== "undefined") window.addEventListener("message", event => {
  const raw = event.data as (Partial<HostMessage> & { channel?: string; zapperId?: string }) | null;
  const internId = raw?.internId ?? raw?.zapperId;
  if (event.origin !== location.origin || !CHANNELS.includes(raw?.channel ?? "") || typeof internId !== "string") return;
  const message = { ...raw, internId } as HostMessage;
  if (!hostedInterns() || !cloudIntern(message.internId)) return;
  if (message.kind === "thread" && typeof message.chatId === "string") void openCloudThread(message.internId, message.chatId);
  if (message.kind === "deleted") {
    forget(message.internId);
    navigate({ kind: "interns", internId: "" });
  }
});

const restart = () => { generation++; reading = false; clearTimeout(timer); };
createRoot(() => {
  createEffect(() => [ownerKey(owner()), active()] as const, ([key, on], previous) => {
    if (key !== previous?.[0]) { restart(); deleted.clear(); setCloudInterns(draft => { Object.assign(draft, initial()); }); }
    if (on) void refreshCloudInterns();
  });
});
onConnected(() => {
  restart();
  setCloudInterns(draft => { draft.creating = false; draft.deleting = null; draft.launch.loading = false; });
  void refreshCloudInterns();
});
if (typeof document !== "undefined") document.addEventListener("visibilitychange", () => { if (document.hidden) clearTimeout(timer); else void refreshCloudInterns(); });
