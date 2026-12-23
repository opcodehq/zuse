//! How pull request surfaces name the host a request lives on, and which
//! actions they offer there. The engine sends this with the details; before
//! those arrive the link's shape names the host.
use std::borrow::Cow;

use zuse_protocol::ChangeRequestDetail;
use zuse_protocol::code_hosts::{CodeHostInfo, CodeHostKind};
use zuse_rpc::RpcError;

pub(crate) fn kind_of(url: &str) -> CodeHostKind {
    CodeHostKind::of_url(url).unwrap_or_default()
}

/// The host as its details describe it, narrowed to what the repository allows.
pub(crate) fn info(detail: Option<&ChangeRequestDetail>, url: &str) -> CodeHostInfo {
    detail
        .and_then(|detail| detail.host.clone())
        .unwrap_or_else(|| {
            let kind = kind_of(url);
            let address = url::Url::parse(url).ok();
            let host = address.as_ref().and_then(|url| url.host_str());
            CodeHostInfo {
                name: kind.name_at(host.unwrap_or_default()).into(),
                ..kind.info()
            }
        })
}

/// `#12`, or `!12` where the host writes it that way.
pub(crate) fn number(url: &str, number: impl std::fmt::Display) -> String {
    format!("{}{number}", kind_of(url).info().prefix)
}

pub(crate) fn open_on(host: &CodeHostInfo) -> String {
    format!("Open on {}", host.name)
}

/// "Merge request" at the start of a sentence.
pub(crate) fn capitalized(noun: &str) -> String {
    let mut chars = noun.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// The picture to draw for an account: a login only names a GitHub account
/// on GitHub, so elsewhere its initial stands in.
pub(crate) fn face(url: &str, avatar: Option<String>) -> Option<String> {
    match kind_of(url) {
        CodeHostKind::Github => avatar,
        _ => Some(String::new()),
    }
}

/// What went wrong with a request about `url`. Hosts other than GitHub are
/// read by the engine itself, which words their failures for the reader.
pub(crate) fn failure(url: &str, error: &RpcError) -> Cow<'static, str> {
    match error {
        RpcError::Failed(message) if kind_of(url) != CodeHostKind::Github => message.clone().into(),
        error => crate::pull_request_detail::failure_reason(error).into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GITLAB: &str = "https://gitlab.com/a/b/-/merge_requests/4";
    const GITHUB: &str = "https://github.com/a/b/pull/4";

    #[test]
    fn a_request_is_named_the_way_its_host_does() {
        assert_eq!(number(GITLAB, 4), "!4");
        assert_eq!(number(GITHUB, 4), "#4");
        assert_eq!(open_on(&info(None, GITLAB)), "Open on GitLab");
        let codeberg = "https://codeberg.org/a/b/pulls/4";
        assert_eq!(open_on(&info(None, codeberg)), "Open on Forgejo");
        assert_eq!(capitalized(&info(None, GITLAB).noun), "Merge request");
    }

    #[test]
    fn only_a_hosts_own_words_are_repeated() {
        let error = RpcError::Failed("GitLab refused this sign-in.".into());
        assert_eq!(failure(GITLAB, &error), "GitLab refused this sign-in.");
        assert!(!failure(GITHUB, &error).contains("GitLab"));
    }

    #[test]
    fn another_hosts_account_never_shows_a_github_picture() {
        assert_eq!(face(GITLAB, None).as_deref(), Some(""));
        assert_eq!(face(GITHUB, None), None);
    }
}
