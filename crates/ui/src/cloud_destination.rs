//! Where a new chat runs, and when the composer offers Cloud. A subscribed
//! account with a connected repository always sees Cloud: on the chat's
//! repository when Cloud knows it, otherwise as a choice of the connected
//! repositories. Cloud that can't start yet stays listed with the reason
//! instead of vanishing. A new chat in a project backed by a Cloud
//! repository starts on Cloud.
use serde_json::Value;

use crate::settings::composer::NewChatDestination;

/// Where "New chat" in a sidebar project starts.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum NewChat {
    /// On Cloud with this repository, keeping the project's local checkout
    /// (if any) as the Local and Worktree alternative.
    Cloud {
        project: Value,
        local_space: Option<String>,
    },
    /// On the local checkout.
    Local(Option<String>),
}

/// A project backed by a Cloud repository starts its new chats on Cloud for
/// a subscriber; otherwise on its local checkout. A project that only exists
/// in Cloud always goes to Cloud (unsubscribed accounts land on Billing).
/// Someone who last headed a new chat to a computer keeps the checkout:
/// Cloud never overrides that pick.
pub(crate) fn new_chat(
    cloud_project: Option<&Value>,
    local_space: Option<&str>,
    subscribed: bool,
    remembered: Option<&NewChatDestination>,
) -> NewChat {
    let keeps_computer = matches!(remembered, Some(NewChatDestination::Computer));
    match (cloud_project, local_space) {
        (Some(_), Some(local)) if keeps_computer => NewChat::Local(Some(local.to_owned())),
        (Some(project), local) if subscribed || local.is_none() => NewChat::Cloud {
            project: project.clone(),
            local_space: local.map(str::to_owned),
        },
        (_, local) => NewChat::Local(local.map(str::to_owned)),
    }
}

/// The connected repository a local project's remote points at.
pub(crate) fn matching_project<'a>(local_repository: &str, rows: &'a [Value]) -> Option<&'a Value> {
    let local = normalize(local_repository);
    rows.iter().find(|row| {
        row["repositoryIdentity"]
            .as_str()
            .is_some_and(|identity| normalize(identity) == local)
    })
}

/// How the picker offers Cloud for the chat being written.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum CloudOffer {
    /// Not offered: local-only build, signed out, unsubscribed, or no
    /// repository connected to Cloud.
    Hidden,
    /// Cloud on this connected repository.
    Repository(Value),
    /// The chat's project lives on GitHub (`owner/repo`) but Cloud doesn't
    /// have it yet: picking Cloud connects it first.
    Connect(String),
    /// The chat has no repository Cloud knows: picking Cloud asks which
    /// connected repository to use.
    ChooseRepository,
    /// Listed but not startable yet, with why.
    Unavailable(String),
}

/// What the offer is decided from.
pub(crate) struct Facts<'a> {
    /// Subscribed, or the subscription read is still in flight.
    pub offers_cloud: bool,
    /// The repository already chosen for this chat.
    pub selected: Option<&'a Value>,
    /// The chat's local project remote, as `host/owner/repo`.
    pub local_repository: Option<&'a str>,
    /// The account's connected repositories.
    pub rows: &'a [Value],
    /// Whether new computers can start, else why not.
    pub ready: Result<(), &'a str>,
}

pub(crate) fn offer(facts: &Facts) -> CloudOffer {
    if !facts.offers_cloud {
        return CloudOffer::Hidden;
    }
    let destination = destination(facts.selected, facts.local_repository, facts.rows);
    let connect = facts.local_repository.and_then(github_repository);
    if destination.is_none() && connect.is_none() && !facts.rows.iter().any(launchable) {
        return CloudOffer::Hidden;
    }
    if let Err(reason) = facts.ready {
        return CloudOffer::Unavailable(reason.to_owned());
    }
    match (destination, connect) {
        (Some(row), _) => CloudOffer::Repository(row),
        (None, Some(repository)) => CloudOffer::Connect(repository),
        (None, None) => CloudOffer::ChooseRepository,
    }
}

/// A remote as `owner/repo`, when it lives on GitHub.
pub(crate) fn github_repository(remote: &str) -> Option<String> {
    normalize(remote)
        .strip_prefix("github.com/")
        .filter(|rest| rest.contains('/'))
        .map(str::to_owned)
}

/// The chat's Cloud repository: the one already chosen, else the connected
/// repository its local project's remote points at.
pub(crate) fn destination(
    selected: Option<&Value>,
    local_repository: Option<&str>,
    rows: &[Value],
) -> Option<Value> {
    if let Some(selected) = selected {
        return Some(selected.clone());
    }
    matching_project(local_repository?, rows).cloned()
}

/// A connected repository a new chat can start on.
pub(crate) fn launchable(row: &Value) -> bool {
    row["canCreate"] != false
}

/// One spelling for a repository: lowercase `host/owner/repo`, whether it
/// came as a URL, an SSH remote or with a `.git` suffix.
pub(crate) fn normalize(identity: &str) -> String {
    let mut value = identity.trim().to_ascii_lowercase();
    for scheme in ["https://", "http://", "ssh://", "git://"] {
        if let Some(rest) = value.strip_prefix(scheme) {
            value = rest.to_owned();
        }
    }
    if let Some(rest) = value.strip_prefix("git@") {
        value = rest.replacen(':', "/", 1);
    }
    if let Some((_, rest)) = value.split_once('@') {
        value = rest.to_owned();
    }
    let value = value.trim_end_matches('/');
    value.strip_suffix(".git").unwrap_or(value).to_owned()
}
