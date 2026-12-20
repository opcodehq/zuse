// Pure rules, copy and per-workspace persistence for the sidebar's "Get started" checklist
// (ported from crates/ui/src/shell/setup_checklist.rs).

export type SetupTaskId =
  | "baseComputer"
  | "project"
  | "chat"
  | "intern"
  | "invite"
  | "plugin";

export interface SetupTaskMeta {
  readonly id: SetupTaskId;
  readonly label: string;
  readonly detail: string;
}

export const SETUP_TASKS: readonly SetupTaskMeta[] = [
  {
    id: "baseComputer",
    label: "Set up base computer",
    detail:
      "The agent reads your repositories and installs what they need (toolchains, package managers, dependencies), so every cloud chat starts ready.",
  },
  {
    id: "project",
    label: "Add a project",
    detail: "Connect a GitHub repository for your agents to work in.",
  },
  {
    id: "chat",
    label: "Start your first chat",
    detail: "Ask an agent to fix a bug, explain some code or build something.",
  },
  {
    id: "intern",
    label: "Create an Intern",
    detail: "An agent that keeps working on its own and remembers what it learns.",
  },
  {
    id: "invite",
    label: "Invite a teammate",
    detail: "Share repositories, agents and billing with your team.",
  },
  {
    id: "plugin",
    label: "Connect a plugin",
    detail: "Connect your agents to the services your projects use.",
  },
];

/** What the checklist reads. Null hides a task that doesn't apply here (no Cloud plan, members who can't edit or invite, Interns off). */
export interface ChecklistSignals {
  hasProject: boolean;
  hasChat: boolean;
  baseComputer: boolean | null;
  intern: boolean | null;
  invite: boolean | null;
  plugin: boolean | null;
}

export interface ChecklistItem extends SetupTaskMeta {
  done: boolean;
}

export function deriveTasks(signals: ChecklistSignals): ChecklistItem[] {
  const statuses: Record<SetupTaskId, boolean | null> = {
    baseComputer: signals.baseComputer,
    project: signals.hasProject,
    chat: signals.hasChat,
    intern: signals.intern,
    invite: signals.invite,
    plugin: signals.plugin,
  };
  const items: ChecklistItem[] = [];
  for (const meta of SETUP_TASKS) {
    const done = statuses[meta.id];
    if (done !== null) items.push({ ...meta, done });
  }
  return items;
}

/** A workspace without a recorded choice starts the checklist when it is new and empty, or once it has finished onboarding. */
export function enrolls(hasProject: boolean, onboarded: boolean): boolean {
  return !hasProject || onboarded;
}

/** Recorded per-workspace choice: "enrolled" while setting up, "dismissed" once hidden, null before decided. */
export type WorkspaceChoice = "enrolled" | "dismissed" | null;

export function visible(
  choice: WorkspaceChoice,
  enrollsNow: boolean,
  items: readonly ChecklistItem[],
): boolean {
  const active = choice === null ? enrollsNow : choice === "enrolled";
  return active && items.some(item => !item.done);
}

export interface ChecklistProgress {
  done: number;
  total: number;
  percent: number;
  /** Floored to 4 so the ring always shows a visible sliver even at 0 done. */
  ringPercent: number;
  countLabel: string;
  progressLabel: string;
  remaining: ChecklistItem[];
  nextId: SetupTaskId | null;
}

export function summarize(items: readonly ChecklistItem[]): ChecklistProgress {
  const total = items.length;
  const done = items.filter(item => item.done).length;
  const remaining = items.filter(item => !item.done);
  const percent = total > 0 ? Math.min(100, Math.floor((done * 100) / total)) : 0;
  return {
    done,
    total,
    percent,
    ringPercent: Math.max(percent, 4),
    countLabel: `${done}/${total}`,
    progressLabel: `${done} of ${total} done`,
    remaining,
    nextId: remaining[0]?.id ?? null,
  };
}

// Signal helpers ---------------------------------------------------------------------------------

export interface MachineSnapshot {
  canEdit?: boolean;
  imageState?: string | null;
  recipe?: { setupScript?: string | null } | null;
}

/**
 * Whether the base computer has been set up: a setup script was saved (by the setup chat or by hand)
 * and its build didn't fail. Null without a Cloud plan, before machine settings load, or when this
 * person can't edit them.
 */
export function baseComputerConfigured(
  machine: MachineSnapshot | null | undefined,
  subscribed: boolean | null,
): boolean | null {
  if (subscribed !== true || !machine) return null;
  if (machine.canEdit === false) return null;
  const script = machine.recipe?.setupScript;
  if (typeof script !== "string") return null;
  return script.trim().length > 0 && machine.imageState !== "failed";
}

/** A saved script counts as set up only until its build fails, so building images keep polling. */
export function baseComputerBuilding(machine: MachineSnapshot | null | undefined): boolean {
  return machine?.imageState === "queued" || machine?.imageState === "building";
}

export interface WorkspaceRowLike {
  state: string;
  desiredState: string;
}

/** Archived or deleted rows leave the sidebar and don't count as an open chat (cloud_sidebar.rs archived_row). */
export function isArchivedWorkspaceRow(row: WorkspaceRowLike): boolean {
  return (
    row.state === "deleted" ||
    row.state === "archived" ||
    row.state === "archiving" ||
    row.desiredState === "deleted" ||
    row.desiredState === "archived"
  );
}

export function hasActiveCloudChat(rows: readonly WorkspaceRowLike[]): boolean {
  return rows.some(row => !isArchivedWorkspaceRow(row));
}

export function inviteSignal(canInvite: boolean | null, hasInvitedAnyone: boolean): boolean | null {
  return canInvite === true ? hasInvitedAnyone : null;
}

export function internSignal(internsEnabled: boolean, hasIntern: boolean): boolean | null {
  return internsEnabled ? hasIntern : null;
}

export interface PluginSnapshotLike {
  connections: readonly unknown[];
}

export function hasInstalledPlugin(snapshot: PluginSnapshotLike | null | undefined): boolean {
  return (snapshot?.connections.length ?? 0) > 0;
}

// Base setup chat target -------------------------------------------------------------------------

export interface SetupProjectLike {
  projectId: string;
  repositoryIdentity: string;
  createdAt?: number;
}

export interface BaseSetupTarget {
  projectId: string;
  /** Repository slugs without the leading "github.com/", newest first. */
  names: string[];
}

/** The setup chat starts on the newest connected repository and asks the agent to inspect every one. */
export function baseSetupTarget(projects: readonly SetupProjectLike[]): BaseSetupTarget | null {
  const valid = projects.filter(project => project.projectId.length > 0);
  if (valid.length === 0) return null;
  const sorted = [...valid].sort((a, b) => (b.createdAt ?? 0) - (a.createdAt ?? 0));
  return {
    projectId: sorted[0]!.projectId,
    names: sorted.map(project => project.repositoryIdentity.replace(/^github\.com\//, "")),
  };
}

// Per-workspace storage --------------------------------------------------------------------------

export interface ChecklistOwner {
  accountId: string;
  organizationId: string | null;
}

export function workspaceKey(who: ChecklistOwner | null | undefined): string | null {
  if (!who?.accountId) return null;
  return `${who.accountId}:${who.organizationId ?? "personal"}`;
}

export interface StoredChecklistState {
  workspaces: Record<string, "enrolled" | "dismissed">;
  collapsed: string[];
}

export const emptyStoredState = (): StoredChecklistState => ({ workspaces: {}, collapsed: [] });

export function parseStoredState(raw: string | null): StoredChecklistState {
  if (!raw) return emptyStoredState();
  try {
    const parsed = JSON.parse(raw) as Partial<StoredChecklistState> | null;
    const workspaces: Record<string, "enrolled" | "dismissed"> = {};
    if (parsed?.workspaces && typeof parsed.workspaces === "object") {
      for (const [key, value] of Object.entries(parsed.workspaces)) {
        if (value === "enrolled" || value === "dismissed") workspaces[key] = value;
      }
    }
    const collapsed = Array.isArray(parsed?.collapsed)
      ? [...new Set(parsed.collapsed.filter((entry): entry is string => typeof entry === "string"))]
      : [];
    return { workspaces, collapsed };
  } catch {
    return emptyStoredState();
  }
}

export function serializeStoredState(state: StoredChecklistState): string {
  return JSON.stringify(state);
}

export function choiceFor(state: StoredChecklistState, key: string): WorkspaceChoice {
  return state.workspaces[key] ?? null;
}

export function isCollapsedFor(state: StoredChecklistState, key: string): boolean {
  return state.collapsed.includes(key);
}

export function withChoice(
  state: StoredChecklistState,
  key: string,
  choice: "enrolled" | "dismissed",
): StoredChecklistState {
  if (state.workspaces[key] === choice) return state;
  return { ...state, workspaces: { ...state.workspaces, [key]: choice } };
}

export function withToggledCollapse(state: StoredChecklistState, key: string): StoredChecklistState {
  const collapsed = state.collapsed.includes(key)
    ? state.collapsed.filter(entry => entry !== key)
    : [...state.collapsed, key];
  return { ...state, collapsed };
}
