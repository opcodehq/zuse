// The open chat's review loop, and the default new chats start with. The engine hosting the chat owns both.
import { chatRequest } from "@/core/chat";
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { state } from "@/core/store";
import { view } from "@/core/view";
import { draftSpace, selectedChat, targetDeviceId } from "@/features/composer/catalog";
import { cloudTarget, openCloud } from "@/features/composer/cloudCatalog";
import { keyedWatch, liveSubscribe } from "@/features/workspace/store";
import { createRoot, createStore } from "solid-js";
import { OFF, type ReviewLoopSettings, type ReviewLoopStatus } from "./model";

interface Loops {
  chats: Record<string, ReviewLoopStatus>;
  /** By computer; "local" is the connected engine. */
  defaults: Record<string, ReviewLoopSettings>;
  /** The new-chat canvas's own choice; null follows the default. */
  draft: ReviewLoopSettings | null;
}
const [loops, setLoops] = createStore<Loops>({ chats: {}, defaults: {}, draft: null });

const hostKey = (device: string | null | undefined) => (!device || device === state.localDeviceId ? "local" : device);
const target = (key: string) => (key === "local" ? {} : { targetDeviceId: key });
const connected = () => state.connection.kind === "connected";
function supported(device: string | null | undefined) {
  const caps = state.devices[device ?? state.localDeviceId ?? ""]?.capabilities;
  return !Array.isArray(caps) || caps.includes("review-loop-v1");
}
/** `unavailable` and the automatic reviewer come from Observe; the stream leaves the former out. */
const receive = (status: ReviewLoopStatus, observed: boolean) =>
  setLoops(draft => {
    const known = draft.chats[status.chatId];
    draft.chats[status.chatId] = { ...status, unavailable: observed ? status.unavailable : known?.unavailable, automaticReviewer: status.automaticReviewer ?? known?.automaticReviewer };
  });
/** The stream lists the loops that are on, so a chat it leaves out has none. */
function follow(host: string, rows: ReviewLoopStatus[]) {
  for (const row of rows) receive(row, false);
  const on = new Set(rows.map(row => row.chatId));
  setLoops(draft => {
    for (const status of Object.values(draft.chats)) {
      if (!status.enabled || on.has(status.chatId) || hostKey(state.chats[status.chatId]?.deviceId) !== host) continue;
      status.enabled = false;
      status.phase = "idle";
    }
  });
}
const readDefault = (host: string) =>
  void rpc.call<ReviewLoopSettings>(M.GET_REVIEW_LOOP_DEFAULTS, target(host)).then(value => setLoops(draft => { draft.defaults[host] = value; }), () => {});

createRoot(() => {
  // The automatic reviewer follows the writer's model, so a new choice asks again.
  keyedWatch(
    () => {
      const chat = selectedChat();
      const asks = chat && !openCloud && !cloudTarget() && supported(chat.deviceId);
      return [asks ? chat.id : null, chat ? `${chat.config?.harness}|${chat.config?.model}|${chat.cwd}` : "", state.epoch, connected()] as const;
    },
    ([chatId, , , live]) => {
      if (chatId && live) void rpc.call<ReviewLoopStatus>(M.OBSERVE_REVIEW_LOOP, chatRequest(chatId)).then(status => receive(status, true), () => {});
    },
  );
  keyedWatch(
    () => {
      const chat = selectedChat();
      return [chat && !openCloud && supported(chat.deviceId) ? hostKey(chat.deviceId) : null, state.epoch, connected()] as const;
    },
    ([host, , live]) => (host && live ? liveSubscribe<ReviewLoopStatus[]>(M.WATCH_REVIEW_LOOPS, target(host), rows => follow(host, rows)) : undefined),
  );
  keyedWatch(
    () => {
      const device = targetDeviceId();
      return [!cloudTarget() && !openCloud && supported(device) ? hostKey(device) : null, state.epoch, connected()] as const;
    },
    ([host, , live]) => {
      if (host && host !== "local" && live) readDefault(host);
    },
  );
  // Settings shows this computer's default whatever the composer points at.
  keyedWatch(
    () => [supported(null), state.epoch, connected()] as const,
    ([here, , live]) => {
      if (here && live) readDefault("local");
    },
  );
});

/** This computer's default, once read. */
export const reviewDefaults = (): ReviewLoopSettings | undefined => loops.defaults.local;
export async function saveReviewDefaults(change: Partial<ReviewLoopSettings>) {
  const value = await rpc.call<ReviewLoopSettings>(M.SET_REVIEW_LOOP_DEFAULTS, { ...(loops.defaults.local ?? OFF), ...change });
  setLoops(draft => { draft.defaults.local = value; });
}

/** What the composer shows: the open chat's loop, or what the next new chat will start with. */
export function reviewLoop(): ReviewLoopStatus {
  const chat = selectedChat();
  const none = (unavailable?: string): ReviewLoopStatus => ({ ...OFF, chatId: "", phase: "idle", round: 0, unavailable });
  if (openCloud || cloudTarget()) return none("Not available in cloud chats");
  if (!supported(targetDeviceId())) return none("Update Zuse on this computer to use it");
  if (chat) return loops.chats[chat.id] ?? none();
  if (!draftSpace()) return none("Needs a Git project");
  return { ...none(), ...(loops.draft ?? loops.defaults[hostKey(targetDeviceId())] ?? OFF) };
}

export async function setReviewLoop(change: Partial<ReviewLoopSettings>) {
  const { enabled, reviewer, maxRounds } = reviewLoop();
  const next = { enabled, reviewer, maxRounds, ...change };
  const chat = view.selectedChatId;
  if (!chat) return setLoops(draft => { draft.draft = next; });
  receive(await rpc.call<ReviewLoopStatus>(M.SET_REVIEW_LOOP, chatRequest(chat, next)), false);
}
export async function stopReview() {
  const chat = view.selectedChatId;
  if (chat) receive(await rpc.call<ReviewLoopStatus>(M.STOP_REVIEW_LOOP, chatRequest(chat)), false);
}

/** Gives a just-created chat the canvas's choice; without one, the engine applies the default itself. */
export async function applyDraftReview(chatId: string, device: string | null | undefined) {
  const draft = loops.draft;
  if (!draft) return;
  setLoops(state => { state.draft = null; });
  await rpc.call(M.SET_REVIEW_LOOP, { chatId, ...target(hostKey(device)), enabled: draft.enabled, reviewer: draft.reviewer, maxRounds: draft.maxRounds });
}
