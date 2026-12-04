import { createMemo, lazy, Loading, Show } from "solid-js";
import { selectedTarget, setWorkspace, targetMemoOptions, toggleTerminal, workspace } from "./store";

const Terminal = lazy(() => import("./Terminal").then(m => ({ default: m.Terminal })));

/** Desktop's terminal shares the conversation column and leaves the workspace panel open. */
export function BottomTerminal() {
  const target = createMemo(selectedTarget, targetMemoOptions);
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
  return <Show when={workspace.bottomTerminalOpen && target()} keyed>{selected =>
    <section class="ws-bottom-terminal" aria-label="Bottom terminal" style={{ height: `${workspace.terminalHeight}px` }}>
      <div class="ws-terminal-seam" role="separator" aria-label="Resize terminal" aria-orientation="horizontal" aria-valuenow={workspace.terminalHeight} tabindex={0}
        onPointerDown={resize} onDblClick={() => setWorkspace(draft => { draft.terminalHeight = 280; })}
        onKeyDown={event => {
          if (!["ArrowUp", "ArrowDown"].includes(event.key)) return;
          event.preventDefault();
          setWorkspace(draft => { draft.terminalHeight = Math.max(160, Math.min(window.innerHeight - 240, draft.terminalHeight + (event.key === "ArrowUp" ? 16 : -16))); });
        }} />
      <Loading fallback={<div class="ws-muted">Opening terminal…</div>}><Terminal target={selected} active={true} onHide={toggleTerminal} /></Loading>
    </section>
  }</Show>;
}
