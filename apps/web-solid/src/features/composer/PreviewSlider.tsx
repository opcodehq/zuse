import { createEffect, createMemo, createSignal, createUniqueId, For, onSettled, untrack } from "solid-js";

/** Stop `index` of `count` along the rail: the first at the left end, the last at the right end. */
const stop = (index: number, count: number) => count > 1 ? index / (count - 1) : 0;

/** A single animation clock drives the fill, thumb and elastic ends. */
export function PreviewSlider(props: {
  labels: string[];
  selected: number;
  onChange: (index: number) => void;
}) {
  const filter = `effort-${createUniqueId().replace(/[^a-z0-9]/gi, "")}`;
  let root!: HTMLDivElement;
  let track!: HTMLSpanElement;
  let noise!: SVGFETurbulenceElement;
  let displacement!: SVGFEDisplacementMapElement;
  let shiver = 0;
  let endGlow = 0;
  let endSpeed = 0;
  let frame = 0;
  const [dragging, setDragging] = createSignal(false);
  const initial = untrack(() => ({ selected: props.selected, count: props.labels.length }));
  let target = stop(initial.selected, initial.count);
  let position = target;
  let stretch = 0;
  let stretchSpeed = 0;
  let pull = 0;
  let last = 0;
  let reduced = false;
  const [pointed, setPointed] = createSignal(initial.selected);
  // After release the chosen stop stays shown until the saved value arrives, so the thumb never flashes back to the old one.
  const [held, setHeld] = createSignal(false);
  let holdTimer = 0;
  let keyTimer = 0;
  let keying = false;
  const active = createMemo(() => dragging() || held() ? pointed() : props.selected);
  let previousIndex = initial.selected;
  const select = (index: number) => {
    root?.style.setProperty("--label-from", index >= previousIndex ? "8px" : "-8px");
    previousIndex = index;
    setPointed(index);
  };
  const current = () => props.labels[active()] ?? "Default";

  const paint = (now: number) => {
    frame = 0;
    const dt = Math.min(0.04, last ? (now - last) / 1000 : 1 / 60);
    last = now;
    const steps = Math.max(1, Math.ceil(dt / 0.008));
    for (let i = 0; i < steps; i++) {
      const d = dt / steps;
      position = target;
      if (dragging()) { stretch = pull; stretchSpeed = 0; }
      else { stretchSpeed += ((pull - stretch) * 500 - stretchSpeed * 22) * d; stretch += stretchSpeed * d; }
      endSpeed += (((target >= 0.985 ? 1 : 0) - endGlow) * 260 - endSpeed * 30) * d;
      endGlow += endSpeed * d;
    }
    if (reduced) { stretch = 0; stretchSpeed = 0; endGlow = target >= 0.985 ? 1 : 0; endSpeed = 0; }
    root.style.setProperty("--f", String(Math.max(0, Math.min(1, position))));
    root.style.setProperty("--pull", `${stretch}px`);
    root.style.setProperty("--end", String(Math.max(0,Math.min(1,endGlow))));
    const trembling = !reduced && dragging() && target >= 0.985;
    shiver += ((trembling ? 1 + Math.max(0, stretch) / 14 : 0) - shiver) * Math.min(1, dt / 0.12);
    track.style.filter = shiver > 0.02 ? `url(#${filter}-shiver)` : "";
    noise.setAttribute("seed", String(Math.floor(now / 50) % 100));
    displacement.setAttribute("scale", String(shiver * 1.6));
    const moving = Math.abs(pull - stretch) + Math.abs(stretchSpeed) + Math.abs(endSpeed) > 0.002;
    if ((moving || trembling || shiver > 0.02) && !reduced) frame = requestAnimationFrame(paint);
    else last = 0;
  };
  const wake = () => { if (!frame) frame = requestAnimationFrame(paint); };
  createEffect(() => ({ index: props.selected, count: props.labels.length }), ({ index, count }) => {
    if (untrack(dragging) === false && !keying) {
      clearTimeout(holdTimer);
      setHeld(false);
      target = stop(index, count);
      root?.style.setProperty("--label-from", index >= previousIndex ? "8px" : "-8px");
      previousIndex = index;
      wake();
    }
  });
  onSettled(() => {
    const media = matchMedia("(prefers-reduced-motion: reduce)");
    const sync = () => { reduced = media.matches; wake(); };
    sync();
    media.addEventListener("change", sync);
    return () => { cancelAnimationFrame(frame); media.removeEventListener("change", sync); };
  });
  const pick = (x: number) => {
    const bounds = root.getBoundingClientRect();
    const width = Math.max(1, bounds.width - 24);
    const local = x - bounds.left - 12;
    const count = props.labels.length;
    const index = count > 1 ? Math.round(Math.min(1, Math.max(0, local / width)) * (count - 1)) : 0;
    target = stop(index, count);
    const past = local < 0 ? local : Math.max(0, local - width);
    pull = Math.sign(past) * 28 * (1 - 1 / (Math.abs(past) * 0.55 / 28 + 1));
    select(index);
    wake();
  };
  // The chosen stop stays shown until the saved value arrives; a save that never lands falls back to the saved stop.
  const hold = (index: number) => {
    clearTimeout(holdTimer);
    setPointed(index);
    setHeld(true);
    holdTimer = window.setTimeout(() => { setHeld(false); target = stop(props.selected, props.labels.length); select(props.selected); wake(); }, 2000);
    props.onChange(index);
  };
  // The drag only previews; one save happens on release, so a sweep can't queue stale-based requests.
  const release = (commit: boolean) => {
    if (!untrack(dragging)) return;
    const index = untrack(pointed);
    setDragging(false);
    pull = 0;
    if (commit && index !== props.selected) hold(index);
    else { target = stop(props.selected, props.labels.length); select(props.selected); }
    wake();
  };
  return <div ref={root} class="cmp-preview" role="slider" tabindex={0}
    aria-label="Reasoning effort" aria-valuemin={0} aria-valuemax={Math.max(0, props.labels.length - 1)}
    aria-valuenow={active()} aria-valuetext={current()} data-dragging={dragging() ? "" : undefined}
    data-edge={props.labels.length > 1 ? (active() === 0 ? "min" : active() === props.labels.length - 1 ? "max" : undefined) : undefined}
    onPointerDown={e => { if (e.button !== 0) return; e.preventDefault(); root.focus({ preventScroll: true }); root.setPointerCapture(e.pointerId); clearTimeout(holdTimer); clearTimeout(keyTimer); keying = false; setHeld(false); setDragging(true); pick(e.clientX); }}
    onPointerMove={e => { if (dragging()) pick(e.clientX); }}
    onPointerUp={() => release(true)} onPointerCancel={() => release(false)} onLostPointerCapture={() => release(false)}
    onKeyDown={e => {
      const end = props.labels.length - 1;
      const next = { ArrowLeft: active() - 1, ArrowDown: active() - 1, ArrowRight: active() + 1, ArrowUp: active() + 1, Home: 0, End: end }[e.key];
      if (next === undefined) return;
      e.preventDefault(); e.stopPropagation();
      const index = Math.max(0, Math.min(end, next));
      target = stop(index, props.labels.length); select(index);
      // Holding a key repeats fast, so keys preview and one save follows a short pause.
      clearTimeout(holdTimer); clearTimeout(keyTimer);
      setHeld(true);
      keying = true;
      keyTimer = window.setTimeout(() => { keying = false; index !== props.selected ? hold(index) : setHeld(false); }, 250);
      wake();
    }}>
    <svg class="cmp-preview-filters" aria-hidden="true"><defs>
      <filter id={`${filter}-shiver`} x="-2%" y="-20%" width="104%" height="140%">
        <feTurbulence ref={noise} type="turbulence" baseFrequency="0.015 0.28" numOctaves="1" seed="0" result="noise" />
        <feDisplacementMap ref={displacement} in="SourceGraphic" in2="noise" scale="0" xChannelSelector="R" yChannelSelector="G" />
      </filter>
    </defs></svg>
    <span ref={track} class="cmp-preview-track" aria-hidden="true"><span class="cmp-preview-fill" /><span class="cmp-preview-ticks"><For each={props.labels}>{() => <i />}</For></span></span>
    <span class="cmp-preview-thumb-rail" aria-hidden="true"><span class="cmp-preview-thumb" /></span>
    <span class="cmp-preview-label" aria-hidden="true"><For each={[current()]}>{text => <span>{text}</span>}</For></span>
  </div>;
}
