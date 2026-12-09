//! Device-wide defaults for the branches and pull requests chats create, and
//! what Zuse does once one is open. Each chat's own controls still override
//! these; they decide the starting state.
use crate::code_review::ReviewBackend;
use serde::{Deserialize, Serialize};

pub const DEFAULT_BRANCH_PREFIX: &str = "zuse";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BranchNaming {
    /// `zuse/fix-login-redirect`, from the chat's title.
    #[default]
    ChatTitle,
    /// `zuse/quiet-aspen`.
    RandomWords,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PullRequestOpenAs {
    #[default]
    Ready,
    Draft,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PullRequestSettings {
    /// Without the trailing `/`. Empty means branches carry no prefix.
    pub branch_prefix: String,
    pub branch_naming: BranchNaming,
    pub open_as: PullRequestOpenAs,
    /// Starting state of a chat's auto-fix for failing checks.
    pub fix_failing_checks: bool,
    pub address_review_comments: bool,
    pub resolve_conflicts: bool,
    /// Also act on comments from review bots, not only people.
    pub act_on_bot_comments: bool,
    /// Start a Zuse Review when one of this device's chats opens a pull request.
    pub auto_review: bool,
    pub review_backend: ReviewBackend,
    /// A saved account from Settings → Accounts; `None` is the device's own login.
    pub review_account_id: Option<String>,
    /// `None` is the account's default model.
    pub review_model: Option<String>,
    /// Send verified findings back to the chat that opened the pull request.
    pub fix_review_findings: bool,
}

impl Default for PullRequestSettings {
    fn default() -> Self {
        Self {
            branch_prefix: DEFAULT_BRANCH_PREFIX.into(),
            branch_naming: BranchNaming::default(),
            open_as: PullRequestOpenAs::default(),
            fix_failing_checks: true,
            address_review_comments: true,
            resolve_conflicts: false,
            act_on_bot_comments: false,
            auto_review: false,
            review_backend: ReviewBackend::Codex,
            review_account_id: None,
            review_model: None,
            fix_review_findings: false,
        }
    }
}

impl PullRequestSettings {
    /// `prefix/name`, or just `name` when the prefix is empty.
    pub fn branch(&self, name: &str) -> String {
        let prefix = normalize_prefix(&self.branch_prefix);
        if prefix.is_empty() {
            name.to_owned()
        } else {
            format!("{prefix}/{name}")
        }
    }
}

/// A prefix git accepts as a ref component: lowercase-insensitive ASCII
/// letters, digits, `-`, `_`, `.` and inner `/`, with no leading/trailing
/// separators, `..`, or `.lock` ending. Anything else is dropped.
pub fn normalize_prefix(raw: &str) -> String {
    let mut out = String::new();
    for c in raw.trim().chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/') {
            out.push(c);
        } else if c.is_whitespace() && !out.ends_with('-') {
            out.push('-');
        }
    }
    while out.contains("//") {
        out = out.replace("//", "/");
    }
    while out.contains("..") {
        out = out.replace("..", ".");
    }
    let mut out = out
        .trim_matches(|c| matches!(c, '/' | '.' | '-'))
        .to_owned();
    if out.ends_with(".lock") {
        out.truncate(out.len() - 5);
    }
    out.chars().take(40).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixes_are_valid_ref_components() {
        assert_eq!(normalize_prefix("zuse"), "zuse");
        assert_eq!(normalize_prefix(" my team/ "), "my-team");
        assert_eq!(normalize_prefix("a//b..c"), "a/b.c");
        assert_eq!(normalize_prefix("/feat/"), "feat");
        assert_eq!(normalize_prefix("x.lock"), "x");
        assert_eq!(normalize_prefix("~^:?*["), "");
    }

    #[test]
    fn branch_joins_prefix() {
        let mut s = PullRequestSettings::default();
        assert_eq!(s.branch("quiet-aspen"), "zuse/quiet-aspen");
        s.branch_prefix = String::new();
        assert_eq!(s.branch("quiet-aspen"), "quiet-aspen");
    }

    #[test]
    fn older_files_fill_defaults() {
        let s: PullRequestSettings = serde_json::from_str(r#"{"autoReview":true}"#).unwrap();
        assert!(s.auto_review && s.fix_failing_checks);
        assert_eq!(s.branch_prefix, "zuse");
    }
}
