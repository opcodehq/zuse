import assert from "node:assert/strict";
import { beforeEach, describe, test } from "node:test";
import { applyListUpdate, isResetListFrame, ListDesync, state } from "./store";

function makeChats(count: number) {
  return Array.from({ length: count }, (_, i) => ({
    id: `chat-${i}`,
    deviceId: "device-local-1",
    title: `Implement byte reduction pass #${i}`,
    archived: false,
    cwd: `/Users/dev/repos/zuse/worktree-${i}`,
    branch: `nbr/feature-${i}`,
    config: { harness: "claude-code", model: "claude-opus-4-6", sandbox: "workspace-write" },
    lastMessagePreview: `Completed step ${i} across client and engine modules`,
    lastMessageAt: "2026-12-09T20:00:00Z",
    createdAt: "2026-12-09T18:00:00Z",
    spaceId: `space-${i % 5}`,
  }));
}

function makeSessions(count: number) {
  return Array.from({ length: count }, (_, i) => ({
    chatId: `chat-${i}`,
    deviceId: "device-local-1",
    status: i % 4 === 0 ? "working" : "idle",
    updatedAt: "2026-12-09T20:00:00Z",
    lastCompletedTurn: `turn-${i}`,
    lastCompletedTurnAt: "2026-12-09T19:59:00Z",
  }));
}

describe("applyListUpdate", () => {
  beforeEach(() => {
    applyListUpdate("chats", []);
    applyListUpdate("sessions", []);
    applyListUpdate("spaces", []);
    applyListUpdate("devices", []);
  });

  test("handles legacy array snapshots as resets", () => {
    const rows = makeChats(3);
    assert.equal(isResetListFrame(rows), true);
    applyListUpdate("chats", rows);
    assert.equal(Object.keys(state.chats).length, 3);
    assert.equal(state.chats["chat-1"]?.title, "Implement byte reduction pass #1");
  });

  test("applies keyed reset, upserts, and removals cleanly with large byte savings", () => {
    const chats = makeChats(60);
    const sessions = makeSessions(60);

    const resetChatsFrame = { reset: chats, count: chats.length };
    assert.equal(isResetListFrame(resetChatsFrame), true);
    applyListUpdate("chats", resetChatsFrame);
    applyListUpdate("sessions", { reset: sessions, count: sessions.length });

    const untouchedChat = state.chats["chat-10"];
    const updatedChat = { ...chats[5]!, title: "Updated chat 5" };
    const updatedSession = { ...sessions[5]!, status: "working" };

    const chatDelta = { upsert: [updatedChat], count: chats.length };
    const sessionDelta = { upsert: [updatedSession], count: sessions.length };
    assert.equal(isResetListFrame(chatDelta), false);

    applyListUpdate("chats", chatDelta);
    applyListUpdate("sessions", sessionDelta);

    assert.equal(state.chats["chat-5"]?.title, "Updated chat 5");
    assert.equal(state.chats["chat-10"], untouchedChat);
    assert.equal(state.sessions["chat-5"]?.status, "working");

    const remainingIds = chats.filter((c) => c.id !== "chat-2").map((c) => c.id);
    applyListUpdate("chats", { remove: ["chat-2"], order: remainingIds, count: 59 });
    assert.equal(state.chats["chat-2"], undefined);
    assert.equal(Object.keys(state.chats).length, 59);

    const fullBytes = Buffer.byteLength(JSON.stringify(chats) + JSON.stringify(sessions), "utf8");
    const deltaBytes = Buffer.byteLength(JSON.stringify(chatDelta) + JSON.stringify(sessionDelta), "utf8");
    const saved = 100 * (1 - deltaBytes / fullBytes);
    console.log(`MEASURED_PR11_WEB_LIST_DELTA full=${fullBytes} delta=${deltaBytes} saved=${saved.toFixed(1)}%`);
    assert.ok(deltaBytes < fullBytes * 0.1, `expected >90% savings, got ${saved.toFixed(1)}%`);
  });

  test("throws ListDesync without mutating store on invalid count, order, or missing key", () => {
    const chats = makeChats(3);
    applyListUpdate("chats", { reset: chats, count: 3 });

    assert.throws(() => applyListUpdate("chats", null), ListDesync);
    assert.throws(() => applyListUpdate("chats", { upsert: [chats[0]], count: 99 }), ListDesync);
    assert.throws(
      () => applyListUpdate("chats", { upsert: [{ title: "no id" }], count: 3 }),
      ListDesync,
    );
    assert.throws(
      () => applyListUpdate("chats", { remove: ["chat-1"], order: ["chat-0", "missing"], count: 2 }),
      ListDesync,
    );

    assert.equal(Object.keys(state.chats).length, 3);
    assert.equal(state.chats["chat-1"]?.title, "Implement byte reduction pass #1");
  });
});
