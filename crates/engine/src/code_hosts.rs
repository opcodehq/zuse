//! The code hosts behind the pull request features.
//!
//! [`CodeHost`] is the one interface those features use. GitHub implements it
//! through its existing client ([`github`]). Every other host is a [`HostApi`]
//! (requests and response mapping only) wrapped by [`Hosted`], which adds the
//! caching, polling and wording they share.
//!
//! A host is recognized from a remote or link by its address: the public sites,
//! servers added in Settings, and servers a host's own command-line tool is
//! signed in to. A credential is only ever sent to the address it belongs to.
mod address;
mod azure;
mod bitbucket;
mod connections;
mod gitea;
mod github;
mod gitlab;
mod hosted;
mod http;
#[cfg(test)]
mod tests;

pub(crate) use address::{remote_key, valid_source_repository, validated_url};
pub(crate) use hosted::Hosted;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use async_trait::async_trait;
use zuse_protocol::code_hosts::{CodeHostInfo, CodeHostKind};
use zuse_protocol::git_workspace::SourceControlFrame;
use zuse_protocol::{
    ChangeRequestComment, ChangeRequestDetail, ChangeRequestFilter, ChangeRequestPage,
    ChangeRequestReviewThread, ChangeRequestSummary, ChangeRequestUpdate,
};

use crate::source_control::{
    ChangeRequestError, CheckoutSourceContext, GitHubCli, GitHubCommandLauncher, NewPullRequest,
};

type Result<T> = std::result::Result<T, ChangeRequestError>;
type Watch = tokio::sync::watch::Receiver<SourceControlFrame>;

/// What the pull request features ask of a host. `url` is a change request's
/// link; every method refuses one that belongs to another host.
#[async_trait]
pub(crate) trait CodeHost: Send + Sync {
    fn kind(&self) -> CodeHostKind;

    /// Everything but inline threads where they cost another read.
    async fn summary(&self, url: &str, refresh: bool) -> Result<serde_json::Value>;
    /// `head` and `base` name the revision the caller already knows about, so
    /// it never gets an older answer.
    async fn detail(
        &self,
        url: &str,
        refresh: bool,
        head: Option<&str>,
        base: Option<&str>,
    ) -> Result<serde_json::Value>;
    async fn diff(
        &self,
        url: &str,
        refresh: bool,
        head: Option<&str>,
        base: Option<&str>,
    ) -> Result<serde_json::Value>;
    async fn commit_diff(&self, url: &str, oid: &str, refresh: bool) -> Result<serde_json::Value>;
    async fn watch(&self, url: &str) -> Result<Watch>;
    async fn comment(&self, url: &str, body: &str) -> Result<ChangeRequestComment>;
    /// `Some` carries the host's own reason for refusing.
    async fn update(
        &self,
        url: &str,
        update: ChangeRequestUpdate,
        head: Option<&str>,
    ) -> Result<Option<String>>;
    async fn list_page(
        &self,
        repository: &str,
        filter: ChangeRequestFilter,
        after: Option<&str>,
        refresh: bool,
        cached: bool,
    ) -> Result<ChangeRequestPage>;
    async fn find_for_branch(
        &self,
        source: &CheckoutSourceContext,
    ) -> Result<Option<ChangeRequestSummary>>;
    /// The new request's link, or the host's own reason for refusing.
    async fn create(
        &self,
        request: NewPullRequest<'_>,
    ) -> Result<std::result::Result<String, String>>;

    // What the watch needs beyond the above.
    async fn fresh_summary(&self, url: &str) -> Result<ChangeRequestDetail>;
    async fn review_threads(&self, url: &str) -> Result<Vec<ChangeRequestReviewThread>>;
    async fn failure_logs(&self, detail: &ChangeRequestDetail) -> Result<String>;

    /// `error` in words for a person, naming this host.
    fn describe(&self, error: ChangeRequestError) -> String;
}

/// Every host but GitHub: their sign-ins on this computer, and the caches and
/// watches their reads share. One per data directory.
#[derive(Clone)]
pub(crate) struct CodeHosts {
    inner: Arc<Inner>,
}

struct Inner {
    connections: connections::Connections,
    client: reqwest::Client,
    shared: hosted::Shared,
}

impl CodeHosts {
    pub(crate) fn shared(data_dir: &Path) -> Self {
        static OPEN: Mutex<Option<HashMap<PathBuf, Weak<Inner>>>> = Mutex::new(None);
        let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
        let open = open.get_or_insert_with(HashMap::new);
        if let Some(inner) = open.get(data_dir).and_then(Weak::upgrade) {
            return Self { inner };
        }
        let hosts = Self::open(connections::Connections::new(data_dir));
        open.retain(|_, inner| inner.strong_count() > 0);
        open.insert(data_dir.to_owned(), Arc::downgrade(&hosts.inner));
        hosts
    }

    /// A managed computer must not borrow a person's local CLI login.
    pub(crate) fn set_launcher(&self, launcher: GitHubCommandLauncher) {
        self.inner.connections.set_launcher(launcher);
    }

    fn open(connections: connections::Connections) -> Self {
        Self {
            inner: Arc::new(Inner {
                connections,
                client: http::client(),
                shared: Default::default(),
            }),
        }
    }

    /// The host a change request link belongs to.
    pub(crate) async fn for_url(
        &self,
        github: &GitHubCli,
        url: &str,
    ) -> std::result::Result<Arc<dyn CodeHost>, Unavailable> {
        if crate::source_control::validated_pull_request_url(url).is_ok() {
            return Ok(Arc::new(github.clone()));
        }
        Ok(Arc::new(self.hosted_url(url).await?))
    }

    pub(crate) async fn hosted_url(&self, url: &str) -> std::result::Result<Hosted, Unavailable> {
        let unsupported = Unavailable {
            name: "This host",
            error: ChangeRequestError::UnsupportedRepository,
        };
        let (kind, url) = address::canonical(url).ok_or(unsupported)?;
        let web = address::web_of(&url).ok_or(unsupported)?;
        let not_connected = Unavailable {
            name: kind.name_at(web.host()),
            error: ChangeRequestError::NotConnected,
        };
        let connection = self
            .inner
            .connections
            .for_link(kind, &url, &web)
            .await
            .ok_or(not_connected)?;
        Ok(Hosted::new(self, connection))
    }

    /// The host serving a Git remote, with the repository's path there. `None`
    /// for GitHub and for remotes nothing here recognizes.
    pub(crate) async fn for_remote(
        &self,
        remote_url: &str,
    ) -> Option<std::result::Result<(Hosted, String), Unavailable>> {
        let remote = address::Remote::parse(remote_url)?;
        if remote.host == "github.com" {
            return None;
        }
        if let Some((connection, repository)) = self.inner.connections.for_remote(&remote).await {
            return Some(Ok((Hosted::new(self, connection), repository)));
        }
        let (kind, site) = address::recognize(&remote)?;
        Some(Err(Unavailable {
            name: kind.name_at(site.host()),
            error: ChangeRequestError::NotConnected,
        }))
    }

    /// `host/path` for the board, which tells it apart from GitHub's
    /// `owner/name`.
    pub(crate) async fn board_repository(&self, remote_url: &str) -> Option<String> {
        let remote = address::Remote::parse(remote_url)?;
        if remote.host == "github.com" {
            return None;
        }
        if let Some((connection, repository)) = self.inner.connections.for_remote(&remote).await {
            return Some(format!("{}/{repository}", connection.address()));
        }
        let (_, site) = address::recognize(&remote)?;
        Some(format!("{}/{}", site.address(), remote.path.join("/")))
    }

    pub(crate) async fn for_repository(
        &self,
        repository: &str,
    ) -> Option<std::result::Result<(Hosted, String), Unavailable>> {
        // GitHub's `owner/name` has two parts; an address comes before them.
        if repository.split('/').count() < 3 {
            return None;
        }
        if let Some((connection, repository)) = self.inner.connections.for_board(repository) {
            return Some(Ok((Hosted::new(self, connection), repository)));
        }
        // Loopback and private servers are the only ones reached over HTTP.
        for scheme in ["https", "http"] {
            let url = format!("{scheme}://{repository}");
            if let Some(Ok(found)) = self.for_remote(&url).await {
                return Some(Ok(found));
            }
        }
        self.for_remote(&format!("https://{repository}")).await
    }

    /// The words and actions for a checkout's remote. Reads nothing but what
    /// is already known, so a Git status never waits for a host.
    pub(crate) fn info_for_remote(&self, remote_url: &str) -> Option<CodeHostInfo> {
        let remote = address::Remote::parse(remote_url)?;
        if remote.host == "github.com" {
            return None;
        }
        self.inner
            .connections
            .known(&remote)
            .map(|connection| connection.info())
            .or_else(|| {
                let (kind, site) = address::recognize(&remote)?;
                Some(CodeHostInfo {
                    name: kind.name_at(site.host()).into(),
                    ..kind.info()
                })
            })
    }

    /// Changes whenever a saved sign-in does. Never contains a credential.
    pub(crate) fn scope(&self) -> String {
        self.inner.connections.scope()
    }

    pub(crate) fn invalidate_watches(&self) {
        self.inner.shared.refresh.invalidate("pr:");
    }

    pub(crate) async fn connections(
        &self,
        github: &GitHubCli,
    ) -> zuse_protocol::code_hosts::CodeHosts {
        let mut connections = Vec::from_iter(github::connection(github).await);
        connections.extend(self.inner.connections.list(self).await);
        zuse_protocol::code_hosts::CodeHosts { connections }
    }

    /// Checks the token with the host first; nothing is saved when it fails.
    pub(crate) async fn connect(
        &self,
        request: zuse_protocol::code_hosts::ConnectCodeHost,
    ) -> std::result::Result<(), String> {
        let connection = connections::Connection::from_request(request)?;
        let connection = hosted::verified(self, connection).await?;
        self.inner.connections.save(connection)?;
        self.forget();
        Ok(())
    }

    pub(crate) fn disconnect(&self, id: &str) -> std::result::Result<(), String> {
        self.inner.connections.remove(id)?;
        self.forget();
        Ok(())
    }

    fn forget(&self) {
        self.inner.shared.clear();
        self.invalidate_watches();
    }
}

/// Why no host could be opened for a link or remote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Unavailable {
    name: &'static str,
    pub(crate) error: ChangeRequestError,
}

impl std::fmt::Display for Unavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.error {
            ChangeRequestError::NotConnected => write!(
                f,
                "{} isn't connected. Connect it in Settings → Pull requests.",
                self.name
            ),
            _ => f.write_str("Zuse can't read this link."),
        }
    }
}
