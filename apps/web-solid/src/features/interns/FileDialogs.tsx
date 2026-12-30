// The dialogs that create, edit, move and delete an Intern's files, shared by every Drive page.
import { createMemo, createSignal, For, Show } from "solid-js";
import type { Intern, InternAction, InternFile } from "@/core/intern-types";
import { Button, Dialog } from "@/ui/primitives";
import { openFolder } from "./drive-place";
import { fileName, folderReview, isReserved, latestFiles, parentOf, pathProblem, RESERVED } from "./files-model";
import { closePage, pageKey, panelFor, showPage } from "./panel";
import { command, commandState, loadResources, resources } from "./state";

/** What a rename or delete acts on: a file at the version shown, or a folder. */
export type FileTarget = { kind: "file"; path: string; version: number } | { kind: "folder"; path: string };
type Draft = { path: string; content: string; version: number; latest?: InternFile; error?: string };
type Pending =
  | { kind: "edit"; draft: Draft }
  | { kind: "folder"; path: string; error?: string }
  | { kind: "move"; target: FileTarget; to: string; review?: ReturnType<typeof folderReview>; error?: string }
  | { kind: "delete"; target: FileTarget; review?: ReturnType<typeof folderReview>; error?: string };

const [pending, setPending] = createSignal<Pending | null>(null);

export function confirmAction(intern: Intern, target: FileTarget, kind: "move" | "delete") {
  const review = target.kind === "folder" ? folderReview(resources.files, intern.folders ?? [], intern.folderIds, target.path, kind === "delete") : undefined;
  setPending(kind === "move" ? { kind, target, review, to: target.path } : { kind, target, review });
}
const prefix = (folder: string) => (folder ? folder + "/" : "");
export const newFile = (folder: string) => setPending({ kind: "edit", draft: { path: prefix(folder), content: "", version: 0 } });
export const newFolder = (folder: string) => setPending({ kind: "folder", path: prefix(folder) });
export function editFile(path: string) {
  const file = latestFiles(resources.files).find((f) => f.path === path);
  setPending({ kind: "edit", draft: { path, content: file?.content ?? "", version: file?.version ?? 0 } });
}

export async function run(intern: Intern, action: InternAction) {
  await command(intern.id, action);
  await loadResources(intern);
}
const failure = (error: unknown) => (error instanceof Error ? error.message : String(error));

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
    openFolder(props.intern.id, folder ? to : parentOf(to));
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
      openFolder(props.intern.id, parentOf(path));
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
      openFolder(props.intern.id, path);
    } catch (error) {
      patch({ error: failure(error) });
    }
  };
  const move = async (event: SubmitEvent) => {
    event.preventDefault();
    const p = pending();
    if (p?.kind !== "move") return;
    const to = p.to.trim().replace(/\/+$/, "");
    const problem = to === p.target.path ? "Choose a different name or folder." : pathProblem(to);
    if (problem) return patch({ error: problem });
    try {
      if (p.target.kind === "folder") {
        if (!p.review) return;
        await run(props.intern, { type: "moveFolder", path: p.target.path, to, files: p.review.snapshot });
      }
      else await run(props.intern, { type: "moveFile", path: p.target.path, to, expectedVersion: p.target.version });
      close();
      reopen(p.target.path, to, p.target.kind === "folder");
    } catch (error) {
      patch({ error: failure(error) });
    }
  };
  const remove = async () => {
    const p = pending();
    if (p?.kind !== "delete") return;
    try {
      if (p.target.kind === "folder") {
        if (!p.review) return;
        await run(props.intern, { type: "deleteFolder", path: p.target.path, files: p.review.snapshot });
      } else await run(props.intern, { type: "deleteFile", path: p.target.path, expectedVersion: p.target.version });
      const page = panelFor(props.intern.id).open.find((page) => pageKey(page) === "file:" + p.target.path);
      if (page) closePage(props.intern.id, page);
      close();
    } catch (error) {
      patch({ error: failure(error) });
    }
  };
  const scope = createMemo(() => {
    const p = pending();
    if (p?.kind !== "delete" || p.target.kind !== "folder") return null;
    return p.review;
  });
  return (
    <>
      <Show when={pending()?.kind === "edit" && (pending() as Extract<Pending, { kind: "edit" }>).draft}>
        {(draft) => (
          <Dialog open onOpenChange={(open) => !open && close()} title={draft().version ? "Edit " + draft().path : "New file"} description={RESERVED[draft().path]}>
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
            title={"Rename or move " + fileName(p().target.path)}
            description={p().target.kind === "folder" ? "Everything inside moves with it. Version history stays with each file's old path." : "Version history stays with the old path."}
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
            title={p().target.kind === "folder" ? "Delete " + fileName(p().target.path) + " and everything in it?" : "Delete " + p().target.path + "?"}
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
                    {s().folders.length ? " and " + s().folders.length + (s().folders.length === 1 ? " folder" : " folders") : ""} inside {p().target.path}:
                  </p>
                  <ul>
                    <For each={[...s().files.map((f) => f.path), ...s().folders.map((f) => f + "/")].slice(0, 8)}>{(path) => <li>{path.slice(p().target.path.length + 1)}</li>}</For>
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
