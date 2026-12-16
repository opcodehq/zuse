import { test } from "node:test";
import assert from "node:assert/strict";
import {
  accountHeader,
  canSubmitWorkspaceName,
  invitationRows,
  invitationsHeading,
  orderWorkspaces,
  triggerLabel,
  workspaceInitial,
  workspaceRows,
  workspacesNote,
  workspaceSubtitle,
} from "./model";

test("account header prefers display name and drops duplicate email", () => {
  assert.deepEqual(accountHeader({ name: "Ada Lovelace", email: "ada@acme.dev" }), {
    identity: "Ada Lovelace",
    email: "ada@acme.dev",
    initials: "AL",
  });
  assert.deepEqual(accountHeader({ name: "  ", email: "ada@acme.dev" }), {
    identity: "ada@acme.dev",
    email: null,
    initials: "AA",
  });
  assert.deepEqual(accountHeader({ name: "ada@acme.dev", email: "ada@acme.dev" }), {
    identity: "ada@acme.dev",
    email: null,
    initials: "AA",
  });
  assert.equal(accountHeader(null), null);
  assert.equal(accountHeader({}), null);
});

test("workspace subtitle follows desktop member count, legacy personal and role rules", () => {
  assert.equal(workspaceSubtitle({ id: "org-1", role: "owner", memberCount: 4 }), "4 members · Owner");
  assert.equal(workspaceSubtitle({ id: "org-1", role: "admin", memberCount: 1 }), "Just you · Admin");
  assert.equal(workspaceSubtitle({ id: "org-1", role: "member", memberCount: 0 }), "Just you · Member");
  assert.equal(workspaceSubtitle({ id: "personal", legacy: true, role: "owner" }), "Personal · Owner");
  assert.equal(workspaceSubtitle({ id: "org-1", role: "developer" }), "Developer");
  assert.equal(workspaceSubtitle({ id: "org-1", role: null }), "Member");
});

test("workspace row order puts legacy personal first, preserves team order, and deduplicates", () => {
  const ordered = orderWorkspaces([
    { id: "org-2", name: "Beta" },
    { id: "", name: "Blank" },
    { id: "personal", legacy: true, role: "owner", name: null },
    { id: "org-1", name: "Alpha" },
    { id: "org-2", name: "Beta duplicate" },
  ]);
  assert.deepEqual(
    ordered.map(row => row.id),
    ["personal", "org-2", "org-1"],
  );
});

test("workspaceRows formats names, initials, subtitles and active state", () => {
  const rows = workspaceRows(
    [
      { id: "personal", legacy: true, role: "owner", name: null },
      { id: "org-acme", name: "Acme Robotics", role: "owner", memberCount: 5 },
      { id: "org-side", name: "Weekend Projects", role: "member" },
    ],
    "org-acme",
    row => row.name || (row.legacy ? "Ada Lovelace" : "Workspace"),
  );
  assert.deepEqual(rows, [
    { id: "personal", name: "Ada Lovelace", initials: "AL", subtitle: "Personal · Owner", active: false, legacy: true },
    { id: "org-acme", name: "Acme Robotics", initials: "AR", subtitle: "5 members · Owner", active: true, legacy: false },
    { id: "org-side", name: "Weekend Projects", initials: "WP", subtitle: "Member", active: false, legacy: false },
  ]);
});

test("invitation rows default missing names and compute compact menu detail", () => {
  const now = Date.parse("2026-12-16T00:00:00Z");
  const rows = invitationRows(
    [
      { id: "inv-1", workspaceName: "Northwind Labs", inviterName: "Grace Hopper", role: "admin", expiresAt: "2026-12-19T00:00:00Z" },
      { id: "", workspaceName: "Ignored" },
      { id: "inv-1", workspaceName: "Duplicate" },
      { id: "inv-2", workspaceName: null, inviterName: null, role: null, expiresAt: "2026-12-15T00:00:00Z" },
    ],
    now,
  );
  assert.deepEqual(rows, [
    {
      id: "inv-1",
      workspace: "Northwind Labs",
      initials: "NL",
      inviter: "Grace Hopper",
      role: "Admin",
      detail: "From Grace Hopper",
      expires: "Expires in 3 days",
    },
    {
      id: "inv-2",
      workspace: "Workspace",
      initials: "WO",
      inviter: "a workspace admin",
      role: "Member",
      detail: "From a workspace admin",
      expires: null,
    },
  ]);
});

test("trigger label, invitation heading, empty notes and create validation", () => {
  assert.equal(triggerLabel("Acme Robotics", 0), "Acme Robotics · Switch workspace");
  assert.equal(triggerLabel("Acme Robotics", 1), "Acme Robotics · 1 invitation waiting");
  assert.equal(triggerLabel("Acme Robotics", 3), "Acme Robotics · 3 invitations waiting");
  assert.equal(triggerLabel("Acme Robotics", 2, true), "Acme Robotics · Switching workspace…");
  assert.equal(triggerLabel("  ", 0), "Workspace · Switch workspace");

  assert.equal(invitationsHeading(1), "Invitation");
  assert.equal(invitationsHeading(2), "2 invitations");

  assert.equal(workspacesNote({ signedIn: false, loaded: false, count: 0 }), "Sign in to create or join a workspace.");
  assert.equal(workspacesNote({ signedIn: true, loaded: false, count: 0 }), "Loading workspaces…");
  assert.equal(workspacesNote({ signedIn: true, loaded: true, count: 0 }), "No workspaces yet. Create one to get started.");
  assert.equal(workspacesNote({ signedIn: true, loaded: true, count: 1 }), null);

  assert.equal(workspaceInitial("Acme Robotics"), "AR");
  assert.equal(workspaceInitial(""), "WO");

  assert.equal(canSubmitWorkspaceName("Acme", false), true);
  assert.equal(canSubmitWorkspaceName("   ", false), false);
  assert.equal(canSubmitWorkspaceName("Acme", true), false);
  assert.equal(canSubmitWorkspaceName("a".repeat(65), false), false);
});
