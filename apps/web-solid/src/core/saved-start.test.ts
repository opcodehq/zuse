import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
const store = new Map<string, string>();
Object.assign(globalThis, { localStorage: { getItem: (key: string) => store.get(key) ?? null, setItem: (key: string, value: string) => void store.set(key, value), removeItem: (key: string) => void store.delete(key) } });
const { forgetStart, keepAccount, keepLists, keepTeam, savedAccount, savedLists, savedTeam } = await import("./saved-start");

const ada = { user: { id: "ada" }, orgId: "acme" };
beforeEach(() => { forgetStart(); store.clear(); });

test("a start shows the lists of the person and workspace they belong to", () => {
  keepAccount(ada);
  keepTeam("ada", [{ id: "acme" }]);
  keepLists("ada", "acme", { chats: [{ workspaceId: "ws1" }] });
  keepLists("ada", "acme", { context: { projects: [] } });
  assert.deepEqual(savedAccount(), ada);
  assert.deepEqual(savedTeam("ada"), [{ id: "acme" }]);
  assert.deepEqual(savedLists("ada", "acme"), { chats: [{ workspaceId: "ws1" }], context: { projects: [] } });
  assert.deepEqual(savedLists("ada", null), { chats: [], context: null });
  assert.deepEqual(savedLists("grace", "acme"), { chats: [], context: null });
});

test("another person's sign-in and a sign-out leave nothing behind", () => {
  keepAccount(ada);
  keepLists("ada", "acme", { chats: [{ workspaceId: "ws1" }] });
  keepAccount({ user: { id: "grace" }, orgId: null });
  assert.deepEqual(savedLists("ada", "acme").chats, []);
  keepLists("ada", "acme", { chats: [{ workspaceId: "ws1" }] });
  assert.deepEqual(savedLists("ada", "acme").chats, []);
  forgetStart();
  assert.equal(savedAccount(), null);
});

test("only the workspaces read last are kept", () => {
  keepAccount(ada);
  for (const org of ["a", "b", "c", "d", "e"]) keepLists("ada", org, { chats: [{ workspaceId: org }] });
  assert.deepEqual(["a", "b", "c", "d", "e"].map(org => savedLists("ada", org).chats.length), [0, 1, 1, 1, 1]);
});
