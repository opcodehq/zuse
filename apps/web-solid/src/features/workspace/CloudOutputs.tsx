// Cloud live previews and durable publications. Both read cloud metadata without a connection to the execution computer.
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { readCloudTarget } from "@/features/connection/cloud";
import { bound, errorText, newId, owner, ownerKey } from "@/features/plugins-cloud/account";
import { ConfirmDialog } from "@/features/plugins-cloud/ui";
import { Button } from "@/ui/primitives";
import { type JSX } from "@solidjs/web";
import { createEffect, createSignal, For, onCleanup, Show } from "solid-js";
import { accountReply, outputPath, previewSleeping, recipientIds, safeLink, visibilityChangedBy } from "./cloud-outputs";
import { files } from "./files/model";
import { Banner, Loading } from "./parts";
import { hostParams, type Target } from "./store";
import type { CloudPreviewList, CloudPreviewService, Publication, PublicationVersion } from "./types";

type Panel = ReturnType<typeof createPanel>;

/** Status and account-bound calls for one panel. Replies that arrive after a reset are dropped. */
function createPanel() {
  const [busy, setBusy] = createSignal<string | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [notice, setNotice] = createSignal<string | null>(null);
  const requests = new Map<string, string>();
  let generation = 0;
  const reset = () => { generation++; setBusy(null); setError(null); setNotice(null); };
  onCleanup(() => { generation++; });
  const call = async <T,>(method: string, params: Record<string, unknown>) => {
    const who = owner();
    if (!who) throw new Error("Sign in to manage previews and published outputs.");
    const mine = generation;
    const reply = await rpc.call<unknown>(method, bound(who, params));
    return mine === generation ? accountReply<T>(reply, who, owner()) : null;
  };
  /** A mutation keeps its request ID until it succeeds, so retrying cannot apply it twice. */
  const requestId = (key: unknown[]) => {
    const id = JSON.stringify([ownerKey(owner()), ...key]);
    if (!requests.has(id)) requests.set(id, newId());
    return { id: requests.get(id)!, done: () => requests.delete(id) };
  };
  const mutate = async (method: string, params: Record<string, unknown>) => {
    const request = requestId([method, params]);
    const result = await call(method, { ...params, requestId: request.id });
    if (result !== null) request.done();
    return result;
  };
  /** The action resolves to a notice, or null when its result is no longer relevant. */
  const run = async (key: string, action: () => Promise<string | null>) => {
    if (busy()) return;
    const mine = generation;
    setBusy(key); setError(null); setNotice(null);
    try {
      const message = await action();
      if (mine === generation && message) setNotice(message);
    } catch (e) { if (mine === generation) setError(errorText(e)); }
    finally { if (mine === generation) setBusy(null); }
  };
  const open = (url: string) => {
    try { window.open(safeLink(url), "_blank", "noopener,noreferrer"); }
    catch (e) { setError(errorText(e)); }
  };
  const copy = async (url: string) => {
    try { await navigator.clipboard.writeText(safeLink(url)); setNotice("Link copied."); }
    catch (e) { setError(errorText(e, "The link could not be copied.")); }
  };
  return { busy, error, notice, setError, setNotice, reset, call, requestId, mutate, run, open, copy };
}

function Section(props: { class: string; title: string; panel: Panel; onRefresh: () => void; children: JSX.Element }) {
  return <section class={props.class} aria-label={props.title}>
    <div class="ws-publications-heading"><strong>{props.title}</strong><Button size="sm" variant="ghost" disabled={!!props.panel.busy() || !owner()} onClick={() => props.onRefresh()}>Refresh</Button></div>
    {props.children}
    <Show when={props.panel.error()}><Banner tone="danger">{props.panel.error()}</Banner></Show>
    <Show when={props.panel.notice()}><div class="ws-small" role="status">{props.panel.notice()}</div></Show>
  </section>;
}

function Row(props: { name: string; badge: string; detail: string; panel: Panel; url: string; openable?: boolean; children: JSX.Element; details: JSX.Element }) {
  return <div class="ws-publication-row">
    <div class="ws-publication-description"><strong class="ws-truncate">{props.name}</strong><span class="ws-publication-badge">{props.badge}</span><span class="ws-small ws-faint">{props.detail}</span></div>
    <div class="ws-publication-actions">
      <Button size="sm" variant="ghost" disabled={props.openable === false} onClick={() => props.panel.open(props.url)}>Open</Button>
      <Button size="sm" variant="ghost" onClick={() => void props.panel.copy(props.url)}>Copy link</Button>
      {props.children}
    </div>
    {props.details}
  </div>;
}

function Recipients(props: { summary: string; label: string; initial: string[]; submit: string; note: string; onSave: (recipients: string[]) => void; panel: Panel }) {
  const [text, setText] = createSignal(props.initial.join(", "));
  const save = (event: SubmitEvent) => {
    event.preventDefault();
    try { props.onSave(recipientIds(text())); }
    catch (e) { props.panel.setError(errorText(e)); }
  };
  return <details class="ws-small"><summary>{props.summary}</summary>
    <form class="ws-publish-form" onSubmit={save}>
      <input class="ws-search-input" disabled={!!props.panel.busy()} aria-label={props.label} placeholder="Recipient account IDs, separated by commas" value={text()} onInput={event => setText(event.currentTarget.value)} />
      <Button size="sm" variant="ghost" type="submit" disabled={!!props.panel.busy()}>{props.submit}</Button>
    </form>
    <div class="ws-faint">Only you and these signed-in accounts can open {props.note}. An empty list keeps access owner-only.</div>
  </details>;
}

export function LivePreviews(props: { workspaceId?: string }) {
  const panel = createPanel();
  const [list, setList] = createSignal<CloudPreviewList | null>(null);
  const workspaceId = () => props.workspaceId ?? readCloudTarget()?.workspaceId;
  const refresh = async (id: string) => {
    const response = await panel.call<CloudPreviewList>(M.CLOUD_LIST_PREVIEWS, { workspaceId: id });
    if (!response) return null;
    if (response.workspaceId !== id || !Array.isArray(response.services)) throw new Error("The preview list could not be verified. Refresh to retry.");
    setList(response);
    return response;
  };
  const reload = () => {
    const id = workspaceId();
    if (owner() && id) void panel.run("refresh", async () => { await refresh(id); return null; });
  };
  createEffect(() => [ownerKey(owner()), workspaceId()] as const, () => {
    panel.reset();
    setList(null);
    reload();
  });
  /** Changes compare against the whole registry revision the user saw. */
  const change = (key: string, method: string, params: Record<string, unknown>, message: string) => {
    const id = workspaceId()!, revision = list()!.revision;
    return panel.run(key, async () => {
      if (await panel.mutate(method, { ...params, workspaceId: id, expectedRevision: revision }) === null) return null;
      await refresh(id);
      return message;
    });
  };
  const sleeping = (service: CloudPreviewService) => previewSleeping(list()?.state, service.state);
  const wake = (service: CloudPreviewService) => {
    const id = workspaceId()!;
    return panel.run(service.id, async () => {
      if (await panel.mutate(M.CLOUD_WAKE_PREVIEW, { workspaceId: id, serviceId: service.id }) === null) return null;
      panel.setNotice("Starting preview…");
      for (let attempt = 0; attempt < 10; attempt++) {
        await new Promise(resolve => setTimeout(resolve, 2000));
        const latest = await refresh(id);
        if (!latest) return null;
        const row = latest.services.find(row => row.id === service.id);
        if (row?.state === "ready" && !previewSleeping(latest.state, row.state)) return "Preview ready.";
      }
      return "The preview is still starting. Refresh to check its progress.";
    });
  };
  return <Show when={workspaceId() && owner()}><Section class="ws-publications ws-cloud-previews" title="Live previews" panel={panel} onRefresh={reload}>
    <For each={list()?.services ?? []}>{service => {
      const [command, setCommand] = createSignal(service.startCommand ?? "");
      const [cwd, setCwd] = createSignal(service.relativeCwd ?? ".");
      return <Row name={service.name} badge="Private" detail={`${sleeping(service) ? "Sleeping" : service.state} · ${service.port}`} panel={panel} url={service.url} openable={!sleeping(service) && service.state === "ready"} details={
        <details class="ws-small"><summary>Restart settings</summary>
          <form class="ws-publish-form" onSubmit={event => {
            event.preventDefault();
            void change(`configure:${service.id}`, M.CLOUD_CONFIGURE_PREVIEW, { serviceId: service.id, startCommand: command().trim(), relativeCwd: cwd().trim() }, "Preview settings saved.");
          }}>
            <input class="ws-search-input" disabled={!!panel.busy()} aria-label={`Start command for ${service.name}`} placeholder="Start command, e.g. bun run dev" value={command()} onInput={event => setCommand(event.currentTarget.value)} />
            <input class="ws-search-input" disabled={!!panel.busy()} aria-label={`Working directory for ${service.name}`} placeholder="Working directory relative to checkout" value={cwd()} onInput={event => setCwd(event.currentTarget.value)} />
            <Button size="sm" variant="ghost" type="submit" disabled={!!panel.busy() || !command().trim() || !cwd().trim()}>Save restart command</Button>
          </form>
          <div class="ws-faint">This command starts the app after an authorized wake.</div>
        </details>
      }>
        <Show when={sleeping(service) || service.state === "stopped" || service.state === "unavailable"}><Button size="sm" variant="ghost" disabled={!!panel.busy()} onClick={() => void wake(service)}>{panel.busy() === service.id ? "Starting…" : sleeping(service) ? "Wake computer" : "Start preview"}</Button></Show>
        <Button size="sm" variant="ghost" disabled={!!panel.busy() || service.state === "stopped" || service.state === "revoked"} onClick={() => void change(`stop:${service.id}`, M.CLOUD_STOP_PREVIEW, { serviceId: service.id }, "Preview stopped.")}>Stop</Button>
      </Row>;
    }}</For>
    <Show when={list()}>{metadata => <Recipients summary="Share live previews" label="Recipient account IDs" initial={metadata().recipients ?? []} submit="Save access" note="live previews" panel={panel}
      onSave={recipients => void change("access", M.CLOUD_SET_PREVIEW_ACCESS, { recipients }, "Preview settings saved.")} />}</Show>
    <Show when={list() && !list()!.services.length}><div class="ws-small ws-faint">No live previews registered. Start a development server on the cloud computer.</div></Show>
  </Section></Show>;
}

export function Publications(props: { target?: Target }) {
  const panel = createPanel();
  const [path, setPath] = createSignal("");
  const [name, setName] = createSignal("");
  const [rows, setRows] = createSignal<Publication[]>([]);
  const [versions, setVersions] = createSignal<Record<string, PublicationVersion[]>>({});
  const [confirmPublic, setConfirmPublic] = createSignal<Publication | null>(null);
  const [versionFocus, setVersionFocus] = createSignal<string | null>(null);
  const refresh = async () => {
    const target = readCloudTarget();
    const response = await panel.call<{ publications: Publication[] }>(M.CLOUD_LIST_PUBLICATIONS, target ? { workspaceId: target.workspaceId } : {});
    if (!response) return null;
    if (!Array.isArray(response.publications)) throw new Error("Published outputs could not be read. Refresh to retry.");
    setRows(response.publications.filter(row => row.state !== "unpublished"));
    return null;
  };
  const reload = () => panel.run("refresh", refresh);
  createEffect(() => [ownerKey(owner()), props.target?.chatId] as const, () => {
    panel.reset();
    setRows([]); setVersions({}); setVersionFocus(null);
    if (owner()) void reload();
  });
  createEffect(() => [props.target?.chatId, files[props.target?.chatId ?? ""]?.selected ?? ""] as const, ([, selected]) => { setPath(selected); });
  const change = (row: Publication, method: string, params: Record<string, unknown>, message: string) => panel.run(row.id, async () => {
    if (await panel.mutate(method, { ...params, publicationId: row.id, expectedRevision: row.revision }) === null) return null;
    await refresh();
    return message;
  });
  /** Publishes the selected path as a new output, or as a new version of an existing one. */
  const publish = (row?: Publication) => {
    const target = props.target;
    const selected = path();
    const label = row?.name ?? name();
    return panel.run(row?.id ?? "publish", async () => {
      if (!target) throw new Error("Open a conversation to publish an output from its checkout.");
      const selectedPath = outputPath(selected);
      const publication = row ? { id: row.id, done: () => {} } : panel.requestId(["publication", target.chatId, selectedPath]);
      const request = panel.requestId(["publish", target.chatId, selectedPath, publication.id, label]);
      const response = await rpc.call<Publication>(M.PUBLISH_OUTPUT, hostParams(target, {
        chatId: target.chatId, selectedPath, name: label.trim() || selectedPath.split("/").at(-1), publicationId: publication.id, requestId: request.id,
      }));
      publication.done(); request.done();
      if (response === null) return null;
      await refresh();
      return row ? "A new private version is published at the same link." : "Published privately. The link remains available while the computer sleeps.";
    });
  };
  const toggleVersions = (row: Publication) => {
    if (versionFocus() === row.id) return setVersionFocus(null);
    void panel.run(`versions:${row.id}`, async () => {
      const response = await panel.call<{ versions: PublicationVersion[] }>(M.CLOUD_LIST_PUBLICATION_VERSIONS, { publicationId: row.id });
      if (!response) return null;
      if (!Array.isArray(response.versions)) throw new Error("Publication versions could not be read.");
      setVersions(previous => ({ ...previous, [row.id]: response.versions }));
      setVersionFocus(row.id);
      return null;
    });
  };

  return <Section class="ws-publications" title="Published outputs" panel={panel} onRefresh={() => void reload()}>
    <Show when={owner()} fallback={<div class="ws-faint ws-small">Sign in to publish and manage durable links.</div>}>
      <Show when={props.target}>
        <form class="ws-publish-form" onSubmit={e => { e.preventDefault(); void publish(); }}>
          <input class="ws-search-input" disabled={!!panel.busy()} aria-label="Output file or folder" placeholder="Output file or folder, e.g. dist" value={path()} onInput={e => setPath(e.currentTarget.value)} />
          <input class="ws-search-input" disabled={!!panel.busy()} aria-label="Published output name" placeholder="Name (optional)" value={name()} onInput={e => setName(e.currentTarget.value)} />
          <Button size="sm" disabled={!path().trim() || !!panel.busy() || props.target?.archived} type="submit">{panel.busy() === "publish" ? "Publishing…" : "Publish privately"}</Button>
        </form>
      </Show>
      <div class="ws-small ws-faint">Published links stay available when the source computer sleeps. New publications are private.</div>
      <Show when={panel.busy() === "refresh" && !rows().length}><Loading label="Loading published outputs" rows={3} /></Show>
      <For each={rows()}>{row => {
        const isPublic = row.visibility === "public";
        const changedBy = visibilityChangedBy(row);
        return <Row name={row.name} badge={isPublic ? "Public" : "Private"} detail={`Revision ${row.revision}${row.versions ? ` · ${row.versions.length} versions` : ""}${changedBy ? ` · ${changedBy}` : ""}`} panel={panel} url={row.url} details={<>
          <Recipients summary="Private sharing" label={`Recipient account IDs for ${row.name}`} initial={row.recipients ?? []} submit={isPublic ? "Make private and save access" : "Save private access"} note="this private publication" panel={panel}
            onSave={recipients => void change(row, M.CLOUD_SET_PUBLICATION_VISIBILITY, { visibility: "private", recipients }, "Private publication access saved.")} />
          <Show when={versionFocus() === row.id}>
            <div class="ws-publication-versions" aria-label={`Versions of ${row.name}`}>
              <For each={versions()[row.id] ?? []}>{version => <div class="ws-publication-description ws-small">
                <span>{version.versionId.slice(0, 12)}</span>
                <span class="ws-faint">{version.state} · {version.sizeBytes.toLocaleString()} bytes</span>
                <Show when={version.versionId === row.versionId} fallback={<Button size="sm" variant="ghost" disabled={!!panel.busy() || version.state !== "committed"} onClick={() => void change(row, M.CLOUD_ACTIVATE_PUBLICATION_VERSION, { versionId: version.versionId }, "Published version updated.")}>Use version</Button>}><span>Current</span></Show>
              </div>}</For>
            </div>
          </Show>
        </>}>
          <Button size="sm" variant="ghost" disabled={!!panel.busy()} onClick={() => toggleVersions(row)}>Versions</Button>
          <Show when={props.target}><Button size="sm" variant="ghost" disabled={!!panel.busy() || !path().trim() || props.target?.archived || isPublic} title={isPublic ? "Make this publication private before publishing another version." : "Publish the selected output path as a new version at this link."} onClick={() => void publish(row)}>Publish new version</Button></Show>
          {/* Only an owner or team admin switches visibility here, and going public is confirmed. The agent on the publishing computer switches its own through its tool. */}
          <Show when={row.canChangeVisibility}>
            <Button size="sm" variant="ghost" disabled={!!panel.busy()} onClick={() => isPublic ? void change(row, M.CLOUD_SET_PUBLICATION_VISIBILITY, { visibility: "private" }, "The publication is private.") : setConfirmPublic(row)}>{isPublic ? "Make private" : "Make public"}</Button>
          </Show>
          <Button size="sm" variant="ghost" disabled={!!panel.busy()} onClick={() => void change(row, M.CLOUD_UNPUBLISH_OUTPUT, {}, "Publication removed. Its link no longer serves this output.")}>Unpublish</Button>
        </Row>;
      }}</For>
      <Show when={panel.busy() !== "refresh" && !rows().length && !panel.error()}><div class="ws-small ws-faint">No published outputs yet.</div></Show>
      <Show when={confirmPublic()}>
        {row => <ConfirmDialog title={`Make ${row().name} public?`} description="Anyone with the link can open this, without signing in." confirmLabel="Make public" busy={!!panel.busy()}
          onCancel={() => setConfirmPublic(null)}
          onConfirm={() => { const target = row(); setConfirmPublic(null); void change(target, M.CLOUD_SET_PUBLICATION_VISIBILITY, { visibility: "public" }, "The publication is public. Anyone with the link can open it."); }} />}
      </Show>
    </Show>
  </Section>;
}
