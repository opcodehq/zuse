// Wrapped's card in the sidebar from late December to mid January, and the story over the page while it is open.
import { hostedBrowser } from "@/core/auth";
import { Avatar } from "@/features/interns/Avatar";
import { Icon } from "@/ui/Icon";
import { lazy, Show } from "solid-js";
import { edition } from "./model";
import { hidden, hideCard, openWrapped, told } from "./state";
import "./entry.css";

const Story = lazy(() => import("./Wrapped").then(m => ({ default: m.Wrapped })));

export function WrappedCard() {
  const { year, announced } = edition(new Date());
  // The hosted app has only cloud chats, which Wrapped does not count.
  return (
    <Show when={announced && !hostedBrowser() && hidden() !== year}>
      <div class="wr-entry">
        <button type="button" class="wr-entry-open" aria-label={`Open Wrapped ${year}`} onClick={openWrapped}>
          <strong>Wrapped {year}</strong>
          <span>See your year with agents</span>
          <span class="wr-entry-cast" aria-hidden="true">
            <Avatar avatar={{ mascot: "ace", color: "violet" }} size={46} />
            <Avatar avatar={{ mascot: "hex", color: "violet" }} size={46} />
          </span>
        </button>
        <button type="button" class="wr-entry-hide" aria-label="Hide until next year" title="Hide until next year" onClick={hideCard}><Icon name="close" size={9} /></button>
      </div>
    </Show>
  );
}

export function WrappedStory() {
  return <Show when={told()} keyed>{year => <Story year={year} />}</Show>;
}
