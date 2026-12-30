// A context compaction, which reads as a line across the transcript instead of a tool call. As desktop's `compaction`.
import { callOf, type ToolPart } from "./model";

export type Compaction = { state: "running" | "failed" } | { state: "done"; tokens: [before: number, after: number] | null };

/** The call agents report a context compaction as. */
export function isCompaction(part: ToolPart) {
  const call = callOf(part);
  return call.kind === "unknown" && call.name === "Compact context" && call.input == null;
}

/** A turn that ended before its compaction did reads as failed, not as running forever. */
export function compactionOf(part: ToolPart, streaming: boolean): Compaction {
  if (!part.resolved && streaming) return { state: "running" };
  if (!part.resolved || part.isError) return { state: "failed" };
  // "Context reduced from 182000 to 24000 tokens."
  const [before, after] = (part.output ?? "").match(/\d+/g)?.map(Number) ?? [];
  return { state: "done", tokens: before !== undefined && after !== undefined ? [before, after] : null };
}

/** What a fold's header says about the compactions inside it. */
export const compactedText = (count: number) => (count > 1 ? `compacted ${count} times` : count ? "compacted" : "");
