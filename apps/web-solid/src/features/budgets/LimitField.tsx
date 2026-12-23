// A dollar limit that saves when it is left or on Enter, beside an Intern or one of its automations.
import { Tooltip } from "@/ui/primitives";
import { createEffect, createMemo, createSignal, Show } from "solid-js";
import { asText, parseAmount } from "./model";

export function LimitField(props: { label: string; name: string; hint?: string; value: number | null | undefined; busy?: boolean; onSave: (micros: number | null) => void }) {
  const [typed, setTyped] = createSignal("");
  const [wrong, setWrong] = createSignal(false);
  const reset = () => { setTyped(asText(props.value)); setWrong(false); };
  // Reading the same limit again keeps what is being typed.
  const value = createMemo(() => props.value ?? null);
  createEffect(value, () => reset());
  const save = () => {
    const micros = parseAmount(typed());
    // Nothing could run on a limit of zero.
    if (micros === undefined || micros === 0) return void setWrong(true);
    setWrong(false);
    if (micros !== (props.value ?? null)) props.onSave(micros);
  };
  return (
    <label class="zp-limit" data-wrong={wrong() ? "true" : undefined}>
      <Show when={props.hint} fallback={<span>{props.label}</span>}>{hint => <Tooltip content={hint()}>{props.label}</Tooltip>}</Show>
      <span class="zp-limit-field">
        <span>$</span>
        <input
          inputmode="decimal" placeholder="No limit" aria-label={props.name} aria-invalid={wrong() ? "true" : undefined}
          value={typed()} disabled={props.busy}
          onInput={event => { setTyped(event.currentTarget.value); setWrong(false); }}
          onBlur={save}
          onKeyDown={event => { if (event.key === "Enter") event.currentTarget.blur(); else if (event.key === "Escape") { event.stopPropagation(); reset(); } }}
        />
      </span>
      <Show when={wrong()}><small role="alert">Enter an amount above $0.</small></Show>
    </label>
  );
}
