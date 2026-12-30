// What the chat's agent made, so the person can judge it here: a pile with the one on show on top and its neighbours
// peeking out at the sides. The top one opens full size; a neighbour or a name brings that one to the top.
import { createEffect, createSignal, For, Show } from "solid-js";
import type { LeadImage } from "@/core/lead-types";
import { DeviceImageViewer } from "@/features/transcript/DeviceImageViewer";
import { imageState, loadImage } from "@/features/transcript/resources";
import "@/features/transcript/transcript.css";

export function Pictures(props: { images: LeadImage[]; device: string | null; index: number; onPick: (index: number) => void }) {
  const [open, setOpen] = createSignal(false);
  let pile!: HTMLDivElement;
  const shown = () => props.images[Math.min(props.index, props.images.length - 1)]!;
  const failed = (image: LeadImage) => imageState(props.device, image.path)?.status === "failed";
  /** Steps from the top one, going round, so both sides have a neighbour. */
  const away = (at: number) => {
    const count = props.images.length, half = Math.floor((count - 1) / 2);
    return ((at - props.index + half + count) % count) - half;
  };
  const press = (image: LeadImage, at: number) => {
    if (at !== props.index) props.onPick(at);
    else if (failed(image)) void loadImage(props.device, image.path, undefined, true);
    else setOpen(true);
  };
  createEffect(() => [props.device, props.images] as const, ([device, images]) => { for (const image of images) void loadImage(device, image.path); });
  return (
    <div class="lead-pictures">
      <div ref={pile} class="lead-pile">
        <For each={props.images}>{(image, at) => (
          <button type="button" data-top={at() === props.index ? "" : undefined} data-hidden={Math.abs(away(at())) > 1 ? "" : undefined} tabindex={at() === props.index ? 0 : -1}
            style={{ "--away": String(away(at())) }} aria-label={at() === props.index && !failed(image) ? `Open ${image.name}` : `Show ${image.name}`} onClick={() => press(image, at())}>
            <Show when={url(props.device, image)} fallback={<span>{failed(image) ? "This picture couldn't be loaded. Try again" : "Loading picture…"}</span>}>{src => <img src={src()} alt="" draggable="false" />}</Show>
          </button>
        )}</For>
      </div>
      <Show when={props.images.length > 1}>
        <div class="lead-names" role="group" aria-label="Pictures">
          <For each={props.images}>{(image, at) => <button type="button" aria-pressed={at() === props.index ? "true" : "false"} onClick={() => props.onPick(at())}>{image.name}</button>}</For>
        </div>
      </Show>
      <DeviceImageViewer open={open()} onClose={() => setOpen(false)} opener={() => pile.querySelector<HTMLButtonElement>("[data-top]") ?? undefined} name={shown().name} path={shown().path} device={props.device} />
    </div>
  );
}

function url(device: string | null, image: LeadImage) {
  const state = imageState(device, image.path);
  return state?.status === "ready" ? state.url : undefined;
}
