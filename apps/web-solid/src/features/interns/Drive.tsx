// An Intern's Drive: who it is and what it keeps, the files saved last, and folders to open.
// Mirrors crates/ui/src/shell/interns/drive.rs.
import { createMemo, createSignal, For, Show } from "solid-js";
import type { Intern, InternFile } from "@/core/intern-types";
import { now } from "@/features/sidebar/util";
import { Icon } from "@/ui/Icon";
import { Button, Menu } from "@/ui/primitives";
import { Avatar, avatarOf, moodOf } from "./Avatar";
import { onOwnColor } from "./mascot-motion";
import { folderOf, openFolder } from "./drive-place";
import { confirmAction, newFile, newFolder, type FileTarget } from "./FileDialogs";
import { ageGroup, documentPreview, documentTitle, fileName, folderPage, latestFiles, parentOf, recentFiles, reservedRole, searchFiles, type AgeGroup, type FolderEntry } from "./files-model";
import { shortAge } from "./issues-model";
import { Chip, Heading } from "./panel-parts";
import { showPage } from "./panel";
import { loadResources, resources } from "./state";

/** The documents that say what the Intern does and knows, then the ones it needs less often. */
const MAIN = ["INSTRUCTIONS.md", "MEMORY.md", "NOTES.md", "AGENTS.md"];
const MORE = ["USER.md", "DIGEST.md", "WORKERS.md"];
const RECENT = 4;
const PAGE = 50;

const midnight = () => new Date(now()).setHours(0, 0, 0, 0);
const openFile = (intern: Intern, path: string) => showPage(intern.id, { kind: "file", path });
const actions = (intern: Intern, target: FileTarget) => [
  { label: "Rename or move…", icon: "pen", onSelect: () => confirmAction(intern, target, "move") },
  { label: target.kind === "folder" ? "Delete folder…" : "Delete…", icon: "trash-bin-minimalistic", danger: true, onSelect: () => confirmAction(intern, target, "delete") },
];

/** F2 renames and Delete deletes what has focus; arrows walk the files and folders; Left goes up a folder. */
function onKeys(event: KeyboardEvent, intern: Intern) {
  const page = event.currentTarget as HTMLElement;
  const at = (event.target as Element).closest<HTMLElement>("[data-drive]");
  if (!at) return;
  const items = [...page.querySelectorAll<HTMLElement>("[data-drive]")];
  const [kind, path] = [at.dataset.drive!, at.dataset.path!];
  const target: FileTarget = kind === "folder" ? { kind, path } : { kind: "file", path, version: latestFiles(resources.files).find((f) => f.path === path)?.version ?? 0 };
  const changeable = !reservedRole(path);
  const step = (by: number) => items[Math.max(0, Math.min(items.length - 1, items.indexOf(at) + by))]?.focus();
  const keys: Record<string, (() => void) | false> = {
    ArrowDown: () => step(1),
    ArrowUp: () => step(-1),
    ArrowLeft: !!folderOf(intern.id) && (() => openFolder(intern.id, parentOf(folderOf(intern.id)))),
    F2: changeable && (() => confirmAction(intern, target, "move")),
    Delete: changeable && (() => confirmAction(intern, target, "delete")),
  };
  if (!keys[event.key]) return;
  event.preventDefault();
  (keys[event.key] as () => void)();
}

function FileRow(props: { intern: Intern; file: InternFile; folder?: boolean }) {
  const role = () => reservedRole(props.file.path);
  const target = () => ({ kind: "file", path: props.file.path, version: props.file.version }) as const;
  return (
    <div class="zp-file">
      <button type="button" class="zp-line" data-drive="file" data-path={props.file.path} title={props.file.path} onClick={() => openFile(props.intern, props.file.path)}>
        <Icon name="document" size={15} /><span class="zp-line-title">{role() ?? documentTitle(props.file)}</span>
        <Show when={props.folder && parentOf(props.file.path)}>{folder => <small class="zp-file-folder">{fileName(folder())}</small>}</Show>
        <Show when={props.file.updatedAt}>{at => <small class="zp-line-age">{shortAge(at(), now())}</small>}</Show>
      </button>
      <Show when={!role()}>
        <Menu placement="bottom-end" trigger={attrs => <button {...attrs} type="button" class="zp-file-more" aria-label={`Actions for ${props.file.path}`}><Icon name="more-horizontal" size={13} /></button>} items={actions(props.intern, target())} />
      </Show>
    </div>
  );
}

/** Files in a card, a page at a time. */
function Files(props: { intern: Intern; files: InternFile[]; folder?: boolean; grouped?: boolean }) {
  const [shown, setShown] = createSignal(PAGE);
  const groups = createMemo(() => {
    const out: { name: AgeGroup | ""; files: InternFile[] }[] = [];
    const day = midnight();
    for (const file of props.files.slice(0, shown())) {
      const name = props.grouped ? ageGroup(file.updatedAt, day) : "";
      if (out.at(-1)?.name !== name) out.push({ name, files: [] });
      out.at(-1)!.files.push(file);
    }
    return out;
  });
  return (
    <>
      <For each={groups()} keyed={group => group.name}>
        {group => (
          <section>
            {/* Nothing is dated yet when everything is Earlier, so the heading would say nothing. */}
            <Show when={group().name && (groups().length > 1 || group().name !== "Earlier")}><h3 class="zp-when">{group().name}</h3></Show>
            <div class="zp-box"><For each={group().files} keyed={file => file.path}>{file => <FileRow intern={props.intern} file={file()} folder={props.folder} />}</For></div>
          </section>
        )}
      </For>
      <Show when={props.files.length > shown()}><button type="button" class="zp-show-more" onClick={() => setShown(n => n + PAGE)}>Show {Math.min(PAGE, props.files.length - shown())} more</button></Show>
    </>
  );
}

function Folders(props: { intern: Intern; folders: FolderEntry[]; wide?: boolean }) {
  return (
    <Show when={props.folders.length}>
      <div class={props.wide ? "zp-two" : "zp-three"}>
        <For each={props.folders} keyed={folder => folder.path}>
          {folder => (
            <button type="button" class="zp-tile zp-folder" data-drive="folder" data-path={folder().path} title={folder().path} aria-label={`${fileName(folder().path)}, ${folder().files} ${folder().files === 1 ? "file" : "files"}`} onClick={() => openFolder(props.intern.id, folder().path)}>
              <Icon name="folder" size={17} /><small>{folder().files || ""}</small><span>{fileName(folder().path)}</span>
            </button>
          )}
        </For>
      </div>
    </Show>
  );
}

function Documents(props: { intern: Intern }) {
  const preview = (path: string) => documentPreview(latestFiles(resources.files).find((f) => f.path === path)?.content ?? "");
  const card = (path: string, kind: string) => (
    <button type="button" class={`zp-tile ${kind}`} data-empty={preview(path) ? undefined : "true"} aria-label={preview(path) ? reservedRole(path)! : `${reservedRole(path)}, empty`} onClick={() => openFile(props.intern, path)}>
      <span class="zp-tile-label">{reservedRole(path)}</span><p>{preview(path) ?? "Nothing yet"}</p>
    </button>
  );
  return (
    <>
      <button type="button" class="zp-tile zp-soul" aria-label="Identity" onClick={() => openFile(props.intern, "SOUL.md")}>
        <span class="zp-tile-label">Identity</span>
        <p>{preview("SOUL.md") ?? `How ${props.intern.config.name} thinks and speaks`}</p>
        <span class="zp-soul-face"><Avatar avatar={avatarOf(props.intern)} image={props.intern.config.avatarImage} size={108} mood={onOwnColor(moodOf(props.intern, now()))} /></span>
      </button>
      <div class="zp-two"><For each={MAIN}>{path => card(path, "zp-document")}</For></div>
      <div class="zp-three"><For each={MORE}>{path => card(path, "zp-document zp-document-small")}</For></div>
    </>
  );
}

export function Drive(props: { intern: Intern }) {
  // The panel stays mounted when another Intern is opened; a search belongs to the one it was typed for.
  const [search, setSearch] = createSignal<{ intern: string; text: string } | null>(null);
  const query = () => (search()?.intern === props.intern.id ? search()!.text : null);
  const setQuery = (text: string | null) => setSearch(text === null ? null : { intern: props.intern.id, text });
  const folders = () => props.intern.folders ?? [];
  // A folder deleted or moved elsewhere leaves you in the nearest one that is still there.
  const at = createMemo(() => {
    let path = folderOf(props.intern.id);
    while (path && !folders().some((f) => f === path || f.startsWith(path + "/")) && !latestFiles(resources.files).some((f) => f.path.startsWith(path + "/"))) path = parentOf(path);
    return path;
  });
  const page = createMemo(() => folderPage(resources.files, folders(), at()));
  const recent = createMemo(() => recentFiles(resources.files));
  const top = () => recent().slice(0, RECENT);
  const loose = createMemo(() => { const shown = new Set(top().map((f) => f.path)); return page().files.filter((f) => !shown.has(f.path)); });
  const count = () => latestFiles(resources.files).filter((f) => f.path.startsWith(at() + "/")).length;
  const chips = () => (
    <>
      <Chip icon="magnifer" label="Search files" onClick={() => setQuery("")} />
      <Chip icon="document-add" label="New file" onClick={() => newFile(at())} />
      <Chip icon="folder-add" label="New folder" onClick={() => newFolder(at())} />
    </>
  );
  return (
    <div class="zp-drive" onKeyDown={event => onKeys(event, props.intern)}>
      <Show when={resources.error}>
        <div class="zp-error zp-files-error" role="alert"><span>{resources.error}</span><Button size="sm" onClick={() => void loadResources(props.intern)}>Retry</Button></div>
      </Show>
      <Show when={query() === null} fallback={
        <>
          <div class="zp-search-row">
            <label class="zp-search"><Icon name="palette-search" size={14} />
              <input ref={el => queueMicrotask(() => el.focus())} aria-label="Search files" placeholder="Search files" value={query() ?? ""} onInput={e => setQuery(e.currentTarget.value)}
                onKeyDown={e => { if (e.key === "Escape") { e.preventDefault(); setQuery(null); } }} />
            </label>
            <Chip icon="close" label="Close search" onClick={() => setQuery(null)} />
          </div>
          <Show when={searchFiles(resources.files, query() ?? "")}>{found => <Show when={found().length} fallback={<p class="zp-hint">No file matches “{query()}”.</p>}><Files intern={props.intern} files={found()} folder /></Show>}</Show>
        </>
      }>
        <Show when={at()} keyed fallback={
          <>
            <Documents intern={props.intern} />
            <Heading title={top().some((f) => f.updatedAt) ? "Recent files" : "Files"}>{chips()}</Heading>
            <Show when={resources.files.length || !resources.loading} fallback={<p class="zp-hint">Loading files…</p>}>
              <Show when={top().length} fallback={<p class="zp-hint">Files you or {props.intern.config.name} save show up here.</p>}><Files intern={props.intern} files={top()} folder /></Show>
              <Folders intern={props.intern} folders={page().folders} />
              <Show when={loose().length}><Files intern={props.intern} files={loose()} /></Show>
            </Show>
          </>
        }>
          {path => (
            <>
              <button type="button" class="zp-up" onClick={() => openFolder(props.intern.id, parentOf(path))}><Icon name="arrow-left" size={15} />{fileName(parentOf(path)) || "Drive"}</button>
              <div class="zp-head zp-head-big">
                <h2 class="zp-huge zp-folder-name" title={path}>{fileName(path)}<small> {count()}</small></h2>
                <span class="zp-tools">{chips()}<Menu placement="bottom-end" trigger={attrs => <Chip {...attrs} icon="more-horizontal" label={`Actions for ${path}`} />} items={actions(props.intern, { kind: "folder", path })} /></span>
              </div>
              <Folders intern={props.intern} folders={page().folders} wide />
              <Files intern={props.intern} files={page().files} grouped />
              <Show when={!page().folders.length && !page().files.length}><p class="zp-hint">Nothing in this folder yet.</p></Show>
            </>
          )}
        </Show>
      </Show>
    </div>
  );
}
