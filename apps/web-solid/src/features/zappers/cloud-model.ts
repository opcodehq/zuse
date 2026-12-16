// Cloud Zappers: what a computer's row says, how its Zapper is launched, and how the list settles
// (crates/engine/src/rpc/zappers.rs, crates/ui/src/state/cloud_zappers).
import { isCreditModel, type Offer } from "@/features/composer/cloudLaunch";
import type { Zapper, ZapperAction, ZapperConfig, ZapperFile, ZapperModel } from "@/core/zapper-types";

export interface ComputerWorkspace { workspaceId: string; state: string; desiredState: string; chatId?: string | null }
export interface ComputerRow { zapperId: string; workspace: ComputerWorkspace; launch?: LaunchCommand | null }
export interface LaunchCommand { commandId: string; zapperId: string; expectedRevision: number | null; action: ZapperAction }
export interface CloudThread { workspaceId: string; sessionId: string }
export interface ZapperSnapshot { zapper: Zapper; files?: ZapperFile[]; threads?: Record<string, CloudThread> }
export interface CloudZapper { zapper: Zapper; workspaceId: string; status: ComputerStatus; /** Nothing is published yet: only its launch is known. */ placeholder: boolean; threads: Record<string, CloudThread> }

export type ComputerStatus = "starting" | "running" | "asleep" | "failed";
const LABELS: Record<ComputerStatus, string> = { starting: "Computer starting", running: "Computer running", asleep: "Computer asleep", failed: "Computer failed to start" };
export const computerLabel = (status: ComputerStatus) => LABELS[status];

/** Null when the computer is gone or going. */
export function computerStatus(row: Pick<ComputerWorkspace, "state" | "desiredState">): ComputerStatus | null {
  if (["deleted", "archived"].includes(row.desiredState) || ["deleting", "deleted", "archiving", "archived"].includes(row.state)) return null;
  if (["failed", "error"].includes(row.state)) return "failed";
  if (["paused", "pausing"].includes(row.state)) return "asleep";
  if (["ready", "running", "active"].includes(row.state)) return "running";
  return "starting";
}

/** The Zapper its launch will create, shown until its computer publishes the real one. */
export function launchPlaceholder(launch: LaunchCommand | null | undefined): Zapper | null {
  const action = launch?.action as { type?: string; config?: ZapperConfig } | undefined;
  if (!launch?.zapperId || action?.type !== "create" || !action.config) return null;
  return { id: launch.zapperId, revision: 0, activityRevision: 0, config: action.config, status: "active", coordinatorChatId: "", previousCoordinatorChats: [], workers: [], decisions: [], issues: [] };
}

const newer = (next: Zapper, old: Zapper) => next.revision > old.revision || (next.revision === old.revision && next.activityRevision >= old.activityRevision);

/**
 * The Zappers to list. `snapshots` holds one reply per computer, or null when it couldn't be read; an unreadable
 * computer keeps what was shown, and an older reply never replaces a newer one.
 */
export function mergeZappers(shown: readonly CloudZapper[], computers: readonly ComputerRow[], snapshots: Record<string, ZapperSnapshot[] | null | undefined>): CloudZapper[] {
  return computers.flatMap(row => {
    const workspaceId = row.workspace?.workspaceId;
    const status = row.workspace && computerStatus(row.workspace);
    if (!row.zapperId || !workspaceId || !status) return [];
    const old = shown.find(item => item.zapper.id === row.zapperId && item.workspaceId === workspaceId);
    const read = snapshots[workspaceId]?.find(item => item.zapper?.id === row.zapperId);
    if (read && (!old || old.placeholder || newer(read.zapper, old.zapper))) return [{ zapper: read.zapper, workspaceId, status, placeholder: false, threads: read.threads ?? {} }];
    if (old) return [{ ...old, status }];
    const zapper = launchPlaceholder(row.launch);
    return zapper ? [{ zapper, workspaceId, status, placeholder: true, threads: {} }] : [];
  });
}

/** Decisions and issues waiting for the person. */
export const needsCount = (zapper: Pick<Zapper, "decisions" | "issues">) =>
  zapper.decisions.filter(d => d.answer === null).length + zapper.issues.filter(i => i.details.status === "needsYou").length;
export const needsLabel = (count: number) => (count === 1 ? "1 thing waiting for you" : `${count} things waiting for you`);

/** What its picture shows from outside its computer, where no session status is streamed. */
export const cloudMood = (row: Pick<CloudZapper, "zapper" | "status" | "placeholder">) =>
  row.status === "failed" ? "blocked" : row.zapper.status !== "active" || row.status !== "running" || row.placeholder ? "resting" : needsCount(row.zapper) ? "needsYou" : "awake";

/** The line under a Zapper's name: its status, its computer, then how much of its work is done. */
export function overviewStatus(zapper: Pick<Zapper, "status" | "issues">, working: number, status: string, computer: ComputerStatus | null | undefined): { text: string; danger: boolean } {
  const tracked = zapper.issues.filter(i => i.details.status !== "canceled");
  const done = tracked.filter(i => i.details.status === "done").length;
  const busy = zapper.status === "active" && working > 0;
  const own = busy ? `${working} ${working === 1 ? "thread" : "threads"} working` : status;
  // An idle active Zapper says nothing its computer doesn't.
  const head = computer ? (busy || zapper.status !== "active" ? `${own} · ${computerLabel(computer)}` : computerLabel(computer)) : own;
  return { text: tracked.length ? `${head} · ${done} of ${tracked.length} done` : head, danger: computer === "failed" };
}

// ── Launch ───────────────────────────────────────────────────────────────

/** One pickable model: the agent that runs it and the connection that pays (null for credits). */
export interface LaunchModel { key: string; agent: string; agentName: string; harness: string; model: string; label: string; connectionId: string | null; preferred: boolean }

const nativeAgent = (model: string) => (model.startsWith("chatgpt/") ? "codex" : model.startsWith("supergrok/") ? "grok" : null);
export const harnessId = (agent: string) => (agent === "claude" ? "claude-code" : agent);

/** What executes `model` for `agent`: Zuse's own harness for credit and subscription models, else the agent. */
export function launchHarness(agent: string, model: string): string {
  const harness = harnessId(agent);
  return (harness === "zuse" && isCreditModel(model)) || nativeAgent(model) === harness ? "zuse" : harness;
}
/** The server refuses a launch whose Zapper names any other model than the computer's. */
export const coordinatorFor = (agent: string, model: string): ZapperModel => ({ harness: launchHarness(agent, model), model });

export function launchModels(offers: readonly Offer[]): LaunchModel[] {
  const rows = offers.flatMap(offer => {
    // An agent nobody connected can't pay, whichever way the server says so.
    if (offer.payer.kind === "connectRequired" || (offer.payer.kind === "connection" && !offer.payer.connectionId)) return [];
    const connectionId = offer.payer.kind === "connection" ? offer.payer.connectionId : null;
    return offer.models.map(model => ({
      key: `${offer.id}\u0000${model.id}`, agent: offer.agent, agentName: offer.name, harness: launchHarness(offer.agent, model.id), model: model.id,
      label: model.label || model.id, connectionId, preferred: offer.defaultModel === model.id && connectionId !== null,
    }));
  });
  return rows.filter((row, index) => rows.findIndex(other => other.key === row.key) === index);
}
/** Credits are only ever spent on a model the person picked, so they are never the default. */
export const defaultModel = (rows: readonly LaunchModel[]) => rows.find(r => r.preferred) ?? rows.find(r => r.connectionId !== null) ?? null;

export function launchRefusal(offers: readonly Offer[], picked: LaunchModel | null): string | null {
  if (picked) return null;
  return launchModels(offers).length
    ? "Choose a credit model to run this Zapper on Cloud."
    : "Connect Claude or Codex for this workspace, or pick a credit model, to run this Zapper on Cloud.";
}

/** Only what differs from the engine's defaults is written, as the engine itself writes it. */
export function launchConfig(draft: ZapperConfig, model: LaunchModel): ZapperConfig {
  const { weeklyReview, autoMemory, collaborators, ...rest } = draft;
  return {
    ...rest, name: draft.name.trim(), coordinatorModel: coordinatorFor(model.agent, model.model),
    ...(weeklyReview ? { weeklyReview } : {}), ...(autoMemory === false ? { autoMemory } : {}), ...(collaborators?.length ? { collaborators } : {}),
  };
}

export interface LaunchProject { projectId: string; providerId: string; defaultBranch?: string }
/** A Zapper's computer, with the command that creates its Zapper sealed in. Retrying the same id never starts two. */
export function createBody(zapperId: string, draft: ZapperConfig, project: LaunchProject, provider: string | null, model: LaunchModel): Record<string, unknown> {
  const command: LaunchCommand = { commandId: `zapper-launch-${zapperId}`, zapperId, expectedRevision: null, action: { type: "create", config: launchConfig(draft, model) } };
  return {
    projectId: project.projectId,
    providerId: provider ?? project.providerId,
    baseRef: project.defaultBranch ?? "main",
    agent: model.agent,
    model: model.model,
    ...(model.connectionId ? { agentConnectionId: model.connectionId } : {}),
    runtimeMode: "approval-required",
    initialMessageDelivery: "server-admitted-v2",
    idempotencyKey: `zapper:${zapperId}`,
    firstMessage: null,
    purpose: "zapper",
    zapper: command,
  };
}
