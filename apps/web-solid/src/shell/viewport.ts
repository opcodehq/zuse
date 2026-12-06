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
  // A pinch zoom is not a keyboard: its height is the zoomed-in part of the page, not the space the keyboard leaves.
  // iOS also zooms on focus, but only for a field under 16px, so those fields are 16px on iOS (composer.css).
  if (!viewport || viewport.scale > 1.01) return;
  setVar("--app-height", `${viewport.height}px`);
  const layoutHeight = root.clientHeight;
  // Only iOS leaves the layout taller than the visible area. The margin keeps a browser toolbar from counting.
  keyboardOpen = viewport.height < layoutHeight - 80;
  // The browser pans the visible area down the page to show the focused field. The root follows the pan.
  setVar("--app-top", viewport.offsetTop > 0 ? `0 ${viewport.offsetTop}px` : null);
};

// iOS can scroll the document by the height of the keyboard even with overflow: hidden. That drags the app out of
// place and shows the empty page behind it. While the keyboard is open, a touch drag that would scroll the document
// is cancelled. A drag inside an element that can scroll still works, except at its edge, where iOS would pass the
// rest of the drag on to the document.
let touchStartX = 0;
let touchStartY = 0;

const scrollableAncestor = (start: EventTarget | null): Element | null => {
  for (let el = start instanceof Element ? start : null; el && el !== document.body; el = el.parentElement) {
    const { overflowY } = getComputedStyle(el);
    if ((overflowY === "auto" || overflowY === "scroll") && el.scrollHeight > el.clientHeight) return el;
  }
  return null;
};

document.addEventListener(
  "touchstart",
  (event) => {
    touchStartX = event.touches[0]?.clientX ?? 0;
    touchStartY = event.touches[0]?.clientY ?? 0;
  },
  { passive: true },
);

document.addEventListener(
  "touchmove",
  (event) => {
    const touch = event.touches[0];
    if (!keyboardOpen || !touch || event.touches.length !== 1) return; // a pinch is not a scroll
    const dx = touch.clientX - touchStartX;
    const dy = touch.clientY - touchStartY;
    if (Math.abs(dx) > Math.abs(dy)) return; // sideways: the page never scrolls that way
    const scroller = scrollableAncestor(event.target);
    if (scroller) {
      const atTop = scroller.scrollTop <= 0;
      const atBottom = scroller.scrollTop + scroller.clientHeight >= scroller.scrollHeight - 1;
      if (!(dy > 0 && atTop) && !(dy < 0 && atBottom)) return;
    }
    event.preventDefault();
  },
  { passive: false },
);

if (window.visualViewport) {
  window.visualViewport.addEventListener("resize", sync);
  window.visualViewport.addEventListener("scroll", sync);
  sync();
}
