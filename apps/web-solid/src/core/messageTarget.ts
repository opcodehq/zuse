// The message a search result asked for: set with the chat it opens, taken by that chat's transcript once loaded.
import { createEffect, createRoot, createSignal } from "solid-js";
import { view } from "./view";

export interface MessageTarget {
  chatId: string;
  messageId: string;
  partId: string;
  /** Text the message contains, marked there like a find-in-chat match. */
  find: string;
}

const [messageTarget, setMessageTarget] = createSignal<MessageTarget | null>(null);
export { messageTarget, setMessageTarget };

// Leaving the chat before its transcript took the target forgets it: opening the chat later is not a search.
createRoot(() =>
  createEffect(
    () => view.selectedChatId,
    (chatId) => {
      if (messageTarget() && messageTarget()!.chatId !== chatId) setMessageTarget(null);
    },
  ),
);
