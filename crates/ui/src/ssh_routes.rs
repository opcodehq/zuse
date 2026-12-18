//! This app's SSH routes: the loopback ports that carry paired links to computers added over
//! SSH (see [`zuse_ssh`]). They belong to the app, not the engine: the app is what dials a
//! paired computer, so a tunnel only has to exist while the app runs.
//!
//! [`restore`] runs once, before saved computers reconnect, so every saved SSH link finds its
//! port already listening. Tunnels run on their own small runtime, started only once a
//! computer over SSH exists, so they cost nothing otherwise and never wait on UI work.
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use gpui::{App, Global};
use zuse_ssh::{Forward, RouteStatus, Routes, Ssh, Tunnel};

/// How long a sign-in's return port stays forwarded: the engine gives up on a login well
/// before this.
const LOGIN_FORWARD_TTL: Duration = Duration::from_secs(15 * 60);

struct SshRoutes {
    ssh: Ssh,
    routes: Arc<Mutex<Routes>>,
    /// Sign-in return ports forwarded to a computer over SSH, by the port.
    logins: Arc<Mutex<HashMap<u16, LoginForward>>>,
}

/// One sign-in's forwarded return port.
struct LoginForward {
    target: zuse_ssh::SshTarget,
    /// Which [`forward_login`] call last claimed it, so only that call's timer closes it.
    generation: u64,
    _tunnel: Tunnel,
}
impl Global for SshRoutes {}

fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("zuse-ssh")
            .enable_all()
            .build()
            .expect("zuse-ssh runtime")
    })
}

/// Whether [`restore`] has run in this process.
pub(crate) fn restored(cx: &App) -> bool {
    cx.has_global::<SshRoutes>()
}

/// Bind the saved routes that a saved computer's link still uses, and forget the others.
/// Only the first call does anything.
pub(crate) fn restore(data_dir: &Path, in_use: impl Fn(u16) -> bool, cx: &mut App) {
    if restored(cx) {
        return;
    }
    let ssh = Ssh::system();
    let mut routes = Routes::new(data_dir, ssh.clone());
    if Routes::any_saved(data_dir) {
        let _runtime = runtime().enter();
        if let Err(error) = routes.restore(in_use) {
            tracing::warn!(%error, "saved ssh routes could not be read");
        }
    }
    cx.set_global(SshRoutes {
        ssh,
        routes: Arc::new(Mutex::new(routes)),
        logins: Arc::default(),
    });
}

/// How to run `ssh` for this app (shared connections, hardened options).
pub(crate) fn ssh(cx: &App) -> Ssh {
    cx.try_global::<SshRoutes>()
        .map(|routes| routes.ssh.clone())
        .unwrap_or_else(Ssh::system)
}

/// A listening port for `forward`, saved so it stays the same after a restart.
pub(crate) fn add(forward: Forward, cx: &App) -> Result<u16, String> {
    let routes = cx
        .try_global::<SshRoutes>()
        .ok_or("Zuse is still starting. Try again in a moment.")?;
    let mut routes = routes
        .routes
        .lock()
        .map_err(|_| "SSH routes are unavailable.")?;
    let _runtime = runtime().enter();
    routes.add(forward).map_err(|error| error.to_string())
}

/// Stop listening on `port` and forget it, once the computer it reaches is removed. Its
/// sign-in forwards go too: they lead to the same computer.
pub(crate) fn remove(port: u16, cx: &App) {
    let Some(global) = cx.try_global::<SshRoutes>() else {
        return;
    };
    let target = global.routes.lock().ok().and_then(|mut routes| {
        let target = routes.status(port).map(|status| status.forward.target);
        if let Err(error) = routes.remove(port) {
            tracing::warn!(port, %error, "ssh route could not be forgotten");
        }
        target
    });
    if let (Some(target), Ok(mut logins)) = (target, global.logins.lock()) {
        logins.retain(|_, forward| forward.target != target);
    }
}

/// Every route with how it is doing, for Settings.
pub(crate) fn statuses(cx: &App) -> Vec<RouteStatus> {
    let Some(routes) = cx.try_global::<SshRoutes>() else {
        return Vec::new();
    };
    let Ok(routes) = routes.routes.lock() else {
        return Vec::new();
    };
    routes
        .ports()
        .into_iter()
        .filter_map(|port| routes.status(port))
        .collect()
}

/// A sign-in started on a computer reached through the SSH route on `route_port` finishes by
/// sending the browser to `http://localhost:<port>` — a port on that computer, which the
/// browser here can't reach. Forward the same port on this computer to it through SSH, until
/// the sign-in is long over. `url` is the page the sign-in opens; only the loopback port it
/// returns to is forwarded. Sign-ins that return elsewhere need nothing and get `Ok`.
pub(crate) fn forward_login(route_port: u16, url: &str, cx: &App) -> Result<(), String> {
    let Some(port) = login_return_port(url) else {
        return Ok(());
    };
    let global = cx
        .try_global::<SshRoutes>()
        .ok_or("Zuse is still starting. Try again in a moment.")?;
    let target = global
        .routes
        .lock()
        .map_err(|_| "SSH routes are unavailable.")?
        .status(route_port)
        .map(|status| status.forward.target)
        .ok_or("This computer's SSH route is missing. Remove it and add it again.")?;
    static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let generation = GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let logins = global.logins.clone();
    let mut open = logins.lock().map_err(|_| "SSH routes are unavailable.")?;
    match open.get_mut(&port) {
        // A retry to the same computer (OpenAI sign-ins always use 1455): keep the port open.
        Some(forward) if forward.target == target => forward.generation = generation,
        _ => {
            // Another computer's forward of this port is finished with: close it first. Its
            // listener closes on the SSH runtime, so the port can take a moment to free up.
            open.remove(&port);
            let forward = Forward {
                target: target.clone(),
                host: "127.0.0.1".into(),
                port,
            };
            let tunnel = bind_freed(&global.ssh, forward, port).map_err(|error| {
                format!("Couldn't open port {port} here for the sign-in to return to: {error}")
            })?;
            open.insert(
                port,
                LoginForward {
                    target,
                    generation,
                    _tunnel: tunnel,
                },
            );
        }
    }
    drop(open);
    runtime().spawn(async move {
        tokio::time::sleep(LOGIN_FORWARD_TTL).await;
        if let Ok(mut open) = logins.lock()
            && open
                .get(&port)
                .is_some_and(|forward| forward.generation == generation)
        {
            open.remove(&port);
        }
    });
    Ok(())
}

/// Bind `port`, giving a listener this app just closed a few moments to let go of it.
fn bind_freed(ssh: &Ssh, forward: Forward, port: u16) -> std::io::Result<Tunnel> {
    let _runtime = runtime().enter();
    let mut attempt = 0;
    loop {
        match Tunnel::bind(ssh.clone(), forward.clone(), port) {
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse && attempt < 5 => {
                attempt += 1;
                std::thread::sleep(Duration::from_millis(20));
            }
            result => return result,
        }
    }
}

/// The `localhost` port a sign-in page sends the browser back to, from its `redirect_uri`.
fn login_return_port(url: &str) -> Option<u16> {
    let url = url::Url::parse(url).ok()?;
    let (_, redirect) = url.query_pairs().find(|(key, _)| key == "redirect_uri")?;
    let redirect = url::Url::parse(&redirect).ok()?;
    let loopback = matches!(
        redirect.host_str(),
        Some("localhost" | "127.0.0.1" | "[::1]")
    );
    (redirect.scheme() == "http" && loopback)
        .then(|| redirect.port())
        .flatten()
        .filter(|port| *port >= 1024)
}

/// Start `work` on the SSH runtime. Dropping the handle cancels it, which stops any `ssh` it
/// started.
pub(crate) fn spawn<F>(work: F) -> tokio_util::task::AbortOnDropHandle<()>
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    tokio_util::task::AbortOnDropHandle::new(runtime().spawn(work))
}

#[cfg(test)]
mod tests {
    use super::login_return_port;

    #[test]
    fn a_sign_in_returns_to_its_loopback_port_only() {
        let claude = "https://claude.com/cai/oauth/authorize?code=true\
                      &redirect_uri=http%3A%2F%2Flocalhost%3A34743%2Fcallback&state=x";
        assert_eq!(login_return_port(claude), Some(34743));
        let paste = "https://claude.ai/oauth/authorize?redirect_uri=\
                     https%3A%2F%2Fconsole.anthropic.com%2Foauth%2Fcode%2Fcallback";
        assert_eq!(login_return_port(paste), None);
        let privileged = "https://x/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A80%2Fcb";
        assert_eq!(login_return_port(privileged), None);
        assert_eq!(login_return_port("https://x/device"), None);
    }
}
