import { createSignal } from "solid-js";
import type { JSX } from "@solidjs/web";

/** The resize control has a 20px hit area. Its center line appears on hover. */
export function Seam(props: {
  label: string;
  style: JSX.CSSProperties;
  value: number;
  onDrag: (clientX: number) => void;
  onKey: (delta: number) => void;
  onReset: () => void;
  onActive?: (active: boolean) => void;
}) {
  const [active, setActive] = createSignal(false);
  const start = (event: PointerEvent) => {
    if (event.button !== 0) return;
    event.preventDefault();
    const handle = event.currentTarget as HTMLElement;
    handle.setPointerCapture(event.pointerId);
    setActive(true);
    props.onActive?.(true);
    const move = (e: PointerEvent) => props.onDrag(e.clientX);
    const up = () => {
      setActive(false);
      props.onActive?.(false);
      handle.removeEventListener("pointermove", move);
      handle.removeEventListener("pointerup", up);
      handle.removeEventListener("pointercancel", up);
    };
    handle.addEventListener("pointermove", move);
    handle.addEventListener("pointerup", up);
    handle.addEventListener("pointercancel", up);
  };
  return (
    <div
      class="app-seam"
      role="separator"
      aria-orientation="vertical"
      aria-label={props.label}
      aria-valuenow={Math.round(props.value)}
      tabindex={0}
      data-active={active() ? "true" : undefined}
      style={props.style}
      onPointerDown={start}
      onDblClick={() => props.onReset()}
      onKeyDown={(event) => {
        if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
        event.preventDefault();
        const step = event.shiftKey ? 48 : 16;
        props.onKey(event.key === "ArrowLeft" ? -step : step);
      }}
    />
  );
}

