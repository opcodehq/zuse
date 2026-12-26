// A virtualized diff, stacked or side by side: file headers, notices, hunks and numbered, coloured lines.
// Only the visible rows exist in the DOM, so a large patch costs what fits on screen. Rows and sizes follow
// crates/ui/src/changes.rs.
import { Icon } from "@/ui/Icon";
import { providerMarkdownHtml } from "@/ui/markdown";
import { IconButton } from "@/ui/primitives";
import { createVirtualizer } from "@/ui/virtualizer";
import { createEffect, createMemo, createSignal, For, Show, untrack } from "solid-js";
import { diffRows, hunkParts, lineSegments, textRuns, type DiffLine, type DiffRow, type FileDiff, type LinePair, type TextRun, type Token } from "./diff";
import { fileColors } from "./diff-colors";
import { cleanBody } from "./feedback";
import { FileIcon } from "./parts";
import { covers, startsAt, threadIndex, type DiffFocus, type DiffThread } from "./placement";
import { basename, dirname, timeAgo } from "./util";

const ROW_SIZE: Record<DiffRow["kind"], number> = { file: 38, notice: 24, hunk: 28, line: 21, pair: 21, end: 8 };

export interface DiffViewProps {
  files: FileDiff[];
  label: string;
  threads?: DiffThread[] | null;
  focus?: DiffFocus | null;
  wrap?: boolean;
  split?: boolean;
  /** Mark the words that changed inside a line. */
  words?: boolean;
  /** Folding held by the owner, so its toolbar can fold every file. Left out, files start open and fold here. */
  collapsed?: (path: string) => boolean;
  onToggle?: (path: string) => void;
  /** Review marks: a status glyph and a "Viewed" box on each file. */
  viewed?: (file: FileDiff) => boolean;
  onViewed?: (file: FileDiff) => void;
  onOpenFile?: (path: string) => void;
}

export function DiffView(props: DiffViewProps) {
  const [folded, setFolded] = createSignal<ReadonlySet<string>>(new Set());
  const collapsed = (path: string) => props.collapsed?.(path) ?? folded().has(path);
  const toggle = (path: string) => {
    if (props.onToggle) return props.onToggle(path);
    setFolded((prev) => {
      const next = new Set(prev);
      if (!next.delete(path)) next.add(path);
      return next;
    });
  };
  const rows = createMemo(() => diffRows(props.files, collapsed, props.split));
  const threadsAt = createMemo(() => threadIndex(props.threads));
  let scroller!: HTMLDivElement;

  const virtualizer = createVirtualizer({
    get count() {
      return rows().length;
    },
    getScrollElement: () => scroller,
    estimateSize: (index) => ROW_SIZE[rows()[index]?.kind ?? "line"],
    overscan: 12,
    getItemKey: (index) => {
      const row = rows()[index];
      return row?.kind === "file" ? `f:${props.files[row.file]?.path}` : `${props.split ? "s" : "u"}:${index}`;
    },
  });

  // Colour a file when it first opens. A line keeps its colours for as long as it exists.
  const painted = new WeakSet<FileDiff>();
  const colors = new WeakMap<DiffLine, Token[]>();
  const [paint, setPaint] = createSignal(0);
  createEffect(
    () => props.files.filter((file) => !collapsed(file.path)),
    (open) => {
      for (const file of open) {
        if (painted.has(file)) continue;
        painted.add(file);
        void fileColors(file).then((lines) => {
          for (const [line, tokens] of lines) colors.set(line, tokens);
          if (lines.size) setPaint((n) => n + 1);
        });
      }
    },
  );
  const tokensOf = (line: DiffLine) => (paint(), colors.get(line) ?? null);

  // Jump to a focused line, expanding its file first.
  createEffect(
    () => props.focus,
    (focus) => {
      if (!focus) return;
      if (untrack(() => collapsed(focus.path))) toggle(focus.path);
      queueMicrotask(() => {
        const index = rows().findIndex((r) => r.kind === "line" && startsAt(focus, props.files[r.file]?.path ?? "", r.line));
        const fallback = rows().findIndex((r) => r.kind === "file" && props.files[r.file]?.path === focus.path);
        const target = index >= 0 ? index : fallback;
        if (target >= 0) virtualizer.scrollToIndex(target, { align: "center" });
      });
    },
  );

  // While a file's lines pass under the top edge its header stays there.
  const [top, setTop] = createSignal(0);
  const stuck = createMemo(() => {
    const item = virtualizer.getVirtualItems().find((entry) => entry.start <= top() && top() < entry.start + entry.size);
    const row = item && top() > 0 ? rows()[item.index] : undefined;
    return row && row.kind !== "end" && (row.kind !== "file" || !collapsed(props.files[row.file]!.path)) ? props.files[row.file] : undefined;
  });

  const header = (file: () => FileDiff) => (
    <FileHeader
      file={file()}
      collapsed={collapsed(file().path)}
      onToggle={() => toggle(file().path)}
      viewed={props.viewed?.(file())}
      onViewed={props.onViewed && (() => props.onViewed!(file()))}
      onOpen={props.onOpenFile && file().status !== "deleted" ? () => props.onOpenFile!(file().path) : undefined}
    />
  );

  return (
    <div class="ws-diff">
      <div
        class="ws-diff-scroll"
        ref={scroller}
        data-wrap={props.wrap || props.split ? "true" : undefined}
        tabindex={0}
        role="region"
        aria-label={props.label}
        onScroll={(event) => setTop(event.currentTarget.scrollTop)}
      >
        <Show when={stuck()}>{(file) => <div class="ws-diff-stuck">{header(file)}</div>}</Show>
        <div class="ws-diff-sizer" style={{ height: `${virtualizer.getTotalSize()}px` }}>
          <For each={virtualizer.getVirtualItems()}>
            {(item) => (
              <Show when={rows()[item.index]}>
                {(row) => (
                  <div
                    class="ws-diff-row"
                    data-index={item.index}
                    ref={(el) => queueMicrotask(() => el.isConnected && virtualizer.measureElement(el))}
                    style={{ transform: `translateY(${item.start}px)` }}
                  >
                    <Row row={row()} file={props.files[row().file]!} header={header} tokensOf={tokensOf} words={props.words} threadsAt={threadsAt()} focus={props.focus} />
                  </div>
                )}
              </Show>
            )}
          </For>
        </div>
      </div>
    </div>
  );
}

const STATUS = { added: "Added", modified: "Modified", deleted: "Deleted", renamed: "Renamed" } as const;

function FileHeader(props: { file: FileDiff; collapsed: boolean; viewed?: boolean; onToggle: () => void; onViewed?: () => void; onOpen?: () => void }) {
  return (
    <div class="ws-diff-file" data-collapsed={props.collapsed ? "" : undefined}>
      <button
        type="button"
        class="ws-diff-file-toggle"
        aria-expanded={props.collapsed ? "false" : "true"}
        aria-label={`${props.file.path}, ${props.collapsed ? "expand" : "collapse"}`}
        title={props.file.path}
        onClick={() => props.onToggle()}
      >
        <Icon name={props.collapsed ? "alt-arrow-right" : "alt-arrow-down"} size={13} class="ws-diff-caret" />
        <Show
          when={props.onViewed}
          fallback={
            <>
              <FileIcon name={basename(props.file.path)} />
              <span class="ws-diff-file-name">{basename(props.file.path)}</span>
              <span class="ws-truncate ws-faint">{dirname(props.file.path)}</span>
            </>
          }
        >
          <span class="ws-diff-status" data-status={props.file.status} role="img" aria-label={STATUS[props.file.status]} title={STATUS[props.file.status]}>
            <Show when={props.file.status === "added" || props.file.status === "renamed"}>
              <Icon name={props.file.status === "added" ? "plus" : "arrow-right"} size={10} />
            </Show>
          </span>
          {/* Long paths lose their start, never the file's name. */}
          <span class="ws-diff-path" data-viewed={props.viewed ? "" : undefined}><bdi>{props.file.path}</bdi></span>
        </Show>
      </button>
      <Show when={props.file.binary}><span class="ws-diff-binary">BIN</span></Show>
      <span class="ws-diff-counts" aria-label={`${props.file.additions} additions, ${props.file.deletions} deletions`}>
        <Show when={props.file.additions}><span class="ws-add">+{props.file.additions}</span></Show>
        <Show when={props.file.deletions}><span class="ws-del">−{props.file.deletions}</span></Show>
      </span>
      <Show when={props.onViewed}>
        <button type="button" role="checkbox" class="ws-diff-viewed" aria-checked={props.viewed ? "true" : "false"} aria-label={`Mark ${props.file.path} as viewed`} onClick={() => props.onViewed?.()}>
          <span><Show when={props.viewed}><Icon name="check" size={12} /></Show></span>
          Viewed
        </button>
      </Show>
      <Show when={props.onOpen && !props.collapsed}>
        <IconButton icon="document" label={`Open ${basename(props.file.path)}`} size="sm" iconSize={14} onClick={() => props.onOpen?.()} />
      </Show>
    </div>
  );
}

function Row(props: {
  row: DiffRow;
  file: FileDiff;
  header: (file: () => FileDiff) => unknown;
  tokensOf: (line: DiffLine) => Token[] | null;
  words?: boolean;
  threadsAt: (path: string, line: { oldNo: number | null; newNo: number | null }) => DiffThread[];
  focus?: DiffFocus | null;
}) {
  const text = () => (props.row.kind === "hunk" || props.row.kind === "notice" ? props.row.text : "");
  const code = (line: () => DiffLine) => <Code runs={textRuns(line().text, props.words ? lineSegments(line()) : null, props.tokensOf(line()))} />;
  const threads = (line: () => DiffLine) => (
    <For each={props.threadsAt(props.file.path, line())}>{(thread) => <InlineThread thread={thread} />}</For>
  );
  return (
    <>
      <Show when={props.row.kind === "file"}>{props.header(() => props.file) as never}</Show>
      <Show when={props.row.kind === "notice"}><div class="ws-diff-notice">{text()}</div></Show>
      <Show when={props.row.kind === "hunk"}>
        <div class="ws-diff-hunk">
          <span>{hunkParts(text())[0]}</span>
          <Show when={hunkParts(text())[1]}>{(scope) => <span class="ws-truncate ws-muted">{scope()}</span>}</Show>
        </div>
      </Show>
      <Show when={props.row.kind === "end"}><div class="ws-diff-end" /></Show>
      <Show when={props.row.kind === "pair" && props.row}>
        {(row) => {
          const pair = () => (row() as { pair: LinePair }).pair;
          return (
            <>
              <div class="ws-diff-pair">
                <Half line={pair().left} number={pair().left?.oldNo} code={code} />
                <Half line={pair().right} number={pair().right?.newNo} code={code} />
              </div>
              <Show when={pair().left?.kind === "del" && pair().left}>{(line) => threads(line)}</Show>
              <Show when={pair().right}>{(line) => threads(line)}</Show>
            </>
          );
        }}
      </Show>
      <Show when={props.row.kind === "line" && props.row}>
        {(row) => {
          const line = () => (row() as { line: DiffLine }).line;
          return (
            <Show when={line().kind !== "meta"} fallback={<div class="ws-diff-meta">{line().text}</div>}>
              <div class="ws-diff-line" data-kind={line().kind} data-focus={covers(props.focus, props.file.path, line()) ? "" : undefined}>
                <span class="ws-diff-no" data-side="old">{line().oldNo ?? ""}</span>
                <span class="ws-diff-no" data-side="new">{line().newNo ?? ""}</span>
                <Mark kind={line().kind} />
                {code(line)}
              </div>
              {threads(line)}
            </Show>
          );
        }}
      </Show>
    </>
  );
}

function Half(props: { line: DiffLine | null; number: number | null | undefined; code: (line: () => DiffLine) => unknown }) {
  return (
    <Show when={props.line} fallback={<div class="ws-diff-half" data-empty="" />}>
      {(line) => (
        <div class="ws-diff-half" data-kind={line().kind}>
          <span class="ws-diff-no">{props.number ?? ""}</span>
          <Mark kind={line().kind} />
          {props.code(line) as never}
        </div>
      )}
    </Show>
  );
}

function Mark(props: { kind: DiffLine["kind"] }) {
  return <span class="ws-diff-mark" aria-hidden="true">{props.kind === "add" ? "+" : props.kind === "del" ? "−" : ""}</span>;
}

/** A line's text in its syntax colours, with changed words marked. */
function Code(props: { runs: TextRun[] }) {
  return (
    <span class="ws-diff-code">
      <Show when={props.runs.length} fallback={" "}>
        <For each={props.runs}>
          {(run) => (
            <span class={run.changed ? "ws-diff-word" : undefined} style={{ color: run.color, "font-style": run.style & 1 ? "italic" : undefined }}>{run.text}</span>
          )}
        </For>
      </Show>
    </span>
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
