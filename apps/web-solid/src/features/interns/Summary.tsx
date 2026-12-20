import { createMemo, For, Show } from "solid-js";
import type { JSX } from "@solidjs/web";
import { summaryBlock } from "./summary-block";

export function Summary(props: { spec: string; fallback: JSX.Element }) {
  const block = createMemo(() => summaryBlock(props.spec));
  return (
    <Show when={block()} keyed fallback={props.fallback}>
      {data => {
        if (data.kind === "List") return <ul class="zp-summary"><For each={data.items}>{item => <li>{item}</li>}</For></ul>;
        if (data.kind === "KeyValue") return <dl class="zp-summary"><For each={data.pairs}>{item => <div><dt>{item.key}</dt><dd>{item.value}</dd></div>}</For></dl>;
        const max = Math.max(...data.points.map(p => p.value)) || 1;
        return <figure class="zp-summary">
          <figcaption>{data.title}</figcaption>
          <For each={data.points}>{(point, i) => <div>
            <span>{point.label}</span>
            <span class="zp-track" data-series={i() % 2} aria-hidden="true"><i style={{ width: (point.value / max) * 100 + "%" }} /></span>
            <strong>{point.value} <small>{data.unit}</small></strong>
          </div>}</For>
        </figure>;
      }}
    </Show>
  );
}
