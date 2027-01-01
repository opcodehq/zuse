// Send, queue, steer and interrupt, plus attachment staging. User actions become engine requests.
import { chatRequest } from "@/core/chat";
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { RpcError } from "@/core/rpc";
import { state } from "@/core/store";
import { navigate, openChat, setRevealChatId, setView, view } from "@/core/view";
import { coordinatorOf } from "@/features/interns/state";
import { openPanel } from "@/features/workspace/store";
import { pref } from "@/features/settings/prefs";
import { filePreviewUrl } from "@/ui/imageUrl";
import { createEffect, createRoot } from "solid-js";
import { deleteAttachments, loadAttachments, pruneAttachments, saveAttachment, type StoredAttachment } from "./attachmentStore";
import { attachmentOnlyText, withAttachments } from "./attachmentNote";
import { cloudTarget, openCloud } from "./cloudCatalog";
import { filesBack, rowRevision, runSelection, sendIntent, steersInto } from "./cloudSend";
import { slotChat } from "./questionFiles";
import { act, conversation, fileKey, queuedMessages, remove, sendCloudMessage, startMessages, STOP_ANSWER_MS, stopTurn, type Row } from "./messages";
import { typedText } from "@/features/interns/messages";
import { contentOf, queuePlace, referenceOf } from "./messages/contract";
import { catalog, chatConfig, cloudPayer, draftSpace, resolve, selectedChat, setCatalog, targetDeviceId } from "./catalog";
import { canonicalText, workspaceCommandFor, type WorkspaceCommand } from "./completion";
import { besides, storeKeysFirst } from "./pastedKeys";
import { addAttachment, attachmentsFor, removeAttachment, clearDraft, clearFailure, composer, draftFor, fail, restoreAttachments, setComposer, setDraft, snapshotDraft, takeAttachments, updateAttachment, type Attachment, type Draft, } from "./drafts";

export const MAX_ATTACHMENT = 32 * 1024 * 1024;
const CHUNK = 45_000;
const WINDOW = 8;

/** The draft slot this composer edits: the chat, or "" for the new-chat canvas. */
export const draftKey = () => view.selectedChatId ?? "";

const uuid = () => crypto.randomUUID();
const errorText = (error: unknown) => (error instanceof Error ? error.message : String(error));
const isLocal = (deviceId: string | null | undefined) => !deviceId || deviceId === state.localDeviceId;

export function runLive(chatId: string | null = view.selectedChatId) {
  if (!chatId) return false;
  const status = state.sessions[chatId]?.status;
  return status === "working" || status === "awaitingInput";
}

export function hasContent(key = draftKey()) {
  return draftFor(key).text.trim().length > 0 || !!draftFor(key).annotations?.length || attachmentsFor(key).some(a => !a.expired);
}

export const uploading = (key = draftKey()) => attachmentsFor(key).some((a) => !a.path && !a.error);

function toBase64(bytes: Uint8Array) {
  let binary = "";
  for (let i = 0; i < bytes.length; i += 0x8000) binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(binary);
}

/** Stream a file to an engine's uploads folder; returns its committed absolute path there. */
async function upload(file: File, uploadId: string, targetDeviceId?: string | null) {
  // A cloud computer takes the file itself; the server's own storage is for computers that aren't running yet.
  const target = openCloud ? { computer: true } : targetDeviceId && !isLocal(targetDeviceId) ? { targetDeviceId } : {};
  const total = Math.max(1, Math.ceil(file.size / CHUNK));
  let next = 0;
  const worker = async () => {
    while (next < total) {
      const seq = next++;
      const bytes = new Uint8Array(await file.slice(seq * CHUNK, (seq + 1) * CHUNK).arrayBuffer());
      await rpc.call(M.UPLOAD_CHUNK, { uploadId, seq, data: toBase64(bytes), ...target });
    }
  };
  await Promise.all(Array.from({ length: Math.min(WINDOW, total) }, worker));
  const result = await rpc.call<{ path?: string }>(M.UPLOAD_COMMIT, { uploadId, fileName: file.name, ...target });
  if (!result?.path) throw new Error("Attachment did not finish uploading");
  return result.path;
}

/** Paths of staged files on the chat's computer. A file already there is named; the others are uploaded to it. */
export const placeFiles = (files: Attachment[], deviceId: string) =>
  Promise.all(files.map(f => (isLocal(deviceId) && f.path && f.path !== AWAITING_CHAT ? f.path : upload(f.file, uuid().replace(/-/g, ""), deviceId))));

/** Stage files from the picker, a paste or a drop. Bytes land on the connected engine right away. */
export function stageFiles(files: File[], key = draftKey()) {
  // Each new file is a good time to drop the stored files that have expired.
  void pruneAttachments();
  for (const file of files) stageFile(file, key);
}

/** `restored` is the stored record of a file that comes back after a reload; it keeps its id and time. */
function stageFile(file: File, key: string, restored?: StoredAttachment, onEngine = false) {
  const id = restored?.id ?? uuid();
  const image = file.type.startsWith("image/");
  const row: Attachment = { id, name: file.name || (image ? "image.png" : "file"), mime: file.type, size: file.size, file, preview: filePreviewUrl(file), savedAt: restored?.savedAt };
  if (file.size > MAX_ATTACHMENT) row.error = "Attachments must be 32 MB or smaller.";
  // The engine still holds the bytes, so the file is ready at once.
  if (onEngine) Object.assign(row, { uploadId: restored!.uploadId, path: restored!.path });
  // So does the cloud, for a file of a message that came back.
  if (restored?.asset) Object.assign(row, { asset: restored.asset, path: AWAITING_CHAT });
  // A new cloud chat has no computer yet, and an open one's may sleep: the files go up once the chat or the message is accepted.
  const waits = !row.error && !onEngine && !row.asset && (cloudTarget() || (openCloud && state.connection.kind !== "connected"));
  if (waits) row.path = AWAITING_CHAT;
  addAttachment(key, row);
  if (row.error || onEngine || row.path) return;
  startStageUpload(key, row);
}

/** Stands in for a path while a file waits for its cloud chat. */
const AWAITING_CHAT = "cloud-pending:";
function startStageUpload(key: string, { id, file, name }: Attachment) {
  const uploadId = uuid().replace(/-/g, "");
  updateAttachment(key, id, { uploadId });
  upload(new File([file], name, { type: file.type }), uploadId).then(
    (path) => updateAttachment(key, id, { uploadId, path }),
    (error) => updateAttachment(key, id, { error: errorText(error) || "Couldn't upload the attachment." }),
  );
}

/** A committed upload stays on the engine, but the file can be gone: check before the page trusts it. */
const onEngine = (record: StoredAttachment) =>
  record.path && record.uploadId && !cloudTarget()
    ? rpc.call(M.READ_ATTACHMENT_CHUNK, { path: record.path, metadataOnly: true }).then(() => true, () => false)
    : Promise.resolve(false);

/** After a reload, bring back the files that were attached and not sent. Each one returns to its own chat. */
async function restoreStaged() {
  await pruneAttachments();
  for (const record of await loadAttachments()) {
    // The chat was deleted while this page was closed.
    if (record.key && !state.chats[slotChat(record.key)]) { void deleteAttachments(record.key); continue; }
    if (attachmentsFor(record.key).some((a) => a.id === record.id)) continue;
    stageFile(new File([record.file], record.name, { type: record.mime }), record.key, record, await onEngine(record));
  }
}

// Once per page load, after the chat list is known: a stored file of a deleted chat is dropped, and a file the engine
// lost is uploaded again. A tab that opens later restores its own copy, and each tab sends its own.
let restoreStarted = false;

function scratchCwd(chatId: string) {
  const id = chatId.replace(/[^a-z0-9]/gi, "").toLowerCase().slice(-8);
  const date = new Date().toISOString().slice(0, 10);
  return `~/.zuse/scratch/${date}${id ? `-${id}` : ""}`;
}

function supportsScratch(deviceId: string | null) {
  const device = deviceId ? state.devices[deviceId] : undefined;
  const caps = device?.capabilities;
  return !Array.isArray(caps) || caps.includes("projectless-scratch-v1");
}

/** Why the composer cannot send right now, if it cannot. */
export function sendBlocked(): string | null {
  // The cloud takes a message whether or not its computer is there.
  if (state.connection.kind !== "connected" && !(openCloud && selectedChat())) return "Engine not connected";
  if (composer.sending) return "Sending…";
  if (uploading()) return "Uploading image…";
  const chat = selectedChat();
  if (view.selectedChatId && !chat) return "This chat was deleted or is still loading.";
  if (chat?.archived) return "Unarchive this thread before sending another message.";
  if (chat && catalog.saving[chat.id]) return "Saving chat settings…";
  if (openCloud && !chat) return "This chat is still loading.";
  if (!chat && resolve().noAgents) return "No agents available";
  return null;
}

export function runWorkspaceCommand(command: WorkspaceCommand, openModelPicker: () => void) {
  switch (command) {
    case "model": return openModelPicker();
    case "new": return openChat(null);
    case "settings": return navigate({ kind: "settings" });
    case "diff": return setView(draft => { draft["rightPanel"] = "changes"; });
    case "files": return setView(draft => { draft["rightPanel"] = "files"; });
    case "terminal": return openPanel("terminal");
    case "stop": return void interrupt();
  }
}

/** Enter, the send key, or Alt+Enter. `steer` delivers a busy-chat message into the live turn. */
export async function submit(options: { steer?: boolean; openModelPicker: () => void }) {
  const key = draftKey();
  const draft = snapshotDraft(key);
  const command = workspaceCommandFor(draft.text, !!view.selectedChatId);
  if (command && !draft.annotations?.length && attachmentsFor(key).length === 0) {
    clearDraft(key);
    return runWorkspaceCommand(command, options.openModelPicker);
  }
  if (!hasContent(key)) return;
  const blocked = sendBlocked();
  if (blocked) {
    if (blocked !== "Sending…" && blocked !== "Uploading image…") fail(key, blocked);
    return;
  }
  if (attachmentsFor(key).some((a) => a.error && !a.expired)) return fail(key, "Remove the attachments that failed to upload before sending.");
  if (storeKeysFirst(key, () => void submit(options))) return;
  return send(key, draft, !!options.steer);
}

function send(key: string, draft: Draft, steer: boolean) {
  if (openCloud) return sendToCloud(key, draft);
  if (runLive()) return queueMessage(key, draft, steer);
  return run(key, draft);
}

/** Send a message someone agreed to outside the composer. What is being typed there stays. Throws when it isn't sent. */
export async function sendText(chatId: string, text: string, steer = false) {
  const blocked = view.selectedChatId === chatId ? sendBlocked() : "This chat is no longer open.";
  if (blocked) throw new Error(blocked);
  const key = `aside:${uuid()}`;
  await send(key, { text, mentions: [], skills: [] }, steer);
  // A message that couldn't be sent has a failure, or is back in its draft.
  const failure = composer.failure?.key === key ? composer.failure : null;
  if (!failure && !draftFor(key).text) return;
  const problem = failure?.message ?? "Send failed";
  clearDraft(key);
  clearFailure();
  throw new Error(problem);
}

/** What the open cloud chat runs with. */
function cloudSelection(chatId: string) {
  const r = resolve();
  const config = chatConfig(r);
  return runSelection(config && { ...config, ...cloudPayer(chatId, config.harness, config.model ?? "") }, r.model);
}
/** In a cloud chat: starts a turn, joins the running one, or waits for the next when it carries files or new settings. */
function sendToCloud(key: string, draft: Draft) {
  const chat = selectedChat();
  if (!chat) return;
  const r = resolve();
  const selection = cloudSelection(chat.id);
  if (!selection) return fail(key, "Choose a model for this chat first.");
  const running = runSelection(chat.config);
  const steers = r.harnessInfo?.supportsSteering === true && r.harnessInfo.steeringMode === "step-boundary";
  const changed = !steers || !running || !steersInto(selection, running, r.model ? [r.model] : []);
  const files = takeAttachments(key).filter(f => !f.expired);
  // On the computer already, in the cloud already, or still here: only the last go up with the message.
  const paths = files.filter(f => f.path !== AWAITING_CHAT).map(f => f.path!);
  const here = files.filter(f => f.path === AWAITING_CHAT && !f.asset);
  const assets = files.flatMap(f => (f.asset ? [f.asset] : []));
  const body = canonicalText(draft);
  clearDraft(key);
  clearFailure();
  const messageId = uuid();
  for (const f of here) void saveAttachment({ id: f.id, key: fileKey(messageId), name: f.name, mime: f.mime, size: f.size, file: f.file, savedAt: f.savedAt ?? Date.now() });
  sent.set(messageId, files);
  if (sent.size > 16) sent.delete(sent.keys().next().value!);
  sendCloudMessage({
    messageId, conversation: chat.id, createdAt: Date.now(), content: contentOf(body.trim() ? body : attachmentOnlyText(files.map(f => f.path === AWAITING_CHAT ? f.name : f.path!)), paths, assets),
    settings: selection, intent: sendIntent(runLive(chat.id), files.length, changed, !!coordinatorOf(chat.id)), draft, files: here.map(f => f.id),
  }, here);
}
/** The files of messages sent from this page, with their previews, for a message that comes back. */
const sent = new Map<string, Attachment[]>();
/**
 * Puts a message the cloud didn't take back in the composer, once. Text typed meanwhile stays, below it. Its files come
 * with it: the ones the cloud holds are named again by the next message, the others are uploaded with it.
 */
async function restoreMessage(row: Row, why: string) {
  const chatId = row.conversation;
  // Asked for before anything else: the outbox drops its copies once the message is handed back.
  const stored = sent.get(row.messageId) ?? loadAttachments().then(all => all.filter(file => file.key === fileKey(row.messageId)).map((file): Attachment => ({ ...file, preview: filePreviewUrl(file.file), path: AWAITING_CHAT })));
  sent.delete(row.messageId);
  const draft = (row.draft as Draft | null) ?? { text: row.content.text, mentions: [], skills: [] };
  const typed = draftFor(chatId).text.trim() ? besides(snapshotDraft(chatId), draft.keys ?? []) : null;
  // The page died after the draft was written and before the row was dropped.
  if (!typed?.text.includes(draft.text) || !draft.text) setDraft(chatId, typed ? { ...draft, text: `${draft.text}\n\n${typed.text}`, mentions: [...draft.mentions, ...typed.mentions], skills: [...draft.skills, ...typed.skills], keys: [...(draft.keys ?? []), ...typed.keys] } : draft);
  const quoted = why && `${why} Reference: ${await referenceOf(row.messageId)}`;
  if (quoted) fail(chatId, quoted);
  const known = new Set<unknown>(attachmentsFor(chatId).map(file => file.asset?.assetId ?? file.id));
  restoreAttachments(chatId, filesBack(row.content.attachments.filter(asset => !known.has(asset.assetId)), await stored, AWAITING_CHAT, row.missing || why.includes("(file-missing)") ? quoted : null, row.missing));
}
startMessages((row, why) => void restoreMessage(row, why));

async function queueMessage(key: string, draft: Draft, steer: boolean) {
  const chat = selectedChat();
  if (!chat) return;
  const files = takeAttachments(key);
  clearDraft(key);
  clearFailure();
  setComposer(draft => { draft["sending"] = true; });
  try {
    const paths = await placeFiles(files, chat.deviceId);
    const body = canonicalText(draft);
    const text = body.trim() ? body : attachmentOnlyText(paths);
    const reply = await rpc.call<{ id?: string }>(M.QUEUE_MESSAGE, chatRequest(chat.id, { text, attachments: paths, holdForTurnEnd: true }));
    if (steer && paths.length === 0 && reply?.id) await queueAction("steer", chat.id, reply.id);
  } catch (error) {
    setDraft(key, draft);
    restoreAttachments(key, files);
    fail(key, error instanceof RpcError && error.outcomeUnknown ? error.message : `Send failed: ${errorText(error)}`);
  } finally {
    setComposer(draft => { draft["sending"] = false; });
  }
}

interface Turn {
  chatId: string;
  device: string | null;
  cwd: string;
  messageId: string;
  prompt: string;
  attachments?: string[];
  transfers?: { uploadId?: string; fileName: string }[];
}

/** Gives the chat's computer a turn to run. */
const queueRun = ({ chatId, device, messageId, prompt, cwd, attachments = [], transfers = [] }: Turn, config: NonNullable<ReturnType<typeof chatConfig>>) =>
  rpc.call(M.QUEUE_COMMAND, {
    chatId,
    targetDeviceId: device,
    command: {
      kind: "run",
      messageId,
      request: {
        prompt,
        harness: config.harness,
        model: config.model,
        reasoning: config.reasoning,
        modelOptions: pref("promptSuggestions")
          ? { ...config.modelOptions, zusePromptSuggestions: true }
          : config.modelOptions,
        cwd,
        sandbox: config.sandbox,
        plan: config.plan,
        autoApprove: config.sandbox === "danger-full-access",
        resume: null,
        attachments,
      },
    },
    ...(transfers.length ? { transfers } : {}),
  });

/** Compacts the open chat. What is written in the composer stays there. */
export async function compactChat() {
  const chat = selectedChat();
  const config = chatConfig(resolve());
  if (!chat || !config || sendBlocked()) return;
  clearFailure();
  setComposer(draft => { draft["sending"] = true; });
  try {
    await queueRun({ chatId: chat.id, device: chat.deviceId, cwd: chat.cwd ?? ".", messageId: uuid(), prompt: "/compact" }, config);
  } catch (error) {
    fail(chat.id, error instanceof RpcError && error.outcomeUnknown ? error.message : `Send failed: ${errorText(error)}`);
  } finally {
    setComposer(draft => { draft["sending"] = false; });
  }
}

async function run(key: string, draft: Draft) {
  const existing = selectedChat();
  // Never turn a send meant for a vanished chat into a new project-less chat.
  if (view.selectedChatId && !existing) return fail(key, "This chat was deleted or is still loading.");
  const r = resolve();
  const config = chatConfig(r);
  if (!config) return fail(key, "Set up an agent in Settings first.");
  const space = existing ? undefined : draftSpace();
  const device = existing?.deviceId ?? targetDeviceId() ?? state.localDeviceId;
  const chatId = existing?.id ?? uuid();
  const messageId = uuid();
  const files = takeAttachments(key);
  clearDraft(key);
  clearFailure();
  setComposer(draft => { draft["sending"] = true; });
  let created = false;
  try {
    // Remote hosts receive staged bytes from the local engine after the command is queued.
    const remote = !isLocal(device);
    const paths = files.map((f) => (remote ? `pending://${f.uploadId}/${f.name}` : f.path!));
    const transfers = remote ? files.map((f) => ({ uploadId: f.uploadId, fileName: f.name })) : [];
    let cwd = existing?.cwd ?? ".";
    if (!existing) {
      cwd = space?.path ?? (supportsScratch(device) ? scratchCwd(chatId) : "~");
      await rpc.call(M.MUTATE, {
        op: "createChat",
        chatId,
        ...(space ? { spaceId: space.id } : { deviceId: device, cwd }),
        config,
      });
      created = true;
      setCatalog(draft => { Object.assign(draft["draft"]!, { harness: undefined, model: undefined, reasoning: undefined, plan: false }); });
      openChat(chatId);
      setRevealChatId(chatId);
    }
    const prompt = withAttachments(canonicalText(draft), paths);
    await queueRun({ chatId, device, cwd, messageId, prompt, attachments: paths, transfers }, config);
  } catch (error) {
    const unknown = error instanceof RpcError && error.outcomeUnknown;
    if (created && !unknown) {
      void rpc.call(M.MUTATE, { op: "deleteChat", chatId }).catch(() => {});
      if (view.selectedChatId === chatId) openChat(null);
    }
    // A created chat whose first message may have landed is the screen being shown: park the text there, beside the warning.
    const restoreKey = created ? (unknown ? chatId : "") : key;
    setDraft(restoreKey, draft);
    restoreAttachments(restoreKey, files);
    fail(restoreKey, unknown ? errorText(error) : `Send failed: ${errorText(error)}`);
  } finally {
    setComposer(draft => { draft["sending"] = false; });
  }
}

createRoot(() => {
  createEffect(() => state.connection.kind === "connected" && state.workspaceSynced, (ready) => {
    if (!ready || restoreStarted) return;
    restoreStarted = true;
    void restoreStaged();
  });
  // Files staged for a cloud chat go to this computer when the chat will run here after all.
  createEffect(() => !cloudTarget() && state.connection.kind === "connected" && attachmentsFor("").some(row => row.path === AWAITING_CHAT), here => {
    if (here) for (const row of attachmentsFor("").filter(row => row.path === AWAITING_CHAT)) { updateAttachment("", row.id, { path: undefined }); startStageUpload("", row); }
  });
  // A chat deleted elsewhere takes its staged files with it. The open chat is handled below: it hands its files on.
  createEffect(() => (state.workspaceSynced ? Object.keys(composer.attachments).filter((key) => slotChat(key) && !state.chats[slotChat(key)] && slotChat(key) !== view.selectedChatId) : []), (gone) => {
    for (const key of gone) for (const row of attachmentsFor(key)) removeAttachment(key, row.id);
  });
  // The open chat was deleted elsewhere and core moved to the new-chat canvas: carry its draft along.
  createEffect(() => view.selectedChatId, (next, prev) => {
    if (next !== null || !prev || state.chats[prev] || !state.workspaceSynced) return;
    if (!hasContent(prev) || hasContent("")) return;
    setDraft("", snapshotDraft(prev));
    restoreAttachments("", takeAttachments(prev));
    clearDraft(prev);
  });
  // "Engine not connected" is stale the moment the engine is back.
  createEffect(() => state.connection.kind === "connected" && composer.failure?.message === "Engine not connected", (clear) => {
    if (clear) clearFailure();
  });
});

/** A Stop lasts until it is answered: whatever runs then has a Stop of its own. */
export async function interrupt(chatId: string | null = view.selectedChatId) {
  if (!chatId || composer.interrupting[chatId]) return;
  setComposer(draft => { draft["interrupting"]![chatId] = true; });
  try {
    if (openCloud) await stopTurn(chatId);
    else await rpc.call(M.QUEUE_COMMAND, chatRequest(chatId, { command: { kind: "interrupt" } }), { timeoutMs: STOP_ANSWER_MS });
  } catch (error) {
    fail(chatId, `Stop failed: ${errorText(error)}`);
  } finally {
    setComposer(draft => { draft["interrupting"]![chatId] = false; });
  }
}

/** `steer` puts the message into the running turn, or next: nothing here stops a turn. */
export type QueueAction = "remove" | "steer" | "move";
const QUEUE_METHODS: Record<QueueAction, string> = {
  remove: M.REMOVE_QUEUED_MESSAGE,
  steer: M.STEER_QUEUED_MESSAGE_NOW,
  move: M.MOVE_QUEUED_MESSAGE,
};
const QUEUE_FAILURES: Record<QueueAction, string> = {
  remove: "Couldn't remove the message",
  steer: "Couldn't send that message",
  move: "Couldn't reorder the queue",
};

export async function queueAction(action: QueueAction, chatId: string, id: string, toIndex?: number) {
  try {
    if (openCloud) {
      const messageId = queuedMessages(chatId).find(row => row.id === id)?.messageId;
      if (!messageId) return fail(chatId, "That message had already left the queue");
      return await (action === "remove" ? remove(chatId, messageId) : act(chatId, messageId, action === "move" ? { verb: "move", toIndex: queuePlace(conversation(chatId).records, toIndex!) } : { verb: "join-turn" }));
    }
    const row = (state.queue[chatId] as { id?: string; revision?: number }[] | undefined)?.find(row => row.id === id);
    const reply = await rpc.call<Record<string, unknown>>(QUEUE_METHODS[action], chatRequest(chatId, { id, ...rowRevision(row), ...(toIndex === undefined ? {} : { toIndex }) }));
    const confirmed = reply?.[action === "move" ? "changed" : action === "remove" ? "removed" : "sent"];
    if (confirmed === false && action !== "move") fail(chatId, action === "remove" ? "That message had already left the queue" : QUEUE_FAILURES[action]);
  } catch (error) {
    fail(chatId, openCloud ? errorText(error) : `${QUEUE_FAILURES[action]}: ${errorText(error)}`);
  }
}

/** The text of the newest prompt for another attempt; null when a person didn't write that one. */
export function lastPrompt(): string | null {
  const messages = state.transcript?.messages ?? [];
  for (let i = messages.length - 1; i >= 0; i--) {
    const entry = messages[i]!;
    if (entry.role !== "user") continue;
    const text = typedText(entry);
    return text?.trim() ? text : null;
  }
  return null;
}

export async function retry(prompt: string) {
  const key = draftKey();
  setDraft(key, { text: prompt.replace(/\n\nAttached images \(local files[^\n]*\):\n[\s\S]*$/, ""), mentions: [], skills: [], keys: [] });
  // Submit reads the committed composer draft.
  await Promise.resolve();
  await submit({ openModelPicker: () => {} });
}
