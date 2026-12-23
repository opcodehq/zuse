// Host-owned project Actions for the selected chat's project (crates/ui/src/project_actions.rs, shell/actions_ui.rs).
import { onConnected, rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { RpcError } from "@/core/rpc";
import { state } from "@/core/store";
import { openPanel } from "@/features/workspace/store";
import { toast } from "@/ui/primitives";
import { setView, view } from "@/core/view";
import { createEffect, createRoot, createStore } from "solid-js";
import { copiedFiles } from "./copied-files";
import { errorText, target, unknownMethod } from "./hosts";
import type { ProjectAction, ProjectEnvironment, ProjectActionDraft, ProjectActionIcon, ProjectActionRun, ProjectActionsSnapshot, WorktreeEnvironment, WorktreeSetup, WorktreeTeardown } from "./types";

export const ACTION_ICONS: { icon: ProjectActionIcon; label: string }[] = [
  { icon: "play", label: "Play" },
  { icon: "test", label: "Test" },
  { icon: "lint", label: "Lint" },
  { icon: "configure", label: "Configure" },
  { icon: "build", label: "Build" },
  { icon: "debug", label: "Debug" },
];

export const actionGlyph = (icon: ProjectActionIcon) => `action-${icon}`;

export interface ActionsContext {
  key: string;
  deviceId: string;
  spaceId: string;
  chatId: string;
}

export type ActionsStatus =
  | { state: "loading" }
  | { state: "ready"; snapshot: ProjectActionsSnapshot }
  | { state: "saving"; snapshot: ProjectActionsSnapshot }
  | { state: "unavailable"; snapshot: ProjectActionsSnapshot | null; message: string }
  | { state: "unsupported" };

const keyOf = (deviceId: string, spaceId: string) => `${deviceId}\u0000${spaceId}`;

/** Actions belong to the project of the selected chat, on the computer that hosts both. */
export function actionsContext(): ActionsContext | null {
  const chat = view.selectedChatId ? state.chats[view.selectedChatId] : undefined;
  if (!chat?.spaceId) return null;
  const space = state.spaces[chat.spaceId];
  if (!space || space.deviceId !== chat.deviceId) return null;
  return { key: keyOf(chat.deviceId, space.id), deviceId: chat.deviceId, spaceId: space.id, chatId: chat.id };
}

const [cache, setCache] = createStore<Record<string, ActionsStatus>>({});

export const snapshotOf = (status: ActionsStatus | undefined) =>
  status && (status.state === "ready" || status.state === "saving" || status.state === "unavailable") ? status.snapshot : null;

export const canRun = (status: ActionsStatus | undefined) => status?.state === "ready";

export function actionsStatus(context: ActionsContext | null): ActionsStatus | undefined {
  return context ? cache[context.key] : undefined;
}

let loadGeneration = 0;
let mutationGeneration = 0;
let activeKey: string | null = null;

function markUnavailable(key: string, message: string) {
  if (unknownMethod(message)) {
    setCache(draft => { Object.assign(draft, { [key]: { state: "unsupported" } }); });
    return;
  }
  setCache(draft => { Object.assign(draft, { [key]: { state: "unavailable", snapshot: snapshotOf(cache[key]), message } }); });
}

export async function loadActions(context: ActionsContext) {
  const generation = ++loadGeneration;
  const current = cache[context.key];
  // Revalidation keeps what is shown; only a first load shows the loading row.
  if (current?.state !== "unsupported" && !snapshotOf(current)) setCache(draft => { Object.assign(draft, { [context.key]: { state: "loading" } }); });
  if (!rpc.connected) {
    markUnavailable(context.key, "Engine not connected");
    return;
  }
  try {
    const snapshot = await rpc.call<ProjectActionsSnapshot>(M.LIST_PROJECT_ACTIONS, target(context.deviceId, { spaceId: context.spaceId }));
    if (generation !== loadGeneration || activeKey !== context.key) return;
    setCache(draft => { Object.assign(draft, { [context.key]: { state: "ready", snapshot } }); });
  } catch (error) {
    if (generation !== loadGeneration || activeKey !== context.key) return;
    markUnavailable(context.key, errorText(error));
  }
}

// Declared before the effect below, which runs as soon as this module loads.
const [editorState, setEditorState] = createStore<{ value: Editor | null }>({ value: null });
export const editor = () => editorState.value;
function setEditor(value: Editor | null) {
  setEditorState(draft => { draft["value"] = value; });
}

const [environmentState, setEnvironmentState] = createStore<{ value: EnvironmentEditor | null }>({ value: null });
export const environmentEditor = () => environmentState.value;
export function closeEnvironment() {
  setEnvironmentState(draft => { draft["value"] = null; });
}

// Load when the selected project changes, and again on every reconnect.
createRoot(() => {
  createEffect(() => actionsContext(), (context) => {
    const changed = (context?.key ?? null) !== activeKey;
    activeKey = context?.key ?? null;
    if (changed) {
      mutationGeneration++;
      setEditor(null);
      closeEnvironment();
    }
    if (context && (changed || !cache[context.key])) void loadActions(context);
  });
});

onConnected(() => {
  const context = actionsContext();
  if (context) void loadActions(context);
});

// ── Editor ───────────────────────────────────────────────────────────────

export interface Editor {
  key: string;
  actionId: string | null;
  name: string;
  command: string;
  icon: ProjectActionIcon;
  runOnWorktreeCreate: boolean;
  runOnWorktreeRemove: boolean;
  error: string | null;
  saving: boolean;
  confirmDelete: boolean;
}

export function updateEditor(patch: Partial<Editor>) {
  if (editorState.value) setEditorState(draft => { Object.assign(draft["value"]!, { ...patch }); });
}

export function openEditor(action?: ProjectAction, draft?: ProjectActionDraft) {
  const context = actionsContext();
  if (!context) return;
  const source = action ?? draft;
  setEditor({
    key: context.key,
    actionId: action?.id ?? null,
    name: source?.name ?? "",
    command: source?.command ?? "",
    icon: source?.icon ?? "play",
    runOnWorktreeCreate: source?.runOnWorktreeCreate ?? false,
    runOnWorktreeRemove: source?.runOnWorktreeRemove ?? false,
    error: null,
    saving: false,
    confirmDelete: false,
  });
}

export const closeEditor = () => setEditor(null);

function validate(name: string, command: string): string | null {
  if (!name) return "Action name is required";
  if ([...name].length > 80) return "Action name must not exceed 80 characters";
  if (!command) return "Action command is required";
  if (new TextEncoder().encode(command).length > 16 * 1024) return "Action command must not exceed 16384 bytes";
  return null;
}

const mutationError = (error: unknown) =>
  error instanceof RpcError && error.outcomeUnknown
    ? "The connection dropped before the computer answered. The change may have been saved; check the list before trying again."
    : errorText(error);

export async function saveEditor() {
  const draft = editorState.value;
  const context = actionsContext();
  if (!draft || draft.saving) return;
  if (!context || context.key !== draft.key) {
    updateEditor({ error: "The selected project changed" });
    return;
  }
  const name = draft.name.trim();
  const command = draft.command.trim();
  const invalid = validate(name, command);
  if (invalid) {
    updateEditor({ error: invalid });
    return;
  }
  const generation = ++mutationGeneration;
  updateEditor({ saving: true, error: null });
  const shown = snapshotOf(cache[context.key]);
  if (shown) setCache(draft => { Object.assign(draft, { [context.key]: { state: "saving", snapshot: shown } }); });
  const action: ProjectActionDraft = { name, command, icon: draft.icon, runOnWorktreeCreate: draft.runOnWorktreeCreate, runOnWorktreeRemove: draft.runOnWorktreeRemove };
  try {
    const snapshot = await rpc.call<ProjectActionsSnapshot>(
      M.UPSERT_PROJECT_ACTION,
      target(context.deviceId, { spaceId: context.spaceId, actionId: draft.actionId, action }),
    );
    if (generation !== mutationGeneration) return;
    setCache(draft => { Object.assign(draft, { [context.key]: { state: "ready", snapshot } }); });
    if (editorState.value?.key === context.key) setEditor(null);
  } catch (error) {
    if (generation !== mutationGeneration) return;
    const message = mutationError(error);
    markUnavailable(context.key, errorText(error));
    if (editorState.value?.key === context.key) updateEditor({ saving: false, error: message });
  }
}

export async function deleteEditorAction() {
  const draft = editorState.value;
  const context = actionsContext();
  if (!draft || draft.saving || !context || context.key !== draft.key) return;
  const actionId = draft.actionId;
  if (!actionId) {
    setEditor(null);
    return;
  }
  const generation = ++mutationGeneration;
  updateEditor({ saving: true, error: null });
  try {
    const snapshot = await rpc.call<ProjectActionsSnapshot>(
      M.DELETE_PROJECT_ACTION,
      target(context.deviceId, { spaceId: context.spaceId, actionId }),
    );
    if (generation !== mutationGeneration) return;
    setCache(draft => { Object.assign(draft, { [context.key]: { state: "ready", snapshot } }); });
    forgetLastAction(context.spaceId, actionId);
    if (editorState.value?.key === context.key) setEditor(null);
  } catch (error) {
    if (generation !== mutationGeneration) return;
    markUnavailable(context.key, errorText(error));
    if (editorState.value?.key === context.key) updateEditor({ saving: false, confirmDelete: false, error: mutationError(error) });
  }
}

// ── Worktree environment ─────────────────────────────────────────────────

export interface EnvironmentEditor {
  key: string;
  portCount: string;
  copyFiles: string;
  error: string | null;
  saving: boolean;
}

export function updateEnvironment(patch: Partial<EnvironmentEditor>) {
  if (environmentState.value) setEnvironmentState(draft => { Object.assign(draft["value"]!, { ...patch }); });
}

export function openEnvironment() {
  const context = actionsContext();
  const settings = context && snapshotOf(cache[context.key])?.environment;
  if (!context || !settings) return;
  setEnvironmentState(draft => {
    draft["value"] = {
      key: context.key,
      portCount: String(settings.environment.portCount),
      copyFiles: settings.environment.copyFiles.join("\n"),
      error: null,
      saving: false,
    };
  });
}

/** The settings the dialog's text describes, or what is wrong with it. The host checks the paths. */
export function readEnvironment(portCount: string, copyFiles: string): ProjectEnvironment | string {
  const ports = portCount.trim();
  if (!/^\d+$/.test(ports) || Number(ports) > 50) return "Ports must be a number from 0 to 50";
  return { portCount: Number(ports), copyFiles: copyFiles.split("\n").map((path) => path.trim()).filter(Boolean) };
}

/** Save the dialog, or go back to what zuse.json says. */
export async function saveEnvironment(useProjectFile = false) {
  const draft = environmentState.value;
  const context = actionsContext();
  if (!draft || draft.saving || !context || context.key !== draft.key) return;
  const environment = useProjectFile ? null : readEnvironment(draft.portCount, draft.copyFiles);
  if (typeof environment === "string") {
    updateEnvironment({ error: environment });
    return;
  }
  const generation = ++mutationGeneration;
  updateEnvironment({ saving: true, error: null });
  try {
    const snapshot = await rpc.call<ProjectActionsSnapshot>(
      M.SET_PROJECT_ENVIRONMENT,
      target(context.deviceId, { spaceId: context.spaceId, environment }),
    );
    if (generation !== mutationGeneration) return;
    setCache(draft => { Object.assign(draft, { [context.key]: { state: "ready", snapshot } }); });
    closeEnvironment();
  } catch (error) {
    // Nothing was saved, so the actions stay usable: a refused path is not an unavailable host.
    if (generation === mutationGeneration) updateEnvironment({ saving: false, error: mutationError(error) });
  }
}

// ── Running ──────────────────────────────────────────────────────────────

/** A terminal an action started; the workspace terminal panel attaches it (it is also listed by ListTerminals). */
export interface ActionTerminal {
  chatId: string;
  deviceId: string;
  terminalId: string;
  title: string;
  startedAt: number;
  /** Show the terminal as soon as its chat is open. */
  reveal?: boolean;
}

const [terminals, setTerminals] = createStore<{ list: ActionTerminal[] }>({ list: [] });

/** Terminals started by actions, newest last. */
export const actionTerminals = () => terminals.list;

/** The panel took ownership of this terminal. */
export function claimActionTerminal(terminalId: string) {
  setTerminals(draft => { draft["list"] = ((list) => list.filter((t) => t.terminalId !== terminalId))(draft["list"]); });
}

function addTerminal(terminal: Omit<ActionTerminal, "startedAt">) {
  setTerminals(draft => { draft["list"] = [...draft["list"], { ...terminal, startedAt: Date.now() }]; });
}

// A new chat's row arrives after the request that made it, and opening the chat resets its panels.
createRoot(() => {
  createEffect(() => {
    const id = view.selectedChatId;
    return id && state.chats[id] && terminals.list.some((terminal) => terminal.chatId === id && terminal.reveal) ? id : null;
  }, (id) => {
    if (id) queueMicrotask(() => openPanel("terminal"));
  });
});

/** Show how the setup action of a chat's new worktree is doing: its output, or why it did not start. */
export function showWorktreeSetup(chatId: string, deviceId: string, setup: WorktreeSetup) {
  const run = setup.setupAction;
  if (run) {
    addTerminal({ chatId, deviceId, terminalId: run.terminal.id, title: run.terminal.title ?? `${run.actionName} (setup)`, reveal: true });
  }
  if (setup.setupError) toast(`Setup action failed: ${setup.setupError}`, "danger");
  if (run || setup.setupError) return;
  // No setup output will say what became of the project's files.
  rpc.call<WorktreeEnvironment | null>(M.GET_WORKTREE_ENVIRONMENT, target(deviceId, { chatId })).then((environment) => {
    const line = copiedFiles(environment?.files ?? []);
    if (line) toast(line);
  }, () => {});
}

/** Keep a finished teardown's output with its chat, and say so when it failed. */
export function reportTeardown(chatId: string, deviceId: string, teardown: WorktreeTeardown | null | undefined) {
  if (!teardown) return;
  if (teardown.terminalId) addTerminal({ chatId, deviceId, terminalId: teardown.terminalId, title: "Teardown" });
  if (teardown.error) toast(`Teardown action failed: ${teardown.error}`, "danger");
}

const LAST_ACTIONS = "projectActionBySpace";

function lastActions(): Record<string, string> {
  const value = view.preferences[LAST_ACTIONS];
  return value && typeof value === "object" ? (value as Record<string, string>) : {};
}

export const lastActionId = (spaceId: string) => lastActions()[spaceId] ?? null;

function rememberLastAction(spaceId: string, actionId: string) {
  setView(draft => { draft["preferences"]![LAST_ACTIONS] = { ...lastActions(), [spaceId]: actionId }; });
}

function forgetLastAction(spaceId: string, actionId: string) {
  const current = lastActions();
  if (current[spaceId] !== actionId) return;
  const next = { ...current };
  delete next[spaceId];
  setView(draft => { draft["preferences"]![LAST_ACTIONS] = next; });
}

/** The action a single Run control would start: the last one used, else the first non-setup action. */
export function preferredAction(actions: readonly ProjectAction[], spaceId: string): ProjectAction | undefined {
  const last = lastActionId(spaceId);
  return (last ? actions.find((a) => a.id === last) : undefined) ?? actions.find((a) => !a.runOnWorktreeCreate && !a.runOnWorktreeRemove) ?? actions[0];
}

export async function runAction(action: ProjectAction): Promise<ProjectActionRun | null> {
  const context = actionsContext();
  if (!context || !canRun(cache[context.key])) return null;
  try {
    const run = await rpc.call<ProjectActionRun>(
      M.RUN_PROJECT_ACTION,
      target(context.deviceId, { spaceId: context.spaceId, chatId: context.chatId, actionId: action.id, cols: 80, rows: 24 }),
    );
    addTerminal({ chatId: context.chatId, deviceId: context.deviceId, terminalId: run.terminal.id, title: run.actionName });
    rememberLastAction(context.spaceId, action.id);
    if (view.selectedChatId === context.chatId) openPanel("terminal");
    return run;
  } catch (error) {
    markUnavailable(context.key, mutationError(error));
    return null;
  }
}

export function retryActions() {
  const context = actionsContext();
  if (context) void loadActions(context);
}
