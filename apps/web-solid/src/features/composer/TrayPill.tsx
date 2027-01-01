// One row of the notice tray that sits behind a composer's top edge.
import { Icon } from "@/ui/Icon";
import { type JSX } from "@solidjs/web";
import { createSignal, Show } from "solid-js";

export type Tone = "default" | "warning" | "danger" | "accent";

export function TrayPill(props: {
  tone?: Tone;
  icon?: string;
  iconElement?: JSX.Element;
  title: string;
  subtitle?: string;
  details?: string;
  /** Keep to one line; clicking it shows the whole subtitle in place. */
  oneLine?: boolean;
  role?: "status" | "alert";
  children?: JSX.Element;
}) {
  const [expanded, setExpanded] = createSignal(false);
  // The icon sits in the body so the subtitle can wrap back under it, to the left edge.
  const icon = () => (
    <span class="cmp-pill-icon">
      <Show when={props.iconElement} fallback={<Icon name={props.icon ?? "info-circle"} size={14} />}>{props.iconElement}</Show>
    </span>
  );
  return (
    <div role={props.role ?? "status"}>
      <div class="cmp-pill" data-tone={props.tone ?? "default"} data-line={props.oneLine ? (expanded() ? "open" : "closed") : undefined}>
        <Show
          when={props.details || props.oneLine}
          fallback={
            <span class="cmp-pill-body">
              {icon()}
              <span class="cmp-pill-title">{props.title}</span>
              <Show when={props.subtitle && props.subtitle !== props.title}><span class="cmp-pill-sub">{props.subtitle}</span></Show>
            </span>
          }
        >
          <button
            type="button"
            class="cmp-pill-body"
            aria-expanded={(expanded()) ? "true" : "false"}
            aria-label={`${expanded() ? "Collapse" : "Expand"} ${props.title}`}
            onClick={() => setExpanded((v) => !v)}
          >
            {icon()}
            <span class="cmp-pill-title">{props.title}</span>
            <Show when={props.subtitle && props.subtitle !== props.title}><span class="cmp-pill-sub">{props.subtitle}</span></Show>
          </button>
        </Show>
        <Show when={props.children}>
          <span class="cmp-pill-actions">{props.children}</span>
        </Show>
      </div>
      <Show when={expanded() && props.details}>
        <div class="cmp-pill-details">{props.details}</div>
      </Show>
    </div>
  );
}
