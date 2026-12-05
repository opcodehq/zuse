import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { imageUrl, releaseImageUrl } from "@/ui/imageUrl";
import { IconButton } from "@/ui/primitives";
import { createEffect, createSignal, onCleanup, Show } from "solid-js";
import { readErrorText, type Target } from "../store";
import type { WorkspaceFileText } from "../types";
import { basename } from "../util";
import { FILE_TRANSFER_LIMIT, readFileBytes, type FileChunk } from "./pdf";

export function FileDownload(props: { target: Target; file: WorkspaceFileText }) {
  const [busy, setBusy] = createSignal(false);
  const [progress, setProgress] = createSignal(0);
  const [error, setError] = createSignal<string | null>(null);
  let generation = 0;
  onCleanup(() => { generation++; });
  createEffect(() => [props.file.path, props.file.contentHash, props.target.chatId, props.target.deviceId] as const, () => {
    generation++; setBusy(false); setError(null);
  });
  const download = async () => {
    if (busy()) return;
    const current = ++generation;
    const path = props.file.path;
    const checkout = props.file.checkoutId;
    const hash = props.file.contentHash ?? null;
    const chatId = props.target.chatId;
    const targetDeviceId = props.target.deviceId;
    setBusy(true); setError(null); setProgress(0);
    const cancelled = () => current !== generation;
    try {
      const bytes = await readFileBytes((offset, expectedCheckoutId, expectedContentHash) => rpc.call<FileChunk>(M.READ_WORKSPACE_FILE_CHUNK, {
        chatId, targetDeviceId, path, offset, expectedCheckoutId, expectedContentHash,
      }), checkout, hash, cancelled, undefined, (received, size) => {
        if (!cancelled()) setProgress(size ? Math.round(received / size * 100) : 100);
      });
      if (cancelled()) return;
      // Downloads always use an inert MIME type, including HTML and SVG files.
      const url = await imageUrl([bytes as BlobPart], "application/octet-stream");
      if (cancelled()) { releaseImageUrl(url); return; }
      const link = document.createElement("a");
      link.href = url;
      link.download = basename(path).replace(/[\x00-\x1f\x7f]/g, "_") || "download";
      document.body.append(link);
      link.click();
      link.remove();
      window.setTimeout(() => releaseImageUrl(url), 60_000);
    } catch (e) {
      if (!cancelled()) setError(readErrorText(e, "Couldn't download this file."));
    } finally {
      if (!cancelled()) setBusy(false);
    }
  };
  return <>
    <IconButton icon="arrow-down" size="sm" iconSize={14} busy={busy()}
      disabled={busy() || props.file.size > FILE_TRANSFER_LIMIT}
      label={props.file.size > FILE_TRANSFER_LIMIT ? "Downloads are limited to 32 MiB" : busy() ? `Downloading ${progress()}%` : "Download file"}
      onClick={() => void download()} />
    <Show when={busy()}><IconButton icon="close" size="sm" iconSize={14} label="Cancel download" onClick={() => { generation++; setBusy(false); }} /></Show>
    <Show when={error()}>{(message) => <span class="ws-download-error" role="alert">{message()}</span>}</Show>
  </>;
}
