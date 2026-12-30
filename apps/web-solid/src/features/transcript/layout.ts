// `rows_for_entry` for the DOM: an entry's parts become display items, keyed so streaming never remounts them.
import type { MessagePart, SessionMessageEntry } from "@/core/protocol";
import { compactionOf, isCompaction } from "./compaction";
import { callOf, isAgentItem, isWorkflowRun, type ToolItem, type ToolPart } from "./model";

type Part<K extends MessagePart["kind"]> = Extract<MessagePart, { kind: K }>;

export type Item =
  | { kind: "group"; key: string; tools: ToolItem[]; live: boolean }
  | { kind: "fold"; key: string; tools: ToolItem[]; compactions: number; body: Item[]; live: boolean }
  | { kind: "text"; key: string; part: Part<"text"> }
  | { kind: "image"; key: string; part: Part<"image"> }
  | { kind: "visual"; key: string; part: Part<"visual"> }
  | { kind: "uiBlock"; key: string; part: Part<"uiBlock"> }
  | { kind: "mcpApp"; key: string; part: Part<"mcpApp">; tool?: ToolPart }
  | { kind: "input"; key: string; part: Part<"input">; answerTool?: ToolPart }
  | { kind: "error"; key: string; part: Part<"error"> }
  | { kind: "fork"; key: string; part: Part<"fork"> }
  | { kind: "workflow"; key: string; part: ToolPart }
  | { kind: "compaction"; key: string; part: ToolPart };

const toolName = (call: ReturnType<typeof callOf>) => (call.kind === "unknown" ? call.name : call.kind === "mcp" ? call.tool : undefined);
const isQuestionTool = (name: string | undefined) => !!name && /ask.?user.?question|request.?user.?input/i.test(name);

/** The nearest earlier question tool call that has settled; it holds the answer the agent received. */
function answerToolBefore(parts: readonly MessagePart[], ix: number): ToolPart | undefined {
  for (let i = ix - 1; i >= 0; i--) {
    const part = parts[i]!;
    if (part.kind === "input") return undefined;
    if (part.kind === "tool" && isQuestionTool(toolName(callOf(part))) && part.resolved && !part.isError) return part;
  }
  return undefined;
}

/** Calls that stay visible beside the tools instead of joining their group. */
const ownLine = (part: ToolPart) => (isWorkflowRun(callOf(part)) ? "workflow" : isCompaction(part) ? "compaction" : null);

const isApproval = (part: Part<"input">) =>
  (part.questions as { approvalPrompt?: unknown }[]).some((q) => q.approvalPrompt);

/** A settled assistant turn folds its work under one header, leaving only the reply. */
export const foldsTurn = (entry: SessionMessageEntry) => entry.role === "assistant" && entry.status !== "streaming";

const filledText = (part: MessagePart | undefined): part is Part<"text"> => part?.kind === "text" && /\S/.test(part.text);

/** Where a settled turn's closing run of text begins, the reply it leaves outside its fold. */
function replyStart(entry: SessionMessageEntry): number {
  let start = entry.parts.length - 1;
  while (start >= 0 && !filledText(entry.parts[start])) start--;
  while (start > 0 && filledText(entry.parts[start - 1])) start--;
  return start;
}

/** Whether a settled turn keeps this text under its fold header: everything before the closing run of text. */
export function foldedText(entry: SessionMessageEntry, partId: string): boolean {
  if (!foldsTurn(entry)) return false;
  const ix = entry.parts.findIndex((part) => part.id === partId);
  return ix >= 0 && ix < replyStart(entry);
}

/** The reply a settled turn shows, without the narration under its fold header. */
export const replyText = (entry: SessionMessageEntry) =>
  entry.parts.slice(Math.max(0, replyStart(entry))).filter(filledText).map((part) => part.text).join("\n\n");

/**
 * Build display items. `filled[i]` says whether text/reasoning part `i` has visible text; it is passed in
 * so this never reads streamed text and reruns only when parts change shape.
 */
export function buildItems(
  id: string,
  parts: readonly MessagePart[],
  filled: readonly boolean[],
  streaming: boolean,
  compact: boolean,
  keepLiveReply = false,
): Item[] {
  const items: Item[] = [];
  const last = parts.length - 1;
  let replyStart: number | null = null;
  if (compact && (!streaming || keepLiveReply)) {
    let start = -1;
    for (let i = last; i >= 0; i--) if (parts[i]!.kind === "text" && filled[i]) { start = i; break; }
    if (start >= 0) {
      while (start > 0 && parts[start - 1]!.kind === "text" && filled[start - 1]) start--;
      replyStart = start;
    }
  }
  let group: ToolItem[] = [];
  let groupIx = 0;
  let groupLast = 0;
  let foldAt: number | null = null;
  const flush = () => {
    if (!group.length) return;
    items.push({ kind: "group", key: `${id}#g${groupIx++}`, tools: group, live: streaming && groupLast === last });
    group = [];
  };
  parts.forEach((part, ix) => {
    const key = `${id}#${part.id}`;
    switch (part.kind) {
      case "tool": {
        const call = callOf(part);
        if (part.resolved && !part.isError && call.kind === "mcp" && call.server === "zuse" && call.tool === "show_ui") return;
        const line = ownLine(part);
        if (line) {
          if (!compact) flush();
          items.push({ kind: line, key, part });
          return;
        }
        const item: ToolItem = { key: part.id, kind: "call", part };
        if (compact) foldAt ??= items.length;
        else if (group[0] && isAgentItem(group[0]) !== isAgentItem(item)) flush();
        group.push(item);
        groupLast = ix;
        return;
      }
      case "reasoning": {
        if (!filled[ix]) return;
        if (compact) foldAt ??= items.length;
        else if (group[0] && isAgentItem(group[0])) flush();
        group.push({ key: part.id, kind: "thought", part });
        groupLast = ix;
        return;
      }
      case "agentContext":
        return;
      default:
        break;
    }
    if (compact && part.kind === "text" && filled[ix] && (replyStart === null || ix < replyStart)) {
      foldAt ??= items.length;
      group.push({ key: part.id, kind: "note", part });
      groupLast = ix;
      return;
    }
    if (!compact) flush();
    switch (part.kind) {
      case "text":
        if (filled[ix]) items.push({ kind: "text", key, part });
        return;
      case "image": items.push({ kind: "image", key, part }); return;
      case "visual": items.push({ kind: "visual", key, part }); return;
      case "uiBlock": items.push({ kind: "uiBlock", key, part }); return;
      case "mcpApp":
        items.push({ kind: "mcpApp", key, part, tool: parts.find((tool): tool is ToolPart => tool.kind === "tool" && tool.id === part.toolId) });
        return;
      case "error": items.push({ kind: "error", key, part }); return;
      case "fork": items.push({ kind: "fork", key, part }); return;
      case "input":
        // Approvals have their own surface above the composer.
        if (!isApproval(part)) items.push({ kind: "input", key, part, answerTool: part.resolved ? answerToolBefore(parts, ix) : undefined });
        return;
    }
  });
  if (compact) {
    // With nothing else to fold, a compaction keeps its own line. So does one that is running or failed.
    const foldedCompaction = (part: MessagePart): part is ToolPart =>
      part.kind === "tool" && isCompaction(part) && compactionOf(part, streaming).state === "done";
    if (group.length) {
      const work: MessagePart[] = [];
      const workFilled: boolean[] = [];
      parts.forEach((part, ix) => {
        const keep =
          (part.kind === "tool" && (!ownLine(part) || foldedCompaction(part))) ||
          (part.kind === "reasoning" && filled[ix]) ||
          (part.kind === "text" && filled[ix] && (replyStart === null || ix < replyStart));
        if (keep) {
          work.push(part);
          workFilled.push(filled[ix]!);
        }
      });
      const body = buildItems(id, work, workFilled, streaming, false);
      const folded = (item: Item) => item.kind === "compaction" && foldedCompaction(item.part);
      const at = items.slice(0, foldAt ?? items.length).filter((item) => !folded(item)).length;
      const shown = items.filter((item) => !folded(item));
      shown.splice(at, 0, { kind: "fold", key: `${id}#work`, tools: group, compactions: items.length - shown.length, body, live: streaming });
      return shown;
    }
  } else flush();
  return items;
}
