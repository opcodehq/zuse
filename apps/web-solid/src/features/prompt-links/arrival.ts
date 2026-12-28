// A prompt link opened in this tab: `#new?prompt=…`, read by the same module that reads the app's `zuse://` links.
// The person sees the whole prompt first; it becomes the new-chat draft once the app is ready. Nothing here sends.
import { hostedBrowser } from "@/core/auth";
import { repositoryKey, projectKey } from "@/core/repository";
import { state } from "@/core/store";
import { openChat } from "@/core/view";
import { catalog, harnessList, modelList, offeredHarnesses, resolve, setCatalog, targetDeviceId } from "@/features/composer/catalog";
import { newCloudChat } from "@/features/composer/cloud";
import { cloudTarget } from "@/features/composer/cloudCatalog";
import { resolveModel } from "@/features/composer/cloudLaunch";
import { attachmentsFor, draftFor, focusComposer, setDraft } from "@/features/composer/drafts";
import { cloudAvailable } from "@/features/connection/cloud-availability";
import { loadLink, type PromptLink, type PromptLinkError, type PromptLinkResult } from "@/features/connection/link/wasm";
import { inComputerFrame } from "@/features/connection/multi/model";
import { harnessName } from "@/features/extras/util";
import { signedIn } from "@/features/plugins-cloud/account";
import { onboardingOpen, onboardingReady } from "@/features/plugins-cloud/cloud/onboarding";
import { cloud } from "@/features/plugins-cloud/cloud/state";
import { openNewProject } from "@/features/projects";
import { newChat, newProject } from "@/features/sidebar/actions";
import { toast } from "@/ui/primitives";
import { createEffect, createRoot, createSignal } from "solid-js";
import { settleRun, type Run } from "./run";

const SAVED = "zuse.web.promptLink";
/** What the link says, kept for the tab: signing in leaves the page and comes back. */
interface Saved { query: string; accepted: boolean }

export type Arrival =
  | { kind: "reading" }
  | { kind: "failed"; error: PromptLinkError | "unavailable" }
  /** Shown whole, until the person goes on. */
  | { kind: "shown"; link: PromptLink }
  /** Waiting for the app. */
  | { kind: "accepted"; link: PromptLink }
  /** The new chat already has a draft. */
  | { kind: "conflict"; link: PromptLink };

const [arrival, setArrival] = createSignal<Arrival | null>(null);
export { arrival };
let query = "";
/** The same link for the app on this computer. */
export const appLink = () => `zuse://new?${query}`;

function save(value: Saved | null) {
  try {
    if (value) sessionStorage.setItem(SAVED, JSON.stringify(value));
    else sessionStorage.removeItem(SAVED);
  } catch { /* A sign-in then starts without the prompt. */ }
}
function saved(): Saved | null {
  try { return JSON.parse(sessionStorage.getItem(SAVED) ?? "null") as Saved | null; } catch { return null; }
}

async function read(next: Saved) {
  query = next.query;
  save(next);
  setArrival({ kind: "reading" });
  const mine = query;
  let result: PromptLinkResult | { error: "unavailable" };
  try {
    const text = (await loadLink()).readPromptLink(appLink());
    result = text ? JSON.parse(text) as PromptLinkResult : { error: "unavailable" };
  } catch {
    result = { error: "unavailable" };
  }
  if (mine !== query) return;
  if ("error" in result) {
    save(null);
    setArrival({ kind: "failed", error: result.error });
  } else setArrival({ kind: next.accepted ? "accepted" : "shown", link: result.link });
}

/** Takes the link out of the address, so the prompt isn't kept in it or in the history. */
function take() {
  if (inComputerFrame() || !location.hash.startsWith("#new?")) return false;
  const next = location.hash.slice("#new?".length);
  history.replaceState(null, "", location.pathname + location.search);
  void read({ query: next, accepted: false });
  return true;
}

export function dismissPromptLink() {
  query = "";
  save(null);
  setArrival(null);
}

export function acceptPromptLink() {
  const now = arrival();
  if (now?.kind !== "shown") return;
  save({ query, accepted: true });
  setArrival({ kind: "accepted", link: now.link });
}

const appReady = () => state.connection.kind === "connected" && state.workspaceSynced
  && (!hostedBrowser() || (signedIn() && onboardingReady() && !onboardingOpen() && cloud.context.loaded));

const draftWaits = () => !!draftFor("").text.trim() || attachmentsFor("").length > 0 || !!draftFor("").annotations?.length;

/** Puts the prompt in a new chat, after its draft or in place of the draft's text. */
export function placePromptLink(replace = false) {
  const now = arrival();
  if (now?.kind !== "accepted" && now?.kind !== "conflict") return;
  const { link } = now;
  openLinkedProject(link);
  const draft = draftFor("");
  if (replace || !draft.text.trim()) setDraft("", { text: link.prompt, mentions: [], skills: [] });
  else setDraft("", { text: `${draft.text}\n${link.prompt}` });
  dismissPromptLink();
  focusComposer();
  if (link.agent || link.model) void useLinkedRun(link.agent, link.model);
}

function openLinkedProject(link: PromptLink) {
  const repository = link.repository;
  if (!repository) return openChat(null);
  const same = (remote: unknown) => repositoryKey(typeof remote === "string" ? remote : null) === repository.key;
  const spaces = Object.values(state.spaces).filter(space => same(space.remoteRepository));
  const space = spaces.find(space => space.deviceId === state.localDeviceId) ?? spaces[0];
  if (space) return newChat(projectKey(space));
  const project = cloudAvailable() ? cloud.context.projects.find(project => same(project.repositoryUrl) || same(project.repositoryIdentity)) : undefined;
  if (project) return newCloudChat(project.projectId);
  openChat(null);
  const hosted = hostedBrowser();
  toast(hosted ? `${repository.name} isn't connected to Cloud.` : `${repository.name} isn't on this computer.`, "default", hosted
    ? { label: "Connect", run: newProject }
    : { label: "Clone", run: () => openNewProject(null, repository.cloneUrl) }, 20_000);
}

/** The linked agent and model become this new chat's picks once the lists are here, never the remembered ones. */
async function useLinkedRun(agent: string | null, model: string | null) {
  const module = await loadLink();
  createRoot(dispose => {
    // A pick made by hand meanwhile wins.
    const before = JSON.stringify([catalog.draft.harness, catalog.draft.model]);
    createEffect(() => {
      if (JSON.stringify([catalog.draft.harness, catalog.draft.model]) !== before) return "changed" as const;
      const device = targetDeviceId();
      const list = harnessList(device);
      if (list.status !== "ready") return null;
      const wanted = agent ?? resolve().harness;
      return settleRun(
        wanted ? JSON.parse(module.linkedRuns(wanted, model ?? undefined)) as Run[] : [],
        offeredHarnesses(list.value).map(row => row.id),
        harness => modelList(device, harness),
        (harness, models, id) => cloudTarget() ? resolveModel(harness, models, id)?.id : models.find(row => row.id === id)?.id,
      );
    }, settled => {
      if (!settled) return;
      queueMicrotask(dispose);
      if (settled === "changed") return;
      if (settled.agent) setCatalog(state => { Object.assign(state.draft, { harness: settled.agent, model: settled.model, reasoning: undefined, accountId: undefined }); });
      if (settled.missing) toast(`${(settled.agent && model) || (agent && harnessName(agent)) || model} isn't available here, so the default is used.`);
    });
  });
}

if (!take()) {
  const kept = inComputerFrame() ? null : saved();
  if (kept) void read(kept);
}
window.addEventListener("hashchange", take);
createRoot(() => createEffect(() => arrival()?.kind === "accepted" && appReady(), ready => {
  if (!ready) return;
  const now = arrival();
  if (now?.kind !== "accepted") return;
  if (draftWaits()) setArrival({ kind: "conflict", link: now.link });
  else placePromptLink();
}));
