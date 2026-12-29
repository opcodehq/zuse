import { For, Match, Show, Switch } from "solid-js";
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
  const button = (label: string) => <><span>{label}</span><Icon name="alt-arrow-right" size={14} /></>;
  return (
    <Switch>
      <Match when={of("text")}>{item => <p class={[`t-widget-${item().style ?? "body"}`]} data-tone={item().tone}>{item().text}</p>}</Match>
      <Match when={of("number")}>{item => <div class="t-widget-number" data-tone={item().tone}><strong>{item().value}</strong><span>{item().label}</span></div>}</Match>
      <Match when={of("gauge")}>{item => (
        <div class="t-widget-gauge" data-tone={item().tone}>
          <span>{item().label}</span><span>{item().text}</span>
          <div role="meter" aria-label={item().label} aria-valuemin={0} aria-valuemax={1} aria-valuenow={item().value} aria-valuetext={item().text}><i style={{ width: `${item().value * 100}%` }} /></div>
        </div>
      )}</Match>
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

function Entry(props: { entry: ListItem }) {
  const content = () => <>
    <Show when={props.entry.done !== undefined}>
      <Show when={props.entry.done} fallback={<i class="t-widget-box" role="img" aria-label="Open" />}><Icon name="check-circle" size={16} label="Done" /></Show>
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
