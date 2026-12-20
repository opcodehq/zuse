import { describe, test } from "node:test";
import assert from "node:assert/strict";
import {
  clusterGroupedMembers,
  collapsedGroupIndicator,
  normalizeThreadGroupName,
  projectThreadGroupChange,
  threadGroupCollapsed,
  toggleThreadGroupCollapse,
  type ThreadGroup,
} from "./thread-groups";

describe("thread-groups", () => {
  test("normalizes names and strips control characters", () => {
    assert.equal(normalizeThreadGroupName("  \t\n "), null);
    assert.equal(normalizeThreadGroupName("  Auth\nRefactor\t "), "Auth Refactor");
    assert.equal(normalizeThreadGroupName("x".repeat(120))?.length, 80);
  });

  test("projects create, assign, update, and dissolve", () => {
    let groups: ThreadGroup[] = [];
    groups = projectThreadGroupChange({ action: "create", id: "g1", name: "Launch", icon: "star", color: "blue", sessionIds: ["c1", "c2"] }, groups);
    assert.equal(groups.length, 1);
    assert.deepEqual(groups[0]!.sessionIds, ["c1", "c2"]);

    groups = projectThreadGroupChange({ action: "assign", sessionId: "c3", groupId: "g1", before: "c2" }, groups);
    assert.deepEqual(groups[0]!.sessionIds, ["c1", "c3", "c2"]);

    groups = projectThreadGroupChange({ action: "update", id: "g1", name: "v2", icon: "folder", color: "purple" }, groups);
    assert.equal(groups[0]!.name, "v2");
    assert.equal(groups[0]!.color, "purple");

    groups = projectThreadGroupChange({ action: "dissolve", id: "g1" }, groups);
    assert.deepEqual(groups, []);
  });

  test("collapse defaults per shelf and isolates parked shelves", () => {
    let toggled: string[] = [];
    assert.equal(threadGroupCollapsed("active", "g1", toggled), false);
    assert.equal(threadGroupCollapsed("pinned", "g1", toggled), false);
    assert.equal(threadGroupCollapsed("snoozed", "g1", toggled), true);
    assert.equal(threadGroupCollapsed("settled", "g1", toggled), true);

    toggled = toggleThreadGroupCollapse(toggled, "active", "g1");
    assert.equal(threadGroupCollapsed("active", "g1", toggled), true);
    assert.equal(threadGroupCollapsed("pinned", "g1", toggled), true);
    assert.equal(threadGroupCollapsed("settled", "g1", toggled), true);

    toggled = toggleThreadGroupCollapse(toggled, "settled", "g1");
    assert.equal(threadGroupCollapsed("settled", "g1", toggled), false);
    assert.equal(threadGroupCollapsed("active", "g1", toggled), true);
  });

  test("clusters groups before ungrouped in Active and preserves member order", () => {
    const groupOf = new Map([
      ["b", { groupId: "g1", order: 0 }],
      ["d", { groupId: "g1", order: 1 }],
    ]);
    const items = [{ id: "a" }, { id: "d" }, { id: "c" }, { id: "b" }];
    assert.deepEqual(clusterGroupedMembers(items, groupOf, true).map(x => x.id), ["b", "d", "a", "c"]);
    assert.deepEqual(clusterGroupedMembers(items, groupOf, false).map(x => x.id), ["a", "b", "d", "c"]);
  });

  test("picks most urgent non-idle indicator for collapsed header", () => {
    assert.equal(collapsedGroupIndicator(["idle", "idle"]), null);
    assert.equal(collapsedGroupIndicator(["completed", "working"]), "working");
    assert.equal(collapsedGroupIndicator(["working", "awaitingInput"]), "awaitingInput");
  });
});
