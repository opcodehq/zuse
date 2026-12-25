// Where a conversation's messages will be. One that comes quickly shows none of it.
import { For, onCleanup } from "solid-js";
import "./message-shapes.css";

const SHAPES = [["user", 34], ["agent", 82], ["agent", 64], ["user", 46], ["agent", 76]] as const;
const LATE_MS = 400;
/** The wait on screen now. The starting app hands it over to the chat, whose shapes carry on where those were. */
let wait = { from: 0, holders: 0, until: -Infinity };
export function MessageShapes(props: { class?: string }) {
  const now = performance.now();
  if (!wait.holders && now - wait.until > 100) wait = { from: now, holders: 0, until: now };
  wait.holders++;
  onCleanup(() => { wait.holders--; wait.until = performance.now(); });
  const delay = `${LATE_MS - (now - wait.from)}ms`;
  return (
    <div class={["message-shapes", props.class]} style={{ "animation-delay": delay }} role="status" aria-label="Loading conversation">
      <For each={SHAPES}>{([who, width]) => <span class="skeleton" data-from={who} aria-hidden="true" style={{ width: `${width}%` }} />}</For>
    </div>
  );
}
