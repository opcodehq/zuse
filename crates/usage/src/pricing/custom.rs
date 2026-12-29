//! Prices the user set, kept in the profile next to the published ones.
use super::{Catalogue, Rates};
use crate::{CustomPrice, CustomPrices, SetPrice, TokenPrices};
use std::{
    borrow::Cow,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::sync::Mutex;

const FILE: &str = "custom-prices.json";
const MILLION: f64 = 1_000_000.;

#[derive(Clone, Default)]
pub(super) struct Custom {
    path: Option<PathBuf>,
    /// `None` until first read.
    prices: Arc<Mutex<Option<CustomPrices>>>,
}
impl Custom {
    pub fn kept_in(directory: &Path) -> Self {
        Self {
            path: Some(directory.join(FILE)),
            ..Self::default()
        }
    }
    pub async fn all(&self) -> std::io::Result<CustomPrices> {
        let mut prices = self.prices.lock().await;
        if prices.is_none() {
            *prices = Some(read(self.path.as_deref()).await?);
        }
        Ok(prices.clone().unwrap_or_default())
    }
    /// Saves the price before anything is estimated with it.
    pub async fn set(&self, table: &Catalogue, change: SetPrice) -> Result<(), String> {
        let mut prices = self.prices.lock().await;
        let mut next = match &*prices {
            Some(prices) => prices.clone(),
            None => read(self.path.as_deref()).await.map_err(unsaved)?,
        };
        table.change(&mut next, change)?;
        if let Some(path) = &self.path {
            let json = serde_json::to_vec_pretty(&next).map_err(unsaved)?;
            super::cache::write(path, &json).await.map_err(unsaved)?;
        }
        *prices = Some(next);
        Ok(())
    }
}
async fn read(path: Option<&Path>) -> std::io::Result<CustomPrices> {
    let Some(path) = path else {
        return Ok(CustomPrices::new());
    };
    match tokio::fs::read(path).await {
        Ok(json) => Ok(serde_json::from_slice(&json)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(CustomPrices::new()),
        Err(error) => Err(error),
    }
}
fn unsaved(error: impl std::fmt::Display) -> String {
    format!("The price could not be saved: {error}")
}

impl From<&TokenPrices> for Rates {
    fn from(prices: &TokenPrices) -> Self {
        let cached = prices.cached.unwrap_or(prices.input);
        // Writing to the cache is input too.
        let base = [prices.input, prices.output, prices.input, cached];
        Self {
            base: base.map(|price| Some(price / MILLION)),
            long_context: None,
            priority: None,
            long_context_priority: None,
            fast: None,
        }
    }
}

impl Catalogue {
    /// What `model` costs: the user's price, else the published one.
    pub(super) fn rates(&self, model: &str, custom: &CustomPrices) -> Option<Cow<'_, Rates>> {
        let mut model = model;
        // One that costs the same as itself, however far around, costs nothing
        // anyone knows.
        for _ in 0..=custom.len() {
            match custom.get(model) {
                Some(CustomPrice::Rates(prices)) => return Some(Cow::Owned(prices.into())),
                Some(CustomPrice::SameAs { model: other }) => model = other,
                None => return self.published(model),
            }
        }
        None
    }
    fn change(&self, prices: &mut CustomPrices, change: SetPrice) -> Result<(), String> {
        let SetPrice { model, price } = change;
        if model.is_empty() {
            return Err("Choose a model.".into());
        }
        let Some(price) = price else {
            prices.remove(&model);
            return Ok(());
        };
        if matches!(&price, CustomPrice::Rates(prices) if !prices.valid()) {
            return Err("A price must be zero or more.".into());
        }
        let other = match &price {
            CustomPrice::SameAs { model } => Some(model.clone()),
            CustomPrice::Rates(_) => None,
        };
        prices.insert(model.clone(), price);
        match other {
            Some(other) if self.rates(&model, prices).is_none() => {
                Err(format!("There is no price for {other} either."))
            }
            _ => Ok(()),
        }
    }
}
