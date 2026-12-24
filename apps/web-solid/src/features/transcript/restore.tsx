// Restoring the chat's code to a reply: the reply's button, the confirmation, and the row it leaves in the transcript.
// The engine decides what is possible and what changes; this shows its answer (desktop `code_restore.rs`).
import { chatRequest } from "@/core/chat";
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import type { MessagePart } from "@/core/protocol";
import { state } from "@/core/store";
import { targetForChat } from "@/features/workspace/store";
import { plural } from "@/features/workspace/util";
import { Icon } from "@/ui/Icon";
import { Button, Dialog } from "@/ui/primitives";
import { createSignal, For, Show } from "solid-js";

type Marker = Extract<MessagePart, { kind: "codeRestored" }>;

interface Preview {
  files: { path: string; change: "restored" | "removed" | "broughtBack"; outside?: boolean }[];
  leftAlone?: string[];
  expected: string;
  confirm: boolean;
  commitsKept?: boolean;
  branchThen?: string | null;
}

interface Request {
  chatId: string;
  /** A reply, or the row of the restore to undo. */
  messageId: string;
  undo: boolean;
}

const CHANGE = { restored: "Change", removed: "Delete", broughtBack: "Add" } as const;
const [request, setRequest] = createSignal<Request | null>(null);
const [preview, setPreview] = createSignal<Preview | null>(null);
const [problem, setProblem] = createSignal<string | null>(null);
const [busy, setBusy] = createSignal(false);

/** The engine's own words, or a plain sentence when its version predates this. */
function reason(error: unknown) {
  const text = error instanceof Error ? error.message : String(error);
  return /unknown method|not supported/i.test(text) ? "This chat's device is running an older Zuse. Update it to restore code." : text;
}

const target = (r: Request) => chatRequest(r.chatId, { messageId: r.messageId });
const read = (r: Request) => rpc.call<Preview>(M.PREVIEW_CODE_RESTORE, target(r));
const show = (r: Request, found: Preview | null, error: unknown = null) => {
  setPreview(found);
  setProblem(error === null ? null : reason(error));
  setRequest(r);
};
const close = () => { if (!busy()) setRequest(null); };

/** Ask what would change and show it. Newer requests win over slower answers. */
async function open(next: Request) {
  if (busy()) return;
  show(next, null);
  try {
    const found = await read(next);
    if (request() === next) setPreview(found);
  } catch (error) {
    if (request() === next) setProblem(reason(error));
  }
}

async function apply(r: Request, found: Preview) {
  setBusy(true);
  try {
    await rpc.call(M.RESTORE_CODE, { ...target(r), expected: found.expected });
    setRequest(null);
  } catch (error) {
    show(r, null, error);
  } finally {
    setBusy(false);
  }
}

/** Undo at once while the files are as the restore left them; otherwise show what else would change. */
async function undo(r: Request) {
  setBusy(true);
  try {
    const found = await read(r);
    if (found.confirm) show(r, found);
    else await apply(r, found);
  } catch (error) {
    show(r, null, error);
  } finally {
    setBusy(false);
  }
}

/** The reply's button, after Fork. Only a Git folder has saved files. */
export function RestoreButton(props: { chatId: string; messageId: string }) {
  return (
    <Show when={targetForChat(props.chatId)?.git}>
      <button type="button" class="t-meta-btn" aria-label="Restore code" title="Restore code to this message" disabled={busy()} onClick={() => void open({ chatId: props.chatId, messageId: props.messageId, undo: false })}>
        <Icon name="restore" size={14} />
      </button>
    </Show>
  );
}

const listed = (paths: string[]) => `${paths.slice(0, 3).join(", ")}${paths.length > 3 ? ` and ${paths.length - 3} more` : ""}`;

/** Mounted once by the transcript, so scrolling the message away keeps the question open. */
export function RestoreDialog() {
  const files = () => preview()?.files ?? [];
  const title = () => (problem() ? "Couldn't restore code" : request()?.undo ? "Undo the restore?" : "Restore code to this message?");
  const description = () => {
    if (problem()) return problem()!;
    if (!preview()) return "Checking the files…";
    if (!files().length) return "There is nothing to restore.";
    const back = files().length === 1 ? "goes back" : "go back";
    return `${plural(files().length, "file")} ${back} to how ${files().length === 1 ? "it was" : "they were"} ${request()?.undo ? "before the restore" : "after this message"}. You can undo this.`;
  };
  const notes = () => {
    const found = preview();
    if (!found) return [];
    const some = found.files.length > 0;
    const outside = found.files.filter((file) => file.outside).map((file) => file.path);
    const left = found.leftAlone ?? [];
    return [
      outside.length && `Also edited outside this chat: ${listed(outside)}. Undo brings those edits back.`,
      some && found.branchThen && `The files were on ${found.branchThen} then. The current branch stays checked out.`,
      some && found.commitsKept && "Commits stay. The files show as uncommitted changes.",
      left.length && `Not touched: ${listed(left)}.`,
    ].filter((note): note is string => !!note);
  };
  const done = () => !!problem() || (!!preview() && !files().length);
  return (
    <Dialog
      open={!!request()}
      onOpenChange={(isOpen) => { if (!isOpen) close(); }}
      title={title()}
      description={description()}
      footer={
        <>
          <Button variant="ghost" disabled={busy()} onClick={close}>{done() ? "Close" : "Cancel"}</Button>
          <Show when={!done()}>
            <Button variant="primary" disabled={!preview() || busy()} onClick={() => void apply(request()!, preview()!)}>{request()?.undo ? "Undo" : "Restore"}</Button>
          </Show>
        </>
      }
    >
      <Show when={files().length}>
        <ul class="ws-changed-list" aria-label="Files that change">
          <For each={files()}>
            {(file) => (
              <li class="t-restore-file">
                <span class="t-restore-path" title={file.path}>
                  <span>{file.path.slice(file.path.lastIndexOf("/") + 1)}</span>
                  <span class="ws-truncate ws-muted">{file.path.slice(0, Math.max(0, file.path.lastIndexOf("/")))}</span>
                </span>
                <span class="t-restore-change">{CHANGE[file.change] ?? file.change}</span>
              </li>
            )}
          </For>
        </ul>
      </Show>
      <For each={notes()}>{(note) => <p class="t-restore-note">{note}</p>}</For>
    </Dialog>
  );
}

/** The row a restore leaves. It offers Undo while the files it replaced are saved. */
export function CodeRestoredRow(props: { part: Marker; chatId: string }) {
  const label = () => (props.part.undone ? "Code restore undone" : props.part.title ? `Code restored to “${props.part.title}”` : "Code restored to an earlier message");
  return (
    <div class="t-fork" role="group" aria-label={label()}>
      <div class="t-fork-rule">
        <span />
        <span class="t-fork-label ws-truncate" title={label()}>{label()}</span>
        <Show when={props.part.canUndo && !state.chats[props.chatId]?.archived}>
          <button type="button" class="t-fork-label t-link-button" disabled={busy()} onClick={() => void undo({ chatId: props.chatId, messageId: props.part.id, undo: true })}>Undo</button>
        </Show>
        <span />
      </div>
    </div>
  );
}
