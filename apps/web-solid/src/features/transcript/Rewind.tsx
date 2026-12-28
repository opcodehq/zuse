// The pencil under a message you sent, and the question it may ask. Undo is in the composer's tray.
import { view } from "@/core/view";
import { FileIcon } from "@/features/workspace/parts";
import { Icon } from "@/ui/Icon";
import { Button, Dialog, Spinner } from "@/ui/primitives";
import { For, Show } from "solid-js";
import { canGoBack, type ChangedFile, closeQuestion, editFromHere, type FilesReason, goBack, goingBackTo, question, type RewindFiles } from "./goBack";

export function EditFromHere(props: { chatId: string; messageId: string }) {
  return (
    <Show when={canGoBack(props.chatId) && (!goingBackTo() || goingBackTo() === props.messageId)}>
      <Show when={goingBackTo() === props.messageId} fallback={
        <button type="button" class="t-meta-btn" aria-label="Edit from here" title="Edit from here" onClick={() => void editFromHere(props.chatId, props.messageId)}>
          <Icon name="pen" size={14} />
        </button>
      }>
        <span class="t-meta-btn" data-busy="true"><Spinner label="Going back" cell={2.5} /></span>
      </Show>
    </Show>
  );
}

const WHY_FILES_STAY: Record<FilesReason, string> = {
  notAWorktree: "Your files stay as they are now. Zuse can put them back only in a worktree.",
  shared: "Your files stay as they are now, because another chat uses this worktree.",
  conflicts: "Your files stay as they are now, because a merge or rebase isn't finished.",
  noSnapshot: "Your files stay as they are now. Zuse has no copy of them from before this message.",
};

function FileRow(props: { file: ChangedFile }) {
  const cut = () => props.file.path.lastIndexOf("/");
  return (
    <li title={props.file.path}>
      <FileIcon name={props.file.path} />
      <span class="t-rewind-name">{props.file.path.slice(cut() + 1)}</span>
      <span class="t-rewind-folder">{props.file.path.slice(0, Math.max(cut(), 0))}</span>
      <span class="ws-diffstat">
        <Show when={props.file.additions}><span class="ws-add">+{props.file.additions}</span></Show>
        <Show when={props.file.deletions}><span class="ws-del">−{props.file.deletions}</span></Show>
      </span>
    </li>
  );
}

export function RewindQuestion() {
  const asked = () => (question()?.chatId === view.selectedChatId ? question() : null);
  return (
    <Show when={asked()}>
      {current => {
        const files = (): RewindFiles => current().preview.files;
        const changed = () => { const it = files(); return it.state === "changed" ? it : null; };
        const stays = () => { const it = files(); return it.state === "unavailable" ? WHY_FILES_STAY[it.reason] ?? WHY_FILES_STAY.noSnapshot : null; };
        const go = (restore: boolean) => void goBack(current().chatId, current().messageId, restore);
        return (
          <Dialog open class="t-rewind" title="Edit from here?" onOpenChange={open => { if (!open) closeQuestion(); }}
            description="The chat and its agent go back to just before this message. You can undo that until you send something new."
            footer={<>
              <Button onClick={closeQuestion}>Cancel</Button>
              <Show when={changed()} fallback={<Button variant="primary" onClick={() => go(false)}>Go back</Button>}>
                <Button onClick={() => go(false)}>Keep files</Button>
                <Button variant="primary" onClick={() => go(true)}>Put files back</Button>
              </Show>
            </>}>
            <Show when={current().preview.stopsWork}><p>The agent is still working. It will stop.</p></Show>
            <Show when={stays()}>{why => <p>{why()}</p>}</Show>
            <Show when={changed()}>
              {list => {
                const more = () => list().count - list().files.length;
                return <>
                  <p class="t-rewind-count">{list().count === 1 ? "1 file changed since then" : `${list().count} files changed since then`}</p>
                  <ul class="t-rewind-files">
                    <For each={list().files}>{file => <FileRow file={file} />}</For>
                    <Show when={more() > 0}><li data-more="true">and {more()} more</li></Show>
                  </ul>
                  <p>Putting them back also undoes your own edits. Commits, pushes and anything outside this folder stay.</p>
                </>;
              }}
            </Show>
          </Dialog>
        );
      }}
    </Show>
  );
}
