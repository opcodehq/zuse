//! A commit message or pull request text written by a model (`WriteGitText`).
//! It is only text: nothing is committed, pushed or opened.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WriteGitText {
    pub chat_id: String,
    pub cwd: String,
    pub text: GitTextKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum GitTextKind {
    /// For the staged changes.
    CommitMessage,
    /// For the branch's commits since `base`.
    PullRequest {
        /// Empty for the repository's default branch.
        #[serde(default)]
        base: String,
        /// `owner/repo` when the pull request goes to another repository.
        #[serde(default)]
        base_repository: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitText {
    pub title: String,
    #[serde(default)]
    pub body: String,
}

impl GitText {
    /// As one commit message: the subject, a blank line, the body.
    pub fn commit_message(&self) -> String {
        format!("{}\n\n{}", self.title, self.body)
            .trim_end()
            .to_owned()
    }
}
