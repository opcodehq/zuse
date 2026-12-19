//! Wire types for Zappers reading and posting in Discord channels.
use serde::{Deserialize, Serialize};

pub use crate::slack::UNPROMPTED_POSTS;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ZapperDiscordAction {
    /// List text channels the Zapper can read and post in.
    Channels,
    /// Recent messages, newest last. `since` (ms) leaves out older messages.
    /// Omit `channel` to check recent activity across connected channels.
    Read {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        since: Option<i64>,
    },
    /// Post a message in `channel` (or `thread` id when replying in a thread).
    Post {
        channel: String,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread: Option<String>,
    },
}

/// Runtime to cloud: one Discord action for a cloud Zapper.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZapperDiscordRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zapper_id: Option<String>,
    pub request: ZapperDiscordAction,
    #[serde(default)]
    pub message_id: String,
    #[serde(default)]
    pub unprompted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZapperDiscordChannel {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub server: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZapperDiscordMessages {
    pub linked: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channels: Vec<ZapperDiscordChannel>,
    #[serde(default)]
    pub messages: Vec<ZapperDiscordMessage>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZapperDiscordMessage {
    pub id: String,
    pub channel_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub channel: String,
    pub author: String,
    pub text: String,
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub from_app: bool,
}

/// Decode a Discord snowflake id to Unix milliseconds.
pub fn snowflake_millis(id: &str) -> Option<i64> {
    const DISCORD_EPOCH: u64 = 1_420_070_400_000;
    let raw: u64 = id.parse().ok()?;
    i64::try_from((raw >> 22).checked_add(DISCORD_EPOCH)?).ok()
}
