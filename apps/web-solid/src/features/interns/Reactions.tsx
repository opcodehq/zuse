import { Icon } from "@/ui/Icon";
import { DropdownMenu } from "@kobalte/core/dropdown-menu";
import { For, Show } from "solid-js";
import { REACTIONS } from "./messages";
import { react, reactionOn } from "./reactions";

type Target = { chatId: string; entryId: string; text: string; onReply: boolean };

/** The React button in a message's hover strip. */
export function ReactButton(props: Target) {
  return (
    <DropdownMenu placement="top-start" gutter={4} modal={false} preventScroll={false}>
      <DropdownMenu.Trigger class="t-meta-btn" aria-label="React" title="React"><Icon name="message-react" size={14} /></DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content class="menu zp-reactions" aria-label="React">
          <For each={REACTIONS}>
            {([emoji, label]) => <DropdownMenu.Item class="zp-reaction" aria-label={label} data-on={reactionOn(props.chatId, props.entryId) === emoji ? "true" : undefined} onSelect={() => void react(props.chatId, props.entryId, props.text, emoji, props.onReply)}>{emoji}</DropdownMenu.Item>}
          </For>
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu>
  );
}
/** The reaction a message already has; pressing it takes it back. */
export function ReactionBadge(props: Target) {
  return <Show when={reactionOn(props.chatId, props.entryId)}>{emoji => <button type="button" class="zp-reaction-badge" aria-label="Remove reaction" title="Remove reaction" onClick={() => void react(props.chatId, props.entryId, props.text, emoji(), props.onReply)}>{emoji()}</button>}</Show>;
}
