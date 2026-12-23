//! Sign-ins for this computer. One set per device, whichever account or
//! workspace is open: a token entered in Settings, kept in a private file like
//! the GitHub App session, or the login a host's own tool already has: `glab`
//! for GitLab, `fj` for Gitea and Forgejo, `az` for Azure DevOps.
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
/// Azure DevOps, as `az` names it when asked for a token.
const AZURE_RESOURCE: &str = "499b84ac-1321-427f-aa17-267ca6975798";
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
    /// A server with Gitea's API that is Forgejo.
    pub(super) forgejo: bool,
}

/// The file's form. Never sent anywhere.
#[derive(Serialize, Deserialize)]
struct Saved {
    id: String,
    kind: CodeHostKind,
    address: String,
    #[serde(default)]
    username: String,
    #[serde(with = "secret")]
    token: Zeroizing<String>,
    #[serde(default)]
    account: Option<String>,
    #[serde(default)]
    forgejo: bool,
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
            (CodeHostKind::Azure, address) => Some(Site::parse_azure(address)?),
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
            id: id(kind, &site),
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
            forgejo: false,
        })
    }

    pub(super) fn auth(&self) -> Auth {
        match self.kind {
            CodeHostKind::Gitea => Auth::Token(self.token.clone()),
            // A personal access token has no user; `az` gives another kind.
            CodeHostKind::Azure if self.source == CodeHostSource::Token => {
                Auth::Basic(String::new(), self.token.clone())
            }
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
        CodeHostInfo {
            name: self.name().into(),
            ..self.kind.info()
        }
    }

    /// The product that answers at this address.
    pub(super) fn name(&self) -> &'static str {
        if self.forgejo {
            "Forgejo"
        } else {
            self.kind.name_at(self.site.host())
        }
    }

    pub(super) fn repository(&self, remote: &Remote) -> Option<String> {
        self.site.repository(self.kind, remote)
    }

    /// The tool behind a sign-in that isn't kept here, and how to renew it.
    pub(super) fn tool(&self) -> Option<(&'static str, String)> {
        let host = self.site.authority();
        if self.source == CodeHostSource::Token {
            return None;
        }
        match self.kind {
            CodeHostKind::Gitlab => Some(("glab", format!("glab auth login --hostname {host}"))),
            CodeHostKind::Gitea => Some(("fj", format!("fj --host {host} auth add-token"))),
            CodeHostKind::Azure => Some(("az", "az login".into())),
            CodeHostKind::Github | CodeHostKind::Bitbucket => None,
        }
    }

    fn row(&self, error: Option<String>) -> CodeHostConnection {
        CodeHostConnection {
            id: self.id.clone(),
            kind: self.kind,
            name: self.name().into(),
            address: self.address().into(),
            account: self.account.clone(),
            source: self.source,
            tool: self.tool().map(|(tool, _)| tool.into()),
            error,
        }
    }
}

mod secret {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use zeroize::Zeroizing;

    pub(super) fn serialize<S: Serializer>(
        value: &Zeroizing<String>,
        out: S,
    ) -> Result<S::Ok, S::Error> {
        value.as_str().serialize(out)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        from: D,
    ) -> Result<Zeroizing<String>, D::Error> {
        String::deserialize(from).map(Zeroizing::new)
    }
}

/// By connection id.
type CliLogins = HashMap<String, (Instant, Option<Connection>)>;

/// The hosts' own command-line tools.
pub(super) struct Tools {
    pub(super) glab: String,
    pub(super) az: String,
    pub(super) fj: String,
    /// Where `fj` keeps its logins; the first that exists counts.
    pub(super) fj_keys: Vec<PathBuf>,
}

impl Default for Tools {
    fn default() -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        let fj_keys = if cfg!(target_os = "macos") {
            ["forgejo-cli", "Cyborus"]
                .map(|name| {
                    home.join("Library/Application Support")
                        .join(format!("{name}.forgejo-cli/keys.json"))
                })
                .to_vec()
        } else if cfg!(windows) {
            let data = std::env::var_os("APPDATA")
                .map(PathBuf::from)
                .unwrap_or_default();
            ["forgejo-cli", "Cyborus"]
                .map(|name| data.join(name).join("forgejo-cli/data/keys.json"))
                .to_vec()
        } else {
            let data = std::env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .unwrap_or_else(|| home.join(".local/share"));
            vec![data.join("forgejo-cli/keys.json")]
        };
        Self {
            glab: "glab".into(),
            az: "az".into(),
            fj: "fj".into(),
            fj_keys,
        }
    }
}

fn id(kind: CodeHostKind, site: &Site) -> String {
    format!("{}:{}", kind.id(), site.address())
}

pub(super) struct Connections {
    path: PathBuf,
    bitbucket_api: String,
    launcher: OnceLock<GitHubCommandLauncher>,
    /// One write at a time.
    writes: Mutex<()>,
    cli: tokio::sync::Mutex<CliLogins>,
    tools: Tools,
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
            tools: Tools::default(),
        }
    }

    #[cfg(test)]
    pub(super) fn for_tests(data_dir: &Path, bitbucket_api: &str, tools: Tools) -> Self {
        Self {
            bitbucket_api: bitbucket_api.into(),
            tools,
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
            CodeHostKind::Azure => web.to_owned(),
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
                    forgejo: saved.forgejo,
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
                forgejo: c.forgejo,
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
            None => self
                .cli_login(kind, web)
                .await
                .filter(|c| c.site.contains(url)),
        }
    }

    pub(super) async fn for_remote(&self, remote: &Remote) -> Option<(Connection, String)> {
        if let Some(found) = self.saved_for(remote) {
            return Some(found);
        }
        for (kind, site) in tool_sites(remote) {
            if let Some(connection) = self.cli_login(kind, &site).await
                && let Some(repository) = connection.repository(remote)
            {
                return Some((connection, repository));
            }
        }
        None
    }

    /// The saved sign-in a board identity (`host/path`) belongs to.
    pub(super) fn for_board(&self, identity: &str) -> Option<(Connection, String)> {
        self.saved()
            .into_iter()
            .filter_map(|c| {
                let repository = c.site.board_repository(c.kind, identity)?;
                Some((c, repository))
            })
            .max_by_key(|(c, _)| c.site.web().len())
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
        tool_sites(remote)
            .into_iter()
            .filter_map(|(kind, site)| logins.get(&id(kind, &site))?.1.clone())
            .find(|connection| connection.repository(remote).is_some())
    }

    /// Every sign-in with its account, checked with the host so a revoked
    /// token shows here rather than first in a pull request.
    pub(super) async fn list(&self, hosts: &CodeHosts) -> Vec<CodeHostConnection> {
        let saved = self.saved();
        let taken: HashSet<String> = saved.iter().map(|c| c.id.clone()).collect();
        let mut known: Vec<(CodeHostKind, Site)> = {
            let mut logins = self.cli.lock().await;
            // Opening Settings is how a person checks a login they just made.
            logins
                .drain()
                .filter_map(|(_, (_, login))| login.map(|login| (login.kind, login.site)))
                .collect()
        };
        known.extend(Site::public(CodeHostKind::Gitlab).map(|site| (CodeHostKind::Gitlab, site)));
        known.extend(
            self.fj_logins()
                .into_keys()
                .filter_map(|host| Some((CodeHostKind::Gitea, Site::parse(&host).ok()?))),
        );
        let mut taken = taken;
        let mut connections = saved;
        for (kind, site) in known {
            if taken.insert(id(kind, &site))
                && let Some(login) = self.cli_login(kind, &site).await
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

    /// The login a host's own tool holds for one server, if any.
    async fn cli_login(&self, kind: CodeHostKind, site: &Site) -> Option<Connection> {
        if self.launcher.get().is_some_and(|l| l.is_required()) {
            return None;
        }
        let id = id(kind, site);
        let mut logins = self.cli.lock().await;
        if let Some((at, login)) = logins.get(&id) {
            let ttl = if login.is_some() {
                CLI_FOUND
            } else {
                CLI_MISSING
            };
            if at.elapsed() < ttl {
                return login.clone();
            }
        }
        let found = match kind {
            CodeHostKind::Gitlab => self.glab_login(&site.authority()).await,
            CodeHostKind::Gitea => self.fj_login(site).await,
            CodeHostKind::Azure => self.az_login(site).await,
            CodeHostKind::Github | CodeHostKind::Bitbucket => None,
        };
        let login = found.map(|(token, account)| Connection {
            id: id.clone(),
            kind,
            site: site.clone(),
            username: String::new(),
            token,
            account,
            source: CodeHostSource::Cli,
            // `fj` only signs in to Forgejo.
            forgejo: kind == CodeHostKind::Gitea,
        });
        logins.insert(id, (Instant::now(), login.clone()));
        login
    }

    /// The access token `az` gives for Azure DevOps. Only its own cloud takes
    /// one; a company's server has its own sign-in.
    async fn az_login(&self, site: &Site) -> Option<Login> {
        if site.host() != "dev.azure.com" {
            return None;
        }
        let args = [
            "account",
            "get-access-token",
            "--resource",
            AZURE_RESOURCE,
            "--query",
            "accessToken",
            "--output",
            "tsv",
        ];
        let token = self.run(&self.tools.az, &args).await?;
        let args = ["account", "show", "--query", "user.name", "--output", "tsv"];
        let account = self.run(&self.tools.az, &args).await;
        (!token.is_empty()).then(|| (token, account.map(|name| name.to_string())))
    }

    /// What `fj` saved, by host. A login says whether it has to be renewed.
    fn fj_logins(&self) -> HashMap<String, (Zeroizing<String>, bool)> {
        let bytes = self
            .tools
            .fj_keys
            .iter()
            .find_map(|path| std::fs::read(path).ok())
            .map(Zeroizing::new)
            .unwrap_or_default();
        let keys: FjKeys = serde_json::from_slice(&bytes).unwrap_or_default();
        keys.hosts
            .into_iter()
            .map(|(host, key)| (host.to_ascii_lowercase(), (key.token, key.kind == "OAuth")))
            .collect()
    }

    async fn fj_login(&self, site: &Site) -> Option<Login> {
        let host = site.authority();
        let (token, expires) = self.fj_logins().remove(&host)?;
        if !expires {
            return Some((token, None));
        }
        // Any request makes fj renew an expired login. It looks at the
        // current folder's repository even when told the server.
        self.run(&self.tools.fj, &["--host", site.web(), "whoami"])
            .await?;
        Some((self.fj_logins().remove(&host)?.0, None))
    }

    async fn glab_login(&self, host: &str) -> Option<Login> {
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
        Some((token, account))
    }

    async fn glab(&self, args: &[&str]) -> Option<Zeroizing<String>> {
        self.run(&self.tools.glab, args).await
    }

    async fn run(&self, program: &str, args: &[&str]) -> Option<Zeroizing<String>> {
        let mut command = tokio::process::Command::new(program);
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
        if let Some(home) = std::env::var_os("HOME") {
            command.current_dir(home);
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

/// A token, and the account when the tool names it.
type Login = (Zeroizing<String>, Option<String>);

#[derive(Default, Deserialize)]
struct FjKeys {
    #[serde(default)]
    hosts: HashMap<String, FjKey>,
}

#[derive(Deserialize)]
struct FjKey {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(with = "secret")]
    token: Zeroizing<String>,
}

/// Where a tool may be signed in for this remote. A server whose address says
/// nothing about its software is looked for in the tools that keep a list.
fn tool_sites(remote: &Remote) -> Vec<(CodeHostKind, Site)> {
    match recognize(remote) {
        Some(found) => vec![found],
        None if remote.host.contains('.') => remote
            .site()
            .into_iter()
            .flat_map(|site| {
                [CodeHostKind::Gitlab, CodeHostKind::Gitea].map(|kind| (kind, site.clone()))
            })
            .collect(),
        None => Vec::new(),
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
