import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { createSignal, onCleanup, Show } from "solid-js";
import { readAttachmentBytes, type AttachmentChunk } from "./attachmentBytes";
import { imageUrl, releaseImageUrl } from "./imageUrl";
import { IconButton } from "./primitives";

export function AttachmentDownload(props: { path?: string; name: string; device: string | null }) {
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  let disposed = false;
  onCleanup(() => { disposed = true; });
  const download = async () => {
    if (!props.path || busy()) return;
    const path = props.path, targetDeviceId = props.device, name = props.name;
    setBusy(true); setError(null);
    try {
      const bytes = await readAttachmentBytes(offset => rpc.call<AttachmentChunk>(M.READ_ATTACHMENT_CHUNK, { path, offset, targetDeviceId }), () => disposed);
      if (disposed) return;
      // Always download inert bytes, including HTML and SVG attachments.
      const url = await imageUrl([bytes as BlobPart], "application/octet-stream");
      if (disposed) { releaseImageUrl(url); return; }
      const link = document.createElement("a");
      link.href = url;
      link.download = name.replace(/[<>:"/\\|?*\x00-\x1f\x7f\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/g, "_").replace(/[. ]+$/, "") || "download";
      document.body.append(link);
      try { link.click(); } finally { link.remove(); window.setTimeout(() => releaseImageUrl(url), 60_000); }
    } catch (e) {
      if (!disposed) setError(e instanceof Error ? e.message : String(e));
    } finally {
      if (!disposed) setBusy(false);
    }
  };
  return <span class="attachment-download">
    <IconButton icon="arrow-down" size="sm" iconSize={14} label={`Download ${props.name}`} busy={busy()} disabled={!props.path || busy()} onClick={() => void download()} />
    <Show when={error()}>{message => <span role="alert" class="attachment-download-error">{message()}</span>}</Show>
  </span>;
}
