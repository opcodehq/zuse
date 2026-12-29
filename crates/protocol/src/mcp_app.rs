//! Interactive views from MCP servers, served by the computer that ran the
//! tool. A view is named by its message part: what it may do comes from what
//! that computer kept, never from the caller.
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Opens a view: its page in pieces, then whether its server can be reached,
/// again each time that changes.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Open {
    pub chat_id: String,
    pub part_id: String,
    pub target_device_id: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Frame {
    /// The next piece of the view, as JSON text to join. `last` completes it.
    Piece {
        text: String,
        last: bool,
    },
    Live {
        live: bool,
    },
}

/// Largest piece of a view in one frame: every transport carries it.
pub const PIECE_BYTES: usize = 256 * 1024;

/// What a page asks of its own server.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Action {
    Call {
        tool: String,
        #[serde(default)]
        arguments: Value,
    },
    Read {
        uri: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub chat_id: String,
    pub part_id: String,
    pub target_device_id: String,
    pub action: Action,
    #[serde(default)]
    pub consent: Consent,
}

/// What the person has said about a call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Consent {
    #[default]
    None,
    /// Yes to this tool while the view is open. Their rules for the agent
    /// still ask.
    Standing,
    /// Yes to exactly this call.
    Given,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Reply {
    Result(Value),
    /// Nothing ran: ask the person, then send the request again with their consent.
    Approval {
        title: String,
        arguments: Value,
        /// The person may allow this tool for as long as the view is open.
        #[serde(default)]
        repeat: bool,
    },
}
