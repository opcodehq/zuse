import { createEffect, createRoot } from "solid-js";
import { projectKey as spaceProjectKey, repositoryKey } from "@/core/repository";
import { state } from "@/core/store";
import { shelfFor, type Shelf } from "@/core/activity-model";
import { stateOf } from "@/core/attention-model";
import { owner, ownerKey, type Owner } from "@/features/plugins-cloud/account";
import { followChanges } from "@/features/plugins-cloud/changes";
import { cloud, loadContext, loadWorkspaces, withArchived } from "@/features/plugins-cloud/cloud/state";
import { query } from "./overlay";
import { pinnedIds } from "./pins";
import { policyFor } from "./attention";
import { option } from "./prefs";

export interface CloudActivityEntry {
  id: string;
  workspaceId: string;
  pendingLaunch?: string;
  owner: Owner;
  title: string;
  project: string;
  projectKey: string;
  localSpaceId?: string;
  repository: string;
  branch: string;
  provider: string;
  at: number;
  until?: number;
  shelf: Shelf;
  rank: number;
  status: "idle" | "working" | "errored";
}

function cloudProject(projectId: string | undefined, fallbackId: string) {
  const project = cloud.context.projects.find(project => project.projectId === projectId);
  const repository = String(project?.repositoryIdentity ?? "");
  const wanted = repositoryKey(repository);
  const matches = Object.values(state.spaces).filter(space => wanted && [space.repositoryId, space.remoteRepository].some(remote => repositoryKey(remote) === wanted));
  // A subfolder project carries the same remote; the repository's root is the cloud project.
  const space = matches.find(space => spaceProjectKey(space) === `repo:${wanted}`) ?? matches[0];
  const projectKey = space ? spaceProjectKey(space) : `cloud-project:${projectId ?? fallbackId}`;
  return { projectKey, localSpaceId: space?.id, repository, project: project?.displayName ?? project?.name ?? "Cloud project" };
}

export function cloudActivityEntries(at: number, showWorking = option("showWorking")): CloudActivityEntry[] {
  const who = owner();
  if (!who) return [];
  const pins = pinnedIds();
  const entries: CloudActivityEntry[] = cloud.workspaces.rows.flatMap(row => {
    if (!row.workspaceId || !row.initialSessionId || row.state === "deleted" || row.desiredState === "deleted"
      || ["archiving", "archived"].includes(row.state) || row.desiredState === "archived" || cloud.workspaces.pending[row.workspaceId] === "archive") return [];
    const id = `cloud:${row.workspaceId}`;
    const project = cloudProject(row.projectId, row.workspaceId);
    const status = ["failed", "error", "blocked"].includes(row.state) ? "errored" as const : ["ready", "running", "paused", "pausing"].includes(row.state) ? "idle" as const : "working" as const;
    const attention = stateOf(policyFor({ kind: "cloudWorkspace", workspaceId: row.workspaceId }), at);
    const pin = pins.indexOf(id);
    const shelf = shelfFor(attention, pin >= 0, status === "working" && showWorking);
    const updated = row.updatedAt ?? row.createdAt ?? 0;
    const rank = shelf === "pinned" ? -pin : shelf === "snoozed" && attention.mode === "snoozed" ? -attention.until : updated;
    return [{ id, workspaceId: row.workspaceId, owner: { ...who }, title: row.title?.trim() || row.branch || "New cloud chat", ...project, branch: row.branch, provider: row.agent ?? "", at: updated, until: attention.mode === "snoozed" ? attention.until : undefined, shelf, rank, status }];
  });
  for (const launch of cloud.launches) {
    if (launch.workspaceId && entries.some(row => row.workspaceId === launch.workspaceId)) continue;
    const project = cloudProject(launch.projectId, launch.key);
    const status = launch.state === "failed" || launch.state === "uncertain" ? "errored" as const : "working" as const;
    const at = launch.createdAt ?? 0;
    entries.push({ id: `cloud:launch:${launch.key}`, workspaceId: `launch:${launch.key}`, pendingLaunch: launch.key, owner: { ...who },
      title: launch.text.split(/\r?\n/)[0]?.trim() || "New cloud chat",
      ...project, project: launch.repository,
      branch: "", provider: "", at, shelf: status === "working" && showWorking ? "working" : "active", rank: at, status });
  }
  return entries;
}

// Load the signed-in account's cloud chats without requiring a visit to Settings.
createRoot(() => {
  createEffect(() => [ownerKey(owner()), state.epoch, state.connection.kind] as const, ([key, , connected]) => {
    if (key && connected === "connected") { void loadContext(); void loadWorkspaces(); }
  });
  // Search finds archived chats too.
  createEffect(() => !!query().trim() && !!ownerKey(owner()), searching => (searching ? withArchived() : undefined));
});
if (typeof window !== "undefined") followChanges(["workspace"], () => { if (owner() && state.connection.kind === "connected") void loadWorkspaces(true); }, 15_000);
