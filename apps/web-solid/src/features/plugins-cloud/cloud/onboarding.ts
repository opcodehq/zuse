// First-run setup for the hosted app. A step is complete only when account state says so; skipping moves on
// without completing it. Finishing (or skipping past the last step) is saved per account.
import { createSignal } from "solid-js";
import { owner, ownerKey, signedIn } from "../account";
import { agentConnected, agentState, cloud } from "./state";

export type StepId = "plan" | "github" | "repositories" | "agents" | "configure";
export const STEPS: { id: StepId; done: () => boolean }[] = [
  { id: "plan", done: () => cloud.billing.subscribed === true },
  { id: "github", done: () => !!cloud.repos.github?.installations.some(install => !install.suspended) },
  { id: "repositories", done: () => cloud.repos.projects.length > 0 },
  { id: "agents", done: () => agentConnected() },
  // Configured once the account has a machine image, or a setup chat is already working on one.
  { id: "configure", done: () => ["ready", "outdated", "building"].includes(cloud.image.value?.state ?? "") || cloud.workspaces.rows.some(row => row.machineSetup === true) },
];

/** Every source a step reads has answered at least once. */
export const setupLoaded = () =>
  cloud.billing.subscribed !== null
  && cloud.repos.loaded && !cloud.repos.listing && (cloud.repos.github !== null || !!cloud.repos.error)
  && agentState.loaded && !agentState.loading
  && (cloud.image.value !== null || !!cloud.image.error);

const storageKey = (key: string) => `zuse.web.onboarding.v2:${key}`;
// Storage can be unavailable; this tab still remembers.
const [finishedHere, setFinishedHere] = createSignal<string[]>([]);

export const onboardingFinished = () => {
  const key = ownerKey(owner());
  if (!key) return false;
  if (finishedHere().includes(key)) return true;
  try { return localStorage.getItem(storageKey(key)) === "done"; } catch { return false; }
};

export function finishOnboarding() {
  const key = ownerKey(owner());
  if (!key) return;
  try { localStorage.setItem(storageKey(key), "done"); } catch { /* Kept for this tab below. */ }
  setFinishedHere(keys => [...keys, key]);
}

/** Accounts that already finished setup elsewhere never see the flow. */
export const onboardingOpen = () => signedIn() && !onboardingFinished() && !(setupLoaded() && STEPS.every(step => step.done()));
