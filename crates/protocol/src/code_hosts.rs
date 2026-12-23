//! The services a computer reads and opens pull requests on. The engine owns
//! detection, sign-in and requests; clients show what these types say and hide
//! what a host doesn't offer.
use serde::{Deserialize, Serialize};

use crate::ChangeRequestMergeMethod;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CodeHostKind {
    #[default]
    Github,
    Gitlab,
    Bitbucket,
    /// Gitea and Forgejo, which share one API.
    Gitea,
    /// Azure DevOps Services and Server.
    Azure,
}

impl CodeHostKind {
    pub const ALL: [Self; 5] = [
        Self::Github,
        Self::Gitlab,
        Self::Bitbucket,
        Self::Gitea,
        Self::Azure,
    ];

    /// The `provider` value of change request summaries and list items.
    pub fn id(self) -> &'static str {
        match self {
            Self::Github => "github",
            Self::Gitlab => "gitlab",
            Self::Bitbucket => "bitbucket",
            Self::Gitea => "gitea",
            Self::Azure => "azure",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.id() == id)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Github => "GitHub",
            Self::Gitlab => "GitLab",
            Self::Bitbucket => "Bitbucket",
            Self::Gitea => "Gitea",
            Self::Azure => "Azure DevOps",
        }
    }

    /// What to call the server at `host`: an address can say that it is
    /// Forgejo, which shares Gitea's API.
    pub fn name_at(self, host: &str) -> &'static str {
        if self == Self::Gitea && (host == "codeberg.org" || host.contains("forgejo")) {
            "Forgejo"
        } else {
            self.name()
        }
    }

    /// Which host a change request link belongs to, from its shape alone:
    /// each host's path is its own. Says nothing about whether this computer
    /// is signed in there.
    pub fn of_url(url: &str) -> Option<Self> {
        let url = url::Url::parse(url).ok()?;
        let parts: Vec<_> = url.path().trim_matches('/').split('/').collect();
        let [.., marker, _number] = parts.as_slice() else {
            return None;
        };
        match *marker {
            "pull" if url.host_str() == Some("github.com") => Some(Self::Github),
            "merge_requests" if parts.len() >= 5 && parts[parts.len() - 3] == "-" => {
                Some(Self::Gitlab)
            }
            "pullrequest" if parts.len() >= 4 && parts[parts.len() - 4] == "_git" => {
                Some(Self::Azure)
            }
            "pull-requests" => Some(Self::Bitbucket),
            "pulls" => Some(Self::Gitea),
            _ => None,
        }
    }

    pub fn info(self) -> CodeHostInfo {
        use ChangeRequestMergeMethod::{Merge, Rebase, Squash};
        let gitlab = self == Self::Gitlab;
        CodeHostInfo {
            kind: self,
            name: self.name().into(),
            noun: if gitlab {
                "merge request"
            } else {
                "pull request"
            }
            .into(),
            abbreviation: if gitlab { "MR" } else { "PR" }.into(),
            // On Azure DevOps `#12` is a work item.
            prefix: match self {
                Self::Gitlab | Self::Azure => "!",
                _ => "#",
            }
            .into(),
            // What the host has. A request's own `host` narrows this to what
            // its repository allows, where the host says so.
            merge_methods: vec![Squash, Merge, Rebase],
            auto_merge: self != Self::Bitbucket,
            reopen: self != Self::Bitbucket,
            chat_links: self == Self::Github,
        }
    }
}

/// How to name a host and which actions to offer there.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CodeHostInfo {
    pub kind: CodeHostKind,
    pub name: String,
    /// "pull request" or "merge request".
    pub noun: String,
    /// "PR" or "MR".
    pub abbreviation: String,
    /// What precedes a number: `#12`, or `!12` on GitLab.
    pub prefix: String,
    pub merge_methods: Vec<ChangeRequestMergeMethod>,
    pub auto_merge: bool,
    /// Whether a closed request can be opened again.
    pub reopen: bool,
    /// Whether activity can be delivered to a linked chat, and Zuse Review
    /// can post there.
    pub chat_links: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CodeHostSource {
    /// A token entered in Settings.
    #[default]
    Token,
    /// The host's own command-line tool, signed in on this computer.
    Cli,
}

/// A host this computer can use. Never carries the credential.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CodeHostConnection {
    pub id: String,
    pub kind: CodeHostKind,
    pub name: String,
    /// The address without its scheme, such as `gitlab.com`.
    pub address: String,
    pub account: Option<String>,
    pub source: CodeHostSource,
    /// The command-line tool a `Cli` sign-in belongs to, such as `glab`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// Why the saved sign-in stopped working.
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CodeHosts {
    pub connections: Vec<CodeHostConnection>,
}

/// `ConnectCodeHost`: checks the token with the host, then saves it.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectCodeHost {
    pub kind: CodeHostKind,
    /// Empty for the host's own site.
    #[serde(default)]
    pub address: String,
    /// The Atlassian account email of a Bitbucket API token. Empty for
    /// Bitbucket access tokens and every other host.
    #[serde(default)]
    pub username: String,
    pub token: String,
}

impl std::fmt::Debug for ConnectCodeHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectCodeHost")
            .field("kind", &self.kind)
            .field("address", &self.address)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_names_its_host_by_shape() {
        for (url, kind) in [
            ("https://github.com/a/b/pull/1", Some(CodeHostKind::Github)),
            (
                "https://git.acme.dev/a/b/c/-/merge_requests/4",
                Some(CodeHostKind::Gitlab),
            ),
            (
                "https://bitbucket.org/a/b/pull-requests/4",
                Some(CodeHostKind::Bitbucket),
            ),
            (
                "https://codeberg.org/a/b/pulls/4",
                Some(CodeHostKind::Gitea),
            ),
            (
                "https://dev.azure.com/acme/Shop/_git/web/pullrequest/4",
                Some(CodeHostKind::Azure),
            ),
            ("https://example.com/a/b/pullrequest/1", None),
            ("https://example.com/a/b/pull/1", None),
            ("https://git.acme.dev/a/b/-/issues/4", None),
            ("https://github.com", None),
        ] {
            assert_eq!(CodeHostKind::of_url(url), kind, "{url}");
        }
    }

    #[test]
    fn a_connect_request_never_prints_its_token() {
        let request: ConnectCodeHost = serde_json::from_value(serde_json::json!({
            "kind": "gitlab", "token": "glpat-secret", "username": "me@acme.dev"
        }))
        .unwrap();
        let text = format!("{request:?}");
        assert!(!text.contains("glpat-secret"));
        assert!(!text.contains("me@acme.dev"));
    }
}
