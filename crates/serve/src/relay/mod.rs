//! Zuse Relay, both ends of it. Pairing keys never reach the relay.
mod accounts;
mod apps;
mod broker;
mod exchange;
mod host;
mod standby;
use axum::extract::ws::{Message, WebSocket};
pub use broker::{Admit, RelayBroker};
pub use host::{Admission, HostStatus, Login, Operator, Report, serve_host};
use std::{io::Read, path::Path, sync::Arc, time::Duration};
use subtle::ConstantTimeEq;
pub use zuse_remote::normalized_origin as validate_origin;
/// Operator-issued routing credential, independent of every Noise pairing key.
#[derive(Clone)]
pub struct HostToken(Arc<String>);
impl HostToken {
    pub fn parse(value: String) -> anyhow::Result<Self> {
        anyhow::ensure!(
            value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "Relay host token must contain 64 hexadecimal characters"
        );
        Ok(Self(Arc::new(value)))
    }
    pub fn read_file(path: &Path) -> anyhow::Result<Self> {
        let file = std::fs::File::open(path)?;
        anyhow::ensure!(
            file.metadata()?.is_file() && file.metadata()?.len() <= 66,
            "Relay token must be a regular file"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        let mut value = String::new();
        file.take(66).read_to_string(&mut value)?;
        Self::parse(value.trim().to_owned())
    }
    fn matches(&self, candidate: &str) -> bool {
        bool::from(self.0.as_bytes().ct_eq(candidate.as_bytes()))
    }
    /// Admits this token's holders, all as one account.
    pub fn admit(self) -> Admit {
        Arc::new(move |candidate| self.matches(candidate).then(|| "operator".to_owned()))
    }
    fn expose(&self) -> &str {
        &self.0
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_millis() as i64)
}
/// `None` when the other end is gone or takes nothing.
async fn send(socket: &mut WebSocket, message: Message) -> Option<()> {
    tokio::time::timeout(Duration::from_secs(10), socket.send(message))
        .await
        .ok()?
        .ok()
}
