//! Device-wide defaults for the branches and pull requests chats create.
//! Auto-fix (checks, review comments, conflicts) is
//! [`crate::pr_watch::PrAutoFixScope`]. Each chat's own controls still
//! override these; they decide the starting state. The Zuse Review group is
//! [`ReviewSettings`], kept by the engine because it starts the reviews.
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
    /// Also act on comments from review bots, not only people.
    pub act_on_bot_comments: bool,
}

impl Default for PullRequestSettings {
    fn default() -> Self {
        Self {
            branch_prefix: DEFAULT_BRANCH_PREFIX.into(),
            branch_naming: BranchNaming::default(),
            open_as: PullRequestOpenAs::default(),
            act_on_bot_comments: false,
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

/// Zuse Review for the pull requests this device's chats open, kept by the
/// engine so every client of the device sees and changes the same settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ReviewSettings {
    /// Start a Zuse Review when one of this device's chats opens a pull
    /// request, and again when commits are pushed to it.
    pub auto_review: bool,
    /// Send verified findings back to the chat that opened the pull request.
    pub fix_review_findings: bool,
    pub review_backend: ReviewBackend,
    /// A saved account from Settings → Accounts; `None` is the device's own login.
    pub review_account_id: Option<String>,
    /// `None` is the account's default model.
    pub review_model: Option<String>,
    /// Repositories that differ from the two switches above.
    pub repositories: Vec<RepositoryReviewSettings>,
}

impl Default for ReviewSettings {
    fn default() -> Self {
        Self {
            auto_review: false,
            fix_review_findings: false,
            review_backend: ReviewBackend::Codex,
            review_account_id: None,
            review_model: None,
            repositories: Vec::new(),
        }
    }
}

/// One repository's own choice; `None` follows the device-wide switch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RepositoryReviewSettings {
    /// GitHub `owner/name`, matched without case.
    pub repository: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_review: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix_review_findings: Option<bool>,
}

impl ReviewSettings {
    fn repository(&self, repository: &str) -> Option<&RepositoryReviewSettings> {
        self.repositories
            .iter()
            .find(|r| r.repository.eq_ignore_ascii_case(repository))
    }

    /// Whether pull requests in `repository` are reviewed automatically.
    pub fn reviews(&self, repository: &str) -> bool {
        self.repository(repository)
            .and_then(|r| r.auto_review)
            .unwrap_or(self.auto_review)
    }

    /// Whether findings in `repository` go back to the chat to fix.
    pub fn fixes(&self, repository: &str) -> bool {
        self.repository(repository)
            .and_then(|r| r.fix_review_findings)
            .unwrap_or(self.fix_review_findings)
    }

    /// Apply the fields a client changed, leaving the others as they are.
    pub fn apply(&mut self, change: ReviewSettingsChange) {
        if let Some(on) = change.auto_review {
            self.auto_review = on;
        }
        if let Some(on) = change.fix_review_findings {
            self.fix_review_findings = on;
        }
        if let Some(reviewer) = change.reviewer {
            self.review_backend = reviewer.backend;
            self.review_account_id = reviewer.account_id;
            self.review_model = reviewer.model;
        }
        if let Some(next) = change.repository {
            self.repositories
                .retain(|r| !r.repository.eq_ignore_ascii_case(&next.repository));
            // Following both switches is the same as having no entry.
            if next.auto_review.is_some() || next.fix_review_findings.is_some() {
                self.repositories.push(next);
                self.repositories
                    .sort_by_key(|r| r.repository.to_ascii_lowercase());
            }
        }
    }
}

/// `SetReviewSettings`: only what changed, so two clients never undo each other.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ReviewSettingsChange {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_review: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix_review_findings: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reviewer: Option<ReviewerChoice>,
    /// Replaces that repository's entry.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository: Option<RepositoryReviewSettings>,
}

/// Which login and model reviews run on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewerChoice {
    pub backend: ReviewBackend,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
}

/// `GetReviewSettings` and the answer to `SetReviewSettings`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ReviewSettingsView {
    pub settings: ReviewSettings,
    /// GitHub repositories this device has a project or pull request in, plus
    /// any with their own choice, sorted.
    pub known_repositories: Vec<String>,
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
        let s: PullRequestSettings = serde_json::from_str(r#"{"actOnBotComments":true}"#).unwrap();
        assert!(s.act_on_bot_comments);
        assert_eq!(s.branch_prefix, "zuse");
    }

    #[test]
    fn a_repository_follows_the_device_until_it_has_its_own_choice() {
        let mut s = ReviewSettings::default();
        s.apply(ReviewSettingsChange {
            auto_review: Some(true),
            ..Default::default()
        });
        assert!(s.reviews("acme/api") && !s.fixes("acme/api"));
        let choice = |auto_review, fix_review_findings| ReviewSettingsChange {
            repository: Some(RepositoryReviewSettings {
                repository: "Acme/API".into(),
                auto_review,
                fix_review_findings,
            }),
            ..Default::default()
        };
        s.apply(choice(Some(false), Some(true)));
        assert!(!s.reviews("acme/api") && s.fixes("acme/api"));
        assert!(s.reviews("acme/web") && !s.fixes("acme/web"));
        s.apply(choice(None, Some(true)));
        assert!(s.reviews("acme/api") && s.repositories.len() == 1);
        s.apply(choice(None, None));
        assert!(s.repositories.is_empty() && !s.fixes("acme/api"));
    }
}
