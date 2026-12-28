// Where people say what a model costs (crates/viewport/src/usage_dashboard/prices.rs).
import { TextField } from "@/ui/primitives";
import { createSignal, createUniqueId, For, onSettled, Show } from "solid-js";
import { t } from "../i18n";
import { ActionButton, ErrorStrip, Segmented, SettingsDialog } from "../widgets";
import { type CustomPrice, parsePrice, type PriceChoice, priceChoices } from "./custom-prices";
import { type Overview, setPrice, usageComputers } from "./state";

const SUGGESTIONS = 4;

/** The way to the prices, beside the cost they change. Engines that cannot keep any do not offer it. */
export function PricesLink(props: { report: Overview }) {
  const [open, setOpen] = createSignal(false);
  let link: HTMLButtonElement | undefined;
  const choices = () => priceChoices(props.report);
  return (
    <Show when={props.report.customPrices && choices().models.length}>
      <button ref={link} type="button" class="us-prices-link" onClick={() => setOpen(true)}>
        {choices().models.some(({ price }) => !price) ? t("usage-prices_set", "Set price") : t("usage-prices_edit", "Your prices")}
      </button>
      <SettingsDialog
        open={open()}
        onClose={() => setOpen(false)}
        returnFocus={() => link}
        title={t("usage-prices_title", "Model prices")}
        description={t("usage-prices_detail", "Used to estimate past and new usage. Costs your agents reported stay as they are.")}
      >
        <PriceForm models={choices().models} known={choices().known} />
      </SettingsDialog>
    </Show>
  );
}

function inWords(price: CustomPrice | null): string {
  if (!price) return t("usage-prices_none", "No price");
  if (price.kind === "sameAs") return t("usage-prices_same_as", "Same as { $model }", { model: price.model });
  return t("usage-prices_rates", "${ $input } in · ${ $output } out", { input: price.input, output: price.output });
}

type Status = { kind: "idle" | "saving" | "saved" } | { kind: "failed"; error: string };
const FIELDS = ["input", "output", "cached"] as const;

function PriceForm(props: { models: PriceChoice[]; known: string[] }) {
  const [model, setModel] = createSignal("");
  const [way, setWay] = createSignal<CustomPrice["kind"]>("rates");
  const [rates, setRates] = createSignal<Record<(typeof FIELDS)[number], string>>({ input: "", output: "", cached: "" });
  const [other, setOther] = createSignal("");
  const [status, setStatus] = createSignal<Status>({ kind: "idle" });
  const unit = createUniqueId();
  const saving = () => status().kind === "saving";
  const failed = () => { const now = status(); return now.kind === "failed" ? now.error : null; };
  const labels = () => ({
    input: t("usage-prices_input", "Input"),
    output: t("usage-prices_output", "Output"),
    cached: t("usage-prices_cached", "Cached input"),
  });

  const choose = ({ model, price }: PriceChoice) => {
    setModel(model);
    setWay(price?.kind ?? "rates");
    setRates(price?.kind === "rates" ? { input: String(price.input), output: String(price.output), cached: String(price.cached ?? "") } : { input: "", output: "", cached: "" });
    setOther(price?.kind === "sameAs" ? price.model : "");
    setStatus({ kind: "idle" });
  };
  onSettled(() => { if (props.models[0]) choose(props.models[0]); });

  /** The price as typed, once it is complete. */
  const typed = (): CustomPrice | null => {
    if (way() === "sameAs") return other().trim() ? { kind: "sameAs", model: other().trim() } : null;
    const [input, output, cached] = FIELDS.map((field) => parsePrice(rates()[field]));
    if (input == null || output == null || (cached == null && rates().cached.trim())) return null;
    return { kind: "rates", input, output, ...(cached == null ? {} : { cached }) };
  };
  const send = async (price: CustomPrice | null) => {
    if (saving()) return;
    setStatus({ kind: "saving" });
    const error = await setPrice(model(), price);
    setStatus(error ? { kind: "failed", error } : { kind: "saved" });
  };
  const suggestions = () => {
    const wanted = other().trim().toLowerCase();
    return props.known.filter((name) => name !== model() && name.toLowerCase() !== wanted && name.toLowerCase().includes(wanted)).slice(0, SUGGESTIONS);
  };

  return (
    <form
      class="us-prices"
      onSubmit={(event) => {
        event.preventDefault();
        const price = typed();
        if (price) void send(price);
      }}
    >
      <div class="us-prices-models" role="group" aria-label={t("usage-prices_title", "Model prices")}>
        <For keyed={false} each={props.models}>
          {(choice) => (
            <button type="button" aria-pressed={choice().model === model() ? "true" : "false"} onClick={() => choose(choice())}>
              <span>{choice().model}</span>
              <small>{inWords(choice().price)}</small>
            </button>
          )}
        </For>
      </div>
      <div>
        <Segmented
          label={model()}
          value={way()}
          options={[{ value: "rates", label: t("usage-prices_own", "Set a price") }, { value: "sameAs", label: t("usage-prices_same", "Same as another model") }]}
          onChange={(next) => { setWay(next); setStatus({ kind: "idle" }); }}
        />
      </div>
      <Show
        when={way() === "rates"}
        fallback={
          <>
            <TextField
              aria-label={t("usage-prices_other", "Model name")}
              placeholder={t("usage-prices_other", "Model name")}
              value={other()}
              onInput={(event) => { setOther(event.currentTarget.value); setStatus({ kind: "idle" }); }}
            />
            <div class="us-prices-known">
              <For each={suggestions()}>
                {(name) => <button type="button" class="st-chip" onClick={() => { setOther(name); setStatus({ kind: "idle" }); }}>{name}</button>}
              </For>
            </div>
          </>
        }
      >
        <div class="us-prices-rates">
          <For each={FIELDS}>
            {(field) => (
              <label>
                <span>{labels()[field]}</span>
                <TextField
                  inputmode="decimal"
                  placeholder="0.00"
                  aria-describedby={unit}
                  value={rates()[field]}
                  onInput={(event) => { const value = event.currentTarget.value; setRates((now) => ({ ...now, [field]: value })); setStatus({ kind: "idle" }); }}
                />
              </label>
            )}
          </For>
        </div>
        <div class="st-desc" id={unit}>{t("usage-prices_unit", "US dollars per million tokens. Leave cached input empty if it costs the same as input.")}</div>
      </Show>
      <Show when={failed()} fallback={
        <div class="st-desc" role="status">
          {status().kind === "saved"
            ? t("usage-prices_saved", "Saved. Your totals and history use it now.")
            : usageComputers().length > 1 ? t("usage-prices_computers", "Saved on every computer that is online.") : ""}
        </div>
      }>
        {(error) => <ErrorStrip>{error()}</ErrorStrip>}
      </Show>
      <div class="dialog-footer">
        <Show when={props.models.some((choice) => choice.model === model() && choice.price)}>
          <ActionButton tone="quiet" onClick={() => void send(null)}>{t("usage-prices_remove", "Remove price")}</ActionButton>
        </Show>
        <ActionButton type="submit" tone="solid" aria-busy={saving() ? "true" : undefined} disabled={!typed()}>{saving() ? t("usage-prices_saving", "Saving…") : t("common-save", "Save")}</ActionButton>
      </div>
    </form>
  );
}
