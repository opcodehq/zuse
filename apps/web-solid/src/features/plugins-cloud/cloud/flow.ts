// The order of onboarding and its skip rules, apart from any view (crates/viewport/src/onboarding/flow.rs).
// This is the browser's path through it: there is no local computer, so no local agents, folders or account-free mode.

export const STEPS = ["sign-in", "workspace", "invite", "repositories", "agents", "anywhere", "plan", "base-computer", "first-task"] as const;
export type StepId = (typeof STEPS)[number];

/** What the account already has. Null means not known yet. */
export interface Facts {
  signedIn: boolean;
  hasWorkspace: boolean;
  canInvite: boolean | null;
  /** Whether this person may choose the workspace's plan. */
  canPay: boolean | null;
  subscribed: boolean | null;
  repositories: number;
}
export interface Flow {
  step: StepId;
  /** Joined someone else's workspace, which is already set up: only their own logins are left. */
  joined: boolean;
  /** Named a new workspace here, so inviting comes next. */
  created: boolean;
  /** A checkout was opened here: the plan arriving shows as active instead of being walked past. */
  checkout: boolean;
  /** "Not now" on the plan. */
  noPlan: boolean;
  finished: boolean;
}
export const newFlow = (): Flow => ({ step: "sign-in", joined: false, created: false, checkout: false, noPlan: false, finished: false });

const buildsBaseComputer = (flow: Flow, facts: Facts) => !flow.joined && !flow.noPlan && facts.canPay !== false && facts.subscribed === true && facts.repositories > 0;

export function includes(flow: Flow, step: StepId, facts: Facts): boolean {
  switch (step) {
    case "sign-in": case "workspace": case "agents": return true;
    case "invite": return !flow.joined && flow.created;
    case "repositories": case "anywhere": return !flow.joined;
    // Owners pay once for the workspace; members never do. An active plan is walked past unless it was bought here.
    case "plan": {
      const offered = flow.joined ? facts.canPay === true && facts.subscribed === false : facts.canPay !== false;
      return offered && (facts.subscribed !== true || flow.checkout);
    }
    case "base-computer": return buildsBaseComputer(flow, facts);
    case "first-task": return !flow.joined && !buildsBaseComputer(flow, facts);
  }
}
export const steps = (flow: Flow, facts: Facts) => STEPS.filter(step => includes(flow, step, facts));

/** A step the account has already done, which the flow walks past. */
export function satisfied(flow: Flow, step: StepId, facts: Facts): boolean {
  switch (step) {
    case "sign-in": return facts.signedIn;
    case "workspace": return facts.hasWorkspace;
    case "invite": return facts.canInvite === false;
    case "plan": return !includes(flow, "plan", facts);
    default: return false;
  }
}
/** Naming the workspace is the one required step. */
export const skippable = (step: StepId) => step !== "workspace" && step !== "sign-in";

export function advance(flow: Flow, facts: Facts): Flow {
  const at = STEPS.indexOf(flow.step);
  const next = steps(flow, facts).find(step => STEPS.indexOf(step) > at);
  return next ? { ...flow, step: next } : { ...flow, finished: true };
}
/** Walks past every step that is already done. */
export function sync(flow: Flow, facts: Facts): Flow {
  let next = flow;
  while (!next.finished && satisfied(next, next.step, facts)) next = advance(next, facts);
  return next;
}
export function previous(flow: Flow, facts: Facts): StepId | null {
  const at = STEPS.indexOf(flow.step);
  return steps(flow, facts).filter(step => STEPS.indexOf(step) < at && !satisfied(flow, step, facts)).at(-1) ?? null;
}
export const back = (flow: Flow, facts: Facts): Flow => ({ ...flow, step: previous(flow, facts) ?? flow.step });
export function skip(flow: Flow, facts: Facts): Flow {
  if (!skippable(flow.step)) return flow;
  return advance(flow.step === "plan" ? { ...flow, noPlan: true } : flow, facts);
}

/** What the workspace name starts as: the person's name, else the part of their email before the @. */
export const workspaceSuggestion = (user: { name?: string | null; email?: string | null } | null) =>
  user?.name?.trim() || user?.email?.split("@")[0] || "";

export interface StarterTask { group: string; icon: string; title: string; detail: string; tag: string; prompt: string }
export const STARTER_TASKS: StarterTask[] = [
  { group: "Get to know it", icon: "folder-tree", title: "Explain this codebase", detail: "Maps the main parts, how they fit together and where to start reading.", tag: "Write-up", prompt: "Give me a tour of this repository: the main parts, how they fit together, and where to start reading." },
  { group: "Get to know it", icon: "dashboard-speed", title: "Look over CI", detail: "Finds the slow or flaky steps in your pipeline and explains each fix.", tag: "Write-up", prompt: "Review this repository's CI configuration. Find the slowest and flakiest steps and explain how to fix each one." },
  { group: "Ship a fix", icon: "action-debug", title: "Find and fix a bug", detail: "Tracks down a real bug, fixes it and adds a test that proves it.", tag: "Pull request", prompt: "Look for a real bug in this repository. Explain what goes wrong, then fix it and add a test that covers it." },
  { group: "Ship a fix", icon: "document", title: "Bring the README up to date", detail: "Checks setup and usage against the code and fixes what's stale.", tag: "Pull request", prompt: "Read the README and the code, then update the README so its setup and usage steps are accurate." },
  { group: "Ship a fix", icon: "action-test", title: "Add missing tests", detail: "Covers an important part that has few tests today, using your setup.", tag: "Pull request", prompt: "Find an important part of this repository with little test coverage and add focused tests for it." },
  { group: "Ship a fix", icon: "trash-bin-minimalistic", title: "Clear out unused code", detail: "Removes code and dependencies nothing uses, then runs your checks.", tag: "Pull request", prompt: "Find code and dependencies in this repository that nothing uses. Remove them, then run the checks to confirm nothing broke." },
];
