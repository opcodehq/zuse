import { createMemo, lazy, Loading, Show } from "solid-js";
import { selectedTarget, setWorkspace, targetMemoOptions, toggleTerminal, workspace } from "./store";

const Terminal = lazy(() => import("./Terminal").then(m => ({ default: m.Terminal })));

/** Desktop's terminal shares the conversation column and leaves the workspace panel open. */
export function BottomTerminal() {
  const target = createMemo(selectedTarget, targetMemoOptions);
  // The chat and device whose terminal was opened. Hiding keeps the view mounted, so its xterm and sequence
  // cursor survive and a reopen does not replay the retained output. Another chat starts closed.
  let openedKey: string | null = null;
  const opened = createMemo(() => {
    const current = target();
    const key = current ? `${current.deviceId}:${current.chatId}` : null;
    if (!key) openedKey = null;
    else if (workspace.bottomTerminalOpen) openedKey = key;
    else if (openedKey !== key) openedKey = null;
    return openedKey;
  });
  const resize = (event: PointerEvent) => {
    if (event.button !== 0) return;
    event.preventDefault();
    const handle = event.currentTarget as HTMLElement;
    const start = event.clientY;
    const height = workspace.terminalHeight;
    handle.setPointerCapture(event.pointerId);
    const move = (next: PointerEvent) => setWorkspace(draft => {
      draft.terminalHeight = Math.max(160, Math.min(window.innerHeight - 240, height + start - next.clientY));
    });
    const end = () => {
      handle.removeEventListener("pointermove", move);
      handle.removeEventListener("pointerup", end);
      handle.removeEventListener("pointercancel", end);
    };
    handle.addEventListener("pointermove", move);
    handle.addEventListener("pointerup", end);
    handle.addEventListener("pointercancel", end);
  };
  return <Show when={opened()} keyed>{key =>
    <section class="ws-bottom-terminal" aria-label="Bottom terminal" data-terminal={key} hidden={!workspace.bottomTerminalOpen} style={{ height: `${workspace.terminalHeight}px` }}>
      <div class="ws-terminal-seam" role="separator" aria-label="Resize terminal" aria-orientation="horizontal" aria-valuenow={workspace.terminalHeight} tabindex={0}
        onPointerDown={resize} onDblClick={() => setWorkspace(draft => { draft.terminalHeight = 280; })}
        onKeyDown={event => {
          if (!["ArrowUp", "ArrowDown"].includes(event.key)) return;
          event.preventDefault();
          setWorkspace(draft => { draft.terminalHeight = Math.max(160, Math.min(window.innerHeight - 240, draft.terminalHeight + (event.key === "ArrowUp" ? 16 : -16))); });
        }} />
      <Show when={target()}>{selected =>
        <Loading fallback={<div class="ws-muted">Opening terminal…</div>}><Terminal target={selected()} active={workspace.bottomTerminalOpen} onHide={toggleTerminal} /></Loading>
      }</Show>
    </section>
  }</Show>;
}
