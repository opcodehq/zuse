//! Loopback-only infrastructure for the local team acceptance stack.
use anyhow::{Context, Result, ensure};
use reqwest::Url;
use std::{env, net::SocketAddr, sync::Arc};

mod computer;
mod release;
pub use release::{release_key, verify_registration};

pub fn loopback_http(url: &Url) -> bool {
    url.scheme() == "http"
        && url.host_str() == Some("127.0.0.1")
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
}

pub fn directory_origin() -> Result<Url> {
    let url = Url::parse(&env::var("ZUSE_LOCAL_DIRECTORY_ORIGIN")?)?;
    ensure!(
        loopback_http(&url) && url.path() == "/",
        "Local directory requires a loopback origin"
    );
    Ok(url)
}

/// Where the stack's fixtures stand in for a hosted service: `path` on the
/// directory origin. Every outside call of the local API goes through one of
/// these, never to the real service.
pub fn fixture_url(path: &str) -> Result<String> {
    Ok(directory_origin()?.join(path)?.into())
}

/// The stack's own link to that database, which counts what it sends
/// (`database_link.py`): two ports after the stack's directory.
fn counting_link() -> Option<u16> {
    directory_origin().ok()?.port()?.checked_add(2)
}

fn validate_database(name: &str, raw: &str) -> Result<()> {
    let database = Url::parse(raw)?;
    let isolated_name = database.path() == "/zuse_team_live"
        || database
            .path()
            .strip_prefix("/zuse_team_live_")
            .is_some_and(|suffix| {
                suffix.split('_').all(|part| {
                    !part.is_empty()
                        && part
                            .bytes()
                            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
                })
            });
    ensure!(
        database.scheme() == "postgresql"
            && database.host_str() == Some("127.0.0.1")
            && (database.port() == Some(55439) || database.port() == counting_link())
            && isolated_name
            && database.query() == Some("sslmode=disable&options=-csearch_path%3Dzuse_team_live"),
        "{name} must use the isolated team acceptance database"
    );
    Ok(())
}

pub fn validate_environment() -> Result<()> {
    let listen: SocketAddr = env::var("ZUSE_CLOUD_LISTEN")?.parse()?;
    ensure!(
        listen.ip().is_loopback(),
        "Local acceptance requires a loopback listener"
    );
    ensure!(
        env::var("ZUSE_DEPLOYMENT_ENVIRONMENT").as_deref() == Ok("local"),
        "Local acceptance requires ZUSE_DEPLOYMENT_ENVIRONMENT=local"
    );
    env::var("ZUSE_CLOUD_DATABASE_URL").context("Set ZUSE_CLOUD_DATABASE_URL")?;
    for (name, value) in env::vars() {
        if name.starts_with("ZUSE_CLOUD_") && name.ends_with("DATABASE_URL") {
            validate_database(&name, &value)?;
        }
    }
    for name in [
        "ZUSE_CLOUD_PUBLIC_ORIGIN",
        "ZUSE_CLOUD_GITHUB_ORIGIN",
        "ZUSE_CLOUD_PLUGIN_APP_ORIGIN",
        "CLOUD_TRANSCRIPT_R2_ENDPOINT",
    ] {
        if let Ok(raw) = env::var(name) {
            ensure!(
                loopback_http(&Url::parse(&raw)?),
                "{name} must use local loopback HTTP"
            );
        }
    }
    for name in ["WORKOS_JWKS_URL", "WORKOS_ISSUER", "API_ISSUER"] {
        ensure!(
            loopback_http(&Url::parse(
                &env::var(name).with_context(|| format!("Set {name}"))?
            )?),
            "{name} must use local loopback HTTP"
        );
    }
    directory_origin().context("Set ZUSE_LOCAL_DIRECTORY_ORIGIN")?;
    Ok(())
}

pub fn registry() -> Result<crate::providers::registry::Registry> {
    release::verify_artifacts()?;
    let mut registry = crate::providers::registry::Registry::default();
    registry
        .insert(Arc::new(computer::LocalComputer::from_env()?))
        .map_err(|_| anyhow::anyhow!("Could not register the local computer provider"))?;
    Ok(registry)
}
