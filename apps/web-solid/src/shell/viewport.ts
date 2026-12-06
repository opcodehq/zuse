// Fits the app to the visible part of the page. A phone keyboard covers the bottom of the page. Browsers answer
// in one of two ways: they pan the visual viewport (iOS Safari), or they shrink only the visual viewport (Android).
// In both cases the whole chat card moves up. Here the root takes the visible height, so the card shrinks and
// the composer stays in view.
const root = document.documentElement;

const sync = () => {
  const viewport = window.visualViewport;
  // A pinch zoom is not a keyboard: its height is the zoomed-in part of the page, not the space the keyboard leaves.
  // iOS also zooms on focus, but only for a field under 16px, so those fields are 16px on iOS (composer.css).
  if (!viewport || viewport.scale > 1.01) return;
  root.style.setProperty("--app-height", `${viewport.height}px`);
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
