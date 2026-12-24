//! The hosted web app over HTTPS against a local API and directory, for
//! `apps/web-solid/e2e/capture-sso-audit.mjs`. Everything but the addresses is
//! what the cloud service serves.
//!
//! `hosted-browser <port> <origin> <api> <directory> <directory's public origin> <assets> <certificate> <key>`
use std::{sync::Arc, time::Duration};
use zuse_engine::hosted_cloud;
use zuse_rpc::{RpcError, RpcReply, RpcService};
use zuse_serve::{
    TlsConfig,
    hosted::{Factory, HostedBrowser, SessionService},
};

/// The page only follows an HTTPS sign-in address, as in production. The local
/// directory has one behind a proxy, so its address is replaced on the way out.
struct Addresses {
    inner: hosted_cloud::Factory,
    directory: String,
    public: String,
}
impl Factory for Addresses {
    fn create(&self, id: &str) -> anyhow::Result<SessionService> {
        let mut service = self.inner.create(id)?;
        service.rpc = Arc::new(Session {
            inner: service.rpc,
            directory: self.directory.clone(),
            public: self.public.clone(),
        });
        Ok(service)
    }
}
struct Session {
    inner: Arc<dyn RpcService>,
    directory: String,
    public: String,
}
#[async_trait::async_trait]
impl RpcService for Session {
    async fn handle(&self, method: &str, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        let mut reply = self.inner.handle(method, params).await?;
        if method == zuse_protocol::methods::CLOUD_ACCOUNT_SIGN_IN
            && let RpcReply::Value(value) = &mut reply
            && let Some(url) = value["url"].as_str()
        {
            value["url"] = url.replacen(&self.directory, &self.public, 1).into();
        }
        Ok(reply)
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Names every request the API refused; the walk-through prints it on failure.
    tracing_subscriber::fmt().with_ansi(false).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [
        port,
        origin,
        api,
        directory,
        public,
        assets,
        certificate,
        key,
    ] = args.as_slice()
    else {
        anyhow::bail!("eight arguments, see the top of this file");
    };
    let inner = hosted_cloud::Factory::fixture(api, directory, "client_team_live")?
        .with_browser_origin(origin)?;
    let factory = Addresses {
        inner,
        directory: directory.clone(),
        public: public.clone(),
    };
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port.parse()?)).await?;
    println!("Hosted app ready");
    HostedBrowser::new(origin, Arc::new(factory), 16, Duration::from_secs(3600))?
        .serve_tls(
            listener,
            assets.into(),
            TlsConfig::from_pem_files(certificate.as_ref(), key.as_ref())?,
        )
        .await
}
