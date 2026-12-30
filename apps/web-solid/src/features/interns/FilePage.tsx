// One of an Intern's files in full, and the earlier versions of all of them.
import { createMemo, createSignal, For, Show } from "solid-js";
import type { Intern, InternFile } from "@/core/intern-types";
import { now } from "@/features/sidebar/util";
import { Markdown } from "@/features/transcript/Markdown";
import { Button, Dialog, Menu } from "@/ui/primitives";
import { confirmAction, editFile, run } from "./FileDialogs";
import { documentBody, documentTitle, fileName, isReserved, latestFiles, RESERVED, reservedRole } from "./files-model";
import { shortAge } from "./issues-model";
import { showPage } from "./panel";
import { Chip, Heading } from "./panel-parts";
import { commandState, loadResources, resources } from "./state";

export function FilePage(props: { intern: Intern; path: string }) {
  const file = () => latestFiles(resources.files).find((f) => f.path === props.path);
  const deleted = () => !file() && resources.files.some((f) => f.path === props.path);
  const reserved = () => isReserved(props.path);
  const target = () => ({ kind: "file", path: props.path, version: file()?.version ?? 0 }) as const;
  const title = () => reservedRole(props.path) ?? (file() ? documentTitle(file()!) : fileName(props.path));
  // The title already says the heading it came from.
  const body = (f: InternFile) => (reserved() ? f.content : documentBody(f));
  const facts = () => [props.path, file() ? `Version ${file()!.version}` : "", file()?.updatedAt ? shortAge(file()!.updatedAt!, now()) : ""].filter(Boolean).join(" · ");
  return (
    <div class="zp-file-page">
      <div class="zp-file-head">
        <h2 title={props.path}>{title()}</h2>
        <span class="zp-tools">
          <Show when={file() || reserved()}><Chip icon="pen" label={file()?.content.trim() ? "Edit" : "Write"} onClick={() => editFile(props.path)} /></Show>
          <Show when={file() && !reserved()}>
            <Menu
              placement="bottom-end"
              trigger={(attrs) => <Chip {...attrs} icon="more-horizontal" label={"Actions for " + props.path} />}
              items={[
                { label: "Rename or move…", icon: "pen", onSelect: () => confirmAction(props.intern, target(), "move") },
                { label: "Version history", icon: "history", onSelect: () => showPage(props.intern.id, { kind: "history" }) },
                { label: "Delete…", icon: "trash-bin-minimalistic", danger: true, onSelect: () => confirmAction(props.intern, target(), "delete") },
              ]}
            />
          </Show>
        </span>
      </div>
      <p class="zp-file-facts">{facts()}</p>
      <Show when={reserved()}><p class="zp-hint">{RESERVED[props.path]}</p></Show>
      <Show
        when={file()?.content.trim() ? file() : undefined}
        fallback={
          <p class="zp-hint">
            {resources.loading && !resources.files.length
              ? "Loading file…"
              : file() || reserved()
                ? "Nothing here yet."
                : deleted()
                  ? "This file was deleted. Restore an earlier version from Version history."
                  : "This file was moved or no longer exists."}
          </p>
        }
      >
        {(f) => (
          <Show when={/\.(md|markdown)$/i.test(f().path)} fallback={<pre class="zp-file-preview zp-file-whole">{body(f())}</pre>}>
            <Markdown text={body(f())} live={false} />
          </Show>
        )}
      </Show>
    </div>
  );
}

/** Every earlier version of the Intern's files. */
export function History(props: { intern: Intern }) {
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
      <Heading title="File history"><Chip icon="refresh" label="Refresh history" disabled={resources.loading} onClick={() => void loadResources(props.intern)} /></Heading>
      <For each={older()} fallback={<p class="zp-hint">{resources.loading ? "Loading history…" : "No previous versions yet."}</p>}>
        {(file) => (
          <div class="zp-tile zp-version">
            <div class="zp-version-head">
              <strong title={file.path}>{reservedRole(file.path) ?? file.path}</strong>
              <small>
                Version {file.version}
                {file.updatedAt ? ` · ${shortAge(file.updatedAt, now())}` : ""}
                {file.deleted ? " · deleted" : latest().get(file.path)?.deleted ? " · file deleted since" : ""}
              </small>
            </div>
            <Show when={!file.deleted}>
              <Show when={/\.md$/i.test(file.path)} fallback={<pre class="zp-file-preview">{file.content}</pre>}>
                <div class="zp-version-text"><Markdown text={file.content} live={false} /></div>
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

