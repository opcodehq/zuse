import { describe, test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import type { Zapper } from "@/core/zapper-types";
import { THREAD_LOOKS, threadLabel, threadMark, type ThreadStatus } from "./thread-model";

type Parity = {
  zapper: Pick<Zapper, "workers" | "issues">;
  marks: { queued: boolean; status: ThreadStatus; started: boolean; mark: string }[];
  looks: Record<string, { label: string; glyph: string; tone: string | null }>;
  labels: { chatId: string; title: string | null; label: string }[];
};
const parity: Parity = JSON.parse(readFileSync(new URL("./thread-parity.json", import.meta.url), "utf8"));
const source = (file: string) => readFileSync(new URL(file, import.meta.url), "utf8");

describe("Zapper thread marks and names (shared with desktop)", () => {
  test("marks follow the queue, then the chat, as on desktop", () => {
    for (const c of parity.marks) assert.equal(threadMark(c.queued, c.status, c.started), c.mark, JSON.stringify(c));
  });

  test("each mark wears the same glyph and issue status colour as on desktop", () => {
    assert.deepEqual(THREAD_LOOKS, parity.looks);
    // Working is In progress yellow and needs you the Needs you orange, never the same.
    assert.equal(THREAD_LOOKS.working.tone, "inProgress");
    assert.equal(THREAD_LOOKS.needsYou.tone, "needsYou");
  });

  test("threads are named CODE · issue title, then the thread title, then the objective", () => {
    for (const c of parity.labels) assert.equal(threadLabel(parity.zapper, c.chatId, c.title), c.label, c.chatId);
  });

  test("every surface draws the shared mark and name", () => {
    for (const file of ["./Sidebar.tsx", "./Threads.tsx", "./Issues.tsx"]) {
      assert.ok(source(file).includes("<ThreadMarkIcon"), `${file} draws its own thread mark`);
      assert.ok(source(file).includes("workerLabel("), `${file} names threads its own way`);
    }
  });
});
