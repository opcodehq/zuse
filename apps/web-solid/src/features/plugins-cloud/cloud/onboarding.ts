// First-run setup for the hosted app. The flow belongs to the account, so it survives the workspace switch it causes;
// finishing is remembered per account, and an account set up elsewhere never sees it.
import { createEffect, createRoot, createSignal, createStore, snapshot } from "solid-js";
import { hostedBrowser } from "@/core/auth";
import { canInvite, canPay, createWorkspace, hasWorkspace, respondToInvitation, team, teamReady } from "@/features/team/state";
import { owner, ownerKey, signedIn } from "../account";
import * as rules from "./flow";
import { cancelCheckout, checkout, checkoutPhase, cloud } from "./state";

export type { StepId } from "./flow";
const account = () => owner()?.accountId ?? "";

export const facts = (): rules.Facts => ({
  signedIn: signedIn(),
  // A session that has not answered yet is neither: the step waits.
  hasWorkspace: teamReady() && hasWorkspace(),
  canInvite: canInvite(),
  canPay: canPay(),
  subscribed: cloud.billing.subscribed,
  repositories: cloud.repos.projects.length,
});

const [state, setState] = createStore({ account: "", started: false, elsewhere: false, flow: rules.newFlow() });
const [manualOpen, setManualOpen] = createSignal(false);
let postCheckoutTriggered = false;
export const flow = () => state.flow;
export const currentStep = () => state.flow.step;
export const manualOnboarding = manualOpen;

// A reload part-way continues where this tab was.
const progressKey = (id: string) => `zuse.web.onboarding.progress:${id}`;
const elsewhereKey = (id: string) => `zuse.web.onboarding.elsewhere:${id}`;
const setUpElsewhere = (id: string) => { try { return !!id && localStorage.getItem(elsewhereKey(id)) === "1"; } catch { return false; } };
function savedFlow(id: string): rules.Flow | null {
  try {
    const value = JSON.parse(sessionStorage.getItem(progressKey(id)) ?? "null") as rules.Flow | null;
    return value && rules.STEPS.includes(value.step) ? { ...rules.newFlow(), ...value } : null;
  } catch { return null; }
}
function save(id: string, value: rules.Flow) {
  try { if (id) sessionStorage.setItem(progressKey(id), JSON.stringify(value)); } catch { /* A reload starts at the first unfinished step. */ }
}
function apply(next: rules.Flow) {
  const id = account();
  setState(draft => { draft.flow = { ...next }; });
  save(id, next);
  if (next.finished) finishOnboarding();
}

/** Enough has answered to tell a new account from one that already has a workspace. */
const known = () => teamReady();
export const onboardingReady = () => !signedIn() || state.started;

createRoot(() => {
  createEffect(account, id => {
    if (id === state.account) return;
    const saved = id ? savedFlow(id) : null;
    const elsewhere = !saved && setUpElsewhere(id);
    setState(draft => { Object.assign(draft, { account: id, started: elsewhere || (!!saved && !saved.finished), elsewhere, flow: saved && !saved.finished ? saved : rules.newFlow() }); });
  });
  createEffect(() => (hostedBrowser() && account() === state.account && signedIn() && !state.started ? known() : false), ready => {
    if (!ready) return;
    const now = facts();
    // Existing users who already belong to a workspace skip first-run onboarding
    // and land directly in their workspace; only brand-new accounts go through it.
    setState(draft => { draft.started = true; draft.elsewhere = now.hasWorkspace; });
    // This browser need not wait to learn it again.
    if (now.hasWorkspace) try { localStorage.setItem(elsewhereKey(account()), "1"); } catch { /* The next visit asks again. */ }
  });
  // Steps the account already did are walked past as their answers arrive.
  // An account set up elsewhere is in no flow; keeping one would open it on the next reload.
  createEffect(() => [state.started && !state.elsewhere, snapshot(state.flow), facts()] as const, ([started, current, now]) => {
    if (!started || current.finished || !now.signedIn) return;
    const next = rules.sync(current, now);
    if (next !== current) apply(next);
  });
  // After buying a Cloud plan from Settings (outside onboarding), open Cloud setup automatically.
  createEffect(() => checkoutPhase().kind, (phase) => {
    if (phase !== "active") {
      postCheckoutTriggered = false;
      return;
    }
    if (postCheckoutTriggered || !signedIn() || onboardingOpen()) return;
    postCheckoutTriggered = true;
    openOnboarding("repositories");
  });
});

/** Open or re-run the guided Cloud onboarding flow (from Settings or right after buying a plan). */
export function openOnboarding(startStep: rules.StepId = "repositories") {
  if (!signedIn()) return;
  const fresh: rules.Flow = { ...rules.newFlow(), step: startStep, finished: false };
  const synced = rules.sync(fresh, facts());
  setState(draft => {
    draft.started = true;
    draft.elsewhere = false;
    draft.flow = synced.finished ? fresh : synced;
  });
  setManualOpen(true);
}

export function closeOnboarding() {
  setManualOpen(false);
}

export const next = () => apply(rules.advance(snapshot(state.flow), facts()));
export const skipStep = () => { if (state.flow.step === "plan") cancelCheckout(); apply(rules.skip(snapshot(state.flow), facts())); };
export const goBack = () => apply(rules.back(snapshot(state.flow), facts()));
export const canGoBack = () => rules.previous(state.flow, facts()) !== null;
export const leadsToBaseComputer = () => rules.includes(state.flow, "base-computer", facts());

/** Opens a workspace of this person's own; inviting comes next. */
export async function nameWorkspace(name: string) {
  apply({ ...snapshot(state.flow), joined: false, created: true });
  return createWorkspace(name);
}
/** Joins a workspace someone else already set up. */
export async function joinWorkspace(invitation: string) {
  const before = snapshot(state.flow);
  apply({ ...before, joined: true, created: false });
  if (await respondToInvitation(invitation, true)) return true;
  if (state.flow.step === "workspace") apply({ ...snapshot(state.flow), joined: before.joined, created: before.created });
  return false;
}
export function buyPlan(offerId: string) {
  apply({ ...snapshot(state.flow), checkout: true, noPlan: false });
  void checkout(offerId);
}
export function otherPlan() {
  cancelCheckout();
  apply({ ...snapshot(state.flow), checkout: false });
}
/** The plan is bought here and active, so the step shows it instead of the cards. */
export const planActive = () => cloud.billing.subscribed === true && (state.flow.checkout || checkoutPhase().kind === "active");

// Finishing ----------------------------------------------------------------------------------------------------------

const storageKey = (key: string) => `zuse.web.onboarding.v3:${key}`;
// Storage can be unavailable; this tab still remembers.
const [finishedHere, setFinishedHere] = createSignal<string[]>([]);

export const onboardingFinished = () => {
  const id = account();
  if (!id) return false;
  if (finishedHere().includes(id)) return true;
  // v2 remembered the account and its workspace.
  try { return localStorage.getItem(storageKey(id)) === "done" || localStorage.getItem(`zuse.web.onboarding.v2:${ownerKey(owner())}`) === "done"; } catch { return false; }
};

export function finishOnboarding() {
  setManualOpen(false);
  const id = account();
  if (!id) return;
  try { localStorage.setItem(storageKey(id), "done"); sessionStorage.removeItem(progressKey(id)); } catch { /* Kept for this tab below. */ }
  setFinishedHere(list => [...list, id]);
}

/** Someone who finished before still names a workspace when their account has none. */
const needsWorkspace = () => teamReady() && !hasWorkspace();
const running = () => signedIn() && (manualOpen() || (!state.elsewhere && (!onboardingFinished() || needsWorkspace())));
/** The first task is a dialog over the app; every step before it takes the whole window. */
export const firstTaskOpen = () => running() && state.started && state.flow.step === "first-task" && !state.flow.finished;
export const onboardingOpen = () => running() && !firstTaskOpen();
export { team };
