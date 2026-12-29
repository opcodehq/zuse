// Small presentational pieces shared by workspace surfaces.
import { createAvatar } from "@/core/avatar";
import { Icon } from "@/ui/Icon";
import { type JSX } from "@solidjs/web";
import { For, Show } from "solid-js";
import { fileIconUrl } from "./fileIcons";
import type { ChangeRequestState, GitFileState } from "./types";

export function DiffStat(props: { additions: number; deletions: number }) {
  return (
    <span class="ws-diffstat" aria-label={`${props.additions} additions, ${props.deletions} deletions`}>
      <span class="ws-add">+{props.additions}</span>
      <span class="ws-del">−{props.deletions}</span>
    </span>
  );
}

export function PrStateIcon(props: { state: ChangeRequestState | string; draft?: boolean; size?: number }) {
  const name = () => {
    const s = props.state.toLowerCase();
    if (s === "merged") return "git-state-merged";
    if (s === "closed") return "git-state-closed";
    return props.draft ? "git-state-draft" : "git-state-open";
  };
  const tone = () => {
    const s = props.state.toLowerCase();
    return s === "merged" ? "merged" : s === "closed" ? "danger" : props.draft ? "muted" : "success";
  };
  return <Icon name={name()} size={props.size ?? 14} class="ws-pr-icon" data-tone={tone()} label={props.draft ? `Draft, ${props.state}` : props.state} />;
}

/** A section's label, count and chevron, with its actions on the right. */
export function SectionHead(props: { label: string; count: number; open: boolean; onToggle: () => void; children?: JSX.Element }) {
  return (
    <div class="ws-pr-section-head">
      <button type="button" class="ws-pr-section-toggle" aria-expanded={props.open ? "true" : "false"} onClick={() => props.onToggle()}>
        {props.label}
        <span class="ws-faint ws-count">{props.count}</span>
        <Icon name={props.open ? "alt-arrow-down" : "alt-arrow-right"} size={12} class="ws-faint" />
      </button>
      <div class="ws-grow" />
      {props.children}
    </div>
  );
}

export function FileIcon(props: { name: string; directory?: boolean; open?: boolean; size?: number }) {
  return (
    <Show
      when={!props.directory}
      fallback={<Icon name={props.open ? "folder-open" : "folder"} size={props.size ?? 14} class="ws-folder-icon" />}
    >
      <img class="ws-file-icon" src={fileIconUrl(props.name)} width={props.size ?? 14} height={props.size ?? 14} alt="" aria-hidden="true" draggable="false" />
    </Show>
  );
}

const LETTERS: Record<GitFileState, string> = {
  added: "A",
  modified: "M",
  deleted: "D",
  renamed: "R",
  copied: "C",
  unmerged: "!",
  untracked: "U",
  typeChanged: "T",
  unchanged: "",
};

export function statusLetter(state: GitFileState) {
  return LETTERS[state] ?? "";
}

/** Tone for a Git state: additions green, deletions red, conflicts warn, the rest modified. */
export function statusTone(state: GitFileState | string) {
  switch (state) {
    case "added":
    case "untracked":
    case "A":
    case "U":
      return "add";
    case "deleted":
    case "D":
      return "del";
    case "unmerged":
    case "!":
      return "warn";
    default:
      return "mod";
  }
}

export function PanelHeader(props: { title: string; children?: JSX.Element; icon?: string }) {
  return (
    <div class="ws-panel-header">
      <Show when={props.icon}>{(name) => <Icon name={name()} size={14} class="ws-muted" />}</Show>
      <h2 class="ws-panel-title">{props.title}</h2>
      <div class="ws-grow" />
      {props.children}
    </div>
  );
}

export function Empty(props: { icon?: string; title: string; detail?: string; children?: JSX.Element }) {
  return (
    <div class="ws-empty">
      <Show when={props.icon}>{(name) => <Icon name={name()} size={20} class="ws-faint" />}</Show>
      <div class="ws-empty-title">{props.title}</div>
      <Show when={props.detail}>
        <div class="ws-empty-detail">{props.detail}</div>
      </Show>
      {props.children}
    </div>
  );
}

const LOADING_ROWS = [58, 74, 46, 66, 52, 70, 40];
/** The shape of what is coming; what comes quickly shows none of it. */
export function Loading(props: { label: string; shape?: "rows" | "page"; rows?: number }) {
  return (
    <div class="ws-loading" data-shape={props.shape ?? "rows"} role="status" aria-label={props.label}>
      <Show when={props.shape !== "page"} fallback={<span class="skeleton" aria-hidden="true" />}>
        <For each={LOADING_ROWS.slice(0, props.rows)}>{(width, i) => <span class="skeleton" aria-hidden="true" style={{ width: `${width}%`, "--i": i() }} />}</For>
      </Show>
    </div>
  );
}

export function Banner(props: { tone?: "danger" | "warning" | "info"; children: JSX.Element; actions?: JSX.Element }) {
  return (
    <div class="ws-banner" data-tone={props.tone ?? "info"} role={props.tone === "danger" ? "alert" : "status"}>
      <Icon name={props.tone === "info" || !props.tone ? "info-circle" : "danger-triangle"} size={14} />
      <div class="ws-grow">{props.children}</div>
      <Show when={props.actions}>
        <div class="ws-banner-actions">{props.actions}</div>
      </Show>
    </div>
  );
}

/** The login's avatar over its initial, which stays when there is no image. */
export function Avatar(props: { login: string }) {
  const owner = () => props.login.replace(/\[bot\]$/, "");
  const src = createAvatar(() => (owner() ? { host: "github.com", login: props.login } : null));
  return (
    <span class="ws-avatar" aria-hidden="true">
      {(owner()[0] ?? "?").toUpperCase()}
      <Show when={src()}>{(url) => <img src={url()} alt="" />}</Show>
    </span>
  );
}
