import assert from "node:assert/strict";
import { test } from "node:test";
import { flush } from "solid-js";
import { setInternsEnabled, internsEnabled, leadEnabled, setLeadEnabled } from "./experiments";
import { setState } from "./store";
import { navigate, openChat, view } from "./view";
import { hiddenInternChat } from "./interns";
import type { Intern } from "./intern-types";

test("Interns require an explicit opt-in for each account and do not expose disabled conversations", () => {
  const values = new Map<string, string>();
  const original = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    value: {
      getItem: (key: string) => values.get(key) ?? null,
      setItem: (key: string, value: string) => values.set(key, value),
      removeItem: (key: string) => values.delete(key),
    },
  });
  const account = (id: string) => {
    setState(draft => {
      draft.account = { user: { id } };
      draft.accountEpoch = draft.epoch;
    });
    flush();
  };
  try {
    setState(draft => {
      draft.interns = [{
        id: "one", coordinatorChatId: "captain", previousCoordinatorChats: ["former"], workers: [{ chatId: "worker" }],
      } as Intern, {
        id: "lead", coordinatorChatId: "zapper-lead-0", previousCoordinatorChats: [], workers: [], lead: { mode: "ask", cases: [] },
      } as unknown as Intern];
    });
    account("test-first");
    assert.equal(internsEnabled(), false);
    for (const chat of ["captain", "former", "worker", "zot-legacy-1", "intern-worker-new"]) {
      assert.equal(hiddenInternChat(chat), true);
      openChat(chat);
      flush();
      assert.equal(view.selectedChatId, null);
    }
    navigate({ kind: "interns", internId: "one" });
    flush();
    assert.equal(view.route.kind, "chat");
    assert.equal(hiddenInternChat("regular"), false);
    setInternsEnabled(true);
    flush();
    openChat("worker");
    flush();
    assert.deepEqual({ ...view.route }, { kind: "interns", internId: "one" });
    assert.equal(values.get("zuse.web.experimental.zappers:user:test-first"), "true");
    // Interns don't bring the lead along: it has its own switch.
    assert.equal(leadEnabled(), false);
    assert.equal(hiddenInternChat("zapper-lead-0"), true);
    assert.equal(hiddenInternChat("worker"), false);
    setLeadEnabled(true);
    openChat("zapper-lead-0");
    flush();
    assert.equal(view.selectedChatId, "zapper-lead-0");
    openChat(null);
    setLeadEnabled(false);
    openChat("zapper-lead-0");
    navigate({ kind: "lead" });
    flush();
    assert.equal(view.selectedChatId, null);
    assert.equal(view.route.kind, "chat");
    assert.equal(internsEnabled(), true);
    setInternsEnabled(false);
    setLeadEnabled(true);
    assert.equal(internsEnabled(), true);
    account("test-second");
    assert.equal(internsEnabled() || leadEnabled(), false);
    account("test-first");
    assert.equal(internsEnabled(), true);
    setInternsEnabled(false);
    flush();
    assert.equal(internsEnabled() || leadEnabled(), false);
    assert.equal(hiddenInternChat("captain"), true);
    assert.equal(values.has("zuse.web.experimental.zappers:user:test-first"), false);
  } finally {
    openChat(null);
    setState(draft => { draft.account = null; draft.accountEpoch = -1; draft.interns = []; });
    flush();
    if (original) Object.defineProperty(globalThis, "localStorage", original);
    else Reflect.deleteProperty(globalThis, "localStorage");
  }
});
