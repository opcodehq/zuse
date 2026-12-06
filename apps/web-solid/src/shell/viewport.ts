// Fits the app to the visible part of the page when a phone keyboard opens. Without it the whole chat card moves up
// with the page. Android Chrome shrinks the layout viewport (see interactive-widget in index.html), so the root
// already has the right height there. iOS Safari keeps the layout viewport at full height, shrinks only the visual
// viewport, and lets the document scroll under the keyboard. The root takes the visible height, so the card shrinks
// and the composer stays in view.
const root = document.documentElement;

let keyboardOpen = false;

const setVar = (name: string, value: string | null) => {
  if (root.style.getPropertyValue(name) === (value ?? "")) return;
  if (value === null) root.style.removeProperty(name);
  else root.style.setProperty(name, value);
};

/** Sizes the root to the visible area. */
const sync = () => {
  const viewport = window.visualViewport;
  // A zoom is not a keyboard: the height is the zoomed-in part of the page, not the space the keyboard leaves. iOS
  // zooms on focus when a field has text under 16px. The app waits until the user zooms out.
  if (!viewport || zoomed()) return;
  setVar("--app-height", `${viewport.height}px`);
  const layoutHeight = root.clientHeight;
  // Only iOS leaves the layout taller than the visible area. The margin keeps a browser toolbar from counting.
  keyboardOpen = viewport.height < layoutHeight - 80;
  // The browser pans the visible area down the page to show the focused field. The root follows the pan.
  setVar("--app-top", viewport.offsetTop > 0 ? `0 ${viewport.offsetTop}px` : null);
};

// iOS can scroll the document by the height of the keyboard even with overflow: hidden. That drags the app out of
// place and shows the empty page behind it. While the keyboard is open, a touch drag that would scroll the document
// is cancelled. A drag still works when an element under the finger can scroll the way the finger moves; at its edge,
// iOS would pass the rest of the drag on to the document, so the drag is cancelled when no element can take it.
let touchStartX = 0;
let touchStartY = 0;
let touchLastY = 0;

const zoomed = () => (window.visualViewport?.scale ?? 1) > 1.01;

/** True when an element under the finger can scroll the way the finger moves. dy > 0 is a drag down. */
const canScroll = (start: EventTarget | null, dy: number): boolean => {
  for (let el = start instanceof Element ? start : null; el && el !== document.body; el = el.parentElement) {
    const { overflowY } = getComputedStyle(el);
    if (overflowY !== "auto" && overflowY !== "scroll") continue;
    if (dy > 0 ? el.scrollTop > 0 : el.scrollTop + el.clientHeight < el.scrollHeight - 1) return true;
  }
  return false;
};

document.addEventListener(
  "touchstart",
  (event) => {
    touchStartX = event.touches[0]?.clientX ?? 0;
    touchStartY = event.touches[0]?.clientY ?? 0;
    touchLastY = touchStartY;
  },
  { passive: true },
);

document.addEventListener(
  "touchmove",
  (event) => {
    const touch = event.touches[0];
    if (!touch) return;
    const step = touch.clientY - touchLastY; // the latest move, so a drag that turns around counts as it turns
    touchLastY = touch.clientY;
    if (!keyboardOpen || zoomed() || event.touches.length !== 1) return; // a zoomed page pans; a pinch is not a scroll
    if (Math.abs(touch.clientX - touchStartX) > Math.abs(touch.clientY - touchStartY)) return; // sideways
    if (step === 0 || canScroll(event.target, step)) return;
    event.preventDefault();
  },
  { passive: false },
);

if (window.visualViewport) {
  window.visualViewport.addEventListener("resize", sync);
  window.visualViewport.addEventListener("scroll", sync);
  sync();
}
