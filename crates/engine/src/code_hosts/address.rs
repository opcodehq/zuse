//! Host detection: Git remotes and change request links, read as text only.
use reqwest::Url;
use zuse_protocol::code_hosts::CodeHostKind;

use crate::source_control::{ChangeRequestError, validated_pull_request_url};

const AZURE: &str = "dev.azure.com";

/// Sites recognized without anyone adding them. Azure DevOps is recognized by
/// its paths instead, since each organization is a site of its own.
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
    ///
    /// An Azure DevOps address includes the organization, which is what a
    /// token there belongs to.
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

    /// `acme`, `dev.azure.com/acme`, the older `acme.visualstudio.com`, or the
    /// address of a collection on a company's own server.
    pub(super) fn parse_azure(text: &str) -> Result<Self, String> {
        let text = text.trim();
        let name_only = !text.is_empty()
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b));
        let site = if name_only && text != "localhost" {
            Self::parse(&format!("dev.azure.com/{text}"))
        } else {
            Self::parse(text)
        };
        let site = site.map_err(|error| {
            if error.starts_with("Enter") {
                "Enter your organization's address, such as dev.azure.com/acme.".into()
            } else {
                error
            }
        })?;
        if let Some(organization) = site.host().strip_suffix(".visualstudio.com") {
            return Self::parse(&format!("dev.azure.com/{organization}"));
        }
        if site.host() == AZURE && site.base().len() != 1 {
            return Err("Enter your organization's address, such as dev.azure.com/acme.".into());
        }
        Ok(site)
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

    /// Host and port.
    pub(super) fn authority(&self) -> String {
        let address = self.address();
        address.split('/').next().unwrap_or(address).to_owned()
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
            path = self.below_base(&path)?.to_vec();
        } else if kind == CodeHostKind::Azure {
            path = self.below_base(&path)?.to_vec();
        }
        self.named(kind, &path)
    }

    fn below_base<'a, 'b>(&self, path: &'b [&'a str]) -> Option<&'b [&'a str]> {
        let base = self.base();
        let (start, rest) = path.split_at_checked(base.len())?;
        base.iter()
            .zip(start)
            .all(|(a, b)| a.eq_ignore_ascii_case(b))
            .then_some(rest)
    }

    /// The repository at `path` below this site, in the form the API takes:
    /// Azure's `Project/_git/repo` is `Project/repo`.
    fn named(&self, kind: CodeHostKind, path: &[&str]) -> Option<String> {
        let path = match (kind, path) {
            (CodeHostKind::Azure, [project, "_git", name]) => vec![*project, *name],
            // A project whose repository has the same name.
            (CodeHostKind::Azure, ["_git", name]) => vec![*name, *name],
            (CodeHostKind::Azure, _) => return None,
            _ => path.to_vec(),
        };
        valid_repository(kind, &path).then(|| path.join("/"))
    }

    /// The repository of a `host/path` board identity.
    pub(super) fn board_repository(&self, kind: CodeHostKind, identity: &str) -> Option<String> {
        let path = below(self.address(), identity)?;
        valid_repository(kind, &segments(path)).then(|| path.to_owned())
    }

    /// Whether a canonical change request link is on this site.
    pub(super) fn contains(&self, url: &str) -> bool {
        below(self.web(), url).is_some()
    }
}

/// What follows `base/` in `text`. Hosts match names in any case.
fn below<'a>(base: &str, text: &'a str) -> Option<&'a str> {
    let (start, rest) = text.split_at_checked(base.len())?;
    start
        .eq_ignore_ascii_case(base)
        .then_some(rest)?
        .strip_prefix('/')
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
            .all(|b| b.is_ascii_alphanumeric() || b"-_.%".contains(&b))
}

/// Only Azure DevOps names contain spaces, which their addresses encode.
fn encoded(part: &str) -> bool {
    part.contains('%')
}

fn valid_repository(kind: CodeHostKind, path: &[&str]) -> bool {
    let depth = match kind {
        // Projects nest in groups.
        CodeHostKind::Gitlab => (2..=20).contains(&path.len()),
        _ => path.len() == 2,
    };
    depth
        && path
            .iter()
            .all(|part| valid_segment(part) && (kind == CodeHostKind::Azure || !encoded(part)))
}

/// `owner/name`, or a project nested in groups.
pub(crate) fn valid_source_repository(repository: &str) -> bool {
    let path = repository.split('/').collect::<Vec<_>>();
    valid_repository(CodeHostKind::Gitlab, &path) || valid_repository(CodeHostKind::Azure, &path)
}

/// One address for the several an Azure DevOps repository has: its SSH clone
/// address and the older `acme.visualstudio.com` name neither its web address.
fn azure_path(host: &str, path: &[&str]) -> Option<Vec<String>> {
    let own = |path: &[&str]| -> Vec<String> { path.iter().map(|p| (*p).to_owned()).collect() };
    let path = match (host, path) {
        (
            "ssh.dev.azure.com" | "vs-ssh.visualstudio.com",
            ["v3", organization, project, repository],
        ) => own(&[*organization, *project, "_git", *repository]),
        // The board's identity leaves the marker out.
        (AZURE, [organization, project, repository]) if *project != "_git" => {
            own(&[*organization, *project, "_git", *repository])
        }
        (AZURE, path) => own(path),
        (host, path) => {
            let organization = host.strip_suffix(".visualstudio.com")?;
            let path = match path {
                [first, rest @ ..] if first.eq_ignore_ascii_case("DefaultCollection") => rest,
                path => path,
            };
            let mut found = own(path);
            found.insert(0, organization.to_owned());
            found
        }
    };
    Some(path)
}

/// Where `_git` puts the site and the repository of an Azure DevOps path.
fn azure_base<'a, 'b>(path: &'b [&'a str]) -> Option<&'b [&'a str]> {
    match path.iter().position(|part| *part == "_git")? {
        0 => None,
        // `organization/_git/repo`, whose project has the repository's name.
        1 => Some(&path[..1]),
        at => Some(&path[..at - 1]),
    }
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
        let mut host = host.to_ascii_lowercase();
        if let Some(path) = azure_path(&host, &segments(&path)) {
            return (path.len() >= 3).then_some(Self {
                host: AZURE.into(),
                http: Some("https".into()),
                port: None,
                path,
            });
        }
        let mut path: Vec<String> = segments(&path).into_iter().map(str::to_owned).collect();
        // Azure takes a name as it is written.
        if !path.iter().any(|part| part == "_git")
            && let Some(last) = path.last_mut()
            && let Some(name) = last.strip_suffix(".git")
        {
            *last = name.to_owned();
        }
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

    /// Where its pages most likely are.
    fn origin(&self) -> String {
        match (&self.http, self.port) {
            (Some(scheme), Some(port)) => format!("{scheme}://{}:{port}", self.host),
            (Some(scheme), None) => format!("{scheme}://{}", self.host),
            _ => format!("https://{}", self.host),
        }
    }

    pub(super) fn site(&self) -> Option<Site> {
        Site::parse(&self.origin()).ok()
    }
}

/// Which host a remote looks like, by its name: the public sites, and servers
/// named after their software (`gitlab.acme.dev`).
pub(super) fn recognize(remote: &Remote) -> Option<(CodeHostKind, Site)> {
    let origin = remote.origin();
    let path: Vec<&str> = remote.path.iter().map(String::as_str).collect();
    // Only Azure DevOps has this in its addresses, on any server.
    if let Some(base) = azure_base(&path) {
        let site = Site::parse(&format!("{origin}/{}", base.join("/"))).ok()?;
        site.repository(CodeHostKind::Azure, remote)?;
        return Some((CodeHostKind::Azure, site));
    }
    let labelled = |label: &str| remote.host.split('.').any(|part| part == label);
    let kind = PUBLIC
        .iter()
        .find(|(_, host)| *host == remote.host)
        .map(|(kind, _)| *kind)
        .or_else(|| labelled("gitlab").then_some(CodeHostKind::Gitlab))
        .or_else(|| (labelled("gitea") || labelled("forgejo")).then_some(CodeHostKind::Gitea))?;
    let site = Site::parse(&origin).ok()?;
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
        CodeHostKind::Azure => "/pullrequest/",
    }
}

pub(super) fn link(kind: CodeHostKind, site: &Site, target: &Target) -> String {
    let repository = match target.repository.split_once('/') {
        Some((project, name)) if kind == CodeHostKind::Azure => format!("{project}/_git/{name}"),
        _ => target.repository.clone(),
    };
    format!(
        "{}/{repository}{}{}",
        site.web(),
        marker(kind),
        target.number
    )
}

pub(super) fn target(kind: CodeHostKind, site: &Site, url: &str) -> Option<Target> {
    let (repository, number) = below(site.web(), url)?.split_once(marker(kind))?;
    let number = number.parse().ok().filter(|number| *number > 0)?;
    Some(Target {
        repository: site.named(kind, &segments(repository))?,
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
    let mut parts: Vec<String> = parts.into_iter().map(str::to_owned).collect();
    if parts.len() < 2
        || !parts
            .iter()
            .all(|part| valid_segment(part) && (kind == CodeHostKind::Azure || !encoded(part)))
    {
        return None;
    }
    let number: u64 = number.parse().ok().filter(|number| *number > 0)?;
    let mut url = url.clone();
    if kind == CodeHostKind::Azure {
        let path: Vec<&str> = parts.iter().map(String::as_str).collect();
        if let Some(path) = azure_path(url.host_str()?, &path) {
            url.set_host(Some(AZURE)).ok()?;
            parts = path;
        }
        if let [.., before, marker, name] = parts.as_slice()
            && marker == "_git"
            && parts.len() == 3
            && url.host_str() == Some(AZURE)
        {
            // Written in full, so one request has one link.
            parts = vec![before.clone(), name.clone(), "_git".into(), name.clone()];
        }
    }
    url.set_query(None);
    url.set_fragment(None);
    url.set_path(&format!("/{}{}{number}", parts.join("/"), marker(kind)));
    Some((kind, url.to_string()))
}

/// The site of a link: scheme, host and port, and Azure's organization.
pub(super) fn web_of(url: &str) -> Option<Site> {
    let mut url = Url::parse(url).ok()?;
    let path = url.path().to_owned();
    let base = azure_base(&segments(&path)).map_or(String::new(), |base| base.join("/"));
    url.set_path(&base);
    Site::parse(url.as_str()).ok()
}

/// A change request link on any host, in the one form the engine stores.
pub(crate) fn validated_url(raw: &str) -> Result<String, ChangeRequestError> {
    validated_pull_request_url(raw).or_else(|error| canonical(raw).map(|(_, url)| url).ok_or(error))
}
