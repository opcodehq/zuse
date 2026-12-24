// File tree and open-file state per chat. The engine owns the files; this is the projection
// the Files surface reads, plus the save/conflict/reconnect protocol from crates/viewport/src/workspace.rs.

// File tree and open-file state per chat. The engine owns the files; this is the projection
// the Files surface reads, plus the save/conflict/reconnect protocol from crates/viewport/src/workspace.rs.
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { RpcError } from "@/core/rpc";
import { state } from "@/core/store";
import { createStore, flush, reconcile } from "solid-js";
import { errorText, openPanel } from "../store";
import type { WorkspaceDirectoryPage, WorkspaceEntry, WorkspaceFileChanges, WorkspaceFileText, WriteOutcome } from "../types";

export interface DirState {
  entries: WorkspaceEntry[];
  loading: boolean;
  error: string | null;
  nextCursor: string | null;
  truncated: boolean;
}

export type Conflict =
  | { kind: "changed" | "deleted" | "replaced" | "notRegularFile"; message: string }
  | { kind: "external"; message: string };

export interface OpenFile {
  path: string;
  /** The last read or saved snapshot; edits are compared against its text. */
  file: WorkspaceFileText | null;
  loading: boolean;
  error: string | null;
  saving: boolean;
  /** Set while a reconnect or uncertain save is being verified against the engine. */
  verifying: boolean;
  conflict: Conflict | null;
  /** The engine reported the file changed while it had unsaved edits. */
  dirty: boolean;
  /** Unsaved editor text, kept here so edits survive the editor unmounting (chat switch, hidden panel). */
  draftText?: string | null;
}

interface ChatFiles {
  dirs: Record<string, DirState>;
  expanded: Record<string, boolean>;
  selected: string | null;
  checkoutId: string | null;
  open: OpenFile | null;
  /** The folder this was listed from. */
  cwd?: string | null;
}

const [files, setFiles] = createStore<Record<string, ChatFiles>>({});
export { files };

/** A file another surface asked the Files panel to open. */
const [pending, setPending] = createStore<{ path: string | null; line: number | null; directory: boolean; seq: number }>({ path: null, line: null, directory: false, seq: 0 });
export { pending };

export function openFileInPanel(path: string, target: { line?: number; directory?: boolean } = {}) {
  setPending(draft => { Object.assign(draft, { path, line: target.line ?? null, directory: !!target.directory, seq: pending.seq + 1 }); });
  openPanel("files");
}
export function takePending() {
  const request = { path: pending.path, line: pending.line, directory: pending.directory };
  setPending(draft => { draft["path"] = null; draft["line"] = null; draft["directory"] = false; });
  return request;
}

function chatFiles(chatId: string): ChatFiles {
  const current = files[chatId];
  if (current) return current;
  const initial: ChatFiles = { dirs: {}, expanded: {}, selected: null, checkoutId: null, open: null };
  setFiles(draft => { draft[chatId] ??= initial; });
  return initial;
}

function target(chatId: string) {
  return { chatId, targetDeviceId: state.chats[chatId]?.deviceId ?? null };
}

/** Folders being listed, and what was asked of each meanwhile: read it again, load its next page. */
const listings = new Map<string, { again: boolean; more: boolean }>();

/**
 * List one directory, replacing its entries, or appending the next page. A folder that is already listed reloads
 * behind its rows: nothing changes on screen until the new listing is here.
 */
export function loadDirectory(chatId: string, directory: string, more = false) {
  const current = chatFiles(chatId).dirs[directory];
  const key = `${chatId}\n${directory}`;
  const running = listings.get(key);
  if (running) {
    running[more ? "more" : "again"] = true;
    return;
  }
  const listing = { again: false, more: false };
  listings.set(key, listing);
  const reload = !!current && !current.error && !more;
  const shown = current?.entries.length ?? 0;
  if (!reload) setFiles(draft => { draft[chatId]!["dirs"]![directory] = ((prev) => ({ entries: prev?.entries ?? [], nextCursor: prev?.nextCursor ?? null, truncated: prev?.truncated ?? false, loading: true, error: null }))(draft[chatId]!["dirs"]![directory]); });
  const read = async () => {
    const list = (cursor?: string | null) => rpc.call<WorkspaceDirectoryPage>(M.LIST_WORKSPACE_DIRECTORY, { ...target(chatId), directory, ...(cursor ? { cursor } : {}) });
    let page = await list(more ? current?.nextCursor : null);
    let entries = more ? [...(files[chatId]?.dirs[directory]?.entries ?? []), ...page.entries] : page.entries;
    // Keep as many pages as were open.
    while (reload && page.nextCursor && entries.length < shown) {
      page = await list(page.nextCursor);
      entries = [...entries, ...page.entries];
    }
    return { page, entries };
  };
  // A folder can change between two pages, or be gone until its parent's listing says so. Retry before saying anything.
  const attempt = (waits: number[]): ReturnType<typeof read> =>
    read().catch((error) => {
      const [wait, ...rest] = waits;
      if (wait === undefined) throw error;
      return new Promise((resolve) => setTimeout(resolve, wait)).then(() => attempt(rest));
    });
  const settle = (update: () => void) => {
    // The chat moved to another folder meanwhile.
    if (listings.get(key) !== listing) return;
    listings.delete(key);
    update();
    flush();
    if (listing.again) loadDirectory(chatId, directory);
    if (listing.more && files[chatId]?.dirs[directory]?.nextCursor) loadDirectory(chatId, directory, true);
  };
  attempt(reload ? [250, 500, 1000] : []).then(
    ({ page, entries }) =>
      settle(() => {
        if (page.checkoutId) setFiles(draft => { draft[chatId]!["checkoutId"] = page.checkoutId!; });
        setFiles(draft => { { const next = { entries: sortEntries(entries), loading: false, error: null, nextCursor: page.nextCursor ?? null, truncated: page.truncated }; if (draft[chatId]!["dirs"]![directory] == null) draft[chatId]!["dirs"]![directory] = next; else reconcile(next, "path")(draft[chatId]!["dirs"]![directory]); } });
      }),
    (error) => settle(() => {
      // The folder changed under this cursor. The reload brings a new one, and the page after it.
      if (more && listing.again) listing.more = true;
      else setFiles(draft => { draft[chatId]!["dirs"]![directory] = ((prev) => ({ ...prev!, loading: false, error: errorText(error, "Couldn't list this folder.") }))(draft[chatId]!["dirs"]![directory]); });
    }),
  );
}

function sortEntries(entries: WorkspaceEntry[]) {
  return [...entries].sort((a, b) => {
    const dirA = a.kind === "directory" ? 0 : 1;
    const dirB = b.kind === "directory" ? 0 : 1;
    return dirA - dirB || a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: "base" });
  });
}

export function toggleDirectory(chatId: string, path: string, open?: boolean) {
  const next = open ?? !chatFiles(chatId).expanded[path];
  setFiles(draft => { draft[chatId]!["expanded"]![path] = next; });
  if (next && !chatFiles(chatId).dirs[path]) loadDirectory(chatId, path);
}

export function selectPath(chatId: string, path: string | null) {
  chatFiles(chatId);
  setFiles(draft => { draft[chatId]!["selected"] = path; });
}

/** Expand every ancestor of `path` so it shows in the tree. */
export function reveal(chatId: string, path: string) {
  const parts = path.split("/");
  for (let i = 1; i < parts.length; i++) toggleDirectory(chatId, parts.slice(0, i).join("/"), true);
  selectPath(chatId, path);
}

/** Apply a WatchWorkspaceFiles frame: reload affected folders already listed. */
export function applyFileChanges(chatId: string, frame: WorkspaceFileChanges, isDirty: () => boolean) {
  const tree = files[chatId];
  if (!tree) return;
  const reload = new Set<string>();
  if (frame.resyncRequired) {
    for (const dir of Object.keys(tree.dirs)) reload.add(dir);
  }
  for (const change of frame.changes) {
    for (const path of [change.path, change.oldPath].filter((p): p is string => !!p)) {
      const parent = path.includes("/") ? path.slice(0, path.lastIndexOf("/")) : "";
      if (tree.dirs[parent]) reload.add(parent);
    }
  }
  for (const dir of reload) loadDirectory(chatId, dir);
  const open = tree.open;
  if (!open?.file || open.saving) return;
  const touched = frame.resyncRequired || frame.changes.some((c) => c.path === open.path || c.oldPath === open.path);
  if (!touched) return;
  if (isDirty()) {
    // Confirm the engine copy really changed before warning; our own save also emits a change.
    verifyOpenFile(chatId, isDirty, "external");
  } else rereadFile(chatId, open.path, isDirty);
}

const sameSnapshot = (a: WorkspaceFileText, b: WorkspaceFileText) =>
  a.checkoutId === b.checkoutId && a.contentHash === b.contentHash && a.size === b.size && a.readOnlyReason === b.readOnlyReason && (!!a.contentHash || a.modifiedAt === b.modifiedAt);

/** Read the open file again after a change on disk. The editor updates only if the contents differ. */
function rereadFile(chatId: string, path: string, isDirty: () => boolean) {
  const settle = (update: (open: OpenFile) => void) => setFiles(draft => {
    const open = draft[chatId]?.open;
    if (open?.path === path && open.file && !open.saving && !open.verifying) update(open);
  });
  rpc.call<WorkspaceFileText>(M.READ_WORKSPACE_FILE, { ...target(chatId), path }).then(
    (fresh) => {
      if (isDirty()) return verifyOpenFile(chatId, isDirty, "external");
      settle((open) => {
        open.error = null;
        open.conflict = null;
        if (!sameSnapshot(open.file!, fresh)) open.file = fresh;
      });
    },
    (error) => settle((open) => { open.error = errorText(error, "Couldn't open this file."); }),
  );
}

/** Read a file into the editor. Refuses while a save or verification is in flight. */
export function readFile(chatId: string, path: string) {
  const tree = chatFiles(chatId);
  if (tree.open?.saving || tree.open?.verifying) return;
  setFiles(draft => {
    draft[chatId]!["open"] = {
      path,
      file: tree.open?.path === path ? tree.open.file : null,
      loading: true,
      error: null,
      saving: false,
      verifying: false,
      conflict: null,
      dirty: false,
    };
  });
  setFiles(draft => { draft[chatId]!["selected"] = path; });
  rpc.call<WorkspaceFileText>(M.READ_WORKSPACE_FILE, { ...target(chatId), path }).then(
    (file) => {
      if (files[chatId]?.open?.path !== path) return;
      setFiles(draft => { draft[chatId]!["open"] = ((prev) => ({ ...prev!, file, loading: false, error: null }))(draft[chatId]!["open"]); });
    },
    (error) => {
      if (files[chatId]?.open?.path !== path) return;
      setFiles(draft => { draft[chatId]!["open"] = ((prev) => ({ ...prev!, loading: false, error: errorText(error, "Couldn't open this file.") }))(draft[chatId]!["open"]); });
    },
  );
}

/** Record the editor's unsaved text for the open file, or `null` once it matches the snapshot. */
export function setFileDraft(chatId: string, path: string, text: string | null) {
  const open = files[chatId]?.open;
  if (open?.path !== path || (open.draftText ?? null) === text) return;
  setFiles(draft => { draft[chatId]!["open"]!["draftText"] = text; });
}

export const hasUnsavedFiles = () => Object.values(files).some((tree) => tree.open?.draftText != null);

window.addEventListener("beforeunload", (event) => {
  if (hasUnsavedFiles()) event.preventDefault();
});

export function closeFile(chatId: string) {
  setFiles(draft => { draft[chatId]!["open"] = null; });
}

export function canSave(open: OpenFile | null | undefined) {
  return !!open?.file && !open.saving && !open.verifying && !open.file.readOnlyReason && !open.file.truncated && typeof open.file.text === "string" && !!open.file.contentHash;
}

/** Save the editor text against the snapshot it was read from. Conflicts never overwrite silently. */
export function saveFile(chatId: string, text: string, force = false): Promise<void> {
  const open = files[chatId]?.open;
  if (!open?.file || !canSave(open)) return Promise.resolve();
  if (open.conflict && !force) return Promise.resolve();
  const file = open.file;
  const path = open.path;
  setFiles(draft => { draft[chatId]!["open"] = ((prev) => ({ ...prev!, saving: true, error: null }))(draft[chatId]!["open"]); });
  return rpc
    .call<WriteOutcome>(M.WRITE_WORKSPACE_FILE, {
      ...target(chatId),
      path,
      text,
      expectedCheckoutId: file.checkoutId,
      expectedContentHash: file.contentHash,
      encoding: file.encoding === "utf8Bom" ? "utf8Bom" : "utf8",
      lineEnding: file.lineEnding === "crlf" ? "crlf" : "lf",
    })
    .then(
      (outcome) => {
        if (files[chatId]?.open?.path !== path) return;
        if (outcome.status === "written") {
          setFiles(draft => {
            draft[chatId]!["open"] = ((prev) => ({
              ...prev!,
              saving: false,
              conflict: null,
              file: { ...file, text, contentHash: outcome.file.contentHash, size: outcome.file.size, modifiedAt: outcome.file.modifiedAt ?? file.modifiedAt },
            }))(draft[chatId]!["open"]);
          });
        } else {
          setFiles(draft => { draft[chatId]!["open"] = ((prev) => ({ ...prev!, saving: false, conflict: { kind: outcome.reason, message: conflictMessage(outcome.reason) } }))(draft[chatId]!["open"]); });
        }
      },
      (error) => {
        if (files[chatId]?.open?.path !== path) return;
        setFiles(draft => { draft[chatId]!["open"] = ((prev) => ({ ...prev!, saving: false }))(draft[chatId]!["open"]); });
        if (error instanceof RpcError && error.outcomeUnknown) {
          // The write may have landed. Read back and compare instead of resending.
          setFiles(draft => { draft[chatId]!["open"]!["error"] = "The connection dropped during the save. Checking whether it was written…"; });
          pendingVerify.set(chatId, text);
        } else setFiles(draft => { draft[chatId]!["open"]!["error"] = errorText(error, "Couldn't save this file."); });
      },
    );
}

function conflictMessage(reason: string) {
  switch (reason) {
    case "deleted":
      return "This file was deleted on disk after you opened it.";
    case "replaced":
      return "This file was replaced on disk after you opened it.";
    case "notRegularFile":
      return "This path is no longer a regular file.";
    default:
      return "This file changed on disk after you opened it.";
  }
}

/** Texts from saves whose receipts were lost, checked after the next connection. */
const pendingVerify = new Map<string, string>();

/**
 * Re-read the open file and compare with what we hold. Used after reconnects, uncertain saves and
 * external changes: an unchanged hash keeps the edits, a matching text confirms a lost save receipt.
 */
export function verifyOpenFile(chatId: string, isDirty: () => boolean, reason: "reconnect" | "external" = "reconnect") {
  const open = files[chatId]?.open;
  if (!open?.file || open.verifying) return;
  const path = open.path;
  const held = open.file;
  const saved = pendingVerify.get(chatId);
  // A check after a change on disk stays out of sight unless it finds a conflict.
  const quiet = reason === "external";
  if (!quiet) setFiles(draft => { draft[chatId]!["open"]!["verifying"] = true; });
  rpc.call<WorkspaceFileText>(M.READ_WORKSPACE_FILE, { ...target(chatId), path }).then(
    (fresh) => {
      if (files[chatId]?.open?.path !== path) return;
      // A save that began meanwhile compares against the disk itself, and reports its own change.
      const now = files[chatId]?.open;
      if (quiet && (now?.saving || now?.verifying || now?.file?.contentHash !== held.contentHash)) return;
      pendingVerify.delete(chatId);
      setFiles(draftState => {
        const o = draftState[chatId]!["open"]!;
        if (!o) return;
        o.verifying = false;
        if (saved !== undefined) {
          o.error = null;
          if (fresh.text === saved) {
            o.file = fresh;
            return;
          }
          o.error = "The save was not written. Your edits are still here; save again.";
        }
        if (fresh.contentHash === held.contentHash && fresh.checkoutId === held.checkoutId) return;
        if (!isDirty()) {
          o.file = fresh;
          return;
        }
        o.conflict = {
          kind: reason === "external" ? "external" : "changed",
          message: reason === "external" ? "This file changed on disk while you were editing it." : "This file changed on disk while the connection was down.",
        };
      });
    },
    (error) => {
      if (files[chatId]?.open?.path !== path) return;
      const text = errorText(error);
      setFiles(draftState => {
        const o = draftState[chatId]!["open"]!;
        if (!o) return;
        o.verifying = false;
        if (/not found|no such file|does not exist/i.test(text)) o.conflict = { kind: "deleted", message: conflictMessage("deleted") };
        else o.error = `Couldn't verify the file: ${text}`;
      });
    },
  );
}

/** Take the engine's copy for a conflicted file, keeping the user's text for an explicit overwrite. */
export function refreshBaseline(chatId: string): Promise<WorkspaceFileText | null> {
  const open = files[chatId]?.open;
  if (!open) return Promise.resolve(null);
  const path = open.path;
  return rpc.call<WorkspaceFileText>(M.READ_WORKSPACE_FILE, { ...target(chatId), path }).then(
    (fresh) => {
      if (files[chatId]?.open?.path !== path) return null;
      setFiles(draft => { draft[chatId]!["open"] = ((prev) => ({ ...prev!, file: fresh, conflict: null, error: null }))(draft[chatId]!["open"]); });
      return fresh;
    },
    (error) => {
      setFiles(draft => { draft[chatId]!["open"]!["error"] = errorText(error); });
      return null;
    },
  );
}

/** Forget what was listed when the chat's folder changes, as when its worktree is ready. The open file stays. */
export function followFolder(chatId: string, cwd: string | null) {
  const current = chatFiles(chatId);
  const moved = current.cwd !== undefined && current.cwd !== cwd;
  if (moved) for (const key of listings.keys()) if (key.startsWith(`${chatId}\n`)) listings.delete(key);
  setFiles(draft => {
    const chat = draft[chatId]!;
    if (moved) Object.assign(chat, { dirs: {}, expanded: {}, selected: null, checkoutId: null });
    chat.cwd = cwd;
  });
  return moved;
}
