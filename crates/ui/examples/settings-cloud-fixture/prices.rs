//! `FIXTURE_PRICES=1` makes two of the fixture's models ones that nobody
//! published a price for, to be priced from the usage dashboard. `slow` never
//! answers when a price is saved, and `failed` refuses it.
use serde_json::Value;
use std::sync::Mutex;
use zuse_protocol::{
    usage::{CostStatus, Overview, TokenCounts},
    usage_prices::{CustomPrice, CustomPrices, SetPrice, TokenPrices},
};
use zuse_rpc::{RpcError, RpcReply};

const NAMES: [&str; 3] = ["gpt-5.5", "acme-coder-2", "acme-coder-2-mini"];

#[derive(Default)]
pub struct Prices(Mutex<CustomPrices>);

impl Prices {
    pub async fn set(&self, params: Value) -> Result<RpcReply, RpcError> {
        match std::env::var("FIXTURE_PRICES").as_deref() {
            Ok("slow") => std::future::pending().await,
            Ok("failed") => {
                return Err(RpcError::Failed(
                    "The price could not be saved: the disk is full".into(),
                ));
            }
            _ => {}
        }
        let SetPrice { model, price } = serde_json::from_value(params).unwrap();
        let mut prices = self.0.lock().unwrap();
        match price {
            Some(price) => prices.insert(model, price),
            None => prices.remove(&model),
        };
        RpcReply::value(&())
    }

    pub fn apply(&self, mut report: Overview) -> Overview {
        if std::env::var_os("FIXTURE_PRICES").is_none() {
            return report;
        }
        let prices = self.0.lock().unwrap().clone();
        for (model, name) in report.by_model.iter_mut().zip(NAMES) {
            (model.key, model.label) = (name.into(), name.into());
            let summary = &mut model.summary;
            summary.cost_usd = match prices.get(name) {
                Some(CustomPrice::Rates(rates)) => Some(cost(&summary.tokens, rates)),
                None if name != NAMES[0] => None,
                _ => summary.cost_usd,
            };
            summary.cost_status = match summary.cost_usd {
                Some(_) => CostStatus::Known,
                None => CostStatus::Unknown,
            };
        }
        let models = report.by_model.iter().map(|model| &model.summary);
        let total: f64 = models.clone().filter_map(|model| model.cost_usd).sum();
        let part = total / report.summary.cost_usd.unwrap();
        report.summary.cost_status = models
            .map(|model| model.cost_status)
            .reduce(|a, b| if a == b { a } else { CostStatus::Partial })
            .unwrap();
        let days = report.groups.iter_mut().chain(&mut report.by_source);
        for summary in days
            .map(|group| &mut group.summary)
            .chain([&mut report.summary])
        {
            summary.cost_usd = summary.cost_usd.map(|cost| cost * part);
        }
        report.custom_prices = Some(prices);
        report
    }
}

fn cost(tokens: &TokenCounts, rates: &TokenPrices) -> f64 {
    let input = tokens.input_tokens + tokens.cache_creation_tokens;
    let cached = rates.cached.unwrap_or(rates.input);
    (input as f64 * rates.input
        + tokens.output_tokens as f64 * rates.output
        + tokens.cache_read_tokens as f64 * cached)
        / 1_000_000.
}
