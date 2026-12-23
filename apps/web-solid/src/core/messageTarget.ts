// The message a search result asked for: set with the chat it opens, taken by that chat's transcript once loaded.
import { createSignal } from "solid-js";

export interface MessageTarget {
  chatId: string;
  messageId: string;
  partId: string;
  /** Text the message contains, marked there like a find-in-chat match. */
  find: string;
}

const [messageTarget, setMessageTarget] = createSignal<MessageTarget | null>(null);
export { messageTarget, setMessageTarget };
