import { icons as shared, style as iconStyle } from "virtual:zuse-control-icons";
import { omit } from "solid-js";
// Desktop assets are shared with the DOM client; the shared set takes precedence.
import { type JSX } from "@solidjs/web";

// Vite reads glob options statically, so each call spells them out.
const local = import.meta.glob("../../../../crates/ui/assets/icons/*.svg", { query: "?raw", import: "default", eager: true }) as Record<string, string>;
export { iconStyle };

/** gpui rasterizes an icon at twice its device size and samples it down, so the 16-cell dither glyphs
 *  read as smooth tones there; crisp edges at 14px drop whole cells instead. The SVG's own size gives
 *  way to the box the Icon sets. */
const prepare = (svg: string) =>
  svg.replace(/<svg[^>]*>/, (tag) => tag.replace(/\s(?:width|height|shape-rendering)="[^"]*"/g, "").replace("<svg", '<svg width="100%" height="100%"'));

const icons = new Map(
  [...Object.entries(local), ...Object.entries(shared)].map(([path, svg]) => [path.includes("/") ? path.slice(path.lastIndexOf("/") + 1, -4) : path, prepare(svg)]),
);

// Desktop renamed these controls while older web surfaces still use the semantic names.
const aliases: Record<string, string> = {
  "git-merge": "git-lane-merge",
  "git-branch": "git-lane-branch",
  "pull-request": "git-lane-pr",
  "menu-dots": "more-horizontal",
  "fork": "fork-split",
  "codex-mark": "codex-brand",
};
const iconName = (name: string) => aliases[name] ?? name;
export type IconName = string;

export function iconSvg(name: string) {
  return icons.get(iconName(name)) ?? "";
}

export function hasIcon(name: string) {
  return icons.has(iconName(name));
}

export function Icon(props: { name: IconName; size?: number; label?: string } & JSX.HTMLAttributes<HTMLSpanElement>) {
  const rest = omit(props, "name", "size", "label", "style");
  const size = () => `${props.size ?? 16}px`;
  return (
    <span
      {...rest}
      data-icon={iconName(props.name)}
      data-icon-missing={hasIcon(props.name) ? undefined : "true"}
      data-icon-style={iconStyle}
      role={props.label ? "img" : undefined}
      aria-label={props.label}
      aria-hidden={(props.label ? undefined : true) == null ? undefined : (props.label ? undefined : true) ? "true" : "false"}
      style={{ display: "inline-flex", width: size(), height: size(), "flex-shrink": 0, ...(props.style as JSX.CSSProperties) }}
      // eslint-disable-next-line solid/no-innerhtml -- trusted SVGs bundled from the repository
      innerHTML={icons.get(iconName(props.name)) ?? icons.get("info-circle") ?? ""}
    />
  );
}
