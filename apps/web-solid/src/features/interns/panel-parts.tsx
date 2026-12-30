// The pieces every page of an Intern's panel is made of. The native ones are in crates/viewport/src/intern_panel_parts.rs.
import { For, omit, Show } from "solid-js";
import type { JSX } from "@solidjs/web";
import type { Intern } from "@/core/intern-types";
import { Icon } from "@/ui/Icon";
import { avatarOf } from "./Avatar";
import { segments, type progressOf } from "./issues-model";
import { colors } from "./mascots";

/** Black or white, whichever reads better on `color` (0xRRGGBB): `on_solid` in crates/viewport/src/palette.rs. */
function inkOn(color: number): string {
  const linear = (shift: number) => {
    const v = ((color >> shift) & 255) / 255;
    return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * linear(16) + 0.7152 * linear(8) + 0.0722 * linear(0) > 0.179 ? "#000" : "#fff";
}
/** The Intern's own colour and the ink that reads on it, for its stage and identity card. */
export function ownColor(intern: Intern): Record<string, string> {
  const color = (colors.find(c => c.id === avatarOf(intern).color) ?? colors[0]!).body;
  return { "--own": `#${color.toString(16).padStart(6, "0")}`, "--own-ink": inkOn(color) };
}

/** A small filled icon button, used beside every heading. */
export function Chip(props: JSX.ButtonHTMLAttributes<HTMLButtonElement> & { icon: string; label: string; active?: boolean }) {
  const rest = omit(props, "icon", "label", "active");
  return <button type="button" {...rest} class="zp-tool" aria-label={props.label} title={props.label} data-active={props.active ? "true" : undefined}><Icon name={props.icon} size={15} /></button>;
}

export function Heading(props: { title: JSX.Element; children?: JSX.Element }) {
  return <div class="zp-head"><h3>{props.title}</h3><Show when={props.children}><span class="zp-tools">{props.children}</span></Show></div>;
}

/** Done, under way and left, as blocks. */
export function Progress(props: { of: ReturnType<typeof progressOf> }) {
  const label = () => `${props.of.done} of ${props.of.total} done, ${props.of.live} in progress`;
  return <div class="zp-segments" role="img" aria-label={label()}><For each={segments(props.of)} keyed={false}>{kind => <i data-kind={kind()} />}</For></div>;
}
