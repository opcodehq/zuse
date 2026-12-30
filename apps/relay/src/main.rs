//! Zuse Relay as a program. It starts no agents, has no database and never sees
//! pairing keys.
mod accounts;
use clap::Parser;
use std::{net::SocketAddr, path::PathBuf};
use zuse_serve::{
    TlsConfig,
    relay::{HostToken, RelayBroker},
};
#[derive(Parser)]
#[command(
    name = "zuse-relay",
    about = "Serve encrypted Zuse rendezvous and browser assets"
)]
struct Args {
    #[arg(long, default_value = "127.0.0.1:27657")]
    listen: SocketAddr,
    /// Admit computers that know this token: a relay for your own.
    #[arg(
        long,
        required_unless_present = "account_key_file",
        conflicts_with = "account_key_file"
    )]
    host_token_file: Option<PathBuf>,
    /// Admit computers of accounts, with the public key their API signs with.
    #[arg(long, requires = "account_issuer")]
    account_key_file: Option<PathBuf>,
    /// Origin of that API.
    #[arg(long, requires = "account_key_file")]
    account_issuer: Option<String>,
    /// Gigabytes one account may pass through per day.
    #[arg(long, default_value_t = 5, requires = "account_key_file")]
    account_daily_gb: u64,
    #[arg(long, default_value = "dist/web")]
    assets: PathBuf,
    #[arg(long, requires = "tls_key")]
    tls_cert: Option<PathBuf>,
    #[arg(long, requires = "tls_cert")]
    tls_key: Option<PathBuf>,
    /// Explicit HTTPS origin when TLS terminates at a reverse proxy.
    #[arg(long)]
    public_origin: Option<String>,
}
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let broker = match (
        &args.host_token_file,
        &args.account_key_file,
        &args.account_issuer,
    ) {
        (Some(token), ..) => RelayBroker::for_operator(HostToken::read_file(token)?),
        (None, Some(key), Some(issuer)) => RelayBroker::new(
            accounts::admit(&std::fs::read_to_string(key)?, issuer)?,
            Some(args.account_daily_gb.saturating_mul(1_000_000_000)),
        ),
        _ => anyhow::bail!("Choose who may use this relay"),
    };
    let tls = match (args.tls_cert, args.tls_key) {
        (Some(cert), Some(key)) => Some(TlsConfig::from_pem_files(&cert, &key)?),
        (None, None) => None,
        _ => anyhow::bail!("Choose both TLS certificate and key"),
    };
    if let Some(origin) = &args.public_origin {
        zuse_serve::relay::validate_origin(origin)?;
    }
    anyhow::ensure!(
        args.listen.ip().is_loopback()
            || tls.is_some()
            || args
                .public_origin
                .as_ref()
                .is_some_and(|origin| origin.starts_with("https://")),
        "Remote relay listening requires direct TLS or an explicit HTTPS proxy origin"
    );
    anyhow::ensure!(
        args.assets.join("index.html").is_file(),
        "Build or install the browser assets first"
    );
    let listener = tokio::net::TcpListener::bind(args.listen).await?;
    println!("Zuse relay listening on {}", listener.local_addr()?);
    broker
        .serve_with_shutdown(listener, args.assets, tls, async {
            #[cfg(unix)]
            {
                if let Ok(mut signal) =
                    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                {
                    tokio::select! {_=tokio::signal::ctrl_c()=>{},_=signal.recv()=>{}}
                    return;
                }
            }
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
}
