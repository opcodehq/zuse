//! Compacting a long chat that sits idle, around the time the provider stops
//! keeping it cached.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CompactIdleWhen {
    /// Offered in the message box, once the chat is no longer cached.
    #[default]
    OnReturn,
    /// Done without asking, while reading the chat is still cheap.
    BeforeExpiry,
    Never,
}

/// The computer's choice, and the request that changes it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactIdleSettings {
    pub when: CompactIdleWhen,
}

/// `WatchCompactIdleOffer`: whether to offer compacting `chat_id` now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchCompactIdleOfferParams {
    pub chat_id: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactIdleOffer {
    pub offered: bool,
}
