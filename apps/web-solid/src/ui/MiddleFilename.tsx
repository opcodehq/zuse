import { createEffect, createSignal, onSettled } from "solid-js";

/** Fit both ends of a filename stem to the available space. */
export function MiddleFilename(props: { name: string; title?: string }) {
  let element!: HTMLSpanElement;
  const [label, setLabel] = createSignal(props.name);
  const fit = () => {
    if (!element) return;
    // Measure rendered DOM: canvas ignores Chrome's minimum font-size setting.
    const probe = document.createElement("span");
    const style = getComputedStyle(element);
    probe.style.cssText = "position:fixed;visibility:hidden;white-space:pre;pointer-events:none";
    probe.style.font = style.font;
    probe.style.letterSpacing = style.letterSpacing;
    probe.setAttribute("aria-hidden", "true");
    document.body.append(probe);
    const measure = (value: string) => { probe.textContent = value; return probe.getBoundingClientRect().width; };
    const width = element.clientWidth;
    try {
      const characters = Array.from(new Intl.Segmenter(undefined, { granularity: "grapheme" }).segment(props.name), part => part.segment);
      if (measure(props.name) <= width) { setLabel(props.name); return; }
      const shorten = (count: number) => {
        const end = Math.floor(count / 2);
        return characters.slice(0, count - end).join("") + "…" + (end ? characters.slice(-end).join("") : "");
      };
      let low = 0, high = characters.length;
      while (low < high) {
        const count = Math.ceil((low + high) / 2);
        if (measure(shorten(count)) <= width) low = count;
        else high = count - 1;
      }
      setLabel(shorten(low));
    } finally { probe.remove(); }
  };
  createEffect(() => props.name, fit);
  onSettled(() => {
    const observer = new ResizeObserver(fit);
    observer.observe(element);
    fit();
    return () => observer.disconnect();
  });
  return <span ref={element} class="cmp-filename attachment-name" title={props.title ?? props.name}>{label()}</span>;
}
