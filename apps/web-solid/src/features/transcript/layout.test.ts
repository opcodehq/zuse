// @ts-expect-error The project has no types for bun:test; `bun test` provides the module.
import { mock } from "bun:test";
import { test } from "node:test";
import assert from "node:assert/strict";
import type { MessagePart, SessionMessageEntry } from "@/core/protocol";
import type { ToolPart } from "./model";

// The transcript model re-exports a harness icon helper, whose module needs the Solid JSX compiler; bun has none.
mock.module("@/ui/harness", () => ({ harnessIcon: () => "" }));
const { buildItems, foldedText, foldsTurn } = await import("./layout");
const { compactedText, compactionOf } = await import("./compaction");
const { turnsOf, turnText } = await import("./turn");

const filledOf = (parts: readonly MessagePart[]) =>
  parts.map((part) => (part.kind === "text" || part.kind === "reasoning" ? part.text.trim().length > 0 : true));

test("uiBlock and visual keep their position relative to the reply when a turn settles", () => {
  const parts: MessagePart[] = [
    { id: "t1", kind: "tool", call: { kind: "exec", name: "exec", command: "ls" }, resolved: true },
    { id: "ui1", kind: "uiBlock", spec: 'root = BarChart("Sales", [{label: "A", value: 1}], "")' },
    { id: "v1", kind: "visual", path: "/tmp/chart.luau", title: "Chart" },
    { id: "t2", kind: "tool", call: { kind: "mcp", name: "map", server: "places", tool: "map" }, resolved: true, output: "Lisbon" },
    { id: "m1", kind: "mcpApp", toolId: "t2", title: "Map", server: "places" },
    { id: "reply", kind: "text", text: "Here is the summary." },
  ];
  const live: SessionMessageEntry = {
    id: "m1", role: "assistant", deviceId: "local", createdAt: 0, status: "streaming", parts,
  };
  const settled: SessionMessageEntry = { ...live, status: "complete" };

  const liveItems = buildItems(live.id, parts, filledOf(parts), true, foldsTurn(live));
  const settledItems = buildItems(settled.id, parts, filledOf(parts), false, foldsTurn(settled));

  assert.deepEqual(liveItems.map((item) => item.kind), ["group", "uiBlock", "visual", "group", "mcpApp", "text"]);
  assert.deepEqual(settledItems.map((item) => item.kind), ["fold", "uiBlock", "visual", "mcpApp", "text"]);
  // The plain result, for a view that can't be shown.
  const view = settledItems.find((item) => item.kind === "mcpApp");
  assert.equal(view?.tool?.output, "Lisbon");
});

test("text before the closing reply is folded once its turn settles", () => {
  const parts: MessagePart[] = [
    { id: "note", kind: "text", text: "Looking first." },
    { id: "t1", kind: "tool", call: { kind: "exec", name: "exec", command: "ls" }, resolved: true },
    { id: "a", kind: "text", text: "Found it." },
    { id: "b", kind: "text", text: "Fixed." },
    { id: "blank", kind: "text", text: "\n" },
  ];
  const settled: SessionMessageEntry = { id: "m1", role: "assistant", deviceId: "local", createdAt: 0, status: "complete", parts };
  const shown = (part: string) => !foldedText(settled, part);
  assert.deepEqual(["note", "a", "b", "missing"].map(shown), [false, true, true, true]);
  // The same parts the settled layout leaves outside its fold.
  const items = buildItems(settled.id, parts, filledOf(parts), false, true);
  assert.deepEqual(items.flatMap((item) => (item.kind === "text" ? [item.part.id] : [])), ["a", "b"]);
  assert.equal(foldedText({ ...settled, status: "streaming" }, "note"), false);
});

const compaction = (id: string, resolved: boolean) => ({ id, kind: "tool", call: { kind: "unknown", name: "Compact context" }, resolved }) as MessagePart;

test("a settled turn folds its compactions with the work", () => {
  const work: MessagePart[] = [
    { id: "t1", kind: "tool", call: { kind: "exec", name: "exec", command: "ls" }, resolved: true },
    compaction("c1", true),
    { id: "t2", kind: "tool", call: { kind: "exec", name: "exec", command: "pwd" }, resolved: true },
  ];
  const build = (parts: MessagePart[], streaming: boolean, compact: boolean) => buildItems("m1", parts, filledOf(parts), streaming, compact);
  const kinds = (...args: Parameters<typeof build>) => build(...args).map((item) => item.kind);
  assert.deepEqual(kinds(work, true, false), ["group", "compaction", "group"]);
  const [fold, ...rest] = build(work, false, true);
  assert.deepEqual(rest, []);
  assert.deepEqual(fold?.kind === "fold" && fold.tools.map((tool) => tool.key), ["t1", "t2"]);
  assert.equal(fold?.kind === "fold" && compactedText(fold.compactions), "compacted");
  assert.deepEqual(fold?.kind === "fold" && fold.body.map((item) => item.kind), ["group", "compaction", "group"]);
  // Nothing else to fold: it is what the turn did.
  assert.deepEqual(kinds([compaction("c1", true)], false, true), ["compaction"]);
  // In compact mode the one still running stays in sight.
  assert.deepEqual(kinds([compaction("c0", true), ...work, compaction("c2", false)], true, true), ["fold", "compaction"]);
  // One that never finished is a failure to see, not a step to fold.
  const [stopped, failed] = build([...work, compaction("c2", false)], false, true);
  assert.deepEqual([stopped?.kind === "fold" && stopped.compactions, failed?.kind], [1, "compaction"]);
});

test("a turn split by a limit closes once, with its whole time and every reply it shows", () => {
  const entry = (id: string, durationMs: number | undefined, parts: MessagePart[], over: Partial<SessionMessageEntry> = {}): SessionMessageEntry =>
    ({ id, role: "assistant", deviceId: "local", createdAt: 0, status: "complete", durationMs, parts, ...over });
  const text = (id: string, text: string): MessagePart => ({ id, kind: "text", text });
  const answer = (reply: string): MessagePart[] => [text("note", "Looking."), { id: "t", kind: "tool", call: { kind: "exec", name: "exec", command: "ls" }, resolved: true }, text("reply", reply)];
  const ask = (id: string) => entry(id, undefined, [text("p", "Go on")], { role: "user" });
  const messages = [ask("u1"), entry("a", 8_040_000, answer("First.")), entry("b", 3_600_000, answer("Second.")), ask("u2"), entry("c", 120_000, answer("Third.")), entry("d", 0, [])];
  const footers = () => [...turnsOf(messages)].map(([id, turn]) => [id, turn.workedMs, turnText(turn)]);
  assert.deepEqual(footers(), [["b", 11_640_000, "First.\n\nSecond."], ["c", 120_000, "Third."]]);
  // Picked up again: the entry that streams is the one that will close the turn.
  messages.push(entry("e", undefined, [text("p", "Still going")], { status: "streaming" }));
  assert.deepEqual(footers().map(([id]) => id), ["b", "e"]);
});

test("a compaction says how it stands, and its sizes when the agent reports them", () => {
  const part = (over: Partial<ToolPart>) => ({ id: "c1", kind: "tool", call: { kind: "unknown", name: "Compact context" }, ...over }) as ToolPart;
  assert.deepEqual(compactionOf(part({ resolved: false }), true), { state: "running" });
  assert.deepEqual(compactionOf(part({ resolved: false }), false), { state: "failed" });
  assert.deepEqual(compactionOf(part({ resolved: true, isError: true, output: "Not enough messages to compact." }), false), { state: "failed" });
  assert.deepEqual(compactionOf(part({ resolved: true, output: "Context reduced from 182000 to 24000 tokens." }), false), { state: "done", tokens: [182000, 24000] });
  assert.deepEqual(compactionOf(part({ resolved: true, output: "Context compacted." }), false), { state: "done", tokens: null });
});
