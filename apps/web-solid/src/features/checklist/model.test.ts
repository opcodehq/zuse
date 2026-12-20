import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  baseComputerBuilding,
  baseComputerConfigured,
  baseSetupTarget,
  choiceFor,
  deriveTasks,
  emptyStoredState,
  enrolls,
  hasActiveCloudChat,
  hasInstalledPlugin,
  inviteSignal,
  isCollapsedFor,
  parseStoredState,
  serializeStoredState,
  SETUP_TASKS,
  summarize,
  visible,
  withChoice,
  withToggledCollapse,
  workspaceKey,
  internSignal,
  type ChecklistSignals,
} from "./model";

const emptySignals = (overrides: Partial<ChecklistSignals> = {}): ChecklistSignals => ({
  hasProject: false,
  hasChat: false,
  baseComputer: null,
  intern: null,
  invite: null,
  plugin: null,
  ...overrides,
});

describe("checklist tasks and copy", () => {
  it("matches desktop copy and order", () => {
    assert.deepEqual(
      SETUP_TASKS.map(task => [task.id, task.label]),
      [
        ["baseComputer", "Set up base computer"],
        ["project", "Add a project"],
        ["chat", "Start your first chat"],
        ["intern", "Create an Intern"],
        ["invite", "Invite a teammate"],
        ["plugin", "Connect a plugin"],
      ],
    );
    assert.equal(
      SETUP_TASKS[0]!.detail,
      "The agent reads your repositories and installs what they need (toolchains, package managers, dependencies), so every cloud chat starts ready.",
    );
  });

  it("leaves out tasks that do not apply", () => {
    assert.deepEqual(
      deriveTasks(emptySignals()).map(item => item.id),
      ["project", "chat"],
    );

    const everything = emptySignals({
      baseComputer: false,
      intern: false,
      invite: true,
      plugin: false,
    });
    const derived = deriveTasks(everything);
    assert.deepEqual(
      derived.map(item => item.id),
      ["baseComputer", "project", "chat", "intern", "invite", "plugin"],
    );
    assert.equal(derived.filter(item => item.done).length, 1);

    const summary = summarize(derived);
    assert.equal(summary.done, 1);
    assert.equal(summary.total, 6);
    assert.equal(summary.countLabel, "1/6");
    assert.equal(summary.progressLabel, "1 of 6 done");
    assert.equal(summary.nextId, "baseComputer");
    assert.equal(summary.remaining.length, 5);
  });

  it("floors the progress ring sliver at 4% when nothing is done", () => {
    const summary = summarize(deriveTasks(emptySignals({ plugin: false })));
    assert.equal(summary.percent, 0);
    assert.equal(summary.ringPercent, 4);
    assert.equal(summary.countLabel, "0/3");
    assert.equal(summary.progressLabel, "0 of 3 done");
    assert.equal(summary.nextId, "project");
  });
});

describe("enrollment and visibility", () => {
  it("enrolls new empty workspaces or onboarded workspaces, and stays quiet for established ones", () => {
    const open = deriveTasks(emptySignals({ hasProject: true }));
    assert.equal(visible(null, enrolls(false, false), open), true);
    assert.equal(visible(null, enrolls(true, true), open), true);
    assert.equal(visible(null, enrolls(true, false), open), false);
    // Enrollment survives adding a project; hiding wins.
    assert.equal(visible("enrolled", false, open), true);
    assert.equal(visible("dismissed", true, open), false);
    // Everything done: disappears.
    const finished = deriveTasks(emptySignals({ hasProject: true, hasChat: true }));
    assert.equal(visible("enrolled", true, finished), false);
  });
});

describe("per-workspace dismissal and folding", () => {
  it("round-trips choices and fold state independently per workspace", () => {
    const personal = workspaceKey({ accountId: "alice", organizationId: null })!;
    const team = workspaceKey({ accountId: "alice", organizationId: "org_acme" })!;
    assert.equal(personal, "alice:personal");
    assert.equal(team, "alice:org_acme");
    assert.equal(workspaceKey(null), null);

    let state = emptyStoredState();
    state = withChoice(state, personal, "dismissed");
    state = withChoice(state, team, "enrolled");
    state = withToggledCollapse(state, team);

    const loaded = parseStoredState(serializeStoredState(state));
    const open = deriveTasks(emptySignals());
    assert.equal(visible(choiceFor(loaded, personal), true, open), false);
    assert.equal(visible(choiceFor(loaded, team), false, open), true);
    assert.equal(isCollapsedFor(loaded, team), true);
    assert.equal(isCollapsedFor(loaded, personal), false);

    const expanded = withToggledCollapse(loaded, team);
    assert.equal(isCollapsedFor(expanded, team), false);
  });

  it("ignores invalid JSON or unknown values in storage", () => {
    assert.deepEqual(parseStoredState("{not-json"), emptyStoredState());
    assert.deepEqual(
      parseStoredState(JSON.stringify({ workspaces: { a: "bogus", b: "dismissed" }, collapsed: ["b", 42, "b"] })),
      { workspaces: { b: "dismissed" }, collapsed: ["b"] },
    );
  });
});

describe("signal rules", () => {
  it("evaluates base computer configuration and build state", () => {
    const machine = (setupScript: string, imageState: string, canEdit = true) => ({
      recipe: { setupScript },
      imageState,
      canEdit,
    });

    assert.equal(baseComputerConfigured(machine("", "ready"), true), false);
    assert.equal(baseComputerConfigured(machine("  \n", "none"), true), false);
    assert.equal(baseComputerConfigured(machine("apt-get install -y jq", "building"), true), true);
    assert.equal(baseComputerConfigured(machine("apt-get install -y jq", "queued"), true), true);
    assert.equal(baseComputerConfigured(machine("apt-get install -y jq", "ready"), true), true);
    assert.equal(baseComputerConfigured(machine("apt-get install -y jq", "failed"), true), false);

    assert.equal(baseComputerBuilding(machine("apt-get install -y jq", "building")), true);
    assert.equal(baseComputerBuilding(machine("apt-get install -y jq", "queued")), true);
    assert.equal(baseComputerBuilding(machine("apt-get install -y jq", "ready")), false);

    // Members who can't edit, unsubscribed accounts, and unloaded machines hide the task.
    assert.equal(baseComputerConfigured(machine("", "none", false), true), null);
    assert.equal(baseComputerConfigured(machine("", "none", true), false), null);
    assert.equal(baseComputerConfigured(machine("", "none", true), null), null);
    assert.equal(baseComputerConfigured(null, true), null);
  });

  it("counts only non-archived, non-deleted workspaces as active chats", () => {
    assert.equal(hasActiveCloudChat([]), false);
    assert.equal(hasActiveCloudChat([{ state: "archived", desiredState: "archived" }]), false);
    assert.equal(hasActiveCloudChat([{ state: "running", desiredState: "archived" }]), false);
    assert.equal(hasActiveCloudChat([{ state: "running", desiredState: "deleted" }]), false);
    assert.equal(hasActiveCloudChat([{ state: "archiving", desiredState: "running" }]), false);
    assert.equal(hasActiveCloudChat([{ state: "deleted", desiredState: "deleted" }]), false);
    assert.equal(hasActiveCloudChat([{ state: "running", desiredState: "running" }]), true);
    assert.equal(hasActiveCloudChat([{ state: "paused", desiredState: "paused" }]), true);
  });

  it("gates invite, intern and plugin signals", () => {
    assert.equal(inviteSignal(null, false), null);
    assert.equal(inviteSignal(false, true), null);
    assert.equal(inviteSignal(true, false), false);
    assert.equal(inviteSignal(true, true), true);

    assert.equal(internSignal(false, true), null);
    assert.equal(internSignal(true, false), false);
    assert.equal(internSignal(true, true), true);

    assert.equal(hasInstalledPlugin(null), false);
    assert.equal(hasInstalledPlugin({ connections: [] }), false);
    assert.equal(hasInstalledPlugin({ connections: [{ id: "c1" }] }), true);
  });

  it("starts the base setup chat on the newest repository", () => {
    assert.equal(baseSetupTarget([]), null);
    assert.equal(baseSetupTarget([{ projectId: "", repositoryIdentity: "github.com/acme/empty", createdAt: 5 }]), null);

    const target = baseSetupTarget([
      { projectId: "old", repositoryIdentity: "github.com/acme/api", createdAt: 1 },
      { projectId: "new", repositoryIdentity: "github.com/acme/web", createdAt: 2 },
    ]);
    assert.deepEqual(target, {
      projectId: "new",
      names: ["acme/web", "acme/api"],
    });
  });
});
