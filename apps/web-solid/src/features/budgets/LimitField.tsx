// One dollar limit in one line, "Spend limit $ 2 a run", with Save once it changed (crates/ui/src/shell/automations/intern.rs).
import { Button, Tooltip } from "@/ui/primitives";
import { createEffect, createMemo, createSignal, Show } from "solid-js";
import { asText, parseAmount } from "./model";

export function LimitField(props: { label: string; unit: string; hint?: string; value: number | null | undefined; busy?: boolean; onSave: (micros: number | null) => void }) {
  const [typed, setTyped] = createSignal("");
  const saved = createMemo(() => props.value ?? null);
  // Reading the same limit again keeps what is being typed.
  createEffect(saved, value => { setTyped(asText(value)); });
  const micros = () => parseAmount(typed());
  // Nothing could run on a limit of zero.
  const wrong = () => micros() === undefined || micros() === 0;
  const changed = () => !wrong() && micros() !== saved();
  const save = () => { if (changed()) props.onSave(micros()!); };
  return (
    <div class="zp-limit" data-wrong={wrong() ? "true" : undefined}>
      <Show when={props.hint} fallback={<span>{props.label}</span>}>{hint => <Tooltip content={hint()}><span>{props.label}</span></Tooltip>}</Show>
      <label class="zp-limit-field">
        <span>$</span>
        <input
          inputmode="decimal" placeholder="No limit" aria-label={`${props.label} ${props.unit}`} aria-invalid={wrong() ? "true" : undefined}
          value={typed()} disabled={props.busy}
          onInput={event => setTyped(event.currentTarget.value)}
          onKeyDown={event => { if (event.key === "Enter") save(); else if (event.key === "Escape") { event.stopPropagation(); setTyped(asText(saved())); } }}
        />
      </label>
      <span>{props.unit}</span>
      <Show when={changed()}><Button size="sm" disabled={props.busy} onClick={save}>Save</Button></Show>
      <Show when={wrong()}><small role="alert">Enter an amount above $0.</small></Show>
    </div>
  );
}
