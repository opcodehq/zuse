// The app's own frame while it connects: where the sidebar and the page will be, and nothing to read. A cloud chat's
// frame shows where its messages will be.
import { inComputerFrame } from "./multi/model";
import { view } from "@/core/view";
import { MessageShapes } from "@/ui/MessageShapes";
import { For, Show } from "solid-js";

const ROWS = [62, 48, 71, 55, 39, 66];
export function StartScreen() {
  return (
    <div class="cx-start" role="status" aria-label="Opening Zuse">
      <Show when={!inComputerFrame()}>
        <div class="cx-start-side" style={{ width: `${view.preferences.sidebarWidth}px` }} aria-hidden="true">
          <For each={ROWS}>{width => <span class="skeleton" style={{ width: `${width}%` }} />}</For>
        </div>
      </Show>
      <div class="cx-start-page"><Show when={inComputerFrame() && view.selectedChatId}><MessageShapes class="cx-start-chat" /></Show></div>
    </div>
  );
}
