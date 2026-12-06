// Fits the app to the visible part of the page. A phone keyboard covers the bottom of the page. Browsers answer
// in one of two ways: they pan the visual viewport (iOS Safari), or they shrink only the visual viewport (Android).
// In both cases the whole chat card moves up. Here the root takes the visible height, so the card shrinks and
// the composer stays in view.
const root = document.documentElement;

const sync = () => {
  const viewport = window.visualViewport;
  if (!viewport) return;
  // The height is in zoomed pixels, so times the scale it is the height at 100% zoom. A pinch zoom (or the zoom iOS
  // adds to a focused field under 16px) then keeps the app height, and only the keyboard changes it.
  root.style.setProperty("--app-height", `${viewport.height * viewport.scale}px`);
  // The browser pans the page to show the focused field. Move the root with the pan, so the card keeps its place.
  if (viewport.offsetTop > 0) root.style.setProperty("--app-top", `0 ${viewport.offsetTop}px`);
  else root.style.removeProperty("--app-top");
  if (window.scrollY) window.scrollTo(0, 0);
};

if (window.visualViewport) {
  window.visualViewport.addEventListener("resize", sync);
  window.visualViewport.addEventListener("scroll", sync);
  sync();
}
