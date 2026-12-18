//! The SSH routes this app keeps: one loopback port per computer added over SSH, saved so the
//! port (and so the saved pairing link that points at it) stays the same across restarts.
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::command::Ssh;
use crate::tunnel::{Forward, Health, Tunnel};

const FILE: &str = "ssh-routes.json";
const MAX_BYTES: u64 = 256 * 1024;
const MAX_ROUTES: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    /// The loopback port on this computer.
    local_port: u16,
    forward: Forward,
}

#[derive(Serialize, Deserialize)]
struct Written {
    version: u32,
    routes: Vec<Saved>,
}

/// One route as Settings shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteStatus {
    pub port: u16,
    pub forward: Forward,
    pub health: Health,
    /// Why the port could not be bound this session (another app took it).
    pub bind_error: Option<String>,
}

enum Entry {
    Live(Tunnel),
    /// Saved but not listening this session; kept so its link keeps its port.
    Unbound(String),
}

pub struct Routes {
    dir: PathBuf,
    ssh: Ssh,
    routes: BTreeMap<u16, (Forward, Entry)>,
}

impl Routes {
    /// An empty registry saving into `dir`. Call [`Routes::restore`] to bind saved routes.
    pub fn new(dir: impl Into<PathBuf>, ssh: Ssh) -> Self {
        Self {
            dir: dir.into(),
            ssh,
            routes: BTreeMap::new(),
        }
    }

    /// Whether `dir` holds saved routes, without reading them.
    pub fn any_saved(dir: &Path) -> bool {
        dir.join(FILE).is_file()
    }

    /// Bind every saved route that `keep` still wants (a saved link points at its port), and
    /// forget the rest. Call inside a tokio runtime.
    pub fn restore(&mut self, keep: impl Fn(u16) -> bool) -> std::io::Result<()> {
        let saved = read(&self.dir)?;
        let before = saved.len();
        for Saved {
            local_port: port,
            forward,
        } in saved
        {
            if !keep(port) || self.routes.contains_key(&port) {
                continue;
            }
            let entry = match Tunnel::bind_zuse(self.ssh.clone(), forward.clone(), port) {
                Ok(tunnel) => Entry::Live(tunnel),
                Err(error) => {
                    tracing::warn!(port, %error, "saved ssh route could not listen");
                    Entry::Unbound(format!(
                        "Port {port} on this computer is in use by another app, so Zuse can't reach {} over SSH. Quit that app, or add the computer again.",
                        forward.target.display()
                    ))
                }
            };
            self.routes.insert(port, (forward, entry));
        }
        if self.routes.len() != before {
            self.save()?;
        }
        Ok(())
    }

    /// A listening port for `forward`: the one it already has, or a new one, saved. Call
    /// inside a tokio runtime.
    pub fn add(&mut self, forward: Forward) -> std::io::Result<u16> {
        if let Some((&port, _)) = self
            .routes
            .iter()
            .find(|(_, (known, entry))| *known == forward && matches!(entry, Entry::Live(_)))
        {
            return Ok(port);
        }
        if self.routes.len() >= MAX_ROUTES {
            return Err(std::io::Error::other(
                "Too many computers are added over SSH. Remove one first.",
            ));
        }
        let tunnel = Tunnel::bind_zuse(self.ssh.clone(), forward.clone(), 0)?;
        let port = tunnel.port();
        self.routes.insert(port, (forward, Entry::Live(tunnel)));
        if let Err(error) = self.save() {
            self.routes.remove(&port);
            return Err(error);
        }
        Ok(port)
    }

    /// Stop listening on `port` and forget it.
    pub fn remove(&mut self, port: u16) -> std::io::Result<()> {
        if self.routes.remove(&port).is_some() {
            self.save()?;
        }
        Ok(())
    }

    pub fn status(&self, port: u16) -> Option<RouteStatus> {
        let (forward, entry) = self.routes.get(&port)?;
        Some(match entry {
            Entry::Live(tunnel) => RouteStatus {
                port,
                forward: forward.clone(),
                health: tunnel.health(),
                bind_error: None,
            },
            Entry::Unbound(error) => RouteStatus {
                port,
                forward: forward.clone(),
                health: Health::default(),
                bind_error: Some(error.clone()),
            },
        })
    }

    pub fn ports(&self) -> Vec<u16> {
        self.routes.keys().copied().collect()
    }

    fn save(&self) -> std::io::Result<()> {
        let written = Written {
            version: 1,
            routes: self
                .routes
                .iter()
                .map(|(&port, (forward, _))| Saved {
                    local_port: port,
                    forward: forward.clone(),
                })
                .collect(),
        };
        let bytes = serde_json::to_vec_pretty(&written).map_err(std::io::Error::other)?;
        write_private(&self.dir, &bytes)
    }
}

fn read(dir: &Path) -> std::io::Result<Vec<Saved>> {
    let path = dir.join(FILE);
    let metadata = match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        metadata => metadata?,
    };
    if !metadata.is_file() || metadata.len() > MAX_BYTES {
        return Err(std::io::Error::other("Invalid saved SSH routes"));
    }
    let written: Written =
        serde_json::from_slice(&std::fs::read(&path)?).map_err(std::io::Error::other)?;
    if written.version != 1 {
        return Err(std::io::Error::other("Unsupported saved SSH routes"));
    }
    Ok(written
        .routes
        .into_iter()
        .filter(|route| route.local_port != 0)
        .take(MAX_ROUTES)
        .collect())
}

/// Replace the file atomically, readable by this user only.
fn write_private(dir: &Path, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let temporary = dir.join(format!("{FILE}.{}.tmp", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| {
        let mut file = options.open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&temporary, dir.join(FILE))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SshTarget;

    fn forward(host: &str) -> Forward {
        Forward {
            target: SshTarget::parse(host).unwrap(),
            host: "127.0.0.1".into(),
            port: 27656,
        }
    }

    #[tokio::test]
    async fn routes_keep_their_port_across_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let ssh = Ssh::with_program("ssh-that-does-not-exist");
        let mut routes = Routes::new(dir.path(), ssh.clone());
        let first = routes.add(forward("me@one")).unwrap();
        let second = routes.add(forward("me@two")).unwrap();
        assert_ne!(first, second);
        assert_eq!(routes.add(forward("me@one")).unwrap(), first);
        drop(routes);
        // Dropping a tunnel aborts its task; the port is released once the runtime runs it.
        tokio::task::yield_now().await;

        let mut restored = Routes::new(dir.path(), ssh);
        restored.restore(|port| port == first).unwrap();
        assert_eq!(restored.ports(), [first]);
        let status = restored.status(first).unwrap();
        assert_eq!(status.forward, forward("me@one"));
        assert_eq!(status.bind_error, None);
        // The route nothing points at any more was forgotten on disk too.
        assert_eq!(read(dir.path()).unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_taken_port_is_kept_but_reported() {
        let dir = tempfile::tempdir().unwrap();
        let ssh = Ssh::with_program("ssh-that-does-not-exist");
        let mut routes = Routes::new(dir.path(), ssh.clone());
        let port = routes.add(forward("me@one")).unwrap();
        // Still bound by `routes`, so the restored copy cannot listen.
        let mut second = Routes::new(dir.path(), ssh);
        second.restore(|_| true).unwrap();
        let status = second.status(port).unwrap();
        assert!(status.bind_error.unwrap().contains("in use"));
        assert_eq!(read(dir.path()).unwrap().len(), 1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let mut routes = Routes::new(dir.path(), Ssh::with_program("x"));
        routes.add(forward("me@one")).unwrap();
        let mode = std::fs::metadata(dir.path().join(FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0);
    }
}
