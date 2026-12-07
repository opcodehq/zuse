import { inComputerFrame } from "@/features/connection/multi/model";
import { narrowLayout, setSidebarVisible, sidebarVisible } from "@/core/view";
import { IconButton } from "@/ui/primitives";
import { Show } from "solid-js";

/** The top bar of a full page that has none of its own (Plugins, Pull requests, the Zappers list). It brings back
    a sidebar that is hidden or, on a narrow window, a drawer; otherwise the page has no way back to the chats.
    A computer frame has no sidebar of its own; the host shell owns it and its own opener. */
export function PageBar() {
  return (
    <Show when={!inComputerFrame() && (!sidebarVisible() || narrowLayout())}>
      <header class="ws-topbar" aria-label="Page">
        <IconButton icon="split-columns" label="Show sidebar" size="sm" iconSize={14} onClick={() => setSidebarVisible(true)} />
      </header>
    </Show>
  );
}
