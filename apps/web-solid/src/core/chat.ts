// The selected chat's transcript and queue, resubscribed after reconnects and desyncs.
import type { StoreSetter } from "solid-js";
import { createEffect, createRoot, createSignal, createStore } from "solid-js";
import { onConnected, rpc } from "./connection";
import { M } from "./methods";
import type { RewindMark, SessionMessageEntry, TranscriptUpdate } from "./protocol";
import type { Subscription } from "./rpc";
import { setState, state } from "./store";
import { applyTranscriptFrame, TranscriptDesync } from "./transcript";
import { restoredChatId, setView, view } from "./view";
import { hiddenInternChat } from "./interns";

/** Chat-scoped requests name the chat's host so remote devices route correctly. */
export function chatRequest(chatId: string, params: Record<string, unknown> = {}) {
  const chat = state.chats[chatId];
  return { chatId, targetDeviceId: chat?.deviceId ?? null, ...params };
}

export interface QueueMeta { paused: boolean; error: string | null }
const [queueMeta, setQueueMeta] = createStore<Record<string, QueueMeta>>({});
/** Whether the chat's queue is held, and why. */
export const queueHold = (chatId: string): QueueMeta => queueMeta[chatId] ?? { paused: false, error: null };
const [goal, setGoal] = createSignal<{ chatId: string; goal: unknown } | null>(null);
/** The goal the open chat's agent keeps working on. */
export const threadGoal = (chatId: string | null) => (chatId && goal()?.chatId === chatId ? goal()!.goal : null);
const [rewound, setRewound] = createSignal<{ chatId: string; mark: RewindMark | null } | null>(null);
/** How the open chat last went back to an earlier message, while that can be undone. */
export function rewindMark(chatId: string | null): RewindMark | null {
  const mark = chatId && rewound()?.chatId === chatId ? rewound()!.mark : null;
  if (!mark || state.transcript?.chatId !== chatId || !state.transcript.ready) return null;
  return (mark.after ?? null) === (state.transcript.messages.at(-1)?.id ?? null) ? mark : null;
}

const setMessages: StoreSetter<SessionMessageEntry[]> = update => {
  setState(draft => { if (draft.transcript) update(draft.transcript.messages); });
};

function watchTranscript(chatId: string): Subscription {
  let ready = false;
  let retry: ReturnType<typeof setTimeout> | undefined;
  let sub: Subscription | undefined;
  const restart = (notice: string) => {
    sub?.cancel();
    setState(draft => { Object.assign(draft["transcript"]!, { ready: false, notice }); });
    retry = setTimeout(open, 600);
  };
  const open = () => {
    ready = false;
    sub = rpc.subscribe<TranscriptUpdate>(
      M.WATCH_DOC_MESSAGES,
      chatRequest(chatId),
      (update) => {
        if (state.transcript?.chatId !== chatId) return;
        const reset = "reset" in update;
        if (!ready && !reset) return restart("Refreshing chat history…");
        try {
          (() => {
            applyTranscriptFrame(setMessages, state.transcript!.messages, update);
            setState(draft => { Object.assign(draft["transcript"]!, { ready: true, notice: null, contextUsage: update.contextUsage ?? null, ...(reset ? { syncedEpoch: state.epoch } : {}) }); });
          })();
          // Every update names the current goal, so one that leaves it out cleared it.
          setGoal({ chatId, goal: update.threadGoal ?? null });
          setRewound({ chatId, mark: update.rewind ?? null });
          ready = true;
        } catch (error) {
          // Desyncs are caught before any write. Anything else may have thrown mid-write and left rows' observers
          // stale, so drop every row: the reset then remounts them instead of reconciling into frozen ones.
          if (!(error instanceof TranscriptDesync)) {
            console.error("transcript frame failed", error);
            setState(draft => { draft["transcript"]!["messages"] = []; });
          }
          restart("Refreshing chat history…");
        }
      },
      (error) => {
        if (error && rpc.connected) restart("Refreshing chat history…");
      },
    );
  };
  open();
  return {
    cancel() {
      clearTimeout(retry);
      sub?.cancel();
    },
  };
}

createRoot(() => {
  createEffect(() => {
    const chatId = hiddenInternChat(view.selectedChatId) ? null : view.selectedChatId;
    const worker=chatId ? state.interns.flatMap(intern=>intern.workers).find(worker=>worker.chatId===chatId) : undefined;
    const waiting=!!worker && (worker.queuePosition !== undefined || !state.chats[worker.chatId]);
    return [chatId,state.epoch,state.connection.kind === "connected",waiting] as const;
  }, ([chatId, , connected, waiting]) => {
    const cleanups: (() => void)[] = [];
    if (!chatId) {
      setState(draft => { draft["transcript"] = null; });
      return;
    }
    if (state.transcript?.chatId !== chatId)
      setState(draft => { draft["transcript"] = { chatId, ready: false, messages: [], contextUsage: null, notice: null }; });
    // A queued/not-yet-created worker has no document to subscribe to. Its
    // Intern watch will start this effect once the conversation is ready.
    if (!connected || waiting) return;
    const transcript = watchTranscript(chatId);
    const queue = rpc.subscribe<{ items?: unknown[]; paused?: boolean; queuePaused?: boolean; queueError?: string | null }>(M.WATCH_QUEUE, chatRequest(chatId), (value) => {
      setState(draft => { draft["queue"]![chatId] = value?.items ?? []; });
      setQueueMeta(draft => { draft[chatId] = { paused: (value?.paused ?? value?.queuePaused) === true, error: value?.queueError ?? null }; });
    });
    cleanups.push(() => {
      transcript.cancel();
      queue.cancel();
    });

    return () => cleanups.forEach(cleanup => cleanup());
  });
});

// A chat restored after a reload may have been deleted meanwhile; the first chat list settles it.
createRoot(() => {
  let pending = restoredChatId;
  createEffect(() => [state.workspaceSynced, view.selectedChatId, !!(pending && state.chats[pending])] as const, ([synced, selected, exists]) => {
    if (!pending || !synced) return;
    const id = pending;
    pending = null;
    if (selected === id && !exists) setView(draft => { Object.assign(draft, { selectedChatId: null, rightPanel: null }); });
  });
});

/** The open chat's last known project, so a deletion elsewhere lands on that project's new-chat canvas. */
let seen: { id: string; projectPath: string | null } | null = null;

// The open chat can be deleted elsewhere (another tab or device, an agent). A freshly created chat may be opened
// before its row arrives, so only a chat that was present and then left the list clears the selection.
createRoot(() => {
  createEffect(() => { const id = view.selectedChatId; const chat = id ? state.chats[id] : undefined; return [id, !!chat, chat?.spaceId ? state.spaces[chat.spaceId]?.path ?? null : null, state.workspaceSynced] as const; }, ([id, chat, path, synced]) => {
    if (!id) { seen = null; return; }
    if (chat) {
      seen = { id, projectPath: path };
      return;
    }
    if (!synced || seen?.id !== id) return;
    const projectPath = seen.projectPath;
    seen = null;
    setView(draft => { Object.assign(draft, { selectedChatId: null, rightPanel: null, draftProjectPath: projectPath }); });
  });
});

export { onConnected };
