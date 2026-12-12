import assert from "node:assert/strict";
import { test } from "node:test";
import { flush } from "solid-js";
import { setZappersEnabled, zappersEnabled } from "./experiments";
import { setState } from "./store";
import { navigate, openChat, view } from "./view";
import { hiddenZapperChat } from "./zappers";
import type { Zapper } from "./zapper-types";

test("Zappers require an explicit opt-in for each account and do not expose disabled conversations", () => {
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
      draft.zappers = [{
        id: "one", coordinatorChatId: "captain", previousCoordinatorChats: ["former"], workers: [{ chatId: "worker" }],
      } as Zapper];
    });
    account("test-first");
    assert.equal(zappersEnabled(), false);
    for (const chat of ["captain", "former", "worker", "zot-legacy-1", "zapper-worker-new"]) {
      assert.equal(hiddenZapperChat(chat), true);
      openChat(chat);
      flush();
      assert.equal(view.selectedChatId, null);
    }
    navigate({ kind: "newZapper" });
    navigate({ kind: "zappers", zapperId: "one" });
    flush();
    assert.equal(view.route.kind, "chat");
    assert.equal(hiddenZapperChat("regular"), false);
    setZappersEnabled(true);
    flush();
    openChat("worker");
    flush();
    assert.deepEqual({ ...view.route }, { kind: "zappers", zapperId: "one" });
    assert.equal(values.get("zuse.web.experimental.zappers:user:test-first"), "true");
    account("test-second");
    assert.equal(zappersEnabled(), false);
    account("test-first");
    assert.equal(zappersEnabled(), true);
    setZappersEnabled(false);
    flush();
    assert.equal(zappersEnabled(), false);
    assert.equal(hiddenZapperChat("captain"), true);
    assert.equal(values.has("zuse.web.experimental.zappers:user:test-first"), false);
  } finally {
    openChat(null);
    setState(draft => { draft.account = null; draft.accountEpoch = -1; draft.zappers = []; });
    flush();
    if (original) Object.defineProperty(globalThis, "localStorage", original);
    else Reflect.deleteProperty(globalThis, "localStorage");
  }
});
