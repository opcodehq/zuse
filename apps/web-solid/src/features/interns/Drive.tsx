import { Markdown } from "@/features/transcript/Markdown";
import { FileIcon } from "@/features/workspace/parts";
import { Icon } from "@/ui/Icon";
import { createEffect, createMemo, createSignal, createStore, For, Show } from "solid-js";
import type { Intern, InternAction, InternFile } from "@/core/intern-types";
import { Button, Dialog, IconButton, Menu } from "@/ui/primitives";
import { closePage, panelFor, pageKey, showPage } from "./panel";
import { ABOUT, ancestors, buildTree, folderReview, isReserved, latestFiles, parentOf, pathProblem, RESERVED, reservedRole, rowKey, visibleRows, type TreeNode, type TreeRow } from "./files-model";
import { command, commandState, loadResources, resources } from "./state";

// Per Intern: which folders are open and which row is selected, kept while the inspector changes pages.
const [trees, setTrees] = createStore<Record<string, { expanded: string[]; selected: string | null; seeded: boolean }>>({});
const treeOf = (id: string) => trees[id] ?? { expanded: [], selected: null, seeded: false };
function updateTree(id: string, change: (tree: { expanded: string[]; selected: string | null; seeded: boolean }) => void) {
  setTrees((draft) => {
    if (!draft[id]) draft[id] = { expanded: [], selected: null, seeded: false };
    change(draft[id]!);
  });
}
const reveal = (id: string, path: string, folder = false) =>
  updateTree(id, (tree) => {
    tree.selected = (folder ? "d:" : "f:") + path;
    tree.expanded = [...new Set([...tree.expanded, ...ancestors(path)])];
  });

type Draft = { path: string; content: string; version: number; latest?: InternFile; error?: string };
type Pending =
  | { kind: "edit"; draft: Draft }
  | { kind: "folder"; path: string; error?: string }
  | { kind: "move"; node: TreeNode; to: string; review?: ReturnType<typeof folderReview>; error?: string }
  | { kind: "delete"; node: TreeNode; review?: ReturnType<typeof folderReview>; error?: string };

const [pending, setPending] = createSignal<Pending | null>(null);

function confirmAction(intern: Intern, node: TreeNode, kind: "move" | "delete") {
  const review = node.kind === "folder" ? folderReview(resources.files, intern.folders ?? [], intern.folderIds, node.path, kind === "delete") : undefined;
  setPending(kind === "move" ? { kind, node, review, to: node.path } : { kind, node, review });
}

async function run(intern: Intern, action: InternAction) {
  await command(intern.id, action);
  await loadResources(intern);
}
const failure = (error: unknown) => (error instanceof Error ? error.message : String(error));

export function Drive(props: { intern: Intern; history: boolean; path?: string; onOpen?: (path: string) => void }) {
  return (
    <>
      <Show when={props.history}>
        <History intern={props.intern} />
      </Show>
      <Show when={!props.history && props.path !== undefined}>
        <FilePage intern={props.intern} path={props.path ?? ""} />
      </Show>
      <Show when={!props.history && props.path === undefined}>
        <FileTree intern={props.intern} onOpen={props.onOpen} />
      </Show>
    </>
  );
}

function FileTree(props: { intern: Intern; onOpen?: (path: string) => void }) {
  const folders = () => props.intern.folders ?? [];
  const nodes = createMemo(() => buildTree(resources.files, folders()));
  const tree = () => treeOf(props.intern.id);
  const expanded = createMemo(() => new Set(tree().expanded));
  const rows = createMemo(() => visibleRows(nodes(), expanded()));
  const rowAt = createMemo(() => new Map(rows().map((r) => [rowKey(r.node), r])));
  const extra = () => latestFiles(resources.files).filter((f) => !isReserved(f.path)).length + folders().length;
  // Open the top folders that hold something the first time the files arrive.
  createEffect(
    () => !tree().seeded && !resources.loading && resources.files.length > 0 && resources.id === props.intern.id,
    (ready) => {
      if (!ready) return;
      const open = nodes()
        .filter((n) => n.kind === "folder" && n.children.length)
        .map((n) => n.path);
      updateTree(props.intern.id, (draft) => {
        draft.seeded = true;
        draft.expanded = [...new Set([...draft.expanded, ...open])];
      });
    },
  );
  const toggle = (path: string) =>
    updateTree(props.intern.id, (draft) => {
      draft.expanded = draft.expanded.includes(path) ? draft.expanded.filter((p) => p !== path) : [...draft.expanded, path];
    });
  const select = (key: string) =>
    updateTree(props.intern.id, (draft) => {
      draft.selected = key;
    });
  const activate = (row: TreeRow) => {
    select(rowKey(row.node));
    if (row.node.kind === "folder") toggle(row.node.path);
    else props.onOpen?.(row.node.path);
  };
  const rowElement = (key: string) => document.querySelector<HTMLElement>('.zp-tree [data-key="' + CSS.escape(key) + '"]');
  const focusRow = (index: number) => {
    const row = rows()[index];
    if (!row) return;
    const key = rowKey(row.node);
    select(key);
    queueMicrotask(() => rowElement(key)?.focus());
  };
  // The row's action menu from the keyboard: its trigger takes focus and opens
  // the menu, which returns focus to it when it closes.
  const openMenu = (key: string) => {
    const trigger = rowElement(key)?.querySelector<HTMLElement>(".zp-tree-more-button");
    trigger?.focus();
    trigger?.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
  };
  const onKeyDown = (event: KeyboardEvent) => {
    const onTrigger = (event.target as Element).closest(".zp-tree-more");
    if (onTrigger && (event.key === "Enter" || event.key === " ")) return;
    const focused = (event.target as Element).closest(".zp-tree-row")?.getAttribute("data-key") ?? tree().selected;
    const index = rows().findIndex((row) => rowKey(row.node) === focused);
    const row = rows()[index];
    const editable = row && !isReserved(row.node.path);
    const keys: Record<string, () => void> = {
      ArrowDown: () => focusRow(Math.min(rows().length - 1, index + 1)),
      ArrowUp: () => focusRow(Math.max(0, index - 1)),
      Home: () => focusRow(0),
      End: () => focusRow(rows().length - 1),
      ArrowRight: () => row?.node.kind === "folder" && (row.expanded ? focusRow(index + 1) : toggle(row.node.path)),
      ArrowLeft: () => {
        if (row?.node.kind === "folder" && row.expanded) toggle(row.node.path);
        else if (row && parentOf(row.node.path)) focusRow(rows().findIndex((r) => rowKey(r.node) === "d:" + parentOf(row.node.path)));
      },
      Enter: () => row && activate(row),
      " ": () => row && activate(row),
      F2: () => editable && confirmAction(props.intern, row.node, "move"),
      Delete: () => editable && confirmAction(props.intern, row.node, "delete"),
      Backspace: () => editable && confirmAction(props.intern, row.node, "delete"),
      ContextMenu: () => row && openMenu(rowKey(row.node)),
      Escape: () => onTrigger && row && rowElement(rowKey(row.node))?.focus(),
    };
    const key = event.key === "F10" && event.shiftKey ? "ContextMenu" : event.key;
    if (!keys[key]) return;
    event.preventDefault();
    keys[key]!();
  };
  return (
    <div class="zp-files">
      <div class="zp-list-head"><h3>About {props.intern.config.name}</h3></div>
      <div class="zp-about">
        <For each={ABOUT}>
          {path => {
            const written = () => !!latestFiles(resources.files).find(f => f.path === path)?.content.trim();
            return <button type="button" data-empty={written() ? undefined : "true"} title={written() ? path : `${path} · empty`} aria-label={written() ? reservedRole(path)! : `${reservedRole(path)}, empty`} onClick={() => props.onOpen?.(path)}>{reservedRole(path)}</button>;
          }}
        </For>
      </div>
      <div class="zp-list-head"><h3>Files</h3></div>
      <Show when={resources.error}>
        <div class="zp-error zp-files-error" role="alert">
          <span>{resources.error}</span>
          <Button size="sm" onClick={() => void loadResources(props.intern)}>Retry</Button>
        </div>
      </Show>
      <Show
        when={resources.files.length || !resources.loading}
        fallback={<p class="zp-muted">Loading files…</p>}
      >
        <div class="zp-tree" role="tree" aria-label="Intern files" onKeyDown={onKeyDown}>
          <For each={rows().map((r) => rowKey(r.node))}>
            {(key, index) => {
              let last = rowAt().get(key)!;
              const row = () => (last = rowAt().get(key) ?? last);
              const node = () => row().node;
              const folder = () => node().kind === "folder";
              const file = () => (node().kind === "file" ? (node() as Extract<TreeNode, { kind: "file" }>).file : null);
              const selected = () => tree().selected === key;
              return (
                <div
                  class="zp-tree-row"
                  role="treeitem"
                  aria-level={row().depth + 1}
                  aria-selected={selected() ? "true" : "false"}
                  aria-expanded={folder() ? (row().expanded ? "true" : "false") : undefined}
                  tabindex={selected() || (!tree().selected && index() === 0) ? 0 : -1}
                  data-path={node().path}
                  data-key={key}
                  data-conflict={node().kind === "file" && (node() as Extract<TreeNode, { kind: "file" }>).conflict ? "true" : undefined}
                  data-missing={!folder() && !file() ? "true" : undefined}
                  style={{ "padding-left": 8 + row().depth * 16 + "px" }}
                  onFocus={(event) => event.target === event.currentTarget && select(key)}
                  onClick={(event) => {
                    if (!(event.target as Element).closest(".zp-tree-more")) activate(row());
                  }}
                >
                  <For each={Array.from({ length: row().depth })}>
                    {(_, level) => <span class="zp-tree-guide" style={{ left: 14 + level() * 16 + "px" }} aria-hidden="true" />}
                  </For>
                  <span class="zp-tree-caret" aria-hidden="true">
                    <Show when={folder()}>
                      <Icon name={row().expanded ? "alt-arrow-down" : "alt-arrow-right"} size={11} />
                    </Show>
                  </span>
                  <FileIcon name={node().name} directory={folder()} open={row().expanded} />
                  <span class="zp-tree-name">{node().name}</span>
                  <Show when={node().kind === "file" && (node() as Extract<TreeNode, { kind: "file" }>).conflict}>
                    <span class="zp-tree-hint zp-tree-conflict">conflicts with folder</span>
                  </Show>
                  <span class="zp-tree-more">
                    <Menu
                      placement="bottom-end"
                      trigger={(attrs) => (
                        <button {...attrs} type="button" class="zp-tree-more-button" aria-label={"Actions for " + node().path} tabindex={-1}>
                          <Icon name="more-horizontal" size={13} />
                        </button>
                      )}
                      items={rowActions(props.intern, node(), props.onOpen)}
                    />
                  </span>
                </div>
              );
            }}
          </For>
        </div>
        <Show when={!extra()}>
          <p class="zp-muted zp-files-empty">
            Add folders and documents for the coordinator and its threads to open when they need them. Files you add stay out of their prompts until opened.
          </p>
        </Show>
      </Show>
    </div>
  );
}

const reservedAbout = (path: string) => (isReserved(path) ? RESERVED[path] : undefined);
const prefix = (folder: string) => (folder ? folder + "/" : "");
const selectedFolder = (id: string) => {
  const key = treeOf(id).selected;
  return !key ? "" : key.startsWith("d:") ? key.slice(2) : parentOf(key.slice(2));
};
/** The panel's New file and New folder, which start in the selected folder. */
export const driveActions = {
  newFile: (intern: Intern) => newFile(selectedFolder(intern.id)),
  newFolder: (intern: Intern) => setPending({ kind: "folder", path: prefix(selectedFolder(intern.id)) }),
};
const newFile = (folder: string) => setPending({ kind: "edit", draft: { path: prefix(folder), content: "", version: 0 } });

function rowActions(intern: Intern, node: TreeNode, onOpen?: (path: string) => void) {
  const reserved = isReserved(node.path);
  if (node.kind === "folder")
    return [
      { label: "New file here", icon: "document-add", onSelect: () => newFile(node.path) },
      { label: "New folder here", icon: "folder-add", onSelect: () => setPending({ kind: "folder", path: prefix(node.path) }) },
      { label: "Rename or move…", icon: "pen", onSelect: () => confirmAction(intern, node, "move") },
      { label: "Delete folder…", icon: "trash-bin-minimalistic", danger: true, onSelect: () => confirmAction(intern, node, "delete") },
    ];
  return [
    { label: "Open", icon: "document", onSelect: () => onOpen?.(node.path) },
    { label: "Edit", icon: "pen", onSelect: () => editFile(intern, node.path) },
    { label: reserved ? "Rename or move (fixed name)" : "Rename or move…", disabled: reserved, onSelect: () => setPending({ kind: "move", node, to: node.path }) },
    { label: reserved ? "Delete (always kept)" : "Delete…", danger: !reserved, disabled: reserved, onSelect: () => setPending({ kind: "delete", node }) },
  ];
}

function editFile(_intern: Intern, path: string) {
  const file = latestFiles(resources.files).find((f) => f.path === path);
  setPending({ kind: "edit", draft: { path, content: file?.content ?? "", version: file?.version ?? 0 } });
}

function FilePage(props: { intern: Intern; path: string }) {
  const file = () => latestFiles(resources.files).find((f) => f.path === props.path);
  const deleted = () => !file() && resources.files.some((f) => f.path === props.path);
  const node = (): TreeNode => ({ kind: "file", name: props.path.slice(props.path.lastIndexOf("/") + 1), path: props.path, file: file() ?? null });
  const reserved = () => isReserved(props.path);
  return (
    <div class="zp-file-page">
      <div class="zp-file-header">
        <FileIcon name={props.path} />
        <strong class="zp-file-title" title={props.path}>{props.path}</strong>
        <Show when={reservedRole(props.path)}>{(role) => <small class="zp-file-role">{role()}</small>}</Show>
        <Show when={file()}>{(f) => <small class="zp-muted">v{f().version}</small>}</Show>
        <Show when={file() || reserved()}>
          <Button size="sm" onClick={() => editFile(props.intern, props.path)}>{file() ? "Edit" : "Write"}</Button>
        </Show>
        <Show when={file() && !reserved()}>
          <Menu
            placement="bottom-end"
            trigger={(attrs) => (
              <IconButton {...attrs} size="sm" icon="more-horizontal" label={"Actions for " + props.path} />
            )}
            items={[
              { label: "Rename or move…", icon: "pen", onSelect: () => setPending({ kind: "move", node: node(), to: props.path }) },
              { label: "Version history", icon: "history", onSelect: () => showPage(props.intern.id, { kind: "history" }) },
              { label: "Delete…", icon: "trash-bin-minimalistic", danger: true, onSelect: () => setPending({ kind: "delete", node: node() }) },
            ]}
          />
        </Show>
      </div>
      <Show when={reservedAbout(props.path)}>{(about) => <p class="zp-muted zp-file-about">{about()}</p>}</Show>
      <Show
        when={file()}
        fallback={
          <p class="zp-muted">
            {resources.loading
              ? "Loading file…"
              : reserved()
                ? "Not written yet."
                : deleted()
                  ? "This file was deleted. Restore an earlier version from Version history."
                  : "This file was moved or no longer exists."}
          </p>
        }
      >
        {(f) => (
          <Show when={f().content.trim()} fallback={<p class="zp-muted">Empty.</p>}>
            <Show when={/\.(md|markdown)$/i.test(f().path)} fallback={<pre class="zp-file-preview">{f().content}</pre>}>
              <Markdown text={f().content} live={false} />
            </Show>
          </Show>
        )}
      </Show>
    </div>
  );
}

function History(props: { intern: Intern }) {
  const latest = createMemo(() => {
    const map = new Map<string, InternFile>();
    for (const f of resources.files) if ((map.get(f.path)?.version ?? 0) < f.version) map.set(f.path, f);
    return map;
  });
  const [restore, setRestore] = createSignal<InternFile | null>(null);
  const older = () =>
    resources.files
      .filter((f) => f.version < (latest().get(f.path)?.version ?? 0))
      .slice()
      .reverse();
  const restoreVersion = async () => {
    const f = restore();
    if (!f) return;
    try {
      await run(props.intern, { type: "restoreFile", path: f.path, version: f.version, expectedVersion: latest().get(f.path)?.version ?? 0 });
      setRestore(null);
    } catch {
      /* shared alert */
    }
  };
  return (
    <>
      <div class="zp-section-heading">
        <h3>File history</h3>
        <IconButton size="sm" icon="refresh" label="Refresh history" busy={resources.loading} onClick={() => void loadResources(props.intern)} />
      </div>
      <For each={older()} fallback={<p class="zp-muted">{resources.loading ? "Loading history…" : "No previous versions yet."}</p>}>
        {(file) => (
          <div class="zp-card">
            <div class="zp-section-heading">
              <strong>{file.path}</strong>
              <small>
                v{file.version}
                {file.deleted ? " · deleted" : latest().get(file.path)?.deleted ? " · file deleted since" : ""}
              </small>
            </div>
            <Show when={!file.deleted}>
              <Show when={/\.md$/i.test(file.path)} fallback={<pre class="zp-file-preview">{file.content}</pre>}>
                <Markdown text={file.content} live={false} />
              </Show>
              <Button size="sm" onClick={() => setRestore(file)}>Restore version</Button>
            </Show>
          </div>
        )}
      </For>
      <Dialog
        open={!!restore()}
        onOpenChange={(open) => {
          if (!open) setRestore(null);
        }}
        title="Restore document version?"
        description="This creates a new current version. The existing history is preserved."
        footer={
          <Button disabled={commandState.busy} onClick={() => void restoreVersion()}>
            Restore version
          </Button>
        }
      />
    </>
  );
}

/** The file dialogs, mounted once per inspector so every Drive surface shares them. */
export function FileDialogs(props: { intern: Intern }) {
  const close = () => setPending(null);
  const patch = (change: Partial<Pending>) => setPending((p) => (p ? ({ ...p, ...change } as Pending) : p));
  const reopen = (from: string, to: string, folder: boolean) => {
    const panel = panelFor(props.intern.id);
    const open = panel.open.find((page) => pageKey(page) === "file:" + from);
    if (open) {
      closePage(props.intern.id, open);
      showPage(props.intern.id, { kind: "file", path: to });
    }
    reveal(props.intern.id, to, folder);
  };
  const saveFile = async (event: SubmitEvent) => {
    event.preventDefault();
    const p = pending();
    if (p?.kind !== "edit") return;
    const draft = p.draft;
    const path = draft.path.trim();
    const problem = draft.version ? null : pathProblem(path);
    if (problem) return patch({ draft: { ...draft, error: problem } } as Partial<Pending>);
    try {
      await run(props.intern, { type: "writeFile", path, content: draft.content, expectedVersion: draft.version });
      close();
      reveal(props.intern.id, path);
    } catch (error) {
      const text = failure(error);
      if (!/version conflict/i.test(text)) return patch({ draft: { ...draft, error: text } } as Partial<Pending>);
      await loadResources(props.intern);
      const latest = latestFiles(resources.files).find((f) => f.path === path);
      patch({
        draft: {
          ...draft,
          latest,
          version: latest?.version ?? draft.version,
          error: latest
            ? "This file changed while you were editing. Your draft is kept; the latest version (v" + latest.version + ") is below. Saving now replaces it."
            : "This file was deleted while you were editing. Your draft is kept; saving creates it again.",
        },
      } as Partial<Pending>);
    }
  };
  const saveFolder = async (event: SubmitEvent) => {
    event.preventDefault();
    const p = pending();
    if (p?.kind !== "folder") return;
    const path = p.path.trim().replace(/\/+$/, "");
    const problem = pathProblem(path);
    if (problem) return patch({ error: problem });
    try {
      await run(props.intern, { type: "createFolder", path });
      close();
      reveal(props.intern.id, path, true);
    } catch (error) {
      patch({ error: failure(error) });
    }
  };
  const move = async (event: SubmitEvent) => {
    event.preventDefault();
    const p = pending();
    if (p?.kind !== "move") return;
    const to = p.to.trim().replace(/\/+$/, "");
    const problem = to === p.node.path ? "Choose a different name or folder." : pathProblem(to);
    if (problem) return patch({ error: problem });
    try {
      if (p.node.kind === "folder") {
        if (!p.review) return;
        await run(props.intern, { type: "moveFolder", path: p.node.path, to, files: p.review.snapshot });
      }
      else await run(props.intern, { type: "moveFile", path: p.node.path, to, expectedVersion: p.node.file?.version ?? 0 });
      close();
      reopen(p.node.path, to, p.node.kind === "folder");
    } catch (error) {
      patch({ error: failure(error) });
    }
  };
  const remove = async () => {
    const p = pending();
    if (p?.kind !== "delete") return;
    try {
      if (p.node.kind === "folder") {
        if (!p.review) return;
        await run(props.intern, { type: "deleteFolder", path: p.node.path, files: p.review.snapshot });
      } else await run(props.intern, { type: "deleteFile", path: p.node.path, expectedVersion: p.node.file?.version ?? 0 });
      const page = panelFor(props.intern.id).open.find((page) => pageKey(page) === "file:" + p.node.path);
      if (page) closePage(props.intern.id, page);
      close();
    } catch (error) {
      patch({ error: failure(error) });
    }
  };
  const scope = createMemo(() => {
    const p = pending();
    if (p?.kind !== "delete" || p.node.kind !== "folder") return null;
    return p.review;
  });
  return (
    <>
      <Show when={pending()?.kind === "edit" && (pending() as Extract<Pending, { kind: "edit" }>).draft}>
        {(draft) => (
          <Dialog open onOpenChange={(open) => !open && close()} title={draft().version ? "Edit " + draft().path : "New file"} description={reservedAbout(draft().path)}>
            <form class="zp-form" onSubmit={saveFile}>
              <Show when={!draft().version && !isReserved(draft().path)}>
                <label>
                  Path
                  <input
                    required
                    autofocus
                    value={draft().path}
                    onInput={(e) => patch({ draft: { ...draft(), path: e.currentTarget.value, error: undefined } } as Partial<Pending>)}
                    placeholder="handoffs/plan.md"
                  />
                </label>
              </Show>
              <label>
                Content
                <textarea rows={18} value={draft().content} onInput={(e) => patch({ draft: { ...draft(), content: e.currentTarget.value } } as Partial<Pending>)} />
              </label>
              <Show when={draft().error}>
                <p role="alert" class="zp-error">{draft().error}</p>
              </Show>
              <Show when={draft().latest}>
                {(latest) => (
                  <details class="zp-file-latest" open>
                    <summary>Latest version (v{latest().version})</summary>
                    <pre class="zp-file-preview">{latest().content}</pre>
                  </details>
                )}
              </Show>
              <div class="zp-form-actions">
                <Button type="button" onClick={close}>Cancel</Button>
                <Button type="submit" variant="primary" disabled={commandState.busy}>Save</Button>
              </div>
            </form>
          </Dialog>
        )}
      </Show>
      <Show when={pending()?.kind === "folder" && (pending() as Extract<Pending, { kind: "folder" }>)}>
        {(p) => (
          <Dialog open onOpenChange={(open) => !open && close()} title="New folder" description="Folders hold documents the coordinator and threads open when they need them.">
            <form class="zp-form" onSubmit={saveFolder}>
              <label>
                Path
                <input required autofocus value={p().path} onInput={(e) => patch({ path: e.currentTarget.value, error: undefined })} placeholder="handoffs/design" />
              </label>
              <Show when={p().error}><p role="alert" class="zp-error">{p().error}</p></Show>
              <div class="zp-form-actions">
                <Button type="button" onClick={close}>Cancel</Button>
                <Button type="submit" variant="primary" disabled={commandState.busy}>Create folder</Button>
              </div>
            </form>
          </Dialog>
        )}
      </Show>
      <Show when={pending()?.kind === "move" && (pending() as Extract<Pending, { kind: "move" }>)}>
        {(p) => (
          <Dialog
            open
            onOpenChange={(open) => !open && close()}
            title={"Rename or move " + p().node.name}
            description={p().node.kind === "folder" ? "Everything inside moves with it. Version history stays with each file's old path." : "Version history stays with the old path."}
          >
            <form class="zp-form" onSubmit={move}>
              <label>
                New path
                <input required autofocus value={p().to} onInput={(e) => patch({ to: e.currentTarget.value, error: undefined })} />
              </label>
              <Show when={p().error}><p role="alert" class="zp-error">{p().error}</p></Show>
              <div class="zp-form-actions">
                <Button type="button" onClick={close}>Cancel</Button>
                <Button type="submit" variant="primary" disabled={commandState.busy}>Move</Button>
              </div>
            </form>
          </Dialog>
        )}
      </Show>
      <Show when={pending()?.kind === "delete" && (pending() as Extract<Pending, { kind: "delete" }>)}>
        {(p) => (
          <Dialog
            open
            onOpenChange={(open) => !open && close()}
            title={p().node.kind === "folder" ? "Delete " + p().node.name + " and everything in it?" : "Delete " + p().node.path + "?"}
            description="Version history keeps every version, so you can restore files later."
            footer={
              <>
                <Button onClick={close}>Cancel</Button>
                <Button variant="danger" disabled={commandState.busy} onClick={() => void remove()}>
                  {scope() ? (scope()!.files.length ? "Delete " + scope()!.files.length + (scope()!.files.length === 1 ? " file" : " files") : "Delete folder") : "Delete file"}
                </Button>
              </>
            }
          >
            <Show when={scope()}>
              {(s) => (
                <div class="zp-delete-scope">
                  <p>
                    {s().files.length ? s().files.length + (s().files.length === 1 ? " file" : " files") : "No files"}
                    {s().folders.length ? " and " + s().folders.length + (s().folders.length === 1 ? " folder" : " folders") : ""} inside {p().node.path}:
                  </p>
                  <ul>
                    <For each={[...s().files.map((f) => f.path), ...s().folders.map((f) => f + "/")].slice(0, 8)}>{(path) => <li>{path.slice(p().node.path.length + 1)}</li>}</For>
                  </ul>
                  <Show when={s().files.length + s().folders.length > 8}>
                    <p class="zp-muted">and {s().files.length + s().folders.length - 8} more</p>
                  </Show>
                </div>
              )}
            </Show>
            <Show when={p().error}><p role="alert" class="zp-error">{p().error}</p></Show>
          </Dialog>
        )}
      </Show>
    </>
  );
}
