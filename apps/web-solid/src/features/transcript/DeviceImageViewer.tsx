// The image viewer for a file kept with a chat's attachments.
import { ImageViewer } from "@/ui/ImageViewer";
import { createEffect } from "solid-js";
import { imageState, loadImage } from "./resources";

export function DeviceImageViewer(props: { open: boolean; onClose: () => void; opener: () => HTMLElement | undefined; name: string; path: string; device: string | null }) {
  // The thumbnail loaded it already, unless that failed or the cache let it go since.
  createEffect(() => [props.open, props.device, props.path] as const, ([open, device, path]) => { if (open) void loadImage(device, path, undefined, true); });
  const image = () => imageState(props.device, props.path);
  const src = () => { const now = image(); return now?.status === "ready" ? now.url : undefined; };
  const note = () => { const now = image(); return now?.status === "failed" ? now.error : undefined; };
  return <ImageViewer open={props.open} name={props.name} src={src()} note={note()} onClose={props.onClose} onReturnFocus={() => props.opener()?.focus()} />;
}
