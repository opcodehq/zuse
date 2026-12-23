// A pull request's patch rendered with @pierre/diffs: unified, wrapped, syntax highlighted and
// virtualized across files, with GitHub review threads under the lines they comment on.
// The library loads on first use so it stays out of the main bundle; until then (or if it fails)
// the plain DiffView renders the same patch.
import { resolvedTheme } from "@/shell/theme";
import { iconSvg } from "@/ui/Icon";
import { providerMarkdownHtml } from "@/ui/markdown";
import type { CodeView, CodeViewDiffItem, DiffLineAnnotation, FileDiffMetadata } from "@pierre/diffs";
import { createEffect, createMemo, createSignal, onCleanup, onSettled, Show, untrack } from "solid-js";
import { parsePatch } from "./diff";
import { DiffView } from "./DiffView";
import { cleanBody } from "./feedback";
import { focusRange, pierreSide, threadAnchors, type DiffFocus, type DiffThread as Thread } from "./placement";
import { arrange, foldedFiles, type Ranks } from "./order";
import { timeAgo } from "./util";

type Library = typeof import("@pierre/diffs");

let library: Promise<Library> | undefined;
const load = () => (library ??= import("@pierre/diffs"));

/** A review thread as a card: each comment's author, time and body, like GitHub shows it. */
function threadElement(thread: Thread): HTMLElement {
  const card = document.createElement("div");
  card.className = "pd-thread";
  if (thread.isResolved) card.dataset.resolved = "";
  for (const comment of thread.comments) {
    const article = document.createElement("article");
    article.className = "pd-comment";
    const header = document.createElement("header");
    const author = document.createElement("strong");
    author.textContent = comment.author.login;
    const time = document.createElement("span");
    time.className = "ws-faint";
    time.textContent = timeAgo(comment.createdAt) + (thread.isResolved && comment === thread.comments[0] ? " · Resolved" : "");
    header.append(author, time);
    const body = document.createElement("div");
    body.className = "ws-markdown";
    // providerMarkdownHtml output is DOMPurify-sanitized.
    body.innerHTML = providerMarkdownHtml(cleanBody(comment.body));
    article.append(header, body);
    card.append(article);
  }
  return card;
}

export function PatchDiff(props: { patch: string; label: string; threads?: Thread[] | null; focus?: DiffFocus | null; ranks?: Ranks }) {
  const [lib, setLib] = createSignal<Library | null>(null);
  const [failed, setFailed] = createSignal(false);
  let host!: HTMLDivElement;
  let view: CodeView<Thread> | undefined;

  const files = createMemo<FileDiffMetadata[]>(() => {
    const l = lib();
    if (!l || !props.patch.trim()) return [];
    try {
      return arrange(l.parsePatchFiles(props.patch).flatMap((p) => p.files), (file) => file.name, props.ranks);
    } catch {
      return [];
    }
  });
  // What the reader opened or closed; every other file follows its rank.
  const [chosen, setChosen] = createSignal<ReadonlyMap<string, boolean>>(new Map());
  const folded = createMemo(() => foldedFiles(props.ranks));
  const isFolded = (path: string) => chosen().get(path) ?? folded().has(path);
  const items = createMemo<CodeViewDiffItem<Thread>[]>(() => {
    const byPath = new Map<string, DiffLineAnnotation<Thread>[]>();
    for (const anchor of threadAnchors(props.threads)) {
      const list = byPath.get(anchor.path) ?? [];
      list.push({ side: pierreSide(anchor.side), lineNumber: anchor.line, metadata: anchor.thread });
      byPath.set(anchor.path, list);
    }
    return files().map((fileDiff) => {
      const collapsed = isFolded(fileDiff.name);
      // The library redraws a file only when its version changes.
      return { id: fileDiff.name, type: "diff", fileDiff, annotations: byPath.get(fileDiff.name) ?? [], collapsed, version: collapsed ? 1 : 0 };
    });
  });

  const foldButton = (path: string) => {
    const collapsed = untrack(() => isFolded(path));
    const button = document.createElement("button");
    button.type = "button";
    button.className = "pd-fold";
    button.setAttribute("aria-expanded", collapsed ? "false" : "true");
    button.setAttribute("aria-label", `${collapsed ? "Expand" : "Collapse"} ${path}`);
    button.innerHTML = iconSvg(collapsed ? "alt-arrow-right" : "alt-arrow-down") ?? "";
    button.addEventListener("click", () => setChosen((prev) => new Map(prev).set(path, !collapsed)));
    return button;
  };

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
    renderHeaderPrefix: (fileDiff: { name: string }) => foldButton(fileDiff.name),
    // CodeView shares this callback with file views, whose annotations carry the same metadata.
    renderAnnotation: (annotation: { metadata: Thread }) => threadElement(annotation.metadata),
  });

  onSettled(() => {
    load().then(
      (l) => setLib(() => l),
      () => setFailed(true),
    );
  });

  // Mount once the library and the host exist; later changes only swap items or options.
  createEffect(
    () => [lib(), items()] as const,
    ([l, next]) => {
      if (!l || failed()) return;
      if (!view) {
        view = new l.CodeView<Thread>(untrack(options));
        view.setup(host);
      }
      view.setItems(next);
      view.render();
    },
  );
  createEffect(resolvedTheme, () => {
    if (!view) return;
    view.setOptions(untrack(options));
    view.render();
  });

  // A clicked finding: scroll to its lines and select them, on the side of the file it points at.
  createEffect(
    () => [props.focus, items()] as const,
    ([focus, list]) => {
      if (!focus || !view || !list.some((i) => i.id === focus.path)) return;
      if (untrack(() => isFolded(focus.path))) {
        // Opening the file changes the items, which runs this again.
        setChosen((prev) => new Map(prev).set(focus.path, false));
        return;
      }
      const { side, start, end } = focusRange(focus);
      const range = { start, end, side: pierreSide(side), endSide: pierreSide(side) };
      view.setSelectedLines({ id: focus.path, range });
      view.scrollTo({ type: "range", id: focus.path, range, align: "center" });
    },
  );

  onCleanup(() => view?.cleanUp());

  return (
    <Show when={!failed()} fallback={<DiffView files={arrange(parsePatch(props.patch), (file) => file.path, props.ranks)} label={props.label} threads={props.threads} focus={props.focus} folded={folded()} wrap />}>
      <div class="pd-scroll" ref={host} role="region" aria-label={props.label} data-loading={lib() ? undefined : ""} />
    </Show>
  );
}
