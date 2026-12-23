// Restoring the chat's code to a reply: the reply's menu, the confirmation, and the row it leaves in the transcript.
// The engine decides what is possible and what changes; this shows its answer (desktop `code_restore.rs`).
import { chatRequest } from "@/core/chat";
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import type { MessagePart } from "@/core/protocol";
import { state } from "@/core/store";
import { plural } from "@/features/workspace/util";
import { Icon } from "@/ui/Icon";
import { Button, Dialog } from "@/ui/primitives";
import { DropdownMenu } from "@kobalte/core/dropdown-menu";
import { createMemo, createSignal, For, Show } from "solid-js";
import { failure, forkChat } from "./actions";
import { formatTimestamp } from "./model";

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
  /** Continue in a new tab whose conversation ends at the reply. */
  fork?: boolean;
  /** Set when `messageId` is a restore's row: whether that restore was itself an undo. */
  undoes?: { undone: boolean };
}

const CHANGE = { restored: "Restored", removed: "Removed", broughtBack: "Brought back" } as const;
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

/** Ask what would change and show it. Newer requests win over slower answers. */
async function open(next: Request) {
  setProblem(null);
  setPreview(null);
  setRequest(next);
  try {
    const found = await read(next);
    if (request() === next) setPreview(found);
  } catch (error) {
    if (request() === next) setProblem(reason(error));
  }
}

const close = () => { if (!busy()) setRequest(null); };

async function apply(r: Request, found: Preview) {
  setBusy(true);
  try {
    if (found.files.length) await rpc.call(M.RESTORE_CODE, { ...target(r), expected: found.expected });
    setRequest(null);
    if (r.fork) await forkChat(r.chatId, "conversation", r.messageId);
  } catch (error) {
    failure("Restoring the code", error);
    // The list may be out of date now; show the current one.
    if (request() === r) void open({ ...r });
  } finally {
    setBusy(false);
  }
}

/** Undo at once while the files are as the restore left them; otherwise show what else would change. */
async function undo(r: Request) {
  setBusy(true);
  let found: Preview;
  try {
    found = await read(r);
  } catch (error) {
    return failure("Undo", error);
  } finally {
    setBusy(false);
  }
  if (!found.confirm) return apply(r, found);
  setProblem(null);
  setPreview(found);
  setRequest(r);
}

/** The reply's Restore menu, beside Fork. What it can do is asked when it opens. */
export function RestoreMenu(props: { chatId: string; messageId: string }) {
  const [status, setStatus] = createSignal<{ unavailable?: string } | null>(null);
  const check = (isOpen: boolean) => {
    if (!isOpen) return;
    setStatus(null);
    rpc.call<{ unavailable?: string }>(M.GET_CODE_RESTORE, target(props)).then(setStatus, (error) => setStatus({ unavailable: reason(error) }));
  };
  const off = () => !status() || !!status()!.unavailable;
  return (
    <DropdownMenu placement="bottom-start" gutter={4} modal={false} preventScroll={false} onOpenChange={check}>
      <DropdownMenu.Trigger class="t-meta-btn" aria-label="Restore code" title="Restore code">
        <Icon name="restore" size={14} />
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content class="menu t-restore-menu">
          <DropdownMenu.Item class="menu-item" disabled={off()} title="Put the files back to how they were after this message" onSelect={() => void open({ chatId: props.chatId, messageId: props.messageId })}>
            <Icon name="restore" size={14} />
            Restore code to here
          </DropdownMenu.Item>
          <DropdownMenu.Item class="menu-item" disabled={off()} title="Also continue in a new tab whose conversation ends here" onSelect={() => void open({ chatId: props.chatId, messageId: props.messageId, fork: true })}>
            <Icon name="fork" size={14} />
            Restore code and fork from here
          </DropdownMenu.Item>
          <Show when={status()?.unavailable}>{(text) => <div class="menu-label" role="status">{text()}</div>}</Show>
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu>
  );
}

/** Mounted once by the transcript, so scrolling the message away keeps the question open. */
export function RestoreDialog() {
  const files = () => preview()?.files ?? [];
  const undoes = () => request()?.undoes;
  const undoing = () => undoes()?.undone === false;
  const title = () => (undoing() ? "Undo restoring the code?" : undoes() ? "Restore the code again?" : request()?.fork ? "Restore code and fork from here?" : "Restore code to here?");
  const description = () => {
    if (problem()) return problem()!;
    if (!preview()) return "Checking the files…";
    if (!files().length) return "The files already match this message.";
    const count = plural(files().length, "file");
    const verb = files().length === 1 ? "goes" : "go";
    return undoing()
      ? `${count} ${verb} back to how they were before the restore. You can take this back.`
      : `${count} ${verb} back to how they were after this message. You can undo this${request()?.fork ? " in the original chat" : ""}.`;
  };
  const notes = () => {
    const found = preview();
    if (!found?.files.length) return [];
    const outside = found.files.filter((file) => file.outside).length;
    const left = found.leftAlone ?? [];
    return [
      outside && `${plural(outside, "file")} also changed outside this chat's turns. Undo brings those edits back too.`,
      found.branchThen && `The files were on ${found.branchThen} then. The current branch stays checked out.`,
      found.commitsKept && "Commits stay. Restored files show as uncommitted changes.",
      left.length && `Left as they are: ${left.slice(0, 3).join(", ")}${left.length > 3 ? ` and ${left.length - 3} more` : ""}.`,
    ].filter((note): note is string => !!note);
  };
  const action = () => {
    if (!files().length) return "Fork";
    if (undoing()) return busy() ? "Undoing…" : "Undo";
    if (busy()) return "Restoring…";
    return request()?.fork ? "Restore and fork" : "Restore";
  };
  return (
    <Dialog
      open={!!request()}
      onOpenChange={(isOpen) => { if (!isOpen) close(); }}
      title={title()}
      description={description()}
      footer={
        <>
          <Button variant="ghost" disabled={busy()} onClick={close}>{preview() && !files().length && !request()?.fork ? "Close" : "Cancel"}</Button>
          <Show when={!problem() && (!preview() || files().length || request()?.fork)}>
            <Button variant="primary" disabled={!preview() || busy()} onClick={() => void apply(request()!, preview()!)}>{preview() ? action() : "Restore"}</Button>
          </Show>
        </>
      }
    >
      <Show when={files().length}>
        <ul class="ws-changed-list" aria-label="Files that change">
          <For each={files()}>
            {(file) => (
              <li class="t-restore-file">
                <span class="ws-truncate ws-grow" title={file.path}>{file.path}</span>
                <span class="t-restore-change">{CHANGE[file.change] ?? file.change}</span>
              </li>
            )}
          </For>
        </ul>
        <For each={notes()}>{(note) => <p class="t-restore-note">{note}</p>}</For>
      </Show>
    </Dialog>
  );
}

/** The row a restore leaves. Only the newest one still offers its Undo. */
export function CodeRestoredRow(props: { part: Marker; chatId: string }) {
  const newest = createMemo(() => {
    const messages = state.transcript?.messages ?? [];
    for (let i = messages.length - 1; i >= 0; i--) {
      const marker = messages[i]!.parts.find((part) => part.kind === "codeRestored");
      if (marker) return marker.id === props.part.id;
    }
    return false;
  });
  const label = () => (props.part.undone ? "Code restore undone" : `Code restored to the message from ${formatTimestamp(props.part.messageAt)}`);
  const back = () => void undo({ chatId: props.chatId, messageId: props.part.id, undoes: { undone: props.part.undone === true } });
  return (
    <div class="t-fork" role="group" aria-label={label()}>
      <div class="t-fork-rule">
        <span />
        <span class="t-fork-label">{label()}</span>
        <Show when={newest() && !state.chats[props.chatId]?.archived}>
          <button type="button" class="t-fork-label t-link-button" disabled={busy()} onClick={back}>{props.part.undone ? "Restore again" : "Undo"}</button>
        </Show>
        <span />
      </div>
    </div>
  );
}
