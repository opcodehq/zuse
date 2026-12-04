import { test } from "node:test";
import assert from "node:assert/strict";
import type { Chat } from "@/core/protocol";
import type { Zapper } from "@/core/zapper-types";
import type { AttentionView } from "@/core/attention-model";
import { selectActivityCandidates } from "./activity-candidates";

test("Activity retains quiet regular roots and orphaned coordinators; excludes every claimed Zapper role, including adopted and bound ids", () => {
  const chat = (id: string, extra: Partial<Chat> = {}) => ({ id, deviceId: "home", archived: false, ...extra }) as Chat;
  const chats = [
    chat("regular"), chat("snoozed"), chat("settled"),
    chat("current"), chat("previous"), chat("adopted-worker"),
    chat("bound-captain"), chat("bound-worker"),
    chat("zapper-unknown-1"), chat("zot-unknown-1"), chat("zapper-worker-old"),
    chat("tab", { threadId: "regular" }), chat("child", { parentChatId: "regular" }),
    chat("voice-orchestrator-call"), chat("archived", { archived: true }),
    chat("overlay-archived"), chat("missing-space", { spaceId: "missing" }),
    chat("project", { spaceId: "existing" }),
  ];
  const view: AttentionView = {
    chats: Object.fromEntries(chats.map(c => [c.id, c])),
    zappers: [{
      id: "z", config: { homeDeviceId: "home" }, coordinatorChatId: "current",
      previousCoordinatorChats: ["previous"], workers: [{ chatId: "adopted-worker" }], issues: [],
    } as unknown as Zapper],
    bindings: [
      { chatId: "bound-captain", homeDeviceId: "offline", zapperId: "remote", role: "captain" },
      { chatId: "bound-worker", homeDeviceId: "offline", zapperId: "remote", role: "worker" },
    ],
    entries: [
      { target: { kind: "thread", threadId: "snoozed" }, policy: { mode: "snoozed", changeId: "s", until: "2099-01-01T00:00:00Z" } },
      { target: { kind: "thread", threadId: "settled" }, policy: { mode: "settled", changeId: "q" } },
    ],
  };
  assert.deepEqual(
    selectActivityCandidates(chats, view, id => id === "existing", c => c.archived || c.id === "overlay-archived").map(c => c.id),
    // Coordinator-shaped ids no Zapper or binding claims are orphans Standard lists in their project.
    ["regular", "snoozed", "settled", "zapper-unknown-1", "zot-unknown-1", "project"],
  );
});
