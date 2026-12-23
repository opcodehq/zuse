// Where the composer's agents and models come from when a chat runs in the cloud: the launch offers for a new chat,
// the computer's own offers for an open one. An open cloud chat's settings are the server's, so a change is saved
// there for everyone in it and travels with the next message (crates/ui/src/pickers/cloud.rs).
import { hostedBrowser } from "@/core/auth";
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { state } from "@/core/store";
import { view } from "@/core/view";
import { cloudAvailable } from "@/features/connection/cloud-availability";
import { cloud, loadContext } from "@/features/plugins-cloud/cloud/state";
import { createEffect, createMemo, createRoot, createSignal } from "solid-js";
import { offersIn, parseOffers, pickerCatalog, selectProvider, type CloudCatalog } from "./cloudLaunch";
import type { SavedConfig } from "./cloudSend";
import { cloudParams, openCloud } from "./cloudTarget";
import { conversation } from "./messages";
import { applyPick } from "./messages/contract";

/** Names the cloud where the composer expects a computer. Never sent anywhere. */
export const CLOUD_DEVICE = "cloud:offers";

const [cloudChosen, setCloudChosen] = createSignal(false);
/** On a computer, Cloud is a choice next to it; the hosted app has no other computer, so Cloud is the only one. */
export { cloudChosen, setCloudChosen };
export const cloudTarget = () => cloudAvailable() && !view.selectedChatId && (hostedBrowser() || cloudChosen());

export { cloudParams, openCloud };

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

/**
 * What an open cloud chat's next message runs with: what the server keeps, or what a message on its way there carries,
 * with a pick made here over it. The pick is this composer's own until a message is sent with it.
 */
export function cloudSettings(chatId: string | undefined): SavedConfig | null {
  if (!openCloud || !chatId) return null;
  const { settings, sending, pick } = conversation(chatId);
  const base = sending.at(-1)?.settings ?? settings?.settings ?? state.chats[chatId]?.config;
  return base ? applyPick(base as SavedConfig, pick) : null;
}
/** The parts of the chat's settings nobody can change, such as an Intern's access. */
export const cloudFixed = (chatId: string | undefined) => (openCloud && chatId ? conversation(chatId).settings?.fixed ?? [] : []);

if (openCloud) createRoot(() => {
  createEffect(() => state.connection.kind === "connected" && `${state.epoch}`, ready => { if (ready) void loadTask(); });
});
