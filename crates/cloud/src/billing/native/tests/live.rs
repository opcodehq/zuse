//! Merchant-authorized Stripe test-mode exercise, excluded from ordinary CI.
use super::*;
use anyhow::Context;

fn field<'a>(value: &'a Value, key: &str) -> anyhow::Result<&'a str> {
    value[key].as_str().context("Missing Stripe field")
}
