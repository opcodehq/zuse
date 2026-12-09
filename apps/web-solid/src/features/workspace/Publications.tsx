import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { readCloudTarget } from "@/features/connection/cloud";
import { errorText, newId, owner, ownerKey } from "@/features/plugins-cloud/account";
import { Button, Spinner } from "@/ui/primitives";
import { createEffect, createSignal, For, Show } from "solid-js";
import { files } from "./files/model";
import { Banner } from "./parts";
import { activePublications, outputPath, privatePublicationAccess, publicationRequest, publicationUrl } from "./publication-model";
import { hostParams, type Target } from "./store";
import type { Publication, PublicationVersion } from "./types";

export function Publications(props: { target?: Target }) {
  const [path, setPath] = createSignal("");
  const [name, setName] = createSignal("");
  const [rows, setRows] = createSignal<Publication[]>([]);
  const [loading, setLoading] = createSignal(false);
  const [busy, setBusy] = createSignal<string | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [notice, setNotice] = createSignal<string | null>(null);
  const [publicationId, setPublicationId] = createSignal(newId());
  const [requestId, setRequestId] = createSignal(newId());
  const [versions, setVersions] = createSignal<Record<string, PublicationVersion[]>>({});
  const [versionFocus, setVersionFocus] = createSignal<string | null>(null);
  const mutationRequests = new Map<string, string>();
  let generation = 0;
  const cloudTarget = () => readCloudTarget();
  const accountCall = async <T,>(method: string, params: Record<string, unknown>) => {
    const who = owner();
    if (!who) throw new Error("Sign in to manage published outputs.");
    return publicationRequest<T>((m, p) => rpc.call(m, p), owner, who, method, params);
  };
  const accountMutation = async (method: string, params: Record<string, unknown>) => {
    const key = JSON.stringify([ownerKey(owner()), method, params]);
    let request = mutationRequests.get(key);
    if (!request) { request = newId(); mutationRequests.set(key, request); }
    const response = await accountCall(method, { ...params, requestId: request });
    if (response !== null) mutationRequests.delete(key);
    return response;
  };
  const refresh = async () => {
    const mine = ++generation;
    setLoading(true);
    setError(null);
    try {
      const response = await accountCall<{ publications: Publication[] }>(M.CLOUD_LIST_PUBLICATIONS, cloudTarget() ? { workspaceId: cloudTarget()!.workspaceId } : {});
      if (mine !== generation || !response) return;
      if (!Array.isArray(response.publications)) throw new Error("Published outputs could not be read. Refresh to retry.");
      setRows(activePublications(response.publications));
    } catch (e) { if (mine === generation) setError(errorText(e)); }
    finally { if (mine === generation) setLoading(false); }
  };
  createEffect(() => [ownerKey(owner()), props.target?.chatId] as const, () => {
    generation++;
    setRows([]);
    setVersions({});
    setVersionFocus(null);
    setError(null);
    setBusy(null);
    setNotice(null);
    setPublicationId(newId()); setRequestId(newId());
    if (owner()) void refresh();
  });
  createEffect(() => [props.target?.chatId, files[props.target?.chatId ?? ""]?.selected ?? ""] as const, ([, selected]) => {
    setPath(selected); setPublicationId(newId()); setRequestId(newId());
  });

  const perform = async (key: string, action: () => Promise<unknown>, message: string) => {
    if (busy()) return;
    const mine = generation;
    setBusy(key); setError(null); setNotice(null);
    try {
      const result = await action();
      if (mine !== generation || result === null) return;
      setNotice(message);
      await refresh();
    } catch (e) { if (mine === generation) setError(errorText(e)); }
    finally { if (busy() === key) setBusy(null); }
  };
  const publish = () => {
    const target = props.target;
    const selectedPath = path();
    const selectedName = name();
    const id = publicationId();
    const request = requestId();
    return perform("publish", async () => {
      if (!target) throw new Error("Open a conversation to publish an output from its checkout.");
      const selected = outputPath(selectedPath);
      const response = await rpc.call<Publication>(M.PUBLISH_OUTPUT, hostParams(target, {
        chatId: target.chatId, selectedPath: selected, name: selectedName.trim() || selected.split("/").at(-1),
        publicationId: id, requestId: request,
      }));
      setPublicationId(newId()); setRequestId(newId());
      return response;
    }, "Published privately. The link remains available while the computer sleeps.");
  };
  const publishVersion = (row: Publication) => {
    const target = props.target;
    const selected = path();
    const key = JSON.stringify([ownerKey(owner()), "publish-version", row.id, selected]);
    let request = mutationRequests.get(key);
    if (!request) { request = newId(); mutationRequests.set(key, request); }
    const id = request;
    return perform(row.id, async () => {
      if (!target) throw new Error("Open a conversation to publish an output from its checkout.");
      const response = await rpc.call<Publication>(M.PUBLISH_OUTPUT, hostParams(target, {
        chatId: target.chatId, selectedPath: outputPath(selected), name: row.name, publicationId: row.id, requestId: id,
      }));
      mutationRequests.delete(key);
      return response;
    }, "A new private version is published at the same link.");
  };
  const loadVersions = async (row: Publication) => {
    const mine = generation;
    if (versionFocus() === row.id) { setVersionFocus(null); return; }
    await perform(`versions:${row.id}`, async () => {
      const response = await accountCall<{ versions: PublicationVersion[] }>(M.CLOUD_LIST_PUBLICATION_VERSIONS, { publicationId: row.id });
      if (!response || mine !== generation) return null;
      if (!Array.isArray(response.versions)) throw new Error("Publication versions could not be read.");
      setVersions(previous => ({ ...previous, [row.id]: response.versions }));
      setVersionFocus(row.id);
      return response;
    }, "Version history loaded.");
  };
  const open = (row: Publication) => {
    try { window.open(publicationUrl(row.url), "_blank", "noopener,noreferrer"); }
    catch (e) { setError(errorText(e)); }
  };
  const copy = async (row: Publication) => {
    try { await navigator.clipboard.writeText(publicationUrl(row.url)); setNotice("Published link copied."); }
    catch (e) { setError(errorText(e, "The link could not be copied.")); }
  };

  return <section class="ws-publications" aria-label="Published outputs">
    <div class="ws-publications-heading"><strong>Published outputs</strong><Button size="sm" variant="ghost" disabled={loading() || !!busy() || !owner()} onClick={() => void refresh()}>Refresh</Button></div>
    <Show when={owner()} fallback={<div class="ws-faint ws-small">Sign in to publish and manage durable links.</div>}>
      <Show when={props.target}>
      <form class="ws-publish-form" onSubmit={e => { e.preventDefault(); void publish(); }}>
        <input class="ws-search-input" disabled={!!busy()} aria-label="Output file or folder" placeholder="Output file or folder, e.g. dist" value={path()} onInput={e => { setPath(e.currentTarget.value); setPublicationId(newId()); setRequestId(newId()); }} />
        <input class="ws-search-input" disabled={!!busy()} aria-label="Published output name" placeholder="Name (optional)" value={name()} onInput={e => { setName(e.currentTarget.value); setRequestId(newId()); }} />
        <Button size="sm" disabled={!path().trim() || !!busy() || props.target?.archived} type="submit">{busy() === "publish" ? "Publishing…" : "Publish privately"}</Button>
      </form>
      </Show>
      <div class="ws-small ws-faint">Published links stay available when the source computer sleeps. New publications are private.</div>
      <Show when={loading()}><Spinner label="Loading published outputs" /></Show>
      <For each={rows()}>{row => {
        const [recipients, setRecipients] = createSignal((row.recipients ?? []).join(", "));
        return <div class="ws-publication-row">
        <div class="ws-publication-description"><strong class="ws-truncate">{row.name}</strong><span class="ws-publication-badge">{row.visibility === "public" ? "Public" : "Private"}</span><span class="ws-small ws-faint">Revision {row.revision}{row.versions ? ` · ${row.versions.length} versions` : ""}</span></div>
        <div class="ws-publication-actions">
          <Button size="sm" variant="ghost" onClick={() => open(row)}>Open</Button>
          <Button size="sm" variant="ghost" onClick={() => void copy(row)}>Copy link</Button>
          <Button size="sm" variant="ghost" disabled={!!busy()} onClick={() => void loadVersions(row)}>Versions</Button>
          <Show when={props.target}><Button size="sm" variant="ghost" disabled={!!busy() || !path().trim() || props.target?.archived || row.visibility === "public"} title={row.visibility === "public" ? "Make this publication private before publishing another version." : "Publish the selected output path as a new version at this link."} onClick={() => void publishVersion(row)}>Publish new version</Button></Show>
          <Button size="sm" variant="ghost" disabled={!!busy()} onClick={() => void perform(row.id, () => accountMutation(M.CLOUD_SET_PUBLICATION_VISIBILITY, { publicationId: row.id, visibility: row.visibility === "public" ? "private" : "public", expectedRevision: row.revision }), row.visibility === "public" ? "The publication is private." : "The publication is public. Anyone with the link can open it.")}>{row.visibility === "public" ? "Make private" : "Make public"}</Button>
          <Button size="sm" variant="ghost" disabled={!!busy()} onClick={() => void perform(row.id, () => accountMutation(M.CLOUD_UNPUBLISH_OUTPUT, { publicationId: row.id, expectedRevision: row.revision }), "Publication removed. Its link no longer serves this output.")}>Unpublish</Button>
        </div>
        <details class="ws-small"><summary>Private sharing</summary>
          <form class="ws-publish-form" onSubmit={event => {
            event.preventDefault();
            const selectedRecipients = recipients();
            void perform(row.id, () => accountMutation(M.CLOUD_SET_PUBLICATION_VISIBILITY, privatePublicationAccess(row, selectedRecipients)), "Private publication access saved.");
          }}>
            <input class="ws-search-input" disabled={!!busy()} aria-label={`Recipient account IDs for ${row.name}`} placeholder="Recipient account IDs, separated by commas" value={recipients()} onInput={event => setRecipients(event.currentTarget.value)} />
            <Button size="sm" variant="ghost" type="submit" disabled={!!busy()}>{row.visibility === "public" ? "Make private and save access" : "Save private access"}</Button>
          </form>
          <div class="ws-faint">Only you and these signed-in accounts can open this private publication. An empty list keeps access owner-only.</div>
        </details>
        <Show when={versionFocus() === row.id}>
          <div class="ws-publication-versions" aria-label={`Versions of ${row.name}`}>
            <For each={versions()[row.id] ?? []}>{version => <div class="ws-publication-description ws-small">
              <span>{version.versionId.slice(0, 12)}</span>
              <span class="ws-faint">{version.state} · {version.sizeBytes.toLocaleString()} bytes</span>
              <Show when={version.versionId === row.versionId} fallback={<Button size="sm" variant="ghost" disabled={!!busy() || version.state !== "committed"} onClick={() => void perform(row.id, () => accountMutation(M.CLOUD_ACTIVATE_PUBLICATION_VERSION, { publicationId: row.id, versionId: version.versionId, expectedRevision: row.revision }), "Published version updated.")}>Use version</Button>}><span>Current</span></Show>
            </div>}</For>
          </div>
        </Show>
      </div>;
      }}</For>
      <Show when={!loading() && !rows().length && !error()}><div class="ws-small ws-faint">No published outputs yet.</div></Show>
    </Show>
    <Show when={error()}><Banner tone="danger">{error()}</Banner></Show>
    <Show when={notice()}><div class="ws-small" role="status">{notice()}</div></Show>
  </section>;
}
