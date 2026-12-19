// Empty-composer Tab-complete prompt suggestions, mirroring T3 Code's UX.
import type { Session } from "@/core/protocol";
import { createSignal } from "solid-js";

export interface ActivePromptSuggestion {
  chatId: string;
  turnId: string;
  text: string;
}

const [dismissed, setDismissed] = createSignal<ReadonlySet<string>>(new Set());

const dismissKey = (chatId: string, turnId: string) => `${chatId}\u0000${turnId}`;

export function dismissPromptSuggestion(chatId: string, turnId: string) {
  setDismissed((prev) => {
    const key = dismissKey(chatId, turnId);
    if (prev.has(key)) return prev;
    const next = new Set(prev);
    next.add(key);
    return next;
  });
}

export function clearDismissedPromptSuggestions() {
  setDismissed(new Set<string>());
}

/** Pure resolver for whether a session's predicted next prompt should be offered. */
export function resolvePromptSuggestion(input: {
  enabled: boolean;
  suppressed: boolean;
  chatId: string | null;
  session: Session | undefined;
  draftText: string;
  hasAttachments: boolean;
  hasAnnotations: boolean;
  dismissedKeys?: ReadonlySet<string>;
}): ActivePromptSuggestion | null {
  if (!input.enabled || input.suppressed || !input.chatId || !input.session) return null;
  if (input.draftText.length > 0 || input.hasAttachments || input.hasAnnotations) return null;
  if (input.session.status !== "idle") return null;
  const suggestion = input.session.promptSuggestion;
  if (!suggestion || !suggestion.text || !suggestion.turnId) return null;
  if (input.session.lastCompletedTurn !== suggestion.turnId) return null;
  const keys = input.dismissedKeys ?? dismissed();
  if (keys.has(dismissKey(input.chatId, suggestion.turnId))) return null;
  return { chatId: input.chatId, turnId: suggestion.turnId, text: suggestion.text };
}
