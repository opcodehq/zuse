//! Device-wide and cloud defaults for Git commit identity, branches, pull
//! requests, review bots, and Zuse Review. Auto-fix (checks, review comments,
//! conflicts) is [`crate::pr_watch::PrAutoFixScope`]. Each chat's own controls
//! still override these; they decide the starting state.
use crate::code_review::ReviewBackend;
use crate::pull_request_links::{EventAction, EventPolicy, PullRequestEventKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const DEFAULT_BRANCH_PREFIX: &str = "zuse";
pub const DEFAULT_MERGE_CONFLICT_MAX_THREAD_AGE_DAYS: u32 = 3;
pub const MAX_MERGE_CONFLICT_THREAD_AGE_DAYS: u32 = 365;
pub const MAX_REVIEW_BOTS: usize = 64;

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

/// Who authors and co-authors Zuse's commits and opens pull requests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CommitAuthorMode {
    /// Your account authors, Zuse credited as co-author.
    YouWithZuseCoAuthor,
    /// Your account authors, no co-author.
    #[default]
    You,
    /// The Zuse bot authors, you credited as co-author.
    ZuseWithYouCoAuthor,
    /// The Zuse bot authors, no co-author.
    Zuse,
}

impl CommitAuthorMode {
    pub const ALL: [Self; 4] = [
        Self::YouWithZuseCoAuthor,
        Self::You,
        Self::ZuseWithYouCoAuthor,
        Self::Zuse,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::YouWithZuseCoAuthor => "You, Zuse co-author",
            Self::You => "You",
            Self::ZuseWithYouCoAuthor => "Zuse, you co-author",
            Self::Zuse => "Zuse",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::YouWithZuseCoAuthor => "Your account authors, Zuse credited as co-author",
            Self::You => "Your account authors, no co-author",
            Self::ZuseWithYouCoAuthor => "The Zuse bot authors, you credited as co-author",
            Self::Zuse => "The Zuse bot authors, no co-author",
        }
    }

    /// Whether commits and newly opened pull requests use the Zuse GitHub App
    /// identity rather than the user's GitHub login.
    pub fn authors_as_app(self) -> bool {
        matches!(self, Self::ZuseWithYouCoAuthor | Self::Zuse)
    }

    /// Whether commits include a `Co-authored-by:` trailer for Zuse (or the
    /// running Zuse bot / Intern).
    pub fn includes_zuse_coauthor(self) -> bool {
        matches!(self, Self::YouWithZuseCoAuthor)
    }

    /// Whether commits include a `Co-authored-by:` trailer for the user.
    pub fn includes_user_coauthor(self) -> bool {
        matches!(self, Self::ZuseWithYouCoAuthor)
    }
}

/// One GitHub review bot allowed to leave feedback Zuse acts on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewBotEntry {
    pub login: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_at: Option<i64>,
}

/// Normalize a GitHub bot login (trimmed, lowercase, valid GitHub handle chars).
pub fn normalize_bot_login(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches('@');
    if trimmed.is_empty() || trimmed.len() > 80 {
        return None;
    }
    let valid = trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'[' | b']'));
    valid.then(|| trimmed.to_ascii_lowercase())
}

/// Compare two GitHub bot logins ignoring case and optional `[bot]` suffix.
pub fn bot_login_matches(entry: &str, candidate: &str) -> bool {
    let norm = |s: &str| {
        let lower = s.trim().trim_start_matches('@').to_ascii_lowercase();
        lower
            .strip_suffix("[bot]")
            .map(str::to_owned)
            .unwrap_or(lower)
    };
    let a = norm(entry);
    let b = norm(candidate);
    !a.is_empty() && a == b
}

/// Personal Git commit identity and branch settings (You tab).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GitIdentitySettings {
    pub commit_author: CommitAuthorMode,
    /// Verified email from the user's GitHub account; empty/None defaults to
    /// the user's GitHub noreply address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_email: Option<String>,
    /// Without the trailing `/`. Empty means branches carry no prefix.
    pub branch_prefix: String,
}

impl Default for GitIdentitySettings {
    fn default() -> Self {
        Self {
            commit_author: CommitAuthorMode::default(),
            commit_email: None,
            branch_prefix: DEFAULT_BRANCH_PREFIX.into(),
        }
    }
}

impl GitIdentitySettings {
    pub fn sanitized(&self) -> Self {
        let email = self
            .commit_email
            .as_deref()
            .map(str::trim)
            .filter(|e| {
                !e.is_empty()
                    && e.len() <= 254
                    && e.contains('@')
                    && !e.chars().any(char::is_control)
            })
            .map(str::to_owned);
        Self {
            commit_author: self.commit_author,
            commit_email: email,
            branch_prefix: normalize_prefix(&self.branch_prefix),
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_wake() -> EventAction {
    EventAction::Wake
}

fn default_ignore() -> EventAction {
    EventAction::Ignore
}

fn default_conflict_age_days() -> u32 {
    DEFAULT_MERGE_CONFLICT_MAX_THREAD_AGE_DAYS
}

/// Concrete pull-request and review-bot defaults (Org tab and resolved view).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PullRequestPolicySettings {
    pub open_as: PullRequestOpenAs,
    /// Adds an "Open in Zuse" link/button to pull requests Zuse opens.
    #[serde(default = "default_true")]
    pub open_in_zuse_button: bool,
    /// Reviews and comments from people.
    #[serde(default = "default_wake")]
    pub human_feedback: EventAction,
    /// When checks fail or settle on a pull request Zuse opened.
    #[serde(default = "default_wake")]
    pub ci_results: EventAction,
    /// When an open pull request becomes conflicted.
    #[serde(default = "default_wake")]
    pub conflict_response: EventAction,
    /// Conflict updates wake threads active within this many days.
    #[serde(default = "default_conflict_age_days")]
    pub merge_conflict_max_thread_age_days: u32,
    /// Reviews and comments from listed bots.
    #[serde(default = "default_ignore")]
    pub review_bot_feedback: EventAction,
    /// Only these GitHub bots can leave feedback Zuse acts on.
    #[serde(default)]
    pub review_bots: Vec<ReviewBotEntry>,
}

impl Default for PullRequestPolicySettings {
    fn default() -> Self {
        Self {
            open_as: PullRequestOpenAs::Ready,
            open_in_zuse_button: true,
            human_feedback: EventAction::Wake,
            ci_results: EventAction::Wake,
            conflict_response: EventAction::Wake,
            merge_conflict_max_thread_age_days: DEFAULT_MERGE_CONFLICT_MAX_THREAD_AGE_DAYS,
            review_bot_feedback: EventAction::Ignore,
            review_bots: Vec::new(),
        }
    }
}

impl PullRequestPolicySettings {
    pub fn sanitized(&self) -> Self {
        let mut seen = std::collections::HashSet::new();
        let mut review_bots = Vec::new();
        for entry in &self.review_bots {
            if review_bots.len() >= MAX_REVIEW_BOTS {
                break;
            }
            if let Some(login) = normalize_bot_login(&entry.login)
                && seen.insert(login.clone())
            {
                review_bots.push(ReviewBotEntry {
                    login,
                    seen_at: entry.seen_at,
                });
            }
        }
        Self {
            open_as: self.open_as,
            open_in_zuse_button: self.open_in_zuse_button,
            human_feedback: self.human_feedback,
            ci_results: self.ci_results,
            conflict_response: self.conflict_response,
            merge_conflict_max_thread_age_days: self
                .merge_conflict_max_thread_age_days
                .min(MAX_MERGE_CONFLICT_THREAD_AGE_DAYS),
            review_bot_feedback: self.review_bot_feedback,
            review_bots,
        }
    }

    /// Convert these defaults into the per-PR [`EventPolicy`] stored on newly
    /// claimed pull requests.
    pub fn to_event_policy(&self) -> EventPolicy {
        let mut actions = BTreeMap::new();
        actions.insert(PullRequestEventKind::Comment, self.human_feedback);
        actions.insert(PullRequestEventKind::Review, self.human_feedback);
        actions.insert(PullRequestEventKind::ReviewComment, self.human_feedback);
        actions.insert(PullRequestEventKind::ChecksFailed, self.ci_results);
        actions.insert(PullRequestEventKind::ChecksPassed, self.ci_results);
        actions.insert(PullRequestEventKind::Conflict, self.conflict_response);
        EventPolicy {
            actions,
            bots: Some(self.review_bot_feedback),
        }
    }

    /// Whether `login` is in the configured review-bot allowlist.
    pub fn bot_allowed(&self, login: &str) -> bool {
        self.review_bots
            .iter()
            .any(|entry| bot_login_matches(&entry.login, login))
    }
}

/// Personal overrides on top of organization defaults (`None` inherits Org).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PullRequestPolicyOverrides {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_as: Option<PullRequestOpenAs>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_in_zuse_button: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub human_feedback: Option<EventAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ci_results: Option<EventAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict_response: Option<EventAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_conflict_max_thread_age_days: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_bot_feedback: Option<EventAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_bots: Option<Vec<ReviewBotEntry>>,
}

impl PullRequestPolicyOverrides {
    pub fn sanitized(&self) -> Self {
        let review_bots = self.review_bots.as_ref().map(|list| {
            let mut seen = std::collections::HashSet::new();
            let mut out = Vec::new();
            for entry in list {
                if out.len() >= MAX_REVIEW_BOTS {
                    break;
                }
                if let Some(login) = normalize_bot_login(&entry.login)
                    && seen.insert(login.clone())
                {
                    out.push(ReviewBotEntry {
                        login,
                        seen_at: entry.seen_at,
                    });
                }
            }
            out
        });
        Self {
            open_as: self.open_as,
            open_in_zuse_button: self.open_in_zuse_button,
            human_feedback: self.human_feedback,
            ci_results: self.ci_results,
            conflict_response: self.conflict_response,
            merge_conflict_max_thread_age_days: self
                .merge_conflict_max_thread_age_days
                .map(|d| d.min(MAX_MERGE_CONFLICT_THREAD_AGE_DAYS)),
            review_bot_feedback: self.review_bot_feedback,
            review_bots,
        }
    }

    pub fn resolve(&self, org: Option<&PullRequestPolicySettings>) -> PullRequestPolicySettings {
        let base = org.cloned().unwrap_or_default();
        PullRequestPolicySettings {
            open_as: self.open_as.unwrap_or(base.open_as),
            open_in_zuse_button: self.open_in_zuse_button.unwrap_or(base.open_in_zuse_button),
            human_feedback: self.human_feedback.unwrap_or(base.human_feedback),
            ci_results: self.ci_results.unwrap_or(base.ci_results),
            conflict_response: self.conflict_response.unwrap_or(base.conflict_response),
            merge_conflict_max_thread_age_days: self
                .merge_conflict_max_thread_age_days
                .unwrap_or(base.merge_conflict_max_thread_age_days),
            review_bot_feedback: self.review_bot_feedback.unwrap_or(base.review_bot_feedback),
            review_bots: self.review_bots.clone().unwrap_or(base.review_bots),
        }
    }
}

/// The Zuse GitHub App's bot identity used for commits, co-authors and comments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotIdentity {
    pub name: String,
    /// e.g. `zuse[bot]`
    pub login: String,
    /// e.g. `123456+zuse[bot]@users.noreply.github.com`
    pub email: String,
    pub user_id: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EffectiveGitPrSettings {
    pub git: GitIdentitySettings,
    pub policy: PullRequestPolicySettings,
}

impl EffectiveGitPrSettings {
    /// `name` as a branch with the user's prefix.
    pub fn branch(&self, name: &str) -> String {
        prefixed_branch(&self.git.branch_prefix, name)
    }
}

/// Cloud-backed settings payload returned to Desktop and Web settings UIs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GitPrSettingsBundle {
    pub personal_git: GitIdentitySettings,
    pub personal_overrides: PullRequestPolicyOverrides,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub org_defaults: Option<PullRequestPolicySettings>,
    pub effective: EffectiveGitPrSettings,
    pub can_edit_org: bool,
    pub in_org: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_identity: Option<BotIdentity>,
}

/// Format a bot/Intern display name for git author / `Co-authored-by:` trailers.
///
/// Always carries the Zuse prefix so GitHub displays e.g. `Zuse SEO Bot` or
/// `Zuse Slack Triage Bot` alongside the Zuse GitHub App avatar (resolved from
/// the bot noreply email).
pub fn format_bot_coauthor_name(intern_or_bot_name: Option<&str>) -> String {
    let Some(raw) = intern_or_bot_name else {
        return "Zuse".into();
    };
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '<' | '>'))
        .take(80)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return "Zuse".into();
    }
    if trimmed.to_ascii_lowercase().starts_with("zuse") {
        trimmed.to_owned()
    } else {
        format!("Zuse {trimmed}")
    }
}

/// Format a standard Git `Co-authored-by:` trailer line.
pub fn format_coauthor_trailer(name: &str, email: &str) -> String {
    format!("Co-authored-by: {name} <{email}>")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PullRequestSettings {
    /// Who authors and co-authors commits and opens pull requests.
    pub commit_author: CommitAuthorMode,
    /// Optional verified email override for git commits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_email: Option<String>,
    /// Without the trailing `/`. Empty means branches carry no prefix.
    pub branch_prefix: String,
    pub branch_naming: BranchNaming,
    pub open_as: PullRequestOpenAs,
    /// Adds an "Open in Zuse" link/button to pull requests Zuse opens.
    #[serde(default = "default_true")]
    pub open_in_zuse_button: bool,
    /// Reviews and comments from people.
    #[serde(default = "default_wake")]
    pub human_feedback: EventAction,
    /// When checks fail or settle on a pull request Zuse opened.
    #[serde(default = "default_wake")]
    pub ci_results: EventAction,
    /// When an open pull request becomes conflicted.
    #[serde(default = "default_wake")]
    pub conflict_response: EventAction,
    /// Conflict updates wake threads active within this many days.
    #[serde(default = "default_conflict_age_days")]
    pub merge_conflict_max_thread_age_days: u32,
    /// Reviews and comments from listed bots.
    #[serde(default = "default_ignore")]
    pub review_bot_feedback: EventAction,
    /// Only these GitHub bots can leave feedback Zuse acts on.
    #[serde(default)]
    pub review_bots: Vec<ReviewBotEntry>,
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
            commit_author: CommitAuthorMode::default(),
            commit_email: None,
            branch_prefix: DEFAULT_BRANCH_PREFIX.into(),
            branch_naming: BranchNaming::default(),
            open_as: PullRequestOpenAs::default(),
            open_in_zuse_button: true,
            human_feedback: EventAction::Wake,
            ci_results: EventAction::Wake,
            conflict_response: EventAction::Wake,
            merge_conflict_max_thread_age_days: DEFAULT_MERGE_CONFLICT_MAX_THREAD_AGE_DAYS,
            review_bot_feedback: EventAction::Ignore,
            review_bots: Vec::new(),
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
    /// The bots Auto-fix acts on: the bot list, or none while bots are off.
    pub fn auto_fix_bots(&self) -> Vec<String> {
        if !self.act_on_bot_comments {
            return Vec::new();
        }
        self.review_bots.iter().map(|b| b.login.clone()).collect()
    }

    /// What each engine needs to follow these settings.
    pub fn git_defaults(&self) -> GitDefaults {
        GitDefaults {
            branch_prefix: normalize_prefix(&self.branch_prefix),
            branch_naming: self.branch_naming,
            open_as: self.open_as,
        }
    }
}

/// The part of the settings an engine acts on. The desktop app sends it to the
/// user's computers; a cloud computer reads it with its GitHub grant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GitDefaults {
    /// Without the trailing `/`. Empty means branches carry no prefix.
    pub branch_prefix: String,
    pub branch_naming: BranchNaming,
    pub open_as: PullRequestOpenAs,
}

impl Default for GitDefaults {
    fn default() -> Self {
        PullRequestSettings::default().git_defaults()
    }
}

impl GitDefaults {
    /// `prefix/name`, or just `name` when the prefix is empty.
    pub fn branch(&self, name: &str) -> String {
        prefixed_branch(&self.branch_prefix, name)
    }

    /// What an agent is told about them.
    pub fn instructions(&self) -> String {
        let prefix = normalize_prefix(&self.branch_prefix);
        let branches = if prefix.is_empty() {
            "new branches carry no prefix".to_owned()
        } else {
            format!("new branches start with `{prefix}/`")
        };
        let open = match self.open_as {
            PullRequestOpenAs::Ready => "ready for review",
            PullRequestOpenAs::Draft => "as drafts",
        };
        format!("The user's Git settings: {branches}; pull requests open {open}.")
    }
}

/// `prefix/name`, or just `name` when the prefix is empty.
pub fn prefixed_branch(prefix: &str, name: &str) -> String {
    let prefix = normalize_prefix(prefix);
    if prefix.is_empty() {
        name.to_owned()
    } else {
        format!("{prefix}/{name}")
    }
}

/// The page that opens a cloud chat in the browser. GitHub drops `zuse://`
/// links from pull requests, so theirs is a web address.
pub fn open_in_zuse_url(workspace_id: &str) -> Option<String> {
    let valid = !workspace_id.is_empty()
        && workspace_id.len() <= 128
        && workspace_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
    valid.then(|| format!("https://code.zuse.sh/app/?cloud-chat={workspace_id}"))
}

/// `body` ending with the Open in Zuse link, once.
pub fn with_open_in_zuse(body: &str, url: &str) -> String {
    if body.contains(url) {
        return body.to_owned();
    }
    let link = format!("[Open in Zuse]({url})");
    let body = body.trim_end();
    if body.is_empty() {
        link
    } else {
        format!("{body}\n\n{link}")
    }
}

/// A prefix git accepts in a branch name: ASCII letters, digits, `-`, `_`,
/// `.` and inner `/`, at most 40. Every `/`-separated part has to stand as a
/// ref component: no `.` at either end, no `..`, no `.lock` ending. Anything
/// else is dropped.
pub fn normalize_prefix(raw: &str) -> String {
    let mut out = String::new();
    for c in raw.trim().chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/') {
            out.push(c);
        } else if c.is_whitespace() && !out.ends_with('-') {
            out.push('-');
        }
    }
    while out.contains("..") {
        out = out.replace("..", ".");
    }
    out.truncate(40);
    out.split('/')
        .map(|part| {
            let mut part = part.trim_matches(['.', '-']);
            while let Some(rest) = part.strip_suffix(".lock") {
                part = rest.trim_end_matches(['.', '-']);
            }
            part
        })
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("/")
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
        assert_eq!(normalize_prefix("team/sub"), "team/sub");
        assert_eq!(normalize_prefix("team/.hidden"), "team/hidden");
        assert_eq!(normalize_prefix("team.lock/sub"), "team/sub");
        assert_eq!(normalize_prefix("a.lock.lock/-/b."), "a/b");
        let long = format!("{}/x", "a".repeat(39));
        assert_eq!(normalize_prefix(&long), "a".repeat(39));
    }

    #[test]
    fn branch_joins_prefix() {
        let mut s = PullRequestSettings::default();
        assert_eq!(s.git_defaults().branch("quiet-aspen"), "zuse/quiet-aspen");
        s.branch_prefix = String::new();
        assert_eq!(s.git_defaults().branch("quiet-aspen"), "quiet-aspen");
    }

    #[test]
    fn agents_are_told_the_branch_prefix_and_how_pull_requests_open() {
        assert_eq!(
            GitDefaults::default().instructions(),
            "The user's Git settings: new branches start with `zuse/`; pull requests open ready for review."
        );
        let defaults = GitDefaults {
            branch_prefix: String::new(),
            open_as: PullRequestOpenAs::Draft,
            ..Default::default()
        };
        assert_eq!(
            defaults.instructions(),
            "The user's Git settings: new branches carry no prefix; pull requests open as drafts."
        );
    }

    #[test]
    fn a_pull_request_body_gets_one_open_in_zuse_link() {
        let url = open_in_zuse_url("ws_1").unwrap();
        let body = with_open_in_zuse("Fixes login.\n", &url);
        assert_eq!(
            body,
            "Fixes login.\n\n[Open in Zuse](https://code.zuse.sh/app/?cloud-chat=ws_1)"
        );
        assert_eq!(with_open_in_zuse(&body, &url), body);
        assert_eq!(open_in_zuse_url("a&b=c"), None);
        assert_eq!(open_in_zuse_url(""), None);
    }

    #[test]
    fn older_files_fill_defaults() {
        let s: PullRequestSettings = serde_json::from_str(r#"{"autoReview":true}"#).unwrap();
        assert!(s.auto_review && !s.act_on_bot_comments);
        assert_eq!(s.branch_prefix, "zuse");
        assert_eq!(s.commit_author, CommitAuthorMode::You);
        assert!(s.open_in_zuse_button);
        assert_eq!(s.human_feedback, EventAction::Wake);
        assert_eq!(s.review_bot_feedback, EventAction::Ignore);
        assert_eq!(s.merge_conflict_max_thread_age_days, 3);
    }

    #[test]
    fn bot_coauthor_name_formats_with_zuse_prefix() {
        assert_eq!(format_bot_coauthor_name(None), "Zuse");
        assert_eq!(format_bot_coauthor_name(Some("")), "Zuse");
        assert_eq!(format_bot_coauthor_name(Some("SEO Bot")), "Zuse SEO Bot");
        assert_eq!(
            format_bot_coauthor_name(Some("Slack Triage Bot")),
            "Zuse Slack Triage Bot"
        );
        assert_eq!(
            format_bot_coauthor_name(Some("Zuse SEO Bot")),
            "Zuse SEO Bot"
        );
    }

    #[test]
    fn policy_overrides_inherit_org_defaults() {
        let org = PullRequestPolicySettings {
            open_as: PullRequestOpenAs::Draft,
            open_in_zuse_button: false,
            human_feedback: EventAction::Context,
            ci_results: EventAction::Ignore,
            conflict_response: EventAction::Wake,
            merge_conflict_max_thread_age_days: 7,
            review_bot_feedback: EventAction::Wake,
            review_bots: vec![ReviewBotEntry {
                login: "coderabbitai[bot]".into(),
                seen_at: None,
            }],
        };
        let overrides = PullRequestPolicyOverrides {
            open_as: Some(PullRequestOpenAs::Ready),
            ..Default::default()
        };
        let resolved = overrides.resolve(Some(&org));
        assert_eq!(resolved.open_as, PullRequestOpenAs::Ready);
        assert!(!resolved.open_in_zuse_button);
        assert_eq!(resolved.human_feedback, EventAction::Context);
        assert_eq!(resolved.merge_conflict_max_thread_age_days, 7);
        assert!(resolved.bot_allowed("coderabbitai"));
        assert!(resolved.bot_allowed("CodeRabbitAI[bot]"));
        assert!(!resolved.bot_allowed("dependabot[bot]"));
    }
}
