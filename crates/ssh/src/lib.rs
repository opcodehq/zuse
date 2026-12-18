//! Computers reached over SSH.
//!
//! Adding a computer over SSH signs in with the system `ssh` (the person's own keys, agent and
//! `~/.ssh/config`), asks Zuse there for a pairing code, and keeps a loopback port on this
//! computer whose connections `ssh` carries to that Zuse. The pairing link this crate returns
//! points at that port, so the rest of the app connects, reconnects and verifies identity
//! exactly as it does for any paired computer: SSH is only the transport.
//!
//! - [`SshTarget`]: what the person typed.
//! - [`hosts`]: suggestions from `~/.ssh/config`.
//! - [`Ssh`]: runs `ssh` with fixed, hardened options; failures become [`SshError`].
//! - [`remote`]: Zuse on the other computer (installed, running, pairing).
//! - [`Tunnel`] and [`Routes`]: the loopback ports and the file that keeps them stable.
mod command;
pub mod hosts;
pub mod remote;
mod routes;
mod target;
mod tunnel;

pub use command::{RemoteOutput, Resolved, Ssh, SshError};
pub use remote::{ConnectError, Progress, RemoteError, Start, Step};
pub use routes::{RouteStatus, Routes};
pub use target::{SshTarget, TargetError};
pub use tunnel::{Forward, Health, Tunnel};

use zuse_remote::{PairedTarget, RouteKind, routes::classify_origin};

/// Where the tunnel for `remote` must connect, as the other computer sees it: the address its
/// pairing link names. The tunnel carries raw bytes and the link speaks plain HTTP to its end,
/// so when that address is `https:` (a relay, or browser access) a plain-HTTP alternate is used
/// instead, the other computer's loopback first; `None` when there is none.
pub fn forward_for(target: SshTarget, remote: &PairedTarget) -> Option<Forward> {
    let plain = |origin: &&str| origin.starts_with("http:");
    let alternates: Vec<&str> = remote.alternates().iter().map(String::as_str).collect();
    let origin = Some(remote.origin())
        .filter(plain)
        .or_else(|| {
            alternates
                .iter()
                .copied()
                .filter(plain)
                .find(|origin| classify_origin(origin) == RouteKind::Loopback)
        })
        .or_else(|| alternates.iter().copied().find(plain))?;
    let (host, port) = host_port(origin)?;
    Some(Forward { target, host, port })
}

/// The pairing link that reaches `remote` through the tunnel on `port`. The other computer's
/// own network addresses stay as alternates, so the link can still use a direct route when one
/// works; its loopback addresses are dropped, since here they would mean this computer.
pub fn tunnel_link(remote: &PairedTarget, port: u16) -> Result<PairedTarget, zuse_remote::Error> {
    let alternates: Vec<String> = std::iter::once(remote.origin().to_owned())
        .chain(remote.alternates().iter().cloned())
        .filter(|origin| classify_origin(origin) != RouteKind::Loopback)
        .collect();
    Ok(PairedTarget::for_route(
        &format!("http://127.0.0.1:{port}"),
        remote.invitation().clone(),
    )?
    .with_alternates(alternates))
}

/// The loopback port a saved link uses, when it is the kind [`tunnel_link`] makes.
pub fn tunnel_port(link: &PairedTarget) -> Option<u16> {
    let (host, port) = host_port(link.origin())?;
    (host == "127.0.0.1" && link.origin().starts_with("http:")).then_some(port)
}

fn host_port(origin: &str) -> Option<(String, u16)> {
    let rest = origin.split_once("://")?.1.trim_end_matches('/');
    let (host, port) = match rest.strip_prefix('[') {
        Some(inner) => {
            let (host, after) = inner.split_once(']')?;
            (host, after.strip_prefix(':'))
        }
        None => match rest.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (rest, None),
        },
    };
    let port = match port {
        Some(port) => port.parse().ok()?,
        None if origin.starts_with("https:") => 443,
        None => 80,
    };
    Some((host.to_owned(), port))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zuse_remote::Invitation;

    fn remote(origin: &str, alternates: &[&str]) -> PairedTarget {
        let invitation = Invitation::generate().unwrap();
        PairedTarget::for_route(origin, invitation)
            .unwrap()
            .with_alternates(alternates.iter().copied())
    }

    #[test]
    fn a_loopback_only_computer_is_reached_through_the_tunnel() {
        let remote = remote("http://127.0.0.1:27656", &[]);
        let forward = forward_for(SshTarget::parse("me@box").unwrap(), &remote).unwrap();
        assert_eq!((forward.host.as_str(), forward.port), ("127.0.0.1", 27656));
        let link = tunnel_link(&remote, 40123).unwrap();
        assert_eq!(link.origin(), "http://127.0.0.1:40123");
        assert!(link.alternates().is_empty());
        assert_eq!(
            link.invitation().id.as_str(),
            remote.invitation().id.as_str()
        );
        assert_eq!(tunnel_port(&link), Some(40123));
    }

    #[test]
    fn network_addresses_stay_as_fallbacks() {
        let remote = remote(
            "http://192.168.1.5:27657",
            &["http://100.64.0.2:27657", "http://127.0.0.1:27656"],
        );
        let forward = forward_for(SshTarget::parse("box").unwrap(), &remote).unwrap();
        assert_eq!(
            (forward.host.as_str(), forward.port),
            ("192.168.1.5", 27657)
        );
        let link = tunnel_link(&remote, 40123).unwrap();
        assert_eq!(
            link.alternates(),
            ["http://192.168.1.5:27657", "http://100.64.0.2:27657"]
        );
        assert_eq!(tunnel_port(&remote), None);
    }

    #[test]
    fn the_tunnel_never_carries_plain_http_to_a_tls_address() {
        let target = || SshTarget::parse("box").unwrap();
        // An HTTPS primary falls back to a plain-HTTP alternate, loopback first.
        let remote = remote_https(&["http://10.0.0.4:27657", "http://127.0.0.1:27656"]);
        let forward = forward_for(target(), &remote).unwrap();
        assert_eq!((forward.host.as_str(), forward.port), ("127.0.0.1", 27656));
        let remote = remote_https(&["http://10.0.0.4:27657"]);
        let forward = forward_for(target(), &remote).unwrap();
        assert_eq!((forward.host.as_str(), forward.port), ("10.0.0.4", 27657));
        // Only HTTPS: nothing the tunnel can carry.
        assert!(forward_for(target(), &remote_https(&[])).is_none());
    }

    fn remote_https(alternates: &[&str]) -> PairedTarget {
        remote("https://box.example.ts.net", alternates)
    }

    #[test]
    fn reads_hosts_and_ports_from_origins() {
        assert_eq!(
            host_port("https://box.ts.net"),
            Some(("box.ts.net".into(), 443))
        );
        assert_eq!(host_port("http://[::1]:9"), Some(("::1".into(), 9)));
        assert_eq!(host_port("nonsense"), None);
    }
}
