// The full-size view every image in the app opens in: wheel, pinch, double-click or the buttons zoom, and dragging pans.
import { Dialog } from "@kobalte/core/dialog";
import { createSignal, onSettled, Show, untrack } from "solid-js";
import { Icon } from "./Icon";
import { fit, panTo, type Point, type Size, type Zoom, zoomTo } from "./imageZoom";
import "./image-viewer.css";

const STEP = 1.25;
/** Pointer travel below this is a click. */
const DRAG = 4;

/** `src` is absent while the image loads or when it can't be read; `note` then says which. */
export function ImageViewer(props: { open: boolean; name: string; src?: string; note?: string; onClose: () => void; onReturnFocus?: () => void }) {
  return (
    <Dialog open={props.open} onOpenChange={(open) => !open && props.onClose()}>
      <Dialog.Portal>
        <Dialog.Overlay class="iv-scrim" />
        <Dialog.Content
          class="iv"
          aria-label={props.name}
          onClick={(event: MouseEvent) => {
            event.stopPropagation();
            // The margin around the stage; the stage itself knows where the image is.
            if (event.target === event.currentTarget) props.onClose();
          }}
          onCloseAutoFocus={(event: Event) => {
            if (!props.onReturnFocus) return;
            event.preventDefault();
            props.onReturnFocus();
          }}
        >
          <Keys on={(key) => (key === "Escape" ? props.onClose : undefined)} />
          <Show when={props.src} keyed fallback={<p class="iv-note" role="status">{props.note ?? "Loading image…"}</p>}>
            {(src) => <Stage src={src} name={props.name} onClose={props.onClose} />}
          </Show>
          <span class="iv-name">{props.name}</span>
          <Dialog.CloseButton class="iv-close" aria-label="Close preview"><Icon name="close" size={18} /></Dialog.CloseButton>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog>
  );
}

/** Keys while the viewer is up. It is the top layer from its first frame, but the dialog takes focus a little later, so these are heard on the document. */
function Keys(props: { on: (key: string) => (() => void) | undefined }) {
  onSettled(() => {
    const press = (event: KeyboardEvent) => {
      if (event.ctrlKey || event.metaKey || event.altKey) return;
      const run = untrack(() => props.on)(event.key);
      if (!run) return;
      event.preventDefault();
      event.stopPropagation();
      run();
    };
    document.addEventListener("keydown", press, true);
    return () => document.removeEventListener("keydown", press, true);
  });
  return null;
}

function Stage(props: { src: string; name: string; onClose: () => void }) {
  let stage!: HTMLDivElement;
  const [view, setView] = createSignal<Size | null>(null);
  const [natural, setNatural] = createSignal<Size | null>(null);
  const [broken, setBroken] = createSignal(false);
  const [chosen, setChosen] = createSignal<Zoom | null>(null);
  const zoom = (): Zoom | null => {
    const image = natural();
    const area = view();
    if (!image || !area?.width || !area.height) return null;
    const at = chosen();
    return at && !at.fitted ? panTo(at, at.pan, image, area) : fit(image, area);
  };
  /** Change the zoom shown now; nothing to do before the image is laid out. */
  const change = (next: (zoom: Zoom, image: Size, area: Size) => Zoom | null) => untrack(() => {
    const now = zoom();
    if (now) setChosen(next(now, natural()!, view()!));
  });
  const scaleBy = (factor: number, anchor: Point = { x: 0, y: 0 }) => change((now, image, area) => zoomTo(now, now.scale * factor, anchor, image, area));
  const actual = () => change((now, image, area) => zoomTo(now, 1, { x: 0, y: 0 }, image, area));
  const reset = () => setChosen(null);

  const fromCentre = (at: { clientX: number; clientY: number }): Point => {
    const box = stage.getBoundingClientRect();
    return { x: at.clientX - box.left - box.width / 2, y: at.clientY - box.top - box.height / 2 };
  };
  const onImage = (at: Point) => {
    const now = untrack(zoom);
    const image = untrack(natural);
    return !!now && !!image && Math.abs(at.x - now.pan.x) <= (image.width * now.scale) / 2 && Math.abs(at.y - now.pan.y) <= (image.height * now.scale) / 2;
  };

  const pointers = new Map<number, Point>();
  let travelled = 0;
  const middle = () => {
    const [a, b] = [...pointers.values()];
    return { x: (a!.x + (b ?? a!).x) / 2, y: (a!.y + (b ?? a!).y) / 2 };
  };
  const spread = () => {
    const [a, b] = [...pointers.values()];
    return b ? Math.hypot(a!.x - b.x, a!.y - b.y) : 0;
  };
  const move = (event: PointerEvent) => {
    if (!pointers.has(event.pointerId)) return;
    const [from, gap] = [middle(), spread()];
    pointers.set(event.pointerId, fromCentre(event));
    const [to, wide] = [middle(), spread()];
    travelled += Math.hypot(to.x - from.x, to.y - from.y) + Math.abs(wide - gap);
    if (travelled < DRAG) return;
    change((now, image, area) => {
      const scaled = gap && wide ? zoomTo(now, (now.scale * wide) / gap, from, image, area) : now;
      return panTo(scaled, { x: scaled.pan.x + to.x - from.x, y: scaled.pan.y + to.y - from.y }, image, area);
    });
  };
  const release = (event: PointerEvent) => pointers.delete(event.pointerId);

  onSettled(() => {
    const measure = () => setView({ width: stage.clientWidth, height: stage.clientHeight });
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(stage);
    // Registered by hand: the page must not scroll or zoom along, which a passive listener can't prevent.
    const wheel = (event: WheelEvent) => {
      event.preventDefault();
      const unit = event.deltaMode === WheelEvent.DOM_DELTA_LINE ? 40 : 1;
      if (!event.ctrlKey && Math.abs(event.deltaX) > Math.abs(event.deltaY))
        return change((now, image, area) => panTo(now, { x: now.pan.x - event.deltaX * unit, y: now.pan.y }, image, area));
      // A trackpad pinch arrives as a ctrl-wheel with much smaller steps.
      const speed = event.ctrlKey ? 0.01 : 0.0025;
      scaleBy(Math.exp(Math.min(1, Math.max(-1, -event.deltaY * unit * speed))), fromCentre(event));
    };
    stage.addEventListener("wheel", wheel, { passive: false });
    return () => {
      observer.disconnect();
      stage.removeEventListener("wheel", wheel);
    };
  });

  const keys: Record<string, () => void> = { "+": () => scaleBy(STEP), "=": () => scaleBy(STEP), "-": () => scaleBy(1 / STEP), _: () => scaleBy(1 / STEP), "0": reset, "1": actual };
  const percent = () => `${Math.round((zoom()?.scale ?? 1) * 100)}%`;
  return (
    <>
      <Keys on={(key) => keys[key]} />
      <div
        ref={stage}
        class="iv-stage"
        data-zoomed={zoom()?.fitted === false ? "true" : undefined}
        onPointerDown={(event) => {
          if (event.button !== 0) return;
          if (!pointers.size) travelled = 0;
          pointers.set(event.pointerId, fromCentre(event));
          stage.setPointerCapture(event.pointerId);
        }}
        onPointerMove={move}
        onPointerUp={release}
        onPointerCancel={release}
        onClick={(event) => {
          if (travelled < DRAG && !onImage(fromCentre(event))) props.onClose();
        }}
        onDblClick={(event) => {
          const at = fromCentre(event);
          if (!onImage(at)) return;
          change((now, image, area) => (now.fitted ? zoomTo(now, Math.max(1, now.scale * 2), at, image, area) : null));
        }}
      >
        <Show when={!broken()} fallback={<p class="iv-note" role="status">This image can't be shown here.</p>}>
          <img
            src={props.src}
            alt={props.name}
            draggable="false"
            onLoad={(event) => {
              const { naturalWidth, naturalHeight } = event.currentTarget;
              // An SVG without a size of its own reports none.
              setNatural(naturalWidth && naturalHeight ? { width: naturalWidth, height: naturalHeight } : { width: 1024, height: 1024 });
            }}
            onError={() => setBroken(true)}
            style={zoom()
              ? {
                  width: `${natural()!.width * zoom()!.scale}px`,
                  height: `${natural()!.height * zoom()!.scale}px`,
                  transform: `translate(calc(-50% + ${zoom()!.pan.x}px), calc(-50% + ${zoom()!.pan.y}px))`,
                }
              : { visibility: "hidden" }}
          />
        </Show>
      </div>
      <div class="iv-controls" role="group" aria-label="Zoom">
        <button type="button" aria-label="Zoom out" title="Zoom out (−)" onClick={() => scaleBy(1 / STEP)}>−</button>
        <button type="button" class="iv-percent" aria-label={`Actual size, now ${percent()}`} title="Actual size (1)" onClick={actual}>{percent()}</button>
        <button type="button" aria-label="Zoom in" title="Zoom in (+)" onClick={() => scaleBy(STEP)}>+</button>
        <button type="button" class="iv-fit" title="Fit to window (0)" onClick={reset}>Fit</button>
      </div>
    </>
  );
}
