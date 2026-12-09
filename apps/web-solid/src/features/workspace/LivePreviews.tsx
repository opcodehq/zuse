import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { readCloudTarget } from "@/features/connection/cloud";
import { errorText, newId, owner, ownerKey } from "@/features/plugins-cloud/account";
import { Button } from "@/ui/primitives";
import { createEffect, createSignal, For, onCleanup, Show } from "solid-js";
import { Banner } from "./parts";
import { pollPreviewWake, previewServiceMutation, previewSleeping, publicationRequest, publicationUrl } from "./publication-model";
import type { CloudPreviewList, CloudPreviewService } from "./types";

/** Cloud metadata remains readable without a connection to the execution computer. */
export function LivePreviews(props: { workspaceId?: string } = {}) {
  const [list, setList] = createSignal<CloudPreviewList | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [busy, setBusy] = createSignal<string | null>(null);
  const [notice, setNotice] = createSignal<string | null>(null);
  const [recipients, setRecipients] = createSignal("");
  let generation = 0;
  let wakeAbort: AbortController | null = null;
  onCleanup(() => { generation++; wakeAbort?.abort(); });
  const workspaceId = () => props.workspaceId ?? readCloudTarget()?.workspaceId;
  const request = async <T,>(method: string, params: Record<string, unknown>) => {
    const who = owner();
    const id = workspaceId();
    if (!who || !id) return null;
    return publicationRequest<T>((m, p) => rpc.call(m, p), owner, who, method, { ...params, workspaceId: id });
  };
  const refresh = async () => {
    const mine = generation;
    try {
      const response = await request<CloudPreviewList>(M.CLOUD_LIST_PREVIEWS, {});
      if (mine !== generation || !response) return null;
      if (response.workspaceId !== workspaceId() || !Array.isArray(response.services)) throw new Error("The preview list could not be verified. Refresh to retry.");
      setList(response);
      setRecipients((response.recipients ?? []).join(", "));
      return response;
    } catch (e) { if (mine === generation) setError(errorText(e)); return null; }
  };
  createEffect(() => [ownerKey(owner()), workspaceId()] as const, () => {
    generation++;
    wakeAbort?.abort();
    wakeAbort = null;
    setList(null); setError(null); setNotice(null); setBusy(null);
    if (owner() && workspaceId()) void refresh();
  });
  const sleeping = (service: CloudPreviewService) => previewSleeping(list()?.state, service.state);
  const wake = async (service: CloudPreviewService) => {
    if (busy()) return;
    const mine = generation;
    const controller = new AbortController();
    wakeAbort?.abort();
    wakeAbort = controller;
    setBusy(service.id); setError(null); setNotice(null);
    try {
      const response = await request(M.CLOUD_WAKE_PREVIEW, { serviceId: service.id, requestId: newId() });
      if (mine !== generation || !response) return;
      setNotice("Starting preview…");
      const result = await pollPreviewWake(refresh, service.id,
        () => mine === generation && !controller.signal.aborted,
        milliseconds => new Promise<void>(resolve => {
          const finish = () => { clearTimeout(timer); controller.signal.removeEventListener("abort", finish); resolve(); };
          const timer = setTimeout(finish, milliseconds);
          controller.signal.addEventListener("abort", finish, { once: true });
          if (controller.signal.aborted) finish();
        }));
      if (mine !== generation) return;
      setNotice(result === "ready" ? "Preview ready." : result === "timeout" ? "The preview is still starting. Refresh to check its progress." : null);
    } catch (e) { if (mine === generation) setError(errorText(e)); }
    finally { if (mine === generation) setBusy(null); }
  };
  const save = async (key: string, method: string, params: Record<string, unknown>, message = "Preview settings saved.") => {
    if (busy()) return;
    const mine = generation;
    setBusy(key); setError(null); setNotice(null);
    try {
      const response = await request(method, { ...params, requestId: newId() });
      if (mine !== generation || !response) return;
      setNotice(message);
      await refresh();
    } catch (e) { if (mine === generation) setError(errorText(e)); }
    finally { if (mine === generation) setBusy(null); }
  };
  const open = (service: CloudPreviewService) => {
    try { window.open(publicationUrl(service.url), "_blank", "noopener,noreferrer"); }
    catch (e) { setError(errorText(e)); }
  };
  return <Show when={workspaceId() && owner()}><section class="ws-cloud-previews" aria-label="Cloud live previews">
    <div class="ws-publications-heading"><strong>Live previews</strong><Button size="sm" variant="ghost" disabled={!!busy()} onClick={() => { setError(null); void refresh(); }}>Refresh</Button></div>
    <For each={list()?.services ?? []}>{service => {
      const [command, setCommand] = createSignal(service.startCommand ?? "");
      const [cwd, setCwd] = createSignal(service.relativeCwd ?? ".");
      return <div class="ws-publication-row">
      <div class="ws-publication-description"><strong class="ws-truncate">{service.name}</strong><span class="ws-publication-badge">Private</span><span class="ws-faint ws-small">{sleeping(service) ? "Sleeping" : service.state} · {service.port}</span></div>
      <div class="ws-publication-actions">
        <Button size="sm" variant="ghost" disabled={sleeping(service) || service.state !== "ready"} onClick={() => open(service)}>Open</Button>
        <Show when={sleeping(service) || service.state === "stopped" || service.state === "unavailable"}><Button size="sm" variant="ghost" disabled={!!busy()} onClick={() => void wake(service)}>{busy() === service.id ? "Starting…" : sleeping(service) ? "Wake computer" : "Start preview"}</Button></Show>
        <Button size="sm" variant="ghost" disabled={!!busy() || service.state === "stopped" || service.state === "revoked"} onClick={() => void save(`stop:${service.id}`, M.CLOUD_STOP_PREVIEW, previewServiceMutation(list()!, service), "Preview stopped.")}>Stop</Button>
      </div>
      <details class="ws-small"><summary>Restart settings</summary>
        <form class="ws-publish-form" onSubmit={event => {
          event.preventDefault();
          void save(`configure:${service.id}`, M.CLOUD_CONFIGURE_PREVIEW, previewServiceMutation(list()!, service, { startCommand: command().trim(), relativeCwd: cwd().trim() }));
        }}>
          <input class="ws-search-input" disabled={!!busy()} aria-label={`Start command for ${service.name}`} placeholder="Start command, e.g. bun run dev" value={command()} onInput={event => setCommand(event.currentTarget.value)} />
          <input class="ws-search-input" disabled={!!busy()} aria-label={`Working directory for ${service.name}`} placeholder="Working directory relative to checkout" value={cwd()} onInput={event => setCwd(event.currentTarget.value)} />
          <Button size="sm" variant="ghost" type="submit" disabled={!!busy() || !command().trim() || !cwd().trim()}>Save restart command</Button>
        </form>
        <div class="ws-faint">This command starts the app after an authorized wake.</div>
      </details>
    </div>;
    }}</For>
    <Show when={list()}>{metadata => <details class="ws-small"><summary>Share live previews</summary>
      <form class="ws-publish-form" onSubmit={event => {
        event.preventDefault();
        void save("access", M.CLOUD_SET_PREVIEW_ACCESS, { recipients: recipients().split(",").map(value => value.trim()).filter(Boolean), expectedRevision: metadata().revision });
      }}>
        <input class="ws-search-input" disabled={!!busy()} aria-label="Recipient account IDs" placeholder="Recipient account IDs, separated by commas" value={recipients()} onInput={event => setRecipients(event.currentTarget.value)} />
        <Button size="sm" variant="ghost" type="submit" disabled={!!busy()}>Save access</Button>
      </form>
      <div class="ws-faint">Only you and these signed-in accounts can open live previews. An empty list keeps access owner-only.</div>
    </details>}</Show>
    <Show when={list() && !list()!.services.length}><div class="ws-small ws-faint">No live previews registered. Start a development server on the cloud computer.</div></Show>
    <Show when={error()}><Banner tone="danger">{error()}</Banner></Show>
    <Show when={notice()}><div class="ws-small" role="status">{notice()}</div></Show>
  </section></Show>;
}
