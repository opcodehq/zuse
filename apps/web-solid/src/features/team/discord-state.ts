// Account/workspace-level Discord OAuth app connector state (mirrors slack-state.ts).
import { M } from "@/core/methods";
import { onConnected, rpc } from "@/core/connection";
import { createEffect, createRoot, createStore } from "solid-js";
import { bound, boundReply, errorText, openExternal, owner, ownerKey, type Owner } from "@/features/plugins-cloud/account";

export interface DiscordServer {
  guildId: string;
  guildName: string;
}

export interface DiscordPending {
  pendingId: string;
  userName: string;
  guildName?: string | null;
}

interface DiscordView {
  available?: boolean;
  canInstall?: boolean;
  member?: string | null;
  servers?: DiscordServer[];
  pending?: DiscordPending[];
}

interface DiscordState {
  loaded: boolean;
  available: boolean;
  canInstall: boolean;
  member: string | null;
  servers: DiscordServer[];
  pending: DiscordPending[];
  busy: "load" | "connect" | "confirm" | "disconnect" | null;
  notice: string | null;
  error: string | null;
}

const initial = (): DiscordState => ({
  loaded: false,
  available: false,
  canInstall: false,
  member: null,
  servers: [],
  pending: [],
  busy: null,
  notice: null,
  error: null,
});

export const [discord, setDiscord] = createStore<DiscordState>(initial());

let generation = 0;

createRoot(() => {
  createEffect(() => ownerKey(owner()), () => {
    generation++;
    setDiscord(draft => { Object.assign(draft, initial()); });
  });
});

onConnected(() => {
  generation++;
  setDiscord(draft => { Object.assign(draft, { busy: null }); });
});

async function call<T>(method: string, params: Record<string, unknown>, who: Owner): Promise<{ value: T } | { error: string } | null> {
  const mine = generation;
  try {
    const reply = await rpc.call<unknown>(method, bound(who, params));
    if (mine !== generation) return null;
    if (!boundReply(reply, who)) return { error: "Your workspace changed. Refresh to continue." };
    return { value: (reply as { data?: T }).data as T };
  } catch (error) {
    return mine === generation ? { error: errorText(error) } : null;
  }
}

function applyView(view: DiscordView | undefined) {
  setDiscord(draft => {
    draft.loaded = true;
    draft.available = view?.available === true;
    draft.canInstall = view?.canInstall === true;
    draft.member = view?.member ?? null;
    draft.servers = Array.isArray(view?.servers) ? view.servers : [];
    draft.pending = Array.isArray(view?.pending) ? view.pending : [];
    draft.error = null;
  });
}

export const discordReady = () => discord.loaded && discord.available && !discord.busy;

export async function loadDiscord() {
  const who = owner();
  if (!who) return;
  const result = await call<DiscordView>(M.DISCORD_CONNECTIONS, {}, who);
  if (!result) return;
  if ("error" in result) {
    setDiscord(draft => {
      draft.loaded = true;
      draft.error = result.error;
    });
    return;
  }
  applyView(result.value);
}

export async function connectDiscord(install = true) {
  const who = owner();
  if (!who || discord.busy) return;
  setDiscord(draft => { Object.assign(draft, { busy: "connect", error: null, notice: null }); });
  const result = await call<{ url?: string }>(M.DISCORD_CONNECT, { install }, who);
  if (!result) return;
  setDiscord(draft => { draft.busy = null; });
  if ("error" in result) {
    setDiscord(draft => { draft.error = result.error; });
    return;
  }
  const url = result.value?.url;
  if (!url) {
    setDiscord(draft => { draft.error = "Discord did not return an authorization link."; });
    return;
  }
  openExternal(url);
  setDiscord(draft => { draft.notice = "Finish installing Zuse in Discord, then return here to confirm."; });
}

export async function confirmDiscord(pendingId: string, accept: boolean) {
  const who = owner();
  if (!who || discord.busy) return;
  setDiscord(draft => { Object.assign(draft, { busy: "confirm", error: null }); });
  const result = await call<DiscordView>(M.DISCORD_CONFIRM, { pendingId, accept }, who);
  if (!result) return;
  setDiscord(draft => { draft.busy = null; });
  if ("error" in result) {
    setDiscord(draft => { draft.error = result.error; });
    return;
  }
  setDiscord(draft => { draft.notice = null; });
  applyView(result.value);
}

export async function disconnectDiscord(server: DiscordServer) {
  const who = owner();
  if (!who || discord.busy) return;
  setDiscord(draft => { Object.assign(draft, { busy: "disconnect", error: null }); });
  const result = await call<DiscordView>(M.DISCORD_DISCONNECT, { guildId: server.guildId }, who);
  if (!result) return;
  setDiscord(draft => { draft.busy = null; });
  if ("error" in result) {
    setDiscord(draft => { draft.error = result.error; });
    return;
  }
  applyView(result.value);
}
