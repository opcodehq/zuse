// Where the composer's agents and models come from when a chat runs in the cloud: the launch offers for a new chat,
// the chat's own offers for an open one. An open cloud chat's settings are the server's, so a change is saved
// there for everyone in it and travels with the next message (crates/ui/src/pickers/cloud.rs).
import { hostedBrowser } from "@/core/auth";
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { state } from "@/core/store";
import { view } from "@/core/view";
import { cloudController } from "@/features/connection/cloud";
import { cloudAvailable } from "@/features/connection/cloud-availability";
import { cloud, loadContext } from "@/features/plugins-cloud/cloud/state";
import { createEffect, createMemo, createRoot, createSignal, untrack } from "solid-js";
import { offersIn, parseOffers, payingAgent, pickerCatalog, selectProvider, type CloudCatalog } from "./cloudLaunch";
import { onAccount, type SavedConfig } from "./cloudSend";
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
/** Why the last read gave no models; null while one is on its way or once there are some. */
const [taskMissing, setTaskMissing] = createSignal<string | null>(null);
let asked = 0;
const link = () => cloudController() ?? (state.connection.kind === "connected" ? rpc : null);
/** The open chat's own models. The server keeps them, so they are read while its computer still sleeps. */
async function loadTask() {
  const cloud = untrack(link);
  if (!openCloud || !cloud) return;
  const mine = ++asked;
  setTaskMissing(null);
  const reply = await cloud.call<Record<string, unknown>>(M.CLOUD_CONTEXT, cloudParams(openCloud)).catch(() => null);
  if (mine !== asked) return;
  const own = reply?.accountId === openCloud.accountId && reply.taskWorkspaceId === openCloud.workspaceId;
  const next = pickerCatalog(own ? parseOffers(reply.taskOffers) : []);
  if (next.harnesses.length) setTask(next);
  else setTaskMissing("Couldn't load models.");
}

/** The cloud lists for `deviceId`; null when a computer's own catalog applies. */
export function cloudListing(deviceId: string | null | undefined, force = false): Listing | null {
  if (deviceId === CLOUD_DEVICE) {
    if (force && !cloud.context.loading) void loadContext();
    if (cloud.context.error && !launchCatalog().harnesses.length) return { status: "error", message: cloud.context.error };
    return cloud.context.launch ? { status: "ready", value: launchCatalog() } : { status: "loading" };
  }
  if (!openCloud) return null;
  if (force) void loadTask();
  const own = task();
  if (own) return { status: "ready", value: own };
  // A computer that answers has lists of its own; one that doesn't never leaves the picker waiting for it.
  if (state.connection.kind === "connected") return null;
  const missing = taskMissing();
  return missing ? { status: "error", message: missing } : { status: "loading" };
}

/**
 * What an open cloud chat's next message runs with: what the server keeps, or what a message on its way there carries,
 * with a pick made here over it. The pick is this composer's own until a message is sent with it.
 */
export function cloudSettings(chatId: string | undefined): SavedConfig | null {
  if (!openCloud || !chatId) return null;
  const { settings, sending, pick } = conversation(chatId);
  const base = sending.at(-1)?.settings ?? settings?.settings ?? state.chats[chatId]?.config;
  if (!base) return null;
  const now = applyPick(base as SavedConfig, pick);
  const kept = settings?.settings;
  // The account is the agent's that pays: a pick of another one, or of credits, leaves it behind.
  const payer = payingAgent(now.harness, now.model ?? "");
  return kept && payer && payer === payingAgent(kept.harness, kept.model ?? "") ? onAccount(now, settings.account) : now;
}
/** The parts of the chat's settings nobody can change, such as an Intern's access. */
export const cloudFixed = (chatId: string | undefined) => (openCloud && chatId ? conversation(chatId).settings?.fixed ?? [] : []);

if (openCloud) createRoot(() => {
  createEffect(link, cloud => { if (cloud) void loadTask(); });
});
