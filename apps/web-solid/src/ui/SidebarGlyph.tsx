/** Desktop's pane toggle (crates/ui/src/icons.rs sidebar_glyph): two solid plates, the pane's one wider while open. */
export function SidebarGlyph(props: { open: boolean; size?: number; side?: "left" | "right" }) {
  // A plate on the 24-unit grid: x 2 to 22, y 4 to 20, a 1.6 gap, 3.5 corners outside and 0.8 inside.
  const plate = (x: number, w: number, outerRight: boolean) => {
    const l = outerRight ? 0.8 : 3.5, r = outerRight ? 3.5 : 0.8, x2 = x + w;
    return `M${x + l} 4H${x2 - r}A${r} ${r} 0 0 1 ${x2} ${4 + r}V${20 - r}A${r} ${r} 0 0 1 ${x2 - r} 20H${x + l}A${l} ${l} 0 0 1 ${x} ${20 - l}V${4 + l}A${l} ${l} 0 0 1 ${x + l} 4Z`;
  };
  const pane = () => (props.open ? 7.5 : 3.5);
  const path = () => {
    const rest = 20 - pane() - 1.6;
    return props.side === "left"
      ? plate(2, pane(), false) + plate(22 - rest, rest, true)
      : plate(2, rest, false) + plate(22 - pane(), pane(), true);
  };
  return <svg aria-hidden="true" width={props.size ?? 16} height={props.size ?? 16} viewBox="0 0 24 24" fill="currentColor"><path d={path()} /></svg>;
}
