//! Host detection: Git remotes and change request links, read as text only.
use reqwest::Url;
use zuse_protocol::code_hosts::CodeHostKind;

use crate::source_control::{ChangeRequestError, validated_pull_request_url};

/// Sites recognized without anyone adding them.
const PUBLIC: [(CodeHostKind, &str); 4] = [
    (CodeHostKind::Gitlab, "gitlab.com"),
    (CodeHostKind::Bitbucket, "bitbucket.org"),
    (CodeHostKind::Gitea, "codeberg.org"),
    (CodeHostKind::Gitea, "gitea.com"),
];

/// Where a host's pages are: scheme, host, port and, for a server installed
/// below one, a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Site(Url);

impl Site {
    /// What a person typed or a file holds: `gitlab.acme.dev`, or a full
    /// address. Plain HTTP would expose the token, so it is only for this
    /// computer and private networks.
    pub(super) fn parse(text: &str) -> Result<Self, String> {
        let invalid = || "Enter the server's address, such as gitlab.example.com.".to_owned();
        let text = text.trim().trim_end_matches('/');
        let text = if text.contains("://") {
            text.to_owned()
        } else {
            format!("https://{text}")
        };
        let url = Url::parse(&text).map_err(|_| invalid())?;
        if !matches!(url.scheme(), "http" | "https")
            || url.host_str().is_none_or(str::is_empty)
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(invalid());
        }
        if url.scheme() == "http" && !private(&url) {
            return Err("Use an https address, so the token isn't sent in the clear.".into());
        }
        Ok(Self(url))
    }

    pub(super) fn public(kind: CodeHostKind) -> Option<Self> {
        let (_, host) = PUBLIC.iter().find(|(public, _)| *public == kind)?;
        Self::parse(host).ok()
    }

    /// Without a trailing slash.
    pub(super) fn web(&self) -> &str {
        self.0.as_str().trim_end_matches('/')
    }

    /// As shown to people: no scheme.
    pub(super) fn address(&self) -> &str {
        self.web().split_once("://").map_or("", |(_, rest)| rest)
    }

    pub(super) fn host(&self) -> &str {
        self.0.host_str().unwrap_or_default()
    }

    fn base(&self) -> Vec<&str> {
        segments(self.0.path())
    }

    /// The repository a remote names on this site.
    pub(super) fn repository(&self, kind: CodeHostKind, remote: &Remote) -> Option<String> {
        if !self.host().eq_ignore_ascii_case(&remote.host) {
            return None;
        }
        let mut path: Vec<&str> = remote.path.iter().map(String::as_str).collect();
        if let Some(scheme) = &remote.http {
            if scheme != self.0.scheme() || remote.port != self.0.port() {
                return None;
            }
            // An SSH remote names the repository without the install path.
            path = path.strip_prefix(self.base().as_slice())?.to_vec();
        }
        valid_repository(kind, &path).then(|| path.join("/"))
    }

    /// Whether a canonical change request link is on this site.
    pub(super) fn contains(&self, url: &str) -> bool {
        url.strip_prefix(self.web())
            .is_some_and(|rest| rest.starts_with('/'))
    }
}

/// Loopback and private addresses, and names that only resolve locally.
fn private(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(name)) => {
            name == "localhost" || name.ends_with(".localhost") || name.ends_with(".local")
        }
        Some(url::Host::Ipv4(ip)) => ip.is_loopback() || ip.is_private(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback() || ip.is_unique_local(),
        None => false,
    }
}

fn segments(path: &str) -> Vec<&str> {
    path.split('/').filter(|part| !part.is_empty()).collect()
}

fn valid_segment(part: &str) -> bool {
    !part.is_empty()
        && !matches!(part, "." | "..")
        && !part.starts_with('-')
        && part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

fn valid_repository(kind: CodeHostKind, path: &[&str]) -> bool {
    let depth = match kind {
        // Projects nest in groups.
        CodeHostKind::Gitlab => (2..=20).contains(&path.len()),
        _ => path.len() == 2,
    };
    depth && path.iter().all(|part| valid_segment(part))
}

/// `owner/name`, or a project nested in groups.
pub(crate) fn valid_source_repository(repository: &str) -> bool {
    valid_repository(
        CodeHostKind::Gitlab,
        &repository.split('/').collect::<Vec<_>>(),
    )
}

/// A Git remote's parts. Nothing here has been contacted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Remote {
    pub(super) host: String,
    /// The scheme of an HTTP remote; `None` for SSH, whose port says nothing
    /// about the web address.
    http: Option<String>,
    port: Option<u16>,
    pub(super) path: Vec<String>,
}

impl Remote {
    pub(super) fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.is_empty() || text.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return None;
        }
        let (host, http, port, path) = if text.contains("://") {
            let url = Url::parse(text).ok()?;
            let http = match url.scheme() {
                "http" | "https" => Some(url.scheme().to_owned()),
                "ssh" => None,
                _ => return None,
            };
            let port = http.as_ref().and(url.port());
            (
                url.host_str()?.to_owned(),
                http,
                port,
                url.path().to_owned(),
            )
        } else {
            let (authority, path) = text.split_once(':')?;
            if authority.contains('/') {
                return None;
            }
            let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
            (host.to_owned(), None, None, path.to_owned())
        };
        let mut path: Vec<String> = segments(&path).into_iter().map(str::to_owned).collect();
        if let Some(last) = path.last_mut()
            && let Some(name) = last.strip_suffix(".git")
        {
            *last = name.to_owned();
        }
        let mut host = host.to_ascii_lowercase();
        // GitLab's SSH service on the HTTPS port.
        if host == "altssh.gitlab.com" {
            host = "gitlab.com".into();
        }
        (!host.is_empty() && path.len() >= 2).then_some(Self {
            host,
            http,
            port,
            path,
        })
    }
}

/// Which host a remote looks like, by its name: the public sites, and servers
/// named after their software (`gitlab.acme.dev`).
pub(super) fn recognize(remote: &Remote) -> Option<(CodeHostKind, Site)> {
    let labelled = |label: &str| remote.host.split('.').any(|part| part == label);
    let kind = PUBLIC
        .iter()
        .find(|(_, host)| *host == remote.host)
        .map(|(kind, _)| *kind)
        .or_else(|| labelled("gitlab").then_some(CodeHostKind::Gitlab))
        .or_else(|| (labelled("gitea") || labelled("forgejo")).then_some(CodeHostKind::Gitea))?;
    let site = Site::parse(&match (&remote.http, remote.port) {
        (Some(scheme), Some(port)) => format!("{scheme}://{}:{port}", remote.host),
        (Some(scheme), None) => format!("{scheme}://{}", remote.host),
        _ => remote.host.clone(),
    })
    .ok()?;
    let path: Vec<&str> = remote.path.iter().map(String::as_str).collect();
    valid_repository(kind, &path).then_some((kind, site))
}

/// A remote's identity for cache keys, for paths GitHub's parser refuses.
pub(crate) fn remote_key(remote_url: &str) -> String {
    Remote::parse(remote_url).map_or_else(String::new, |remote| {
        format!("{}/{}", remote.host, remote.path.join("/")).to_ascii_lowercase()
    })
}

/// A change request on one site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Target {
    pub(super) repository: String,
    pub(super) number: u64,
}

fn marker(kind: CodeHostKind) -> &'static str {
    match kind {
        CodeHostKind::Github => "/pull/",
        CodeHostKind::Gitlab => "/-/merge_requests/",
        CodeHostKind::Bitbucket => "/pull-requests/",
        CodeHostKind::Gitea => "/pulls/",
    }
}

pub(super) fn link(kind: CodeHostKind, site: &Site, target: &Target) -> String {
    format!(
        "{}/{}{}{}",
        site.web(),
        target.repository,
        marker(kind),
        target.number
    )
}

pub(super) fn target(kind: CodeHostKind, site: &Site, url: &str) -> Option<Target> {
    let rest = url.strip_prefix(site.web())?.strip_prefix('/')?;
    let (repository, number) = rest.split_once(marker(kind))?;
    let number = number.parse().ok().filter(|number| *number > 0)?;
    valid_repository(kind, &segments(repository)).then(|| Target {
        repository: repository.to_owned(),
        number,
    })
}

/// A change request link on a host other than GitHub, without its query and
/// fragment. The host is judged by the link's shape, not by its address.
pub(super) fn canonical(raw: &str) -> Option<(CodeHostKind, String)> {
    let url = Url::parse(raw).ok()?;
    let kind = CodeHostKind::of_url(raw).filter(|kind| *kind != CodeHostKind::Github)?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.host_str() == Some("github.com")
    {
        return None;
    }
    let (repository, number) = url.path().trim_end_matches('/').split_once(marker(kind))?;
    // A server may be installed below a path, so depth is checked later.
    let parts = segments(repository);
    if parts.len() < 2 || !parts.iter().all(|part| valid_segment(part)) {
        return None;
    }
    let number: u64 = number.parse().ok().filter(|number| *number > 0)?;
    let mut url = url.clone();
    url.set_query(None);
    url.set_fragment(None);
    url.set_path(&format!("/{}{}{number}", parts.join("/"), marker(kind)));
    Some((kind, url.to_string()))
}

/// Scheme, host and port of a link, as a site.
pub(super) fn web_of(url: &str) -> Option<Site> {
    let mut url = Url::parse(url).ok()?;
    url.set_path("");
    Site::parse(url.as_str()).ok()
}

/// A change request link on any host, in the one form the engine stores.
pub(crate) fn validated_url(raw: &str) -> Result<String, ChangeRequestError> {
    validated_pull_request_url(raw).or_else(|error| canonical(raw).map(|(_, url)| url).ok_or(error))
}
