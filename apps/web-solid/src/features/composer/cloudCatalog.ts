// Where the composer's agents and models come from when a chat runs in the cloud: the launch offers for a new chat,
// the computer's own offers for an open one. An open cloud chat's settings are the server's, so a change is kept here
// and travels with the next message (crates/ui/src/pickers/cloud.rs).
import { hostedBrowser } from "@/core/auth";
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { state } from "@/core/store";
import { view } from "@/core/view";
import { readCloudTarget, type CloudTarget } from "@/features/connection/cloud";
import { cloudAvailable } from "@/features/connection/cloud-availability";
import { cloud, loadContext } from "@/features/plugins-cloud/cloud/state";
import { createEffect, createMemo, createRoot, createSignal, createStore } from "solid-js";
import { offersIn, parseOffers, pickerCatalog, selectProvider, type CloudCatalog } from "./cloudLaunch";
import { sameSelection, type RunSelection } from "./cloudSend";

/** Names the cloud where the composer expects a computer. Never sent anywhere. */
export const CLOUD_DEVICE = "cloud:offers";

const [cloudChosen, setCloudChosen] = createSignal(false);
/** On a computer, Cloud is a choice next to it; the hosted app has no other computer, so Cloud is the only one. */
export { cloudChosen, setCloudChosen };
export const cloudTarget = () => cloudAvailable() && !view.selectedChatId && (hostedBrowser() || cloudChosen());

/** The cloud computer this page shows, when it is a cloud chat's own page. */
export const openCloud: CloudTarget | null = (() => {
  try { return readCloudTarget(); } catch { return null; }
})();
export const cloudParams = (target: CloudTarget) => ({ workspaceId: target.workspaceId, expectedAccountId: target.accountId, expectedOrganizationId: target.organizationId });

export const launchProvider = createRoot(() => createMemo(() => selectProvider(cloud.context.launch)));
export const launchOffers = createRoot(() => createMemo(() => {
  const picked = launchProvider();
  return offersIn(cloud.context.launch, "provider" in picked ? picked.provider : null);
}));
const launchCatalog = createRoot(() => createMemo(() => pickerCatalog(launchOffers())));

type Listing = { status: "loading" } | { status: "error"; message: string } | { status: "ready"; value: CloudCatalog };
const [task, setTask] = createSignal<CloudCatalog | null>(null);
let asked = 0;
/** The open computer's own models. Without them the computer's agent lists are used, as before. */
async function loadTask() {
  if (!openCloud) return;
  const mine = ++asked;
  try {
    const reply = await rpc.call<Record<string, unknown>>(M.CLOUD_CONTEXT, cloudParams(openCloud));
    if (mine !== asked || reply?.accountId !== openCloud.accountId || reply.taskWorkspaceId !== openCloud.workspaceId) return;
    const offers = parseOffers(reply.taskOffers);
    const next = pickerCatalog(offers);
    // The account is fixed once a chat runs, so it isn't offered as a choice.
    setTask(next.harnesses.length ? { ...next, accounts: [] } : null);
  } catch {
    // The computer's own lists still work.
  }
}

/** The cloud lists for `deviceId`; null when a computer's own catalog applies. */
export function cloudListing(deviceId: string | null | undefined, force = false): Listing | null {
  if (deviceId === CLOUD_DEVICE) {
    if (force && !cloud.context.loading) void loadContext();
    if (cloud.context.error && !launchCatalog().harnesses.length) return { status: "error", message: cloud.context.error };
    return cloud.context.loaded && cloud.context.launch ? { status: "ready", value: launchCatalog() } : { status: "loading" };
  }
  if (!openCloud) return null;
  if (force) void loadTask();
  const own = task();
  return own && { status: "ready", value: own };
}

export interface Pick { harness: string; model: string | null; reasoning: string | null; modelOptions: Record<string, unknown>; sandbox: string }
const [picks, setPicks] = createStore<Record<string, Pick>>({});
/** Settings chosen in an open cloud chat and not sent yet. */
export const cloudPick = (chatId: string | undefined): Pick | undefined => (openCloud && chatId ? picks[chatId] : undefined);
export const setCloudPick = (chatId: string, pick: Pick) => setPicks(draft => { draft[chatId] = pick; });

const selection = (config: { harness: string; model?: string | null; reasoning?: string | null; modelOptions?: Record<string, unknown>; sandbox?: string | null }): RunSelection =>
  ({ harness: config.harness, model: config.model ?? "", reasoning: config.reasoning ?? null, modelOptions: config.modelOptions ?? {}, sandbox: config.sandbox ?? "workspace-write" });

if (openCloud) createRoot(() => {
  createEffect(() => state.connection.kind === "connected" && `${state.epoch}`, ready => { if (ready) void loadTask(); });
  // Once the chat runs with the picked settings they are its own.
  createEffect(() => Object.keys(picks).filter(id => {
    const config = state.chats[id]?.config;
    return !state.chats[id] || (!!config && sameSelection(selection(picks[id]!), selection(config)));
  }), settled => { if (settled.length) setPicks(draft => { for (const id of settled) delete draft[id]; }); });
});
