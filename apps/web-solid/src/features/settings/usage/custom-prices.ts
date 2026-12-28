// What people say a model costs: the web side of crates/protocol/src/usage_prices.rs and the choices of
// crates/viewport/src/usage_dashboard/prices.rs. Pure, so it is testable without a connection.
import type { Overview, UsageGroup } from "./state";

/** US dollars per million tokens. Cached input costs as much as other input when left out. */
export interface TokenPrices {
  input: number;
  output: number;
  cached?: number;
}
export type CustomPrice = ({ kind: "rates" } & TokenPrices) | { kind: "sameAs"; model: string };
export type CustomPrices = Record<string, CustomPrice>;

export interface PriceChoice {
  model: string;
  price: CustomPrice | null;
}

const total = (g: UsageGroup) => g.inputTokens + g.outputTokens + g.cacheReadTokens + g.cacheCreationTokens + g.reasoningTokens;

/** The models without a price, the most used first, then those the user priced; and those with a price to borrow. */
export function priceChoices(report: Overview): { models: PriceChoice[]; known: string[] } {
  const custom = report.customPrices ?? {};
  const used = [...report.byModel].sort((a, b) => total(b) - total(a));
  return {
    models: [
      ...used.filter((model) => model.costStatus !== "known" && !custom[model.key]).map((model) => ({ model: model.key, price: null })),
      ...Object.keys(custom).sort().map((model) => ({ model, price: custom[model]! })),
    ],
    known: used.filter((model) => model.costStatus === "known").map((model) => model.key),
  };
}

/** Reads a price as people type it, with a decimal point or comma and perhaps a dollar sign. */
export function parsePrice(text: string): number | null {
  const plain = text.trim().replace(/^\$\s*/, "").replaceAll(",", ".");
  return /^(\d+\.?\d*|\.\d+)$/.test(plain) ? Number(plain) : null;
}
