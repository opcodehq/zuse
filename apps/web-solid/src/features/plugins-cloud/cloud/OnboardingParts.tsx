// Pieces shared by onboarding and the settings pages that reuse its sign-in dialogs.
import { Icon } from "@/ui/Icon";
import { GlyphSpinner } from "@/ui/loaders";
import { type JSX } from "@solidjs/web";
import { onCleanup, Show } from "solid-js";
import "./onboarding.css";

/** The page every way into Zuse is shown on: the question beside the art. */
export function Entrance(props: { label: string; actions?: JSX.Element; wide?: boolean; children: JSX.Element }) {
  return (
    <main class="ob" aria-label={props.label} data-art={props.wide ? "false" : undefined}>
      <section class="ob-pane">
        <header class="ob-top">
          <Icon name="zuse-logo" size={18} />
          <span class="ob-brand">Zuse</span>
          <span class="ob-spacer" />
          {props.actions}
        </header>
        <div class="ob-column" data-wide={props.wide ? "true" : undefined}>{props.children}</div>
      </section>
      <Show when={!props.wide}><div class="ob-art" aria-hidden="true" /></Show>
    </main>
  );
}

export function Step(props: { title: string; sub?: JSX.Element; children?: JSX.Element; footer?: JSX.Element; wide?: boolean }) {
  return (
    <div class="ob-step" data-wide={props.wide ? "true" : undefined}>
      <h1 class="ob-title">{props.title}</h1>
      <Show when={props.sub}><p class="ob-sub">{props.sub}</p></Show>
      <div class="ob-body">{props.children}</div>
      <Show when={props.footer}><div class="ob-foot">{props.footer}</div></Show>
    </div>
  );
}

export function Footer(props: { back?: () => void; skip?: () => void; skipLabel?: string }) {
  return (
    <>
      <Show when={props.back} fallback={<span />}>
        {back => <button type="button" class="ob-quiet" onClick={() => back()()}><Icon name="arrow-left" size={13} /> Back</button>}
      </Show>
      <Show when={props.skip}>{skip => <button type="button" class="ob-quiet" onClick={() => skip()()}>{props.skipLabel ?? "Skip"}</button>}</Show>
    </>
  );
}

export function Primary(props: { children: JSX.Element; onClick: () => void; disabled?: boolean; busy?: boolean; icon?: string }) {
  return (
    <button type="button" class="ob-primary" disabled={props.disabled || props.busy} aria-busy={props.busy ? "true" : undefined} onClick={() => props.onClick()}>
      <Show when={props.busy} fallback={<Show when={props.icon}>{name => <Icon name={name()} size={15} />}</Show>}>
        <GlyphSpinner box={13} cell={1.5} tone="current" decorative />
      </Show>
      {props.children}
    </button>
  );
}

export const ErrorLine = (props: { message: string | null | undefined }) => <Show when={props.message}>{message => <p class="ob-error" role="alert">{message()}</p>}</Show>;

export function Numbered(props: { n: number; label: string; children?: JSX.Element }) {
  return (
    <div class="ob-numbered">
      <span class="ob-n">{props.n}</span>
      <span class="ob-numbered-label">{props.label}</span>
      <Show when={props.children}><span class="ob-numbered-action">{props.children}</span></Show>
    </div>
  );
}

export function Dialog(props: { icon?: JSX.Element; title: string; wide?: boolean; onClose: () => void; children: JSX.Element }) {
  const onKey = (event: KeyboardEvent) => { if (event.key === "Escape") props.onClose(); };
  document.addEventListener("keydown", onKey);
  onCleanup(() => document.removeEventListener("keydown", onKey));
  return (
    <div class="ob-scrim" onMouseDown={event => { if (event.target === event.currentTarget) props.onClose(); }}>
      <div class="ob-dialog" data-wide={props.wide ? "true" : undefined} role="dialog" aria-modal="true" aria-label={props.title}>
        <div class="ob-dialog-head">
          <Show when={props.icon} fallback={<h2 class="ob-dialog-title">{props.title}</h2>}><span class="ob-mark ob-mark-lg">{props.icon}</span></Show>
          <button type="button" class="ob-close" aria-label="Close" onClick={() => props.onClose()}><Icon name="close" size={14} /></button>
        </div>
        <Show when={props.icon}><h2 class="ob-dialog-title">{props.title}</h2></Show>
        {props.children}
      </div>
    </div>
  );
}

export function IconTile(props: { icon: string }) {
  return <span class="ob-mark"><Icon name={props.icon} size={16} /></span>;
}
export const Note = (props: { children: JSX.Element }) => <p class="ob-note">{props.children}</p>;
export const Waiting = (props: { children: JSX.Element }) => (
  <div class="ob-wait" role="status"><GlyphSpinner box={13} cell={1.5} decorative /><span>{props.children}</span></div>
);
export const Connected = (props: { label?: string }) => <span class="ob-connected"><Icon name="check" size={13} />{props.label ?? "Connected"}</span>;
export function ListRow(props: { mark?: JSX.Element; title: JSX.Element; sub?: JSX.Element; children?: JSX.Element }) {
  return (
    <div class="ob-row">
      {props.mark}
      <span class="ob-row-text">
        <span class="ob-row-title">{props.title}</span>
        <Show when={props.sub}><span class="ob-row-sub">{props.sub}</span></Show>
      </span>
      {props.children}
    </div>
  );
}
