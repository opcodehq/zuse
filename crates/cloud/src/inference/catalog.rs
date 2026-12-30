//! Operator-owned model capabilities and customer prices. No secrets.
use super::*;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Model {
    pub id: String,
    /// The provider's own name for it (`anthropic/claude-opus-5.6`), sent
    /// upstream in place of `id`, which chats and settings keep. Not listed.
    #[serde(default, skip_serializing)]
    pub upstream: Option<String>,
    pub label: String,
    pub context_window_tokens: u64,
    pub max_output_tokens: u32,
    pub input_micros_per_million: u64,
    pub output_micros_per_million: u64,
    pub price_version: String,
    #[serde(default)]
    pub reasoning: Vec<String>,
    /// Runs only on a plan that covers it (the Boundless add-on), never on
    /// credits. Accounts whose plan does not
    /// cover it never see it, and it never falls back to credits.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plan_only: bool,
    /// The upstream model views images. Only these models accept inline
    /// images (data URLs); every other model's requests carry a text note in
    /// place of each image, written by the computer. Off unless the operator
    /// marks the model.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub images: bool,
    /// From `ZUSE_INFERENCE_CACHE_PRICES`. Without it, kept text costs as much
    /// as new text.
    #[serde(skip)]
    pub cache: Option<CachePrice>,
}
/// What the provider asks for text it keeps between requests. Every request of
/// a chat repeats the whole chat, so nearly all of it is read from there.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CachePrice {
    pub read_micros_per_million: u64,
    /// For text it had not kept yet, and keeps from now on.
    pub write_micros_per_million: u64,
}
/// The tokens of one request, as its provider counts them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Tokens {
    /// All of them, with those `cached` and `written`.
    pub input: u64,
    pub cached: u64,
    pub written: u64,
    pub output: u64,
}
impl Tokens {
    /// A `/responses` usage, or `None` when it names no believable numbers.
    pub fn read(usage: &Value) -> Option<Self> {
        let count = |value: &Value| value.as_u64().filter(|n| *n <= 10_000_000);
        let input = count(&usage["input_tokens"])?;
        let details = &usage["input_tokens_details"];
        let cached = count(&details["cached_tokens"]).unwrap_or(0).min(input);
        let written = count(&details["cache_write_tokens"]).unwrap_or(0);
        Some(Self {
            input,
            cached,
            written: written.min(input - cached),
            output: count(&usage["output_tokens"])?,
        })
    }
}
impl Model {
    pub(super) fn upstream(&self) -> &str {
        self.upstream.as_deref().unwrap_or(&self.id)
    }
    /// The picker's row. `unlimited`: the account's plan covers it.
    pub(super) fn launch_model(&self, unlimited: bool) -> zuse_protocol::Model {
        zuse_protocol::Model {
            id: format!("managed/{}", self.id),
            label: self.label.clone(),
            description: Some(format!(
                "${:.4} in · ${:.4} out / 1M",
                self.input_micros_per_million as f64 / 1_000_000.,
                self.output_micros_per_million as f64 / 1_000_000.,
            )),
            reasoning_levels: self
                .reasoning
                .iter()
                .filter_map(|effort| serde_json::from_value(json!(effort)).ok())
                .collect(),
            options: vec![],
            unlimited,
        }
    }

    pub(super) fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            [self.id.as_str(), self.upstream()].iter().all(|id| {
                !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_whitespace)
            }),
            "Invalid inference model id"
        );
        anyhow::ensure!(
            !self.label.is_empty() && !self.price_version.is_empty(),
            "Missing inference model label or price version"
        );
        anyhow::ensure!(
            self.context_window_tokens > 0
                && self.context_window_tokens <= 10_000_000
                && self.max_output_tokens > 0
                && u64::from(self.max_output_tokens) <= self.context_window_tokens,
            "Invalid inference token limits"
        );
        anyhow::ensure!(
            self.input_micros_per_million <= 1_000_000_000
                && self.output_micros_per_million <= 1_000_000_000,
            "Invalid inference price"
        );
        anyhow::ensure!(
            self.cache.is_none_or(|cache| {
                cache.read_micros_per_million <= self.input_micros_per_million
                    && cache.write_micros_per_million <= 1_000_000_000
            }),
            "Invalid inference cache price"
        );
        anyhow::ensure!(
            self.reasoning
                .iter()
                .all(|r| serde_json::from_value::<zuse_protocol::ReasoningLevel>(json!(r)).is_ok()),
            "Unsupported inference reasoning level"
        );
        anyhow::ensure!(
            self.reasoning.len() <= 16
                && self.reasoning.iter().all(|s| !s.is_empty()
                    && s.len() <= 32
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')),
            "Invalid inference reasoning efforts"
        );
        Ok(())
    }
    /// The most a request of these tokens can cost, whatever of it is kept.
    fn most(&self, input: u64, output: u64) -> Result<i64, ApiError> {
        let written = self
            .cache
            .is_some_and(|cache| cache.write_micros_per_million > self.input_micros_per_million);
        self.cost(Tokens {
            input,
            written: if written { input } else { 0 },
            output,
            ..Tokens::default()
        })
    }
    pub(super) fn cost(&self, tokens: Tokens) -> Result<i64, ApiError> {
        let new = self.input_micros_per_million;
        let (read, write) = self.cache.map_or((new, new), |cache| {
            (
                cache.read_micros_per_million,
                cache.write_micros_per_million,
            )
        });
        let other = tokens.input - tokens.cached - tokens.written;
        let total = [
            (other, new),
            (tokens.cached, read),
            (tokens.written, write),
            (tokens.output, self.output_micros_per_million),
        ]
        .into_iter()
        .map(|(count, price)| u128::from(count) * u128::from(price))
        .sum::<u128>();
        i64::try_from(total.div_ceil(1_000_000))
            .map_err(|_| ApiError::bad_request("inference_cost_overflow"))
    }
}

/// Removes every `maximum` above `i64::MAX`. It limits nothing, and some
/// models refuse the whole request for it (INF-17): the file tools declare
/// `u64::MAX` for their offsets.
fn drop_unbounded_maximums(schema: &mut Value) {
    match schema {
        Value::Object(fields) => {
            if fields
                .get("maximum")
                .is_some_and(|max| max.is_u64() && !max.is_i64())
            {
                fields.remove("maximum");
            }
            fields.values_mut().for_each(drop_unbounded_maximums);
        }
        Value::Array(items) => items.iter_mut().for_each(drop_unbounded_maximums),
        _ => {}
    }
}
/// The most tokens held for one picture. The providers charge a picture by its
/// size on screen, a few thousand tokens at most, never by its file size.
const PICTURE_TOKENS: u64 = 6_000;
/// The inline pictures in `value`, and how many bytes their data takes.
pub(super) fn pictures(value: &Value) -> (u64, u64) {
    let sum = |values: &mut dyn Iterator<Item = &Value>| {
        values
            .map(pictures)
            .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
    };
    match value {
        Value::Object(o) if o.get("type").is_some_and(|kind| kind == "input_image") => {
            let url = o.get("image_url").and_then(Value::as_str);
            (1, url.map_or(0, str::len) as u64)
        }
        Value::Object(o) => sum(&mut o.values()),
        Value::Array(a) => sum(&mut a.iter()),
        _ => (0, 0),
    }
}
/// Text of this many bytes is about one token, counted low: the providers
/// report more tokens than this for the same text.
const BYTES_PER_TOKEN: u64 = 4;
/// What a picture takes, counted low.
const LIKELY_PICTURE_TOKENS: u64 = 1_000;
pub(super) fn likely_tokens(bytes: u64) -> u64 {
    bytes.div_ceil(BYTES_PER_TOKEN)
}
/// The input tokens of a request of `bytes`, whose [`pictures`] are given.
/// Unlike the bound that `prepare` holds credits for, this is what the request
/// likely takes: a stopped reply is charged by it, as the provider reports
/// usage only at a reply's end.
pub(super) fn likely_input(bytes: u64, (count, picture_bytes): (u64, u64)) -> u64 {
    likely_tokens(bytes.saturating_sub(picture_bytes)) + count * LIKELY_PICTURE_TOKENS
}
pub(super) fn prepare(mut body: Value, models: &[Model]) -> Result<(Value, Model, i64), ApiError> {
    let object = body
        .as_object()
        .ok_or_else(|| ApiError::bad_request("invalid_inference_request"))?;
    // Block server-side execution, stored response references and unpriced media.
    const FIELDS: &[&str] = &[
        "model",
        "input",
        "instructions",
        "tools",
        "tool_choice",
        "parallel_tool_calls",
        "reasoning",
        "include",
        "max_output_tokens",
        "stream",
        "store",
        "prompt_cache_key",
        "text",
    ];
    if object.keys().any(|k| !FIELDS.contains(&k.as_str()))
        || body["stream"] != true
        || body["store"].as_bool().is_some_and(|b| b)
    {
        return Err(ApiError::bad_request("unsupported_inference_request"));
    }
    let model = models
        .iter()
        .find(|m| body["model"] == m.id)
        .cloned()
        .ok_or_else(|| ApiError::bad_request("inference_model_unavailable"))?;
    if let Some(effort) = body.pointer("/reasoning/effort")
        && !effort
            .as_str()
            .is_some_and(|e| model.reasoning.iter().any(|s| s == e))
    {
        return Err(ApiError::bad_request("unsupported_inference_reasoning"));
    }
    // An inline image is allowed only for a model marked as viewing images,
    // and only as a data URL: the upstream never fetches a URL for us.
    fn media(value: &Value, images: bool) -> bool {
        match value {
            Value::Object(o) => {
                o.get("type")
                    .and_then(Value::as_str)
                    .is_some_and(|s| match s {
                        "input_image" => {
                            !images
                                || !o
                                    .get("image_url")
                                    .and_then(Value::as_str)
                                    .is_some_and(|url| url.starts_with("data:image/"))
                        }
                        "input_audio" | "input_file" | "item_reference" => true,
                        _ => false,
                    })
                    || o.values().any(|v| media(v, images))
            }
            Value::Array(a) => a.iter().any(|v| media(v, images)),
            _ => false,
        }
    }
    if media(&body["input"], model.images)
        || !(body["input"].is_array() || body["input"].is_string())
    {
        return Err(ApiError::bad_request("unsupported_inference_input"));
    }
    if let Some(tools) = body.get_mut("tools") {
        drop_unbounded_maximums(tools);
        let tools = tools
            .as_array()
            .ok_or_else(|| ApiError::bad_request("invalid_inference_tools"))?;
        if tools.len() > 1024 || tools.iter().any(|t| t["type"] != "function") {
            return Err(ApiError::bad_request("unsupported_inference_tools"));
        }
    }
    let output = match body.get("max_output_tokens") {
        None => u64::from(model.max_output_tokens),
        Some(n) => n
            .as_u64()
            .filter(|n| *n > 0 && *n <= u64::from(model.max_output_tokens))
            .ok_or_else(|| ApiError::bad_request("invalid_inference_output_limit"))?,
    };
    body["max_output_tokens"] = json!(output);
    body["store"] = json!(false);
    // A conservative text token bound includes all tool schemas and instructions.
    let input_bound = serde_json::to_vec(&body)
        .map_err(|_| ApiError::bad_request("invalid_inference_request"))?
        .len() as u64;
    let (count, bytes) = pictures(&body["input"]);
    let input_bound = input_bound.saturating_sub(bytes) + count * PICTURE_TOKENS;
    // The upstream enforces its configured context window; a byte bound should
    // not reduce the model's advertised usable context to a quarter of that.
    let input_bound = input_bound.min(model.context_window_tokens.saturating_sub(output));
    let reserve = model.most(input_bound, output)?.max(1);
    Ok((body, model, reserve))
}
