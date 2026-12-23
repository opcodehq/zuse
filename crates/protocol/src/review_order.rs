//! The order to read a change's files in, most important first. The engine
//! ranks; clients sort by `position` and start `collapsed` files closed.

use serde::{Deserialize, Serialize};

/// What a changed file is, in the order the groups are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileGroup {
    /// Hand-written code.
    Source,
    Tests,
    Configuration,
    Documentation,
    /// Lockfiles, generated files, snapshots and vendored code.
    Generated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewRank {
    /// Zero-based place in the change, most important first.
    pub position: u32,
    pub group: FileGroup,
    /// Start this file closed in importance order.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub collapsed: bool,
    /// It has an open review comment or finding.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub open_feedback: bool,
}

/// `GetChangeRequestReviewOrder`: one file of a pull request's diff and its
/// rank.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RankedFile {
    pub path: String,
    #[serde(flatten)]
    pub rank: ReviewRank,
}
