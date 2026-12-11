//! Terminal controls for pairing and account access on a running engine.
use anyhow::Context;
use serde_json::{Value, json};
use std::io::IsTerminal;
use zuse_i18n::{Localizer, messages::cli as m};
use zuse_remote::{Route, RouteKind, routes::classify_origin};
use zuse_rpc::{RpcClient, connect_ws, methods};

// Isolating controls must not enter copyable terminal links.
pub(crate) fn plain(text: String) -> String {
    text.replace(['\u{2068}', '\u{2069}'], "")
}

pub(crate) enum Action {
    Pair {
        label: Option<String>,
        app: bool,
        /// One JSON object on stdout, for the apps pairing over SSH.
        json: bool,
        /// Turn on the tailnet and Tailscale HTTPS before making the code.
        tailscale: bool,
    },
    /// Only `zuse-server login`; `zuse link` signs in as it links.
    SignIn,
    SignOut,
    Link {
        name: Option<String>,
    },
    Unlink,
    Status,
}

pub(crate) async fn run(action: Action, port: u16, l10n: &Localizer) -> anyhow::Result<()> {
    let client = connect_ws(&format!("ws://127.0.0.1:{port}"))
        .await
        .map_err(|_| anyhow::anyhow!(plain(m::server_unavailable(l10n, port.to_string()))))?;
    execute(&client, action, l10n).await
}

async fn execute(client: &RpcClient, action: Action, l10n: &Localizer) -> anyhow::Result<()> {
    match action {
        Action::Pair {
            label,
            app,
            json,
            tailscale,
        } => {
            if tailscale {
                client
                    .call(
                        methods::START_DIRECT_ACCESS,
                        json!({"tailnet": true, "tailscaleServe": true}),
                    )
                    .await?;
            }
            invite(client, label, app, json, l10n).await
        }
        Action::SignIn => sign_in(client, l10n).await,
        Action::SignOut => {
            client
                .call(methods::CLOUD_ACCOUNT_SIGN_OUT, json!({}))
                .await?;
            println!("{}", m::signed_out(l10n));
            Ok(())
        }
        Action::Link { name } => {
            sign_in(client, l10n).await?;
            link(client, name, l10n).await
        }
        Action::Unlink => {
            client.call(methods::UNLINK_MANAGED_HOST, json!({})).await?;
            println!("{}", m::unlinked(l10n));
            Ok(())
        }
        Action::Status => {
            for line in status(client, l10n).await? {
                println!("{line}");
            }
            Ok(())
        }
    }
}

/// The remote-access part of `zuse status`, when an engine answers on `port`.
/// Anything short of a full answer prints nothing.
pub(crate) async fn status_section(port: u16, l10n: &Localizer) {
    let lines = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        let client = connect_ws(&format!("ws://127.0.0.1:{port}")).await.ok()?;
        status(&client, l10n).await.ok()
    })
    .await;
    if let Ok(Some(lines)) = lines {
        println!("\n{}:", m::status_remote(l10n));
        for line in lines {
            println!("  {line}");
        }
    }
}

/// Create a private invitation and show the ways to open it.
pub(crate) async fn invite(
    client: &RpcClient,
    label: Option<String>,
    prefer_app: bool,
    as_json: bool,
    l10n: &Localizer,
) -> anyhow::Result<()> {
    let label = label.unwrap_or_else(|| m::default_device(l10n));
    let reply = client
        .call(methods::CREATE_PAIRING, json!({"label":label}))
        .await?;
    let links = Links::from_reply(&reply).context(m::invitation_failed(l10n))?;
    if as_json {
        println!("{}", links.to_json());
        return Ok(());
    }
    if let Some(browser) = &links.browser {
        println!("{}", plain(m::browser_link(l10n, browser.as_str())));
    }
    if let Some(app) = &links.app {
        println!("{}", plain(m::app_link(l10n, app.as_str())));
    }
    if std::io::stdout().is_terminal()
        && let Some(code) = links.qr_target(prefer_app).and_then(qr_code)
    {
        println!("{code}");
    }
    if links.self_signed {
        println!("{}", m::certificate_warning(l10n));
    }
    println!(
        "{}",
        if links.local_only {
            m::local_only(l10n)
        } else {
            m::link_warning(l10n)
        }
    );
    Ok(())
}

#[derive(Debug, PartialEq)]
struct Links {
    browser: Option<String>,
    app: Option<String>,
    self_signed: bool,
    local_only: bool,
}
impl Links {
    fn from_reply(reply: &Value) -> Option<Self> {
        let fragment = reply["fragment"].as_str()?;
        let link = |key: &str| {
            reply[key]
                .as_str()
                .map(|origin| format!("{origin}/{fragment}"))
        };
        let origin = reply["origin"].as_str();
        let local_only = origin.is_none_or(|origin| classify_origin(origin) == RouteKind::Loopback);
        // A loopback address is secure enough for a browser on this computer.
        let browser = link("browserOrigin").or_else(|| link("origin").filter(|_| local_only));
        // Newer hosts send the full link, with every address of the computer in it.
        let app = reply["link"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| link("origin"))
            .filter(|app| Some(app) != browser.as_ref());
        Some(Self {
            browser,
            app,
            self_signed: reply["browserSelfSigned"] == true,
            local_only,
        })
    }
    /// Apps take `app`, falling back to `browser` when one origin serves both.
    fn to_json(&self) -> Value {
        json!({
            "app": self.app.as_ref().or(self.browser.as_ref()),
            "browser": self.browser,
            "selfSigned": self.self_signed,
            "localOnly": self.local_only,
        })
    }
    fn qr_target(&self, prefer_app: bool) -> Option<&str> {
        let (first, second) = if prefer_app {
            (&self.app, &self.browser)
        } else {
            (&self.browser, &self.app)
        };
        first.as_deref().or(second.as_deref())
    }
}

fn qr_code(link: &str) -> Option<String> {
    use qrcode::render::unicode::Dense1x2;
    let image = qrcode::QrCode::new(link)
        .ok()?
        .render::<Dense1x2>()
        .dark_color(Dense1x2::Light)
        .light_color(Dense1x2::Dark)
        .build();
    // Fixed colors keep the code scannable on light terminal themes too.
    Some(
        image
            .lines()
            .map(|line| format!("\x1b[97;40m{line}\x1b[0m"))
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

pub(crate) async fn sign_in(client: &RpcClient, l10n: &Localizer) -> anyhow::Result<()> {
    let mut updates = client
        .subscribe(methods::CLOUD_ACCOUNT_STATUS, json!({}))
        .await?;
    let first = updates.recv().await.context(m::sign_in_failed(l10n))?;
    if let Some(email) = first["user"]["email"].as_str() {
        println!("{}", plain(m::signed_in(l10n, email)));
        return Ok(());
    }
    let progress = client
        .call(methods::CLOUD_ACCOUNT_SIGN_IN, json!({}))
        .await?;
    println!(
        "{}",
        plain(m::sign_in_prompt(
            l10n,
            progress["userCode"].as_str().unwrap_or_default(),
            progress["url"].as_str().unwrap_or_default(),
        ))
    );
    let mut waiting = false;
    while let Some(status) = updates.recv().await {
        if let Some(email) = status["user"]["email"].as_str() {
            println!("{}", plain(m::signed_in(l10n, email)));
            return Ok(());
        }
        waiting |= status["login"].is_object();
        if status["login"].is_null() && (waiting || status["error"].is_string()) {
            break;
        }
    }
    anyhow::bail!(m::sign_in_failed(l10n))
}

pub(crate) async fn link(
    client: &RpcClient,
    name: Option<String>,
    l10n: &Localizer,
) -> anyhow::Result<()> {
    client.refresh_workspace_profile().await?;
    let mut status = client.call(methods::MANAGED_HOST_STATUS, json!({})).await?;
    if status["configured"] != true {
        let label =
            name.unwrap_or_else(|| gethostname::gethostname().to_string_lossy().into_owned());
        status = client
            .call(methods::LINK_MANAGED_HOST, json!({"label":label}))
            .await?;
    }
    println!(
        "{}",
        plain(m::linked(
            l10n,
            status["label"].as_str().unwrap_or_default(),
            status["endpoint"]["httpBaseUrl"]
                .as_str()
                .unwrap_or_default(),
        ))
    );
    Ok(())
}

async fn status(client: &RpcClient, l10n: &Localizer) -> anyhow::Result<Vec<String>> {
    let mut lines = vec![];
    let account = client
        .subscribe(methods::CLOUD_ACCOUNT_STATUS, json!({}))
        .await?
        .recv()
        .await
        .unwrap_or_default();
    lines.push(match account["user"]["email"].as_str() {
        Some(email) => plain(m::status_signed_in(l10n, email)),
        None => m::status_signed_out(l10n),
    });
    let host = client.call(methods::MANAGED_HOST_STATUS, json!({})).await?;
    lines.push(if host["configured"] == true {
        plain(m::status_linked(
            l10n,
            host["label"].as_str().unwrap_or_default(),
            host["endpoint"]["httpBaseUrl"].as_str().unwrap_or_default(),
        ))
    } else {
        m::status_unlinked(l10n)
    });
    let direct = client
        .call(methods::DIRECT_ACCESS_STATUS, json!({}))
        .await?;
    let routes: Vec<Route> = serde_json::from_value(direct["routes"].clone()).unwrap_or_default();
    if routes.is_empty() {
        lines.push(m::status_no_routes(l10n));
    }
    for route in routes {
        lines.push(format!("{}: {}", route.kind.label(), route.origin));
    }
    if let Some(origin) = direct["browserOrigin"].as_str() {
        lines.push(plain(m::browser_link(l10n, origin)));
    }
    Ok(lines)
}
