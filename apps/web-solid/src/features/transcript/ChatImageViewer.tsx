// The image viewer for a file a reply links to. The chat's computer finds the path, as it does for the Files panel;
// each opening reads it again, since agents save new screenshots over old ones.
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { state } from "@/core/store";
import { type FileChunk, readFileBytes } from "@/features/workspace/files/pdf";
import { ImageViewer } from "@/ui/ImageViewer";
import { imageMime, imageUrl, releaseImageUrl } from "@/ui/imageUrl";
import { createEffect, createSignal } from "solid-js";

export function ChatImageViewer(props: { open: boolean; onClose: () => void; opener: () => HTMLElement | null; chatId: string; name: string; path: string }) {
  const [src, setSrc] = createSignal<string>();
  const [error, setError] = createSignal<string>();
  createEffect(() => [props.open, props.chatId, props.path] as const, ([open, chatId, path]) => {
    if (!open) return;
    let cancelled = false;
    let url: string | undefined;
    const targetDeviceId = state.chats[chatId]?.deviceId ?? null;
    const load = async () => {
      const bytes = await readFileBytes((offset, expectedCheckoutId, expectedContentHash) => rpc.call<FileChunk>(M.READ_WORKSPACE_FILE_CHUNK, {
        chatId, targetDeviceId, path, offset, expectedCheckoutId, expectedContentHash,
      }), null, null, () => cancelled);
      url = await imageUrl([bytes as BlobPart], imageMime(path));
      if (cancelled) releaseImageUrl(url);
      else setSrc(url);
    };
    load().catch((reason: unknown) => { if (!cancelled) setError(reason instanceof Error ? reason.message : String(reason)); });
    return () => {
      cancelled = true;
      releaseImageUrl(url);
      setSrc(undefined);
      setError(undefined);
    };
  });
  return <ImageViewer open={props.open} name={props.name} src={src()} note={error()} onClose={props.onClose} onReturnFocus={() => props.opener()?.focus()} />;
}
