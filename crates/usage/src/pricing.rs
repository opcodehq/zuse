//! Published token rates. Estimates belong to report projections, never the raw ledger.
mod cache;
mod custom;
pub use cache::Pricing;

use crate::{CustomPrices, Data, TokenCounts};
use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use serde_json::Value;
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    fmt,
    sync::{Arc, OnceLock},
};

const PREFIXES: &[&str] = &[
    "anthropic/",
    "claude-3-5-",
    "claude-3-",
    "claude-",
    "openai/",
    "azure/",
    "openrouter/openai/",
    "xai/",
    "gemini/",
    "vertex_ai/",
    "mistral/",
    "deepseek/",
    "moonshot/",
    "zai/",
    "openrouter/",
];
/// Rates for the Zuse agent's built-in API connections, published by the
/// vendors. The public catalogue's own entries win when it lists a model.
const PROVIDER_PRICES: &[u8] = include_bytes!("../data/provider-prices.json");
const FIELDS: [&str; 4] = [
    "input_cost_per_token",
    "output_cost_per_token",
    "cache_creation_input_token_cost",
    "cache_read_input_token_cost",
];
const TIERS: [(u64, &str); 2] = [
    (200_000, "above_200k_tokens"),
    (272_000, "above_272k_tokens"),
];
const EFFORT_SUFFIXES: &[&str] = &[
    "-extra-low",
    "-low",
    "-medium",
    "-high",
    "-xhigh",
    "-max",
    "-tiered",
    "-control",
    "-thinking",
    "-agent",
    "-orchestrator",
    "-trial",
];

#[derive(Debug, Clone)]
struct Rates {
    base: [Option<f64>; 4],
    /// Long-context tier: `(prompt_token_threshold, [input, output, cache_creation, cache_read])`.
    long_context: Option<(u64, [Option<f64>; 4])>,
    priority: Option<[Option<f64>; 4]>,
    long_context_priority: Option<[Option<f64>; 4]>,
    fast: Option<f64>,
}
fn rate(value: &Value) -> Option<f64> {
    value.as_f64().filter(|v| v.is_finite() && *v >= 0.)
}
fn any_rate(rates: &[Option<f64>; 4]) -> bool {
    rates.iter().any(Option::is_some)
}
impl Rates {
    fn parse(raw: Value) -> Option<Self> {
        let base = FIELDS.map(|field| rate(&raw[field]));
        let mut long_context = None;
        let mut long_context_priority = None;
        for (threshold, suffix) in TIERS {
            let tier = FIELDS.map(|field| rate(&raw[format!("{field}_{suffix}")]));
            if any_rate(&tier) {
                long_context = Some((threshold, tier));
                let tier_priority =
                    FIELDS.map(|field| rate(&raw[format!("{field}_{suffix}_priority")]));
                if any_rate(&tier_priority) {
                    long_context_priority = Some(tier_priority);
                }
                break;
            }
        }
        let priority = {
            let rates = FIELDS.map(|field| rate(&raw[format!("{field}_priority")]));
            any_rate(&rates).then_some(rates)
        };
        // Capacity metadata alone is not evidence that a model is free.
        if !any_rate(&base) && long_context.is_none() {
            return None;
        }
        Some(Self {
            base,
            long_context,
            priority,
            long_context_priority,
            fast: rate(&raw["provider_specific_entry"]["fast"]),
        })
    }
    fn cost(&self, tokens: &TokenCounts, fast: bool) -> Option<f64> {
        let counts = [
            tokens.input_tokens,
            tokens.output_tokens,
            tokens.cache_creation_tokens,
            tokens.cache_read_tokens,
        ];
        // Vendors trigger long-context pricing on total prompt input context
        // (uncached input + cache write + cache read) and bill the whole
        // request at the long-context tier rates.
        let prompt_tokens = tokens
            .input_tokens
            .saturating_add(tokens.cache_creation_tokens)
            .saturating_add(tokens.cache_read_tokens);
        let in_long_context = self
            .long_context
            .is_some_and(|(threshold, _)| prompt_tokens > threshold);
        let tier_rates = in_long_context.then(|| self.long_context.unwrap().1);
        let use_priority = fast && self.fast.is_none() && self.priority.is_some();
        let priority_rates = if use_priority {
            if in_long_context {
                self.long_context_priority.or(self.priority)
            } else {
                self.priority
            }
        } else {
            None
        };
        let cost: f64 = counts
            .into_iter()
            .enumerate()
            .map(|(i, count)| {
                let unit = priority_rates
                    .and_then(|rates| rates[i])
                    .or_else(|| tier_rates.and_then(|rates| rates[i]))
                    .or(self.base[i])
                    .unwrap_or(0.);
                count as f64 * unit
            })
            .sum();
        let multiplier = if fast && !use_priority {
            self.fast.unwrap_or(1.)
        } else {
            1.
        };
        let cost = cost * multiplier;
        (cost.is_finite() && cost >= 0.).then_some(cost)
    }
}

/// Preserve source order: equally close fuzzy matches use the first catalogue entry.
#[derive(Debug)]
pub struct Catalogue {
    entries: Vec<(String, Rates)>,
    index: HashMap<String, usize>,
}
impl<'de> Deserialize<'de> for Catalogue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Ordered;
        impl<'de> Visitor<'de> for Ordered {
            type Value = Catalogue;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a nonempty model pricing catalogue")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Catalogue, M::Error> {
                let mut table = Catalogue {
                    entries: Vec::new(),
                    index: HashMap::new(),
                };
                while let Some((name, raw)) = map.next_entry::<String, Value>()? {
                    if let Some(rates) = Rates::parse(raw) {
                        if let Some(i) = table.index.get(&name).copied() {
                            table.entries[i].1 = rates;
                        } else {
                            table.index.insert(name.clone(), table.entries.len());
                            table.entries.push((name, rates));
                        }
                    }
                }
                if table.entries.is_empty() {
                    return Err(serde::de::Error::custom(
                        "catalogue contains no token rates",
                    ));
                }
                Ok(table)
            }
        }
        deserializer.deserialize_map(Ordered)
    }
}
impl Catalogue {
    pub fn parse(json: &[u8]) -> Result<Self, serde_json::Error> {
        let mut table: Self = serde_json::from_slice(json)?;
        let provider: BTreeMap<String, Value> =
            serde_json::from_slice(PROVIDER_PRICES).expect("provider pricing must be valid");
        for (name, raw) in provider {
            if !table.index.contains_key(&name)
                && let Some(rates) = Rates::parse(raw)
            {
                table.index.insert(name.clone(), table.entries.len());
                table.entries.push((name, rates));
            }
        }
        Ok(table)
    }
    pub fn bundled() -> Arc<Self> {
        static BUNDLED: OnceLock<Arc<Catalogue>> = OnceLock::new();
        BUNDLED
            .get_or_init(|| {
                Arc::new(
                    Self::parse(include_bytes!("../data/model-prices.json"))
                        .expect("bundled model pricing must be valid"),
                )
            })
            .clone()
    }
    fn exact_or_prefixed(&self, name: &str) -> Option<usize> {
        if let Some(i) = self.index.get(name) {
            return Some(*i);
        }
        for prefix in PREFIXES {
            if let Some(i) = self.index.get(&format!("{prefix}{name}")) {
                return Some(*i);
            }
        }
        None
    }
    fn fuzzy_match(&self, needle: &str) -> Option<usize> {
        let lower = needle.to_lowercase();
        let length = lower.encode_utf16().count();
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(i, (key, _))| {
                let key = key.to_lowercase();
                (key.contains(&lower) || lower.contains(&key))
                    .then(|| (i, key.encode_utf16().count().abs_diff(length)))
            })
            .min_by_key(|(_, difference)| *difference)
            .map(|(i, _)| i)
    }
    fn find(&self, model: &str) -> Option<usize> {
        let name = model.trim();
        if name.is_empty() || name == "unknown" {
            return None;
        }
        // Zuse agent ids carry their route: `api/<connection>/<model>`.
        let name = ["api/", "local/"]
            .iter()
            .find_map(|route| name.strip_prefix(route))
            .and_then(|rest| rest.split_once('/'))
            .map_or(name, |(_, model)| model);
        let canonical = canonical_rate_model(name);
        if let Some(i) = self.exact_or_prefixed(canonical.as_ref()) {
            return Some(i);
        }
        let stripped = strip_effort_suffix(canonical.as_ref());
        let canonical_stripped =
            (stripped != canonical.as_ref()).then(|| canonical_rate_model(stripped));
        if let Some(ref stripped_name) = canonical_stripped
            && let Some(i) = self.exact_or_prefixed(stripped_name.as_ref())
        {
            return Some(i);
        }
        if let Some(i) = self.fuzzy_match(canonical.as_ref()) {
            return Some(i);
        }
        canonical_stripped
            .as_deref()
            .and_then(|stripped_name| self.fuzzy_match(stripped_name))
    }
}

fn strip_effort_suffix(model: &str) -> &str {
    for suffix in EFFORT_SUFFIXES {
        if let Some(base) = model.strip_suffix(suffix)
            && !base.is_empty()
        {
            return base;
        }
    }
    model
}

fn canonical_rate_model(model: &str) -> std::borrow::Cow<'_, str> {
    let mapped = match model {
        "grok-build" => "grok-code-fast-1",
        "gemini-pro-orchestrator-neon" => "gemini-4-neon",
        "gemini-pro-orchestrator-argon" | "gemini-pro-orchestrator-g1-pro" => "gemini-4-argon",
        "gemini-pro-orchestrator" => "gemini-4-carbon",
        "gemini-3.7-flash-safety-le" => "gemini-3.7-flash",
        "gemini-3-flash" => "gemini-3-flash-preview",
        "gemini-3-flash-agent"
        | "gemini-3-flash-agent-a"
        | "gemini-3-flash-agent-b"
        | "gemini-3-flash-a"
        | "gemini-3-flash-b" => "gemini-3.5-flash",
        _ => return std::borrow::Cow::Borrowed(model),
    };
    std::borrow::Cow::Borrowed(mapped)
}

impl Rates {
    fn has_distinct_fast_rate(&self) -> bool {
        self.priority.is_some()
            || self.long_context_priority.is_some()
            || self.fast.is_some_and(|m| (m - 1.).abs() > f64::EPSILON)
    }
}

impl Catalogue {
    pub fn estimate(&self, model: &str, tokens: &TokenCounts, fast: bool) -> Option<f64> {
        self.entries.get(self.find(model)?)?.1.cost(tokens, fast)
    }
    /// Estimates what the logs left out, at the user's own prices first.
    pub fn apply(&self, data: &mut Data, custom: CustomPrices) {
        let mut matches = HashMap::new();
        for record in &mut data.records {
            if record.cost_usd.is_some() {
                continue;
            }
            let rates = matches
                .entry(record.model.as_str())
                .or_insert_with(|| self.rates(&record.model, &custom));
            record.cost_usd = rates.as_ref().and_then(|rates| {
                // Without knowing the tier, a model with a price for each
                // cannot be estimated, unless the user said what it costs.
                if record.service_tier_known == Some(false)
                    && rates.has_distinct_fast_rate()
                    && !custom.contains_key(&record.model)
                {
                    return None;
                }
                rates.cost(&record.tokens, record.fast)
            });
        }
        drop(matches);
        data.custom_prices = custom;
    }
    fn published(&self, model: &str) -> Option<Cow<'_, Rates>> {
        Some(Cow::Borrowed(&self.entries[self.find(model)?].1))
    }
}
