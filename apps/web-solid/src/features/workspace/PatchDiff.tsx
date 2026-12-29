// A pull request's patch rendered with @pierre/diffs: unified, wrapped, syntax highlighted and
// virtualized across files, with review threads and drafts under the lines they comment on.
// The library loads on first use so it stays out of the main bundle; until then (or if it fails)
// the plain DiffView renders the same patch.
import { resolvedTheme } from "@/shell/theme";
import { Icon } from "@/ui/Icon";
import { IconButton } from "@/ui/primitives";
import type { CodeView, CodeViewDiffItem, DiffLineAnnotation, FileDiffMetadata, SelectedLineRange } from "@pierre/diffs";
import { render, type JSX } from "@solidjs/web";
import { createEffect, createMemo, createSignal, onCleanup, onSettled, Show, untrack } from "solid-js";
import { parsePatch } from "./diff";
import { DiffView } from "./DiffView";
import { focusRange, pierreSide, type DiffFocus, type LineCard, type Side, withinHunk } from "./placement";
import { plural } from "./util";

type Library = typeof import("@pierre/diffs");

let library: Promise<Library> | undefined;
const load = () => (library ??= import("@pierre/diffs"));

export interface PatchDiffProps {
  patch: string;
  label: string;
  focus?: DiffFocus | null;
  /** What sits under lines, and how to draw it. A card keeps its element for as long as its key is here. */
  cards: LineCard[];
  /** How many drafts a file has, for its header while it is folded. */
  drafts: (path: string) => number;
  renderCard: (key: string) => JSX.Element;
  /** Offers a comment button beside every line; pulling it picks a range. */
  onComment?: (lines: { path: string; side: Side; startLine: number; line: number }) => void;
  viewed: (path: string) => "viewed" | "changed" | undefined;
  onViewed: (path: string, viewed: boolean) => void;
}

/** Solid content inside elements the library places. */
function createSlots(draw: (key: string) => JSX.Element) {
  const slots = new Map<string, { element: HTMLElement; dispose: () => void }>();
  onCleanup(() => slots.forEach((slot) => slot.dispose()));
  return {
    element(key: string) {
      let slot = slots.get(key);
      if (!slot) {
        const element = document.createElement("div");
        slot = { element, dispose: render(() => draw(key), element) };
        slots.set(key, slot);
      }
      return slot.element;
    },
    keep(keys: ReadonlySet<string>) {
      for (const [key, slot] of slots) {
        if (keys.has(key)) continue;
        slot.dispose();
        slots.delete(key);
      }
    },
  };
}

export function PatchDiff(props: PatchDiffProps) {
  const [lib, setLib] = createSignal<Library | null>(null);
  const [failed, setFailed] = createSignal(false);
  /** Folds someone chose. The others follow Viewed. */
  const [folds, setFolds] = createSignal<ReadonlyMap<string, boolean>>(new Map());
  const folded = (path: string) => folds().get(path) ?? props.viewed(path) === "viewed";
  const fold = (path: string, value: boolean) => setFolds((prev) => new Map(prev).set(path, value));
  const setViewed = (path: string, viewed: boolean) => {
    fold(path, viewed);
    props.onViewed(path, viewed);
  };
  let host!: HTMLDivElement;
  let view: CodeView<string> | undefined;
  const cards = createSlots((key) => props.renderCard(key));
  const folders = createSlots((path) => (
    <IconButton icon={folded(path) ? "alt-arrow-right" : "alt-arrow-down"} label={`${folded(path) ? "Expand" : "Collapse"} ${path}`} size="sm" iconSize={13} aria-expanded={folded(path) ? "false" : "true"} onClick={() => fold(path, !folded(path))} />
  ));
  const marks = createSlots((path) => (
    <span class="pd-marks">
      <Show when={props.drafts(path)}>{(count) => <span class="ws-review-draft-badge">{plural(count(), "draft")}</span>}</Show>
      <ViewedBox path={path} state={props.viewed(path)} onChange={(viewed) => setViewed(path, viewed)} />
    </span>
  ));

  const files = createMemo<FileDiffMetadata[]>(() => {
    const l = lib();
    if (!l || !props.patch.trim()) return [];
    try {
      return l.parsePatchFiles(props.patch).flatMap((p) => p.files);
    } catch {
      return [];
    }
  });
  /** The library redraws a file only when its version changes. */
  const versions = new Map<string, { fileDiff: FileDiffMetadata; drawn: string; version: number }>();
  const canComment = createMemo(() => !!props.onComment);
  const items = createMemo<CodeViewDiffItem<string>[]>(() => {
    const byPath = new Map<string, DiffLineAnnotation<string>[]>();
    for (const card of props.cards) {
      const list = byPath.get(card.path) ?? [];
      list.push({ side: pierreSide(card.side), lineNumber: card.line, metadata: card.key });
      byPath.set(card.path, list);
    }
    return files().map((fileDiff) => {
      const annotations = byPath.get(fileDiff.name) ?? [];
      const collapsed = folded(fileDiff.name);
      const drawn = JSON.stringify([canComment(), collapsed, annotations]);
      const last = versions.get(fileDiff.name);
      const version = last?.fileDiff === fileDiff && last.drawn === drawn ? last.version : (last?.version ?? 0) + 1;
      versions.set(fileDiff.name, { fileDiff, drawn, version });
      return { id: fileDiff.name, type: "diff", fileDiff, annotations, collapsed, version };
    });
  }, { equals: (a, b) => a.length === b.length && a.every((item, ix) => item.id === b[ix]!.id && item.version === b[ix]!.version) });

  const options = () => ({
    diffStyle: "unified" as const,
    overflow: "wrap" as const,
    theme: { dark: "pierre-dark", light: "pierre-light" },
    themeType: resolvedTheme() === "dark" ? ("dark" as const) : ("light" as const),
    diffIndicators: "bars" as const,
    lineDiffType: "word" as const,
    hunkSeparators: "line-info" as const,
    stickyHeaders: true,
    enableLineSelection: true,
    renderAnnotation: (annotation: { metadata: string }) => cards.element(annotation.metadata),
    renderHeaderPrefix: (file: { name: string }) => folders.element(file.name),
    renderHeaderMetadata: (file: { name: string }) => marks.element(file.name),
    enableGutterUtility: canComment(),
    unsafeCSS: "[data-utility-button] { background-color: var(--action-fill); color: var(--action-text); }",
    onGutterUtilityClick: (range: SelectedLineRange, context: { item: { id: string } }) => {
      // GitHub places a comment on one side of the file: the one it ends on.
      const side = (range.endSide ?? range.side) === "deletions" ? "old" : "new";
      const from = !range.endSide || range.endSide === range.side ? range.start : range.end;
      const hunks = files().find((file) => file.name === context.item.id)?.hunks ?? [];
      // The library selects the lines once this returns, and would keep its button on them.
      queueMicrotask(() => view?.clearSelectedLines());
      props.onComment?.({ path: context.item.id, side, ...withinHunk(hunks, side, from, range.end) });
    },
  });

  onSettled(() => {
    load().then(
      (l) => setLib(() => l),
      () => setFailed(true),
    );
  });

  // Before the items: a file is drawn anew with the options of that moment.
  createEffect(() => [resolvedTheme(), canComment()], () => {
    if (!view) return;
    view.setOptions(untrack(options));
    view.render();
  });
  // Mount once the library and the host exist; later changes only swap items or options.
  createEffect(
    () => [lib(), items()] as const,
    ([l, next]) => {
      if (!l || failed()) return;
      if (!view) {
        view = new l.CodeView<string>(untrack(options));
        view.setup(host);
      }
      view.setItems(next);
      view.render();
      cards.keep(new Set(untrack(() => props.cards).map((card) => card.key)));
    },
  );

  // A clicked finding: scroll to its lines once and select them, on the side of the file it points at.
  let shown: DiffFocus | undefined;
  createEffect(
    () => [props.focus, items()] as const,
    ([focus, list]) => {
      const item = list.find((i) => i.id === focus?.path);
      if (!focus || focus === shown || !view || !item) return;
      if (item.collapsed) return void fold(focus.path, false);
      shown = focus;
      const { side, start, end } = focusRange(focus);
      const range = { start, end, side: pierreSide(side), endSide: pierreSide(side) };
      view.setSelectedLines({ id: focus.path, range });
      view.scrollTo({ type: "range", id: focus.path, range, align: "center" });
    },
  );

  /** The + stays on selected lines, so heading for another line's number lets go of them. */
  const freePlus = (event: PointerEvent) => {
    if (!event.buttons && canComment() && event.composedPath().some((part) => part instanceof HTMLElement && part.dataset.columnNumber !== undefined)) view?.clearSelectedLines();
  };

  onCleanup(() => view?.cleanUp());

  return (
    <Show when={!failed()} fallback={<DiffView files={parsePatch(props.patch)} label={props.label} cards={props.cards} renderCard={props.renderCard} focus={props.focus} viewed={(file) => props.viewed(file.path) === "viewed"} onViewed={(file) => props.onViewed(file.path, props.viewed(file.path) !== "viewed")} wrap words />}>
      <div class="pd-scroll" ref={host} onPointerMove={freePlus} role="region" aria-label={props.label} data-loading={lib() ? undefined : ""} />
    </Show>
  );
}

function ViewedBox(props: { path: string; state?: "viewed" | "changed"; onChange: (viewed: boolean) => void }) {
  const viewed = () => props.state === "viewed";
  return (
    <button type="button" role="checkbox" class="ws-diff-viewed" aria-checked={viewed() ? "true" : "false"} aria-label={`Mark ${props.path} as viewed`} onClick={() => props.onChange(!viewed())}>
      <span><Show when={viewed()}><Icon name="check" size={12} /></Show></span>
      {props.state === "changed" ? "Changed since viewed" : "Viewed"}
    </button>
  );
}
