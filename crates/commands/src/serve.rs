//! `zuse serve`: the browser client and a local engine in one process.
use crate::{cli::ServeArgs, remote};
use anyhow::Context;
use serde_json::json;
use std::path::PathBuf;
use zuse_engine::{Engine, EngineConfig, InstanceLock};
use zuse_i18n::{Localizer, messages::cli as m};
use zuse_policy::Policy;
use zuse_protocol::{HarnessId, managed_policy::Capability};
use zuse_serve::{BrowserServer, TlsConfig, shutdown_signal};

pub fn main(args: ServeArgs, ipc_port: Option<u16>, l10n: &Localizer) -> anyhow::Result<()> {
    let ipc_port = ipc_port.or_else(|| std::env::var("ZUSE_IPC_PORT").ok()?.parse().ok());
    tokio::runtime::Builder::new_multi_thread()
        .thread_stack_size(zuse_engine::RUNTIME_STACK_SIZE)
        .enable_all()
        .build()?
        .block_on(serve(args, ipc_port, l10n))
}

async fn serve(
    args: ServeArgs,
    requested_port: Option<u16>,
    l10n: &Localizer,
) -> anyhow::Result<()> {
    let relay = match (&args.relay_origin, &args.relay_host_token_file) {
        (Some(origin), Some(path)) => {
            Some((zuse_serve::relay::validate_origin(origin)?, path.clone()))
        }
        (None, None) => None,
        _ => anyhow::bail!(m::relay_requires_credentials(l10n)),
    };
    let policy = Policy::machine();
    let opens_to_others = opens_to_others(&args);
    if opens_to_others {
        policy
            .current()
            .require(Capability::RemoteAccess)
            .map_err(anyhow::Error::msg)?;
    }
    let shutdown = tokio_util::sync::CancellationToken::new();
    let tls = match (&args.tls_cert, &args.tls_key) {
        (Some(certificate), Some(key)) => Some(TlsConfig::from_pem_files(certificate, key)?),
        (None, None) => None,
        _ => anyhow::bail!(m::https_requires_keys(l10n)),
    };
    anyhow::ensure!(
        args.listen.ip().is_loopback() || tls.is_some() || args.public_origin.is_some(),
        m::https_required(l10n)
    );
    let data_dir = match &args.data_dir {
        Some(path) => path.clone(),
        None => crate::paths::default_data_dir().context(m::missing_home(l10n))?,
    };
    std::fs::create_dir_all(&data_dir).context(m::create_data_failed(l10n))?;
    let data_dir = std::fs::canonicalize(data_dir).context(m::resolve_data_failed(l10n))?;
    // Decide profile ownership before ports, auth initialization or store opens.
    let lock = match InstanceLock::acquire(&data_dir) {
        Ok(lock) => lock,
        Err(error) if InstanceLock::holder(&data_dir).is_some() => {
            let port = requested_port
                .or_else(|| recorded_ipc_port(&data_dir))
                .unwrap_or(crate::DEFAULT_IPC_PORT);
            return reuse_engine(&args, &data_dir, port, l10n)
                .await.with_context(|| format!("{error}. Could not enable browser access on that engine; use its --ipc-port, or choose a separate --data-dir"));
        }
        Err(error) => return Err(error.into()),
    };
    // Bind before starting engine workers, so port conflicts leave no live runtime.
    let ipc = bind_ipc(requested_port, crate::DEFAULT_IPC_PORT)
        .await
        .context(m::bind_failed(l10n))?;
    let ipc_port = ipc.local_addr()?.port();
    let listener = tokio::net::TcpListener::bind(args.listen).await?;
    let address = listener.local_addr()?;
    let token = match args.token {
        Some(token) => token,
        None => BrowserServer::load_or_create_token(&data_dir)?,
    };
    let assets = args
        .assets
        .or_else(zuse_engine::browser_access::discover_assets)
        .unwrap_or_else(|| {
            eprintln!("{}", m::assets_missing(l10n));
            PathBuf::from("dist/web")
        });

    let config = EngineConfig {
        data_dir: data_dir.clone(),
        edge_url: "http://127.0.0.1:27655".into(),
        edge_token: None,
        ipc_port,
        default_harness: HarnessId::ClaudeCode,
        org_id: None,
        workos_client_id: None,
    };
    let auth = Engine::build_auth(&config).await;
    let profile = Engine::resolve_profile(&config)?;
    let runtime = Engine::assemble_runtime_with_lock(&config, auth.clone(), profile, lock).await?;
    let host =
        zuse_engine::runtime_host::NativeRuntimeHost::new(config.clone(), auth, runtime).await?;
    let runtime = host.foreground_runtime().await?;
    let gateway = host.listener_service().await?;
    let _port_record = match IpcPortRecord::publish(&data_dir, ipc_port) {
        Ok(record) => record,
        Err(error) => {
            host.shutdown().await;
            return Err(error).context("Could not publish this profile's RPC port");
        }
    };
    // Agent IPC is private to its captured graph. This port serves user routing.
    let browser = match BrowserServer::new(host.clone(), token.clone(), args.public_origin.clone())
    {
        Ok(browser) => browser
            .with_gateway_service(gateway)
            .with_managed_authority(std::sync::Arc::new(runtime.core().managed_host.control()))
            .with_pairings(
                runtime.core().pairings.clone(),
                runtime.core().device_id.clone(),
            )
            .with_pairing_slots(runtime.core().browser_access.control().pairing_slots())
            .with_paired_sessions(runtime.core().browser_access.control().paired_sessions())
            .with_advertised_routes(
                runtime
                    .core()
                    .browser_access
                    .control()
                    .advertised_routes()
                    .subscribe(),
            )
            .with_shutdown_token(shutdown.clone()),
        Err(error) => {
            host.shutdown().await;
            return Err(error);
        }
    };
    let ipc_task = tokio::spawn(zuse_rpc::serve_ws_listener(ipc, host.clone()));
    let public_origin = args.public_origin.is_some();
    let origin = args.public_origin.unwrap_or_else(|| {
        format!(
            "{}://{address}",
            if tls.is_some() { "https" } else { "http" }
        )
    });
    runtime
        .core()
        .browser_access
        .control()
        .register_external(address, origin.clone(), tls.is_none())
        .await;
    println!(
        "{}",
        remote::plain(m::listening(l10n, ipc_port.to_string()))
    );
    println!(
        "{}",
        remote::plain(m::open(l10n, format!("{origin}/#token={token}")))
    );
    if args.tailscale {
        let auth_key = match &args.tailscale_auth_key_file {
            Some(path) if path.as_os_str() == "-" => {
                use std::io::Read;
                let mut buf = String::new();
                std::io::stdin()
                    .read_to_string(&mut buf)
                    .context("Failed to read Tailscale auth key from stdin")?;
                let key = buf.trim().to_owned();
                anyhow::ensure!(!key.is_empty(), "Tailscale auth key from stdin is empty");
                Some(key)
            }
            Some(path) => {
                let key = std::fs::read_to_string(path)
                    .with_context(|| {
                        format!("Failed to read Tailscale auth key file {}", path.display())
                    })?
                    .trim()
                    .to_owned();
                anyhow::ensure!(!key.is_empty(), "Tailscale auth key file is empty");
                Some(key)
            }
            None => args.tailscale_authkey.clone(),
        };
        let ts = runtime.core().tailscale_access.control();
        match ts
            .start(zuse_engine::tailscale_access::Start {
                hostname: args.tailscale_hostname.clone(),
                auth_key,
            })
            .await
        {
            Ok(mut status) => {
                for _ in 0..20 {
                    if status.auth_url.is_some() || status.state == "running" {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                    status = ts.status().await;
                }
                println!("Tailscale: {}", status.state);
                let mut printed_auth = false;
                if let Some(url) = status.auth_url {
                    println!("Sign in to Tailscale: {url}");
                    printed_auth = true;
                }
                if let Some(dns) = status.dns_name {
                    println!("Tailscale DNS: {dns}");
                }
                if !printed_auth && status.state != "running" {
                    let watcher_ts = ts.clone();
                    let watcher_shutdown = shutdown.clone();
                    tokio::spawn(async move {
                        for _ in 0..150 {
                            tokio::select! {
                                _ = watcher_shutdown.cancelled() => return,
                                _ = tokio::time::sleep(std::time::Duration::from_secs(2)) => {}
                            }
                            let st = watcher_ts.status().await;
                            if let Some(url) = st.auth_url {
                                println!("Sign in to Tailscale: {url}");
                                return;
                            }
                            if st.state == "running" || st.state == "stopped" {
                                if let Some(dns) = st.dns_name {
                                    println!("Tailscale DNS: {dns}");
                                }
                                return;
                            }
                        }
                    });
                }
            }
            Err(error) => {
                ipc_task.abort();
                host.shutdown().await;
                return Err(error);
            }
        }
    }
    if args.lan || args.tailscale {
        // The LAN and Tailscale listeners serve the same app as this one.
        runtime
            .core()
            .direct_access
            .control()
            .use_app_assets(assets.clone());
        match runtime
            .core()
            .direct_access
            .control()
            .start(
                zuse_engine::direct_access::Start {
                    port: args.lan_port,
                    tailscale_serve: Some(args.tailscale_serve || args.tailscale),
                    // `--lan` offers LAN + tailnet; `--tailscale` alone offers only tailnet.
                    lan: Some(args.lan),
                    tailnet: Some(true),
                },
                host.clone(),
            )
            .await
        {
            Ok(status) => {
                for route in status.routes {
                    println!("{}: {}", route.kind.label(), route.origin);
                }
            }
            Err(error) => {
                ipc_task.abort();
                host.shutdown().await;
                return Err(error);
            }
        }
    }
    let relayed = relay.is_some();
    if let Some((origin, host_token_file)) = relay {
        // Explicit command-line configuration replaces saved startup settings.
        runtime.core().relay_access.control().stop().await;
        if let Err(error) = runtime
            .core()
            .relay_access
            .control()
            .start(
                zuse_engine::relay_access::Start {
                    origin,
                    host_token_file,
                },
                host.clone(),
            )
            .await
        {
            ipc_task.abort();
            host.shutdown().await;
            return Err(error);
        }
    }
    let managed = runtime.core().managed_host.control().status();
    let other_reachable =
        args.lan || relayed || public_origin || (managed.enabled && managed.account_matches);
    let reachable = other_reachable || args.tailscale;
    // Linking needs the listener below to be serving, so this cannot run first.
    let remote_setup = (reachable || args.account).then(|| {
        let client = zuse_rpc::memory_client(host.clone());
        let l10n = Localizer::new(l10n.locale());
        let account = args.account;
        let wait_for_tailnet = args.tailscale && !other_reachable && !account;
        let ts_wait = runtime.core().tailscale_access.control();
        let direct_wait = runtime.core().direct_access.control();
        tokio_util::task::AbortOnDropHandle::new(tokio::spawn(async move {
            if wait_for_tailnet {
                for _ in 0..150 {
                    if ts_wait.status().await.state == "running" {
                        direct_wait.notify_tailscale_changed().await;
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                }
            }
            if account
                && let Err(error) = async {
                    remote::sign_in(&client, &l10n).await?;
                    remote::link(&client, None, &l10n).await
                }
                .await
            {
                eprintln!("{error}");
            }
            if let Err(error) = async {
                client.refresh_workspace_profile().await?;
                remote::invite(&client, None, false, false, &l10n).await
            }
            .await
            {
                eprintln!("{error}");
            }
        }))
    });
    let (closing, closed) = tokio::sync::oneshot::channel();
    let result = browser
        .serve_with_shutdown(listener, assets, tls, async move {
            let reason = tokio::select! {
                _ = shutdown_signal() => None,
                reason = remote_access_forbidden(&policy), if opens_to_others => Some(reason),
            };
            let _ = closing.send(reason);
        })
        .await;
    if let Ok(Some(reason)) = closed.await {
        eprintln!("{reason}\n{}", m::policy_closed_serve(l10n));
        let _ = shutdown_signal().await;
    }
    drop(remote_setup);
    shutdown.cancel();
    ipc_task.abort();
    host.shutdown().await;
    result
}

/// Whether these arguments let other devices in.
fn opens_to_others(args: &ServeArgs) -> bool {
    !args.listen.ip().is_loopback()
        || args.public_origin.is_some()
        || args.relay_origin.is_some()
        || args.lan
        || args.tailscale
        || args.account
}

/// Resolves with the reason once the policy no longer allows remote access.
async fn remote_access_forbidden(policy: &Policy) -> String {
    let mut changes = policy.watch();
    loop {
        if let Err(reason) = changes
            .borrow_and_update()
            .require(Capability::RemoteAccess)
        {
            return reason;
        }
        if changes.changed().await.is_err() {
            return std::future::pending().await;
        }
    }
}

const IPC_RECORD: &str = "serve-ipc.json";

pub(crate) struct IpcPortRecord {
    path: PathBuf,
    value: Vec<u8>,
}

impl IpcPortRecord {
    pub(crate) fn publish(profile: &std::path::Path, port: u16) -> anyhow::Result<Self> {
        use std::io::Write;
        let path = profile.join(IPC_RECORD);
        let value = serde_json::to_vec(&json!({"pid": std::process::id(), "port": port}))?;
        let mut pending = tempfile::NamedTempFile::new_in(profile)?;
        pending.write_all(&value)?;
        pending.as_file().sync_all()?;
        pending.persist(&path)?;
        Ok(Self { path, value })
    }
}

impl Drop for IpcPortRecord {
    fn drop(&mut self) {
        if std::fs::read(&self.path).ok().as_deref() == Some(self.value.as_slice()) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

pub(crate) fn recorded_ipc_port(profile: &std::path::Path) -> Option<u16> {
    let record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(profile.join(IPC_RECORD)).ok()?).ok()?;
    let pid = record["pid"].as_u64()?.to_string();
    // A file left after a crash must never redirect a later profile owner.
    if InstanceLock::holder(profile)?.trim() != pid {
        return None;
    }
    u16::try_from(record["port"].as_u64()?)
        .ok()
        .filter(|port| *port != 0)
}

pub(crate) async fn bind_ipc(
    requested: Option<u16>,
    default: u16,
) -> std::io::Result<tokio::net::TcpListener> {
    let address = std::net::Ipv4Addr::LOCALHOST;
    let listener =
        match tokio::net::TcpListener::bind((address, requested.unwrap_or(default))).await {
            Err(error) if requested.is_none() && error.kind() == std::io::ErrorKind::AddrInUse => {
                tokio::net::TcpListener::bind((address, 0)).await
            }
            result => result,
        }?;
    zuse_engine::reserve_local_port(listener.local_addr()?.port());
    Ok(listener)
}

/// Connect to the engine on `port`, which must be the one running `profile`.
pub(crate) async fn identify_engine(
    profile: &std::path::Path,
    port: u16,
) -> anyhow::Result<zuse_rpc::RpcClient> {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        let client = zuse_rpc::connect_ws(&format!("ws://127.0.0.1:{port}")).await?;
        let info = client
            .call(zuse_rpc::methods::ENGINE_INFO, json!({}))
            .await?;
        let expected = std::fs::read_to_string(profile.join("device-id"))?;
        anyhow::ensure!(
            !expected.trim().is_empty() && Some(expected.trim()) == info["deviceId"].as_str(),
            "The engine on port {port} belongs to another profile"
        );
        Ok::<_, anyhow::Error>(client)
    })
    .await
    .context("Timed out identifying the running engine")?
}

async fn reuse_engine(
    args: &ServeArgs,
    profile: &std::path::Path,
    port: u16,
    l10n: &Localizer,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        !args.lan
            && !args.tailscale
            && !args.account
            && args.relay_origin.is_none()
            && args.token.is_none(),
        "This profile is already running. Use `zuse serve` to open its browser, configure remote access in Settings, or stop it before supplying remote access/token flags"
    );
    let client = identify_engine(profile, port).await?;
    let device = std::fs::read_to_string(profile.join("device-id"))?;
    let target = json!({"targetDeviceId": device.trim()});
    let status = client
        .call(zuse_rpc::methods::BROWSER_ACCESS_STATUS, target.clone())
        .await?;
    if status["running"] != true {
        let absolute = |path: &Option<PathBuf>| -> std::io::Result<Option<PathBuf>> {
            path.as_ref().map(std::path::absolute).transpose()
        };
        let assets = args
            .assets
            .clone()
            .or_else(zuse_engine::browser_access::discover_assets);
        client
            .call(
                zuse_rpc::methods::START_BROWSER_ACCESS,
                json!({
                    "targetDeviceId": device.trim(), "listen": args.listen,
                    "publicOrigin": args.public_origin, "tlsCert": absolute(&args.tls_cert)?,
                    "tlsKey": absolute(&args.tls_key)?, "assets": absolute(&assets)?,
                }),
            )
            .await?;
    } else {
        anyhow::ensure!(
            args.assets.is_none()
                && args.public_origin.is_none()
                && args.tls_cert.is_none()
                && (args.listen == "127.0.0.1:27656".parse::<std::net::SocketAddr>()?
                    || status["listen"].as_str() == Some(args.listen.to_string().as_str())),
            "Browser access is already running with different settings; open it with `zuse serve` or change its settings in the app"
        );
    }
    eprintln!(
        "Using the running Zuse engine on port {port}. Browser access stays available while that app or service is running."
    );
    remote::invite(&client, None, false, false, l10n).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser as _;
    use zuse_rpc::{RpcReply, RpcService as _, methods};

    /// What a policy without remote access refuses before anything listens.
    #[test]
    fn only_a_server_for_this_computer_opens_to_nobody_else() {
        #[derive(clap::Parser)]
        struct Line {
            #[command(flatten)]
            serve: ServeArgs,
        }
        let opens = |options: &[&str]| {
            let line = Line::try_parse_from(["serve"].iter().chain(options)).unwrap();
            opens_to_others(&line.serve)
        };
        assert!(!opens(&[]));
        assert!(!opens(&["--listen", "127.0.0.1:9000"]));
        for options in [
            &["--listen", "0.0.0.0:9000"][..],
            &["--public-origin", "https://zuse.example.com"],
            &["--lan"],
            &["--account"],
        ] {
            assert!(opens(options), "{options:?}");
        }
    }

    #[tokio::test]
    async fn a_later_policy_ends_the_wait_with_its_reason() {
        use zuse_protocol::managed_policy::{ManagedPolicy, Rules};
        let policy = Policy::default();
        let forbidden = remote_access_forbidden(&policy);
        tokio::pin!(forbidden);
        assert!(futures::poll!(&mut forbidden).is_pending());
        policy.replace(ManagedPolicy {
            rules: Rules::strictest(),
            organization: Some("Example Corp".into()),
            ..Default::default()
        });
        assert!(forbidden.await.starts_with("Example Corp doesn’t allow"));
    }

    /// `zuse serve` and the WSL host both serve local RPC on what this binds.
    #[tokio::test]
    async fn a_connected_computer_cannot_reach_the_local_rpc_port() {
        let root = tempfile::tempdir().unwrap();
        let core = zuse_engine::EngineCore::assemble(
            root.path(),
            std::sync::Arc::new(zuse_engine::default_registry()),
            HarnessId::ClaudeCode,
            None,
        )
        .unwrap();
        let rpc = core.rpc_service();
        let open = |port: u16| rpc.handle(methods::OPEN_PORT_TUNNEL, json!({ "port": port }));

        let dev_server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = dev_server.local_addr().unwrap().port();
        assert!(matches!(open(port).await, Ok(RpcReply::Stream(_))));

        // The port asked for, and the free one taken when the default is busy.
        for (requested, default) in [(Some(0), 0), (None, port)] {
            let ipc = bind_ipc(requested, default).await.unwrap();
            let own = ipc.local_addr().unwrap().port();
            let refused = open(own).await.err().unwrap().to_string();
            assert!(refused.contains("belongs to Zuse"), "{refused}");
        }
    }
}
