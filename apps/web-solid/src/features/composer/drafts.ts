import { rememberSidebarUndo } from "@/features/sidebar/undo";
import { preferencesToken } from "@/features/sidebar/pins";
import { frameId } from "@/features/connection/multi/model";
// Composer-local state: drafts per chat (persisted), staged attachments, failures and in-flight work.

// Composer-local state: drafts per chat (persisted), staged attachments, failures and in-flight work.
import { view } from "@/core/view";
import { releaseImageUrl } from "@/ui/imageUrl";
import { createStore, snapshot as snapshotStore } from "solid-js";
import { uuid } from "@/core/util";
import type { DraftAnnotation } from "./annotations";
import { deleteAttachment, deleteAttachments, saveAttachment } from "./attachmentStore";
import type { Skill } from "./completion";

/** A completed `@` pick, kept so the visible `@path` becomes a canonical file link at send. */
export interface Mention { token: string; path: string; isDir: boolean }
export interface SkillPick { token: string; skill: Skill }
/** A pasted key. Its value is in this page's memory under `id` (pastedKeys.ts): this record is stored, the value never is. */
export interface PastedKey { token: string; name: string; id: string }

export interface Draft {
  annotations?: DraftAnnotation[];
  text: string;
  mentions: Mention[];
  skills: SkillPick[];
  keys?: PastedKey[];
}

export interface Attachment {
  id: string;
  name: string;
  mime: string;
  size: number;
  file: File;
  preview?: string;
  /** Committed on the connected engine. */
  uploadId?: string;
  path?: string;
  /** The cloud holds it already, from a message that came back: the next message names it and nothing is uploaded. */
  asset?: Record<string, unknown>;
  error?: string;
  /** Nobody has the file any more, as `error` says: it stays to be seen and the next message leaves it out. */
  expired?: boolean;
  /** When the file was first staged. A restored file keeps it, so a reload does not extend the expiry. */
  savedAt?: number;
}

const DRAFTS = "zuse.web.composer.drafts.v1" + (frameId() ? `:computer:${frameId()}` : "");
const emptyDraft = (): Draft => ({ text: "", mentions: [], skills: [], keys: [] });

function loadDrafts(): Record<string, Draft> {
  try {
    const raw = localStorage.getItem(DRAFTS);
    return raw ? (JSON.parse(raw) as Record<string, Draft>) : {};
  } catch {
    return {};
  }
}

interface ComposerState {
  drafts: Record<string, Draft>;
  attachments: Record<string, Attachment[]>;
  failure: { key: string; message: string } | null;
  interrupting: Record<string, boolean>;
  sending: boolean;
  dismissedErrors: Record<string, string>;
}

const [composer, setComposer] = createStore<ComposerState>({
  drafts: loadDrafts(),
  attachments: {},
  failure: null,
  interrupting: {},
  sending: false,
  dismissedErrors: {},
});
export { composer,setComposer };

// Tabs share one storage key, so each tab writes only the drafts it changed and merges the others' changes.
const touched = new Set<string>();
// A queue edit borrows the composer: storage keeps the user's own draft so a reload never turns queued text into a plain draft.
const held = new Map<string, Draft>();
let saveTimer: ReturnType<typeof setTimeout> | undefined;
function persist(key: string) {
  touched.add(key);
  clearTimeout(saveTimer);
  saveTimer = setTimeout(flush, 250);
}
function flush() {
  clearTimeout(saveTimer);
  if (!touched.size) return;
  const stored = loadDrafts();
  for (const key of touched) {
    const draft = held.get(key) ?? composer.drafts[key];
    if (draft && (draft.text.trim() || draft.annotations?.length)) stored[key] = snapshotStore(draft);
    else delete stored[key];
  }
  touched.clear();
  try {
    localStorage.setItem(DRAFTS, JSON.stringify(stored));
  } catch {
    // Private windows may refuse storage; drafts then last for the tab.
  }
}
window.addEventListener("pagehide", flush);
window.addEventListener("storage", (event) => {
  if (event.key !== DRAFTS) return;
  let incoming: Record<string, Draft> = {};
  try {
    incoming = event.newValue ? (JSON.parse(event.newValue) as Record<string, Draft>) : {};
  } catch {
    return;
  }
  const editing = view.selectedChatId ?? "";
  (() => {
    for (const key of new Set([...Object.keys(incoming), ...Object.keys(composer.drafts)])) {
      if (key === editing || touched.has(key)) continue;
      const next = incoming[key];
      if (next) {
        if (JSON.stringify(snapshotStore(composer.drafts[key])) !== JSON.stringify(next)) setComposer(draft => { draft["drafts"]![key] = next; });
      } else if (composer.drafts[key]?.text.trim() || composer.drafts[key]?.annotations?.length) setComposer(draft => { draft["drafts"]![key] = emptyDraft(); });
    }
  })();
});

export const draftFor = (key: string): Draft => composer.drafts[key] ?? emptyDraft();
/** A detached copy: store setters merge into the live draft, so anything kept across a clear must copy. */
export const snapshotDraft = (key: string): Draft => structuredClone({ annotations: [], ...snapshotStore(draftFor(key)) });

const draftVersions = new Map<string, number>();
export function setDraft(key: string, draft: Partial<Draft>) {
  draftVersions.set(key, (draftVersions.get(key) ?? 0) + 1);
  setComposer(state => { state.drafts[key] = { ...(state.drafts[key] ?? emptyDraft()), ...draft }; });
  persist(key);
}

/** Persist `draft` for `key` instead of the live composer text until called with null. */
export function holdPersistedDraft(key: string, draft: Draft | null) {
  if (draft) held.set(key, structuredClone(draft));
  else held.delete(key);
  persist(key);
  flush();
}

export function addDraftAnnotation(key: string, value: Omit<DraftAnnotation, "id">) {
  setDraft(key, { annotations: [...(draftFor(key).annotations ?? []), { ...value, id: uuid() }] });
  focusComposer();
}

export function removeDraftAnnotation(key: string, id: string) {
  setDraft(key, { annotations: (draftFor(key).annotations ?? []).filter(item => item.id !== id) });
}

export function clearDraft(key: string) {
  draftVersions.set(key, (draftVersions.get(key) ?? 0) + 1);
  setComposer(draft => { draft["drafts"]![key] = emptyDraft(); });
  persist(key);
}

export function discardDraft(key: string) {
  const saved = snapshotDraft(key);
  if (!saved.text.trim() && !saved.annotations?.length) return;
  const token = preferencesToken();
  clearDraft(key);
  const version = draftVersions.get(key);
  // eslint-disable-next-line solid/reactivity -- Undo reads the latest draft when the user invokes it.
  rememberSidebarUndo("Draft cleared", () => {
    if (!draftFor(key).text && !draftFor(key).annotations?.length) { setDraft(key, saved); focusComposer(); }
  }, () => token === preferencesToken() && draftVersions.get(key) === version);
}

export const attachmentsFor = (key: string) => composer.attachments[key] ?? [];

/** Keep the reload copy of a staged file; it lives until the file is removed, sent or expired. */
function storeAttachment(key: string, a: Attachment) {
  if (a.error) return;
  void saveAttachment({ id: a.id, key, name: a.name, mime: a.mime, size: a.size, file: a.file, uploadId: a.uploadId, path: a.path, asset: a.asset, savedAt: a.savedAt! });
}

export function addAttachment(key: string, attachment: Attachment) {
  attachment = { ...attachment, savedAt: attachment.savedAt ?? Date.now() };
  storeAttachment(key, attachment);
  setComposer(draft => { draft["attachments"]![key] = ((list) => [...(list ?? []), attachment])(draft["attachments"]![key]); });
}
export function updateAttachment(key: string, id: string, patch: Partial<Attachment>) {
  const index = attachmentsFor(key).findIndex((a) => a.id === id);
  if (index < 0) return;
  setComposer(draft => { Object.assign(draft.attachments[key]![index]!, patch); });
  // The stored copy learns where the engine keeps the file once the upload finishes.
  // Store writes are batched, so the row is read before the patch and merged by hand.
  if (patch.path) storeAttachment(key, { ...snapshotStore(attachmentsFor(key)[index]!), ...patch });
}
export function removeAttachment(key: string, id: string) {
  const row = attachmentsFor(key).find((a) => a.id === id);
  releaseImageUrl(row?.preview);
  void deleteAttachment(id);
  setComposer(draft => { draft["attachments"]![key] = ((list) => (list ?? []).filter((a) => a.id !== id))(draft["attachments"]![key]); });
}
export function takeAttachments(key: string): Attachment[] {
  const list = [...snapshotStore(attachmentsFor(key))];
  void deleteAttachments(key);
  setComposer(draft => { draft["attachments"]![key] = []; });
  return list;
}
export function restoreAttachments(key: string, list: Attachment[]) {
  for (const a of list) storeAttachment(key, a);
  setComposer(draft => { draft["attachments"]![key] = ((current) => [...list, ...(current ?? []).filter((a) => !list.some((b) => b.id === a.id))])(draft["attachments"]![key]); });
}

export function fail(key: string, message: string) {
  setComposer(draft => { draft["failure"] = { key, message }; });
}
export function clearFailure() {
  setComposer(draft => { draft["failure"] = null; });
}

/** Put the caret back in the prompt after a tray, menu or landing choice. */
export const focusComposer = () => queueMicrotask(() => document.querySelector<HTMLTextAreaElement>(".cmp-input")?.focus());
