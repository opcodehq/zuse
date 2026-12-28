// Keys pasted into the prompt box. The text holds a token such as `[OPENAI_API_KEY]`; the value waits in this page's
// memory, never in the stored draft. Sending first stores it in a private file on the computer that runs the chat.
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { state } from "@/core/store";
import { uuid } from "@/core/util";
import { KEY_LINK } from "@/ui/markdown";
import { targetDeviceId } from "./catalog";
import { openCloud } from "./cloudTarget";
import { canonicalText, encodePath } from "./completion";
import { draftFor, fail, setComposer, type Draft, type PastedKey } from "./drafts";
import type { Part } from "./sensitive/wasm";

const CAPABILITY = "pasted-keys-v1";

/** What a key's chip stands for: the pasted text until it is sent, then its file. A reload forgets both. */
type Held = { value: string; text: string } | { path: string };
const held = new Map<string, Held>();

export const NEEDS_COMPUTER = "No computer runs this chat yet. Send the message without the key, then paste it once the agent works.";
const NEEDS_UPDATE = "Update Zuse on the computer that runs this chat, or choose Paste as text on the chip.";

/** A paste with a token in place of each key, or null when it has none. */
export function withTokens(parts: Part[], draft: Draft): { text: string; keys: PastedKey[] } | null {
  const keys: PastedKey[] = [];
  const text = parts.map(part => {
    if (part.name === undefined || part.value === undefined) return part.text;
    // One that was removed and pasted again keeps its token.
    const removed = draft.keys?.find(key => key.name === part.name && valueOf(key) === part.value && !draft.text.includes(key.token));
    const key = removed ?? { name: part.name, id: uuid(), token: freeToken(part.name, [...(draft.keys ?? []), ...keys]) };
    held.set(key.id, { value: part.value, text: part.text });
    if (!removed) keys.push(key);
    return key.token;
  }).join("");
  return parts.some(part => part.name !== undefined) ? { text, keys } : null;
}

function valueOf(key: PastedKey) {
  const entry = held.get(key.id);
  return entry && "value" in entry ? entry.value : null;
}

function freeToken(name: string, taken: PastedKey[]) {
  for (let count = 1; ; count++) {
    const token = count === 1 ? `[${name}]` : `[${name} ${count}]`;
    if (!taken.some(key => key.token === token)) return token;
  }
}

/** `draft` with its tokens told apart from those of another draft it is put together with. */
export function besides(draft: Draft, taken: PastedKey[]): Draft & { keys: PastedKey[] } {
  let text = draft.text;
  const keys: PastedKey[] = [];
  // Free tokens are new to both drafts, so no replacement touches another key's.
  for (const key of draft.keys ?? []) {
    const clash = taken.some(other => other.token === key.token);
    const token = clash ? freeToken(key.name, [...taken, ...(draft.keys ?? []), ...keys]) : key.token;
    text = text.replaceAll(key.token, token);
    keys.push({ ...key, token });
  }
  return { ...draft, text, keys };
}

/** The keys whose tokens are still in the text. */
export const keysIn = (draft: Draft) => (draft.keys ?? []).filter(key => draft.text.includes(key.token));

export type KeyState = "waiting" | "sent" | "gone";
export function keyState(key: PastedKey): KeyState {
  const entry = held.get(key.id);
  return !entry ? "gone" : "path" in entry ? "sent" : "waiting";
}

/** What the chip was pasted as, to put it back. */
export function pastedText(key: PastedKey): string | null {
  const entry = held.get(key.id);
  return entry && "text" in entry ? entry.text : null;
}

/** The chat's own link for a key: with its file once that exists, or the id that only this page knows. */
export function keyLink(key: PastedKey) {
  const entry = held.get(key.id);
  return `[${key.name}](zuse-secret:${entry && "path" in entry ? encodePath(entry.path) : key.id})`;
}

/** An id has neither of these; an encoded absolute path always has one. */
const isPath = (target: string) => /[%/]/.test(target);

/** A sent message's key links as tokens again. The files last a day, so sending it again works until then. */
export function readKeys(raw: string): { text: string; keys: PastedKey[] } {
  const keys: PastedKey[] = [];
  const text = raw.replace(KEY_LINK, (link, name: string, target: string) => {
    if (!isPath(target)) return link;
    const key = { name, id: uuid(), token: freeToken(name, keys) };
    held.set(key.id, { path: decodeURIComponent(target) });
    keys.push(key);
    return key.token;
  });
  return { text, keys };
}

/** The ids and names of the keys in `text` that aren't in a file yet. */
export function unstored(text: string) {
  return [...text.matchAll(KEY_LINK)].flatMap(([, name, target]) => (isPath(target!) ? [] : [{ name: name!, id: target! }]));
}

let storing = false;
/**
 * Stores the keys that wait in a draft, then calls `then`. False when there are none and the caller goes on by itself.
 * A failure is said in the composer and the draft stays.
 */
export function storeKeysFirst(draftKey: string, then: () => void): boolean {
  const before = draftFor(draftKey).text;
  const keys = unstored(canonicalText(draftFor(draftKey)));
  if (!keys.length) return false;
  if (storing) return true;
  const lost = keys.find(key => !held.has(key.id));
  const device = openCloud ? (state.connection.kind === "connected" ? state.localDeviceId : null) : targetDeviceId();
  const refused = lost ? `${lost.name} is no longer in memory. Paste it again or remove its chip.`
    : !device || !state.devices[device] ? NEEDS_COMPUTER
    : !state.devices[device]!.capabilities?.includes(CAPABILITY) ? NEEDS_UPDATE
    : null;
  if (refused) { fail(draftKey, refused); return true; }
  storing = true;
  setComposer(draft => { draft.sending = true; });
  void (async () => {
    let failure: string | null = null;
    try {
      for (const { id } of keys) {
        const entry = held.get(id)!;
        if (!("value" in entry)) continue;
        const { path } = await rpc.call<{ path: string }>(M.STORE_PASTED_KEY, { value: entry.value, ...(openCloud ? {} : { targetDeviceId: device }) });
        held.set(id, { path });
      }
    } catch (error) {
      failure = error instanceof Error ? error.message : String(error);
    }
    storing = false;
    setComposer(draft => { draft.sending = false; });
    // The next step reads the store, which commits on a microtask.
    await Promise.resolve();
    if (failure) fail(draftKey, failure);
    // Someone who went on writing sends again themselves.
    else if (draftFor(draftKey).text === before) then();
  })();
  return true;
}
