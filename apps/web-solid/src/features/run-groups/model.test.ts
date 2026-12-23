import { describe, test } from "node:test";
import assert from "node:assert/strict";
import { memberOf, openGroupOf, stopWarning, togglePick, type Pick, type RunGroup } from "./model";

const pick = (model: string, accountId?: string): Pick => ({ harness: "codex", model, accountId });
const group = (statuses: RunGroup["members"][number]["status"][]): RunGroup => ({
  id: "g", spaceId: "s", prompt: "p", base: "abc", state: "open", lead: "0", createdAt: "",
  members: statuses.map((status, index) => ({ chatId: String(index), status, config: { harness: "codex" } as never })),
});

describe("picks", () => {
  test("a second click removes a model, and the last one stays", () => {
    const two = togglePick([pick("a")], pick("b"));
    assert.deepEqual(two.map(p => p.model), ["a", "b"]);
    const one = togglePick(two, pick("a"));
    assert.deepEqual(one.map(p => p.model), ["b"]);
    assert.deepEqual(togglePick(one, pick("b")), one);
  });
  test("one model on two accounts is two picks, and five is the limit", () => {
    let picks = togglePick([pick("a", "home")], pick("a", "work"));
    assert.equal(picks.length, 2);
    for (const model of ["b", "c", "d", "e"]) picks = togglePick(picks, pick(model));
    assert.equal(picks.length, 5);
  });
});

test("only an open group claims its chats", () => {
  const open = group(["finished", "running"]);
  assert.equal(openGroupOf([open], "1"), open);
  assert.equal(openGroupOf([{ ...open, state: "kept" }], "1"), undefined);
  assert.equal(openGroupOf([open], null), undefined);
  // A chosen group still says which model a chat ran.
  assert.equal(memberOf([{ ...open, state: "kept" }], "1"), open.members[1]);
  assert.equal(memberOf([open], "other"), undefined);
});

test("choosing warns only about other agents that have not finished", () => {
  assert.equal(stopWarning(group(["finished", "failed"]), "0"), null);
  assert.equal(stopWarning(group(["running", "finished"]), "0"), null);
  assert.equal(stopWarning(group(["finished", "running"]), "0"), "1 model hasn't finished. Its chat will be stopped and archived.");
  assert.equal(stopWarning(group(["running", "needsInput"]), null), "2 models haven't finished. Their chats will be stopped and archived.");
});
