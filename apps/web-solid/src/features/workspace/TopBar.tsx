import { conversationUsage, UsageButton } from "@/features/settings/usage/ScopedUsage";
import { state } from "@/core/store";
// The desktop titlebar: conversation tabs, then usage, the environment summary and pane controls.
import { narrowLayout, sidebarVisible, view } from "@/core/view";
import { SidebarGlyph } from "@/ui/SidebarGlyph";
import { Icon } from "@/ui/Icon";
import { IconButton } from "@/ui/primitives";
import { Popover } from "@kobalte/core/popover";
import { createMemo, Show } from "solid-js";
import { quietLabel, reopenChat } from "@/features/sidebar/attention";
import { SessionInfo } from "./SessionInfo";
import { selectedTarget, setWorkspace, targetMemoOptions, toggleTerminal, toggleRightPanel, workspace } from "./store";
import { ConversationTabs } from "@/features/transcript/Tabs";
import { WindowControls } from "./WindowControls";

export function TopBar(props: { sidebarButton?: boolean; usage?: boolean } = {}) {
  const target = createMemo(selectedTarget, targetMemoOptions);
  return (
    <header class="ws-topbar" aria-label="Conversation">
      {/* A hidden sidebar comes back from here as well as with its shortcut. The drawer covers it on narrow
          windows, where it stays mounted so closing the drawer can hand focus back. */}
      <Show when={props.sidebarButton !== false && (!sidebarVisible() || narrowLayout())}>
        <WindowControls />
      </Show>
      <div class="ws-topbar-conversations"><ConversationTabs /></div>
      {/* Settling or snoozing never closes the open conversation; viewing it never reopens it. */}
      <Show when={view.selectedChatId ? quietLabel(view.selectedChatId) : null}>
        {(label) => (
          <span class="ws-quiet-state" role="status">
            <Icon name="clock-circle" size={12} />
            {label()}
            <button type="button" class="ws-quiet-reopen" onClick={() => view.selectedChatId && void reopenChat(view.selectedChatId)}>Reopen</button>
          </span>
        )}
      </Show>
      <Show when={target()}>
        <div class="ws-topbar-actions">
          <Show when={props.usage !== false && target()}>{t => <UsageButton
            scope={conversationUsage(t().chatId, t().deviceId)}
            activity={JSON.stringify(Object.values(state.chats)
              .filter(chat => (chat.threadId ?? chat.id) === (state.chats[t().chatId]?.threadId ?? t().chatId))
              .map(chat => [chat.id, state.sessions[chat.id]]))}
          />}</Show>
          <SessionInfoToggle />
          <IconButton
            icon="panel-bottom"
            label="Toggle terminal"
            size="sm"
            iconSize={16}
            active={workspace.bottomTerminalOpen}
            aria-pressed={(workspace.bottomTerminalOpen) ? "true" : "false"}
            onClick={toggleTerminal}
          />
          {/* While the panel is open its own strip holds the toggle, at the window's edge. */}
          <Show when={!view.rightPanel}>
            <button type="button" class="icon-btn" data-size="sm" aria-label="Show panel" title="Show panel" aria-pressed="false" onClick={toggleRightPanel}>
              <SidebarGlyph open={false} />
            </button>
          </Show>
        </div>
      </Show>
    </header>
  );
}

function SessionInfoToggle() {
  return (
    <Popover open={workspace.sessionInfoOpen} onOpenChange={(next) => setWorkspace(draft => { draft["sessionInfoOpen"] = next; })} placement="bottom-end" gutter={8}>
      {/* Desktop's card hangs from the conversation's right edge, not from its button. */}
      <Popover.Anchor class="ws-session-anchor" />
      <Popover.Trigger
        class="icon-btn"
        data-size="sm"
        data-active={workspace.sessionInfoOpen ? "true" : undefined}
        aria-label="Toggle environment summary"
        title="Environment summary"
      >
        <Icon name="list" size={14} />
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Content
          class="ws-popover ws-session-card"
          aria-label="Environment summary"
          // Desktop's card opens without a row focused; the card itself holds focus so Escape and Tab still work.
          onOpenAutoFocus={(event) => {
            event.preventDefault();
            (event.currentTarget as HTMLElement | null)?.focus({ preventScroll: true });
          }}
        >
          <SessionInfo onClose={() => setWorkspace(draft => { draft["sessionInfoOpen"] = false; })} />
        </Popover.Content>
      </Popover.Portal>
    </Popover>
  );
}
