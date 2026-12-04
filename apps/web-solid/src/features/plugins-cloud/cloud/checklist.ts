// First-run checklist. Every step reads account state from the server; visiting a step never completes it.
import { createSignal } from "solid-js";
import { owner, ownerKey, signedIn } from "../account";
import { cloud } from "./state";

export interface Step {
  id: "account" | "repository" | "plan" | "environment" | "task";
  title: string;
  done: () => boolean;
}

const environmentReady = () => ["ready", "outdated"].includes(cloud.image.value?.state ?? "");

export const steps: Step[] = [
  { id: "account", title: "Sign in", done: signedIn },
  { id: "repository", title: "Connect a repository", done: () => cloud.repos.projects.length > 0 || cloud.context.projects.length > 0 },
  { id: "plan", title: "Choose a cloud plan", done: () => cloud.billing.subscribed === true },
  { id: "environment", title: "Prepare the environment", done: environmentReady },
  { id: "task", title: "Start your first task", done: () => cloud.workspaces.rows.length > 0 || cloud.launches.some(item => item.state === "accepted") },
];

// Cloud tasks start from a personal account, so organization owners have no task step.
export const activeSteps = () => steps.filter(step => step.id !== "task" || !owner()?.organizationId);
export const completed = () => activeSteps().filter(step => step.done()).length;
export const remaining = () => activeSteps().filter(step => !step.done());

const storageKey = (key: string) => `zuse.web.setup.dismissed.v1:${key}`;
// Storage can be unavailable; this tab still remembers.
const [dismissedHere, setDismissedHere] = createSignal<string[]>([]);

export const checklistDismissed = () => {
  const key = ownerKey(owner());
  if (!key) return false;
  if (dismissedHere().includes(key)) return true;
  try { return localStorage.getItem(storageKey(key)) === "true"; } catch { return false; }
};

export function dismissChecklist() {
  const key = ownerKey(owner());
  if (!key) return;
  try { localStorage.setItem(storageKey(key), "true"); } catch { /* Kept for this tab below. */ }
  setDismissedHere(keys => [...keys, key]);
}

/** Shown until every step is done or the account dismisses it. */
export const checklistVisible = () => signedIn() && !checklistDismissed() && remaining().length > 0;
