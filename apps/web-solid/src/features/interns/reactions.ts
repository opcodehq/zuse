// The person's reaction to each Intern message, kept in this browser and told to the Intern
// (crates/ui/src/transcript.rs `toggle_reaction`).
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { state } from "@/core/store";
import { toast } from "@/ui/primitives";
import { createStore } from "solid-js";
import { coordinatorOf } from "./state";

// The pre-rename key: reactions saved before the Intern rename stay.
const KEY = "zuse.web.zapper-reactions.v1";
const LIMIT = 1000;
function stored(): Record<string, string> {
  try {
    const value = JSON.parse(localStorage.getItem(KEY) ?? "{}") as Record<string, string>;
    return value && typeof value === "object" ? value : {};
  } catch { return {}; }
}
const [reactions, setReactions] = createStore<{ own: Record<string, string> }>({ own: stored() });
const saving = new Set<string>();
const keyOf = (chatId: string, entryId: string) => `${chatId}:${entryId}`;
export const reactionOn = (chatId: string, entryId: string): string | undefined => reactions.own[keyOf(chatId, entryId)];

function save(key: string, emoji: string | undefined) {
  setReactions(draft => { if (emoji) draft.own[key] = emoji; else delete draft.own[key]; });
  // Other tabs save here too, so change only this key.
  const all = stored();
  delete all[key];
  if (emoji) all[key] = emoji;
  try { localStorage.setItem(KEY, JSON.stringify(Object.fromEntries(Object.entries(all).slice(-LIMIT)))); } catch { /* Kept for this tab only. */ }
}

/** Choosing the same emoji again takes it back. */
export async function react(chatId: string, entryId: string, text: string, emoji: string, onReply: boolean) {
  const intern = coordinatorOf(chatId);
  if (!intern) return;
  if (state.connection.kind !== "connected") return toast("Connect to your Intern to react.", "danger");
  const key = keyOf(chatId, entryId);
  if (saving.has(key)) return;
  saving.add(key);
  const old = reactions.own[key];
  const next = old === emoji ? undefined : emoji;
  save(key, next);
  try {
    await rpc.call(M.SET_INTERN_REACTION, { chatId, entryId, emoji: next ?? null, excerpt: [...text].slice(0, 160).join(""), onReply, targetDeviceId: intern.config.homeDeviceId });
  } catch {
    save(key, old);
    toast("Couldn't sync your reaction with the Intern.", "danger");
  } finally {
    saving.delete(key);
  }
}
