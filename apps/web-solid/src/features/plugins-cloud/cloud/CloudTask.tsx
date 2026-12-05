// A cloud chat opened from the hosted sidebar: the regular chat view of its workspace, in a frame that runs the
// same app against that workspace (#cloud=) with its own sidebar hidden.
import { view } from "@/core/view";
import { FRAME_PARAM } from "@/features/connection/multi/model";
import { createMemo, Show } from "solid-js";
import { owner } from "../account";
import { History } from "./History";
import { cloud, openHistory } from "./state";
import "./cloud-task.css";

/** The frame restores its selected chat from tab storage, so it opens on this workspace's conversation. */
function frameUrl(workspaceId: string, chatId: string | null) {
  const account = owner();
  if (!account) return null;
  const frame = `task-${workspaceId}`;
  if (chatId) {
    try { sessionStorage.setItem(`zuse.web.tab.v1:computer:${frame}`, JSON.stringify({ selectedChatId: chatId, draftProjectPath: null, rightPanel: null })); } catch { /* The frame opens on its landing instead. */ }
  }
  const url = new URL(location.pathname, location.origin);
  url.searchParams.set(FRAME_PARAM, frame);
  // The chat id can arrive after the chat starts; it changes the address so the frame reopens on it.
  if (chatId) url.searchParams.set("task-chat", chatId);
  url.hash = `cloud=${encodeURIComponent(JSON.stringify({ workspaceId, accountId: account.accountId, organizationId: account.organizationId }))}`;
  return url.toString();
}

export function CloudTask() {
  const workspaceId = () => (view.route.kind === "cloudTask" ? view.route.workspaceId : "");
  const row = createMemo(() => cloud.workspaces.rows.find(item => item.workspaceId === workspaceId()) ?? null);
  const ended = () => !!row() && ["failed", "blocked", "deleting", "deleted"].includes(row()!.state);
  const src = createMemo(() => frameUrl(workspaceId(), row()?.chatId ?? null));
  return (
    <div class="ct">
      <Show when={cloud.history.workspaceId !== workspaceId()} fallback={<History />}>
        <Show
          when={!ended() && src()}
          fallback={
            <div class="ct-ended">
              <p>This chat's cloud computer {row()?.state === "blocked" ? "is blocked" : "stopped"}. Its saved history is still available.</p>
              <button type="button" class="ct-link" onClick={() => void openHistory(workspaceId(), row()?.initialSessionId || null)}>View history</button>
            </div>
          }
        >
          {url => <iframe class="ct-frame" title="Cloud chat" src={url()} />}
        </Show>
      </Show>
    </div>
  );
}
