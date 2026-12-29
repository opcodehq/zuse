//! Sending Zuse's own traces and metrics to a collector the user runs.
use serde::{Deserialize, Serialize};

/// A computer's export settings and how sending goes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Telemetry {
    pub enabled: bool,
    /// The collector's address, such as `http://localhost:4318`.
    pub endpoint: String,
    /// Whether headers are saved. Their values never leave the computer.
    pub has_headers: bool,
    /// The address that `OTEL_EXPORTER_OTLP_*` variables set. It wins over
    /// the saved one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub environment: Option<String>,
    pub sending: Sending,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "state")]
pub enum Sending {
    #[default]
    Off,
    /// On, with nothing sent yet.
    Ready,
    #[serde(rename_all = "camelCase")]
    Sent { at: i64 },
    #[serde(rename_all = "camelCase")]
    Failing { problem: Problem },
}

/// Why a collector gets nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Problem {
    /// The address is not an `http` or `https` one.
    Address,
    /// The variables ask for a protocol other than OTLP/HTTP, such as gRPC.
    Protocol,
    /// A saved header is not `name=value`.
    Headers,
    Unreachable,
    TimedOut,
    /// The collector answered with this HTTP status.
    Refused {
        status: u16,
    },
    #[serde(other)]
    Other,
}

/// New settings, or the ones to try. Headers left out stay as they are; empty
/// ones are removed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Change {
    pub enabled: bool,
    pub endpoint: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headers: Option<String>,
}

/// What a test found: nothing means the collector took it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tested {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<Problem>,
}
