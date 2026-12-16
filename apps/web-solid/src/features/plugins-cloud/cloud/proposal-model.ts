// What a setup chat's draft changes and how its image build is going (crates/ui/src/machine_setup_cards.rs and
// crates/viewport/src/ui_block/machine_image.rs), without requests.
import type { MachineImage, MachineVersion } from "./machine-model";

export interface Proposal {
  proposalId: string;
  chatId: string;
  baseRevision: number;
  currentSetupScript: string;
  setupScript: string;
  currentRepositories: string[];
  repositories: string[];
  notes: string;
  /** "proposed" | "applied" | "discarded" | "superseded" */
  state: string;
  createdAt: number;
  decidedAt?: number | null;
  appliedRevision?: number | null;
}
export interface ProposalView { canApply?: boolean; proposal: Proposal; machine: MachineVersion }
export interface ProposalCard { view: ProposalView | null; busy: boolean; error: string | null }

/** The proposals named by a spec or a saved transcript, in order. */
export function specProposals(text: string): string[] {
  return [...new Set([...text.matchAll(/MachineImageProposal\(\s*\\*"(msp_[0-9a-f]{32})\\*"/g)].map(match => match[1]!))];
}

export type DiffLine = { kind: "same" | "added" | "removed"; text: string };
const lines = (text: string) => { const rows = text.split("\n"); if (rows.at(-1) === "") rows.pop(); return rows; };
/** Longest-common-subsequence line diff. Very long scripts read as all removed, all added instead of a slow table. */
export function lineDiff(before: string, after: string): DiffLine[] {
  const a = lines(before);
  const b = lines(after);
  if (a.length * b.length > 4_000_000) return [...a.map(text => ({ kind: "removed" as const, text })), ...b.map(text => ({ kind: "added" as const, text }))];
  const width = b.length + 1;
  const table = new Uint32Array((a.length + 1) * width);
  for (let i = a.length - 1; i >= 0; i--) for (let j = b.length - 1; j >= 0; j--) {
    table[i * width + j] = a[i] === b[j] ? table[(i + 1) * width + j + 1]! + 1 : Math.max(table[(i + 1) * width + j]!, table[i * width + j + 1]!);
  }
  const out: DiffLine[] = [];
  let i = 0, j = 0;
  while (i < a.length && j < b.length) {
    if (a[i] === b[j]) { out.push({ kind: "same", text: a[i]! }); i++; j++; }
    else if (table[(i + 1) * width + j]! >= table[i * width + j + 1]!) out.push({ kind: "removed", text: a[i++]! });
    else out.push({ kind: "added", text: b[j++]! });
  }
  while (i < a.length) out.push({ kind: "removed", text: a[i++]! });
  while (j < b.length) out.push({ kind: "added", text: b[j++]! });
  return out;
}
/** Changed lines with two lines of context; null marks a gap. */
export function hunks(diff: DiffLine[]): (DiffLine | null)[] {
  const out: (DiffLine | null)[] = [];
  let gap = false;
  diff.forEach((line, index) => {
    if (!diff.slice(Math.max(0, index - 2), index + 3).some(near => near.kind !== "same")) { gap = true; return; }
    if (gap && out.length) out.push(null);
    gap = false;
    out.push(line);
  });
  return out;
}

export function repositoryChanges(proposal: Proposal) {
  return {
    added: proposal.repositories.filter(name => !proposal.currentRepositories.includes(name)),
    removed: proposal.currentRepositories.filter(name => !proposal.repositories.includes(name)),
  };
}
/** "Script changed · +1/−0 repos" */
export function draftSummary(proposal: Proposal, savedScript: string): string {
  const { added, removed } = repositoryChanges(proposal);
  const parts = [
    ...(proposal.setupScript.trim() !== savedScript.trim() ? ["Script changed"] : []),
    ...(added.length || removed.length ? [`+${added.length}/−${removed.length} repos`] : []),
  ];
  return parts.join(" · ") || "No changes";
}
export function draftPending(view: ProposalView): boolean {
  const { added, removed } = repositoryChanges(view.proposal);
  return view.proposal.state === "proposed" && (view.proposal.setupScript.trim() !== view.machine.recipe.setupScript.trim() || added.length + removed.length > 0);
}

const newest = (ids: readonly string[], cards: Record<string, ProposalCard | undefined>, accept: (view: ProposalView) => boolean) =>
  ids.flatMap(id => { const card = cards[id]; return card?.view && accept(card.view) ? [{ id, card, view: card.view }] : []; })
    .reduce<{ id: string; card: ProposalCard; view: ProposalView } | null>((best, row) => (!best || row.view.proposal.createdAt >= best.view.proposal.createdAt ? row : best), null);
/** The draft to offer: only ever the newest one, and not while a newer one may still be loading. */
export function latestDraft(ids: readonly string[], cards: Record<string, ProposalCard | undefined>) {
  const row = newest(ids, cards, () => true);
  if (!row || row.view.canApply === false || ids.some(id => !cards[id] || (!cards[id]!.view && !cards[id]!.error))) return null;
  // While Rebuild is in flight, or after it failed, the bar stays to say so.
  return draftPending(row.view) || ((row.card.busy || !!row.card.error) && row.view.proposal.state === "proposed") ? row : null;
}
/** The newest build these drafts started. */
export function latestBuild(ids: readonly string[], cards: Record<string, ProposalCard | undefined>) {
  return newest(ids, cards, view => view.proposal.state === "applied" && !!view.machine.image);
}
export const buildLive = (view: ProposalView) => view.proposal.state === "applied" && ["queued", "building"].includes(view.machine.imageState);

const STEPS: [string, string][] = [
  ["queued", "Queued"], ["allocate", "Starting build machine"], ["setup", "Running setup script"], ["repositories", "Adding repositories"],
  ["sanitize", "Cleaning up"], ["capture", "Saving image"], ["verify", "Checking image"], ["publish", "Publishing image"],
];
const stepOf = (phase: string) => STEPS.findIndex(([name]) => name === ({ "retire-builder": "capture", "retire-verifier": "verify" }[phase] ?? phase));
const FAILED: Record<string, string> = {
  user_image_setup_failed: "setup", user_image_setup_timeout: "setup", user_image_setup_interrupted: "setup", user_image_setup_network: "setup",
  user_image_runtime_files_changed: "sanitize", user_image_runtime_started: "sanitize", user_image_processes_running: "sanitize", user_image_sanitize_failed: "sanitize",
  user_image_capture_failed: "capture", user_image_upload_failed: "capture", user_image_artifact_missing: "capture",
  user_image_verification_failed: "verify", user_image_fresh_boot_rejected: "verify", user_image_verifier_lost: "verify",
};
/** The step a failed build stopped at, when its error code names one. */
export function failedStep(code: string | null | undefined): string | null {
  const phase = FAILED[code ?? ""] ?? (code?.startsWith("user_image_repository_") ? "repositories" : null);
  return phase ? STEPS[stepOf(phase)]![1] : null;
}
export type StepMark = "done" | "current" | "failed" | "upcoming";
export interface BuildStep { label: string; mark: StepMark; elapsed: number | null }
/** `seen` is when this browser first saw each phase; steps it did not see have no time. */
export function buildSteps(image: MachineImage, repositories: number, seen: readonly (readonly [string, number])[], now: number): BuildStep[] {
  const steps = STEPS.map((_, index) => index).filter(index => STEPS[index]![0] !== "repositories" || repositories > 0);
  const current = image.state === "queued" ? 0 : image.state === "building" ? stepOf(image.phase ?? "") : -1;
  const label = image.state === "failed" ? failedStep(image.error) : null;
  const failed = label ? STEPS.findIndex(step => step[1] === label) : -1;
  const start = (index: number) => seen.find(([phase]) => stepOf(phase) === index)?.[1] ?? (STEPS[index]![0] === "allocate" ? image.startedAt ?? null : null);
  const end = (index: number) => {
    for (const later of steps) if (later > index) { const at = start(later); if (at !== null) return at; }
    return image.state === "ready" ? image.builtAt ?? null : null;
  };
  return steps.map(index => {
    const at = current >= 0 ? current : failed;
    const mark: StepMark = image.state === "ready" || (at >= 0 && index < at) ? "done" : at === index ? (current >= 0 ? "current" : "failed") : "upcoming";
    const from = start(index);
    const to = mark === "done" ? end(index) : mark === "upcoming" ? null : now;
    return { label: STEPS[index]![1], mark, elapsed: from !== null && to !== null && to >= from ? to - from : null };
  });
}
/** "45s", "3m 12s", "1h 4m". */
export function durationCopy(ms: number): string {
  const s = Math.floor(Math.max(0, ms) / 1000);
  return s < 60 ? `${s}s` : s < 3600 ? `${Math.floor(s / 60)}m ${s % 60}s` : `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m`;
}
export const logTail = (log: string, count: number) => log.trimEnd().split("\n").slice(-count).join("\n");
/** What "Ask agent to fix" sends. */
export function fixMessage(step: string | null, error: string, log: string | null | undefined): string {
  const tail = log ? logTail(log, 40) : "";
  return `${step ? `The machine image build failed at "${step}": ${error}` : `The machine image build failed: ${error}`}${tail ? `\n\nEnd of the build log:\n\`\`\`\n${tail}\n\`\`\`` : ""}\n\nPlease fix the setup script, test it with test_setup_script and update the draft. I'll press Rebuild.`;
}

const REFUSALS: [string, string][] = [
  ["machine_setup_repository_unavailable", "A repository isn't reachable through your GitHub connection. Grant access in Settings → Cloud chats, then press Rebuild again."],
  ["machine_setup_github_required", "Connect GitHub in Settings → Cloud chats to add repositories."],
  ["machine_setup_proposal_stale", "Your setup script changed in Settings since this draft. Ask the agent to update it."],
  ["machine_setup_proposal_superseded", "A newer draft replaced this one."],
  ["machine_revision_changed", "Your machine settings changed meanwhile. Ask the agent to update the draft."],
  ["cloud_billing", "Image builds use cloud compute. Check your plan to rebuild."],
  ["shared_credit_exhausted", "Image builds use cloud compute. Check your plan to rebuild."],
  ["forbidden", "A workspace owner, admin, or developer can apply this draft."],
];
export const refusalCopy = (error: string) => REFUSALS.find(([code]) => error.includes(code))?.[1] ?? "The image change didn't go through. Try again.";
export const readErrorCopy = (error: string) => (error.includes("not_found") ? "This proposal belongs to another account." : "This image change couldn't be loaded.");

/** A transcript row's headline: older drafts are the chat's history, so a replaced one still reads as an update. */
export function proposalStatus(view: ProposalView, phase: string): [string, string | null] {
  if (["proposed", "superseded"].includes(view.proposal.state)) return ["Draft updated", null];
  if (view.proposal.state === "discarded") return ["Draft discarded", null];
  return ["Applied", ({ queued: "Waiting to build", building: phase, ready: "Image ready", failed: "Build failed" } as Record<string, string>)[view.machine.imageState] ?? null];
}
