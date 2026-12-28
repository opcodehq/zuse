// Wrapped on screen: the year's story over the whole page, one card at a time (crates/ui/src/wrapped/card.rs).
import { Avatar } from "@/features/interns/Avatar";
import { colors, mascots } from "@/features/interns/mascots";
import { modalKeys } from "@/features/extras/modal";
import { message } from "@/features/settings/data";
import { paintDitherColumns } from "@/ui/dither-chart";
import { resolvedTheme } from "@/shell/theme";
import { Icon } from "@/ui/Icon";
import { createEffect, createMemo, createSignal, For, Match, onSettled, Show, Switch } from "solid-js";
import { ENOUGH_TURNS, keyTarget, swipe, type Card, type Chart, type Face, type Story } from "./model";
import { closeWrapped, loadStory } from "./state";
import "./wrapped.css";

type Loaded = { story: Story } | { error: string } | null;

export function Wrapped(props: { year: number }) {
  let root!: HTMLDivElement;
  const [loaded, setLoaded] = createSignal<Loaded>(null);
  const [at, setAt] = createSignal(0);
  const story = () => {
    const value = loaded();
    return value && "story" in value ? value.story : null;
  };
  const error = () => {
    const value = loaded();
    return value && "error" in value ? value.error : null;
  };
  /** The cards and the picture after them. */
  const pages = () => (story()?.cards.length ? story()!.cards.length + 1 : 0);
  const card = createMemo(() => story()?.cards[at()]);
  const show = (page: number) => setAt(Math.max(0, Math.min(page, Math.max(0, pages() - 1))));

  let asked = 0;
  const load = () => {
    const ask = ++asked;
    setLoaded(null);
    loadStory(props.year).then(
      value => ask === asked && setLoaded({ story: value }),
      reason => ask === asked && setLoaded({ error: message(reason) }),
    );
  };
  onSettled(() => {
    root.focus();
    load();
    return () => { asked++; };
  });

  const contain = modalKeys(() => root, closeWrapped);
  const onKeyDown = (event: KeyboardEvent) => {
    contain(event);
    if (event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey) return;
    // A focused button answers Enter and Space itself.
    if ((event.key === "Enter" || event.key === " ") && event.target !== root) return;
    const target = keyTarget(event.key, at(), pages());
    if (target === null) return;
    event.preventDefault();
    event.stopPropagation();
    show(target);
  };

  let from: { x: number; y: number } | null = null;
  const onPointerUp = (event: PointerEvent) => {
    const start = from;
    from = null;
    if (!start || (event.target as HTMLElement).closest("button")) return;
    const turned = swipe(event.clientX - start.x, event.clientY - start.y);
    if (turned) return void show(at() + turned);
    // A tap: the left third goes back, the rest goes on. A drag that is not a swipe does nothing.
    if (Math.hypot(event.clientX - start.x, event.clientY - start.y) > 8) return;
    show(at() + (event.clientX < window.innerWidth / 3 ? -1 : 1));
  };

  return (
    <div
      ref={root}
      class="wr"
      role="dialog"
      aria-modal="true"
      aria-label={`Wrapped ${props.year}`}
      tabindex="-1"
      data-kind={card()?.kind}
      onKeyDown={onKeyDown}
      onPointerDown={event => { from = event.isPrimary ? { x: event.clientX, y: event.clientY } : null; }}
      onPointerCancel={() => { from = null; }}
      onPointerUp={onPointerUp}
    >
      <header class="wr-head">
        <div class="wr-bars" aria-hidden="true">
          <For each={Array.from({ length: pages() })}>{(_, index) => <span data-told={index() <= at() ? "true" : undefined} />}</For>
        </div>
        <button type="button" class="wr-round" aria-label="Close" title="Close" onClick={closeWrapped}><Icon name="close" size={14} /></button>
      </header>
      <main class="wr-stage" aria-live="polite">
        <Switch>
          <Match when={error() !== null}>
            <Message title="Your year could not be counted" detail={error()!}>
              <button type="button" class="wr-button" data-main="true" onClick={load}>Try again</button>
            </Message>
          </Match>
          <Match when={!story()}><Message title="Adding up your year…" /></Match>
          <Match when={!pages()}>
            <Message title="Not enough to tell yet" detail={`Wrapped needs at least ${ENOUGH_TURNS} turns in ${props.year}. Come back after a few more chats.`}>
              <Notes notes={story()!.notes} />
            </Message>
          </Match>
          <Match when={card()} keyed>{current => <CardView card={current} story={story()!} />}</Match>
          <Match when={story()}>{value => <Share story={value()} year={props.year} />}</Match>
        </Switch>
      </main>
      <footer class="wr-foot">
        <span>Counted on your own computers. Nothing is uploaded.</span>
        <div class="wr-steps">
          <Show when={at() > 0}>
            <button type="button" class="wr-round" data-line="true" aria-label="Back" title="Back" onClick={() => show(at() - 1)}><Icon name="arrow-left" size={18} /></button>
          </Show>
          <Show when={at() + 1 < pages()}>
            <button type="button" class="wr-round" data-line="true" aria-label="Next" title="Next" onClick={() => show(at() + 1)}><Icon name="arrow-right" size={18} /></button>
          </Show>
        </div>
      </footer>
    </div>
  );
}

function Message(props: { title: string; detail?: string; children?: unknown }) {
  return (
    <div class="wr-message">
      <h2>{props.title}</h2>
      <Show when={props.detail}><p>{props.detail}</p></Show>
      {props.children as never}
    </div>
  );
}

function CardView(props: { card: Card; story: Story }) {
  const opening = () => props.card.kind === "opening";
  return (
    <section class="wr-card" data-opening={opening() ? "true" : undefined} style={{ "--letters": Math.max(3, [...props.card.figure].length) }}>
      <p class="wr-lead">{props.card.lead}</p>
      <h2 class="wr-figure">{props.card.figure}<Show when={props.card.unit}> <small>{props.card.unit}</small></Show></h2>
      <Show when={props.card.detail}><p class="wr-detail">{props.card.detail}</p></Show>
      <Show when={props.card.chart}>{chart => <div class="wr-chart"><ChartView chart={chart()} /></div>}</Show>
      <Show when={opening()}>
        <div class="wr-chart"><Faces faces={cast(props.story)} size={88} /></div>
        <Notes notes={props.story.notes} />
      </Show>
    </section>
  );
}

/** Where the numbers stop: a late start, a missing computer. */
function Notes(props: { notes: string[] }) {
  return <div class="wr-notes"><For each={props.notes}>{note => <p>{note}</p>}</For></div>;
}

/** The user's own Interns, or a few of the house's. */
function cast(story: Story): Face[] {
  const own = story.cards.flatMap(card => (card.chart?.type === "interns" ? card.chart.rows : []));
  if (own.length) return own.map(({ name, avatar, image }) => ({ name, avatar, image }));
  return [0, 2, 4, 6].map(index => ({ name: "", avatar: { mascot: mascots[index]!.id, color: colors[index]!.id } }));
}

function Faces(props: { faces: (Face & { value?: string })[]; size: number }) {
  return (
    <div class="wr-faces">
      <For each={props.faces}>
        {face => (
          <figure>
            <Avatar avatar={face.avatar} image={face.image} size={props.size} />
            <Show when={face.value}><figcaption>{face.name}<small>{face.value}</small></figcaption></Show>
          </figure>
        )}
      </For>
    </div>
  );
}

function ChartView(props: { chart: Chart }) {
  const columns = () => (props.chart.type === "columns" ? props.chart : null);
  const ranking = () => (props.chart.type === "ranking" ? props.chart.rows : null);
  const interns = () => (props.chart.type === "interns" ? props.chart.rows : null);
  return (
    <Switch>
      <Match when={columns()}>{chart => <Columns {...chart()} />}</Match>
      <Match when={ranking()}>
        {rows => (
          <ol class="wr-ranks">
            <For each={rows()}>
              {row => <li><span>{row.label}</span><span>{row.value}</span><i style={{ "--share": row.share }} /></li>}
            </For>
          </ol>
        )}
      </Match>
      <Match when={interns()}>{rows => <Faces faces={rows()} size={112} />}</Match>
    </Switch>
  );
}

const HEIGHT = 132;
function Columns(props: { values: number[]; marked: number; from: string; to: string }) {
  let canvas!: HTMLCanvasElement;
  const [width, setWidth] = createSignal(0);
  onSettled(() => {
    const observer = new ResizeObserver(() => setWidth(canvas.clientWidth));
    observer.observe(canvas);
    return () => observer.disconnect();
  });
  createEffect(() => [width(), props.values, props.marked, resolvedTheme()] as const, ([across, values, marked]) => {
    const ctx = canvas.getContext("2d");
    if (!ctx || !across) return;
    const scale = window.devicePixelRatio || 1;
    canvas.width = across * scale;
    canvas.height = HEIGHT * scale;
    ctx.scale(scale, scale);
    const style = getComputedStyle(canvas);
    const rgb = (name: string) => style.getPropertyValue(name).split(",").map(Number);
    const most = Math.max(...values);
    paintDitherColumns(ctx, across, HEIGHT, most, values.map((value, index) => (index === marked ? 0 : value)), rgb("--wr-quiet-rgb"));
    paintDitherColumns(ctx, across, HEIGHT, most, values.map((value, index) => (index === marked ? value : 0)), rgb("--wr-mark-rgb"), style.getPropertyValue("--wr-outline").trim());
  });
  return (
    <div>
      <canvas ref={canvas} class="wr-columns" style={{ height: `${HEIGHT}px` }} aria-hidden="true" />
      <div class="wr-ends"><span>{props.from}</span><span>{props.to}</span></div>
    </div>
  );
}

const bytes = (picture: string) => new Blob([Uint8Array.from(atob(picture), letter => letter.charCodeAt(0))], { type: "image/png" });

function Share(props: { story: Story; year: number }) {
  const [outcome, setOutcome] = createSignal<{ text: string; failed?: boolean } | null>(null);
  const picture = () => props.story.picture ?? "";
  const save = () => {
    const url = URL.createObjectURL(bytes(picture()));
    const link = Object.assign(document.createElement("a"), { href: url, download: `zuse-wrapped-${props.year}.png` });
    link.click();
    setTimeout(() => URL.revokeObjectURL(url), 10_000);
  };
  const copy = async () => {
    try {
      await navigator.clipboard.write([new ClipboardItem({ "image/png": bytes(picture()) })]);
      setOutcome({ text: "Copied" });
    } catch {
      // Pages on plain http have no image clipboard.
      setOutcome({ text: "The image could not be copied. Save it instead.", failed: true });
    }
  };
  return (
    <Show when={props.story.picture} fallback={<Message title="The image could not be drawn." />}>
      <section class="wr-share">
        <img src={`data:image/png;base64,${picture()}`} alt={props.story.pictureAlt} width="1080" height="1350" draggable="false" />
        <div>
          <h2>Share your year</h2>
          <p>The picture has no project names, computer names or costs.</p>
          <div class="wr-actions">
            <button type="button" class="wr-button" data-main="true" onClick={save}>Save image</button>
            <button type="button" class="wr-button" onClick={() => void copy()}>Copy image</button>
          </div>
          <p class="wr-outcome" role="status" data-failed={outcome()?.failed ? "true" : undefined}>{outcome()?.text}</p>
        </div>
      </section>
    </Show>
  );
}
