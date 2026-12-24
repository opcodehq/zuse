// A message that ended without a transcript row: its files by name, why it ended, and what can still be done about it.
import { clearFailure, fail } from "@/features/composer/drafts";
import { act, fileNames, reference } from "@/features/composer/messages";
import type { MessageRecord } from "@/features/composer/messages/contract";
import { endedWords } from "@/features/composer/messages/unrun";
import { CopyReference } from "@/features/composer/Tray";
import { createSignal, For, Show } from "solid-js";
import { FilePill } from "./parts";

export function UnrunFiles(props: { record: MessageRecord }) {
  return (
    <Show when={fileNames(props.record).length}>
      <div class="t-attachments"><For each={fileNames(props.record)}>{name => <FilePill name={name} path={name} />}</For></div>
    </Show>
  );
}

export function UnrunReason(props: { chatId: string; record: MessageRecord }) {
  const [busy, setBusy] = createSignal(false);
  const words = () => endedWords(props.record);
  const next = () => `${words().next} (${props.record.outcomeCode ?? props.record.state})${reference(props.record.messageId)}`;
  const run = (verb: "retry" | "dismiss") => {
    clearFailure();
    setBusy(true);
    act(props.chatId, props.record.messageId, { verb }).catch((error: Error) => fail(props.chatId, error.message)).finally(() => setBusy(false));
  };
  return (
    <div class="t-ended" role="note">
      <span><strong>{words().title}</strong> {next()}</span>
      <span class="t-ended-acts">
        <Show when={props.record.canRetry}><button type="button" class="cmp-text-action" data-act="retry" disabled={busy()} onClick={() => run("retry")}>Retry</button></Show>
        <Show when={props.record.noticeOpen}><button type="button" class="cmp-text-action" data-act="dismiss" disabled={busy()} onClick={() => run("dismiss")}>Dismiss</button></Show>
        <CopyReference from={next()} />
      </span>
    </div>
  );
}
