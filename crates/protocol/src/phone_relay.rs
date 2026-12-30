//! Zuse Relay: how a phone reaches a computer from any network.
//!
//! The computer keeps one quiet connection to the relay and says which
//! pairings it answers for. When a paired device connects, the relay asks the
//! computer to dial in for that one session and passes sealed records between
//! the two; it can't read them. See `internal-docs/remote.md`.
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// The computer's quiet connection.
pub const HOST_PATH: &str = "/api/relay/host";
/// Where the computer dials in for one session: `/api/relay/answer/{call}`.
pub const ANSWER_PATH: &str = "/api/relay/answer";
/// Where the API hands out tickets.
pub const TICKET_PATH: &str = "/v1/phone-relay/ticket";

pub const TICKET_AUDIENCE: &str = "zuse-relay";
pub const TICKET_TYPE: &str = "relay-host+jwt";
/// A ticket opens a connection; it isn't needed again while that lasts.
pub const TICKET_MS: i64 = 5 * 60 * 1000;
/// Error the API answers with where the relay isn't offered.
pub const DISABLED: &str = "phone_relay_disabled";

/// Where other apps reach one computer's MCP server: `/apps/{address}/mcp`.
pub const APPS_PATH: &str = "/apps";

/// Pairings one computer answers for.
pub const MAX_PAIRS: usize = 64;

/// What a ticket says. The relay needs nothing else about an account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claims {
    pub iss: String,
    pub aud: String,
    /// The account whose limits count.
    pub sub: String,
    pub iat: i64,
    pub exp: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ticket {
    /// Address of the relay, for this computer and its paired devices.
    pub origin: String,
    pub ticket: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum FromHost {
    /// Every pairing this computer answers for, replacing what it said before.
    Pairs { ids: Vec<String> },
    /// Other apps may ask for this computer over MCP, or no longer. The relay
    /// makes the address out of `seed` and the account, so no other account
    /// can ever answer at it.
    Apps { seed: Option<String> },
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ToHost {
    /// A paired device is waiting: dial in with `call`.
    Call { call: Uuid, pair: String },
    /// Where other apps reach this computer.
    Apps { address: String },
    /// An app sent a request: dial in with `call` for it.
    Request { call: Uuid },
    /// The account used up its traffic for the day.
    Paused { until: i64 },
    #[serde(other)]
    Unknown,
}

/// One request of an app. Head and body are separate frames: the head as
/// text, then the body in binary frames up to an empty one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppRequest {
    pub method: String,
    /// Within the computer's own MCP server, such as `/mcp`.
    pub path: String,
    pub authorization: Option<String>,
    pub content_type: Option<String>,
    pub mcp_protocol_version: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppReply {
    pub status: u16,
    pub www_authenticate: Option<String>,
}

/// Why a computer isn't on the relay.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Problem {
    /// Nobody is signed in on this computer.
    SignedOut,
    /// The service doesn't offer the relay.
    Unavailable,
    /// The relay didn't accept the credential.
    Rejected,
    /// No room, for this account or at all.
    Full,
    /// A relay from before this protocol.
    Outdated,
    Unreachable,
    #[serde(other)]
    Unknown,
}
