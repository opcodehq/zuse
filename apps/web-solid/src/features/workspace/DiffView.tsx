// A virtualized unified diff: file headers, notices, hunks and numbered lines.
// Only the visible rows exist in the DOM, so a large patch costs what fits on screen.
import { Icon } from "@/ui/Icon";
import { providerMarkdownHtml } from "@/ui/markdown";
import { IconButton } from "@/ui/primitives";
import { createVirtualizer } from "@/ui/virtualizer";
import { createEffect, createMemo, createSignal, For, Show, untrack } from "solid-js";
import { diffRows, type DiffRow, type FileDiff } from "./diff";
import { DiffStat, FileIcon, statusTone } from "./parts";
import { cleanBody } from "./feedback";
import { basename, dirname, timeAgo } from "./util";

/** A GitHub review thread anchored to a line on the new side of the diff. */
export interface DiffThread {
  id: string;
  path: string;
  line?: number | null;
  isResolved: boolean;
  isOutdated: boolean;
  comments: { id: string; author: { login: string }; body: string; createdAt: string }[];
}
/** Scroll to and highlight lines `line`..`end`; change `key` to jump again to the same place. */
export interface DiffFocus {
  path: string;
  line: number;
  end?: number;
  key: number;
}

/** Leading indentation and the code after it, so wrapped lines continue under the code, not at the margin. */
function splitIndent(text: string): [string, string] {
  const indent = /^[ \t]*/.exec(text)?.[0] ?? "";
  return indent.length === text.length ? ["", text] : [indent, text.slice(indent.length)];
}

const FILE_ROW = 34;
const LINE_ROW = 20;

export function DiffView(props: { files: FileDiff[]; threads?: DiffThread[] | null; focus?: DiffFocus | null; wrap?: boolean; onOpenFile?: (path: string) => void; label: string }) {
  const [collapsed, setCollapsed] = createSignal<ReadonlySet<string>>(new Set());
  const rows = createMemo(() => diffRows(props.files, collapsed()));
  const threadsAt = createMemo(() => {
    const map = new Map<string, DiffThread[]>();
    for (const t of props.threads ?? []) {
      if (t.isOutdated || !t.line) continue;
      const key = `${t.path}:${t.line}`;
      map.set(key, [...(map.get(key) ?? []), t]);
    }
    return map;
  });
  let scroller!: HTMLDivElement;

  const virtualizer = createVirtualizer({
    get count() {
      return rows().length;
    },
    getScrollElement: () => scroller,
    estimateSize: (index) => (rows()[index]?.kind === "file" ? FILE_ROW : LINE_ROW),
    overscan: 12,
    getItemKey: (index) => {
      const row = rows()[index];
      return row?.kind === "file" ? `f:${props.files[row.file]?.path}` : index;
    },
  });

  const toggle = (path: string) =>
    setCollapsed((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });

  // Jump to a focused line, expanding its file first.
  createEffect(
    () => props.focus,
    (focus) => {
      if (!focus) return;
      if (untrack(collapsed).has(focus.path)) toggle(focus.path);
      queueMicrotask(() => {
        const index = rows().findIndex((r) => r.kind === "line" && props.files[r.file]?.path === focus.path && r.line.newNo === focus.line);
        const fallback = rows().findIndex((r) => r.kind === "file" && props.files[r.file]?.path === focus.path);
        const target = index >= 0 ? index : fallback;
        if (target >= 0) virtualizer.scrollToIndex(target, { align: "center" });
      });
    },
  );

  const allCollapsed = () => props.files.length > 0 && props.files.every((f) => collapsed().has(f.path));

  return (
    <div class="ws-diff">
      <div class="ws-diff-tools">
        <span class="ws-muted ws-grow">{props.label}</span>
        <IconButton
          icon="fold-vertical"
          active={allCollapsed()}
          label={allCollapsed() ? "Expand all files" : "Collapse all files"}
          size="sm"
          iconSize={14}
          onClick={() => setCollapsed(allCollapsed() ? new Set<string>() : new Set(props.files.map((f) => f.path)))}
        />
      </div>
      <div class="ws-diff-scroll" ref={scroller} data-wrap={props.wrap ? "true" : undefined} tabindex={0} aria-label={props.label}>
        <div class="ws-diff-sizer" style={{ height: `${virtualizer.getTotalSize()}px` }}>
          <For each={virtualizer.getVirtualItems()}>
            {(item) => {
              const row = () => rows()[item.index];
              return (
                <Show when={row()}>
                  {(r) => (
                    <div
                      class="ws-diff-row"
                      data-index={item.index}
                      ref={(el) => queueMicrotask(() => el.isConnected && virtualizer.measureElement(el))}
                      style={{ transform: `translateY(${item.start}px)` }}
                    >
                      <Row row={r()} files={props.files} collapsed={collapsed()} onToggle={toggle} onOpenFile={props.onOpenFile} threadsAt={threadsAt()} focus={props.focus} />
                    </div>
                  )}
                </Show>
              );
            }}
          </For>
        </div>
      </div>
    </div>
  );
}

function Row(props: { row: DiffRow; files: FileDiff[]; collapsed: ReadonlySet<string>; onToggle: (path: string) => void; onOpenFile?: (path: string) => void; threadsAt: Map<string, DiffThread[]>; focus?: DiffFocus | null }) {
  const file = () => props.files[props.row.file]!;
  return (
    <>
      <Show when={props.row.kind === "file"}>
        <div class="ws-diff-file">
          <button
            type="button"
            class="ws-diff-file-toggle"
            aria-expanded={(!props.collapsed.has(file().path)) ? "true" : "false"}
            aria-label={`${file().path}, ${props.collapsed.has(file().path) ? "expand" : "collapse"}`}
            onClick={() => props.onToggle(file().path)}
          >
            <Icon name={props.collapsed.has(file().path) ? "alt-arrow-right" : "alt-arrow-down"} size={11} class="ws-faint" />
            <FileIcon name={basename(file().path)} />
            <span class="ws-diff-file-name" data-tone={statusTone(file().status)}>{basename(file().path)}</span>
            <span class="ws-truncate ws-faint">{dirname(file().path)}</span>
          </button>
          <DiffStat additions={file().additions} deletions={file().deletions} />
          <Show when={props.onOpenFile && file().status !== "deleted"}>
            <IconButton icon="document" label={`Open ${basename(file().path)}`} size="sm" iconSize={14} onClick={() => props.onOpenFile?.(file().path)} />
          </Show>
        </div>
      </Show>
      <Show when={props.row.kind === "notice" && props.row}>
        {(r) => <div class="ws-diff-notice">{(r() as { text: string }).text}</div>}
      </Show>
      <Show when={props.row.kind === "hunk" && props.row}>
        {(r) => <div class="ws-diff-hunk">{(r() as { text: string }).text}</div>}
      </Show>
      <Show when={props.row.kind === "line" && props.row}>
        {(r) => {
          const line = () => (r() as Extract<DiffRow, { kind: "line" }>).line;
          const threads = () => (line().newNo != null && line().kind !== "del" ? props.threadsAt.get(`${file().path}:${line().newNo}`) : undefined) ?? [];
          const focused = () => {
            const f = props.focus;
            const no = line().newNo;
            return !!f && f.path === file().path && no != null && line().kind !== "del" && no >= f.line && no <= (f.end ?? f.line);
          };
          const parts = () => splitIndent(line().text);
          return (
            <>
              <div class="ws-diff-line" data-kind={line().kind} data-focus={focused() ? "" : undefined}>
                {/* One number column: the new line, or the old one for a deletion. */}
                <span class="ws-diff-no">{(line().kind === "del" ? line().oldNo : (line().newNo ?? line().oldNo)) ?? ""}</span>
                <span class="ws-diff-mark" aria-hidden="true">{line().kind === "add" ? "+" : line().kind === "del" ? "−" : ""}</span>
                <span class="ws-diff-text">
                  <span class="ws-diff-indent">{parts()[0]}</span>
                  <span class="ws-diff-code">{parts()[1] || " "}</span>
                </span>
              </div>
              <For each={threads()}>{(thread) => <InlineThread thread={thread} />}</For>
            </>
          );
        }}
      </Show>
    </>
  );
}

/** A review thread under the line it comments on, as GitHub shows it. */
function InlineThread(props: { thread: DiffThread }) {
  return (
    <div class="ws-diff-thread" data-resolved={props.thread.isResolved ? "" : undefined}>
      <For each={props.thread.comments}>
        {(comment) => (
          <article class="ws-diff-comment">
            <header>
              <strong>{comment.author.login}</strong>
              <span class="ws-faint">{timeAgo(comment.createdAt)}</span>
              <Show when={props.thread.isResolved}>
                <span class="ws-faint">· Resolved</span>
              </Show>
            </header>
            {/* eslint-disable-next-line solid/no-innerhtml -- providerMarkdownHtml output is DOMPurify-sanitized */}
            <div class="ws-markdown" innerHTML={providerMarkdownHtml(cleanBody(comment.body))} />
          </article>
        )}
      </For>
    </div>
  );
}
