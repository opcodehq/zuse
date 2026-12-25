//! Import projects and threads from T3 Code. Each computer reads its own T3
//! Code data, so a client asks the computer that has it.
//!
//! The import runs in the engine and is followed by asking for its status:
//! it survives a client that disconnects, and asking twice starts it once.
use serde::{Deserialize, Serialize};

pub const STATUS: &str = "GetT3Import";
pub const START: &str = "StartT3Import";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Status {
    /// T3 Code data exists on this computer.
    pub found: bool,
    pub projects: usize,
    pub threads: usize,
    /// Threads no earlier import brought over.
    pub remaining: usize,
    pub run: Run,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Run {
    #[default]
    Idle,
    Running {
        completed: usize,
        total: usize,
    },
    Done {
        report: Report,
    },
    Failed {
        message: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Report {
    pub threads: usize,
    pub settled: usize,
    pub snoozed: usize,
    pub archived: usize,
    /// Threads that could not be read. A later import tries them again.
    pub failed: usize,
    pub missing_attachments: usize,
}
