// Cloud Interns: what a computer's row says, how its Intern is launched, and how the list settles
// (crates/engine/src/rpc/interns.rs, crates/ui/src/state/cloud_interns).
import { isCreditModel, type Offer } from "@/features/composer/cloudLaunch";
import type { Intern, InternAction, InternConfig, InternFile, InternModel } from "@/core/intern-types";

export interface ComputerWorkspace { workspaceId: string; state: string; desiredState: string; chatId?: string | null }
export interface ComputerRow { internId: string; workspace: ComputerWorkspace; launch?: LaunchCommand | null }
export interface LaunchCommand { commandId: string; internId: string; expectedRevision: number | null; action: InternAction }
export interface CloudThread { workspaceId: string; sessionId: string }
export interface InternSnapshot { intern: Intern; files?: InternFile[]; threads?: Record<string, CloudThread> }
export interface CloudIntern { intern: Intern; workspaceId: string; status: ComputerStatus; /** Nothing is published yet: only its launch is known. */ placeholder: boolean; threads: Record<string, CloudThread> }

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

/** The Intern its launch will create, shown until its computer publishes the real one. */
export function launchPlaceholder(launch: LaunchCommand | null | undefined): Intern | null {
  const action = launch?.action as { type?: string; config?: InternConfig } | undefined;
  if (!launch?.internId || action?.type !== "create" || !action.config) return null;
  return { id: launch.internId, revision: 0, activityRevision: 0, config: action.config, status: "active", coordinatorChatId: "", previousCoordinatorChats: [], workers: [], decisions: [], issues: [] };
}

// Legacy, remove after one release: servers and engines from before Zappers were renamed Interns
// only read and send the old names (`purpose: "zapper"`, `zapper: {zapperId}`, `zapperComputers`,
// `zappers`, `{zapper}` snapshots). Every newer one reads both, so requests go out under the old
// names and replies are read under either.
type Wire = Record<string, unknown>;
const idOf = (row: Wire) => (row.internId ?? row.zapperId) as string | undefined;

/** A launch command from any server, with current names. */
export function launchFromWire(launch: unknown): LaunchCommand | null {
  if (!launch || typeof launch !== "object") return null;
  const rest: Wire = { ...(launch as Wire) };
  delete rest.zapperId;
  return { ...rest, internId: idOf(launch as Wire) } as unknown as LaunchCommand;
}
/** A computer row from any server, with current names. */
export function computerFromWire(row: unknown): ComputerRow | null {
  if (!row || typeof row !== "object") return null;
  const rest: Wire = { ...(row as Wire) };
  const launch = rest.launch;
  delete rest.zapperId;
  delete rest.launch;
  return { ...rest, internId: idOf(row as Wire), ...(launch === undefined ? {} : { launch: launchFromWire(launch) }) } as unknown as ComputerRow;
}
/** The computer list of a `CloudInternComputers` reply from any engine. */
export const computersFromWire = (reply: unknown): ComputerRow[] => {
  const row = (reply ?? {}) as Wire;
  const listed = row.internComputers ?? row.zapperComputers;
  return Array.isArray(listed) ? listed.map(computerFromWire).filter((item): item is ComputerRow => !!item) : [];
};
/** The snapshots of a `CloudInterns` reply from any engine; null when it has none. */
export const snapshotsFromWire = (reply: unknown): InternSnapshot[] | null => {
  const row = (reply ?? {}) as Wire;
  const listed = row.interns ?? row.zappers;
  if (!Array.isArray(listed)) return null;
  return listed.map(item => {
    if (!item || typeof item !== "object") return item as InternSnapshot;
    const { zapper, ...rest } = item as Wire;
    return (rest.intern === undefined && zapper !== undefined ? { ...rest, intern: zapper } : rest) as unknown as InternSnapshot;
  });
};

const newer = (next: Intern, old: Intern) => next.revision > old.revision || (next.revision === old.revision && next.activityRevision >= old.activityRevision);

/**
 * The Interns to list. `snapshots` holds one reply per computer, or null when it couldn't be read; an unreadable
 * computer keeps what was shown, and an older reply never replaces a newer one.
 */
export function mergeInterns(shown: readonly CloudIntern[], computers: readonly ComputerRow[], snapshots: Record<string, InternSnapshot[] | null | undefined>): CloudIntern[] {
  return computers.flatMap(row => {
    const workspaceId = row.workspace?.workspaceId;
    const status = row.workspace && computerStatus(row.workspace);
    if (!row.internId || !workspaceId || !status) return [];
    const old = shown.find(item => item.intern.id === row.internId && item.workspaceId === workspaceId);
    const read = snapshots[workspaceId]?.find(item => item.intern?.id === row.internId);
    if (read && (!old || old.placeholder || newer(read.intern, old.intern))) return [{ intern: read.intern, workspaceId, status, placeholder: false, threads: read.threads ?? {} }];
    if (old) return [{ ...old, status }];
    const intern = launchPlaceholder(row.launch);
    return intern ? [{ intern, workspaceId, status, placeholder: true, threads: {} }] : [];
  });
}

/** Decisions and issues waiting for the person. */
export const needsCount = (intern: Pick<Intern, "decisions" | "issues">) =>
  intern.decisions.filter(d => d.answer === null).length + intern.issues.filter(i => i.details.status === "needsYou").length;
export const needsLabel = (count: number) => (count === 1 ? "1 thing waiting for you" : `${count} things waiting for you`);

/** What its picture shows from outside its computer, where no session status is streamed. */
export const cloudMood = (row: Pick<CloudIntern, "intern" | "status" | "placeholder">) =>
  row.status === "failed" ? "blocked" : row.intern.status !== "active" || row.status !== "running" || row.placeholder ? "resting" : needsCount(row.intern) ? "needsYou" : "awake";

/** The line under an Intern's name: its status, its computer, then how much of its work is done. */
export function overviewStatus(intern: Pick<Intern, "status" | "issues">, working: number, status: string, computer: ComputerStatus | null | undefined): { text: string; dot: boolean; danger: boolean } {
  const tracked = intern.issues.filter(i => i.details.status !== "canceled");
  const done = tracked.filter(i => i.details.status === "done").length;
  const busy = intern.status === "active" && working > 0;
  // An idle active Intern says nothing: that is how it usually is.
  const own = busy ? `${working} ${working === 1 ? "thread" : "threads"} working` : intern.status === "active" ? null : status;
  const head = [own, computer ? computerLabel(computer) : null].filter(Boolean);
  return { text: [...head, tracked.length ? `${done} of ${tracked.length} done` : null].filter(Boolean).join(" · "), dot: head.length > 0, danger: computer === "failed" };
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
/** The server refuses a launch whose Intern names any other model than the computer's. */
export const coordinatorFor = (agent: string, model: string): InternModel => ({ harness: launchHarness(agent, model), model });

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
    ? "Choose a credit model to run this Intern on Cloud."
    : "Connect Claude or Codex for this workspace, or pick a credit model, to run this Intern on Cloud.";
}

/** Only what differs from the engine's defaults is written, as the engine itself writes it. */
export function launchConfig(draft: InternConfig, model: LaunchModel): InternConfig {
  const { weeklyReview, autoMemory, collaborators, ...rest } = draft;
  return {
    ...rest, name: draft.name.trim(), coordinatorModel: coordinatorFor(model.agent, model.model),
    ...(weeklyReview ? { weeklyReview } : {}), ...(autoMemory === false ? { autoMemory } : {}), ...(collaborators?.length ? { collaborators } : {}),
  };
}

export interface LaunchProject { projectId: string; providerId: string; defaultBranch?: string }
/** An Intern's computer, with the command that creates its Intern sealed in. Retrying the same id never starts two. */
export function createBody(internId: string, draft: InternConfig, project: LaunchProject, provider: string | null, model: LaunchModel): Record<string, unknown> {
  // The pre-rename command id, key, purpose and fields: older servers and engines read only these.
  const command = { commandId: `zapper-launch-${internId}`, zapperId: internId, expectedRevision: null, action: { type: "create", config: launchConfig(draft, model) } };
  return {
    projectId: project.projectId,
    providerId: provider ?? project.providerId,
    baseRef: project.defaultBranch ?? "main",
    agent: model.agent,
    model: model.model,
    ...(model.connectionId ? { agentConnectionId: model.connectionId } : {}),
    runtimeMode: "approval-required",
    initialMessageDelivery: "server-admitted-v2",
    idempotencyKey: `zapper:${internId}`,
    firstMessage: null,
    purpose: "zapper",
    zapper: command,
  };
}
