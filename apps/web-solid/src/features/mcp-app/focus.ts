// A page in a frame can take the keyboard at any time, and then reads what the person types next. It may only have it
// after they clicked in it or went there with Tab. One that takes it unasked is inert until they turn to it again.

const TYPING_MS = 500;
const TAB_MS = 1_000;

/** Keep the keyboard from `frame` until the person gives it. `clicked` tells whether they just clicked inside. */
export function guardFocus(frame: HTMLIFrameElement, clicked: () => Promise<boolean>): () => void {
  const listeners = new AbortController();
  const options = { capture: true, signal: listeners.signal };
  let key = { name: "", at: -Infinity };
  let left: { element: HTMLElement; at: number } | null = null;

  const wake = () => { frame.inert = false; };
  const giveBack = (before?: HTMLElement) => {
    if (document.activeElement !== frame) return;
    frame.inert = true;
    window.focus();
    before?.focus({ preventScroll: true });
  };

  document.addEventListener("keydown", event => {
    // Escape leaves full screen, and a click in the page may follow at once.
    if (event.key !== "Escape") key = { name: event.key, at: performance.now() };
    if (event.key === "Tab") wake();
  }, options);
  document.addEventListener("focusout", event => {
    if (event.target instanceof HTMLElement) left = { element: event.target, at: performance.now() };
  }, options);
  // An inert frame lets the pointer through to what is around it.
  for (const type of ["pointermove", "pointerdown"] as const) frame.parentElement?.addEventListener(type, wake, options);
  window.addEventListener("blur", () => {
    if (document.activeElement !== frame || frame.closest("dialog:modal")) return;
    const now = performance.now();
    const before = left && now - left.at < 100 ? left.element : undefined;
    if (key.name === "Tab" && now - key.at < TAB_MS) return;
    // The move has to be over first: inside its own event it can't be undone.
    if (now - key.at < TYPING_MS) setTimeout(giveBack, 0, before);
    else void clicked().then(yes => { if (!yes) giveBack(before); });
  }, options);
  return () => listeners.abort();
}
