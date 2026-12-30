import { createSignal, For, Match, onSettled, Show, Switch } from "solid-js";
import { Icon } from "@/ui/Icon";
import type { ListItem, PhoneWidget, WidgetItem } from "./phone-widget";
import "./phone-widget.css";

/** A widget for a phone's Home Screen, drawn the way the phone draws it. */
export function PhoneWidgetCard(props: { widget: PhoneWidget }) {
  return (
    <figure class="t-widget">
      <section class="t-widget-card" aria-label={props.widget.title}>
        <h4>{props.widget.title}</h4>
        <For each={props.widget.items}>{item => <Item item={item} />}</For>
      </section>
      <figcaption><Icon name="smartphone" size={12} />Add it to your Home Screen in Zuse on your phone.</figcaption>
    </figure>
  );
}

type Of<Type extends WidgetItem["type"]> = Extract<WidgetItem, { type: Type }>;

function Item(props: { item: WidgetItem }) {
  const of = <Type extends WidgetItem["type"]>(type: Type) => props.item.type === type ? props.item as Of<Type> : undefined;
  const button = (label: string) => <><span>{label}</span><Icon name="arrow-up-right" size={14} /></>;
  return (
    <Switch>
      <Match when={of("text")}>{item => <p class={[`t-widget-${item().style ?? "body"}`]} data-tone={item().tone}>{item().text}</p>}</Match>
      <Match when={of("number")}>{item => <div class="t-widget-number" data-tone={item().tone}><strong>{item().value}</strong><span>{item().label}</span></div>}</Match>
      <Match when={of("gauge")}>{item => <Gauge gauge={item()} />}</Match>
      <Match when={of("list")}>{item => <ul class="t-widget-list"><For each={item().items}>{entry => <li><Entry entry={entry} /></li>}</For></ul>}</Match>
      <Match when={of("button")}>{item => (
        // Without a link the phone opens the chat, which is this one.
        <Show when={item().link} fallback={<span class="t-widget-button">{button(item().label)}</span>}>
          {link => <a class="t-widget-button" href={link()} target="_blank" rel="noopener noreferrer">{button(item().label)}</a>}
        </Show>
      )}</Match>
      <Match when={of("row")}>{item => <div class="t-widget-row"><For each={item().items}>{part => <div><Item item={part} /></div>}</For></div>}</Match>
    </Switch>
  );
}

/** The side of a dot, and how many there are across and down. */
const DOT = 3, ACROSS = 13, DOWN = 14;
/** When a dot of a four by four square shows: the higher, the denser it has to be there. */
const PATTERN = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
/** What is being done now, thinning out to the right. */
const dots = Array.from({ length: ACROSS * DOWN }, (_, index) => {
  const column = index % ACROSS, row = Math.floor(index / ACROSS);
  const shows = 0.92 - 0.8 * (column + 0.5) / ACROSS > (PATTERN[row % 4 * 4 + column % 4]! + 0.5) / 16;
  return shows ? `M${column * DOT} ${row * DOT}h${DOT}v${DOT}h-${DOT}z` : "";
}).join("");

/** A lane that fills up behind its name. Dots that would run through the words are left out. */
function Gauge(props: { gauge: Of<"gauge"> }) {
  let lane!: HTMLDivElement;
  const [clear, setClear] = createSignal(false);
  onSettled(() => {
    const look = () => {
      const { left, width } = lane.getBoundingClientRect();
      const from = left + width * props.gauge.value;
      const words = [...lane.querySelectorAll(".t-widget-words:not([aria-hidden]) > span")].map(word => word.getBoundingClientRect());
      setClear(props.gauge.value < 1 && words.every(word => word.right <= from || word.left >= from + DOT * ACROSS));
    };
    look();
    const observer = new ResizeObserver(look);
    observer.observe(lane);
    return () => observer.disconnect();
  });
  const words = () => <><span>{props.gauge.label}</span><span>{props.gauge.text}</span></>;
  return (
    <div class="t-widget-gauge" ref={lane} data-tone={props.gauge.tone} style={{ "--done": `${props.gauge.value * 100}%` }}
      role="meter" aria-label={props.gauge.label} aria-valuemin={0} aria-valuemax={1} aria-valuenow={props.gauge.value} aria-valuetext={props.gauge.text}>
      <Show when={clear()}><svg width={DOT * ACROSS} height={DOT * DOWN} shape-rendering="crispEdges" aria-hidden="true"><path d={dots} fill="currentColor" /></svg></Show>
      <div class="t-widget-words">{words()}</div>
      {/* The same words again, dark on the full part. */}
      <div class="t-widget-words" aria-hidden="true">{words()}</div>
    </div>
  );
}

function Entry(props: { entry: ListItem }) {
  const content = () => <>
    <Show when={props.entry.done !== undefined}>
      <i class="t-widget-box" role="img" aria-label={props.entry.done ? "Done" : "Not done"}><Show when={props.entry.done}><Icon name="check" size={11} /></Show></i>
    </Show>
    <span>{props.entry.text}</span>
    <Show when={props.entry.detail}><small>{props.entry.detail}</small></Show>
  </>;
  return (
    <Show when={props.entry.link} fallback={<div class="t-widget-entry" data-done={props.entry.done ? "" : undefined} data-tone={props.entry.tone}>{content()}</div>}>
      {link => <a class="t-widget-entry" data-done={props.entry.done ? "" : undefined} data-tone={props.entry.tone} href={link()} target="_blank" rel="noopener noreferrer">{content()}</a>}
    </Show>
  );
}
