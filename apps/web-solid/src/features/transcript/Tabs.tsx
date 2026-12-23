// The conversation tab row (desktop `render_thread_conversations`): the thread's conversations, its side chats,
// `+` for a new conversation in the same checkout, and the history of closed ones.
import type { Chat } from "@/core/protocol";
import { state } from "@/core/store";
import { openChat } from "@/core/view";
import { agentIcon, agentTint, chatProvider } from "@/ui/harness";
import { Icon } from "@/ui/Icon";
import { GlyphSpinner } from "@/ui/loaders";
import { candidateName, comparedGroup, groupOf, openCandidate, openComparison } from "@/features/run-groups/store";
import { DropdownMenu } from "@kobalte/core/dropdown-menu";
import { createMemo, For, onSettled, Show } from "solid-js";
import { addConversation, closeConversation, conversationTabs, restoreConversation } from "./actions";

function timeAgo(iso: string | null | undefined) {
  const at = iso ? Date.parse(iso) : NaN;
  if (!Number.isFinite(at)) return "";
  const s = Math.max(0, (Date.now() - at) / 1000);
  if (s < 60) return "now";
  if (s < 3600) return `${Math.floor(s / 60)}m ago`;
  if (s < 86400) return `${Math.floor(s / 3600)}h ago`;
  return `${Math.floor(s / 86400)}d ago`;
}

/** Desktop's title for chats without one: the last message, then a generic name. */
const fallbackTitle = (chat: Chat, generic: string) => chat.title?.trim() || chat.lastMessagePreview?.trim() || generic;

/** Marks which edges of a scrolling strip hide more content (`data-fade`), so the CSS can fade them. Returns its cleanup. */
function fadeEdges(el: HTMLElement) {
  const update = () => {
    const more = el.scrollWidth - el.clientWidth > 1;
    const start = more && el.scrollLeft > 1;
    const end = more && el.scrollLeft + el.clientWidth < el.scrollWidth - 1;
    if (start || end) el.dataset["fade"] = start && end ? "both" : start ? "start" : "end";
    else delete el.dataset["fade"];
  };
  el.addEventListener("scroll", update, { passive: true });
  const resize = new ResizeObserver(update);
  resize.observe(el);
  const mutate = new MutationObserver(update);
  mutate.observe(el, { childList: true });
  update();
  return () => {
    el.removeEventListener("scroll", update);
    resize.disconnect();
    mutate.disconnect();
  };
}

/** The scrolling row of tabs. A component, so its observers are cleaned up with the row. */
function TabStrip(props: { tabs: () => NonNullable<ReturnType<typeof conversationTabs>> }) {
  let strip: HTMLDivElement | undefined;
  onSettled(() => (strip ? fadeEdges(strip) : undefined));
  // An open run group: the comparison first, then its candidates under their models' names.
  const group = () => groupOf(props.tabs().anchor.id);
  const comparing = () => !!comparedGroup();
  const candidate = (chat: Chat) => group()?.members.some(member => member.chatId === chat.id);
  // Candidates keep the order of the comparison; side chats follow.
  const order = (chat: Chat) => { const at = group()?.members.findIndex(member => member.chatId === chat.id) ?? -1; return at < 0 ? Infinity : at; };
  const side = () => (group() ? [...props.tabs().side].sort((a, b) => (order(a) === order(b) ? 0 : order(a) - order(b))) : props.tabs().side);
  const select = (chat: Chat) => (candidate(chat) ? openCandidate(chat.id) : openChat(chat.id));
  return (
    <div class="t-tab-strip" role="tablist" aria-label="Conversations" ref={(el) => (strip = el)}>
      <Show when={group()}>
        {open => (
          <div
            class="t-tab" role="tab" tabindex={comparing() ? 0 : -1} aria-selected={comparing() ? "true" : "false"} data-active={comparing() ? "true" : undefined}
            onClick={() => openComparison(open())}
            onKeyDown={event => { if (event.key === "Enter" || event.key === " ") { event.preventDefault(); openComparison(open()); } }}
          >
            <Icon name="git-compare" size={14} />
            <span class="t-tab-title">Compare</span>
          </div>
        )}
      </Show>
      <For each={props.tabs().open}>
        {(chat, ix) => (
          <Tab
            chat={chat}
            title={candidate(chat) ? candidateName(chat.config) : chat.title?.trim() || `Chat ${ix() + 1}`}
            active={!comparing() && chat.id === props.tabs().selected.id}
            closable={props.tabs().open.length > 1}
            onSelect={() => select(chat)}
          />
        )}
      </For>
      <For each={side()}>
        {(chat) => (
          <Tab chat={chat} title={candidate(chat) ? candidateName(chat.config) : fallbackTitle(chat, "Side chat")} active={chat.id === props.tabs().selected.id} closable={false} onSelect={() => select(chat)} side={!candidate(chat)} />
        )}
      </For>
      <Show when={!props.tabs().anchor.archived}>
        <button type="button" class="t-strip-btn" aria-label="New chat in this thread" title="New chat in this thread" onClick={() => void addConversation()}>
          <Icon name="plus" size={14} />
        </button>
      </Show>
    </div>
  );
}

export function ConversationTabs() {
  const tabs = createMemo(conversationTabs);
  return (
    <Show when={tabs()}>
      {(t) => (
        <div class="t-tabs">
          <TabStrip tabs={t} />
          <History chats={t().hidden} />
        </div>
      )}
    </Show>
  );
}

/** The strip's clock: this thread's closed conversations, newest first; a row reopens one as the active tab. */
function History(props: { chats: Chat[] }) {
  return (
    <DropdownMenu placement="bottom-end" gutter={4} modal={false} preventScroll={false}>
      <DropdownMenu.Trigger class="t-strip-btn" aria-label="Earlier chats" title="Earlier chats">
        <Icon name="history" size={14} />
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content class="menu t-history">
          <Show when={props.chats.length} fallback={<div class="t-history-empty">No earlier chats</div>}>
            <For each={props.chats}>
              {(chat) => (
                <DropdownMenu.Item class="menu-item t-history-row" onSelect={() => restoreConversation(chat.id)}>
                  <Icon name={agentIcon(chatProvider(chat.config), chat.config?.model, "chat-round-line")} size={14} style={{ color: agentTint(chatProvider(chat.config), chat.config?.model) }} />
                  <span class="t-history-title">{fallbackTitle(chat, "Untitled chat")}</span>
                  <span class="t-history-time">{timeAgo(chat.lastMessageAt ?? chat.createdAt)}</span>
                  <Icon name="restore" size={13} />
                </DropdownMenu.Item>
              )}
            </For>
          </Show>
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu>
  );
}

function Tab(props: { chat: Chat; title: string; active: boolean; closable: boolean; side?: boolean; onSelect: () => void }) {
  const working = () => state.sessions[props.chat.id]?.status === "working";
  return (
    <div
      class="t-tab"
      role="tab"
      tabindex={props.active ? 0 : -1}
      aria-selected={(props.active) ? "true" : "false"}
      data-active={props.active ? "true" : undefined}
      title={props.side ? `${props.title} (side chat)` : props.title}
      onClick={() => props.onSelect()}
      onKeyDown={(e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          props.onSelect();
        } else if (e.key === "ArrowRight" || e.key === "ArrowLeft") {
          const tabs = [...(e.currentTarget.parentElement?.querySelectorAll<HTMLElement>('[role="tab"]') ?? [])];
          const at = tabs.indexOf(e.currentTarget);
          tabs[(at + (e.key === "ArrowRight" ? 1 : -1) + tabs.length) % tabs.length]?.focus();
        } else if ((e.key === "Delete" || e.key === "Backspace") && props.closable) {
          // Keep keyboard focus in the strip: the neighbour that takes the closed tab's place.
          const tabs = [...(e.currentTarget.parentElement?.querySelectorAll<HTMLElement>('[role="tab"]') ?? [])];
          const at = tabs.indexOf(e.currentTarget);
          const strip = e.currentTarget.parentElement;
          closeConversation(props.chat.id);
          queueMicrotask(() => strip?.querySelectorAll<HTMLElement>('[role="tab"]')[Math.min(at, tabs.length - 2)]?.focus());
        }
      }}
      onAuxClick={(e) => {
        if (e.button === 1 && props.closable) closeConversation(props.chat.id);
      }}
    >
      <Show when={working()} fallback={<Icon name={agentIcon(chatProvider(props.chat.config), props.chat.config?.model, "chat-round-line")} size={14} style={{ color: agentTint(chatProvider(props.chat.config), props.chat.config?.model) }} />}>
        <GlyphSpinner label="Working" cell={2} box={14} />
      </Show>
      <span class="t-tab-title">{props.title}</span>
      <Show when={props.closable}>
        <button
          type="button"
          class="t-tab-close"
          aria-label="Close chat"
          tabindex={-1}
          onClick={(e) => {
            e.stopPropagation();
            closeConversation(props.chat.id);
          }}
        >
          <Icon name="close" size={10} />
        </button>
      </Show>
    </div>
  );
}
