//! What a model costs when the user says so. Each computer's engine keeps the
//! prices it was given and estimates its own usage with them.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const SET_PRICE: &str = "UsageSetPrice";

/// By model, named as the usage reports name it.
pub type CustomPrices = BTreeMap<String, CustomPrice>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum CustomPrice {
    Rates(TokenPrices),
    /// Whatever another model costs, also when that changes.
    SameAs {
        model: String,
    },
}

/// US dollars per million tokens. Zero is free.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenPrices {
    pub input: f64,
    pub output: f64,
    /// Input read from the cache. Costs as much as other input when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetPrice {
    pub model: String,
    /// `None` goes back to the published price, if there is one.
    pub price: Option<CustomPrice>,
}

impl TokenPrices {
    pub fn valid(&self) -> bool {
        [Some(self.input), Some(self.output), self.cached]
            .into_iter()
            .flatten()
            .all(|price| price.is_finite() && price >= 0.)
    }
}

/// Reads a price as people type it, with a decimal point or comma and
/// perhaps a dollar sign.
pub fn parse_price(text: &str) -> Option<f64> {
    let text = text.trim();
    let text = text.strip_prefix('$').unwrap_or(text).trim_start();
    let plain = text.chars().all(|c| c.is_ascii_digit() || ".,".contains(c));
    let price: f64 = plain.then(|| text.replace(',', ".").parse().ok())??;
    price.is_finite().then_some(price)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prices_are_read_the_way_people_type_them() {
        for (text, price) in [
            ("3", 3.),
            (" $0.25 ", 0.25),
            ("1,5", 1.5),
            ("0", 0.),
            (".5", 0.5),
        ] {
            assert_eq!(parse_price(text), Some(price), "{text}");
        }
        for text in ["", "-1", "free", "1e3", "NaN", "inf", "1,000.50", "$"] {
            assert_eq!(parse_price(text), None, "{text}");
        }
    }

    #[test]
    fn the_wire_shape_stays_the_same() {
        let price = |json: &str| serde_json::from_str::<CustomPrice>(json).unwrap();
        assert_eq!(
            price(r#"{"kind":"rates","input":3,"output":15}"#),
            CustomPrice::Rates(TokenPrices {
                input: 3.,
                output: 15.,
                cached: None
            })
        );
        assert_eq!(
            price(r#"{"kind":"sameAs","model":"gpt-6.3"}"#),
            CustomPrice::SameAs {
                model: "gpt-6.3".into()
            }
        );
    }
}
