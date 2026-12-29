//! Zuse itself: its version, engine, account, remote access and service.
use super::*;
use futures::future::Shared;
use serde_json::{Value, json};
use zuse_protocol::methods;
use zuse_remote::{Route, RouteKind};
use zuse_update::service::ServiceState;

type Found = Shared<BoxFuture<'static, Engine>>;

pub(super) async fn version(data_dir: &Path, edge_url: &str, l10n: &Localizer) -> Finding {
    let current = zuse_update::current_version();
    let channel = zuse_update::load_channel(data_dir)
        .unwrap_or_else(|_| zuse_update::ReleaseChannel::for_version(current));
    match zuse_update::fetch_latest_for_channel(edge_url, channel).await {
        Err(error) => {
            tracing::debug!(%error, "couldn't check for updates");
            warning(m::version_unchecked(l10n, current), m::fix_connection(l10n))
        }
        Ok(latest) if zuse_update::version_newer(&latest.version, current) => warning(
            m::version_available(l10n, latest.version.as_str(), current),
            if let Some(command) = zuse_update::PackageManager::detect()
                .and_then(|manager| manager.update_command(&latest.version))
            {
                m::fix_run(l10n, command)
            } else if updates_itself() {
                m::fix_run(l10n, "zuse update")
            } else {
                m::fix_download(l10n, zuse_update::LATEST_RELEASE_PAGE)
            },
        ),
        Ok(_) => fine(m::version_current(l10n, current)),
    }
}

/// Whether `zuse update` can replace this installation.
fn updates_itself() -> bool {
    let archive = std::env::current_exe()
        .is_ok_and(|program| zuse_update::cli::install_root(&program).is_some());
    let install = zuse_update::detect_install();
    archive
        || (install != zuse_update::InstallKind::Unmanaged
            && install.desktop_update_blocker().is_none())
}

pub(super) async fn engine(engine: Found, l10n: &Localizer) -> Finding {
    // Ports are names, not amounts: no thousands separators.
    match engine.await {
        Engine::Answers(client) => {
            let installed = zuse_update::current_version();
            match running_version(&client).await {
                Some(version) if zuse_update::version_newer(installed, &version) => warning(
                    m::engine_older(l10n, installed, version.as_str()),
                    m::fix_restart(l10n),
                ),
                _ => fine(m::engine_running(l10n)),
            }
        }
        Engine::Silent { port } => problem(
            m::engine_silent(l10n, port.to_string()),
            m::fix_silent(l10n),
        ),
        Engine::Stopped {
            port,
            port_taken: true,
        } => warning(m::port_taken(l10n, port.to_string()), m::fix_port(l10n)),
        Engine::Stopped { .. } => warning(m::engine_stopped(l10n), m::fix_open(l10n)),
    }
}

async fn running_version(client: &RpcClient) -> Option<String> {
    let mut updates = client
        .subscribe(methods::UPDATE_STATUS, json!({}))
        .await
        .ok()?;
    Some(updates.recv().await?["currentVersion"].as_str()?.to_owned())
}

pub(super) async fn account(data_dir: &Path, l10n: &Localizer) -> Finding {
    match crate::account::Account::open(data_dir).map(|account| account.status()) {
        Ok(status) if status.user.is_some() => fine(m::account_in(l10n)),
        Ok(status) if status.error.is_none() => fine(m::account_out(l10n)),
        _ => problem(m::account_damaged(l10n), m::fix_run(l10n, "zuse login")),
    }
}

pub(super) async fn remote_access(engine: Found, l10n: &Localizer) -> Finding {
    let Engine::Answers(client) = engine.await else {
        return fine(m::remote_waiting(l10n));
    };
    let ask = |method| client.call(method, json!({}));
    let (Ok(network), Ok(account), Ok(paired)) = tokio::join!(
        ask(methods::DIRECT_ACCESS_STATUS),
        ask(methods::MANAGED_HOST_STATUS),
        ask(methods::LIST_PAIRINGS),
    ) else {
        return warning(m::remote_unknown(l10n), m::fix_reopen(l10n));
    };
    let account_on = account["enabled"] == true && account["accountMatches"] == true;
    if (network["enabled"] == true && network["running"] != true)
        || (account_on && account["tunnelRunning"] != true)
        || network["error"].is_string()
        || account["error"].is_string()
    {
        return warning(m::remote_failed(l10n), m::fix_remote(l10n));
    }
    let mut ways = networks(&network);
    if account_on {
        ways.push(m::remote_account(l10n));
    }
    if ways.is_empty() {
        return fine(m::remote_off(l10n));
    }
    // Links nobody has used yet are in the list too.
    let devices = paired.as_array().map_or(0, |peers| {
        peers
            .iter()
            .filter(|peer| peer["pairedAt"].is_number())
            .count()
    });
    fine(m::remote_on(l10n, devices.to_string(), ways.join(", ")))
}

/// The networks other devices can use, each once.
fn networks(status: &Value) -> Vec<String> {
    let routes: Vec<Route> = serde_json::from_value(status["routes"].clone()).unwrap_or_default();
    let mut names: Vec<String> = Vec::new();
    for route in routes {
        let name = route.kind.label();
        if route.kind != RouteKind::Loopback && !names.iter().any(|known| known == name) {
            names.push(name.into());
        }
    }
    names
}

pub(super) async fn service(engine: Found, l10n: &Localizer) -> Option<Finding> {
    let state = zuse_update::service::state().await?;
    Some(match state {
        ServiceState::NotInstalled => fine(m::service_none(l10n)),
        ServiceState::Running => fine(m::service_running(l10n)),
        ServiceState::Unknown => warning(
            m::service_unknown(l10n),
            m::fix_run(l10n, "zuse daemon status"),
        ),
        // One engine at a time owns the data folder.
        _ if !matches!(engine.await, Engine::Stopped { .. }) => fine(m::service_taken(l10n)),
        ServiceState::Stopped => warning(
            m::service_stopped(l10n),
            m::fix_run(l10n, "zuse daemon start"),
        ),
        ServiceState::Failed => problem(
            m::service_failed(l10n),
            m::fix_run(l10n, "zuse daemon restart"),
        ),
    })
}
