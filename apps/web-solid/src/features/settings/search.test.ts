import { test } from "node:test";
import assert from "node:assert/strict";
import type { SectionId } from "./Settings";
import { searchSettings } from "./search";

const LOCAL_SECTIONS = new Map<SectionId, string>([
  ["general", "General"],
  ["providers", "Providers"],
  ["defaults", "Default models"],
  ["plugins", "Plugins"],
  ["devices", "Remote access"],
  ["cloud", "Cloud workspaces"],
  ["appearance", "Appearance"],
  ["notifications", "Notifications"],
  ["pull-requests", "Pull requests"],
  ["shortcuts", "Keyboard shortcuts"],
  ["experimental", "Experimental"],
  ["archived", "Archived chats"],
]);

const HOSTED_SECTIONS = new Map<SectionId, string>([
  ["general", "General"],
  ["appearance", "Appearance"],
  ["notifications", "Notifications"],
  ["shortcuts", "Keyboard shortcuts"],
  ["workspace", "Workspace"],
  ["billing", "Billing"],
  ["plugins", "Plugins"],
  ["slack", "Slack"],
  ["cloud", "Cloud chats"],
  ["machine", "Base computer"],
  ["subscriptions", "AI subscriptions"],
  ["environments", "Environments"],
  ["defaults", "Default models"],
  ["devices", "Your computers"],
  ["archived", "Archived chats"],
  ["experimental", "Experimental"],
]);

test("returns empty for blank queries", () => {
  assert.deepEqual(searchSettings("", LOCAL_SECTIONS), []);
  assert.deepEqual(searchSettings("   ", LOCAL_SECTIONS), []);
});

test("ranks exact title matches first", () => {
  const groups = searchSettings("default model", LOCAL_SECTIONS);
  assert.ok(groups.length > 0);
  assert.equal(groups[0]!.section, "defaults");
  assert.equal(groups[0]!.hits[0]!.entry.title, "Default model");
});

test("matches multi-word queries and synonyms", () => {
  const groups = searchSettings("git worktree", LOCAL_SECTIONS);
  assert.equal(groups[0]!.section, "general");
  assert.equal(groups[0]!.hits[0]!.entry.title, "Worktree location");

  const motion = searchSettings("accessibility animations", LOCAL_SECTIONS);
  assert.equal(motion[0]!.section, "appearance");
  assert.equal(motion[0]!.hits[0]!.entry.title, "Reduce motion");
});

test("only returns sections visible in the current mode", () => {
  const localBilling = searchSettings("billing", LOCAL_SECTIONS);
  assert.equal(localBilling.some((g) => g.section === "billing"), false);

  const hostedBilling = searchSettings("billing", HOSTED_SECTIONS);
  assert.equal(hostedBilling[0]!.section, "billing");
});

test("automatic review is found by what it does, only where a computer runs it", () => {
  assert.equal(searchSettings("code review", LOCAL_SECTIONS)[0]!.section, "pull-requests");
  assert.deepEqual(searchSettings("code review", HOSTED_SECTIONS), []);
});

test("groups multiple hits under the same section once", () => {
  const groups = searchSettings("sound", LOCAL_SECTIONS);
  const ids = groups.map((g) => g.section);
  assert.equal(new Set(ids).size, ids.length);
});
