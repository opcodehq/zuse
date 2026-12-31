import type { SessionMessageEntry } from "@/core/protocol";
import type { InternAvatar } from "@/core/intern-types";
import { LEAD_ID } from "@/core/lead-types";
export interface InternSender {
  internId: string;
  chatId: string;
  name: string;
  avatar?: InternAvatar;
  activity?: boolean;
}
// Interns were once called Zots; stored messages keep the old word.
// Interns were once called Zappers and before that Zots; stored messages keep the old words.
const PREFIXES = ["[Message from Intern ", "[Message from Zapper ", "[Message from Zot "];
const CONTEXT = /\n\n\[(?:Intern|Zapper|Zot) execution context\]\n/;
/** Message source tags of an Intern turn: transcripts saved before the rename carry `zapper`. */
const isInternSource = (tag: string | undefined) => tag === "intern" || tag === "zapper";

function readSender(value: unknown): InternSender | null {
  const row = value as (Partial<InternSender> & { zapperId?: string; zotId?: string }) | null;
  const internId = row?.internId ?? row?.zapperId ?? row?.zotId;
  if (!row || typeof row.name !== "string" || !row.name.trim() || typeof internId !== "string" || !internId || typeof row.chatId !== "string" || !row.chatId) return null;
  return { internId, chatId: row.chatId, name: row.name, ...(row.avatar ? { avatar: row.avatar } : {}), ...(row.activity ? { activity: true } : {}) };
}

const CHAT = "[Message from Zuse chat ";
const REPLY = ". Reply to it with the Zuse `send_message` tool, chat ";
/** Another chat's message, whose header says how to answer it (`parse_display` of crates/protocol/src/presentation/intern_message.rs). */
function chatMessage(text: string): { sender: InternSender; text: string } | null {
  const end = text.indexOf("]\n\n", CHAT.length);
  const header = end < 0 ? "" : text.slice(CHAT.length, end);
  const reply = header.lastIndexOf(REPLY);
  if (reply < 0 || !header.endsWith(".")) return null;
  const chatId = header.slice(reply + REPLY.length, -1);
  const label = header.slice(0, reply);
  const id = ` (${chatId})`;
  const name = label.endsWith(id) ? label.slice(0, -id.length) : label;
  return chatId && name.trim() ? { sender: { internId: `chat:${chatId}`, chatId, name }, text: text.slice(end + 3) } : null;
}
const CLOUD = "[Message from cloud workspace ";
/**
 * What a cloud agent sent to another cloud chat. The header has only ids, so it reads as an Intern's, unless the
 * Intern's own header follows and names it.
 */
function cloudMessage(text: string): { sender: InternSender; text: string } | null {
  const end = text.indexOf("]\n\n", CLOUD.length);
  const ids = end < 0 ? null : /^(.+?), session (.+)\.$/.exec(text.slice(CLOUD.length, end));
  if (!ids) return null;
  const words = text.slice(end + 3);
  return internEnvelope(words) ?? { sender: { internId: `chat:${ids[2]}`, chatId: ids[2]!, name: "Intern" }, text: words };
}
/** Whether a sender is a plain chat, which has no face. */
export const isChat = (sender: InternSender) => sender.internId.startsWith("chat:");

/** Display-only projection of the durable engine envelope. Original prompts stay intact. */
export function internMessage(text: string): { sender: InternSender; text: string } | null {
  if (text.startsWith(CHAT)) return chatMessage(text);
  return text.startsWith(CLOUD) ? cloudMessage(text) : internEnvelope(text);
}
function internEnvelope(text: string): { sender: InternSender; text: string } | null {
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

const OUTCOMES: Record<string, string> = {
  completed: "finished", "waiting-input": "needs you", failed: "failed", "outcome-unknown": "failed", cancelled: "stopped",
  settled: "finished", needsInput: "needs you", interrupted: "stopped",
};
/** What a report or a wake says happened (`report_outcome` of crates/protocol/src/presentation/intern_message.rs). */
function outcome(body: string) {
  const lines = body.split(/\r?\n/);
  const words = (kind: string | undefined) => (kind && Object.hasOwn(OUTCOMES, kind) ? OUTCOMES[kind]! : "sent an update");
  const status = lines.find(line => line.startsWith("Status: "));
  if (status) return { what: words(status.slice(8).split(/[ (]/)[0]), updates: 1 };
  const entries = lines.filter(line => line.startsWith("## "));
  if (entries.length > 1) return { what: `${entries.length} updates`, updates: entries.length };
  const at = entries[0]?.lastIndexOf(" (") ?? -1;
  return { what: words(at < 0 ? undefined : entries[0]!.slice(at + 2).split(/[,)]/)[0]), updates: 1 };
}
/** The thread's name without who delegated it: a name cut inside that is all header. */
function reporter(name: string) {
  let source = name.replace(/ · Activity$/, "");
  if (source.trimStart().startsWith("[Delegated by cloud workspace ")) source = source.includes("]") ? source.slice(source.indexOf("]") + 1) : "";
  return [...source.trim().split(/\s+/).join(" ")].slice(0, 60).join("") || "A thread";
}
/** An activity notice as its one line. The report itself, with its ids, is for the Intern's agent. */
export const threadReport = (sender: InternSender, body: string) => ({ name: reporter(sender.name), ...outcome(body) });

/** A message as one line of text: its sender's name and its words, or what a report says. */
export const messageLine = (text: string) => {
  const message = internMessage(text);
  if (!message) return text;
  if (!message.sender.activity) return `${message.sender.name}: ${message.text}`;
  const report = threadReport(message.sender, message.text);
  return `${report.name} ${report.what}`;
};

/** A chat title that is only the envelope of its first message. */
export const isEnvelopeTitle = (title: string) => [...PREFIXES, CHAT, CLOUD].some(prefix => title.startsWith(prefix));

type Source = { _tag: string; text?: string; typed?: boolean; sender?: unknown; author?: string | null; channel?: string | null; repository?: string; number?: number };
const sourceOf = (entry: SessionMessageEntry) =>
  (entry.parts as unknown as { kind: string; source?: Source }[]).find(part => part.kind === "messageSource")?.source ?? null;

export interface Attribution {
  /** Shown instead of the stored prompt, which also carries the agent's brief. */
  text: string;
  sender: InternSender | null;
  /** Who sent it when that isn't an Intern. */
  label: string | null;
}
/** Who a user entry is from; null when the person typed it here. `raw` is its stored text. */
export function attribution(entry: SessionMessageEntry, raw: string): Attribution | null {
  const source = sourceOf(entry);
  if (isInternSource(source?._tag) && typeof source?.text === "string")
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
  const message = internMessage(raw);
  return message && { text: message.text, sender: message.sender, label: null };
}

/** A person's message, to send again; null for one an Intern, its thread or another chat sent. */
export function typedText(entry: SessionMessageEntry): string | null {
  const raw = entry.parts.flatMap(part => (part.kind === "text" ? [part.text] : [])).join("\n");
  const from = attribution(entry, raw);
  if (from?.sender || isUnseen(entry)) return null;
  return sourceOf(entry)?.typed && from ? from.text : raw;
}

/** A prompt the engine wrote that nobody should see: the one that has a new Intern introduce itself, and what the lead is told about, which shows as cards. */
export const isUnseen = (entry: SessionMessageEntry) => {
  const source = sourceOf(entry);
  return entry.role === "user" && isInternSource(source?._tag) && source?.typed !== true
    && (entry.id.startsWith("intern-introduction-") || entry.id.startsWith("zapper-introduction-") || readSender(source?.sender)?.internId === LEAD_ID);
};

export const REACTIONS = [["👍", "Like"], ["👎", "Dislike"], ["❤️", "Love"], ["😂", "Laugh"], ["🎉", "Celebrate"]] as const;
/** The emoji of a finished Intern reply that is nothing but a reaction to the message before it. */
export function reactionReply(entry: SessionMessageEntry, previous: SessionMessageEntry | undefined): string | null {
  if (entry.role !== "assistant" || entry.status !== "complete" || previous?.role !== "user") return null;
  const shown = entry.parts.filter(part => part.kind !== "reasoning" && part.kind !== "agentContext");
  const only = shown.length === 1 ? shown[0]! : null;
  const raw = previous.parts.flatMap(part => (part.kind === "text" ? [part.text] : [])).join("\n\n");
  if (only?.kind !== "text" || attribution(previous, raw)?.sender) return null;
  return REACTIONS.find(([emoji]) => emoji === only.text.trim())?.[0] ?? null;
}
