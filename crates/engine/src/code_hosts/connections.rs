//! Sign-ins for this computer. One set per device, whichever account or
//! workspace is open: a token entered in Settings, kept in a private file like
//! the GitHub App session, or the login `glab` already has.
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;
use zuse_protocol::code_hosts::{
    CodeHostConnection, CodeHostInfo, CodeHostKind, CodeHostSource, ConnectCodeHost,
};

use super::address::{Remote, Site, recognize};
use super::http::Auth;
use super::{CodeHosts, hosted};
use crate::source_control::GitHubCommandLauncher;

const FILE: &str = "code-hosts.json";
const BITBUCKET_API: &str = "https://api.bitbucket.org/2.0";
const CLI_TIMEOUT: Duration = Duration::from_secs(10);
/// A login found, and one that isn't there, are asked for again after this.
const CLI_FOUND: Duration = Duration::from_secs(5 * 60);
const CLI_MISSING: Duration = Duration::from_secs(60);
/// Settings shows a sign-in even when its server doesn't answer.
const CHECK_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Clone)]
pub(super) struct Connection {
    pub(super) id: String,
    pub(super) kind: CodeHostKind,
    pub(super) site: Site,
    username: String,
    token: Zeroizing<String>,
    pub(super) account: Option<String>,
    pub(super) source: CodeHostSource,
}

/// The file's form. Never sent anywhere.
#[derive(Serialize, Deserialize)]
struct Saved {
    id: String,
    kind: CodeHostKind,
    address: String,
    #[serde(default)]
    username: String,
    token: Zeroizing<String>,
    #[serde(default)]
    account: Option<String>,
}

impl Connection {
    pub(super) fn from_request(request: ConnectCodeHost) -> Result<Self, String> {
        let ConnectCodeHost {
            kind,
            address,
            username,
            token,
        } = request;
        let token = Zeroizing::new(token);
        let site = match (kind, address.trim()) {
            (CodeHostKind::Github, _) => {
                return Err("GitHub signs in with gh or the GitHub App.".into());
            }
            (CodeHostKind::Gitlab, "") | (CodeHostKind::Bitbucket, _) => Site::public(kind),
            (CodeHostKind::Gitea, "") => {
                return Err("Enter the server's address, such as codeberg.org.".into());
            }
            (_, address) => Some(Site::parse(address)?),
        }
        .ok_or("Enter the server's address.")?;
        let username = username.trim();
        if kind == CodeHostKind::Bitbucket && !username.is_empty() && !username.contains('@') {
            return Err("Enter your Atlassian account email.".into());
        }
        let trimmed = token.trim();
        if trimmed.is_empty() {
            return Err("Enter an access token.".into());
        }
        if trimmed.len() > 4096 || !trimmed.bytes().all(|b| b.is_ascii_graphic()) {
            return Err("This isn't a complete access token. Copy it again.".into());
        }
        Ok(Self {
            id: format!("{}:{}", kind.id(), site.address()),
            kind,
            site,
            username: if kind == CodeHostKind::Bitbucket {
                username.to_owned()
            } else {
                String::new()
            },
            token: Zeroizing::new(trimmed.to_owned()),
            account: None,
            source: CodeHostSource::Token,
        })
    }

    pub(super) fn auth(&self) -> Auth {
        match self.kind {
            CodeHostKind::Gitea => Auth::Token(self.token.clone()),
            CodeHostKind::Bitbucket if !self.username.is_empty() => {
                Auth::Basic(self.username.clone(), self.token.clone())
            }
            _ => Auth::Bearer(self.token.clone()),
        }
    }

    pub(super) fn address(&self) -> &str {
        self.site.address()
    }

    pub(super) fn info(&self) -> CodeHostInfo {
        self.kind.info()
    }

    pub(super) fn repository(&self, remote: &Remote) -> Option<String> {
        self.site.repository(self.kind, remote)
    }

    fn row(&self, error: Option<String>) -> CodeHostConnection {
        CodeHostConnection {
            id: self.id.clone(),
            kind: self.kind,
            name: self.kind.name().into(),
            address: self.address().into(),
            account: self.account.clone(),
            source: self.source,
            error,
        }
    }
}

type CliLogins = HashMap<String, (Instant, Option<Connection>)>;

pub(super) struct Connections {
    path: PathBuf,
    bitbucket_api: String,
    launcher: OnceLock<GitHubCommandLauncher>,
    /// One write at a time.
    writes: Mutex<()>,
    cli: tokio::sync::Mutex<CliLogins>,
    glab: String,
}

impl Connections {
    pub(super) fn new(data_dir: &Path) -> Self {
        Self {
            path: data_dir.join(FILE),
            // Bitbucket has one address, so tests point it elsewhere here.
            bitbucket_api: std::env::var("ZUSE_BITBUCKET_API_URL")
                .ok()
                .filter(|url| Site::parse(url).is_ok())
                .unwrap_or_else(|| BITBUCKET_API.into()),
            launcher: OnceLock::new(),
            writes: Mutex::new(()),
            cli: Default::default(),
            glab: "glab".into(),
        }
    }

    #[cfg(test)]
    pub(super) fn for_tests(data_dir: &Path, bitbucket_api: &str, glab: &str) -> Self {
        Self {
            bitbucket_api: bitbucket_api.into(),
            glab: glab.into(),
            ..Self::new(data_dir)
        }
    }

    pub(super) fn set_launcher(&self, launcher: GitHubCommandLauncher) {
        let _ = self.launcher.set(launcher);
    }

    pub(super) fn api(&self, connection: &Connection) -> String {
        let web = connection.site.web();
        match connection.kind {
            CodeHostKind::Bitbucket => self.bitbucket_api.trim_end_matches('/').to_owned(),
            CodeHostKind::Gitea => format!("{web}/api/v1"),
            CodeHostKind::Gitlab | CodeHostKind::Github => format!("{web}/api/v4"),
        }
    }

    fn saved(&self) -> Vec<Connection> {
        let Ok(bytes) = std::fs::read(&self.path).map(Zeroizing::new) else {
            return Vec::new();
        };
        let saved: Vec<Saved> = serde_json::from_slice(&bytes).unwrap_or_default();
        saved
            .into_iter()
            .filter_map(|saved| {
                Some(Connection {
                    id: saved.id,
                    kind: saved.kind,
                    site: Site::parse(&saved.address).ok()?,
                    username: saved.username,
                    token: saved.token,
                    account: saved.account,
                    source: CodeHostSource::Token,
                })
            })
            .collect()
    }

    fn write(&self, connections: &[Connection]) -> Result<(), String> {
        let saved: Vec<Saved> = connections
            .iter()
            .map(|c| Saved {
                id: c.id.clone(),
                kind: c.kind,
                address: c.site.web().into(),
                username: c.username.clone(),
                token: c.token.clone(),
                account: c.account.clone(),
            })
            .collect();
        let failed = |_| "The sign-in couldn't be saved on this computer.".to_owned();
        let bytes = serde_json::to_vec(&saved)
            .map(Zeroizing::new)
            .map_err(|_| failed(io::ErrorKind::InvalidData))?;
        write_private(&self.path, &bytes).map_err(|error| failed(error.kind()))
    }

    pub(super) fn save(&self, connection: Connection) -> Result<(), String> {
        let _guard = self.writes.lock().unwrap_or_else(PoisonError::into_inner);
        let mut connections = self.saved();
        connections.retain(|saved| saved.id != connection.id);
        connections.push(connection);
        self.write(&connections)
    }

    pub(super) fn remove(&self, id: &str) -> Result<(), String> {
        let _guard = self.writes.lock().unwrap_or_else(PoisonError::into_inner);
        let mut connections = self.saved();
        connections.retain(|saved| saved.id != id);
        self.write(&connections)
    }

    pub(super) fn scope(&self) -> String {
        use sha2::{Digest, Sha256};
        match std::fs::read(&self.path).map(Zeroizing::new) {
            Ok(bytes) => crate::repos::hex(&Sha256::digest(bytes.as_slice())),
            Err(_) => String::new(),
        }
    }

    pub(super) async fn for_link(
        &self,
        kind: CodeHostKind,
        url: &str,
        web: &Site,
    ) -> Option<Connection> {
        let saved = self
            .saved()
            .into_iter()
            .filter(|c| c.kind == kind && c.site.contains(url))
            // A server below a path wins over one at its root.
            .max_by_key(|c| c.site.web().len());
        match saved {
            Some(connection) => Some(connection),
            None if kind == CodeHostKind::Gitlab => self
                .cli_login(web.host())
                .await
                .filter(|c| c.site.contains(url)),
            None => None,
        }
    }

    pub(super) async fn for_remote(&self, remote: &Remote) -> Option<(Connection, String)> {
        if let Some(found) = self.saved_for(remote) {
            return Some(found);
        }
        // `glab` also knows self-hosted servers by address; another host's
        // site is never one of them.
        if recognize(remote).is_some_and(|(kind, _)| kind != CodeHostKind::Gitlab)
            || !remote.host.contains('.')
        {
            return None;
        }
        let connection = self.cli_login(&remote.host).await?;
        let repository = connection.repository(remote)?;
        Some((connection, repository))
    }

    fn saved_for(&self, remote: &Remote) -> Option<(Connection, String)> {
        self.saved()
            .into_iter()
            .filter_map(|c| c.repository(remote).map(|repository| (c, repository)))
            .max_by_key(|(c, _)| c.site.web().len())
    }

    /// Like [`Self::for_remote`], from what is already known.
    pub(super) fn known(&self, remote: &Remote) -> Option<Connection> {
        if let Some((connection, _)) = self.saved_for(remote) {
            return Some(connection);
        }
        let logins = self.cli.try_lock().ok()?;
        let connection = logins.get(&remote.host)?.1.clone()?;
        connection.repository(remote).map(|_| connection)
    }

    /// Every sign-in with its account, checked with the host so a revoked
    /// token shows here rather than first in a pull request.
    pub(super) async fn list(&self, hosts: &CodeHosts) -> Vec<CodeHostConnection> {
        let saved = self.saved();
        let taken: HashSet<String> = saved.iter().map(|c| c.id.clone()).collect();
        let known: Vec<String> = {
            let mut logins = self.cli.lock().await;
            let hosts = logins
                .iter()
                .filter(|(_, (_, login))| login.is_some())
                .map(|(host, _)| host.clone())
                .chain(["gitlab.com".into()])
                .collect::<HashSet<_>>();
            // Opening Settings is how a person checks a login they just made.
            logins.clear();
            hosts.into_iter().collect()
        };
        let mut connections = saved;
        for host in known {
            if let Some(login) = self.cli_login(&host).await
                && !taken.contains(&login.id)
            {
                connections.push(login);
            }
        }
        let checks = connections.into_iter().map(|connection| async move {
            let checked = tokio::time::timeout(
                CHECK_TIMEOUT,
                hosted::Hosted::new(hosts, connection.clone()).check(),
            )
            .await;
            match checked {
                Ok(Ok(account)) => Connection {
                    account: account.or(connection.account.clone()),
                    ..connection
                }
                .row(None),
                Ok(Err(error)) => connection.row(Some(error)),
                Err(_) => connection.row(None),
            }
        });
        let mut rows = futures::future::join_all(checks).await;
        rows.sort_by(|a, b| (a.kind.id(), &a.address).cmp(&(b.kind.id(), &b.address)));
        rows
    }

    /// The login `glab` holds for one server, if any.
    async fn cli_login(&self, host: &str) -> Option<Connection> {
        if self.launcher.get().is_some_and(|l| l.is_required()) {
            return None;
        }
        let mut logins = self.cli.lock().await;
        if let Some((at, login)) = logins.get(host) {
            let ttl = if login.is_some() {
                CLI_FOUND
            } else {
                CLI_MISSING
            };
            if at.elapsed() < ttl {
                return login.clone();
            }
        }
        let login = self.read_cli_login(host).await;
        logins.insert(host.to_owned(), (Instant::now(), login.clone()));
        login
    }

    async fn read_cli_login(&self, host: &str) -> Option<Connection> {
        let site = Site::parse(host).ok()?;
        self.glab(&["config", "get", "token", "--host", host])
            .await
            .filter(|token| !token.is_empty())?;
        let mut account = None;
        if self
            .glab(&["config", "get", "is_oauth2", "--host", host])
            .await
            .is_some_and(|value| value.as_str() == "true")
        {
            // Any request makes glab renew an expired login; this one also
            // names the account.
            let user = self.glab(&["api", "--hostname", host, "user"]).await?;
            let user: serde_json::Value = serde_json::from_str(&user).ok()?;
            account = user["username"].as_str().map(str::to_owned);
        }
        let token = self
            .glab(&["config", "get", "token", "--host", host])
            .await
            .filter(|token| !token.is_empty())?;
        // Without an entry for this server, glab may answer with a token
        // meant for another one.
        if self
            .glab(&["config", "get", "token"])
            .await
            .is_some_and(|other| *other == *token)
        {
            return None;
        }
        if account.is_none() {
            account = self
                .glab(&["config", "get", "user", "--host", host])
                .await
                .map(|user| user.to_string())
                .filter(|user| !user.is_empty());
        }
        Some(Connection {
            id: format!("gitlab:{}", site.address()),
            kind: CodeHostKind::Gitlab,
            site,
            username: String::new(),
            token,
            account,
            source: CodeHostSource::Cli,
        })
    }

    async fn glab(&self, args: &[&str]) -> Option<Zeroizing<String>> {
        let mut command = tokio::process::Command::new(&self.glab);
        zuse_providers::compose_login_shell_path(&mut command);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.as_std_mut().creation_flags(0x08000000);
        }
        // A token in the environment names no server, so it is never used.
        for name in [
            "GITLAB_TOKEN",
            "GITLAB_ACCESS_TOKEN",
            "OAUTH_TOKEN",
            "CI_JOB_TOKEN",
        ] {
            command.env(name, "");
        }
        command
            .env("GLAB_ENABLE_CI_AUTOLOGIN", "false")
            .env("GLAB_CHECK_UPDATE", "false")
            .args(args)
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        let output = tokio::time::timeout(CLI_TIMEOUT, command.output())
            .await
            .ok()?
            .ok()?;
        let stdout = Zeroizing::new(output.stdout);
        if !output.status.success() || stdout.len() > 1024 * 1024 {
            return None;
        }
        std::str::from_utf8(&stdout)
            .ok()
            .map(|text| Zeroizing::new(text.trim().to_owned()))
    }
}

/// Replaces the file in one step, readable by its owner only.
fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp)?;
    io::Write::write_all(&mut file, bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(tmp, path)
}
