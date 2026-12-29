import assert from "node:assert/strict";
import { test } from "node:test";
import { settleRun, type Run } from "./run";

const runs: Run[] = [{ agent: "codex", model: "gpt-6" }, { agent: "zuse", model: "local/codex/gpt-6" }, { agent: "zuse", model: "chatgpt/gpt-6" }];
const lists = (rows: Record<string, string[] | "loading" | "error">) => (agent: string) => {
  const list = rows[agent] ?? "loading";
  return list === "loading" ? { status: "loading" as const } : list === "error" ? { status: "error" as const, message: "" } : { status: "ready" as const, value: list.map(id => ({ id, label: id })) };
};
const settle = (offered: string[], rows: Parameters<typeof lists>[0], wanted = runs) =>
  settleRun(wanted, offered, lists(rows), (_, models, id) => models.find(model => model.id === id)?.id);

test("a linked run is the first one offered here", () => {
  assert.deepEqual(settle(["codex", "zuse"], { codex: ["gpt-6"] }), { agent: "codex", model: "gpt-6", missing: false });
  assert.deepEqual(settle(["zuse"], { zuse: ["managed/a", "chatgpt/gpt-6"] }), { agent: "zuse", model: "chatgpt/gpt-6", missing: false });
  assert.deepEqual(settle(["zuse"], { zuse: ["managed/a", "chatgpt/gpt-6"] }, [{ agent: "zuse", model: "chatgpt/" }]), { agent: "zuse", model: "chatgpt/gpt-6", missing: false });
  assert.deepEqual(settle(["codex"], {}, [{ agent: "codex", model: null }]), { agent: "codex", missing: false });
});

test("it waits for a list and falls back when nothing has it", () => {
  assert.equal(settle(["codex"], { codex: "loading" }), null);
  assert.deepEqual(settle(["codex", "zuse"], { codex: "error", zuse: ["managed/a"] }), { agent: "codex", missing: true });
  assert.deepEqual(settle(["cursor"], {}), { missing: true });
  assert.deepEqual(settle(["cursor"], {}, []), { missing: true });
});
