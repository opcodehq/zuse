// `ui.image` in an agent's visual: the asset stored beside its script, opened full size with a click.
import { state } from "@/core/store";
import { DeviceImageViewer } from "@/features/transcript/DeviceImageViewer";
import { imageState, loadImage } from "@/features/transcript/resources";
import { createEffect, createSignal, Show } from "solid-js";
import type { JsonObject } from "./visual-session";
import { visuals } from "./visual-session";
import { num } from "./visual-style";

/** Where the engine keeps an asset (`store_visual_assets` in crates/engine/src/uploads.rs). */
function assetPath(script: string, name: string): string | null {
  const ending = "-visual.luau";
  if (!script.endsWith(ending) || !/^(?!\.)[A-Za-z0-9._-]{1,64}$/.test(name)) return null;
  return `${script.slice(0, -ending.length)}-asset-${name}`;
}

/** `inButton`: inside a stack the script made clickable, where a click is the script's. */
export function VisualImage(props: { vkey: string; value: JsonObject; inButton?: boolean }) {
  let opener: HTMLButtonElement | undefined;
  const [open, setOpen] = createSignal(false);
  const asset = () => String(props.value.asset ?? "");
  const name = () => (typeof props.value.alt === "string" && props.value.alt) || asset();
  const path = () => assetPath(visuals[props.vkey]?.script ?? "", asset());
  const device = () => state.chats[visuals[props.vkey]?.chatId ?? ""]?.deviceId ?? null;
  createEffect(() => [device(), path()] as const, ([from, file]) => { if (file) void loadImage(from, file); });
  const image = () => { const file = path(); return file ? imageState(device(), file) : undefined; };
  const url = () => { const now = image(); return now?.status === "ready" ? now.url : undefined; };
  // At its own proportions: as wide as the column, never wider than its pixels or taller than `height`.
  const picture = (src: string) => <img class="x-vimage" src={src} alt={name()} style={{ "max-height": `${Math.min(720, Math.max(1, num(props.value.height, 720)))}px` }} />;
  return (
    <Show when={url()} fallback={
      <p class="x-visual-note" role="status">
        {image()?.status === "loading" ? "Loading image…" : `Couldn't show ${asset()}`}
        {/* A read that failed, or an image the cache let go. */}
        <Show when={path() && image()?.status !== "loading"}> <button type="button" class="x-vimage-retry" onClick={(event) => (event.stopPropagation(), void loadImage(device(), path()!, undefined, true))}>Try again</button></Show>
      </p>
    }>
      {(src) => (
        <Show when={!props.inButton} fallback={picture(src())}>
          <button ref={opener} type="button" class="x-vimage-open" aria-label={`Open ${name()}`} onClick={(event) => (event.stopPropagation(), setOpen(true))}>{picture(src())}</button>
          <DeviceImageViewer open={open()} onClose={() => setOpen(false)} opener={() => opener} name={name()} path={path()!} device={device()} />
        </Show>
      )}
    </Show>
  );
}
