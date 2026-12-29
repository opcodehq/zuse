// Written commit messages and pull request text. Same behaviour as crates/viewport/src/git_controls/writing.rs: the
// field stays as it is until text arrives, and Git keeps refreshing meanwhile.
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { state } from "@/core/store";
import { Icon } from "@/ui/Icon";
import { GlyphSpinner } from "@/ui/loaders";
import type { JSX } from "@solidjs/web";
import { createEffect, createSignal, For, onCleanup, Show } from "solid-js";
import { errorText, type Target } from "./store";
import type { GitText, GitTextKind } from "./types";

const CAPABILITY = "git-text-v1";
/** Longer than the host gives the model, so its own explanation wins. */
const DEADLINE_MS = 75_000;

type Outcome = { kind: "running" } | { kind: "failed"; error: string } | { kind: "replaced"; typed: GitText; written: GitText };

export interface Writer {
  /** Whether the chat's computer can write text. */
  offered(): boolean;
  start(): void;
  stop(): void;
  outcome(): Outcome | null;
  /** Being written, with nothing typed yet. */
  awaiting(): boolean;
  undo(): void;
}

const same = (a: GitText, b: GitText) => a.title === b.title && a.body === b.body;

/** Writes one field, or the pair a pull request has. `write` returns what `read` will answer from then on. */
export function createWriter(options: { target: () => Target; kind: () => GitTextKind; read: () => GitText; write: (text: GitText) => GitText }): Writer {
  const [outcome, setOutcome] = createSignal<Outcome | null>(null);
  let request: AbortController | null = null;
  const stop = () => {
    request?.abort();
    request = null;
    setOutcome(null);
  };
  onCleanup(() => request?.abort());
  // Text for another base than the one asked about is no use.
  createEffect(() => JSON.stringify(options.kind()), () => { if (request) stop(); }, { defer: true });

  const start = () => {
    stop();
    const target = options.target();
    const mine = new AbortController();
    request = mine;
    setOutcome({ kind: "running" });
    const settle = (next: Outcome | null) => {
      clearTimeout(deadline);
      if (request !== mine) return;
      request = null;
      setOutcome(next);
    };
    const deadline = setTimeout(() => {
      settle({ kind: "failed", error: "Writing took too long. Try again." });
      mine.abort();
    }, DEADLINE_MS);
    rpc
      .call<GitText>(M.WRITE_GIT_TEXT, { chatId: target.chatId, cwd: target.cwd, targetDeviceId: target.deviceId, text: options.kind() }, { signal: mine.signal })
      .then(
        (text) => {
          if (request !== mine) return;
          const typed = options.read();
          const written = options.write(text);
          settle(!(typed.title || typed.body) || same(typed, written) ? null : { kind: "replaced", typed, written });
        },
        (error) => settle({ kind: "failed", error: errorText(error) }),
      );
  };

  return {
    offered: () => !!state.devices[options.target().deviceId ?? state.localDeviceId ?? ""]?.capabilities?.includes(CAPABILITY),
    start,
    stop,
    // Once the written text is edited, undoing would lose the edit.
    outcome: () => {
      const now = outcome();
      return now?.kind === "replaced" && !same(options.read(), now.written) ? null : now;
    },
    awaiting: () => outcome()?.kind === "running" && same(options.read(), { title: "", body: "" }),
    undo: () => {
      const now = outcome();
      if (now?.kind === "replaced") options.write(now.typed);
      setOutcome(null);
    },
  };
}

/** Text of a card that Zuse can write. Until it arrives, an empty field shows lines where it will be. */
export function Prose(props: { writer: Writer; lines: number; ruled?: boolean; children: JSX.Element }) {
  return (
    <div class="ws-prose" data-ruled={props.ruled ? "" : undefined}>
      {props.children}
      <Show when={props.writer.awaiting()}>
        <div class="ws-prose-lines" aria-hidden="true">
          <For each={Array.from({ length: props.lines }, (_, line) => line)}>{() => <span />}</For>
        </div>
      </Show>
    </div>
  );
}

/** Writes the field, or stops while it is being written. */
export function WriteButton(props: { writer: Writer; label: string; disabled?: boolean }) {
  return (
    <Show when={props.writer.offered()}>
      <Show
        when={props.writer.outcome()?.kind === "running"}
        fallback={
          <button type="button" class="btn ws-write" data-size="sm" title={props.label} aria-label={props.label} disabled={props.disabled || state.connection.kind !== "connected"} onClick={() => props.writer.start()}>
            <Icon name="magic-stick-3" size={14} class="ws-wand" />
            Write
          </button>
        }
      >
        <button type="button" class="btn ws-write" data-size="sm" onClick={() => props.writer.stop()}>
          <GlyphSpinner cell={1.75} decorative />
          Stop
        </button>
      </Show>
    </Show>
  );
}

/** What became of the last request, between its field and the buttons. */
export function WritingNote(props: { writer: Writer }) {
  const failed = () => {
    const now = props.writer.outcome();
    return now?.kind === "failed" ? now.error : null;
  };
  return (
    <>
      <Show when={failed()}>
        <div class="ws-prose-note ws-danger" role="alert">{failed()}</div>
      </Show>
      <Show when={props.writer.outcome()?.kind === "replaced"}>
        <div class="ws-prose-note ws-muted" role="status">
          Replaced what you typed. <button type="button" class="ws-link" onClick={() => props.writer.undo()}>Undo</button>
        </div>
      </Show>
    </>
  );
}
