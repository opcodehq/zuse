import { narrowLayout } from "@/core/view";
import { Portal } from "@solidjs/web";
import { createSignal, For, onCleanup, onSettled, Show } from "solid-js";
import { dragging, renaming } from "./overlay";

export type RowTipInfo = { title: string; lines: string[] };

/** What each mounted row shows in the hover card; a row adds itself on mount and leaves on unmount. */
const tips = new Map<string, () => RowTipInfo>();
export function registerRowTip(id: string, tip: () => RowTipInfo) {
  tips.set(id, tip);
  onCleanup(() => { if (tips.get(id) === tip) tips.delete(id); });
}

// The first card waits for the pointer to rest. A card that is up, or went down a moment ago, passes to the next row at once.
const REST_MS = 400;
const CHAIN_MS = 300;
const LEAVE_MS = 150;
const GAP = 6;

/**
 * One hover card for the whole list. A card per row cannot hand over cleanly (two stay up, or a card covers the next row),
 * so one element follows the row under the pointer. It sits beside the sidebar, never over the rows, and stays up
 * while the pointer is on it (WCAG 1.4.13); Escape closes it.
 */
export function RowHover(props: { list: () => HTMLElement | undefined }) {
  const [shown, setShown] = createSignal<{ info: RowTipInfo; left: number; top: number } | null>(null);
  let openTimer: ReturnType<typeof setTimeout> | undefined;
  let closeTimer: ReturnType<typeof setTimeout> | undefined;
  let candidate: string | null = null;
  let lastClosed = 0;

  const cancelOpen = () => { clearTimeout(openTimer); openTimer = undefined; };
  const cancelClose = () => { clearTimeout(closeTimer); closeTimer = undefined; };
  const hide = () => {
    cancelOpen();
    cancelClose();
    candidate = null;
    if (shown()) {
      lastClosed = performance.now();
      setShown(null);
    }
  };
  const hideSoon = () => {
    cancelOpen();
    candidate = null;
    if (shown() && !closeTimer) closeTimer = setTimeout(hide, LEAVE_MS);
  };

  const show = (id: string, row: HTMLElement) => {
    const tip = tips.get(id);
    if (!tip || !row.isConnected || narrowLayout() || renaming() === id || dragging()) return hide();
    const rect = row.getBoundingClientRect();
    const side = (row.closest(".sb") ?? row).getBoundingClientRect();
    const info = tip();
    // A card is a title plus one line per detail; keep it inside the window.
    const height = 34 + info.lines.length * 18;
    setShown({ info, left: side.right + GAP, top: Math.max(8, Math.min(rect.top, window.innerHeight - height - 8)) });
  };

  const rowAt = (target: EventTarget | null) => (target as Element | null)?.closest?.<HTMLElement>("[data-chat-id]") ?? null;
  const target = (row: HTMLElement | null) => {
    const id = row?.dataset.chatId ?? null;
    if (id === candidate) return;
    candidate = id;
    cancelOpen();
    if (!id || !row) return hideSoon();
    cancelClose();
    if (shown() || performance.now() - lastClosed < CHAIN_MS) show(id, row);
    else openTimer = setTimeout(() => show(id, row), REST_MS);
  };

  onSettled(() => {
    const list = props.list();
    if (!list) return;
    const move = (e: PointerEvent) => { if (e.pointerType === "mouse" && !e.buttons) target(rowAt(e.target)); };
    const focus = (e: FocusEvent) => {
      const row = rowAt(e.target);
      if ((e.target as Element).matches(":focus-visible") && row) {
        candidate = row.dataset.chatId ?? null;
        cancelOpen();
        cancelClose();
        show(candidate!, row);
      }
    };
    const key = (e: KeyboardEvent) => { if (shown() && (e.key === "Escape" || e.target instanceof Element && list.contains(e.target) && e.key !== "Tab" && !e.key.startsWith("Arrow"))) hide(); };
    list.addEventListener("pointermove", move);
    list.addEventListener("pointerleave", hideSoon);
    for (const type of ["pointerdown", "dragstart", "contextmenu", "focusout"]) list.addEventListener(type, hide);
    list.addEventListener("focusin", focus);
    document.addEventListener("keydown", key, true);
    window.addEventListener("scroll", hide, true);
    window.addEventListener("blur", hide);
    onCleanup(() => {
      list.removeEventListener("pointermove", move);
      list.removeEventListener("pointerleave", hideSoon);
      for (const type of ["pointerdown", "dragstart", "contextmenu", "focusout"]) list.removeEventListener(type, hide);
      list.removeEventListener("focusin", focus);
      document.removeEventListener("keydown", key, true);
      window.removeEventListener("scroll", hide, true);
      window.removeEventListener("blur", hide);
      cancelOpen();
      cancelClose();
    });
  });

  return (
    <Show when={shown()}>
      {(card) => (
        <Portal>
          <div role="tooltip" class="tooltip tooltip-rich row-hover" style={{ left: `${card().left}px`, top: `${card().top}px` }} onPointerEnter={cancelClose} onPointerLeave={hideSoon}>
            <div class="tooltip-rich-title">{card().info.title}</div>
            <For each={card().info.lines}>{(line) => <div class="tooltip-rich-line">{line}</div>}</For>
          </div>
        </Portal>
      )}
    </Show>
  );
}
