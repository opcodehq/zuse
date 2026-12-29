// A transcript reduced to what a reader needs. Every export format renders from this one shape.
import { messageLine } from "@/features/interns/messages";
import type { MessagePart, SessionMessageEntry } from "@/core/protocol";
import { answersWithFiles, callOf, parseAttachments, toolChipContent, userRawText, type ToolCall, type ToolPart } from "@/features/transcript/model";
import { imageMime } from "@/ui/imageUrl";

export interface ExportAttachment {
  /** Where the owning device keeps the file. It is a lookup key; no format prints it. */
  path: string;
  name: string;
  mime: string;
  /** A type a reader can show inline. */
  image: boolean;
}

export type ExportBlock =
  | { kind: "text"; markdown: string }
  | { kind: "reasoning"; markdown: string }
  | {
      kind: "tool";
      label: string;
      /** One line: what the call did, cut to `SUMMARY_MAX` characters. */
      detail: string;
      /** The whole call, when `detail` could not hold it: a long or multi-line command, a file's content. */
      input: string;
      inputLang: string;
      output: string;
      failed: boolean;
      call: unknown;
    }
  | { kind: "attachment"; attachment: ExportAttachment }
  | { kind: "question"; items: ExportQuestion[] }
  | { kind: "note"; text: string; failed: boolean };

export interface ExportQuestion {
  header: string;
  question: string;
  options: string[];
  /** What the user answered, or null while the question is open or the answer is not on record. */
  answer: string | null;
}

export interface ExportMessage {
  id: string;
  role: string;
  createdAt: number;
  status?: string;
  blocks: ExportBlock[];
}

export interface ExportChat {
  id: string;
  title: string;
  exportedAt: number;
  /** Minutes east of UTC at a moment. Times in the export are written in this zone. */
  utcOffset?: (ms: number) => number;
  messages: ExportMessage[];
}

export interface ExportMeta {
  id: string;
  title?: string | null;
  exportedAt?: number;
  utcOffset?: (ms: number) => number;
}

export function attachmentOf(path: string, name?: string, reported?: string | null): ExportAttachment {
  const mime = imageMime(path, reported);
  return { path, name: name || path.split(/[/\\]/).pop() || path, mime, image: mime.startsWith("image/") };
}

interface RawQuestion {
  id?: string;
  header?: string;
  question?: string;
  options?: string[];
  approvalPrompt?: unknown;
}

// The rules below follow transcript/layout.ts: a question is an `input` part, and what the user answered is the
// output of the nearest earlier question tool call. Permission requests have their own surface there, so not here.
const isQuestionTool = (part: ToolPart) => {
  const call = callOf(part);
  const name = call.kind === "unknown" ? call.name : call.kind === "mcp" ? call.tool : undefined;
  return !!name && /ask.?user.?question|request.?user.?input/i.test(name);
};

const questionsOf = (part: Extract<MessagePart, { kind: "input" }>) => part.questions as RawQuestion[];

const isApproval = (part: Extract<MessagePart, { kind: "input" }>) => questionsOf(part).some((q) => q.approvalPrompt);

function answerToolBefore(parts: readonly MessagePart[], ix: number): ToolPart | undefined {
  for (let i = ix - 1; i >= 0; i--) {
    const part = parts[i]!;
    if (part.kind === "input") return undefined;
    if (part.kind === "tool" && isQuestionTool(part) && part.resolved && !part.isError) return part;
  }
  return undefined;
}

/**
 * Each question's answer, cut out of the question tool's output: `The user answered: "Q1"="A1", "Q2"="A2". Read the
 * answers carefully …`, or `User has answered your questions: … You can now continue …`. When the output does not follow that shape the whole text goes to the first question.
 */
export function parseAnswers(raw: string, questions: readonly { question: string }[]): (string | null)[] {
  const whole = questions.map((_, i) => (i === 0 ? raw : null));
  const text = raw.replace(/^(?:The user answered|User has answered your questions):\s*/i, "").replace(/\.\s*(?:Read the answers carefully|You can now continue)[\s\S]*$/, "");
  const marks = questions.map((q) => ({ mark: `"${q.question}"="`, at: text.indexOf(`"${q.question}"="`) }));
  if (marks.some((m, i) => m.at < 0 || (i > 0 && m.at <= marks[i - 1]!.at))) return whole;
  return marks.map((m, i) => text.slice(m.at + m.mark.length, marks[i + 1]?.at ?? text.length).replace(/"[,\s]*$/, "").trim());
}

/** The longest summary line of a tool call. The rest goes inside the fold. */
export const SUMMARY_MAX = 100;

const clipSummary = (text: string) => (text.length > SUMMARY_MAX ? `${text.slice(0, SUMMARY_MAX - 1).trimEnd()}…` : text);

/** The whole of a call that its summary line `line` does not show, with the language to set it in. */
function callInput(call: ToolCall, line: string): { input: string; inputLang: string } {
  let input = "";
  let inputLang = "text";
  if (call.kind === "exec") {
    input = call.command;
    inputLang = "sh";
  } else if (call.kind === "writeFile") input = call.content ? `${call.path}\n${call.content}` : "";
  else if ((call.kind === "mcp" || call.kind === "unknown") && call.input !== undefined && call.input !== null) {
    try {
      input = JSON.stringify(call.input, null, 2);
      inputLang = "json";
    } catch {
      input = "";
    }
  }
  // A summary clipped to one line loses text. Calls that have no input of their own keep the line whole.
  if (!input && line.length > SUMMARY_MAX) return { input: line, inputLang: "text" };
  // The summary shows the call whole only when it holds the input exactly and is short.
  const fits = line.length <= SUMMARY_MAX && line.includes(input);
  return fits ? { input: "", inputLang: "text" } : { input, inputLang };
}

function blocksOf(entry: SessionMessageEntry, outputs: ReadonlyMap<string, string>): ExportBlock[] {
  const blocks: ExportBlock[] = [];
  // The question tool's output is shown as the answer, so the call itself is not listed as well.
  const answerTools = new Map<string, ToolPart>();
  entry.parts.forEach((part, ix) => {
    if (part.kind !== "input" || !part.resolved || isApproval(part)) return;
    const tool = answerToolBefore(entry.parts, ix);
    if (tool) answerTools.set(part.id, tool);
  });
  const answered = new Set([...answerTools.values()].map((tool) => tool.id));
  if (entry.role === "user") {
    // A sent prompt carries its attachments as a text trailer; the reader wants them as files.
    const { text, attachments } = parseAttachments(messageLine(userRawText(entry)));
    if (text.trim()) blocks.push({ kind: "text", markdown: text });
    for (const item of attachments) blocks.push({ kind: "attachment", attachment: attachmentOf(item.path, item.name) });
  }
  for (const part of entry.parts) {
    switch (part.kind) {
      case "text":
        if (entry.role !== "user" && /\S/.test(part.text)) blocks.push({ kind: "text", markdown: part.text });
        break;
      case "reasoning":
        if (/\S/.test(part.text)) blocks.push({ kind: "reasoning", markdown: part.text });
        break;
      case "tool": {
        if (answered.has(part.id)) break;
        const [label, line] = toolChipContent(callOf(part));
        const detail = clipSummary(line);
        // The stored output is a short summary; the full text came from the sidecar blob when it could be read.
        const output = (part.outputRef ? outputs.get(part.outputRef) : undefined) ?? part.output ?? "";
        blocks.push({ kind: "tool", label, detail, ...callInput(callOf(part), line), output: output.trimEnd(), failed: !!part.isError, call: part.call });
        break;
      }
      case "image":
        blocks.push({ kind: "attachment", attachment: attachmentOf(part.path, part.name, part.mimeType) });
        break;
      case "visual":
        blocks.push({ kind: "note", text: `Visual: ${part.title}`, failed: false });
        break;
      case "error":
        blocks.push({ kind: "note", text: part.message, failed: true });
        break;
      case "fork":
        blocks.push({ kind: "note", text: `Forked from "${part.sourceTitle}"`, failed: false });
        break;
      case "input": {
        if (isApproval(part)) break;
        const asked = questionsOf(part).filter((q) => q.question);
        if (!asked.length) break;
        const tool = answerTools.get(part.id);
        const raw = tool ? ((tool.outputRef ? outputs.get(tool.outputRef) : undefined) ?? tool.output ?? "").trim() : "";
        const answers = raw ? parseAnswers(raw, asked as { question: string }[]) : [];
        const given = answersWithFiles(part);
        const answerTo = (q: RawQuestion, i: number) => {
          const own = given.find((answer) => answer.questionId === q.id);
          return own ? own.text || own.files.map((file) => file.name).join(", ") || null : answers[i] || null;
        };
        blocks.push({
          kind: "question",
          items: asked.map((q, i) => ({ header: q.header ?? "", question: q.question!, options: q.options ?? [], answer: answerTo(q, i) })),
        });
        for (const file of given.flatMap((answer) => answer.files)) blocks.push({ kind: "attachment", attachment: attachmentOf(file.path, file.name) });
        break;
      }
      default:
        break;
    }
  }
  return blocks;
}

export function buildExport(meta: ExportMeta, entries: readonly SessionMessageEntry[], outputs: ReadonlyMap<string, string> = new Map()): ExportChat {
  return {
    id: meta.id,
    title: meta.title?.trim() || "Untitled chat",
    exportedAt: meta.exportedAt ?? Date.now(),
    utcOffset: meta.utcOffset,
    messages: entries
      .map((entry) => ({ id: entry.id, role: entry.role, createdAt: entry.createdAt, status: entry.status, blocks: blocksOf(entry, outputs) }))
      .filter((message) => message.blocks.length > 0),
  };
}

/** Tool parts whose full output has to be fetched, with the ref that names it. */
export function outputRefs(entries: readonly SessionMessageEntry[]): string[] {
  const refs: string[] = [];
  for (const entry of entries) for (const part of entry.parts) if (part.kind === "tool" && part.outputRef) refs.push(part.outputRef);
  return refs;
}

/** Reasoning and tool calls: the work that every format folds away from the reply. */
export type Step = Extract<ExportBlock, { kind: "reasoning" | "tool" }>;

export const isStep = (block: ExportBlock): block is Step => block.kind === "reasoning" || block.kind === "tool";

const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;

/** "4 steps", "3 tool calls", "1 reasoning", "1 failed": what is in a run of steps, the first part being its size. */
function stepsParts(steps: readonly Step[]) {
  const tools = steps.filter((step) => step.kind === "tool");
  const failed = tools.filter((step) => step.kind === "tool" && step.failed).length;
  const parts = [plural(steps.length, "step")];
  if (tools.length) parts.push(plural(tools.length, "tool call"));
  if (steps.length > tools.length) parts.push(`${steps.length - tools.length} reasoning`);
  if (failed) parts.push(`${failed} failed`);
  return parts;
}

/** "4 steps · 3 tool calls · 1 reasoning · 1 failed", as HTML: the label on the fold around a run of steps. */
export const stepsSummary = (steps: readonly Step[]) => {
  const [size, ...rest] = stepsParts(steps);
  return [`<b>${size}</b>`, ...rest].join(" · ");
};

/** The same label as plain text, and for a single step what that step is. */
export function stepsLabel(steps: readonly Step[]) {
  const only = steps.length === 1 ? steps[0]! : undefined;
  if (only?.kind === "reasoning") return "Reasoning";
  if (only?.kind === "tool") return `${only.label}${only.failed ? " (failed)" : ""}${only.detail ? ` ${only.detail}` : ""}`;
  return stepsParts(steps).join(" · ");
}

/** `body` is what the fold holds, in order: the steps and, in compact form, the narration between them. */
export type Section = ExportBlock | { kind: "steps"; steps: Step[]; body: ExportBlock[] };

/**
 * A message's blocks with the work gathered into `steps` sections.
 * Normal form: each run of reasoning and tool blocks is one section, in time order.
 * Compact form, as in the transcript: one section for the whole turn, placed where the first step is. It holds every
 * step and all the text before the reply, the reply being the last run of text. Everything else stays where it is.
 */
export function groupSteps(blocks: readonly ExportBlock[], compact = false): Section[] {
  if (compact && blocks.some(isStep)) {
    let reply = -1;
    for (let i = blocks.length - 1; i >= 0; i--) {
      if (blocks[i]!.kind !== "text") continue;
      reply = i;
      while (reply > 0 && blocks[reply - 1]!.kind === "text") reply--;
      break;
    }
    const out: Section[] = [];
    let fold: Extract<Section, { kind: "steps" }> | undefined;
    blocks.forEach((block, i) => {
      if (!isStep(block) && !(block.kind === "text" && reply >= 0 && i < reply)) return void out.push(block);
      if (!fold) out.push((fold = { kind: "steps", steps: [], body: [] }));
      if (isStep(block)) fold.steps.push(block);
      fold.body.push(block);
    });
    return out;
  }
  const out: Section[] = [];
  for (const block of blocks) {
    const last = out[out.length - 1];
    if (!isStep(block)) out.push(block);
    else if (last?.kind === "steps") {
      last.steps.push(block);
      last.body.push(block);
    } else out.push({ kind: "steps", steps: [block], body: [block] });
  }
  return out;
}

/** Each distinct attachment once, in reading order. */
export function attachmentsOf(chat: ExportChat): ExportAttachment[] {
  const seen = new Map<string, ExportAttachment>();
  for (const message of chat.messages) {
    for (const block of message.blocks) if (block.kind === "attachment" && !seen.has(block.attachment.path)) seen.set(block.attachment.path, block.attachment);
  }
  return [...seen.values()];
}

/** A name safe on every file system and free of direction overrides. */
export const safeFileName = (name: string) =>
  name.replace(/[<>:"/\\|?*\x00-\x1f\x7f؜‎‏‪-‮⁦-⁩]/g, "_").replace(/[. ]+$/, "") || "file";

/** The file name each attachment gets inside the zip, unique even when two uploads share a name. */
export function planFiles(attachments: readonly ExportAttachment[]): Map<string, string> {
  const files = new Map<string, string>();
  const used = new Set<string>();
  for (const attachment of attachments) {
    if (files.has(attachment.path)) continue;
    const base = safeFileName(attachment.name);
    let name = base;
    for (let n = 2; used.has(name.toLowerCase()); n++) name = `${n}-${base}`;
    used.add(name.toLowerCase());
    files.set(attachment.path, name);
  }
  return files;
}

export const ATTACHMENT_DIR = "attachments";

/** The path of a bundled attachment inside the zip, as plain text, or null when it is not bundled. */
export const filePath = (files: ReadonlyMap<string, string> | undefined, attachment: ExportAttachment): string | null => {
  const file = files?.get(attachment.path);
  return file ? `${ATTACHMENT_DIR}/${file}` : null;
};

/** The link a document inside the zip uses for an attachment, or null when the attachment is not bundled. */
export function fileLink(files: ReadonlyMap<string, string> | undefined, attachment: ExportAttachment): string | null {
  const file = files?.get(attachment.path);
  return file ? `${ATTACHMENT_DIR}/${encodeURIComponent(file).replace(/[()]/g, (c) => (c === "(" ? "%28" : "%29"))}` : null;
}

export const roleLabel = (role: string) => (role === "user" ? "User" : role === "assistant" ? "Assistant" : "System");

/** The exporting browser's own offset at that moment, so daylight saving is right for each time. */
export const localOffset = (ms: number) => -new Date(ms).getTimezoneOffset();

/**
 * "2026-07-01 22:45 +07:00": the time of the person who exported, with its offset so any reader can place it.
 * An offset of zero reads "UTC".
 */
export function formatWhen(ms: number, utcOffset: (ms: number) => number = localOffset) {
  const minutes = utcOffset(ms);
  const shifted = new Date(ms + minutes * 60_000).toISOString();
  const pad = (n: number) => String(n).padStart(2, "0");
  const zone = minutes === 0 ? "UTC" : `${minutes < 0 ? "-" : "+"}${pad(Math.floor(Math.abs(minutes) / 60))}:${pad(Math.abs(minutes) % 60)}`;
  return `${shifted.slice(0, 10)} ${shifted.slice(11, 16)} ${zone}`;
}

/** A file name stem for the export: the title, then the date. */
export function exportStem(chat: ExportChat) {
  // Letters and digits of any script stay; everything else, such as backticks and quotes in a title, becomes a hyphen.
  const slug = chat.title.replace(/[^\p{L}\p{N}]+/gu, "-").slice(0, 60).replace(/^-+|-+$/g, "") || "chat";
  return `${slug}-${formatWhen(chat.exportedAt, chat.utcOffset).slice(0, 10)}`;
}
