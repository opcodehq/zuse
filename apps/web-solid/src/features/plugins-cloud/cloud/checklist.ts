// First-run checklist. Every step reads account state from the server; visiting a step never completes it.
import { createSignal } from "solid-js";
import { owner, ownerKey, signedIn } from "../account";
import { cloud } from "./state";

export type Section = "chats" | "projects" | "usage";
export interface Step {
  id: "account" | "repository" | "plan" | "environment" | "task";
  title: string;
  section: Section;
  done: () => boolean;
}

const environmentReady = () => ["ready", "outdated"].includes(cloud.image.value?.state ?? "");

export const steps: Step[] = [
  { id: "account", title: "Sign in", section: "chats", done: signedIn },
  { id: "repository", title: "Connect a repository", section: "projects", done: () => cloud.repos.projects.length > 0 || cloud.context.projects.length > 0 },
  { id: "plan", title: "Choose a cloud plan", section: "usage", done: () => cloud.billing.subscribed === true },
  { id: "environment", title: "Prepare the environment", section: "projects", done: environmentReady },
  { id: "task", title: "Start your first task", section: "chats", done: () => cloud.workspaces.rows.length > 0 || cloud.launches.some(item => item.state === "accepted") },
];

export const completed = () => steps.filter(step => step.done()).length;
export const remaining = () => steps.filter(step => !step.done());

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
