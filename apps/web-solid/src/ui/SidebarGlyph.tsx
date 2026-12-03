/** The desktop pane toggle (crates/ui/src/icons.rs sidebar_glyph), including its open state. */
export function SidebarGlyph(props: { open: boolean; size?: number }) {
  return <svg aria-hidden="true" width={props.size ?? 16} height={props.size ?? 16} viewBox="0 0 24 24" fill="none">
    <rect x="3" y="4" width="18" height="16" rx="4" stroke="currentColor" stroke-width="1.75" />
    <rect x={props.open ? 12 : 15.75} y="7.5" width={props.open ? 5.5 : 1.75} height="9" rx="0.875" fill="currentColor" />
  </svg>;
}
