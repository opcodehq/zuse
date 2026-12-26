// A cloud chat shows its conversation as the server saved it until its computer answers.
import { M } from "@/core/methods";
import type { Chat, SessionMessageEntry } from "@/core/protocol";
import { setState, state } from "@/core/store";
import { view } from "@/core/view";
import { createEffect, createRoot, untrack } from "solid-js";
import { cloudController, readCloudTarget, type CloudTarget } from "./cloud";
import { frameId } from "./multi/model";
import { pageLink } from "./page-link";

interface Saved { head?: { sessionId?: string; chat?: Chat; transcript?: { reset?: SessionMessageEntry[] } } }

/** What a conversation is asked for by; the page around a frame asks while the frame still loads. */
export const savedChatParams = (target: CloudTarget, sessionId: string) => ({ workspaceId: target.workspaceId, expectedAccountId: target.accountId, expectedOrganizationId: target.organizationId, sessionId, incremental: true });

let asked = false;
async function read(target: CloudTarget, sessionId: string): Promise<Saved | null> {
  const link = asked ? null : pageLink();
  asked = true;
  const early = link ? JSON.parse(await link.saved(frameId()!) ?? "null") as Saved | null : null;
  if (early?.head?.sessionId === sessionId) return early;
  return await untrack(cloudController)?.call<Saved>(M.CLOUD_HISTORY, savedChatParams(target, sessionId)).catch(() => null) ?? null;
}

const target = (() => { try { return readCloudTarget(); } catch { return null; } })();
if (target) createRoot(() => {
  const waiting = () => {
    const id = view.selectedChatId;
    return id && cloudController() && state.transcript?.chatId === id && !state.transcript.ready && !state.transcript.messages.length ? id : null;
  };
  createEffect(waiting, id => {
    if (!id) return;
    void read(target, id).then(saved => {
      const messages = saved?.head?.transcript?.reset;
      // The computer answered first, or another chat was opened.
      if (!messages?.length || saved?.head?.sessionId !== id || untrack(waiting) !== id) return;
      const chat = saved.head.chat;
      setState(draft => {
        if (chat?.id === id && !draft.chats[id]) draft.chats[id] = chat;
        draft.sessions[id] ??= { chatId: id, status: "idle" };
        Object.assign(draft.transcript!, { messages, ready: true });
      });
    });
  });
});
