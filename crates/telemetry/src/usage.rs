//! Tokens and cost, from the same records as the Usage page.
use crate::export::Export;
use opentelemetry::KeyValue;
use std::collections::HashMap;
use zuse_protocol::{HarnessId, usage::TokenCounts};

/// One record of the usage history. An agent can still add to it.
pub struct Usage<'a> {
    pub id: &'a str,
    pub harness: HarnessId,
    pub model: &'a str,
    pub tokens: &'a TokenCounts,
    pub cost_usd: Option<f64>,
}

/// What was sent of each record, so that a second look sends the rest.
#[derive(Default)]
pub(crate) struct Sent(HashMap<String, (TokenCounts, f64)>);

impl Sent {
    /// Sends what `records` gained, and forgets the ones no longer among them.
    pub fn send<'a>(&mut self, export: &Export, records: impl Iterator<Item = Usage<'a>>) {
        let mut before = std::mem::take(&mut self.0);
        for record in records {
            let (tokens, cost) = before.remove(record.id).unwrap_or_default();
            add(export, &record, &tokens, cost);
            self.0.insert(
                record.id.to_owned(),
                (record.tokens.clone(), record.cost_usd.unwrap_or(cost)),
            );
        }
    }
}

fn add(export: &Export, record: &Usage, before: &TokenCounts, cost_before: f64) {
    let Some(instruments) = &export.instruments else {
        return;
    };
    let labels = [
        KeyValue::new("gen_ai.operation.name", "chat"),
        KeyValue::new("gen_ai.provider.name", provider(record.harness)),
        KeyValue::new("gen_ai.agent.name", String::from(record.harness)),
        KeyValue::new("gen_ai.request.model", record.model.to_owned()),
    ];
    // Agents don't say which tokens are text and which are pictures.
    let by_kind = [
        labels.as_slice(),
        &[KeyValue::new("gen_ai.token.modality", "unknown")],
    ]
    .concat();
    let input = |tokens: &TokenCounts| {
        tokens
            .input_tokens
            .saturating_add(tokens.cache_read_tokens)
            .saturating_add(tokens.cache_creation_tokens)
    };
    let now = record.tokens;
    for (counter, now, before, labels) in [
        (
            &instruments.input_tokens,
            input(now),
            input(before),
            by_kind.as_slice(),
        ),
        (
            &instruments.output_tokens,
            now.output_tokens,
            before.output_tokens,
            &by_kind,
        ),
        (
            &instruments.cache_read_tokens,
            now.cache_read_tokens,
            before.cache_read_tokens,
            &by_kind,
        ),
        (
            &instruments.cache_write_tokens,
            now.cache_creation_tokens,
            before.cache_creation_tokens,
            &by_kind,
        ),
        (
            &instruments.reasoning_tokens,
            now.reasoning_tokens,
            before.reasoning_tokens,
            &labels,
        ),
    ] {
        if now > before {
            counter.add(now - before, labels);
        }
    }
    if let Some(cost) = record.cost_usd.map(|cost| cost - cost_before)
        && cost > 0.
    {
        instruments.cost.add(cost, &labels);
    }
}

/// OpenTelemetry's name for who runs the model. An agent that can use several
/// providers goes by its own name.
fn provider(harness: HarnessId) -> String {
    match harness {
        HarnessId::ClaudeCode => "anthropic".into(),
        HarnessId::Codex => "openai".into(),
        HarnessId::Grok => "x_ai".into(),
        HarnessId::Gemini | HarnessId::Antigravity => "gcp.gemini".into(),
        other => other.into(),
    }
}
