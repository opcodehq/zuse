import { narrowLayout } from "@/core/view";
import { Portal } from "@solidjs/web";
import { createEffect, createSignal, For, onCleanup, onSettled, Show } from "solid-js";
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
const MARGIN = 8;

/**
 * One hover card for the whole list. A card per row cannot hand over cleanly (two stay up, or a card covers the next row),
 * so one element follows the row under the pointer. It sits beside the sidebar, never over the rows, and stays up
 * while the pointer is on it (WCAG 1.4.13); Escape closes it.
 */
export function RowHover(props: { list: () => HTMLElement | undefined }) {
  const [shown, setShown] = createSignal<{ tip: () => RowTipInfo; left: number; rowTop: number } | null>(null);
  let card: HTMLDivElement | undefined;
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
    // The card keeps the row's getter, so its details follow the row while the card is open.
    setShown({ tip, left: side.right + GAP, rowTop: rect.top });
  };

  // Place the card by its rendered height; text that wraps makes it taller than any estimate. It sits level with the row,
  // moved up when it would run past the window, and `.row-hover` scrolls when it cannot fit.
  createEffect(() => {
    const open = shown();
    if (!open) return null;
    const info = open.tip();
    return { rowTop: open.rowTop, content: `${info.title}\n${info.lines.join("\n")}` };
  }, (open) => {
    if (!open || !card) return;
    card.style.top = `${Math.max(MARGIN, Math.min(open.rowTop, window.innerHeight - card.offsetHeight - MARGIN))}px`;
  });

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
    // A scrolling list or page closes the card, but a tall card scrolls inside itself.
    const scroll = (e: Event) => { if (!(card && e.target instanceof Node && card.contains(e.target))) hide(); };
    const key = (e: KeyboardEvent) => { if (shown() && (e.key === "Escape" || e.target instanceof Element && list.contains(e.target) && e.key !== "Tab" && !e.key.startsWith("Arrow"))) hide(); };
    list.addEventListener("pointermove", move);
    list.addEventListener("pointerleave", hideSoon);
    for (const type of ["pointerdown", "dragstart", "contextmenu", "focusout"]) list.addEventListener(type, hide);
    list.addEventListener("focusin", focus);
    document.addEventListener("keydown", key, true);
    window.addEventListener("scroll", scroll, true);
    window.addEventListener("blur", hide);
    onCleanup(() => {
      list.removeEventListener("pointermove", move);
      list.removeEventListener("pointerleave", hideSoon);
      for (const type of ["pointerdown", "dragstart", "contextmenu", "focusout"]) list.removeEventListener(type, hide);
      list.removeEventListener("focusin", focus);
      document.removeEventListener("keydown", key, true);
      window.removeEventListener("scroll", scroll, true);
      window.removeEventListener("blur", hide);
      cancelOpen();
      cancelClose();
    });
  });

  return (
    <Show when={shown()}>
      {(open) => (
        <Portal>
          <div ref={card} role="tooltip" class="tooltip tooltip-rich row-hover" style={{ left: `${open().left}px` }} onPointerEnter={cancelClose} onPointerLeave={hideSoon}>
            <div class="tooltip-rich-title">{open().tip().title}</div>
            <For each={open().tip().lines}>{(line) => <div class="tooltip-rich-line">{line}</div>}</For>
          </div>
        </Portal>
      )}
    </Show>
  );
}
