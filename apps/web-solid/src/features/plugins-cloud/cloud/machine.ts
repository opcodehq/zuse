// The base computer: one image every cloud chat starts from, built from the setup script plus the connected
// repositories (crates/viewport/src/cloud_repositories/{machine,base_computer}.rs).
import { onConnected, rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { bound, boundReply, errorText, owner, ownerKey, type Owner } from "../account";
import { changesLive, followChanges } from "../changes";
import { createEffect, createRoot, createSignal, createStore } from "solid-js";
import { edit, merged, receive, resolve, settle, type Draft } from "./drafts-model";
import { machineErrorText, personalFields, personalProblem, personalRecipe, revisionConflict, savedNotice, sharedFields, sharedProblem, type MachineRecipe, type MachineVersion, type PersonalFields, type SharedFields } from "./machine-model";
import { canManageRepositories, cloud } from "./state";
import type { CloudProject } from "./types";

export type { MachineFile, MachineHistory, MachineImage, MachineRecipe, MachineSkill, MachineVersion } from "./machine-model";
export type BaseBuild =
  | { kind: "loading" } | { kind: "starting" } | { kind: "queued" } | { kind: "building"; phase: string; fraction: number }
  | { kind: "ready" } | { kind: "failed"; reason: string };

const initial = () => ({ value: null as MachineVersion | null, loaded: false, loading: false, busy: null as "save" | "rebuild" | null, error: null as string | null, requested: false, notice: null as string | null });
const [machine, setMachine] = createStore(initial());
export { machine };
/** Unsaved edits, kept while the person moves between pages. */
const [sharedDraft, setSharedDraft] = createSignal<Draft<SharedFields> | null>(null);
const [personalDraft, setPersonalDraft] = createSignal<Draft<PersonalFields> | null>(null);
export { personalDraft, sharedDraft };
let generation = 0;
let timer: ReturnType<typeof setTimeout> | undefined;

createRoot(() => {
  createEffect(() => ownerKey(owner()), (key, previous) => {
    if (key === previous) return;
    generation++;
    clearTimeout(timer);
    setMachine(draft => { Object.assign(draft, initial()); });
    setSharedDraft(null);
    setPersonalDraft(null);
  });
});
onConnected(() => { generation++; setMachine(draft => { draft.loading = false; draft.busy = null; }); });

const live = (value: MachineVersion | null) => !!value && ["queued", "building"].includes(value.imageState);
function poll() {
  clearTimeout(timer);
  const mine = generation;
  // Store writes land on the next microtask; deciding before that would read the state being replaced.
  queueMicrotask(() => {
    if (mine !== generation) return;
    clearTimeout(timer);
    schedule(mine);
  });
}
function schedule(mine: number) {
  if (live(machine.value) || (machine.requested && machine.value?.imageState === "none")) timer = setTimeout(() => { if (mine === generation) void loadMachine(); }, changesLive() ? 30_000 : 3_000);
}

async function call(method: string, params: Record<string, unknown>, who: Owner): Promise<{ value: unknown } | { error: string } | null> {
  const mine = generation;
  try {
    const reply = await rpc.call<unknown>(method, bound(who, params));
    if (mine !== generation) return null;
    return boundReply(reply, who) ? { value: reply.data } : { error: "Your workspace changed. Refresh to continue." };
  } catch (error) { return mine === generation ? { error: machineErrorText(errorText(error)) } : null; }
}

/** Takes a machine reply; true when it was one. */
export function receiveMachine(value: unknown): boolean {
  const next = value as MachineVersion | null;
  if (!next || typeof next.revision !== "number" || typeof next.imageState !== "string") return false;
  setMachine(draft => { draft.value = next; draft.error = null; });
  setSharedDraft(draft => receive(draft, sharedFields(next.recipe), next.revision));
  setPersonalDraft(draft => receive(draft, personalFields(next.personal), next.personal?.revision ?? 0));
  poll();
  return true;
}

let reading: Promise<void> | null = null;
/** `fresh` waits out a read already under way, whose answer may predate a change. */
export async function loadMachine(fresh = false) {
  if (reading && !fresh) return reading;
  await reading;
  const mine: Promise<void> = read().finally(() => { if (reading === mine) reading = null; });
  return (reading = mine);
}
async function read() {
  const who = owner();
  if (!who) return;
  setMachine(draft => { draft.loading = true; });
  const result = await call(M.CLOUD_MACHINE, {}, who);
  if (!result) return;
  setMachine(draft => { draft.loading = false; draft.loaded = true; });
  if ("error" in result) { setMachine(draft => { draft.error = result.error; }); poll(); }
  else if (!receiveMachine(result.value)) setMachine(draft => { draft.error = "Your machine couldn't be loaded. Refresh to try again."; });
}

if (typeof window !== "undefined") followChanges(["machine-image"], () => { if (machine.loaded) void loadMachine(true); }, 5 * 60_000);

async function change(busy: "save" | "rebuild", method: string, params: Record<string, unknown>, accept: (value: unknown) => void = value => { if (!receiveMachine(value)) void loadMachine(); }) {
  const who = owner();
  if (!who || machine.busy) return false;
  setMachine(draft => { draft.busy = busy; draft.error = null; draft.notice = null; });
  const result = await call(method, params, who);
  if (!result) return false;
  setMachine(draft => { draft.busy = null; });
  if ("error" in result) {
    const stale = revisionConflict(result.error) || result.error === machineErrorText("machine_revision_changed");
    // Read the newer version first, so the edits move onto it and the next save can work.
    if (stale) await loadMachine(true);
    setMachine(draft => { draft.error = stale ? `${result.error} Your edits are still here. Check them, then save again.` : result.error; });
    return false;
  }
  accept(result.value);
  return true;
}
export const saveMachine = (recipe: MachineRecipe, expectedRevision = machine.value?.revision ?? 0) => change("save", M.CLOUD_MACHINE_SAVE, { expectedRevision, recipe });
export const rebuildMachine = () => change("rebuild", M.CLOUD_MACHINE_REBUILD, {});
const notice = (text: string) => setMachine(draft => { draft.notice = text; });
const refuse = (error: string) => { setMachine(draft => { draft.error = error; draft.notice = null; }); return false; };
export const clearMachineNotice = () => setMachine(draft => { draft.error = null; draft.notice = null; });

export const sharedValue = (): SharedFields | null => (machine.value ? merged(sharedDraft(), sharedFields(machine.value.recipe)) : null);
export const personalValue = (): PersonalFields => merged(personalDraft(), personalFields(machine.value?.personal));
export function editShared(change: Partial<SharedFields>) {
  const value = machine.value;
  if (value) setSharedDraft(draft => edit(draft, sharedFields(value.recipe), value.revision, change));
}
export function editPersonal(change: Partial<PersonalFields>) {
  const personal = machine.value?.personal;
  setPersonalDraft(draft => edit(draft, personalFields(personal), personal?.revision ?? 0, change));
}
export function resolveConflicts(mine: boolean) {
  const value = machine.value;
  if (!value) return;
  setSharedDraft(draft => resolve(draft, sharedFields(value.recipe), value.revision, mine));
  setPersonalDraft(draft => resolve(draft, personalFields(value.personal), value.personal?.revision ?? 0, mine));
  clearMachineNotice();
}
export function discardMachineEdits() { setSharedDraft(null); setPersonalDraft(null); clearMachineNotice(); }

/** Saves the shared settings first, then the person's own, each against the version it was edited from. */
export async function saveMachineEdits() {
  const value = machine.value;
  const fields = sharedValue();
  const shared = sharedDraft();
  const personal = personalDraft();
  const own = personalValue();
  if (!value || !fields || (!shared && !personal) || shared?.conflicts.length || personal?.conflicts.length) return false;
  const problem = (shared && sharedProblem(fields)) || (personal && personalProblem(own));
  if (problem) return refuse(problem);
  if (shared) {
    const saved = await change("save", M.CLOUD_MACHINE_SAVE, { expectedRevision: shared.revision, recipe: { ...value.recipe, ...fields } }, reply => {
      const next = reply as MachineVersion | null;
      if (next?.recipe) setSharedDraft(draft => settle(draft, sharedFields(next.recipe), next.revision));
      if (!receiveMachine(reply)) void loadMachine();
      else notice(savedNotice(next!.recipe, next!.imageState));
    });
    if (!saved) return false;
  }
  if (personal) {
    const saved = await change("save", M.CLOUD_MACHINE_SAVE, { expectedRevision: personal.revision, recipe: personalRecipe(own), scope: "personal" }, () => {
      // The reply names no version; the read that follows brings it.
      setPersonalDraft(draft => draft && settle(draft, own, personal.revision));
      notice("Saved. Chats you start from now on get your instructions.");
    });
    if (!saved) return false;
    await loadMachine(true);
  }
  return true;
}
/** Saves an older version again as the newest one. */
export async function restoreMachine(revision: number) {
  const value = machine.value;
  if (!value || sharedDraft()) return refuse("Save or reset your changes before restoring a version.");
  const done = await change("save", M.CLOUD_MACHINE_SAVE, { expectedRevision: value.revision, recipe: value.recipe, restoreRevision: revision });
  if (done) notice("Restored as a new version.");
  return done;
}
export async function rebuildBaseComputer() {
  if (await rebuildMachine()) notice("Rebuild queued. Running computers keep the image they started with.");
}

/** Whether onboarding should ask for a build, and how. Never starts a second one or retries a failure by itself. */
export function onboardingBuild(facts: { subscribed: boolean; repositories: number; revision: number | null; state: string | null; hasBuild: boolean; busy: boolean }): "save" | "rebuild" | null {
  if (!facts.subscribed || !facts.repositories || facts.busy || facts.revision === null) return null;
  if (facts.revision === 0) return "save";
  return facts.state === "none" || (facts.state === "queued" && !facts.hasBuild) ? "rebuild" : null;
}
/** Asks for the base computer's first build once the plan is active. Safe to call on every change. */
export function buildBaseComputer() {
  const value = machine.value;
  if (machine.requested || !canManageRepositories() || value?.canEdit === false) return;
  const action = onboardingBuild({ subscribed: cloud.billing.subscribed === true, repositories: cloud.repos.projects.length, revision: value?.revision ?? null, state: value?.imageState ?? null, hasBuild: !!value?.image, busy: !!machine.busy });
  if (!action || !value) return;
  setMachine(draft => { draft.requested = true; });
  void (action === "save" ? saveMachine(value.recipe, 0) : rebuildMachine()).then(poll);
}

const PHASES: Record<string, [string, number]> = {
  allocate: ["Starting a build machine", 0.1], setup: ["Running your setup script", 0.35], repositories: ["Adding repositories", 0.5],
  sanitize: ["Removing credentials and history", 0.6], capture: ["Saving the image", 0.75], "retire-builder": ["Saving the image", 0.75],
  verify: ["Checking the image boots", 0.88], "retire-verifier": ["Checking the image boots", 0.88], publish: ["Publishing", 0.96],
};
export const phaseCopy = (phase: string | null | undefined) => PHASES[phase ?? ""]?.[0] ?? "Working";
export const buildFraction = (phase: string | null | undefined) => PHASES[phase ?? ""]?.[1] ?? 0.05;

/** Owner-facing text for a build error code (cloud_repositories/machine.rs error_copy). */
const ERRORS: Record<string, string> = {
  user_image_setup_failed: "The setup script exited with an error. Its output is below.",
  user_image_setup_timeout: "The setup script ran past its time limit. Make it faster or raise the limit.",
  user_image_setup_interrupted: "The build machine stopped while the script ran. Rebuild to try again.",
  user_image_setup_network: "The build machine lost its network connection while the script ran. Zuse tries again automatically.",
  user_image_runtime_files_changed: "The setup script changed Zuse's own runtime files. Leave /usr/local/bin/zuse-cloud-runtime and /usr/local/lib/zuse alone.",
  user_image_runtime_started: "The setup script started Zuse's computer service. Don't start or restart zuse-runtime-supervisor.",
  user_image_processes_running: "Processes from the setup script would not stop.",
  user_image_agent_profile_unsafe: "The setup script left an agent folder like ~/.codex unsafe, so agents would refuse it. Details are below.",
  user_image_verification_failed: "The built image didn't pass its boot check, so it was not used.",
  user_image_fresh_boot_rejected: "The built image didn't pass its boot check, so it was not used.",
  user_image_build_deadline: "The build took too long and was stopped.",
  user_image_managed_base_retired: "Zuse's standard machine was updated during the build. A new build will start.",
  user_image_managed_base_unavailable: "Waiting for build capacity.",
  user_image_provider_unavailable: "Waiting for build capacity.",
  cloud_billing_period_missing: "Builds use cloud compute. Check your plan to build this image.",
  cloud_billing_hold: "Builds use cloud compute. Check your plan to build this image.",
  cloud_usage_hold: "Builds use cloud compute. Check your plan to build this image.",
};
export const buildError = (code: string | null | undefined) => ERRORS[code ?? ""] ?? "The build didn't finish. Rebuild to try again.";

export function baseBuild(): BaseBuild {
  const value = machine.value;
  if (!value) return { kind: "loading" };
  if (value.imageState === "queued") return { kind: "queued" };
  if (value.imageState === "building") return { kind: "building", phase: phaseCopy(value.image?.phase), fraction: buildFraction(value.image?.phase) };
  if (value.imageState === "ready") return { kind: "ready" };
  if (value.imageState === "failed") return { kind: "failed", reason: buildError(value.imageError) };
  return { kind: machine.requested ? "starting" : "loading" };
}

/** "acme/api", without the host the server stores. */
export const repositorySlug = (project: CloudProject) => project.repositoryIdentity.replace(/^github\.com\//, "");
/** The setup chat's first message after onboarding. */
export function setupChatPrompt(repositories: readonly string[]): string {
  const list = !repositories.length ? "my repositories" : repositories.length === 1 ? repositories[0]! : `${repositories.slice(0, -1).join(", ")} and ${repositories.at(-1)}`;
  return `Set up my base computer for ${list}. Look through each repository first and tell me what it needs to build and run its tests, what you'll install and why. Then test a setup script and propose it so I can review it and rebuild.`;
}
