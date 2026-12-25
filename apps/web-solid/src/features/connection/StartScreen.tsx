// The app's own frame while it connects: where the sidebar and the page will be, and nothing to read. A cloud chat's
// frame shows where its messages will be.
import { hostedBrowser } from "@/core/auth";
import { retryConnection } from "@/core/connection";
import { state } from "@/core/store";
import { inComputerFrame } from "./multi/model";
import { view } from "@/core/view";
import { MessageShapes } from "@/ui/MessageShapes";
import { For, Show } from "solid-js";

/** Says so when connecting does not get through. A short drop is over before it shows. */
export function Unreachable() {
  return (
    <Show when={state.connection.kind === "reconnecting"}>
      <p class="cx-unreachable" role="status" title={(state.connection as { message?: string }).message}>
        Can't reach {hostedBrowser() ? "Zuse" : "your computer"}. Trying again…
        <button type="button" onClick={() => retryConnection()}>Try now</button>
      </p>
    </Show>
  );
}

const ROWS = [62, 48, 71, 55, 39, 66];
export function StartScreen() {
  return (
    <div class="cx-start" role="status" aria-label="Opening Zuse">
      <Show when={!inComputerFrame()}>
        <div class="cx-start-side" style={{ width: `${view.preferences.sidebarWidth}px` }} aria-hidden="true">
          <For each={ROWS}>{width => <span class="skeleton" style={{ width: `${width}%` }} />}</For>
        </div>
      </Show>
      <div class="cx-start-page"><Show when={inComputerFrame() && view.selectedChatId}><MessageShapes class="cx-start-chat" /></Show><Unreachable /></div>
    </div>
  );
}
