//! Pull requests from forks. A maintainer may push to a fork's pull request
//! branch when its author allows edits from maintainers. The task's token is
//! narrowed to the base repository, and GitHub refuses it for the fork, so the
//! broker asks the server for a fork grant instead. The server checks that an
//! open pull request on the base repository comes from that fork and allows
//! edits before it hands out the user's token. GitHub remains the real
//! boundary: it accepts such pushes only on the pull request's head branch.
use super::*;

/// Line the broker adds to a refusal. The helper prints it to stderr (git
/// shows helper stderr) and never passes it to git.
pub(super) const MESSAGE_KEY: &str = "zuse-message=";

/// Why the broker will not hand over a token for a fork.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refusal {
    /// No open pull request on the base repository comes from the fork.
    NoPullRequest,
    /// The fork's pull request does not allow edits by maintainers.
    NotEditable,
    /// The user's GitHub connection needs to be renewed.
    Reconnect,
    /// The server could not check, or this server does not do fork grants.
    Unavailable,
}

impl Refusal {
    pub(super) fn from_error(error: &anyhow::Error) -> Self {
        match error
            .downcast_ref::<crate::authority::Failure>()
            .map(|failure| failure.code)
        {
            Some("github_fork_pull_request_missing") => Self::NoPullRequest,
            Some("github_fork_edits_not_allowed") => Self::NotEditable,
            Some("github_fork_reconnect_required") => Self::Reconnect,
            _ => Self::Unavailable,
        }
    }
}

/// What git receives when the broker will not hand over a token for `fork`:
/// `quit=1` stops git from prompting or trying other helpers.
pub(super) fn refusal(base: &str, fork: &str, reason: Refusal) -> Zeroizing<Vec<u8>> {
    let instead = format!(
        "push the fix to a branch on {base} instead (git push https://github.com/{base}.git HEAD:<new-branch>), then open a pull request or tell the user where the fix is"
    );
    let why = match reason {
        Refusal::NoPullRequest => {
            format!("no open pull request on {base} comes from {fork}. Check the remote, or {instead}")
        }
        Refusal::NotEditable => format!(
            "the pull request author hasn't allowed edits by maintainers. Ask them to tick \"Allow edits by maintainers\" on the pull request, or {instead}"
        ),
        Refusal::Reconnect => "GitHub needs to be reconnected. Ask the user to reconnect GitHub in Zuse settings, then push again".to_owned(),
        Refusal::Unavailable => format!(
            "could not check the open pull requests on {base}. Try again in a minute; if it keeps failing, {instead}"
        ),
    };
    Zeroizing::new(
        format!("quit=1\n{MESSAGE_KEY}Zuse can't push to {fork}: {why}.\n\n").into_bytes(),
    )
}

/// Split a broker answer into what git reads and a message for the user.
pub(super) fn split_message(response: &[u8]) -> (Zeroizing<Vec<u8>>, Option<String>) {
    let Ok(text) = std::str::from_utf8(response) else {
        return (Zeroizing::new(response.to_vec()), None);
    };
    let mut message = None;
    let mut forwarded = Zeroizing::new(String::with_capacity(text.len()));
    for line in text.split_inclusive('\n') {
        match line.strip_prefix(MESSAGE_KEY) {
            Some(value) => {
                message = Some(
                    value
                        .trim_end()
                        .chars()
                        .filter(|c| !c.is_control())
                        .collect(),
                )
            }
            None => forwarded.push_str(line),
        }
    }
    (Zeroizing::new(forwarded.as_bytes().to_vec()), message)
}
