import type { SessionMessageEntry } from "@/core/protocol";
import type { ZapperAvatar } from "@/core/zapper-types";
export interface ZapperSender {
  zapperId: string;
  chatId: string;
  name: string;
  avatar?: ZapperAvatar;
  activity?: boolean;
}
// Zappers were once called Zots; stored messages keep the old word.
const PREFIXES = ["[Message from Zapper ", "[Message from Zot "];
const CONTEXT = /\n\n\[(?:Zapper|Zot) execution context\]\n/;

function readSender(value: unknown): ZapperSender | null {
  const row = value as (Partial<ZapperSender> & { zotId?: string }) | null;
  const zapperId = row?.zapperId ?? row?.zotId;
  if (!row || typeof row.name !== "string" || !row.name.trim() || typeof zapperId !== "string" || !zapperId || typeof row.chatId !== "string" || !row.chatId) return null;
  return { zapperId, chatId: row.chatId, name: row.name, ...(row.avatar ? { avatar: row.avatar } : {}), ...(row.activity ? { activity: true } : {}) };
}

/** Display-only projection of the durable engine envelope. Original prompts stay intact. */
export function zapperMessage(text: string): { sender: ZapperSender; text: string } | null {
  const prefix = PREFIXES.find(prefix => text.startsWith(prefix));
  if (!prefix) return null;
  const end = text.indexOf("]\n\n", prefix.length);
  if (end < 0) return null;
  try {
    const sender = readSender(JSON.parse(text.slice(prefix.length, end)));
    return sender && { sender, text: text.slice(end + 3).split(CONTEXT)[0]! };
  } catch {
    return null;
  }
}

/** A chat title that is only the envelope of its first message. */
export const isEnvelopeTitle = (title: string) => PREFIXES.some(prefix => title.startsWith(prefix));

type Source = { _tag: string; text?: string; typed?: boolean; sender?: unknown; author?: string | null; channel?: string | null; repository?: string; number?: number };
const sourceOf = (entry: SessionMessageEntry) =>
  (entry.parts as unknown as { kind: string; source?: Source }[]).find(part => part.kind === "messageSource")?.source ?? null;

export interface Attribution {
  /** Shown instead of the stored prompt, which also carries the agent's brief. */
  text: string;
  sender: ZapperSender | null;
  /** Who sent it when that isn't a Zapper. */
  label: string | null;
}
/** Who a user entry is from; null when the person typed it here. `raw` is its stored text. */
export function attribution(entry: SessionMessageEntry, raw: string): Attribution | null {
  const source = sourceOf(entry);
  if (source?._tag === "zapper" && typeof source.text === "string")
    return { text: source.text, sender: source.typed ? null : readSender(source.sender), label: null };
  if (source?._tag === "slack" && typeof source.text === "string") {
    const channel = source.channel ? `#${source.channel}` : null;
    const who = source.author && channel ? `${source.author} in ${channel}` : source.author || channel;
    return { text: source.text, sender: null, label: who ? `${who} · Slack` : "Slack" };
  }
  if (source?._tag === "github" && typeof source.text === "string") {
    const where = `${source.repository}#${source.number} · GitHub`;
    return { text: source.text, sender: null, label: source.author ? `${source.author} on ${where}` : where };
  }
  const message = zapperMessage(raw);
  return message && { text: message.text, sender: message.sender, label: null };
}

/** The prompt that has a new Zapper introduce itself: the engine wrote it, so nobody should see it. */
export const isIntroduction = (entry: SessionMessageEntry) => {
  const source = sourceOf(entry);
  return entry.role === "user" && entry.id.startsWith("zapper-introduction-") && source?._tag === "zapper" && source.typed !== true;
};

export const REACTIONS = [["👍", "Like"], ["👎", "Dislike"], ["❤️", "Love"], ["😂", "Laugh"], ["🎉", "Celebrate"]] as const;
/** The emoji of a finished Zapper reply that is nothing but a reaction to the message before it. */
export function reactionReply(entry: SessionMessageEntry, previous: SessionMessageEntry | undefined): string | null {
  if (entry.role !== "assistant" || entry.status !== "complete" || previous?.role !== "user") return null;
  const shown = entry.parts.filter(part => part.kind !== "reasoning" && part.kind !== "agentContext");
  const only = shown.length === 1 ? shown[0]! : null;
  const raw = previous.parts.flatMap(part => (part.kind === "text" ? [part.text] : [])).join("\n\n");
  if (only?.kind !== "text" || attribution(previous, raw)?.sender) return null;
  return REACTIONS.find(([emoji]) => emoji === only.text.trim())?.[0] ?? null;
}
