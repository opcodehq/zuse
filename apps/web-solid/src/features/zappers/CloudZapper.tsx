// A cloud Zapper in the hosted app: the list, what its computer is doing while nothing can be opened yet, then its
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
import { cloudZapper, cloudZappers, clearCloudZapperError, deleteCloudZapper, openCloudZapper, refreshCloudZappers } from "./cloud";
import { cloudMood, computerLabel, needsCount, needsLabel, type CloudZapper } from "./cloud-model";
import { statusLabel } from "./state";
import "./zappers.css";
import "@/features/plugins-cloud/cloud/cloud-task.css";

const selected = () => (view.route.kind === "zappers" ? cloudZapper(view.route.zapperId) : undefined);

export function CloudZapperPage() {
  const id = () => (view.route.kind === "zappers" ? view.route.zapperId : "");
  return <Show when={id() && (selected() || !cloudZappers.loaded)} fallback={<CloudDirectory />}><Open /></Show>;
}

function Open() {
  const ready = () => { const row = selected(); return !!row?.zapper.coordinatorChatId && row.status !== "failed"; };
  // Its chat can change while open (a fresh conversation); the page inside follows that itself, so the frame
  // reloads only for another computer.
  const computer = createMemo(() => (ready() ? selected()!.workspaceId : null));
  const src = createMemo(() => { const workspace = computer(); return workspace ? frameUrl(workspace, untrack(() => selected()?.zapper.coordinatorChatId ?? null)) : null; });
  return (
    <div class="ct">
      <Show when={src()} fallback={<><PageBar /><Show when={selected()} fallback={<div class="zp-empty">Loading Zapper…</div>}>{row => <Waiting row={row()} />}</Show></>}>
        {url => (
          <>
            <Show when={!sidebarVisible() || narrowLayout()}>
              <header class="ws-topbar" aria-label="Page"><IconButton icon="split-columns" label="Show sidebar" size="sm" iconSize={14} onClick={() => setSidebarVisible(true)} /></header>
            </Show>
            <iframe class="ct-frame" title={selected()?.zapper.config.name ?? "Zapper"} src={url()} />
          </>
        )}
      </Show>
    </div>
  );
}

function Waiting(props: { row: CloudZapper }) {
  const [confirm, setConfirm] = createSignal(false);
  const failed = () => props.row.status === "failed";
  return (
    <div class="zp-waiting">
      <Avatar avatar={avatarOf(props.row.zapper)} image={props.row.zapper.config.avatarImage} size={56} mood={cloudMood(props.row)} />
      <h1>{props.row.zapper.config.name}</h1>
      <p class="zp-waiting-status" role={failed() ? "alert" : "status"} data-danger={failed() ? "true" : undefined}>
        <Show when={!failed()}><GlyphSpinner box={14} cell={1.5} decorative /></Show>{computerLabel(props.row.status)}
      </p>
      <Show when={props.row.zapper.config.purpose.trim()}><p class="zp-muted">{props.row.zapper.config.purpose}</p></Show>
      <Button size="sm" onClick={() => setConfirm(true)}>Delete Zapper</Button>
      <Show when={confirm()}><DeleteCloudZapper row={props.row} onClose={() => setConfirm(false)} /></Show>
    </div>
  );
}

export function DeleteCloudZapper(props: { row: Pick<CloudZapper, "zapper">; onClose: () => void }) {
  const close = () => { clearCloudZapperError(); props.onClose(); };
  const remove = async () => {
    const id = props.row.zapper.id;
    if (!(await deleteCloudZapper(id))) return;
    props.onClose();
    if (view.route.kind === "zappers" && view.route.zapperId === id) navigate({ kind: "zappers", zapperId: "" });
  };
  return (
    <Dialog open title={`Delete ${props.row.zapper.config.name}`} description="Delete this Zapper? Its cloud computer is deleted with it." onOpenChange={open => { if (!open) close(); }}
      footer={<><Button onClick={close}>Cancel</Button><Button variant="danger" disabled={!!cloudZappers.deleting} onClick={() => void remove()}>{cloudZappers.deleting ? "Deleting…" : "Delete Zapper"}</Button></>}>
      <Show when={cloudZappers.deleteError}>{text => <p class="zp-error" role="alert">{text()}</p>}</Show>
    </Dialog>
  );
}

function CloudDirectory() {
  const [query, setQuery] = createSignal("");
  const [archived, setArchived] = createSignal(false);
  const rows = createMemo(() => cloudZappers.rows.filter(({ zapper }) => (archived() || zapper.status !== "archived") && `${zapper.config.name} ${zapper.config.purpose}`.toLowerCase().includes(query().toLowerCase())));
  return (
    <>
      <PageBar />
      <div class="zp-directory">
        <div class="zp-section-heading"><h1>Zappers</h1><Button variant="primary" onClick={() => navigate({ kind: "newZapper" })}>New Zapper</Button></div>
        <p class="zp-muted">Captains for your projects, with their own conversations, threads, issues and shared notes.</p>
        <Show when={cloudZappers.rows.length}>
          <div class="zp-directory-tools">
            <label class="zp-search"><Icon name="palette-search" size={14} /><input aria-label="Search Zappers" placeholder="Find a Zapper…" value={query()} onInput={e => setQuery(e.currentTarget.value)} /></label>
            <label class="zp-check"><input type="checkbox" checked={archived()} onChange={e => setArchived(e.currentTarget.checked)} />Show archived</label>
          </div>
        </Show>
        <Show when={!cloudZappers.loaded}><p class="zp-muted">Loading Zappers…</p></Show>
        <Show when={cloudZappers.error}>{text => <ErrorStrip>{text()} <button type="button" class="zp-link" onClick={() => void refreshCloudZappers()}>Retry</button></ErrorStrip>}</Show>
        <div class="zp-directory-grid">
          <For each={rows()}>
            {row => (
              <button type="button" class="zp-card zp-directory-card" onClick={() => openCloudZapper(row.zapper.id)}>
                <Avatar avatar={avatarOf(row.zapper)} image={row.zapper.config.avatarImage} size={42} />
                <h2>{row.zapper.config.name}</h2>
                <p>{row.zapper.config.purpose || "Your project captain"}</p>
                <span class="zp-muted">
                  {row.zapper.status === "active" ? computerLabel(row.status) : `${statusLabel(row.zapper.status)} · ${computerLabel(row.status)}`}
                  {needsCount(row.zapper) ? ` · ${needsLabel(needsCount(row.zapper))}` : ""}
                </span>
              </button>
            )}
          </For>
        </div>
        <Show when={cloudZappers.loaded && !cloudZappers.error && !rows().length}>
          <div class="zp-empty">
            <Icon name="tool-agent" size={28} /><strong>{cloudZappers.rows.length ? "No matching Zappers" : "A captain for your next project"}</strong>
            <p>{cloudZappers.rows.length ? "Try another search or include archived Zappers." : "Create a Zapper to coordinate tasks, threads, and shared notes."}</p>
          </div>
        </Show>
      </div>
    </>
  );
}
