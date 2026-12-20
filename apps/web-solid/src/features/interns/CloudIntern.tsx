// A cloud Intern in the hosted app: the list, what its computer is doing while nothing can be opened yet, then its
// own page on that computer, in a frame like a cloud chat's.
import { narrowLayout, navigate, setSidebarVisible, sidebarVisible, view } from "@/core/view";
import { ErrorStrip } from "@/features/plugins-cloud/ui";
import { frameUrl } from "@/features/plugins-cloud/cloud/CloudTask";
import { PageBar } from "@/features/workspace/PageBar";
import { Icon } from "@/ui/Icon";
import { GlyphSpinner } from "@/ui/loaders";
import { Button, Dialog, IconButton } from "@/ui/primitives";
import { createMemo, createSignal, For, Show, untrack } from "solid-js";
import { Avatar, avatarOf } from "./Avatar";
import { cloudIntern, cloudInterns, clearCloudInternError, deleteCloudIntern, openCloudIntern, refreshCloudInterns } from "./cloud";
import { cloudMood, computerLabel, needsCount, needsLabel, type CloudIntern } from "./cloud-model";
import { statusLabel } from "./state";
import "./interns.css";
import "@/features/plugins-cloud/cloud/cloud-task.css";

const selected = () => (view.route.kind === "interns" ? cloudIntern(view.route.internId) : undefined);

export function CloudInternPage() {
  const id = () => (view.route.kind === "interns" ? view.route.internId : "");
  return <Show when={id() && (selected() || !cloudInterns.loaded)} fallback={<CloudDirectory />}><Open /></Show>;
}

function Open() {
  const ready = () => { const row = selected(); return !!row?.intern.coordinatorChatId && row.status !== "failed"; };
  // Its chat can change while open (a fresh conversation); the page inside follows that itself, so the frame
  // reloads only for another computer.
  const computer = createMemo(() => (ready() ? selected()!.workspaceId : null));
  const src = createMemo(() => { const workspace = computer(); return workspace ? frameUrl(workspace, untrack(() => selected()?.intern.coordinatorChatId ?? null)) : null; });
  return (
    <div class="ct">
      <Show when={src()} fallback={<><PageBar /><Show when={selected()} fallback={<div class="zp-empty">Loading Intern…</div>}>{row => <Waiting row={row()} />}</Show></>}>
        {url => (
          <>
            <Show when={!sidebarVisible() || narrowLayout()}>
              <header class="ws-topbar" aria-label="Page"><IconButton icon="split-columns" label="Show sidebar" size="sm" iconSize={14} onClick={() => setSidebarVisible(true)} /></header>
            </Show>
            <iframe class="ct-frame" title={selected()?.intern.config.name ?? "Intern"} src={url()} />
          </>
        )}
      </Show>
    </div>
  );
}

function Waiting(props: { row: CloudIntern }) {
  const [confirm, setConfirm] = createSignal(false);
  const failed = () => props.row.status === "failed";
  return (
    <div class="zp-waiting">
      <Avatar avatar={avatarOf(props.row.intern)} image={props.row.intern.config.avatarImage} size={56} mood={cloudMood(props.row)} />
      <h1>{props.row.intern.config.name}</h1>
      <p class="zp-waiting-status" role={failed() ? "alert" : "status"} data-danger={failed() ? "true" : undefined}>
        <Show when={!failed()}><GlyphSpinner box={14} cell={1.5} decorative /></Show>{computerLabel(props.row.status)}
      </p>
      <Show when={props.row.intern.config.purpose.trim()}><p class="zp-muted">{props.row.intern.config.purpose}</p></Show>
      <Button size="sm" onClick={() => setConfirm(true)}>Delete Intern</Button>
      <Show when={confirm()}><DeleteCloudIntern row={props.row} onClose={() => setConfirm(false)} /></Show>
    </div>
  );
}

export function DeleteCloudIntern(props: { row: Pick<CloudIntern, "intern">; onClose: () => void }) {
  const close = () => { clearCloudInternError(); props.onClose(); };
  const remove = async () => {
    const id = props.row.intern.id;
    if (!(await deleteCloudIntern(id))) return;
    props.onClose();
    if (view.route.kind === "interns" && view.route.internId === id) navigate({ kind: "interns", internId: "" });
  };
  return (
    <Dialog open title={`Delete ${props.row.intern.config.name}`} description="Delete this Intern? Its cloud computer is deleted with it." onOpenChange={open => { if (!open) close(); }}
      footer={<><Button onClick={close}>Cancel</Button><Button variant="danger" disabled={!!cloudInterns.deleting} onClick={() => void remove()}>{cloudInterns.deleting ? "Deleting…" : "Delete Intern"}</Button></>}>
      <Show when={cloudInterns.deleteError}>{text => <p class="zp-error" role="alert">{text()}</p>}</Show>
    </Dialog>
  );
}

function CloudDirectory() {
  const [query, setQuery] = createSignal("");
  const [archived, setArchived] = createSignal(false);
  const rows = createMemo(() => cloudInterns.rows.filter(({ intern }) => (archived() || intern.status !== "archived") && `${intern.config.name} ${intern.config.purpose}`.toLowerCase().includes(query().toLowerCase())));
  return (
    <>
      <PageBar />
      <div class="zp-directory">
        <div class="zp-section-heading"><h1>Interns</h1><Button variant="primary" onClick={() => navigate({ kind: "newIntern" })}>New Intern</Button></div>
        <p class="zp-muted">Captains for your projects, with their own conversations, threads, issues and shared notes.</p>
        <Show when={cloudInterns.rows.length}>
          <div class="zp-directory-tools">
            <label class="zp-search"><Icon name="palette-search" size={14} /><input aria-label="Search Interns" placeholder="Find an Intern…" value={query()} onInput={e => setQuery(e.currentTarget.value)} /></label>
            <label class="zp-check"><input type="checkbox" checked={archived()} onChange={e => setArchived(e.currentTarget.checked)} />Show archived</label>
          </div>
        </Show>
        <Show when={!cloudInterns.loaded}><p class="zp-muted">Loading Interns…</p></Show>
        <Show when={cloudInterns.error}>{text => <ErrorStrip>{text()} <button type="button" class="zp-link" onClick={() => void refreshCloudInterns()}>Retry</button></ErrorStrip>}</Show>
        <div class="zp-directory-grid">
          <For each={rows()}>
            {row => (
              <button type="button" class="zp-card zp-directory-card" onClick={() => openCloudIntern(row.intern.id)}>
                <Avatar avatar={avatarOf(row.intern)} image={row.intern.config.avatarImage} size={42} />
                <h2>{row.intern.config.name}</h2>
                <p>{row.intern.config.purpose || "Your project captain"}</p>
                <span class="zp-muted">
                  {row.intern.status === "active" ? computerLabel(row.status) : `${statusLabel(row.intern.status)} · ${computerLabel(row.status)}`}
                  {needsCount(row.intern) ? ` · ${needsLabel(needsCount(row.intern))}` : ""}
                </span>
              </button>
            )}
          </For>
        </div>
        <Show when={cloudInterns.loaded && !cloudInterns.error && !rows().length}>
          <div class="zp-empty">
            <Icon name="tool-agent" size={28} /><strong>{cloudInterns.rows.length ? "No matching Interns" : "A captain for your next project"}</strong>
            <p>{cloudInterns.rows.length ? "Try another search or include archived Interns." : "Create an Intern to coordinate tasks, threads, and shared notes."}</p>
          </div>
        </Show>
      </div>
    </>
  );
}
