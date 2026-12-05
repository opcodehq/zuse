import { createEffect, createRoot } from "solid-js";
import { repositoryKey } from "@/core/repository";
import { state } from "@/core/store";
import { shelfFor, type Shelf } from "@/core/activity-model";
import { stateOf } from "@/core/attention-model";
import { owner, ownerKey, type Owner } from "@/features/plugins-cloud/account";
import { cloud, loadContext, loadWorkspaces } from "@/features/plugins-cloud/cloud/state";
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

export function cloudActivityEntries(at: number, showWorking = option("showWorking")): CloudActivityEntry[] {
  const who = owner();
  if (!who) return [];
  const pins = pinnedIds();
  const entries: CloudActivityEntry[] = cloud.workspaces.rows.flatMap(row => {
    if (!row.workspaceId || !row.initialSessionId || row.state === "deleted" || row.desiredState === "deleted"
      || ["archiving", "archived"].includes(row.state) || row.desiredState === "archived" || cloud.workspaces.pending[row.workspaceId] === "archive") return [];
    const id = `cloud:${row.workspaceId}`;
    const project = cloud.context.projects.find(project => project.projectId === row.projectId);
    const repository = String(project?.repositoryIdentity ?? "");
    const wanted = repositoryKey(repository);
    const space = Object.values(state.spaces).find(space => wanted && [space.repositoryId, space.remoteRepository].some(remote => repositoryKey(remote) === wanted));
    const projectKey = space ? space.repositoryId ? `repo:${space.repositoryId}` : space.remoteRepository ? `remote:${space.remoteRepository}` : `project:${space.id}` : `cloud-project:${row.projectId ?? row.workspaceId}`;
    const status = ["failed", "error", "blocked"].includes(row.state) ? "errored" as const : ["ready", "running", "paused", "pausing"].includes(row.state) ? "idle" as const : "working" as const;
    const attention = stateOf(policyFor({ kind: "cloudWorkspace", workspaceId: row.workspaceId }), at);
    const pin = pins.indexOf(id);
    const shelf = shelfFor(attention, pin >= 0, status === "working" && showWorking);
    const updated = row.updatedAt ?? row.createdAt ?? 0;
    const rank = shelf === "pinned" ? -pin : shelf === "snoozed" && attention.mode === "snoozed" ? -attention.until : updated;
    return [{ id, workspaceId: row.workspaceId, owner: { ...who }, title: row.title?.trim() || row.branch || "New cloud chat", project: project?.displayName ?? project?.name ?? "Cloud project", projectKey, localSpaceId: space?.id, repository, branch: row.branch, provider: row.agent ?? "", at: updated, until: attention.mode === "snoozed" ? attention.until : undefined, shelf, rank, status }];
  });
  for (const launch of cloud.launches) {
    if (launch.workspaceId && entries.some(row => row.workspaceId === launch.workspaceId)) continue;
    const project = cloud.context.projects.find(project => project.projectId === launch.projectId);
    const repository = String(project?.repositoryIdentity ?? "");
    const wanted = repositoryKey(repository);
    const space = Object.values(state.spaces).find(space => wanted && [space.repositoryId, space.remoteRepository].some(remote => repositoryKey(remote) === wanted));
    const projectKey = space ? space.repositoryId ? `repo:${space.repositoryId}` : space.remoteRepository ? `remote:${space.remoteRepository}` : `project:${space.id}` : `cloud-project:${launch.projectId ?? launch.key}`;
    const status = launch.state === "failed" || launch.state === "uncertain" ? "errored" as const : "working" as const;
    const at = launch.createdAt ?? 0;
    entries.push({ id: `cloud:launch:${launch.key}`, workspaceId: `launch:${launch.key}`, pendingLaunch: launch.key, owner: { ...who },
      title: launch.text.split(/\r?\n/)[0]?.trim() || "New cloud chat", project: launch.repository,
      projectKey, localSpaceId: space?.id, repository,
      branch: "", provider: "", at, shelf: status === "working" && showWorking ? "working" : "active", rank: at, status });
  }
  return entries;
}

// Load the signed-in account's cloud chats without requiring a visit to Settings.
createRoot(() => {
  createEffect(() => [ownerKey(owner()), state.epoch, state.connection.kind] as const, ([key, , connected]) => {
    if (key && connected === "connected") { void loadContext(); void loadWorkspaces(); }
  });
});
if (typeof window !== "undefined") setInterval(() => { if (owner() && state.connection.kind === "connected") void loadWorkspaces(); }, 15000);
