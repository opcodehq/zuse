// Wrapped on screen: the year's story over the whole page as a deck of posters, each of them ready to post, copy or
// save (crates/ui/src/wrapped/deck.rs).
import { Avatar } from "@/features/interns/Avatar";
import type { Mood } from "@/features/interns/mascot-motion";
import { modalKeys } from "@/features/extras/modal";
import { message } from "@/features/settings/data";
import { Icon } from "@/ui/Icon";
import { createSignal, For, Match, onSettled, Show, Switch } from "solid-js";
import { ENOUGH_TURNS, keyTarget, swipe, type Card, type Story } from "./model";
import { closeWrapped, loadStory } from "./state";
import "./wrapped.css";

type Loaded = { story: Story } | { error: string } | null;
type Outcome = { text: string; failed?: boolean } | null;

export function Wrapped(props: { year: number }) {
  let root!: HTMLDivElement;
  const [loaded, setLoaded] = createSignal<Loaded>(null);
  const [at, setAt] = createSignal(0);
  const [outcome, setOutcome] = createSignal<Outcome>(null);
  const [explained, setExplained] = createSignal(false);
  const story = () => {
    const value = loaded();
    return value && "story" in value ? value.story : null;
  };
  const error = () => {
    const value = loaded();
    return value && "error" in value ? value.error : null;
  };
  const cards = () => story()?.cards ?? [];
  const show = (card: number) => {
    const target = Math.max(0, Math.min(card, cards().length - 1));
    if (target === at()) return;
    setAt(target);
    setOutcome(null);
  };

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
    const target = keyTarget(event.key, at(), cards().length);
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
      style={{ "--wr-tint": cards()[at()]?.tint ?? "#743fe5" }}
      onKeyDown={onKeyDown}
      onPointerDown={event => { from = event.isPrimary ? { x: event.clientX, y: event.clientY } : null; }}
      onPointerCancel={() => { from = null; }}
      onPointerUp={onPointerUp}
    >
      <header class="wr-head">
        <div class="wr-bars" aria-hidden="true">
          <For each={cards()}>{(_, index) => <span data-told={index() <= at() ? "true" : undefined} />}</For>
        </div>
        <button type="button" class="wr-round" aria-label="Close" title="Close" onClick={closeWrapped}><Icon name="close" size={16} /></button>
      </header>
      <main class="wr-stage" aria-live="polite">
        <Switch>
          <Match when={error() !== null}>
            <Message cast={[["dew", "blue", "blocked"]]} title="Your year could not be counted" detail={error()!}>
              <button type="button" class="wr-button" data-main="true" onClick={load}>Try again</button>
            </Message>
          </Match>
          <Match when={!story()}>
            <Message cast={[["hex", "teal", "working"], ["ace", "coral", "working"], ["bones", "violet", "working"]]} title="Adding up your year…" />
          </Match>
          <Match when={!cards().length}>
            <Message cast={[["napper", "teal", "resting"]]} title="Not enough to tell yet" detail={`Wrapped needs at least ${ENOUGH_TURNS} turns in ${props.year}. Come back after a few more chats.`} />
          </Match>
          <Match when={cards().length}>
            <div class="wr-deck">
              <For each={cards()}>
                {(card, index) => {
                  const away = () => index() - at();
                  return (
                    <img
                      src={`data:image/png;base64,${card.picture}`}
                      alt={card.alt}
                      aria-hidden={away() ? "true" : undefined}
                      style={{ "--away": away(), "--far": Math.min(1, Math.abs(away())), "z-index": -Math.abs(away()) }}
                      data-hidden={Math.abs(away()) > 2 ? "true" : undefined}
                      width="1080"
                      height="1350"
                      draggable="false"
                    />
                  );
                }}
              </For>
            </div>
          </Match>
        </Switch>
      </main>
      <footer class="wr-foot">
        <Show when={cards()[at()]} keyed>
          {card => (
            <div class="wr-actions">
              <button type="button" class="wr-round" aria-label="Back" title="Back" disabled={at() === 0} onClick={() => show(at() - 1)}><Icon name="arrow-left" size={16} /></button>
              <Actions card={card} post={story()!.post} year={props.year} done={setOutcome} />
              <button type="button" class="wr-round" aria-label="Next" title="Next" disabled={at() + 1 === cards().length} onClick={() => show(at() + 1)}><Icon name="arrow-right" size={16} /></button>
            </div>
          )}
        </Show>
        <div class="wr-print" role="status" data-outcome={outcome() ? (outcome()!.failed ? "failed" : "done") : undefined}>
          <Show when={!outcome()} fallback={outcome()!.text}>
            <Show when={!explained()} fallback={story()?.notes.join(" ")}>
              {(at() === 0 && story()?.missing) || "Counted on your own computers. Nothing is uploaded."}
              <Show when={story()}> <button type="button" onClick={() => setExplained(true)}>How it counts</button></Show>
            </Show>
          </Show>
        </div>
      </footer>
    </div>
  );
}

/** In place of the cards while there are none, with someone to look at. */
function Message(props: { cast: [mascot: string, color: string, mood: Mood][]; title: string; detail?: string; children?: unknown }) {
  return (
    <div class="wr-message">
      <div class="wr-cast" aria-hidden="true">
        <For each={props.cast}>{([mascot, color, mood]) => <Avatar avatar={{ mascot, color }} mood={mood} size={132} />}</For>
      </div>
      <h2>{props.title}</h2>
      <Show when={props.detail}><p>{props.detail}</p></Show>
      {props.children as never}
    </div>
  );
}

function Actions(props: { card: Card; post: string; year: number; done: (outcome: Outcome) => void }) {
  const file = () => new File(
    [Uint8Array.from(atob(props.card.picture), letter => letter.charCodeAt(0))],
    `zuse-wrapped-${props.year}-${props.card.name}.png`,
    { type: "image/png" },
  );
  /** Phones hand the picture to any app; elsewhere it goes through the clipboard. */
  const sheet = () => matchMedia("(pointer: coarse)").matches && !!navigator.canShare?.({ files: [file()] });
  const copy = async (done: string, failed: string) => {
    try {
      await navigator.clipboard.write([new ClipboardItem({ "image/png": file() })]);
      props.done({ text: done });
    } catch {
      // Pages on plain http have no image clipboard.
      props.done({ text: failed, failed: true });
    }
  };
  const share = () => navigator.share({ files: [file()], text: props.post }).catch(reason => {
    if (reason?.name !== "AbortError") props.done({ text: "The image could not be shared. Save it instead.", failed: true });
  });
  const post = async () => {
    await copy("Image copied. Paste it into your post.", "The image could not be copied. Save it and add it to your post.");
    window.open(`https://x.com/intent/post?text=${encodeURIComponent(props.post)}`, "_blank", "noopener");
  };
  const save = () => {
    const url = URL.createObjectURL(file());
    Object.assign(document.createElement("a"), { href: url, download: file().name }).click();
    setTimeout(() => URL.revokeObjectURL(url), 10_000);
  };
  return (
    <>
      <Show when={sheet()} fallback={<button type="button" class="wr-button" data-main="true" onClick={() => void post()}>Post on X</button>}>
        <button type="button" class="wr-button" data-main="true" onClick={() => void share()}>Share</button>
      </Show>
      <button type="button" class="wr-button" onClick={() => void copy("Copied", "The image could not be copied. Save it instead.")}>Copy image</button>
      <button type="button" class="wr-button" onClick={save}>Save image</button>
    </>
  );
}
