import { panelFor, setEditingIntern, showPage } from "./panel";
import { threadLabel, threadMark, type ThreadMark, type ThreadStatus } from "./thread-model";
import { isEnvelopeTitle, threadReport, type InternSender } from "./messages";
import { createSignal, createStore, reconcile } from "solid-js";
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { RpcError } from "@/core/rpc";
import { state, setState } from "@/core/store";
import { uuid, errorText } from "@/core/util";
import { openChat, setInternThreadOpener, setView, view } from "@/core/view";
import { inCloudComputer, tellHost } from "./host";
import { internForChat } from "@/core/interns";
import { internsEnabled } from "@/core/experiments";
import { eventsFromWire } from "@/core/intern-legacy";
import type {
  Intern,
  InternAction,
  InternCommand,
  InternFile,
  InternEvent,
} from "@/core/intern-types";

export const selectedIntern = () => {
  if (!internsEnabled()) return undefined;
  const route = view.route;
  return route.kind === "interns"
    ? state.interns.find((z) => z.id === route.internId)
    : internForChat(view.selectedChatId);
};
/** The Intern whose own conversation this chat is. */
export const coordinatorOf = (chatId: string | null | undefined) =>
  chatId && internsEnabled() ? state.interns.find(z => z.coordinatorChatId === chatId) : undefined;
export const [commandState, setCommandState] = createStore({
  busy: false,
  error: null as string | null,
  uncertain: false,
});
let pending = false;
let retry: { command: InternCommand; targetDeviceId?: string } | null = null;

function accept(intern: Intern | null, id: string) {
  setState((draft) => {
    const index = draft.interns.findIndex((z) => z.id === id);
    if (!intern) {
      if (index >= 0) draft.interns.splice(index, 1);
    } else if (index < 0) draft.interns.push(intern);
    else if (
      draft.interns[index]!.revision < intern.revision ||
      (draft.interns[index]!.revision === intern.revision &&
        draft.interns[index]!.activityRevision <= intern.activityRevision)
    )
      reconcile(intern)(draft.interns[index]!);
  });
}
async function execute(request: NonNullable<typeof retry>) {
  if (!internsEnabled()) throw new Error("Enable Interns in Settings → Experimental first.");
  if (pending) throw new Error("Wait for the current Intern action to finish.");
  pending = true;
  setCommandState((draft) => {
    draft.busy = true;
    draft.error = null;
    draft.uncertain = false;
  });
  try {
    const result = await rpc.call<Intern | null>(
      M.CONTROL_INTERN_COMMAND,
      { ...request.command, targetDeviceId: request.targetDeviceId },
    );
    accept(result, request.command.internId);
    retry = null;
    return result;
  } catch (error) {
    const uncertain = error instanceof RpcError && error.outcomeUnknown;
    retry = uncertain ? request : null;
    setCommandState((draft) => {
      draft.error = uncertain
        ? "The connection dropped before confirmation. Check the refreshed Intern, or retry this same action safely."
        : errorText(error);
      draft.uncertain = uncertain;
    });
    throw error;
  } finally {
    pending = false;
    setCommandState((draft) => {
      draft.busy = false;
    });
  }
}
export function command(id: string, action: InternAction, home?: string) {
  const intern = state.interns.find((z) => z.id === id);
  const commandId = uuid();
  if (action.type === "delegate")
    action = {
      ...action,
      worker: { ...action.worker, chatId: `intern-worker-${commandId}` },
    };
  return execute({
    command: {
      commandId,
      internId: id,
      expectedRevision: intern?.revision ?? null,
      action,
    },
    targetDeviceId: home ?? intern?.config.homeDeviceId,
  });
}
export async function retryCommand() {
  const request = retry;
  if (!request) return null;
  const result = await execute(request);
  if (
    result &&
    ["create", "configure", "freshConversation"].includes(
      request.command.action.type,
    )
  ) {
    await Promise.resolve();
    openIntern(result);
  }
  return result;
}
export const dismissError = () =>
  setCommandState((draft) => {
    draft.error = null;
  });
export function act(id: string, action: InternAction) {
  void command(id, action).catch(() => {});
}
export function openIntern(intern: Intern) {
  openChat(intern.coordinatorChatId);
}

export type Tab = "overview" | "issues" | "threads" | "drive" | "history";
export const tab = (): Tab | undefined => { const z=selectedIntern();const page=panelFor(z?.id ?? "").active;return page.kind === "section" ? page.name : page.kind === "history" ? "history" : undefined; };
export function setTab(next: Tab) { const z=selectedIntern(); if(z)showPage(z.id,next === "history" ? {kind:"history"} : {kind:"section",name:next}); }
/** The panel beside the conversation. Closed until the Intern's name opens it, like desktop. */
export const [inspectorOpen, setInspectorOpen] = createSignal(false);
/** The New Intern dialog, which opens over whatever is showing. */
export const [newInternOpen, setNewInternOpen] = createSignal(false);
export const openNewIntern = () => { if (internsEnabled()) { dismissError(); setNewInternOpen(true); } };
export function openInternSettings(intern: Intern) {
  dismissError();
  openIntern(intern);
  showPanel();
  setEditingIntern(intern.id);
}
/** Bring the Intern panel forward, over the workspace panel. */
export function showPanel() {
  setInspectorOpen(true);
  setView(draft => { draft.rightPanel = null; });
}
/** An Intern's thread opens as a tab beside its conversation, which stays in front. */
export function openThread(intern: Intern, chatId: string) {
  // On a cloud Intern's computer its threads run elsewhere; only the app around the frame can open them.
  const queued = intern.workers.some(w => w.chatId === chatId && w.queuePosition !== undefined);
  if (inCloudComputer() && window.parent !== window && !queued && !state.chats[chatId]) return tellHost({ kind: "thread", internId: intern.id, chatId });
  showPage(intern.id, { kind: "agent", docId: chatId, chatId, title: workerLabel(intern, chatId) });
  showPanel();
}
setInternThreadOpener((internId, chatId) => {
  const intern = state.interns.find(z => z.id === internId);
  if (!intern?.workers.some(w => w.chatId === chatId)) return null;
  openThread(intern, chatId);
  return intern.coordinatorChatId;
});
export const [resources, setResources] = createStore({
  id: "",
  files: [] as InternFile[],
  events: [] as InternEvent[],
  loading: false,
  error: null as string | null,
});
let requestNumber = 0;
let displayedInternId = "";
let refreshTask: Promise<void> | null = null;
let queuedRefresh: Intern | null = null;
/** Collapse bursts of watch updates into one in-flight read and one trailing refresh. */
export function loadResources(intern: Intern): Promise<void> {
  queuedRefresh = intern;
  displayedInternId = intern.id;
  setResources((draft) => {
    if (draft.id !== intern.id) {
      draft.id = intern.id;
      draft.files = [];
      draft.events = [];
    }
  });
  if (!refreshTask) {
    refreshTask = (async () => {
      while (queuedRefresh) {
        const next = queuedRefresh;
        queuedRefresh = null;
        await fetchResources(next);
      }
    })().finally(() => {
      refreshTask = null;
      if (queuedRefresh) void loadResources(queuedRefresh);
    });
  }
  return refreshTask;
}
async function fetchResources(intern: Intern) {
  const mine = ++requestNumber;
  const id = intern.id;
  const target = { internId: id, targetDeviceId: intern.config.homeDeviceId };
  setResources((draft) => {
    if (draft.id !== id) {
      draft.files = [];
      draft.events = [];
    }
    draft.id = id;
    draft.loading = true;
    draft.error = null;
  });
  try {
    const [files, events] = await Promise.all([
      rpc.call<InternFile[]>(M.CONTROL_INTERN_FILES, { ...target, history: true }),
      rpc.call<InternEvent[]>(M.CONTROL_INTERN_EVENTS, target).then(eventsFromWire),
    ]);
    if (mine !== requestNumber || displayedInternId !== id) return;
    setResources((draft) => {
      reconcile(files, (file) => `${file.path}:${file.version}`)(draft.files);
      reconcile(events, "id")(draft.events);
    });
  } catch (error) {
    if (mine === requestNumber && displayedInternId === id)
      setResources((draft) => {
        draft.error = errorText(error);
      });
  } finally {
    if (mine === requestNumber && displayedInternId === id)
      setResources((draft) => {
        draft.loading = false;
      });
  }
}
export const statusLabel = (value: string | undefined) =>
  (
    ({
      active: "Active",
      paused: "Paused",
      stopped: "Stopped",
      archived: "Archived",
      working: "Working",
      awaitingInput: "Needs you",
      errored: "Failed",
    }) as Record<string, string>
  )[value ?? ""] ?? "Idle";
export const threadTitle = (id: string, fallback = "Conversation") => {
  const title = state.chats[id]?.title?.trim();
  return title && !isEnvelopeTitle(title) ? title : fallback;
};
/** A thread's shared name (`CODE · issue title`, else its title, else its objective). */
export const workerLabel = (intern: Pick<Intern, "workers" | "issues">, id: string) => threadLabel(intern, id, threadTitle(id, ""));
/** A report's line. A thread its Intern lists has the name it has there, and opens. */
export function shownReport(sender: InternSender, body: string) {
  const report = threadReport(sender, body);
  const owner = internsEnabled() && report.updates === 1 && state.interns.find(intern => intern.workers.some(worker => worker.chatId === sender.chatId));
  return owner ? { ...report, name: workerLabel(owner, sender.chatId), thread: sender.chatId } : { ...report, thread: null };
}
/** A thread's shared mark: the start queue, then its session, then whether a turn ran. */
export const workerMark = (intern: Pick<Intern, "workers">, id: string): ThreadMark =>
  threadMark(
    intern.workers.some(w => w.chatId === id && w.queuePosition !== undefined),
    (state.sessions[id]?.status ?? (state.chats[id] ? "idle" : "none")) as ThreadStatus,
    threadStarted(id),
  );
export const workerVisible = (id: string) => !state.chats[id]?.archived;
export const threadStarted = (id: string) =>
  !!(state.chats[id]?.lastMessageAt || state.sessions[id]?.startedAt);
